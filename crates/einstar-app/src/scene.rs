//! Draws the 3D view with the graphics card the program computes with, into a picture that the
//! window shows. The model is drawn from the card's own memory.

use std::sync::Arc;
use std::time::Duration;

use crate::camera::{dot, Axes, Camera, M4, V3};
use crate::pictures::{spots, ColorCamera, Depth, Geometry, Spot};
use crate::Mesh;

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SAMPLES: u32 = 4;
/// Numbers in the shader's `All`.
const NUMBERS: usize = 4 * 16 + 10 * 4;
/// How far around the pointer a point is looked for, in pixels.
const AROUND: u32 = 4;
/// Much is copied to the card in parts of this size, so that drawing gets its turn.
const PART: usize = 8 << 20;
const BACKGROUND: wgpu::Color = wgpu::Color { r: 46.0 / 255.0, g: 52.0 / 255.0, b: 64.0 / 255.0, a: 1.0 };

/// How surfaces are coloured, by the numbers the shaders know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colours {
    Distance = 0,
    Camera = 1,
    Plain = 2,
    Quality = 4,
}

/// A joined model in the card's memory.
pub struct Model {
    pub version: u64,
    pub spacing: f64,
    pub level: M4,
    /// Where most of it is.
    pub bounds: Option<[V3; 2]>,
    corners: wgpu::Buffer,
    triangles: Option<wgpu::Buffer>,
    /// The stickers and tags the scan knows.
    pub spots: Vec<Spot>,
}

impl Model {
    /// Copies a model to the card. This takes a while and belongs on a thread of its own.
    pub fn load(device: &wgpu::Device, queue: &wgpu::Queue, mesh: &dyn Mesh) -> Result<Self, String> {
        // Whatever goes wrong here must not be taken for a mistake of the scanning, which uses the
        // same card and would stop.
        let scopes = [wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::Internal, wgpu::ErrorFilter::OutOfMemory].map(|f| device.push_error_scope(f));
        let model = Self::copy(device, queue, mesh);
        let problems: Vec<_> = scopes.into_iter().rev().filter_map(|s| pollster::block_on(s.pop())).collect();
        match problems.first() {
            Some(e) if model.is_ok() => Err(format!("The graphics card could not take the model: {e}")),
            _ => model,
        }
    }

