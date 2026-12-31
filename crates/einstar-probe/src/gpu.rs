//! Stereo matching on a graphics card: the slow steps of `depth`, in `gpu.wgsl`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Marks pixels without a match on the card, where NaN is not reliable.
const NONE: f32 = -1e6;
/// How long the card may take before it counts as stuck. A game can keep it busy for a while.
const PATIENCE: Duration = Duration::from_secs(15);
/// Distance between parameter sets in their buffer; every card accepts this alignment.
const SLOT: usize = 256;
/// Directions the matching paths run in.
const PATHS: [(i32, i32); 8] = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, -1), (-1, 1), (1, -1)];

pub struct Settings<'a> {
    pub size: (usize, usize),
    /// Most candidate disparities a frame may have.
    pub candidates: usize,
    pub census_bits: u8,
    pub p1: u8,
    pub p2: u8,
    pub stretches: &'a [f32],
}

/// A graphics card ready for computing. Clones share it.
#[derive(Clone)]
pub struct Card {
    pub name: String,
    /// What the device was made from; a window needs them too.
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// The first problem the driver reported outside a call that returns errors.
    problem: Arc<Mutex<Option<String>>>,
    /// Results pass through this buffer on their way back.
    staging: Arc<Mutex<Option<wgpu::Buffer>>>,
}

impl Card {
    /// Only separate graphics cards: built-in ones share the processor's slower memory.
    pub fn open() -> Result<Self, String> {
        // Loading the driver twice at the same moment can fail.
        static OPENING: Mutex<()> = Mutex::new(());
        let _one_at_a_time = OPENING.lock().unwrap();
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let info = adapter.get_info();
        if info.device_type != wgpu::DeviceType::DiscreteGpu {
            return Err(format!("{} is not a separate graphics card", info.name));
        }
        let most = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits {
                max_buffer_size: most.max_buffer_size,
                max_storage_buffer_binding_size: most.max_storage_buffer_binding_size,
                max_storage_buffers_per_shader_stage: most.max_storage_buffers_per_shader_stage.min(16),
                ..Default::default()
            },
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let card = Card { name: info.name, instance, adapter, device, queue, problem: Default::default(), staging: Default::default() };
        card.listen(None);
        Ok(card)
    }

