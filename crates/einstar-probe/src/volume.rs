//! The scanned space on the graphics card: blends depth images into a grid of distances
//! and finds the surface in it. The computing is in `volume.wgsl`.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use rayon::prelude::*;
use wgpu::BufferUsages as Use;

use crate::calibration::Camera;
use crate::gpu::{bytes, floats, Card};
use crate::track::Pose;

/// Bricks of 8 x 8 x 8 grid points along each side of a tile. The surface is fetched tile by
/// tile, those that changed, and memory for the places of bricks is taken tile by tile.
const TILE_BRICKS: usize = 8;
/// Grid steps along each side of a tile.
pub const TILE: usize = TILE_BRICKS * 8;
/// Tiles along each side: 4 m at 0.5 mm.
pub const TILES: usize = 128;
/// Grid points along each side.
pub const GRID: usize = TILES * TILE;
/// Mesh corners are given in this many parts of the grid spacing.
pub const PARTS: usize = 32;
/// Bricks per pool, 4 KB each: 1 GB, or half of that on cards with little memory. More pools
/// are added while the model grows.
const CHUNKS: [usize; 2] = [1 << 18, 1 << 17];
/// Most pools.
const POOLS: usize = 8;
/// So many bytes are taken with half of `SPARE` left, and also when nothing tells how much there is.
const FIRST: usize = 2 << 30;
/// Memory that has to stay free for the screen and other programs when another one is added.
const SPARE: u64 = 1 << 30;
const MOMENT: std::time::Duration = std::time::Duration::from_millis(300);
/// Most tiles that can have bricks.
const BLOCKS: usize = 1 << 15;
/// Bricks per row of workgroups; each brick takes two groups.
const ROW: usize = 256;
/// Every how many depth pixels a ray is cast.
pub const RAY_STEP: usize = 2;
/// Most mesh corners fetched in one go, and most bricks that can be sorted into a coarser grid.
const CORNERS: usize = POOLS * CHUNKS[0];
/// Where things are in the store, in bytes: the counts, the workgroups that go through the
/// bricks chosen, the marks of the changed tiles and of those with new surface, the lists of
/// bricks and the places of tiles.
const COUNTS: usize = 20;
const GROUPS: usize = 20;
const MARKS: usize = 32;
const LISTS: usize = MARKS + TILES.pow(3) / 4;
const PARAMS: usize = 272;
/// About so many changed tiles are fetched in one go, unless more have new surface, and the
/// others wait for this many goes at most. The simulated table is small.
const AT_ONCE: usize = if cfg!(test) { 4 } else { 48 };
const MOST_TURNS: usize = 8;

/// One mesh corner, packed as `find_corners` in the shader describes.
pub type Corner = [u32; 4];
/// Asks a second time a moment later if the answer is no.
fn again(ask: impl Fn() -> bool) -> bool {
    ask() || {
        std::thread::sleep(MOMENT);
        ask()
    }
}

/// The surface by the number of the tile, the corners of each sorted by `cube_id`.
pub type Tiles = BTreeMap<u32, Arc<Vec<Corner>>>;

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
    /// How often there was no room left and the grid was made coarser.
    pub coarser: u32,
    /// That was, at least once, because the card had no more memory to give, not because the model
    /// is too big.
    pub short: bool,
    /// Something was beyond the sides of the grid.
    pub outside: bool,
    /// Takes grid space to the levelled space, and the height there from which on the surface is
    /// wanted. What lies lower gets no bricks, but still shows what is empty.
    pub above: Option<(Pose, f64)>,
    /// The surface as last fetched, how many tiles had changed then, whether some of those
    /// still wait, and whose turn it was.
    tiles: Tiles,
    changed: usize,
    pub behind: bool,
    turn: usize,
    /// Corners found the last time.
    found: usize,
    /// Bricks taken, and how many a pool has.
    used: usize,
    chunk: usize,
    /// Distances and weights, then colours, of all bricks. For those not there yet a stand-in.
    pools: Vec<wgpu::Buffer>,
    stand_in: wgpu::Buffer,
    /// Most pools the card can work with.
    most: usize,
    params: wgpu::Buffer,
    depth: wgpu::Buffer,
    facing: wgpu::Buffer,
    colors: wgpu::Buffer,
    seen: wgpu::Buffer,
    corners: wgpu::Buffer,
    /// What is found and which bricks are taken; see `Store` in the shader.
    store: wgpu::Buffer,
    groups: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    steps: Steps,
}