    fn copy(device: &wgpu::Device, queue: &wgpu::Queue, mesh: &dyn Mesh) -> Result<Self, String> {
        let buffer = |data: &[u8], usage| {
            let size = data.len() as u64;
            if size > device.limits().max_buffer_size {
                return Err("The model is too big for the graphics card to show".to_string());
            }
            let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let made = device.create_buffer(&wgpu::BufferDescriptor { label: Some("model"), size, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            if pollster::block_on(scope.pop()).is_some() {
                return Err("The graphics card has no room to show the model".to_string());
            }
            for (i, part) in data.chunks(PART).enumerate() {
                queue.write_buffer(&made, (i * PART) as u64, part);
                queue.submit([]);
            }
            Ok(made)
        };
        let (corners, triangles) = (mesh.corners(), mesh.triangles());
        Ok(Model {
            version: mesh.version(),
            spacing: mesh.spacing(),
            level: mesh.level(),
            bounds: bounds(corners, mesh.spacing(), &mesh.level()),
            corners: buffer(bytemuck::cast_slice(corners), wgpu::BufferUsages::VERTEX)?,
            triangles: (!triangles.is_empty()).then(|| buffer(bytemuck::cast_slice(triangles), wgpu::BufferUsages::INDEX)).transpose()?,
            spots: spots(&mesh.marks()),
        })
    }

    pub fn cloud(&self) -> bool {
        self.triangles.is_none()
    }
}

/// Where most of a model is; a few far bits should not decide what is shown.
fn bounds(corners: &[[u32; 4]], spacing: f64, level: &M4) -> Option<[V3; 2]> {
    let k = spacing / 32.0;
    let some: Vec<V3> = corners
        .iter()
        .step_by(corners.len() / 20_000 + 1)
        .map(|c| crate::camera::place(level, [f64::from(c[0] & 0xffff) * k, f64::from(c[0] >> 16) * k, f64::from(c[1] & 0xffff) * k]))
        .collect();
    let sides: [[f64; 2]; 3] = [0, 1, 2].map(|axis| {
        let mut v: Vec<f64> = some.iter().map(|p| p[axis]).collect();
        v.sort_unstable_by(f64::total_cmp);
        [0.02, 0.98].map(|share| v.get((v.len() as f64 * share) as usize).copied().unwrap_or(0.0))
    });
    (!some.is_empty()).then(|| [0, 1].map(|end| sides.map(|s| s[end])))
}

/// The latest depth picture in the card's memory.
struct Live {
    size: [u32; 2],
    colored: bool,
    geometry: Geometry,
    colours: [f64; 2],
    depth: wgpu::Texture,
    picture: wgpu::Texture,
    bound: wgpu::BindGroup,
}

/// The pictures drawn into, as big as the view.
struct Targets {
    size: [u32; 2],
    smooth: wgpu::TextureView,
    depth: wgpu::TextureView,
    plain: wgpu::TextureView,
    shade: wgpu::TextureView,
    result: wgpu::TextureView,
    found: wgpu::Texture,
    found_view: wgpu::TextureView,
    shading: wgpu::BindGroup,
    finishing: wgpu::BindGroup,
}

/// What to draw besides the model and the depth picture it was given.
pub struct Look<'a> {
    pub camera: &'a Camera,
    pub colours: Colours,
    /// In pixels.
    pub size: [u32; 2],
    /// Where the scanner is in the space; None leaves out what it sees.
    pub live: Option<&'a M4>,
    /// Over a model, what the scanner sees is only marked.
    pub marking: bool,
    pub grid: bool,
    pub used: [f64; 2],
    /// The scanner itself, and whether it lost its way.
    pub scanner: Option<(&'a M4, bool)>,
}

pub struct Scene {
    device: wgpu::Device,
    queue: wgpu::Queue,
    numbers: wgpu::Buffer,
    bound: wgpu::BindGroup,
    live_layout: wgpu::BindGroupLayout,
    shade_layout: wgpu::BindGroupLayout,
    finish_layout: wgpu::BindGroupLayout,
    smoothly: wgpu::Sampler,
    mesh: wgpu::RenderPipeline,
    dots: wgpu::RenderPipeline,
    surface: wgpu::RenderPipeline,
    mark: wgpu::RenderPipeline,
    ground: wgpu::RenderPipeline,
    scanner: wgpu::RenderPipeline,
    scanner_over: wgpu::RenderPipeline,
    shadows: wgpu::RenderPipeline,
    finish: wgpu::RenderPipeline,
    nearby: wgpu::Buffer,
    targets: Option<Targets>,
    live: Option<Live>,
    pub model: Option<Arc<Model>>,
}

impl Scene {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        use wgpu::{BindingType as Kind, ShaderStages as Stage, TextureSampleType as Sample};
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("scene"), source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()) });
        let picture = |sample_type, multisampled| Kind::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled };
        let layout = |entries: &[(u32, Stage, Kind)]| {
            let entries: Vec<_> = entries.iter().map(|&(binding, visibility, ty)| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None }).collect();
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries })
        };
        let still = Sample::Float { filterable: false };
        let uniform = Kind::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
        let all_layout = layout(&[(0, Stage::VERTEX_FRAGMENT, uniform)]);
        let live_layout = layout(&[
            (0, Stage::VERTEX_FRAGMENT, picture(Sample::Uint, false)),
            (1, Stage::FRAGMENT, picture(Sample::Float { filterable: true }, false)),
            (2, Stage::FRAGMENT, Kind::Sampler(wgpu::SamplerBindingType::Filtering)),
        ]);
        let shade_layout = layout(&[(3, Stage::FRAGMENT, picture(Sample::Depth, true))]);
        let finish_layout =
            layout(&[(3, Stage::FRAGMENT, picture(Sample::Depth, true)), (4, Stage::FRAGMENT, picture(still, false)), (5, Stage::FRAGMENT, picture(still, false))]);

        let numbers = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (NUMBERS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bound = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &all_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: numbers.as_entire_binding() }],
        });

        struct Plan<'a> {
            entries: [&'a str; 2],
            group: Option<&'a wgpu::BindGroupLayout>,
            corners: Option<wgpu::VertexStepMode>,
            topology: wgpu::PrimitiveTopology,
            /// Compared how, written, and moved towards the eye.
            depth: Option<(wgpu::CompareFunction, bool, i32)>,
            targets: &'a [wgpu::TextureFormat],
        }
        let pipeline = |plan: Plan| {
            let groups: Vec<_> = [Some(&all_layout), plan.group].into_iter().take(if plan.group.is_some() { 2 } else { 1 }).collect();
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &groups, immediate_size: 0 });
            let attributes = [wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32x4, offset: 0, shader_location: 0 }];
            let buffers: Vec<_> = plan.corners.iter().map(|&step_mode| Some(wgpu::VertexBufferLayout { array_stride: 16, step_mode, attributes: &attributes })).collect();
            let blend = plan.depth.is_some_and(|d| !d.1).then_some(wgpu::BlendState::ALPHA_BLENDING);
            let targets: Vec<_> = plan.targets.iter().map(|&format| Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })).collect();
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(plan.entries[0]),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some(plan.entries[0]), compilation_options: Default::default(), buffers: &buffers },
                primitive: wgpu::PrimitiveState { topology: plan.topology, ..Default::default() },
                depth_stencil: plan.depth.map(|(compare, write, nearer)| wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(write),
                    depth_compare: Some(compare),
                    stencil: Default::default(),
                    bias: wgpu::DepthBiasState { constant: nearer * 10, slope_scale: nearer as f32, clamp: 0.0 },
                }),
                multisample: wgpu::MultisampleState { count: if plan.depth.is_some() { SAMPLES } else { 1 }, ..Default::default() },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some(plan.entries[1]), compilation_options: Default::default(), targets: &targets }),
                multiview_mask: None,
                cache: None,
            })
        };
        use wgpu::{CompareFunction::{Always, Greater}, PrimitiveTopology::{LineList, TriangleList, TriangleStrip}, VertexStepMode::{Instance, Vertex}};
        let model = |entry, corners, topology| {
            pipeline(Plan { entries: [entry, "mesh_color"], group: None, corners: Some(corners), topology, depth: Some((Greater, true, 0)), targets: &[COLOR] })
        };
        let live = |entries, topology, depth| pipeline(Plan { entries, group: Some(&live_layout), corners: None, topology, depth: Some(depth), targets: &[COLOR] });
        let flat = |entry, group, targets| pipeline(Plan { entries: ["full", entry], group: Some(group), corners: None, topology: TriangleList, depth: None, targets });
        Scene {
            mesh: model("mesh", Vertex, TriangleList),
            dots: model("dot_", Instance, TriangleStrip),
            surface: live(["live", "live_color"], TriangleList, (Greater, true, 0)),
            mark: live(["live", "live_mark"], TriangleList, (Greater, false, 4)),
            ground: pipeline(Plan { entries: ["ground", "ground_color"], group: None, corners: None, topology: TriangleStrip, depth: Some((Greater, false, 0)), targets: &[COLOR] }),
            scanner: live(["scanner", "scanner_color"], LineList, (Greater, false, 0)),
            scanner_over: live(["scanner", "scanner_color"], LineList, (Always, false, 0)),
            shadows: flat("shadows", &shade_layout, &[wgpu::TextureFormat::R8Unorm]),
            finish: flat("finish", &finish_layout, &[COLOR, wgpu::TextureFormat::R32Float]),
            smoothly: device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() }),
            nearby: device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT * (2 * AROUND + 1)),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            device: device.clone(),
            queue: queue.clone(),
            numbers,
            bound,
            live_layout,
            shade_layout,
            finish_layout,
            targets: None,
            live: None,
            model: None,
        }
    }

    fn texture(&self, [width, height]: [u32; 2], samples: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    }

    fn group(&self, layout: &wgpu::BindGroupLayout, entries: &[(u32, wgpu::BindingResource)]) -> wgpu::BindGroup {
        let entries: Vec<_> = entries.iter().map(|(binding, resource)| wgpu::BindGroupEntry { binding: *binding, resource: resource.clone() }).collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries })
    }

    fn resize(&mut self, size: [u32; 2]) {
        use wgpu::{BindingResource::TextureView as Shown, TextureUsages as Use};
        let drawn = Use::RENDER_ATTACHMENT | Use::TEXTURE_BINDING;
        let view = |samples, format, usage| self.texture(size, samples, format, usage).create_view(&Default::default());
        let (smooth, depth) = (view(SAMPLES, COLOR, Use::RENDER_ATTACHMENT), view(SAMPLES, DEPTH, drawn));
        let (plain, shade, result) = (view(1, COLOR, drawn), view(1, wgpu::TextureFormat::R8Unorm, drawn), view(1, COLOR, drawn));
        let found = self.texture(size, 1, wgpu::TextureFormat::R32Float, Use::RENDER_ATTACHMENT | Use::COPY_SRC);
        self.targets = Some(Targets {
            size,
            shading: self.group(&self.shade_layout, &[(3, Shown(&depth))]),
            finishing: self.group(&self.finish_layout, &[(3, Shown(&depth)), (4, Shown(&plain)), (5, Shown(&shade))]),
            found_view: found.create_view(&Default::default()),
            smooth,
            depth,
            plain,
            shade,
            result,
            found,
        });
    }

    /// Takes over the latest depth picture; None forgets it.
    pub fn show(&mut self, seen: Option<&Depth>) {
        let Some(d) = seen else {
            self.live = None;
            return;
        };
        let size = d.size.map(|v| v as u32);
        let colour_size = d.picture.as_ref().map_or([1, 1], |p| p.size.map(|v| v as u32));
        let fits = self.live.as_ref().is_some_and(|l| l.size == size && [l.picture.width(), l.picture.height()] == colour_size);
        if !fits {
            let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
            let depth = self.texture(size, 1, wgpu::TextureFormat::R16Uint, usage);
            let picture = self.texture(colour_size, 1, COLOR, usage);
            let views = [&depth, &picture].map(|t| t.create_view(&Default::default()));
            let bound = self.group(
                &self.live_layout,
                &[(0, wgpu::BindingResource::TextureView(&views[0])), (1, wgpu::BindingResource::TextureView(&views[1])), (2, wgpu::BindingResource::Sampler(&self.smoothly))],
            );
            self.live = Some(Live { size, colored: false, geometry: d.geometry, colours: d.colours, depth, picture, bound });
        }
        let Some(live) = &mut self.live else { return };
        (live.colored, live.geometry, live.colours) = (d.picture.is_some(), d.geometry, d.colours);
        let write = |texture: &wgpu::Texture, data: &[u8], pixel: u32| {
            let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(texture.width() * pixel), rows_per_image: None };
            self.queue.write_texture(texture.as_image_copy(), data, layout, texture.size());
        };
        write(&live.depth, bytemuck::cast_slice(&d.z), 2);
        if let Some(p) = &d.picture {
            write(&live.picture, p.as_raw(), 4);
        }
    }

    /// The picture last drawn, and its size.
    pub fn picture(&self) -> Option<(&wgpu::TextureView, [u32; 2])> {
        self.targets.as_ref().map(|t| (&t.result, t.size))
    }

    pub fn draw(&mut self, look: &Look) {
        if self.targets.as_ref().is_none_or(|t| t.size != look.size) {
            self.resize(look.size);
        }
        self.queue.write_buffer(&self.numbers, 0, bytemuck::cast_slice(&self.describe(look)));
        let Some(t) = &self.targets else { return };
        let mut commands = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = commands.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.smooth,
                    depth_slice: None,
                    resolve_target: Some(&t.plain),
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(BACKGROUND), store: wgpu::StoreOp::Discard },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.bound, &[]);
            if let Some(m) = self.model.as_ref().filter(|m| m.corners.size() > 0) {
                pass.set_vertex_buffer(0, m.corners.slice(..));
                if let Some(triangles) = &m.triangles {
                    pass.set_pipeline(&self.mesh);
                    pass.set_index_buffer(triangles.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..(triangles.size() / 4) as u32, 0, 0..1);
                } else {
                    pass.set_pipeline(&self.dots);
                    pass.draw(0..4, 0..(m.corners.size() / 16) as u32);
                }
            }
            if let (Some(live), Some(_)) = (&self.live, look.live) {
                pass.set_pipeline(if look.marking { &self.mark } else { &self.surface });
                pass.set_bind_group(1, &live.bound, &[]);
                pass.draw(0..(live.size[0] - 1) * (live.size[1] - 1) * 6, 0..1);
            }
            if look.grid {
                pass.set_pipeline(&self.ground);
                pass.draw(0..4, 0..1);
            }
            if let (Some(live), Some(_)) = (&self.live, look.scanner) {
                // From where the scanner is, only the edge of what it sees, in front of everything.
                let over = look.camera.held.is_some();
                pass.set_pipeline(if over { &self.scanner_over } else { &self.scanner });
                pass.set_bind_group(1, &live.bound, &[]);
                pass.draw(if over { 8..16 } else { 0..16 }, 0..1);
            }
        }
        for (pipeline, group, views) in [(&self.shadows, &t.shading, &[&t.shade][..]), (&self.finish, &t.finishing, &[&t.result, &t.found_view][..])] {
            let into: Vec<_> = views
                .iter()
                .map(|view| {
                    let ops = wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store };
                    Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops })
                })
                .collect();
            let mut pass = commands.begin_render_pass(&wgpu::RenderPassDescriptor { color_attachments: &into, ..Default::default() });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.bound, &[]);
            pass.set_bind_group(1, group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([commands.finish()]);
    }

    fn describe(&self, look: &Look) -> Vec<f32> {
        let c = look.camera;
        let aspect = f64::from(look.size[0]) / f64::from(look.size[1].max(1));
        let ([sx, sy], [near, far], Axes { back, .. }) = (c.slope(aspect), c.clip(), c.axes());
        let nothing = Geometry { f: 1.0, cx: 0.0, cy: 0.0, place: None, color: ColorCamera::default() };
        let (g, colours, colored) = self.live.as_ref().map_or((&nothing, [0.0, 1.0], false), |l| (&l.geometry, l.colours, l.colored));
        let k = &g.color;
        let to_color: M4 = std::array::from_fn(|i| match (i / 4, i % 4) {
            (3, 3) => 1.0,
            (_, 3) => 0.0,
            (3, row) => k.shift[row],
            (column, row) => k.turn[row][column],
        });
        let place = look.live.or(look.scanner.map(|s| s.0)).unwrap_or(&crate::camera::UPRIGHT);
        let (level, spacing) = self.model.as_ref().map_or((crate::camera::UPRIGHT, 1.0), |m| (m.level, m.spacing));
        // Without a colour picture the live surface has no camera colour.
        let mode = if self.model.is_none() && (look.colours == Colours::Quality || look.colours == Colours::Camera && !colored) { Colours::Plain } else { look.colours };
        let line = match look.scanner {
            Some((_, true)) => [1.0, 0.42, 0.37, 0.0],
            _ => [0.43, 0.67, 0.92, 0.0],
        };
        let reach = if c.held.is_some() { c.distance } else { 60.0 };
        let vectors: [[f64; 4]; 10] = [
            [back[0], back[1], back[2], f64::from(mode as i32)],
            [c.target[0], c.target[1], c.target[2], c.distance * 2.5],
            [g.f, g.cx, g.cy, grid_step(c.distance)],
            [colours[0], colours[1], look.used[0], look.used[1]],
            [k.f[0], k.f[1], k.center[0], k.center[1]],
            [k.distortion[0], k.distortion[1], k.distortion[2], k.distortion[3]],
            [k.distortion[4], k.size[0], k.size[1], reach],
            [f64::from(look.size[0]), f64::from(look.size[1]), spacing * 0.7 * f64::from(look.size[1]) / 2.0 / sy, spacing],
            [sx, sy, near, far],
            line,
        ];
        [c.view(aspect), level, *place, to_color].iter().flatten().chain(vectors.iter().flatten()).map(|&v| v as f32).collect()
    }

    /// The point of the last picture at a pixel. Between the points of a cloud, the closest one
    /// around it.
    pub fn pick(&self, pixel: [f64; 2], camera: &Camera) -> Option<V3> {
        let t = self.targets.as_ref()?;
        let around = if self.model.as_ref().is_some_and(|m| m.cloud()) { AROUND } else { 0 };
        let [x, y] = [0, 1].map(|k| (pixel[k].max(0.0) as u32).min(t.size[k] - 1));
        let (from, to) = ([x, y].map(|v| v.saturating_sub(around)), [0, 1].map(|k| ([x, y][k] + around + 1).min(t.size[k])));
        let (wide, high) = (to[0] - from[0], to[1] - from[1]);
        let mut commands = self.device.create_command_encoder(&Default::default());
        let row = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        commands.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x: from[0], y: from[1], z: 0 }, ..t.found.as_image_copy() },
            wgpu::TexelCopyBufferInfo { buffer: &self.nearby, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None } },
            wgpu::Extent3d { width: wide, height: high, depth_or_array_layers: 1 },
        );
        let sent = self.queue.submit([commands.finish()]);
        let (done, mapped) = std::sync::mpsc::channel();
        self.nearby.map_async(wgpu::MapMode::Read, .., move |result| {
            let _unused = done.send(result);
        });
        self.device.poll(wgpu::PollType::Wait { submission_index: Some(sent), timeout: Some(Duration::from_secs(1)) }).ok();
        // The scanning may have taken the answer up on its own thread.
        let Ok(Ok(())) = mapped.recv_timeout(Duration::from_millis(100)) else {
            // Too busy to say; unmapping also takes the request back.
            self.nearby.unmap();
            return None;
        };
        // Every pixel with something on it: how far away it is, and where in the picture.
        let mut found = Vec::new();
        if let Ok(bytes) = self.nearby.get_mapped_range(..) {
            for (row, line) in (from[1]..to[1]).zip(bytes.chunks(row as usize)) {
                for (column, v) in (from[0]..to[0]).zip(line.chunks_exact(4)) {
                    let distance = camera.depth(f64::from(f32::from_le_bytes([v[0], v[1], v[2], v[3]])));
                    found.extend(distance.map(|d| (d, [column, row])));
                }
            }
        }
        self.nearby.unmap();
        // Between the points in front others show from far behind; those are not meant.
        let front = found.iter().map(|f| f.0).min_by(f64::total_cmp)?;
        let apart = |[column, row]: [u32; 2]| column.abs_diff(x).pow(2) + row.abs_diff(y).pow(2);
        let (distance, pixel) = found.into_iter().filter(|f| f.0 <= front * 1.02).min_by_key(|f| apart(f.1))?;
        let aspect = f64::from(t.size[0]) / f64::from(t.size[1]);
        let at = [0, 1].map(|k| (f64::from(pixel[k]) + 0.5) / f64::from(t.size[k]) * 2.0 - 1.0);
        let point = camera.along([at[0], -at[1]], distance, aspect);
        dot(point, point).is_finite().then_some(point)
    }

}