    /// Notes problems the driver reports. Mistakes in the window's own drawing, on its thread,
    /// must not end the scanning.
    pub fn listen(&self, window: Option<std::thread::ThreadId>) {
        let first = self.problem.clone();
        self.device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            if window == Some(std::thread::current().id()) {
                eprintln!("the window's drawing: {e}");
            } else {
                first.lock().unwrap().get_or_insert(e.to_string());
            }
        }));
    }

    pub fn check(&self) -> Result<(), String> {
        self.problem.lock().unwrap().clone().map_or(Ok(()), Err)
    }

    pub fn buffer(&self, size: usize, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: size as u64, usage, mapped_at_creation: false })
    }

    /// A buffer for shaders, if the card can have such a big one and has room for it.
    pub fn try_buffer(&self, size: usize, usage: wgpu::BufferUsages) -> Option<wgpu::Buffer> {
        let limits = self.device.limits();
        if size as u64 > limits.max_buffer_size.min(limits.max_storage_buffer_binding_size) {
            return None;
        }
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let buffer = self.buffer(size, usage);
        pollster::block_on(scope.pop()).is_none().then_some(buffer)
    }

    /// Bytes of the card's own memory this program can still take without other programs
    /// losing theirs, if the driver tells.
    pub fn free(&self) -> Option<u64> {
        use ash::vk;
        // SAFETY: only asks about the card, while the device keeps the driver loaded.
        unsafe {
            let device = self.device.as_hal::<wgpu::hal::api::Vulkan>()?;
            let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
            let mut memory = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
            device.shared_instance().raw_instance().get_physical_device_memory_properties2(device.raw_physical_device(), &mut memory);
            let heaps = memory.memory_properties;
            let own = (0..heaps.memory_heap_count as usize).filter(|&i| heaps.memory_heaps[i].flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL));
            own.max_by_key(|&i| heaps.memory_heaps[i].size).map(|i| budget.heap_budget[i].saturating_sub(budget.heap_usage[i]))
        }
    }

    /// Compiles a shader. Binding 0 is one slot of `params`, the others are `buffers` in
    /// order, the first `read_only` of which it only reads.
    pub fn kernels<const K: usize>(
        &self,
        source: String,
        (params, slot): (&wgpu::Buffer, u64),
        buffers: &[&wgpu::Buffer],
        read_only: u32,
        entries: [&str; K],
    ) -> (wgpu::BindGroup, [wgpu::ComputePipeline; K]) {
        let device = &self.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(source.into()) });
        let described: Vec<_> = (0..=buffers.len() as u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: match binding {
                        0 => wgpu::BufferBindingType::Uniform,
                        _ => wgpu::BufferBindingType::Storage { read_only: binding <= read_only },
                    },
                    has_dynamic_offset: binding == 0,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &described });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipelines = entries.map(|entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        (self.bind(&layout, (params, slot), buffers), pipelines)
    }

    /// Hands buffers to shaders, in the order `kernels` got them.
    pub fn bind(&self, layout: &wgpu::BindGroupLayout, (params, slot): (&wgpu::Buffer, u64), buffers: &[&wgpu::Buffer]) -> wgpu::BindGroup {
        let one_slot = wgpu::BufferBinding { buffer: params, offset: 0, size: wgpu::BufferSize::new(slot) };
        let mut bound = vec![wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(one_slot) }];
        for (binding, buffer) in (1..).zip(buffers) {
            bound.push(wgpu::BindGroupEntry { binding, resource: buffer.as_entire_binding() });
        }
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &bound })
    }

    /// Waits until everything submitted so far is done. Reading results gives up after a
    /// few seconds, so long work has to be waited for in parts.
    pub fn wait(&self) -> Result<(), String> {
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(PATIENCE) }).map_err(|e| e.to_string())?;
        self.check()
    }

    /// Runs what there is so far and waits for it. The card does one thing after the other, so
    /// long work goes in parts to let the window draw in between.
    fn pause(&self, commands: wgpu::CommandEncoder) -> Result<wgpu::CommandEncoder, String> {
        let part = self.queue.submit([commands.finish()]);
        self.device.poll(wgpu::PollType::Wait { submission_index: Some(part), timeout: Some(PATIENCE) }).map_err(|e| e.to_string())?;
        Ok(self.device.create_command_encoder(&Default::default()))
    }

    /// Runs the commands and reads the first `size` bytes of a buffer.
    pub fn fetch<R>(&self, commands: wgpu::CommandEncoder, buffer: &wgpu::Buffer, size: usize, read: impl FnOnce(&[u8]) -> R) -> Result<R, String> {
        self.fetch_both(commands, [(buffer, size), (buffer, 0)], read)
    }

    /// The same for two buffers, one after the other.
    pub fn fetch_both<R>(&self, mut commands: wgpu::CommandEncoder, buffers: [(&wgpu::Buffer, usize); 2], read: impl FnOnce(&[u8]) -> R) -> Result<R, String> {
        let size = buffers[0].1 + buffers[1].1;
        let mut staging = self.staging.lock().unwrap();
        if staging.as_ref().is_none_or(|s| s.size() < size as u64) {
            // Not a new one every time it is a little more.
            *staging = Some(self.buffer(size.next_power_of_two(), wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST));
        }
        let staging = staging.as_ref().unwrap();
        commands.copy_buffer_to_buffer(buffers[0].0, 0, staging, 0, buffers[0].1 as u64);
        if buffers[1].1 > 0 {
            commands.copy_buffer_to_buffer(buffers[1].0, 0, staging, buffers[0].1 as u64, buffers[1].1 as u64);
        }
        self.queue.submit([commands.finish()]);
        let (done, mapped) = std::sync::mpsc::channel();
        staging.map_async(wgpu::MapMode::Read, ..size as u64, move |result| {
            let _unused = done.send(result);
        });
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(PATIENCE) }).map_err(|e| e.to_string())?;
        mapped.recv_timeout(PATIENCE).map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let result = read(&staging.get_mapped_range(..size as u64).map_err(|e| e.to_string())?);
        staging.unmap();
        self.check()?;
        Ok(result)
    }
}

pub struct Gpu {
    card: Card,
    size: (usize, usize),
    /// Groups of four candidates.
    words: usize,
    stretches: Vec<f32>,
    params: wgpu::Buffer,
    images: wgpu::Buffer,
    disparity: wgpu::Buffer,
    refined: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    census: wgpu::ComputePipeline,
    cost: wgpu::ComputePipeline,
    path: wgpu::ComputePipeline,
    right: wgpu::ComputePipeline,
    pick: wgpu::ComputePipeline,
    refine: wgpu::ComputePipeline,
}

impl Gpu {
    pub fn new(card: &Card, settings: &Settings) -> Result<Self, String> {
        let (w, h) = settings.size;
        let words = settings.candidates.div_ceil(4);
        let layers = settings.stretches.len() + 1;
        let source = format!(
            "const W: u32 = {w}u;\nconst H: u32 = {h}u;\nconst WORDS: u32 = {words}u;\nconst LAYERS: u32 = {layers}u;\n\
             const CENSUS_BITS: u32 = {}u;\nconst P1: u32 = {}u;\nconst P2: u32 = {}u;\n{}",
            settings.census_bits,
            settings.p1,
            settings.p2,
            include_str!("gpu.wgsl"),
        );
        use wgpu::BufferUsages as Use;
        let pixels = w * h;
        let params = card.buffer(SLOT * (layers + PATHS.len()), Use::UNIFORM | Use::COPY_DST);
        let images = card.buffer(pixels * 8, Use::STORAGE | Use::COPY_DST);
        let disparity = card.buffer(pixels * 4, Use::STORAGE | Use::COPY_DST | Use::COPY_SRC);
        let refined = card.buffer(pixels * 4, Use::STORAGE | Use::COPY_SRC);
        let (census, cost, sums, right) = (
            card.buffer(pixels * 8 * layers, Use::STORAGE),
            card.buffer(pixels * words * 4, Use::STORAGE),
            card.buffer(pixels * words * 8, Use::STORAGE),
            card.buffer(pixels * 4, Use::STORAGE),
        );
        let (bindings, [census, cost, path, right, pick, refine]) = card.kernels(
            source,
            (&params, 32),
            &[&images, &census, &cost, &sums, &right, &disparity, &refined],
            1,
            ["census_transform", "matching_cost", "follow_path", "match_right", "pick", "refine"],
        );
        card.check()?;
        Ok(Gpu {
            card: card.clone(),
            size: settings.size,
            words,
            stretches: settings.stretches.to_vec(),
            params,
            images,
            disparity,
            refined,
            bindings,
            census,
            cost,
            path,
            right,
            pick,
            refine,
        })
    }

