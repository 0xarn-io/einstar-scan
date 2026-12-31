//! The scanned space on the graphics card: blends depth images into a grid of distances
//! and finds the surface in it. The computing is in `volume.wgsl`.

use wgpu::BufferUsages as Use;

use crate::calibration::Camera;
use crate::gpu::{bytes, floats, Card};
use crate::track::Pose;

/// Bricks of 8 x 8 x 8 grid points along each side.
const BRICKS: usize = 256;
/// Grid points along each side.
pub const GRID: usize = BRICKS * 8;
/// Mesh corners are given in this many parts of the grid spacing.
pub const PARTS: usize = 32;
/// Most bricks that can hold a surface: as many as the card has room for, 4 GB, 2 GB or
/// 1 GB of memory. With the smallest, there is room for a few square metres at 1 mm.
const POOLS: [usize; 3] = [(1 << 19) - ROW, 1 << 18, 1 << 17];
/// Bricks per row of workgroups; each brick takes two groups.
const ROW: usize = 256;
/// Every how many depth pixels a ray is cast.
pub const RAY_STEP: usize = 2;
/// Most mesh corners.
const CORNERS: usize = 8_000_000;
const PARAMS: usize = 256;

/// One mesh corner, packed as `find_corners` in the shader describes.
pub type Corner = [u32; 4];

/// A colour picture, 3 bytes per pixel, and the camera that took it.
pub struct Picture<'a> {
    pub size: (usize, usize),
    pub rgb: &'a [u8],
    pub camera: &'a Camera,
}

/// The model as seen from one place: surface point and normal per ray, or none.
pub struct Sight {
    pub from: Pose,
    pub size: (usize, usize),
    /// Every how many pixels of a depth image there is a ray.
    pub step: usize,
    pub hits: Vec<Option<([f32; 3], [f32; 3])>>,
}

impl Sight {
    /// The same, when everything is moved by `pose`.
    pub fn moved(&self, pose: &Pose) -> Sight {
        let turn = pose.r.map(|row| row.map(|v| v as f32));
        let shift = pose.t.map(|v| v as f32);
        let mul = |v: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| turn[i][0] * v[0] + turn[i][1] * v[1] + turn[i][2] * v[2]) };
        let hits = self.hits.iter().map(|hit| {
            hit.map(|(p, n)| {
                let p = mul(p);
                (std::array::from_fn(|k| p[k] + shift[k]), mul(n))
            })
        });
        Sight { from: pose.after(&self.from), size: self.size, step: self.step, hits: hits.collect() }
    }
}

pub struct Volume {
    card: Card,
    size: (usize, usize),
    /// Of the depth images: focal length and centre.
    pub lens: [f64; 3],
    /// Grid spacing in mm.
    pub spacing: f64,
    /// There was no room for all of the model.
    pub full: bool,
    pool: usize,
    params: wgpu::Buffer,
    depth: wgpu::Buffer,
    facing: wgpu::Buffer,
    colors: wgpu::Buffer,
    cells: wgpu::Buffer,
    tints: wgpu::Buffer,
    seen: wgpu::Buffer,
    corners: wgpu::Buffer,
    /// What is found and which bricks are taken; see `Store` in the shader.
    store: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    reserve: wgpu::ComputePipeline,
    blend: wgpu::ComputePipeline,
    cast: wgpu::ComputePipeline,
    find: wgpu::ComputePipeline,
}

impl Volume {
    /// `size` is of the depth images; `picture` is the most colour pixels.
    pub fn new(card: &Card, size: (usize, usize), picture: usize, spacing: f64) -> Result<Self, String> {
        let pixels = size.0 * size.1;
        let params = card.buffer(PARAMS, Use::UNIFORM | Use::COPY_DST);
        let depth = card.buffer(pixels * 4, Use::STORAGE | Use::COPY_DST);
        let facing = card.buffer(pixels * 4, Use::STORAGE | Use::COPY_DST);
        let colors = card.buffer(picture * 4, Use::STORAGE | Use::COPY_DST);
        let (pool, [cells, tints]) = POOLS
            .into_iter()
            .find_map(|pool| Some((pool, card.try_buffers(pool * 512 * 4, Use::STORAGE | Use::COPY_DST)?)))
            .ok_or("the graphics card has too little free memory")?;
        let rays = size.0.div_ceil(RAY_STEP) * size.1.div_ceil(RAY_STEP);
        let seen = card.buffer(rays * 32, Use::STORAGE | Use::COPY_SRC);
        let corners = card.buffer(CORNERS * 16, Use::STORAGE | Use::COPY_SRC);
        let store = card.buffer(8 + pool * 4 + BRICKS.pow(3) * 4, Use::STORAGE | Use::COPY_SRC | Use::COPY_DST);
        let source = format!("const BRICKS: u32 = {BRICKS}u;\nconst POOL: u32 = {pool}u;\nconst ROW: u32 = {ROW}u;\n{}", include_str!("volume.wgsl"));
        let (bindings, [reserve, blend, cast, find]) = card.kernels(
            source,
            (&params, PARAMS as u64),
            &[&depth, &facing, &colors, &cells, &tints, &seen, &corners, &store],
            3,
            ["reserve", "blend", "cast_rays", "find_corners"],
        );
        card.check()?;
        Ok(Volume {
            card: card.clone(),
            size,
            lens: [1.0, 0.0, 0.0],
            spacing,
            full: false,
            pool,
            params,
            depth,
            facing,
            colors,
            cells,
            tints,
            seen,
            corners,
            store,
            bindings,
            reserve,
            blend,
            cast,
            find,
        })
    }