/// Distance between the grid's lines, in mm.
pub fn grid_step(distance: f64) -> f64 {
    10f64.powf((distance / 25.0).log10().floor())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::length;

    const SAME: M4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

    struct Plate {
        corners: Vec<[u32; 4]>,
        triangles: Vec<[u32; 3]>,
    }

    impl Mesh for Plate {
        fn version(&self) -> u64 {
            1
        }
        fn spacing(&self) -> f64 {
            1.0
        }
        fn level(&self) -> [f64; 16] {
            SAME
        }
        fn corners(&self) -> &[[u32; 4]] {
            &self.corners
        }
        fn triangles(&self) -> &[[u32; 3]] {
            &self.triangles
        }
    }

    /// A plate of 200 by 200 mm at a height of 50 mm, a corner every 2 mm.
    fn plate(surface: bool) -> Plate {
        let side = 101u32;
        let corners = (0..side * side).map(|i| [(i % side * 64) | (i / side * 64) << 16, 1600 | 0x8080 << 16, 0x80a0c0, 40]).collect();
        let square = |i: u32| [[i, i + 1, i + side], [i + 1, i + side + 1, i + side]];
        let triangles = (0..side * (side - 1)).filter(|i| i % side < side - 1).flat_map(square).collect();
        Plate { corners, triangles: if surface { triangles } else { Vec::new() } }
    }

    fn card() -> (wgpu::Device, wgpu::Queue) {
        let mut wanted = wgpu::InstanceDescriptor::new_without_display_handle();
        wanted.backends = wgpu::Backends::VULKAN;
        let options = wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() };
        let adapter = pollster::block_on(wgpu::Instance::new(wanted).request_adapter(&options)).unwrap();
        pollster::block_on(adapter.request_device(&Default::default())).unwrap()
    }

    /// Mistakes in the shaders or in how they are used end this test: nobody else catches them.
    #[test]
    fn draws_everything_and_finds_what_is_under_the_pointer() {
        let (device, queue) = card();
        let mut scene = Scene::new(&device, &queue);
        let place = [1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 100.0, 100.0, 350.0, 1.0];
        let geometry = Geometry { f: 60.0, cx: 32.0, cy: 24.0, place: Some(place), color: ColorCamera { size: [8.0, 8.0], ..Default::default() } };
        let picture = Some(Arc::new(egui::ColorImage::filled([8, 8], egui::Color32::GREEN)));
        let seen = Depth { z: Arc::new(vec![2900; 64 * 48]), size: [64, 48], geometry, colours: [200.0, 400.0], picture, middle: None };
        let (middle, size) = ([100.0, 100.0, 50.0], [640, 400]);
        let mut camera = Camera::framed((0.3, 0.9), middle, 80.0, 1.6);
        for (what, colours, height) in [(None, Colours::Distance, 60.0), (None, Colours::Camera, 60.0), (Some(true), Colours::Quality, 50.0), (Some(false), Colours::Camera, 50.0), (Some(false), Colours::Plain, 50.0)] {
            scene.model = what.map(|surface| Arc::new(Model::load(&device, &queue, &plate(surface)).unwrap()));
            scene.show(Some(&seen));
            let marking = what.is_some();
            scene.draw(&Look { camera: &camera, colours, size, live: Some(&place), marking, grid: true, used: [100.0, 1000.0], scanner: Some((&place, false)) });
            let found = scene.pick([320.0, 200.0], &camera).expect("something in the middle");
            assert!((found[2] - height).abs() < 0.5, "{what:?} {found:?}");
            assert!(scene.pick([1.0, 1.0], &camera).is_none());
        }
        // Close up the points are far apart; the nearest one still counts.
        camera = Camera::framed((0.3, 0.9), middle, 40.0, 1.6);
        scene.draw(&Look { camera: &camera, colours: Colours::Plain, size, live: None, marking: false, grid: false, used: [0.0, 1000.0], scanner: None });
        let found = scene.pick([321.0, 201.0], &camera).expect("a point close by");
        assert!(length(crate::camera::add(found, middle, -1.0)) < 2.0, "{found:?}");
        scene.show(None);
        scene.model = None;
        scene.draw(&Look { camera: &camera, colours: Colours::Quality, size: [300, 200], live: None, marking: false, grid: true, used: [0.0, 1000.0], scanner: None });
        assert!(scene.pick([150.0, 100.0], &camera).is_none());
    }

    #[test]
    fn measures_from_press_to_press() {
        let (device, queue) = card();
        let mut scene = Scene::new(&device, &queue);
        let model = Arc::new(Model::load(&device, &queue, &plate(true)).unwrap());
        scene.model = Some(model.clone());
        let mut view = crate::view::View::new();
        view.join(true);
        view.set_model(Some(model), 0.0);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 400.0));
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |view: &mut crate::view::View, events: Vec<egui::Event>| {
            time += 1.0;
            let input = egui::RawInput { screen_rect: Some(rect), time: Some(time), events, ..Default::default() };
            let _shown = ctx.run_ui(input, |ui| {
                let response = ui.interact(rect, egui::Id::unique("space"), egui::Sense::click_and_drag());
                view.handle(&response, rect, &scene, false);
                view.draw(&mut scene, [640, 400], time, false, (false, [0.0, 1000.0]));
            });
        };
        (0..3).for_each(|_| frame(&mut view, Vec::new()));
        view.pick_up(Some(crate::view::Tool::Measure));
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // The second time the pointer has left the window before the press is looked at.
        for (point, gone) in [([60.0, 60.0, 50.0], false), ([140.0, 120.0, 50.0], true)] {
            let at = view.on_screen(point).unwrap();
            frame(&mut view, vec![egui::Event::PointerMoved(at)]);
            let mut press = vec![button(at, true)];
            press.extend(gone.then_some(egui::Event::PointerGone));
            frame(&mut view, press);
            frame(&mut view, vec![egui::Event::PointerMoved(at), button(at, false)]);
        }
        let apart = view.distance_between().expect("two points");
        assert!(length(crate::camera::add(apart, [80.0, 60.0, 0.0], -1.0)) < 1.5, "{apart:?}");
    }

    /// Run by hand: how long the card takes for 7 million corners on a big screen.
    #[test]
    #[ignore = "a measurement"]
    fn how_fast_a_big_model_is_drawn() {
        let (device, queue) = card();
        let mut scene = Scene::new(&device, &queue);
        let side = 2650u32;
        let wave = |x: u32, y: u32| 4000 + (((x as f32 / 90.0).sin() + (y as f32 / 70.0).cos()) * 900.0) as u32;
        let corners: Vec<[u32; 4]> = (0..side * side).map(|i| (i % side, i / side)).map(|(x, y)| [(x * 24) | (y * 24) << 16, wave(x, y) | 0x8080 << 16, 0x80a0c0, 40]).collect();
        let square = |i: u32| [[i, i + 1, i + side], [i + 1, i + side + 1, i + side]];
        let triangles: Vec<_> = (0..side * (side - 1)).filter(|i| i % side < side - 1).flat_map(square).collect();
        for surface in [true, false] {
            let big = Plate { corners: corners.clone(), triangles: if surface { triangles.clone() } else { Vec::new() } };
            let before = std::time::Instant::now();
            scene.model = Some(Arc::new(Model::load(&device, &queue, &big).unwrap()));
            println!("{} corners, {} triangles, loaded in {:.0?}", big.corners.len(), big.triangles.len(), before.elapsed());
            let mut times: Vec<_> = (0..100)
                .map(|k| {
                    let camera = Camera::framed((f64::from(k) * 0.06, 0.7), [1000.0, 1000.0, 125.0], 900.0, 1.6);
                    let start = std::time::Instant::now();
                    scene.draw(&Look { camera: &camera, colours: Colours::Quality, size: [2880, 1800], live: None, marking: false, grid: true, used: [0.0, 1000.0], scanner: None });
                    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                    start.elapsed()
                })
                .collect();
            times.sort_unstable();
            println!("a picture of 2880 x 1800: usually {:.1?}, 1 in 100 {:.1?}", times[50], times[99]);
        }
    }

    #[test]
    fn a_few_far_bits_do_not_count() {
        let mut p = plate(false);
        p.corners.push([0xffff_ffff, 0xffff, 0, 0]);
        let [low, high] = bounds(&p.corners, 1.0, &SAME).unwrap();
        assert!(low[0] < 10.0 && (190.0..=200.0).contains(&high[0]) && high[2] == 50.0, "{low:?} {high:?}");
        assert!(bounds(&[], 1.0, &SAME).is_none());
        assert_eq!([30.0, 300.0, 26000.0].map(grid_step), [1.0, 10.0, 1000.0]);
    }
}
