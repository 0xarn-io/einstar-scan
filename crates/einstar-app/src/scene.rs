//! Draws the 3D view with the graphics card the program computes with, into a picture that the
//! window shows. The model is drawn from the card's own memory.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use crate::camera::{dot, multiply, Axes, Camera, M4, V3};
use crate::edit::Picked;
use crate::hidden::Hidden;
use crate::pictures::{spots, ColorCamera, Depth, Geometry, Spot};
use crate::{Lay, Mesh, Piece};

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SAMPLES: u32 = 4;
/// Numbers in the shader's `All`.
const NUMBERS: usize = 4 * 16 + 19 * 4;
/// Seen less than the first a place was seen too little, from the second on well: as many frames as
/// if each had been taken squarely from 300 mm. Seen at 65 degrees, six frames count as one.
const FEW: [f64; 2] = [3.0, 6.0];
/// What lies less than this above the grid is the table, in mm.
const TABLE: f64 = 4.0;
/// How far around the pointer a point is looked for, in pixels.
const AROUND: u32 = 4;
/// So many bytes are copied to the card at once, so that drawing gets its turn.
const AT_ONCE: u64 = 8 << 20;

/// How surfaces are coloured, by the numbers the shaders know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colours {
    Distance = 0,
    Camera = 1,
    Plain = 2,
    Quality = 4,
    /// As the program made them, in even light: they are read off a scale.
    Even = 5,
}

/// A joined model in the card's memory.
pub struct Model {
    pub version: u64,
    pub spacing: f64,
    pub level: M4,
    /// Where most of it is.
    pub bounds: Option<[V3; 2]>,
    cloud: bool,
    epoch: u64,
    parts: Vec<Arc<Part>>,
    /// The stickers and tags the scan knows.
    pub spots: Vec<Spot>,
}

impl Model {
    pub fn cloud(&self) -> bool {
        self.cloud
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }
}

struct Part {
    key: u32,
    stamp: u64,
    span: [[u32; 3]; 2],
    /// The corners and after them the triangles, from fine to coarse.
    data: wgpu::Buffer,
    corners: u64,
    /// Where the numbers of the triangles begin and end, and how many corners do for a cloud.
    triangles: [[u32; 2]; 3],
    points: [u32; 3],
}

/// Keeps the parts of the model that are in the card's memory, so that only what changed has
/// to be copied there.
#[derive(Default)]
pub struct Shelf {
    epoch: u64,
    stamp: u64,
    parts: BTreeMap<u32, Arc<Part>>,
}

impl Shelf {
    /// Copies what is new to the card. This can take a while and belongs on a thread of its own.
    pub fn take(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, mesh: &dyn Mesh) -> Result<Model, String> {
        if self.epoch != mesh.epoch() {
            // Makes room first; what is on the screen stays until the new model is complete.
            *self = Shelf { epoch: mesh.epoch(), ..Shelf::default() };
        }
        let (mut stamp, mut parts) = (self.stamp, self.parts.clone());
        // Whatever goes wrong here must not be taken for a mistake of the scanning, which uses the
        // same card and would stop.
        let mut scopes = watched(device);
        let mut waiting = 0;
        for piece in mesh.since(stamp) {
            stamp = piece.stamp;
            if piece.corners.is_empty() {
                parts.remove(&piece.key);
                continue;
            }
            let part = Part::new(device, queue, &piece);
            waiting += part.data.size();
            parts.insert(piece.key, Arc::new(part));
            if waiting > AT_ONCE {
                queue.submit([]);
                waiting = 0;
                // Without room for one part, the others must not take what the scanning needs.
                checked(scopes)?;
                scopes = watched(device);
            }
        }
        queue.submit([]);
        checked(scopes)?;
        (self.stamp, self.parts) = (stamp, parts);
        Ok(Model { version: mesh.version(), spacing: mesh.spacing(), level: mesh.level(), bounds: mesh.bounds(), cloud: mesh.cloud(), epoch: self.epoch, parts: self.parts.values().cloned().collect(), spots: spots(&mesh.marks()) })
    }
}

/// Notes what goes wrong on the card from now on, for `checked`.
pub fn watched(device: &wgpu::Device) -> [wgpu::ErrorScopeGuard; 3] {
    [wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::Internal, wgpu::ErrorFilter::OutOfMemory].map(|f| device.push_error_scope(f))
}

/// The model on the screen and the one shown before it, so that going back and forth between the
/// points and the mesh copies nothing.
#[derive(Default)]
pub struct Shelves {
    now: Shelf,
    before: Option<Shelf>,
}

impl Shelves {
    /// Lets go of the one before, if it is not asked for again. Says whether there still is one.
    pub fn tidy(&mut self, has: impl Fn(u64) -> bool) -> bool {
        self.before.take_if(|b| !has(b.epoch));
        self.before.is_some()
    }

    /// As `Shelf::take`. `has` tells which epochs may be asked for again.
    pub fn take(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, mesh: &dyn Mesh, has: impl Fn(u64) -> bool) -> Result<Model, String> {
        if self.now.epoch != mesh.epoch() {
            let back = self.before.take().filter(|b| b.epoch == mesh.epoch()).unwrap_or_default();
            self.before = Some(std::mem::replace(&mut self.now, back));
        }
        self.tidy(has);
        let taken = self.now.take(device, queue, mesh);
        if taken.is_err() {
            // What is wanted now goes first, when it is tried again.
            self.before = None;
        }
        taken
    }
}