    /// Disparity of every left pixel, NaN where unmatched, from two rectified images.
    pub fn matched(&self, left: &[f32], right: &[f32], d_min: i32, n: usize) -> Result<Vec<f32>, String> {
        if n > self.words * 4 {
            return Err(format!("{n} candidate disparities, room for {}", self.words * 4));
        }
        let (w, h) = (self.size.0 as u32, self.size.1 as u32);
        let mut slots = Vec::new();
        let mut slot = |layer: usize, stretch: f32, (dx, dy): (i32, i32), first: bool| {
            slots.extend([d_min, n as i32, layer as i32].iter().flat_map(|v| v.to_le_bytes()));
            slots.extend(stretch.to_le_bytes());
            slots.extend([dx, dy, i32::from(first), 0].iter().flat_map(|v| v.to_le_bytes()));
            slots.resize(slots.len().next_multiple_of(SLOT), 0);
        };
        for (layer, stretch) in std::iter::once(1.0).chain(self.stretches.iter().copied()).enumerate() {
            slot(layer, stretch, (0, 0), false);
        }
        for (i, path) in PATHS.into_iter().enumerate() {
            slot(0, 1.0, path, i == 0);
        }
        self.card.queue.write_buffer(&self.params, 0, &slots);
        self.card.queue.write_buffer(&self.images, 0, &bytes(left));
        self.card.queue.write_buffer(&self.images, u64::from(w * h * 4), &bytes(right));

        let mut commands = self.card.device.create_command_encoder(&Default::default());
        let mut pass = commands.begin_compute_pass(&Default::default());
        let layers = self.stretches.len() + 1;
        pass.set_pipeline(&self.census);
        for layer in 0..layers {
            pass.set_bind_group(0, &self.bindings, &[(layer * SLOT) as u32]);
            pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        }
        pass.set_pipeline(&self.cost);
        pass.dispatch_workgroups((self.words as u32).div_ceil(16), w.div_ceil(8), h);
        drop(pass);
        for (i, (_, dy)) in PATHS.into_iter().enumerate() {
            if i % 2 == 0 {
                commands = self.card.pause(commands)?;
            }
            let mut pass = commands.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.path);
            pass.set_bind_group(0, &self.bindings, &[((layers + i) * SLOT) as u32]);
            pass.dispatch_workgroups(if dy == 0 { h } else { w }, 1, 1);
        }
        commands = self.card.pause(commands)?;
        let mut pass = commands.begin_compute_pass(&Default::default());
        pass.set_bind_group(0, &self.bindings, &[0]);
        pass.set_pipeline(&self.right);
        pass.dispatch_workgroups(w.div_ceil(32), h, 1);
        pass.set_pipeline(&self.pick);
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        drop(pass);
        self.read(commands, &self.disparity)
    }

    /// Sharpens `disparity`, for the images last given to `matched`.
    pub fn refined(&self, disparity: &[f32]) -> Result<Vec<f32>, String> {
        let (w, h) = (self.size.0 as u32, self.size.1 as u32);
        let known: Vec<f32> = disparity.iter().map(|d| if d.is_nan() { NONE } else { *d }).collect();
        self.card.queue.write_buffer(&self.disparity, 0, &bytes(&known));
        let mut commands = self.card.device.create_command_encoder(&Default::default());
        let mut pass = commands.begin_compute_pass(&Default::default());
        pass.set_pipeline(&self.refine);
        pass.set_bind_group(0, &self.bindings, &[0]);
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        drop(pass);
        self.read(commands, &self.refined)
    }

    /// Runs the commands and fetches a buffer of one value per pixel.
    fn read(&self, commands: wgpu::CommandEncoder, buffer: &wgpu::Buffer) -> Result<Vec<f32>, String> {
        self.card.fetch(commands, buffer, self.size.0 * self.size.1 * 4, |bytes| {
            floats(bytes).map(|d| if d == NONE { f32::NAN } else { d }).collect()
        })
    }
}

pub fn floats(bytes: &[u8]) -> impl Iterator<Item = f32> + '_ {
    bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap()))
}

pub fn bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