struct Steps {
    open: wgpu::ComputePipeline,
    reserve: wgpu::ComputePipeline,
    pick_seen: wgpu::ComputePipeline,
    blend: wgpu::ComputePipeline,
    cast: wgpu::ComputePipeline,
    pick_wanted: wgpu::ComputePipeline,
    count: wgpu::ComputePipeline,
    find: wgpu::ComputePipeline,
    /// To a coarser grid, in this order.
    list_coarser: wgpu::ComputePipeline,
    fill_coarser: wgpu::ComputePipeline,
    empty_free: wgpu::ComputePipeline,
    list_again: wgpu::ComputePipeline,
    enter_again: wgpu::ComputePipeline,
}

/// The shader's way to the pools, each with the distances of all its bricks before their colours.
fn pools_source(chunk: usize, most: usize) -> String {
    let (cells, shift) = (chunk * 512, (chunk * 512).trailing_zeros());
    let each = |line: &dyn Fn(usize) -> String| (0..most).map(line).collect::<String>();
    let read = |name: &str, more: &str| {
        let cases = each(&|k| format!("case {k}u: {{ return pool{k}[at{more}]; }}\n"));
        format!("fn {name}(i: u32) -> u32 {{\nlet at = i & {}u;\nswitch i >> {shift}u {{\n{cases}default: {{ return 0u; }}\n}}\n}}\n", cells - 1)
    };
    let write = |name: &str, more: &str| {
        let cases = each(&|k| format!("case {k}u: {{ pool{k}[at{more}] = v; }}\n"));
        format!("fn {name}(i: u32, v: u32) {{\nlet at = i & {}u;\nswitch i >> {shift}u {{\n{cases}default: {{}}\n}}\n}}\n", cells - 1)
    };
    let more = format!(" + {cells}u");
    each(&|k| format!("@group(0) @binding({}) var<storage, read_write> pool{k}: array<u32>;\n", 7 + k))
        + &read("value_at", "") + &write("put_value", "") + &read("tint_at", &more) + &write("put_tint", &more)
}

impl Volume {
    /// `size` is of the depth images; `picture` is the most colour pixels.
    pub fn new(card: &Card, size: (usize, usize), picture: usize, spacing: f64) -> Result<Self, String> {
        Self::with(card, size, picture, spacing, &CHUNKS, POOLS)
    }