/// What went wrong on the card meanwhile.
pub fn checked(scopes: [wgpu::ErrorScopeGuard; 3]) -> Result<(), String> {
    // The last one first, as they were put on top of each other. All must be taken off.
    let problems: Vec<_> = scopes.into_iter().rev().filter_map(|s| pollster::block_on(s.pop())).collect();
    match problems.first() {
        Some(wgpu::Error::OutOfMemory { .. }) => Err("The graphics card has no room to show the model".into()),
        Some(e) => Err(format!("The graphics card could not take the model: {e}")),
        None => Ok(()),
    }
}

impl Part {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, piece: &Piece) -> Self {
        let corners = size_of_val(piece.corners);
        let mut data = Vec::with_capacity(corners + piece.triangles.iter().map(|t| size_of_val(*t)).sum::<usize>() + 4);
        data.extend_from_slice(bytemuck::cast_slice(piece.corners));
        let mut from = 0;
        let triangles = piece.triangles.map(|t| {
            data.extend_from_slice(bytemuck::cast_slice(t));
            let range = [from, from + t.len() as u32 * 3];
            from = range[1];
            range
        });
        // The card takes four bytes at a time.
        data.resize(data.len().next_multiple_of(4), 0);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("part"),
            size: data.len() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buffer, 0, &data);
        Part { key: piece.key, stamp: piece.stamp, span: piece.span, data: buffer, corners: corners as u64, triangles, points: piece.points.map(|n| n as u32) }
    }

    /// How coarse this part may be drawn, from 0 to 2; None when it is not in the picture.
    /// `whole` goes from its grid to the picture, `size` is a step in pixels at distance 1.
    fn detail(&self, whole: &M4, size: f64, nearest: f64, enough: f64) -> Option<usize> {
        let at = |i: usize, p: V3| whole[i] * p[0] + whole[4 + i] * p[1] + whole[8 + i] * p[2] + whole[12 + i];
        let mut out = [0; 5];
        let mut near = f64::INFINITY;
        for k in 0..8 {
            let p = std::array::from_fn(|axis| f64::from(self.span[k >> axis & 1][axis]));
            let (x, y, w) = (at(0, p), at(1, p), at(3, p));
            near = near.min(w);
            for (count, outside) in out.iter_mut().zip([x < -w, x > w, y < -w, y > w, w < nearest]) {
                *count += i32::from(outside);
            }
        }
        let pixels = size / near.max(nearest);
        (!out.contains(&8)).then_some(if pixels * 4.0 < enough { 2 } else { usize::from(pixels * 2.0 < enough) })
    }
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
    /// How high the grid lies.
    pub floor: f64,
    pub used: [f64; 2],
    /// The scanner itself, and whether it lost its way.
    pub scanner: Option<(&'a M4, bool)>,
    /// Triangles may be this many pixels wide; what is finer is drawn coarser.
    pub enough: f64,
}

/// Nothing is left out.
pub const WHOLE: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

pub struct Scene {
    /// The colours behind everything, of the fine and the coarse lines of the grid, and of the
    /// scanner, also while it is lost.
    pub paper: [[f32; 3]; 5],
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
    chosen: wgpu::RenderPipeline,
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
    /// What is chosen of it.
    pub picked: Option<Picked>,
    /// Those shown beside it, each with its own numbers for the shaders.
    others: Vec<(Arc<Model>, Lay, wgpu::Buffer, wgpu::BindGroup)>,
    layout: wgpu::BindGroupLayout,
    /// Leaves those out.
    pub alone: bool,
    /// The half of the models that is left out, to look inside: what lies farther along the first
    /// three than the last.
    pub cut: [f64; 4],
    /// The box outside of which all is red, as `Crop::numbers` gives it.
    pub crop: [[f64; 4]; 2],
    /// Shows what was not scanned well enough.
    pub lacking: bool,
    /// Only about these, the object and what the scanner is pointed at: a middle and how far from
    /// there. The last of the object is 0 for everywhere.
    pub about: [[f64; 4]; 2],
    /// From where the model stands to where it is drawn, while it is dragged.
    pub carried: Option<M4>,
    /// How it was last seen.
    camera: Option<Camera>,
    pub hidden: Hidden,
    /// The same for what the scanner sees now.
    pub hidden_now: Hidden,
}

/// The way back of a turn and a shift.
fn undone(m: &M4) -> M4 {
    let turned: [f64; 3] = std::array::from_fn(|i| -(0..3).map(|k| m[i * 4 + k] * m[12 + k]).sum::<f64>());
    std::array::from_fn(|i| match (i / 4, i % 4) {
        (3, 3) => 1.0,
        (_, 3) => 0.0,
        (3, row) => turned[row],
        (column, row) => m[row * 4 + column],
    })
}