    /// Length of a side in mm.
    pub fn side(&self) -> f64 {
        (GRID - 1) as f64 * self.spacing
    }

    /// Distances up to this far from a surface are kept, in mm.
    fn cut(&self) -> f64 {
        (4.0 * self.spacing).max(3.0)
    }

    pub fn clear(&mut self) {
        self.full = false;
        let mut commands = self.card.device.create_command_encoder(&Default::default());
        commands.clear_buffer(&self.cells, 0, None);
        commands.clear_buffer(&self.tints, 0, None);
        commands.clear_buffer(&self.store, 0, None);
        self.card.queue.submit([commands.finish()]);
    }

    /// Workgroups that go through all bricks.
    fn all_bricks(&self) -> [usize; 3] {
        [2 * ROW, self.pool / ROW, 1]
    }

    fn rays(&self) -> (usize, usize) {
        (self.size.0.div_ceil(RAY_STEP), self.size.1.div_ceil(RAY_STEP))
    }

    fn set(&self, pose: &Pose, least: f64, picture: Option<&Picture>) {
        let mut p: Vec<f32> = Vec::with_capacity(PARAMS / 4);
        p.extend(pose.columns());
        let (to_color, lens, dist, size) = match picture {
            Some(p) => {
                let c = p.camera;
                (Pose { r: c.r, t: c.t }, [c.fx, c.fy, c.cx, c.cy], c.dist, p.size)
            }
            None => (Pose::default(), [1.0; 4], [0.0; 5], (0, 0)),
        };
        p.extend(to_color.columns());
        p.extend([self.lens[0], self.lens[1], self.lens[2], self.cut()].map(|v| v as f32));
        p.extend(lens.map(|v| v as f32));
        p.extend(dist[..4].iter().map(|&v| v as f32));
        p.extend([dist[4], self.spacing, least, 0.0].map(|v| v as f32));
        let mut data = bytes(&p);
        let rays = self.rays();
        for v in [self.size.0, self.size.1, size.0, size.1, rays.0, rays.1, RAY_STEP, CORNERS] {
            data.extend((v as u32).to_le_bytes());
        }
        data.resize(PARAMS, 0);
        self.card.queue.write_buffer(&self.params, 0, &data);
    }

    fn pass(&self, steps: &[(&wgpu::ComputePipeline, [usize; 3])]) -> wgpu::CommandEncoder {
        let mut commands = self.card.device.create_command_encoder(&Default::default());
        let mut pass = commands.begin_compute_pass(&Default::default());
        pass.set_bind_group(0, &self.bindings, &[0]);
        for (pipeline, [x, y, z]) in steps {
            pass.set_pipeline(pipeline);
            pass.dispatch_workgroups(*x as u32, *y as u32, *z as u32);
        }
        drop(pass);
        commands
    }

    /// Blends in a depth image taken from `pose`. `facing` is how squarely each pixel
    /// was seen; pixels with 0 are left out.
    pub fn blend(&self, pose: &Pose, depth: &[f32], facing: &[f32], picture: Option<&Picture>) -> Result<(), String> {
        self.set(&pose.inverse(), 0.0, picture);
        self.card.queue.write_buffer(&self.depth, 0, &bytes(depth));
        self.card.queue.write_buffer(&self.facing, 0, &bytes(facing));
        if let Some(p) = picture {
            let rgba: Vec<u8> = p.rgb.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect();
            self.card.queue.write_buffer(&self.colors, 0, &rgba);
        }
        let commands = self.pass(&[(&self.reserve, [self.size.0.div_ceil(8), self.size.1.div_ceil(8), 1]), (&self.blend, self.all_bricks())]);
        self.card.queue.submit([commands.finish()]);
        self.card.check()
    }

    /// What the scanner would see of the model from `pose`.
    pub fn look(&self, pose: &Pose) -> Result<Sight, String> {
        self.set(pose, 0.0, None);
        let size = self.rays();
        let commands = self.pass(&[(&self.cast, [size.0.div_ceil(8), size.1.div_ceil(8), 1])]);
        let hits = self.card.fetch(commands, &self.seen, size.0 * size.1 * 32, |data| {
            data.chunks_exact(32)
                .map(|b| {
                    let v: Vec<f32> = floats(b).collect();
                    (v[3] > 0.0).then(|| ([v[0], v[1], v[2]], [v[4], v[5], v[6]]))
                })
                .collect()
        })?;
        Ok(Sight { from: *pose, size, step: RAY_STEP, hits })
    }

    pub fn wait(&self) -> Result<(), String> {
        self.card.wait()
    }

    /// The mesh corners, where the grid was seen with at least the weight `least`.
    pub fn corners(&mut self, least: f64) -> Result<Vec<Corner>, String> {
        self.set(&Pose::default(), least, None);
        self.card.queue.write_buffer(&self.store, 0, &[0; 4]);
        let commands = self.pass(&[(&self.find, self.all_bricks())]);
        let [found, used] = self.card.fetch(commands, &self.store, 8, |b| [0, 4].map(|i| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize))?;
        self.full = found > CORNERS || used > self.pool;
        if found == 0 {
            return Ok(Vec::new());
        }
        let commands = self.card.device.create_command_encoder(&Default::default());
        self.card.fetch(commands, &self.corners, found.min(CORNERS) * 16, |data| {
            data.chunks_exact(16).map(|b| std::array::from_fn(|i| u32::from_le_bytes(b[i * 4..][..4].try_into().unwrap()))).collect()
        })
    }
}