    fn with(card: &Card, size: (usize, usize), picture: usize, spacing: f64, chunks: &[usize], pools: usize) -> Result<Self, String> {
        let pixels = size.0 * size.1;
        let params = card.buffer(PARAMS, Use::UNIFORM | Use::COPY_DST);
        let depth = card.buffer(pixels * 4, Use::STORAGE | Use::COPY_DST);
        let facing = card.buffer(pixels * 4, Use::STORAGE | Use::COPY_DST);
        let colors = card.buffer(picture * 4, Use::STORAGE | Use::COPY_DST);
        let (chunk, first) = chunks
            .iter()
            .find_map(|&chunk| Some((chunk, card.try_buffer(chunk * 4096, Use::STORAGE | Use::COPY_DST)?)))
            .ok_or("the graphics card has too little free memory")?;
        let most = pools.min((card.device.limits().max_storage_buffers_per_shader_stage as usize).saturating_sub(6)).max(1);
        let rays = size.0.div_ceil(RAY_STEP) * size.1.div_ceil(RAY_STEP);
        let seen = card.buffer(rays * 32, Use::STORAGE | Use::COPY_SRC);
        let corners = card.buffer(CORNERS * 16, Use::STORAGE | Use::COPY_SRC);
        let store = card.buffer(LISTS + CORNERS * 12 + (TILES.pow(3) + BLOCKS * 512) * 4, Use::STORAGE | Use::COPY_SRC | Use::COPY_DST);
        let groups = card.buffer(12, Use::INDIRECT | Use::COPY_DST);
        let stand_in = card.buffer(16, Use::STORAGE);
        let source = format!(
            "const TILES: u32 = {TILES}u;\nconst BLOCKS: u32 = {BLOCKS}u;\nconst MOST: u32 = {CORNERS}u;\nconst ROW: u32 = {ROW}u;\n{}{}",
            pools_source(chunk, most),
            include_str!("volume.wgsl")
        );
        let pools = vec![first];
        let mut buffers = vec![&depth, &facing, &colors, &seen, &corners, &store];
        buffers.extend((0..most).map(|k| pools.get(k).unwrap_or(&stand_in)));
        let (bindings, steps) = card.kernels(
            source,
            (&params, PARAMS as u64),
            &buffers,
            3,
            ["open", "reserve", "pick_seen", "blend", "cast_rays", "pick_wanted", "count_groups", "find_corners", "list_coarser", "fill_coarser", "empty_free", "list_again", "enter_again"],
        );
        let [open, reserve, pick_seen, blend, cast, pick_wanted, count, find, list_coarser, fill_coarser, empty_free, list_again, enter_again] = steps;
        card.check()?;
        Ok(Volume {
            card: card.clone(),
            size,
            lens: [1.0, 0.0, 0.0],
            spacing,
            coarser: 0,
            short: false,
            outside: false,
            above: None,
            tiles: Tiles::new(),
            changed: 0,
            behind: false,
            turn: 0,
            found: 0,
            used: 0,
            chunk,
            pools,
            stand_in,
            most,
            params,
            depth,
            facing,
            colors,
            seen,
            corners,
            store,
            groups,
            bindings,
            steps: Steps { open, reserve, pick_seen, blend, cast, pick_wanted, count, find, list_coarser, fill_coarser, empty_free, list_again, enter_again },
        })
    }

    #[cfg(test)]
    pub fn bricks(&self) -> usize {
        self.used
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
        (self.coarser, self.short, self.outside, self.used) = (0, false, false, 0);
        self.tiles.clear();
        let first = FIRST / (self.chunk * 4096);
        if self.pools.len() > first {
            self.pools.truncate(first);
            self.bind();
        }
        let mut commands = self.card.device.create_command_encoder(&Default::default());
        for buffer in self.pools.iter().chain([&self.store]) {
            commands.clear_buffer(buffer, 0, None);
        }
        self.card.queue.submit([commands.finish()]);
    }

    /// Bricks there is room for now.
    fn room(&self) -> usize {
        self.pools.len() * self.chunk
    }

    /// Whether there is enough memory for a grid beside the one there is.
    pub fn fits(card: &Card) -> bool {
        // Several tests share the card, and would decide this for each other.
        cfg!(test) || card.free().is_none_or(|free| free > (CHUNKS[0] * 4096) as u64 + SPARE / 2)
    }

    /// Whether another pool can be added without taking memory other programs need.
    fn can_grow(&self) -> bool {
        self.pools.len() < self.most && self.card.allows((self.chunk * 4096) as u64) && self.spare()
    }

    /// Whether other programs left enough for another pool.
    fn spare(&self) -> bool {
        let first = self.room() * 4096 < FIRST;
        self.card.free().map_or(first, |free| free > (self.chunk * 4096) as u64 + if first { SPARE / 2 } else { SPARE })
    }

    /// There is little room left and no way to get more.
    pub fn nearly_full(&self) -> bool {
        self.used * 100 > self.room() * 85 && !self.can_grow()
    }

    /// Makes room for more bricks.
    fn grow(&mut self) -> bool {
        // Another program, or the window of this one, may need much for a moment only, and getting
        // coarser lasts.
        let can = self.pools.len() < self.most && again(|| self.can_grow());
        let new = if can { self.card.try_buffer(self.chunk * 4096, Use::STORAGE | Use::COPY_DST) } else { None };
        let grown = new.is_some();
        self.pools.extend(new);
        if grown {
            self.bind();
        }
        grown
    }

    fn bind(&mut self) {
        let mut buffers = vec![&self.depth, &self.facing, &self.colors, &self.seen, &self.corners, &self.store];
        buffers.extend((0..self.most).map(|k| self.pools.get(k).unwrap_or(&self.stand_in)));
        self.bindings = self.card.bind(&self.steps.blend.get_bind_group_layout(0), (&self.params, PARAMS as u64), &buffers);
    }