/// A box around a box that was moved.
fn moved(bounds: [V3; 2], by: &M4) -> Option<[V3; 2]> {
    (0..8).map(|k| crate::camera::place(by, std::array::from_fn(|i| bounds[k >> i & 1][i]))).map(|p| [p, p]).reduce(both)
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
            chosen: pipeline(Plan { entries: ["chosen", "chosen_color"], group: None, corners: Some(Vertex), topology: TriangleList, depth: Some((Greater, false, 0)), targets: &[COLOR] }),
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
            paper: [[46.0, 52.0, 64.0], [59.0, 65.0, 76.0], [82.0, 89.0, 102.0], [110.0, 171.0, 235.0], [255.0, 107.0, 94.0]].map(|c| c.map(|v| v / 255.0)),
            numbers,
            bound,
            others: Vec::new(),
            layout: all_layout,
            alone: false,
            carried: None,
            cut: WHOLE,
            crop: crate::crop::NOTHING,
            lacking: false,
            about: [[0.0; 4]; 2],
            live_layout,
            shade_layout,
            finish_layout,
            targets: None,
            live: None,
            model: None,
            picked: None,
            camera: None,
            hidden: Hidden::default(),
            hidden_now: Hidden::default(),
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
        let (plain, shade, result) = (view(1, COLOR, drawn), view(1, wgpu::TextureFormat::R8Unorm, drawn), view(1, COLOR, drawn | Use::COPY_SRC));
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

    /// Takes the scans that are shown beside the model.
    pub fn beside(&mut self, models: Vec<(Arc<Model>, Lay)>) {
        self.others = models
            .into_iter()
            .map(|(m, lay)| {
                let numbers = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("others"), size: self.numbers.size(), usage: self.numbers.usage(), mapped_at_creation: false });
                let bound = self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("others"), layout: &self.layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: numbers.as_entire_binding() }] });
                (m, lay, numbers, bound)
            })
            .collect();
    }

    /// Where most of those shown beside the model are.
    pub fn bounds_beside(&self) -> Option<[V3; 2]> {
        self.others.iter().filter_map(|(m, lay, ..)| moved(m.bounds?, &multiply(&self.stands(m, lay), &undone(&m.level)))).reduce(both)
    }

    /// From the own space of the model to where it is drawn.
    fn level(&self, m: &Model) -> M4 {
        self.carried.map_or(m.level, |by| multiply(&by, &m.level))
    }

    /// From the own space of one of those to where it is drawn.
    fn stands(&self, m: &Model, lay: &Lay) -> M4 {
        match lay {
            Lay::Alone => m.level,
            Lay::In(place) => *place,
            Lay::On(place) => self.model.as_ref().map_or(m.level, |a| multiply(&self.level(a), place)),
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
        self.queue.write_buffer(&self.numbers, 0, bytemuck::cast_slice(&self.describe(look, self.model.as_ref().map(|m| (&**m, self.level(m))))));
        for (model, lay, numbers, _) in &self.others {
            self.queue.write_buffer(numbers, 0, bytemuck::cast_slice(&self.describe(look, Some((model, self.stands(model, lay))))));
        }
        let Some(t) = &self.targets else { return };
        let [r, g, b] = self.paper[0].map(f64::from);
        let back = wgpu::Color { r, g, b, a: 1.0 };
        let mut commands = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = commands.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.smooth,
                    depth_slice: None,
                    resolve_target: Some(&t.plain),
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(back), store: wgpu::StoreOp::Discard },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            let others = self.others.iter().filter(|_| !self.alone).map(|(m, lay, _, bound)| (m, self.stands(m, lay), bound));
            for (m, level, bound) in self.model.iter().map(|m| (m, self.level(m), &self.bound)).chain(others) {
                pass.set_bind_group(0, bound, &[]);
                let aspect = f64::from(look.size[0]) / f64::from(look.size[1].max(1));
                let k = m.spacing;
                let grid = [k, 0.0, 0.0, 0.0, 0.0, k, 0.0, 0.0, 0.0, 0.0, k, 0.0, 0.0, 0.0, 0.0, 1.0];
                let whole = multiply(&multiply(&look.camera.view(aspect), &level), &grid);
                let size = k * f64::from(look.size[1]) / 2.0 / look.camera.slope(aspect)[1];
                pass.set_pipeline(if m.cloud { &self.dots } else { &self.mesh });
                for part in &m.parts {
                    let Some(detail) = part.detail(&whole, size, look.camera.clip()[0], look.enough) else { continue };
                    pass.set_vertex_buffer(0, part.data.slice(..part.corners));
                    if m.cloud {
                        // The shader makes the points bigger from the number of their first vertex.
                        let first = detail as u32 * 4;
                        pass.draw(first..first + 4, 0..part.points[detail]);
                    } else if let Some([from, to]) = part.triangles[..=detail].iter().rev().find(|t| t[0] < t[1]) {
                        pass.set_index_buffer(part.data.slice(part.corners..), wgpu::IndexFormat::Uint16);
                        pass.draw_indexed(*from..*to, 0, 0..1);
                    }
                }
                if let Some(picked) = self.picked.as_ref().filter(|_| !m.cloud) {
                    pass.set_pipeline(&self.chosen);
                    for part in &m.parts {
                        let Some(lit) = picked.of(m.epoch, part.key, part.stamp) else { continue };
                        let Some(detail) = part.detail(&whole, size, look.camera.clip()[0], look.enough) else { continue };
                        pass.set_vertex_buffer(0, part.data.slice(..part.corners));
                        pass.set_index_buffer(lit.data.slice(..), wgpu::IndexFormat::Uint16);
                        // How coarse the surface under it is drawn goes as the number of the copy.
                        pass.draw_indexed(0..lit.count, 0, detail as u32..detail as u32 + 1);
                    }
                }
            }
            pass.set_bind_group(0, &self.bound, &[]);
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
        self.camera = Some(*look.camera);
        self.hidden.drawn();
        self.hidden_now.drawn();
    }

    /// Another picture of the same, aside from the one that is shown.
    pub fn snap(&mut self, look: &Look) -> Option<egui::ColorImage> {
        // This scan only, not those beside it.
        let alone = std::mem::replace(&mut self.alone, true);
        let cut = std::mem::replace(&mut self.cut, WHOLE);
        let crop = std::mem::replace(&mut self.crop, crate::crop::NOTHING);
        let lacking = std::mem::replace(&mut self.lacking, false);
        let taken = self.aside(look);
        (self.alone, self.cut, self.crop, self.lacking) = (alone, cut, crop, lacking);
        taken
    }

    fn aside(&mut self, look: &Look) -> Option<egui::ColorImage> {
        let shown = (self.targets.take(), self.camera.take());
        // As it stands, not as it is being dragged.
        let carried = self.carried.take();
        self.draw(look);
        self.carried = carried;
        let (aside, _) = (self.targets.take(), self.camera.take());
        (self.targets, self.camera) = shown;
        let [wide, high] = look.size;
        let row = (wide * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: u64::from(row * high), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut commands = self.device.create_command_encoder(&Default::default());
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
        commands.copy_texture_to_buffer(aside?.result.texture().as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer, layout }, wgpu::Extent3d { width: wide, height: high, depth_or_array_layers: 1 });
        let sent = self.queue.submit([commands.finish()]);
        let (done, mapped) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            let _unused = done.send(result);
        });
        self.device.poll(wgpu::PollType::Wait { submission_index: Some(sent), timeout: Some(Duration::from_secs(1)) }).ok();
        mapped.recv_timeout(Duration::from_millis(100)).ok()?.ok()?;
        let bytes = buffer.get_mapped_range(..).ok()?;
        let pixels: Vec<u8> = bytes.chunks(row as usize).flat_map(|line| &line[..wide as usize * 4]).copied().collect();
        Some(egui::ColorImage::from_rgba_unmultiplied([wide as usize, high as usize], &pixels))
    }

    /// Finds out which stickers and tags are behind something. True while that takes.
    pub fn look_at_marks(&mut self, now: &[Spot]) -> bool {
        let (Some(t), Some(camera)) = (&self.targets, &self.camera) else { return false };
        let known = self.model.as_ref().map_or(&[][..], |m| &m.spots);
        self.hidden.update(&self.device, &self.queue, &t.found, camera, known) | self.hidden_now.update(&self.device, &self.queue, &t.found, camera, now)
    }

    fn describe(&self, look: &Look, model: Option<(&Model, M4)>) -> Vec<f32> {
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
        let (level, spacing) = model.map_or((crate::camera::UPRIGHT, 1.0), |(m, level)| (level, m.spacing));
        // Without a colour picture the live surface has no camera colour.
        let mode = if model.is_none() && (look.colours == Colours::Quality || look.colours == Colours::Camera && !colored) { Colours::Plain } else { look.colours };
        let lost = matches!(look.scanner, Some((_, true)));
        let line = self.paper[if lost { 4 } else { 3 }].map(f64::from);
        let reach = if c.held.is_some() { c.distance } else { 60.0 };
        let [fine, coarse] = [1, 2].map(|k| self.paper[k].map(f64::from));
        let eye = c.eye();
        let vectors: [[f64; 4]; 19] = [
            [back[0], back[1], back[2], f64::from(mode as i32)],
            [c.target[0], c.target[1], c.target[2], c.distance * 2.5],
            [g.f, g.cx, g.cy, grid_step(c.distance)],
            [colours[0], colours[1], look.used[0], look.used[1]],
            [k.f[0], k.f[1], k.center[0], k.center[1]],
            [k.distortion[0], k.distortion[1], k.distortion[2], k.distortion[3]],
            [k.distortion[4], k.size[0], k.size[1], reach],
            [f64::from(look.size[0]), f64::from(look.size[1]), spacing * 0.7 * f64::from(look.size[1]) / 2.0 / sy, spacing],
            [sx, sy, near, far],
            [line[0], line[1], line[2], 0.0],
            [fine[0], fine[1], fine[2], look.floor],
            [coarse[0], coarse[1], coarse[2], 1.0],
            self.cut,
            self.crop[0],
            self.crop[1],
            [eye[0], eye[1], eye[2], f64::from(u8::from(self.lacking))],
            [FEW[0], FEW[1], look.floor + TABLE, 0.0],
            self.about[0],
            self.about[1],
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

/// A box around two.
pub fn both(a: [V3; 2], b: [V3; 2]) -> [V3; 2] {
    [std::array::from_fn(|k| a[0][k].min(b[0][k])), std::array::from_fn(|k| a[1][k].max(b[1][k]))]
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

    /// Part of a sheet: its number, its corners, its triangles from fine to coarse, its span.
    struct Patch {
        key: u32,
        stamp: u64,
        corners: Vec<[u32; 4]>,
        triangles: [Vec<[u16; 3]>; 3],
        span: [[u32; 3]; 2],
    }

    struct Sheet {
        epoch: u64,
        cloud: bool,
        patches: Vec<Patch>,
    }

    impl Mesh for Sheet {
        fn version(&self) -> u64 {
            1
        }
        fn epoch(&self) -> u64 {
            self.epoch
        }
        fn spacing(&self) -> f64 {
            1.0
        }
        fn level(&self) -> [f64; 16] {
            SAME
        }
        fn bounds(&self) -> Option<[V3; 2]> {
            None
        }
        fn cloud(&self) -> bool {
            self.cloud
        }
        fn since(&self, stamp: u64) -> Vec<Piece<'_>> {
            let new = self.patches.iter().filter(|p| p.stamp > stamp);
            new.map(|p| Piece {
                key: p.key,
                stamp: p.stamp,
                span: p.span,
                corners: &p.corners,
                triangles: p.triangles.each_ref().map(|t| &t[..]),
                points: [1, 4, 16].map(|n| p.corners.len() / n),
            })
            .collect()
        }
    }

    /// A sheet of so many patches along each side. They have `n` squares along each side, which
    /// are `step` 32nds of a mm wide.
    fn sheet(surface: bool, patches: u32, n: u32, step: u32, height: impl Fn(u32, u32) -> u32) -> Sheet {
        let row = n + 1;
        // Those that also do for the coarser ones come first.
        let mut order: Vec<u32> = (0..row * row).collect();
        order.sort_by_key(|i| std::cmp::Reverse((i % row | i / row | 4).trailing_zeros()));
        let mut number = vec![0u16; order.len()];
        order.iter().zip(0..).for_each(|(&i, k)| number[i as usize] = k);
        let triangles = [1, 2, 4].map(|wide| {
            let mut all = Vec::new();
            for i in (0..n * row).filter(|i| surface && i % row < n && i % row % wide == 0 && i / row % wide == 0) {
                let [a, b, c, d] = [i, i + wide, i + wide * row, i + wide * row + wide].map(|i| number[i as usize]);
                all.extend([[a, b, c], [b, d, c]]);
            }
            all
        });
        let patch = |key: u32| {
            let [px, py] = [key % patches, key / patches].map(|v| v * n);
            let corner = |&i: &u32| {
                let [x, y] = [(px + i % row) * step, (py + i / row) * step];
                let z = height(x, y);
                [x & 0xffff | y << 16, z & 0xffff | 0x8080 << 16, 0x80a0c0, 40 | (x >> 16) << 8 | (y >> 16) << 16 | (z >> 16) << 24]
            };
            let corners: Vec<_> = order.iter().map(corner).collect();
            let z = |c: &[u32; 4]| ((c[1] & 0xffff) | (c[3] >> 24) << 16) / 32;
            let span = [[px * step / 32, py * step / 32, corners.iter().map(z).min().unwrap()], [(px + n) * step / 32 + 1, (py + n) * step / 32 + 1, corners.iter().map(z).max().unwrap() + 1]];
            Patch { key, stamp: u64::from(key) + 1, corners, triangles: triangles.clone(), span }
        };
        Sheet { epoch: 1, cloud: !surface, patches: (0..patches * patches).map(patch).collect() }
    }

    /// A plate of 200 by 200 mm at a height of 50 mm, a corner every 2 mm.
    fn plate(surface: bool) -> Sheet {
        sheet(surface, 5, 20, 64, |_, _| 1600)
    }

    #[test]
    fn copies_only_what_changed() {
        let (device, queue) = card();
        let (mut shelf, mut mesh) = (Shelf::default(), plate(true));
        let first = shelf.take(&device, &queue, &mesh).unwrap();
        assert_eq!(first.parts.len(), 25);
        // One changes and one goes away; the latest are listed last.
        let mut changed = mesh.patches.remove(3);
        changed.stamp = 30;
        let mut gone = mesh.patches.remove(7);
        (gone.stamp, gone.corners) = (31, Vec::new());
        mesh.patches.extend([changed, gone]);
        let next = shelf.take(&device, &queue, &mesh).unwrap();
        let kept = next.parts.iter().filter(|p| first.parts.iter().any(|q| Arc::ptr_eq(p, q))).count();
        assert_eq!((next.parts.len(), kept, shelf.stamp), (24, 23, 31));
        // Another scan has nothing to do with these parts.
        mesh.epoch = 2;
        mesh.patches.truncate(2);
        assert_eq!(shelf.take(&device, &queue, &mesh).unwrap().parts.len(), 2);
    }

    #[test]
    fn going_back_to_the_model_before_copies_nothing() {
        let (device, queue) = card();
        let (mut shelves, points, mut mesh) = (Shelves::default(), plate(false), plate(true));
        mesh.epoch = 2;
        let take = |shelves: &mut Shelves, mesh: &Sheet, has: bool| shelves.take(&device, &queue, mesh, |_| has).unwrap().parts;
        let same = |a: &[Arc<Part>], b: &[Arc<Part>]| a.len() == 25 && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b));
        let (one, two) = (take(&mut shelves, &points, true), take(&mut shelves, &mesh, true));
        assert!(same(&one, &take(&mut shelves, &points, true)) && same(&two, &take(&mut shelves, &mesh, true)));
        // Another scan, or scanning: what was there before must not take room.
        assert!(same(&two, &take(&mut shelves, &mesh, false)) && !same(&one, &take(&mut shelves, &points, true)));
        // So it is when nothing new is to be shown, as at the beginning of a long job.
        take(&mut shelves, &mesh, true);
        assert!(shelves.tidy(|epoch| epoch == 1) && !shelves.tidy(|_| false));
        // Of three, the oldest goes.
        let mut third = plate(true);
        third.epoch = 3;
        let (one, two) = (take(&mut shelves, &points, true), take(&mut shelves, &mesh, true));
        take(&mut shelves, &third, true);
        assert!(same(&two, &take(&mut shelves, &mesh, true)) && !same(&one, &take(&mut shelves, &points, true)));
    }

    #[test]
    fn draws_a_part_as_fine_as_it_can_be_seen() {
        let (device, queue) = card();
        let model = Shelf::default().take(&device, &queue, &plate(true)).unwrap();
        // Seen from above, from where a step of the grid is so many pixels wide.
        let detail = |pixels: f64, x: f64| {
            let mut camera = Camera::framed((0.0, 1.5), [x, 20.0, 50.0], 50.0, 1.0);
            let size = 500.0 / camera.slope(1.0)[1];
            camera.distance = size / pixels;
            model.parts[0].detail(&multiply(&camera.view(1.0), &model.level), size, camera.clip()[0], 1.3)
        };
        // The coarser triangles are two and four steps wide.
        assert_eq!([1.0, 0.5, 0.2].map(|pixels| detail(pixels, 20.0)), [Some(0), Some(1), Some(2)]);
        assert_eq!(detail(1.0, 5000.0), None, "far beside the picture");
    }

    fn card() -> (wgpu::Device, wgpu::Queue) {
        // Loading the driver twice at the same moment can fail.
        static OPENING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one_at_a_time = OPENING.lock();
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
            scene.model = what.map(|surface| Arc::new(Shelf::default().take(&device, &queue, &plate(surface)).unwrap()));
            scene.show(Some(&seen));
            let marking = what.is_some();
            scene.draw(&Look { camera: &camera, colours, size, live: Some(&place), marking, grid: true, floor: 0.0, used: [100.0, 1000.0], scanner: Some((&place, false)), enough: 1.3 });
            let found = scene.pick([320.0, 200.0], &camera).expect("something in the middle");
            assert!((found[2] - height).abs() < 0.5, "{what:?} {found:?}");
            assert!(scene.pick([1.0, 1.0], &camera).is_none());
        }
        // The same without perspective, and with the half left out that the middle is in.
        let flat = Camera { flat: true, ..camera };
        for (cut, there) in [(WHOLE, true), ([1.0, 0.0, 0.0, 90.0], false), ([-1.0, 0.0, 0.0, -90.0], true)] {
            scene.cut = cut;
            scene.draw(&Look { camera: &flat, colours: Colours::Plain, size, live: None, marking: false, grid: false, floor: 0.0, used: [0.0, 1000.0], scanner: None, enough: 1.3 });
            let found = scene.pick([320.0, 200.0], &flat);
            assert_eq!(found.is_some(), there, "{cut:?}");
            assert!(found.is_none_or(|p| length(crate::camera::add(p, middle, -1.0)) < 2.0), "{found:?}");
        }
        scene.cut = WHOLE;
        // A small picture aside leaves the shown one as it is.
        let aside = scene.snap(&Look { camera: &camera, colours: Colours::Plain, size: [150, 100], live: None, marking: false, grid: false, floor: 0.0, used: [0.0, 1000.0], scanner: None, enough: 1.3 }).unwrap();
        assert_eq!((aside.size, scene.picture().unwrap().1), ([150, 100], size));
        assert!(aside[(75, 50)] != aside[(0, 0)], "the plate is in the middle");
        // What is outside of the box is red, which is half of the plate here.
        let whole = Look { camera: &flat, colours: Colours::Plain, size: [150, 100], live: None, marking: false, grid: false, floor: 0.0, used: [0.0, 1000.0], scanner: None, enough: 1.3 };
        let red = |scene: &mut Scene| { let c = scene.aside(&whole).unwrap()[(75, 50)]; c.r() > c.g() + 40 };
        for (at, outside) in [(middle[0] + 10.0, true), (middle[0] - 10.0, false)] {
            scene.crop = [[at + 500.0, 0.0, 0.0, 1.0], [500.0, 1e5, 1e5, 0.0]];
            assert_eq!(red(&mut scene), outside, "{at}");
        }
        scene.crop = crate::crop::NOTHING;
        assert!(!red(&mut scene));
        // Close up the points are far apart; the nearest one still counts.
        camera = Camera::framed((0.3, 0.9), middle, 40.0, 1.6);
        scene.draw(&Look { camera: &camera, colours: Colours::Plain, size, live: None, marking: false, grid: false, floor: 0.0, used: [0.0, 1000.0], scanner: None, enough: 1.3 });
        let found = scene.pick([321.0, 201.0], &camera).expect("a point close by");
        assert!(length(crate::camera::add(found, middle, -1.0)) < 2.0, "{found:?}");
        scene.show(None);
        scene.model = None;
        scene.draw(&Look { camera: &camera, colours: Colours::Quality, size: [300, 200], live: None, marking: false, grid: true, floor: 0.0, used: [0.0, 1000.0], scanner: None, enough: 1.3 });
        assert!(scene.pick([150.0, 100.0], &camera).is_none());
    }

    #[test]
    fn several_scans_are_drawn_each_where_it_lies() {
        let (device, queue) = card();
        let mut scene = Scene::new(&device, &queue);
        let take = |surface, aside: f64| {
            let mut m = Shelf::default().take(&device, &queue, &plate(surface)).unwrap();
            m.level[12] += aside;
            m.bounds = Some([[aside, 0.0, 50.0], [aside + 200.0, 200.0, 50.0]]);
            Arc::new(m)
        };
        scene.model = Some(take(true, 0.0));
        scene.beside(vec![(take(true, 400.0), Lay::Alone), (take(false, -400.0), Lay::Alone)]);
        let camera = Camera::framed((0.0, 1.2), [100.0, 100.0, 50.0], 700.0, 1.6);
        let found = |scene: &mut Scene, x: f64| {
            scene.draw(&Look { camera: &camera, colours: Colours::Plain, size: [640, 400], live: None, marking: false, grid: false, floor: 0.0, used: [0.0, 1000.0], scanner: None, enough: 0.0 });
            let (m, at) = (camera.view(1.6), [x, 100.0, 50.0, 1.0]);
            let [a, b, w] = [0, 1, 3].map(|row| (0..4).map(|k| m[k * 4 + row] * at[k]).sum::<f64>());
            let p = [(a / w + 1.0) * 320.0, (1.0 - b / w) * 200.0];
            scene.pick(p, &camera).is_some_and(|f| length(crate::camera::add(f, [x, 100.0, 50.0], -1.0)) < 6.0)
        };
        assert_eq!([100.0, 500.0, -300.0, 300.0].map(|x| found(&mut scene, x)), [true, true, true, false]);
        scene.alone = true;
        assert_eq!([100.0, 500.0, -300.0].map(|x| found(&mut scene, x)), [true, false, false]);
        assert!(scene.bounds_beside().is_some_and(|[a, b]| a[0] < -350.0 && b[0] > 550.0));
        // One that was put in place goes with the one it lies on, not as it stands by itself.
        scene.alone = false;
        let aside = std::array::from_fn(|i| match i { 12 => 300.0, i if i % 5 == 0 => 1.0, _ => 0.0 });
        let other = take(true, -400.0);
        for lay in [Lay::On(aside), Lay::In(multiply(&scene.model.as_ref().unwrap().level, &aside))] {
            scene.beside(vec![(other.clone(), lay)]);
            assert_eq!([100.0, 400.0, -300.0].map(|x| found(&mut scene, x)), [true, true, false]);
            assert!(scene.bounds_beside().is_some_and(|[a, b]| a[0] > 250.0 && b[0] > 450.0 && b[0] < 650.0));
        }
    }

    #[test]
    fn marks_behind_the_model_are_hidden() {
        let (device, queue) = card();
        let mut scene = Scene::new(&device, &queue);
        // The plate is 50 mm up. A sticker and a tag lie on it, and the same 30 mm below.
        let mut model = Shelf::default().take(&device, &queue, &plate(true)).unwrap();
        let sticker = |z: f64| Spot { at: vec![[100.0, 100.0, z]], facing: [0.0, 0.0, 1.0], radius: 5.0, id: None, known: true };
        let tag = |z: f64| Spot { at: vec![[90.0, 90.0, z], [110.0, 90.0, z], [110.0, 110.0, z], [90.0, 110.0, z]], facing: [0.0, 0.0, 1.0], radius: 0.0, id: Some(1), known: true };
        model.spots = vec![sticker(50.0), sticker(20.0), tag(50.0), tag(20.0)];
        // Seen a moment later, not quite in the same places and in another order.
        let now = [tag(19.0), sticker(51.0), sticker(21.0)];
        scene.model = Some(Arc::new(model));
        let mut look = |pitch: f64| {
            let camera = Camera::framed((0.3, pitch), [100.0, 100.0, 50.0], 80.0, 1.6);
            scene.draw(&Look { camera: &camera, colours: Colours::Plain, size: [640, 400], live: None, marking: false, grid: false, floor: 0.0, used: [0.0, 1000.0], scanner: None, enough: 1.3 });
            let started = std::time::Instant::now();
            while scene.look_at_marks(&now) {
                assert!(started.elapsed().as_secs() < 60, "no answer");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!([sticker(50.0), sticker(20.0), tag(20.0)].map(|s| scene.hidden_now.near(&s)), [false, pitch > 0.0, pitch > 0.0]);
            [0, 1, 2, 3].map(|k| scene.hidden.is(k))
        };
        assert_eq!(look(0.9), [false, true, false, true], "from above");
        assert_eq!(look(-0.9), [false; 4], "from below");
        assert_eq!(look(0.9), [false, true, false, true], "from above again");
    }

    #[test]
    fn measures_from_press_to_press() {
        let (device, queue) = card();
        let mut scene = Scene::new(&device, &queue);
        let model = Arc::new(Shelf::default().take(&device, &queue, &plate(true)).unwrap());
        scene.model = Some(model.clone());
        let mut view = crate::view::View::new();
        view.join(true);
        view.set_model(Some(model.clone()), 0.0);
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

        // Places on two scans: one counts only for the model that was on the screen.
        view.pick_up(Some(crate::view::Tool::Match));
        let at = view.on_screen([60.0, 60.0, 50.0]).unwrap();
        let moved = |x: f32| egui::Event::PointerMoved(at + egui::vec2(x, 0.0));
        let click = || vec![moved(0.0), button(at, true), button(at, false)];
        frame(&mut view, click());
        assert!(view.pressed.take().is_some() && view.shown());
        view.set_model(Some(model.clone()), 100.0);
        assert!(!view.shown());
        frame(&mut view, click());
        assert!(view.pressed.take().is_none() && view.shown(), "the picture was still that of the model before");
        // Held down while the model changes.
        frame(&mut view, vec![moved(0.0), button(at, true)]);
        view.set_model(Some(model), 100.0);
        frame(&mut view, vec![button(at, false)]);
        assert!(view.pressed.take().is_none());
        // A drag that ends where it began turned the view.
        frame(&mut view, vec![moved(0.0), button(at, true)]);
        frame(&mut view, vec![moved(30.0)]);
        frame(&mut view, vec![moved(0.0), button(at, false)]);
        assert!(view.pressed.take().is_none());
    }

    /// Run by hand: how long the card takes for 7 million corners on a big screen.
    #[test]
    #[ignore = "a measurement"]
    fn how_fast_a_big_model_is_drawn() {
        let (device, queue) = card();
        let mut scene = Scene::new(&device, &queue);
        let wave = |x: u32, y: u32| 4000 + (((x as f32 / 2160.0).sin() + (y as f32 / 1680.0).cos()) * 900.0) as u32;
        for surface in [true, false] {
            let big = sheet(surface, 41, 64, 24, wave);
            let before = std::time::Instant::now();
            scene.model = Some(Arc::new(Shelf::default().take(&device, &queue, &big).unwrap()));
            let count = |f: fn(&Patch) -> usize| big.patches.iter().map(f).sum::<usize>();
            println!("{} corners, {} triangles, loaded in {:.0?}", count(|p| p.corners.len()), count(|p| p.triangles[0].len()), before.elapsed());
            let mut times: Vec<_> = (0..100)
                .map(|k| {
                    let camera = Camera::framed((f64::from(k) * 0.06, 0.7), [1000.0, 1000.0, 125.0], 900.0, 1.6);
                    let start = std::time::Instant::now();
                    scene.draw(&Look { camera: &camera, colours: Colours::Quality, size: [2880, 1800], live: None, marking: false, grid: true, floor: 0.0, used: [0.0, 1000.0], scanner: None, enough: 1.3 });
                    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                    start.elapsed()
                })
                .collect();
            times.sort_unstable();
            println!("a picture of 2880 x 1800: usually {:.1?}, 1 in 100 {:.1?}", times[50], times[99]);
        }
    }

    /// Only the sheet, with what was not scanned well enough.
    #[test]
    fn what_is_missing_is_marked() {
        let (device, queue) = card();
        let mut scene = Scene::new(&device, &queue);
        // Lies well above the grid, and each of its corners was seen `times` times.
        let mut shown = |times: u32, pitch: f64, lacking: bool, about: [[f64; 4]; 2]| {
            let mut flat = sheet(true, 1, 32, 32, |_, _| 32 * 50);
            flat.patches.iter_mut().flat_map(|p| &mut p.corners).for_each(|c| c[3] = c[3] & !0xff | times * 4);
            scene.model = Some(Arc::new(Shelf::default().take(&device, &queue, &flat).unwrap()));
            (scene.lacking, scene.about) = (lacking, about);
            let camera = Camera::framed((0.0, pitch), [16.0, 16.0, 50.0], 10.0, 1.0);
            let picture = scene.aside(&Look { camera: &camera, colours: Colours::Plain, size: [64, 64], live: None, marking: false, grid: false, floor: 0.0, used: [0.0, 1000.0], scanner: None, enough: 1.3 }).unwrap();
            // Over the stripes.
            let all = picture.pixels.iter().fold([0; 3], |sum, c| [sum[0] + u32::from(c.r()), sum[1] + u32::from(c.g()), sum[2] + u32::from(c.b())]);
            all.map(|v| v as f64 / picture.pixels.len() as f64)
        };
        let (above, below, all) = (1.2, -1.2, [[0.0; 4]; 2]);
        let plain = shown(1, above, false, all);
        let differs = |a: [f64; 3]| (0..3).any(|k| (a[k] - plain[k]).abs() > 8.0);
        assert!(!differs(shown(40, above, true, all)), "seen well, it is as it was");
        let little = shown(1, above, true, all);
        assert!(little[0] > little[1] * 1.2 && little[1] > little[2] * 1.5, "orange {little:?}");
        let inside = shown(40, below, true, all);
        assert!(inside[0] > 2.5 * inside[1] && inside[0] > 2.5 * inside[2], "red {inside:?}");
        // The room is not marked, but for what the scanner is pointed at.
        let far = [900.0, 0.0, 50.0, 100.0];
        assert!(!differs(shown(1, above, true, [far, [0.0; 4]])));
        assert!(differs(shown(1, above, true, [far, [16.0, 16.0, 50.0, 100.0]])));
    }

    #[test]
    fn the_grid_grows_with_the_distance() {
        assert_eq!([30.0, 300.0, 26000.0].map(grid_step), [1.0, 10.0, 1000.0]);
    }
}