    /// Makes the grid twice as coarse, which leaves about a quarter of the bricks. All that
    /// was seen so far stays.
    pub fn coarsen(&mut self) -> Result<(), String> {
        let (count, cut) = (self.used, self.cut());
        self.spacing *= 2.0;
        self.coarser += 1;
        self.tiles.clear();
        let shrink = cut / self.cut();
        let each = |bricks: usize| [bricks.div_ceil(64), 1, 1];
        let rows = |bricks: usize| [bricks.min(ROW), bricks.div_ceil(ROW), 1];
        self.set(&Pose::default(), 0.0, None, [0; 4], [count, 0], shrink);
        self.card.queue.write_buffer(&self.store, 12, &[0; 8]);
        let left = self.counts(self.pass(&[(&self.steps.list_coarser, each(count))]))?[3];
        self.set(&Pose::default(), 0.0, None, [0; 4], [count, left], shrink);
        // The workgroups go by whole rows, so these stop by themselves behind the last one.
        let commands = self.pass(&[(&self.steps.fill_coarser, rows(left)), (&self.steps.empty_free, rows(count - left))]);
        self.card.queue.submit([commands.finish()]);
        let mut commands = self.card.device.create_command_encoder(&Default::default());
        commands.clear_buffer(&self.store, MARKS as u64, Some((LISTS - MARKS) as u64));
        commands.clear_buffer(&self.store, (LISTS + CORNERS * 12) as u64, None);
        self.card.queue.submit([commands.finish()]);
        self.card.queue.write_buffer(&self.store, 4, &[left as u32, 0, 0, 0].map(u32::to_le_bytes).concat());
        let commands = self.pass(&[(&self.steps.list_again, each(count)), (&self.steps.enter_again, each(left))]);
        self.card.queue.submit([commands.finish()]);
        self.used = left;
        self.card.wait()
    }

    /// Runs the commands and reads the counts in front of the store.
    fn counts(&self, commands: wgpu::CommandEncoder) -> Result<[usize; 5], String> {
        self.card.fetch(commands, &self.store, COUNTS, |b| std::array::from_fn(|i| u32::from_le_bytes(b[i * 4..][..4].try_into().unwrap()) as usize))
    }

    fn rays(&self) -> (usize, usize) {
        (self.size.0.div_ceil(RAY_STEP), self.size.1.div_ceil(RAY_STEP))
    }

    /// `tiles` are the ones whose surface is wanted: from, to, of how many turns (0 for all
    /// tiles, changed or not) and whose turn.
    /// `coarser` and `shrink` are for `coarsen`.
    fn set(&self, pose: &Pose, least: f64, picture: Option<&Picture>, tiles: [usize; 4], coarser: [usize; 2], shrink: f64) {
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
        p.extend([dist[4], self.spacing, least, shrink].map(|v| v as f32));
        let mut data = bytes(&p);
        let rays = self.rays();
        for v in [self.size.0, self.size.1, size.0, size.1, rays.0, rays.1, RAY_STEP, CORNERS, tiles[0], tiles[1], tiles[2], tiles[3], self.room(), coarser[0], coarser[1], 0] {
            data.extend((v as u32).to_le_bytes());
        }
        let above = self.above.as_ref().map_or([0.0, 0.0, 0.0, 1.0], |(level, low)| [level.r[2][0], level.r[2][1], level.r[2][2], level.t[2] - low]);
        data.extend(bytes(&above.map(|v| v as f32)));
        debug_assert_eq!(data.len(), PARAMS);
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
    pub fn blend(&mut self, pose: &Pose, depth: &[f32], facing: &[f32], picture: Option<&Picture>) -> Result<(), String> {
        self.card.queue.write_buffer(&self.depth, 0, &bytes(depth));
        self.card.queue.write_buffer(&self.facing, 0, &bytes(facing));
        if let Some(p) = picture {
            let rgba: Vec<u8> = p.rgb.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect();
            self.card.queue.write_buffer(&self.colors, 0, &rgba);
        }
        let pixels = [self.size.0.div_ceil(8), self.size.1.div_ceil(8), 1];
        let picked = loop {
            self.set(&pose.inverse(), 0.0, picture, [0; 4], [0; 2], 1.0);
            self.card.queue.write_buffer(&self.store, 12, &[0; 8]);
            let commands = self.pass(&[(&self.steps.open, pixels), (&self.steps.reserve, pixels), (&self.steps.pick_seen, [self.room().div_ceil(64), 1, 1])]);
            let [_, used, blocks, picked, outside] = self.counts(commands)?;
            self.used = used.min(self.room());
            // More than what a few stray pixels show.
            self.outside |= outside * 100 > self.size.0 * self.size.1;
            if used <= self.room() && blocks <= BLOCKS {
                break picked;
            }
            // Those that got no room are counted too.
            self.card.queue.write_buffer(&self.store, 4, &(self.used as u32).to_le_bytes());
            if blocks > BLOCKS || !self.grow() {
                self.short |= blocks <= BLOCKS && self.pools.len() < self.most;
                if let Some(most) = self.card.most.filter(|_| self.short) {
                    eprintln!("The model gets coarser than {} mm: this program may take {} MB of the graphics card.", self.spacing, most >> 20);
                }
                self.coarsen()?;
            }
        };
        let commands = self.pass(&[(&self.steps.blend, [2 * picked.min(ROW), picked.div_ceil(ROW), 1])]);
        self.card.queue.submit([commands.finish()]);
        self.card.check()
    }

    /// What the scanner would see of the model from `pose`. With `smooth` the surface directions
    /// are taken over at least 1 mm: a finer model then agrees more where it is right.
    pub fn look(&self, pose: &Pose, smooth: bool) -> Result<Sight, String> {
        self.set(pose, 0.0, None, [usize::from(smooth), 0, 0, 0], [0; 2], 1.0);
        let size = self.rays();
        let commands = self.pass(&[(&self.steps.cast, [size.0.div_ceil(8), size.1.div_ceil(8), 1])]);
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

    /// The surface tile by tile, where the grid was seen with at least the weight `least`.
    /// Only tiles that changed are fetched; the others are the same as the last time. When many
    /// did and not `all` are wanted, those that only got more exact take turns; `behind` tells
    /// whether some still wait.
    pub fn tiles(&mut self, least: f64, all: bool) -> Result<Tiles, String> {
        let turns = if all || self.tiles.is_empty() { 1 } else { self.changed.div_ceil(AT_ONCE).next_power_of_two().min(MOST_TURNS) };
        self.turn += 1;
        let turn = self.turn % turns;
        let (marks, corners) = self.find(least, turns, turn)?;
        let (changed, fresh) = marks.split_at(marks.len() / 2);
        self.changed = changed.iter().map(|m| m.count_ones() as usize).sum();
        let mut marked: Vec<u32> = Vec::new();
        let mut left = changed.to_vec();
        for (i, left) in left.iter_mut().enumerate().filter(|m| *m.1 != 0) {
            for k in (0..32).filter(|k| changed[i] >> k & 1 != 0) {
                let tile = (i * 32 + k) as u32;
                if fresh[i] >> k & 1 != 0 || its_turn(tile, turns, turn) {
                    marked.push(tile);
                    *left &= !(1 << k);
                }
            }
        }
        self.behind = left.iter().any(|m| *m != 0);
        self.card.queue.write_buffer(&self.store, MARKS as u64, &left.iter().flat_map(|m| m.to_le_bytes()).collect::<Vec<u8>>());
        let mut commands = self.card.device.create_command_encoder(&Default::default());
        commands.clear_buffer(&self.store, (MARKS + TILES.pow(3) / 8) as u64, Some((TILES.pow(3) / 8) as u64));
        self.card.queue.submit([commands.finish()]);
        let place: HashMap<u32, usize> = marked.iter().enumerate().map(|(i, tile)| (*tile, i)).collect();
        let mut new: Vec<Vec<Corner>> = vec![Vec::new(); marked.len()];
        // Corners of one brick mostly come one after the other.
        let mut last = (u32::MAX, 0);
        for c in corners {
            let tile = tile_of(cube(&c));
            if tile != last.0 {
                last = (tile, place[&tile]);
            }
            new[last.1].push(c);
        }
        new.par_iter_mut().for_each(|t| t.sort_unstable_by_key(cube_id));
        for (tile, mut corners) in marked.into_iter().zip(new) {
            corners.shrink_to_fit();
            if corners.is_empty() {
                self.tiles.remove(&tile);
            } else if self.tiles.get(&tile).is_none_or(|old| **old != corners) {
                self.tiles.insert(tile, Arc::new(corners));
            }
        }
        Ok(self.tiles.clone())
    }

    /// All mesh corners, where the grid was seen with at least the weight `least`.
    pub fn corners(&mut self, least: f64) -> Result<Vec<Corner>, String> {
        let mut corners = self.find(least, 0, 0)?.1;
        corners.par_sort_unstable_by_key(cube_id);
        Ok(corners)
    }

    /// Finds the corners of all tiles (0 `turns`) or of the changed ones whose turn it is.
    /// Also returns the marks of all that changed and of those with new surface.
    fn find(&mut self, least: f64, turns: usize, turn: usize) -> Result<(Vec<u32>, Vec<Corner>), String> {
        let mut corners = Vec::new();
        let mut marked = None;
        let mut left = vec![0..TILES.pow(3)];
        while let Some(tiles) = left.pop() {
            self.set(&Pose::default(), least, None, [tiles.start, tiles.end, turns, turn], [0; 2], 1.0);
            self.card.queue.write_buffer(&self.store, 0, &[0; 4]);
            self.card.queue.write_buffer(&self.store, 12, &[0; 4]);
            let mut commands = self.pass(&[(&self.steps.pick_wanted, [self.used.div_ceil(64), 1, 1]), (&self.steps.count, [1; 3])]);
            commands.copy_buffer_to_buffer(&self.store, GROUPS as u64, &self.groups, 0, 12);
            let mut pass = commands.begin_compute_pass(&Default::default());
            pass.set_bind_group(0, &self.bindings, &[0]);
            pass.set_pipeline(&self.steps.find);
            pass.dispatch_workgroups_indirect(&self.groups, 0);
            drop(pass);
            // Mostly about as many as the last time, which come along at once.
            let guess = (self.found + self.found / 4).min(1 << 19);
            let before = corners.len();
            let (found, marks) = self.card.fetch_both(commands, [(&self.store, LISTS), (&self.corners, guess * 16)], |b| {
                let word = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
                let found = word(&b[..4]) as usize;
                if found <= guess {
                    corners.extend(b[LISTS..][..found * 16].chunks_exact(16).map(corner));
                }
                (found, b[MARKS..LISTS].chunks_exact(4).map(word).collect::<Vec<u32>>())
            })?;
            self.found = found;
            let marks = marked.get_or_insert(marks);
            if found > CORNERS && tiles.len() > 1 {
                // Too many for one go. Halves with as many tiles to look at.
                let middle = if turns > 0 {
                    let inside: Vec<_> = tiles.clone().filter(|m| marks[m / 32] >> (m % 32) & 1 != 0).collect();
                    inside[inside.len() / 2].max(tiles.start + 1)
                } else {
                    tiles.start.midpoint(tiles.end)
                };
                left.extend([middle..tiles.end, tiles.start..middle]);
                continue;
            }
            if corners.len() == before && found > 0 {
                let commands = self.card.device.create_command_encoder(&Default::default());
                self.card.fetch(commands, &self.corners, found.min(CORNERS) * 16, |data| {
                    corners.extend(data.chunks_exact(16).map(corner));
                })?;
            }
        }
        Ok((marked.unwrap_or_default(), corners))
    }
}

fn corner(b: &[u8]) -> Corner {
    std::array::from_fn(|i| u32::from_le_bytes(b[i * 4..][..4].try_into().unwrap()))
}

/// Whose turn it is, as in the shader.
fn its_turn(tile: u32, turns: usize, turn: usize) -> bool {
    let block = tile & !(3 * (1 + TILES + TILES * TILES) as u32);
    (block.wrapping_mul(0x9e37_79b1) >> 16) as usize % turns == turn
}

/// Every so many corners of all, starting with the first.
pub fn some(tiles: &Tiles, every: usize) -> Vec<Corner> {
    let mut out = Vec::new();
    let mut skip = 0;
    for tile in tiles.values() {
        out.extend(tile.iter().skip(skip).step_by(every));
        skip = (skip + every - tile.len() % every) % every;
    }
    out
}

/// Where a corner is, in parts of the grid spacing.
pub fn steps(c: &Corner) -> [u32; 3] {
    [c[0] & 0xffff | (c[3] >> 8 & 0xff) << 16, c[0] >> 16 | (c[3] >> 16 & 0xff) << 16, c[1] & 0xffff | (c[3] >> 24) << 16]
}

/// Grid cube a corner lies in.
pub fn cube(c: &Corner) -> [u32; 3] {
    steps(c).map(|v| v / PARTS as u32)
}

/// Cubes in the order corners are kept in: by z, then y, then x.
pub fn cube_id(c: &Corner) -> u64 {
    let [x, y, z] = cube(c).map(u64::from);
    z << 32 | y << 16 | x
}

/// Number of the tile a grid cube is in.
pub fn tile_of(cube: [u32; 3]) -> u32 {
    let [x, y, z] = cube.map(|v| v / TILE as u32);
    (z * TILES as u32 + y) * TILES as u32 + x
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::{cores, Live};
    use crate::mesh::position;
    use crate::scan::tests::{photograph, place, scene, start, LENS};
    use crate::scan::PICTURE;
    use crate::track::Surface;

    /// What frames from all around the simulated table give in a volume with these pools,
    /// and how far each corner is from the true surface.
    fn turned(card: &Card, spacing: f64, chunk: usize, pools: usize) -> (Volume, Vec<Corner>, Vec<f64>) {
        let mut volume = Volume::with(card, Live::SIZE, PICTURE.0 * PICTURE.1, spacing, &[chunk], pools).unwrap();
        volume.lens = LENS;
        let middle = Pose { t: [500.0; 3], ..Pose::default() };
        let camera = Camera { fx: 500.0, fy: 500.0, cx: 320.0, cy: 256.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let rgb: Vec<u8> = (0..PICTURE.0 * PICTURE.1 * 3).map(|k| (k / 900 % 200) as u8).collect();
        for i in 0..12 {
            let at = place(f64::from(i) * 30.0);
            let surface = Surface::new(&photograph(&at, true, i), Live::SIZE, LENS, [0.0, 1000.0], cores());
            volume.blend(&middle.after(&at), &surface.depth, &surface.facing, Some(&Picture { size: PICTURE, rgb: &rgb, camera: &camera })).unwrap();
        }
        let corners = volume.corners(1.0).unwrap();
        let tiles = volume.tiles(1.0, true).unwrap();
        assert_eq!(tiles.values().map(|t| t.len()).sum::<usize>(), corners.len());
        let mut off: Vec<f64> = corners.iter().map(|c| scene(middle.inverse().apply(position(c, volume.spacing)), true).abs()).collect();
        off.sort_by(f64::total_cmp);
        (volume, corners, off)
    }

    #[test]
    fn one_bad_answer_does_not_count() {
        let asked = std::cell::Cell::new(0);
        let ask = |right: u32| { asked.set(0); again(|| { asked.set(asked.get() + 1); asked.get() >= right }) };
        assert_eq!([(ask(1), asked.get()), (ask(2), asked.get()), (ask(3), asked.get())], [(true, 1), (true, 2), (false, 2)]);
    }

    #[test]
    fn gets_coarser_instead_of_passing_the_limit() {
        let mut card = Card::open().unwrap();
        let (whole, ..) = turned(&card, 0.5, 1 << 18, 1);
        let small = (whole.used / 6).next_power_of_two();
        drop(whole);
        card.wait().unwrap();
        let Some((_, taken)) = card.memory() else { return };
        // Room for the tables and two or three of the pools.
        let tables = (CORNERS * 28 + (TILES.pow(3) + BLOCKS * 512) * 4) as u64;
        card.most = Some(taken + tables + (small * 4096 * 3) as u64);
        let (held, corners, _) = turned(&card, 0.5, small, 8);
        println!("{} pools of {} MB, {} mm", held.pools.len(), small * 4096 >> 20, held.spacing);
        assert!(held.coarser > 0 && held.pools.len() < 8 && !corners.is_empty());
        // Small buffers come out of bigger blocks.
        let (_, used) = card.memory().unwrap();
        assert!(used < card.most.unwrap() + (256 << 20), "{} MB", used >> 20);
    }

    #[test]
    fn grows_and_then_gets_coarser() {
        let card = Card::open().unwrap();
        let (whole, corners, _) = turned(&card, 0.5, 1 << 18, 1);
        assert_eq!((whole.coarser, whole.pools.len()), (0, 1));
        // The same from many small pools.
        let small = (whole.used / 6).next_power_of_two();
        let (grown, same, _) = turned(&card, 0.5, small, 8);
        println!("{} bricks in {} pools", grown.used, grown.pools.len());
        assert!(grown.coarser == 0 && grown.pools.len() > 2 && grown.used == whole.used && same == corners);
        // Together they would take more of the card than a test may.
        drop((whole, grown));
        // With too few it goes on with 1 mm, and is as good as with 1 mm from the start.
        let (coarser, less, off) = turned(&card, 0.5, small, 2);
        let (_, right, best) = turned(&card, 1.0, 1 << 18, 1);
        let at = |v: &[f64], share: f64| v[(v.len() as f64 * share) as usize];
        println!("{} corners, {:.3} and {:.3} mm off; {} from the start, {:.3} and {:.3}", less.len(), at(&off, 0.5), at(&off, 0.95), right.len(), at(&best, 0.5), at(&best, 0.95));
        assert_eq!((coarser.coarser, coarser.spacing), (1, 1.0));
        assert!(less.len().abs_diff(right.len()) * 50 < right.len());
        assert!(at(&off, 0.5) < at(&best, 0.5) + 0.02 && at(&off, 0.95) < at(&best, 0.95) + 0.05);
        // It looks the same from the scanner too.
        let from = Pose { t: place(40.0).t.map(|v| v + 500.0), ..place(40.0) };
        let seen = coarser.look(&from, false).unwrap();
        let far = seen.hits.iter().flatten().map(|h| scene(h.0.map(|v| f64::from(v) - 500.0), true).abs());
        assert!(far.clone().count() > seen.hits.len() / 2 && far.fold(0.0, f64::max) < 4.0);
        // All places are in use once: what became free has been taken again or is empty.
        assert!(coarser.used <= coarser.room());
    }

    #[test]
    fn tiles_that_changed_are_all_that_changed() {
        let Some(mut scan) = start() else { return };
        let mut turns = 0;
        for i in 0..8u32 {
            // Colours that differ from frame to frame.
            let rgb: Vec<u8> = (0..PICTURE.0 * PICTURE.1 * 3).map(|k| (k as u32 / 700 * (i + 1) * 40) as u8).collect();
            let at = place(f64::from(i) * 12.0);
            let surface = scan.surface(&photograph(&at, true, i), crate::depth::Live::SIZE, crate::scan::tests::LENS, cores()).unwrap();
            scan.place(&surface, Pose { t: at.t.map(|v| v + 400.0), ..at }, Some(&rgb)).unwrap();
            // Now and then two frames before anyone looks.
            if i == 4 {
                continue;
            }
            let mut tiles = scan.tiles(false).unwrap();
            // Mostly more comes while tiles still wait.
            if i % 3 != 2 {
                turns += usize::from(scan.behind());
                continue;
            }
            for _ in 0..MOST_TURNS {
                tiles = scan.tiles(false).unwrap();
            }
            assert!(!scan.behind());
            let all = scan.corners().unwrap();
            let mut joined: Vec<Corner> = tiles.values().flat_map(|t| t.iter().copied()).collect();
            joined.sort_unstable_by_key(cube_id);
            assert!(joined == all && all.len() > 5_000, "frame {i}: {} and {}", joined.len(), all.len());
            assert!(tiles.iter().all(|(n, t)| t.iter().all(|c| tile_of(cube(c)) == *n)));
            // Nothing new: the very same tiles.
            let again = scan.tiles(true).unwrap();
            assert!(again.len() == tiles.len() && again.iter().zip(&tiles).all(|(a, b)| a.0 == b.0 && Arc::ptr_eq(a.1, b.1)));
        }
        assert!(turns > 0, "there were never enough tiles to take turns");
    }
}
