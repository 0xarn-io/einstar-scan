//! The model in parts, for showing it while it grows. A frame changes only what it shows, so
//! only the tiles around that are meshed again, and only parts that came out differently get
//! a new stamp. Whoever shows the model keeps the stamp of the last part it has and takes
//! what is newer.
//!
//! All parts together are the same surface as `Finish::build` makes in one go for the files.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rayon::prelude::*;

use crate::depth::cores;
use crate::finish::{patches, unmatched, Finish};
use crate::markers::Ticked;
use crate::mesh::{position, root, smallest_piece, Mesh};
use crate::placing::sticker;
use crate::stickers::Sticker;
use crate::track::Pose;
use crate::volume::{cube, cube_id, tile_of, Corner, Tiles, TILE, TILES};

/// Most corners in a part with triangles, so that two bytes are enough to number them. The
/// highest number means something else in WebGL.
const MOST: usize = (1 << 16) - 1;
/// Parts a tile can be cut into, and as many again for what fills the holes in it.
const PIECES: u32 = 64;
const NONE: u32 = u32::MAX;
/// The tiles that triangles of a tile can reach into, as steps back along x, y and z.
const BACK: [[u32; 3]; 6] = [[1, 0, 0], [0, 1, 0], [0, 0, 1], [1, 1, 0], [1, 0, 1], [0, 1, 1]];

/// The number of the next model. Those of EXStar count along, so that a later one always has
/// a higher number; see `Joining::first`.
pub fn next_version() -> u64 {
    static VERSION: AtomicU64 = AtomicU64::new(1);
    VERSION.fetch_add(1, Ordering::Relaxed)
}

/// Numbers from here on are for what is only looked at: nothing chosen on it is for the scan.
pub const ASIDE: u64 = 1 << 50;

/// For telling models apart, also from those before the program was last started. No two are
/// the same.
fn now() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_millis() as u64);
    LAST.fetch_max(now, Ordering::Relaxed);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// A piece of the model: ready to be handed to a graphics card.
pub struct Part {
    /// Which piece it is. A new one with the same key takes its place.
    pub key: u32,
    /// Counts the changes; every part has another one.
    pub stamp: u64,
    /// The lowest and the highest grid step in it.
    pub span: [[u32; 3]; 2],
    /// None when there is nothing left of this part.
    pub corners: Vec<Corner>,
    /// Between the corners of this part; none in a point cloud.
    pub triangles: Vec<[u16; 3]>,
    /// The same with a quarter and a sixteenth of the triangles, for where the grid is finer
    /// than the screen.
    pub coarser: [Vec<[u16; 3]>; 2],
    /// Of a point cloud, so many corners from the first on do for the same purpose.
    pub fewer: [usize; 2],
}

/// The joined model as last built. It is never changed, only replaced by the next one.
#[derive(Default)]
pub struct Model {
    pub version: u64,
    /// Parts belong together only while this stays the same.
    pub epoch: u64,
    pub spacing: f64,
    /// From grid space to where files and pages have it: first `base`, then `place`.
    pub level: Pose,
    /// As the program levelled it. Cuts and the table are in that space.
    pub base: Pose,
    /// Where a person put it after that; see `Placing`.
    pub place: Pose,
    /// Where most of it is, as it stands.
    pub bounds: Option<[[f64; 3]; 2]>,
    /// How many corners and triangles it has altogether.
    pub corners: usize,
    pub triangles: usize,
    /// The latest change last. Parts that are gone are still listed, without corners.
    pub parts: Vec<Arc<Part>>,
    /// What it is made from, also to tell whether it is up to date; see `Joining::ready`.
    tiles: Tiles,
    pub finish: Finish,
    pub table: bool,
    pub frames: usize,
    pub asked: u64,
    pub markers: Ticked,
    /// Those the scan knows, as it stands. The corners of a tag are four of them.
    pub stickers: Vec<Sticker>,
    /// Which way is up will be looked at again without waiting for more frames.
    pub unchecked: bool,
    /// Some tiles or fillings are not up to date yet; another model follows.
    pub behind: bool,
    whole: Arc<OnceLock<Mesh>>,
}

/// Does work on the model apart from the threads that follow the scanner, which would have to
/// wait for a big model otherwise. They also go first when there are too few processor cores.
pub fn aside<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    static THREADS: OnceLock<rayon::ThreadPool> = OnceLock::new();
    THREADS.get_or_init(quiet_threads).install(work)
}

/// The same for what takes many seconds, so that the model does not wait for it either.
pub fn far_aside<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    static THREADS: OnceLock<rayon::ThreadPool> = OnceLock::new();
    THREADS.get_or_init(quiet_threads).install(work)
}

fn quiet_threads() -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new().num_threads(cores().div_ceil(2)).start_handler(|_| step_back()).build().expect("threads can be started")
}

/// Lets other threads go before this one.
fn step_back() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThread() -> isize;
            fn SetThreadPriority(thread: isize, priority: i32) -> i32;
        }
        const BELOW_NORMAL: i32 = -1;
        // SAFETY: only about this thread. Nothing is lost when it fails.
        unsafe { SetThreadPriority(GetCurrentThread(), BELOW_NORMAL) };
    }
}

impl Model {
    /// The parts that changed after `stamp`.
    pub fn since(&self, stamp: u64) -> &[Arc<Part>] {
        &self.parts[self.parts.partition_point(|p| p.stamp <= stamp)..]
    }

    #[cfg(test)]
    pub fn of(mesh: Mesh, spacing: f64) -> Self {
        Model { spacing, corners: mesh.corners.len(), triangles: mesh.triangles.len(), whole: Arc::new(mesh.into()), ..Self::default() }
    }

    /// One that was made elsewhere and stays as it is.
    pub fn finished(mesh: Mesh, spacing: f64, level: Pose, version: u64) -> Self {
        let place = |i: u32| tile_of(cube(&mesh.corners[i as usize]));
        let cloud = mesh.triangles.is_empty();
        // What lies together goes into the same part, so that only what is in view is drawn.
        let mut order: Vec<(u32, u32)> = match cloud {
            true => (0..mesh.corners.len() as u32).into_par_iter().map(|i| (place(i), i)).collect(),
            false => (0..).zip(&mesh.triangles).map(|(i, t)| (place(t[0]), i)).collect(),
        };
        order.par_sort_unstable();
        let tiles: Vec<&[(u32, u32)]> = order.chunk_by(|a, b| a.0 == b.0).collect();
        let made: Vec<Vec<Part>> = tiles
            .into_par_iter()
            .map(|tile| {
                if cloud {
                    return vec![Part::new(0, tile.iter().map(|t| mesh.corners[t.1 as usize]).collect(), Vec::new())];
                }
                cut_up(&mesh.corners, tile.iter().map(|t| mesh.triangles[t.1 as usize]).collect())
            })
            .collect();
        let parts: BTreeMap<u32, Arc<Part>> = (0..).zip(made.into_iter().flatten()).map(|(k, p)| (k, Arc::new(Part { key: k, stamp: u64::from(k) + 1, ..p }))).collect();
        Model {
            version,
            epoch: now(),
            spacing,
            level,
            base: level,
            bounds: bounds(parts.values(), mesh.corners.len(), spacing, &level),
            corners: mesh.corners.len(),
            triangles: mesh.triangles.len(),
            parts: parts.into_values().collect(),
            whole: Arc::new(mesh.into()),
            ..Self::default()
        }
    }

    /// This one after an edit: `new` takes the place of the parts with the same keys and has
    /// higher stamps than all there were; `mesh` is all of it in one piece.
    pub fn edited(&self, new: Vec<Arc<Part>>, mesh: Mesh, version: u64) -> Self {
        let keys: BTreeSet<u32> = new.iter().map(|p| p.key).collect();
        let parts: Vec<Arc<Part>> = self.parts.iter().filter(|p| !keys.contains(&p.key)).cloned().chain(new).collect();
        Model {
            version,
            epoch: self.epoch,
            spacing: self.spacing,
            level: self.level,
            base: self.base,
            place: self.place,
            bounds: bounds(parts.iter(), mesh.corners.len(), self.spacing, &self.level),
            corners: mesh.corners.len(),
            triangles: mesh.triangles.len(),
            parts,
            stickers: self.stickers.clone(),
            whole: Arc::new(mesh.into()),
            ..Self::default()
        }
    }

    /// The same model in another place. Whoever shows it has all its parts already.
    pub fn standing(&self, place: &Pose) -> Self {
        let level = place.after(&self.base);
        let by = place.after(&self.place.inverse());
        let aside = if self.version >= ASIDE { ASIDE } else { 0 };
        Model {
            version: aside + next_version(),
            epoch: self.epoch,
            spacing: self.spacing,
            level,
            base: self.base,
            place: *place,
            bounds: bounds(self.parts.iter(), self.corners, self.spacing, &level),
            corners: self.corners,
            triangles: self.triangles,
            parts: self.parts.clone(),
            tiles: self.tiles.clone(),
            finish: self.finish.clone(),
            table: self.table,
            frames: self.frames,
            asked: self.asked,
            markers: self.markers.clone(),
            stickers: self.stickers.iter().map(|s| sticker(*s, &by)).collect(),
            unchecked: self.unchecked,
            behind: self.behind,
            whole: self.whole.clone(),
        }
    }

    /// All of it in one piece, for files. Takes a moment the first time.
    pub fn mesh(&self) -> &Mesh {
        // Not inside `get_or_init`: a thread that waits there could be one this needs.
        if let Some(whole) = self.whole.get() {
            return whole;
        }
        let whole = aside(|| {
            let mut corners: Vec<Corner> = self.tiles.values().flat_map(|t| t.iter().copied()).collect();
            corners.par_sort_unstable_by_key(cube_id);
            self.finish.build(corners, self.spacing, &self.base, self.table)
        });
        self.whole.get_or_init(|| whole)
    }
}

/// An edge between two cubes, the lower one first, and whether it is used the other way.
type Edge = (u64, u64, bool);

/// What is known about a tile between two builds.
#[derive(Default)]
struct Tile {
    /// As it came from the volume, and what of it is left after cutting.
    source: Arc<Vec<Corner>>,
    kept: Arc<Vec<Corner>>,
    /// Which loose piece within this tile each corner belongs to.
    piece: Vec<u32>,
    /// Triangles and corners of each of them.
    size: Vec<[u32; 2]>,
    /// Pieces that go on in another tile: that tile, the corner there, the piece here.
    links: Vec<(u32, u32, u32)>,
    /// Which pieces belong to something large enough.
    shown: Vec<bool>,
    /// Edges of the triangles that may be open, by the tile of their higher cube.
    edges: Vec<(u32, Edge)>,
    /// Those that are, of all whose higher cube is here.
    open: Vec<Edge>,
}

/// A tile's triangles, between its own corners and, after those, some of its neighbours'.
struct Draft {
    corners: Vec<Corner>,
    triangles: Vec<[u32; 3]>,
}

/// Follows the volume and keeps the model in parts up to date.
#[derive(Default)]
pub struct Parts {
    /// Of the last model built.
    pub version: u64,
    epoch: u64,
    stamp: u64,
    /// What the last build was for.
    start: (u64, u64),
    spacing: f64,
    level: Pose,
    table: bool,
    finish: Finish,
    tiles: BTreeMap<u32, Tile>,
    parts: BTreeMap<u32, Arc<Part>>,
    /// Tiles made anew since holes were last filled, how many triangles that took, and when it
    /// is worth doing again.
    unfilled: BTreeSet<u32>,
    filling: usize,
    fill_due: Option<Instant>,
}

/// The tile some steps back from this one along each axis.
fn back(tile: u32, by: [u32; 3]) -> Option<u32> {
    let n = TILES as u32;
    let [x, y, z] = [tile % n, tile / n % n, tile / n / n];
    let at = [x.checked_sub(by[0])?, y.checked_sub(by[1])?, z.checked_sub(by[2])?];
    Some((at[2] * n + at[1]) * n + at[0])
}

/// The same, onwards.
fn onward(tile: u32, by: [u32; 3]) -> Option<u32> {
    let n = TILES as u32;
    let at = [tile % n + by[0], tile / n % n + by[1], tile / n / n + by[2]];
    at.iter().all(|&v| v < n).then_some((at[2] * n + at[1]) * n + at[0])
}

fn cube_of(id: u64) -> [u32; 3] {
    [id & 0xffff, id >> 16 & 0xffff, id >> 32].map(|v| v as u32)
}

impl Tile {
    /// The triangles that are not of loose pieces.
    fn left(&self, draft: &Draft) -> Vec<[u32; 3]> {
        // The corner of this tile tells the piece; the neighbours' have higher numbers.
        let shown = |c: &&[u32; 3]| self.shown[self.piece[c[0].min(c[1]).min(c[2]) as usize] as usize];
        draft.triangles.iter().filter(shown).copied().collect()
    }
}

/// Meshes one tile, by the same rule as `Mesh::new`. Also returns where the corners that
/// are its neighbours' come from: the tile and the number there.
fn mesh(tile: u32, tiles: &BTreeMap<u32, Tile>) -> (Draft, Vec<(u32, u32)>) {
    // One more on the lower sides, for the neighbours' corners.
    const N: usize = TILE + 1;
    thread_local!(static CUBES: RefCell<Vec<u32>> = RefCell::new(vec![NONE; N * N * N]));
    CUBES.with_borrow_mut(|cubes| {
        let slot = |[x, y, z]: [u32; 3]| (z as usize * N + y as usize) * N + x as usize;
        let own = &tiles[&tile].kept;
        // Neighbours' corners by number from `own.len()` on, first all that are in reach.
        let mut beside: Vec<(u32, u32, Corner)> = Vec::new();
        let mut taken = Vec::with_capacity(own.len() + 1000);
        for by in BACK {
            let Some(other) = back(tile, by) else { continue };
            let Some(there) = tiles.get(&other) else { continue };
            let last = TILE as u32 - 1;
            // They are sorted by z first.
            let from = if by[2] == 1 { there.kept.partition_point(|c| cube(c)[2] % TILE as u32 != last) } else { 0 };
            for (i, c) in (from as u32..).zip(&there.kept[from..]) {
                let at = cube(c).map(|v| v % TILE as u32);
                if (0..3).all(|k| by[k] == 0 || at[k] == last) {
                    let at = slot(std::array::from_fn(|k| if by[k] == 1 { 0 } else { at[k] + 1 }));
                    cubes[at] = (own.len() + beside.len()) as u32;
                    taken.push(at);
                    beside.push((other, i, *c));
                }
            }
        }
        for (i, c) in (0..).zip(own.iter()) {
            let at = slot(cube(c).map(|v| v % TILE as u32 + 1));
            cubes[at] = i;
            taken.push(at);
        }
        let mut triangles = Vec::with_capacity(own.len() * 2 + 100);
        const DOWN: [usize; 3] = [1, N, N * N];
        for (&s, c) in taken[taken.len() - own.len()..].iter().zip(own.iter()) {
            let [dx, dy, dz] = DOWN;
            let [x, y, _] = cube(c);
            if x == 0 || y == 0 {
                continue;
            }
            let rings = [[s - dz - dy, s - dz, s, s - dy], [s - dz - dx, s - dx, s, s - dz], [s - dy - dx, s - dy, s, s - dx]];
            for (axis, ring) in rings.into_iter().enumerate() {
                let crossing = c[2] >> (24 + 2 * axis) & 3;
                if crossing == 0 {
                    continue;
                }
                let [p, q, r, s] = ring.map(|i| cubes[i]);
                if [p, q, r, s].contains(&NONE) {
                    continue;
                }
                triangles.extend(if crossing == 2 { [[p, q, r], [p, r, s]] } else { [[p, r, q], [p, s, r]] });
            }
        }
        taken.iter().for_each(|&i| cubes[i] = NONE);
        // Of the neighbours' corners only those in use.
        let mut number = vec![NONE; beside.len()];
        let mut corners = own.to_vec();
        let mut from = Vec::new();
        for i in triangles.iter_mut().flatten().filter(|i| **i as usize >= own.len()) {
            let k = *i as usize - own.len();
            if number[k] == NONE {
                number[k] = corners.len() as u32;
                corners.push(beside[k].2);
                from.push((beside[k].0, beside[k].1));
            }
            *i = number[k];
        }
        (Draft { corners, triangles }, from)
    })
}

/// Finds the loose pieces within a tile.
fn pieces(tile: &mut Tile, draft: &Draft, from: &[(u32, u32)]) {
    let own = tile.kept.len();
    let mut parent: Vec<u32> = (0..draft.corners.len() as u32).collect();
    for t in &draft.triangles {
        let a = root(&mut parent, t[0]);
        for &other in &t[1..] {
            let b = root(&mut parent, other);
            parent[b as usize] = a;
        }
    }
    let mut number = vec![NONE; draft.corners.len()];
    tile.size.clear();
    tile.piece.clear();
    for i in 0..own as u32 {
        let n = &mut number[root(&mut parent, i) as usize];
        if *n == NONE {
            *n = tile.size.len() as u32;
            tile.size.push([0; 2]);
        }
        tile.piece.push(*n);
        tile.size[*n as usize][1] += 1;
    }
    for t in &draft.triangles {
        // Every triangle has a corner of the tile it belongs to.
        tile.size[number[root(&mut parent, t[0]) as usize] as usize][0] += 1;
    }
    tile.links.clear();
    tile.links.extend(from.iter().zip(own as u32..).map(|(f, i)| (f.0, f.1, number[root(&mut parent, i) as usize])));
}

/// Edges that may be open: those whose triangles are all here if there is only one, the
/// others in any case. Triangles belong to the tile of their highest cube, and an edge can be
/// in triangles up to one step beyond its own higher cube.
fn edges(draft: &Draft) -> Vec<(u32, Edge)> {
    let id: Vec<u64> = draft.corners.iter().map(cube_id).collect();
    let open = on_edge(id.len(), draft.triangles.iter().copied());
    // Only few edges have to be sorted: those that have all their triangles here and are open
    // go between two corners on the edge.
    let border = |a: u64, b: u64| (0..3).any(|k| (a >> (16 * k) & 0xffff).max(b >> (16 * k) & 0xffff) as usize % TILE == TILE - 1);
    let mut all: Vec<Edge> = draft
        .triangles
        .iter()
        .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
        .filter(|&(a, b)| open[a as usize] && open[b as usize] || border(id[a as usize], id[b as usize]))
        .map(|(a, b)| (id[a as usize], id[b as usize]))
        .map(|(a, b)| if a < b { (a, b, false) } else { (b, a, true) })
        .collect();
    all.sort_unstable();
    let mut out = Vec::new();
    for same in all.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        let (a, b) = (cube_of(same[0].0), cube_of(same[0].1));
        let top: [u32; 3] = std::array::from_fn(|k| a[k].max(b[k]));
        let inside = top.iter().all(|v| v % TILE as u32 != TILE as u32 - 1);
        let kept = if inside { unmatched(same) } else { same };
        out.extend(kept.iter().map(|e| (tile_of(top), *e)));
    }
    out.sort_unstable();
    out
}

/// Cuts some triangles of a mesh into parts, which hold them one after the other.
pub fn cut_up(corners: &[Corner], mut triangles: Vec<[u32; 3]>) -> Vec<Part> {
    let mut used: Vec<u32> = triangles.iter().flatten().copied().collect();
    used.sort_unstable();
    used.dedup();
    triangles.iter_mut().flatten().for_each(|i| *i = used.binary_search(i).expect("listed above") as u32);
    let corners: Vec<Corner> = used.iter().map(|&i| corners[i as usize]).collect();
    cut(0, &corners, &triangles, &mut vec![NONE; corners.len()])
}

/// Cuts a mesh into parts with few enough corners. `number` has room for a number per corner,
/// all of them NONE before and after.
fn cut(key: u32, corners: &[Corner], triangles: &[[u32; 3]], number: &mut [u32]) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut rest = triangles;
    while !rest.is_empty() {
        let mut used: Vec<u32> = Vec::new();
        let mut n = 0;
        while n < rest.len() && used.len() + 3 <= MOST {
            for &i in &rest[n] {
                if number[i as usize] == NONE {
                    number[i as usize] = used.len() as u32;
                    used.push(i);
                }
            }
            n += 1;
        }
        let (now, later) = rest.split_at(n);
        let triangles = now.iter().map(|t| t.map(|i| number[i as usize] as u16)).collect();
        used.iter().for_each(|&i| number[i as usize] = NONE);
        parts.push(Part::new(key + parts.len() as u32, used.iter().map(|&i| corners[i as usize]).collect(), triangles));
        rest = later;
    }
    debug_assert!(parts.len() <= PIECES as usize);
    parts
}

/// Which corners are on the edge of these triangles. Around any other corner each next one is
/// also the one before of another triangle, so that all of them cancel out.
fn on_edge(corners: usize, triangles: impl Iterator<Item = [u32; 3]>) -> Vec<bool> {
    let mix = |i: u32| {
        let v = (u64::from(i) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (v ^ v >> 29).wrapping_mul(0xbf58_476d_1ce4_e5b9)
    };
    let mut sum = vec![0u64; corners];
    for [a, b, c] in triangles {
        for (at, next, before) in [(a, b, c), (b, c, a), (c, a, b)] {
            let s = &mut sum[at as usize];
            *s = s.wrapping_add(mix(next)).wrapping_sub(mix(before));
        }
    }
    sum.iter().map(|&s| s != 0).collect()
}

/// For every corner the first one in the same box of `size` grid steps, at least 2. `span` is
/// where the corners are.
fn stand_ins(corners: &[Corner], size: u32, span: [[u32; 3]; 2]) -> Vec<u32> {
    // Enough for a tile and the neighbours' corners; only fillings can be larger.
    const N: usize = TILE / 2 + 2;
    let low = span[0].map(|v| v / size);
    let place = |c: &Corner| {
        let at = cube(c);
        [0, 1, 2].map(|k| (at[k] / size - low[k]) as usize)
    };
    if (0..3).any(|k| (span[1][k] / size - low[k]) as usize >= N) {
        let mut first = HashMap::with_capacity(corners.len() / 2);
        return (0..).zip(corners).map(|(i, c)| *first.entry(place(c)).or_insert(i)).collect();
    }
    thread_local!(static FIRST: RefCell<Vec<u32>> = RefCell::new(vec![NONE; N * N * N]));
    FIRST.with_borrow_mut(|first| {
        let slot = |c: &Corner| {
            let [x, y, z] = place(c);
            (z * N + y) * N + x
        };
        let one = (0..).zip(corners).map(|(i, c)| {
            let f = &mut first[slot(c)];
            *f = (*f).min(i);
            *f
        }).collect();
        corners.iter().for_each(|c| first[slot(c)] = NONE);
        one
    })
}

impl Part {
    fn new(key: u32, mut corners: Vec<Corner>, triangles: Vec<[u16; 3]>) -> Self {
        let mut span = [[u32::MAX; 3], [0; 3]];
        for at in corners.iter().map(cube) {
            for k in 0..3 {
                span[0][k] = span[0][k].min(at[k]);
                span[1][k] = span[1][k].max(at[k] + 1);
            }
        }
        // The edge stays as it is, or there would be gaps between the parts.
        let edge = on_edge(corners.len(), triangles.iter().map(|t| t.map(u32::from)));
        let coarsen = |from: &[[u16; 3]], size| {
            if from.is_empty() {
                return Vec::new();
            }
            let one = stand_ins(&corners, size, span);
            let joined = from.iter().map(|t| t.map(|i| if edge[i as usize] { i } else { one[i as usize] as u16 }));
            joined.filter(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]).collect::<Vec<_>>()
        };
        let half = coarsen(&triangles, 2);
        let quarter = coarsen(&half, 4);
        let mut coarser = [half, quarter];
        coarser.iter_mut().for_each(Vec::shrink_to_fit);
        let mut fewer = [0; 2];
        if triangles.is_empty() {
            // Those that stand for the most others go first.
            let ones = [4, 2].map(|size| stand_ins(&corners, size, span));
            let rank = |i: usize| ones.iter().position(|one| one[i] as usize == i).unwrap_or(2);
            let mut ranked: Vec<(usize, Corner)> = corners.iter().enumerate().map(|(i, c)| (rank(i), *c)).collect();
            ranked.sort_by_key(|r| r.0);
            fewer = [2, 1].map(|n| ranked.partition_point(|r| r.0 < n));
            corners = ranked.into_iter().map(|r| r.1).collect();
        }
        Part { key, stamp: 0, span, corners, triangles, coarser, fewer }
    }

    pub fn gone(key: u32, stamp: u64) -> Self {
        Part { key, stamp, span: [[0; 3]; 2], corners: Vec::new(), triangles: Vec::new(), coarser: Default::default(), fewer: [0; 2] }
    }
}

impl Parts {
    /// The model of this surface. `start` tells one scan from another, and from the same one
    /// in another place in the grid. With `more`, another one follows soon: looking for holes
    /// takes the whole model, so then it may keep the old fillings.
    pub fn build(&mut self, start: (u64, u64), more: bool, tiles: Tiles, spacing: f64, level: Pose, table: bool, finish: &Finish) -> Model {
        if (start, spacing) != (self.start, self.spacing) || self.epoch == 0 {
            *self = Parts { version: self.version, epoch: now().max(self.epoch + 1), stamp: self.stamp, start, spacing, ..Parts::default() };
        }
        self.version = next_version();
        let keep = finish.keeps(spacing, &level, table);
        // Whether other corners go now than the last time.
        let recut = {
            let before = self.finish.keeps(spacing, &self.level, self.table).is_some();
            let same = finish.cuts == self.finish.cuts && (finish.no_table && table) == (self.finish.no_table && self.table) && level.columns() == self.level.columns();
            (keep.is_some() || before) && !same
        };
        let points = finish.points != self.finish.points;
        let holes = finish.holes.most().is_some() && self.finish.holes.most().is_none();
        let refill = !more || recut || points || finish.holes != self.finish.holes || self.fill_due.is_none_or(|t| Instant::now() >= t);

        // What is left of every tile, and which tiles are other ones now.
        let gone: Vec<u32> = self.tiles.keys().copied().filter(|t| !tiles.contains_key(t)).collect();
        gone.iter().for_each(|t| _ = self.tiles.remove(t));
        for tile in tiles.keys() {
            self.tiles.entry(*tile).or_default();
        }
        let changed: Vec<u32> = self
            .tiles
            .par_iter_mut()
            .filter_map(|(number, tile)| {
                let source = &tiles[number];
                if Arc::ptr_eq(&tile.source, source) && !recut {
                    return None;
                }
                tile.source = source.clone();
                let kept = match &keep {
                    Some(keep) if !source.iter().all(keep) => Arc::new(source.iter().copied().filter(keep).collect()),
                    _ => source.clone(),
                };
                let same = Arc::ptr_eq(&tile.kept, &kept) || tile.kept == kept;
                tile.kept = kept;
                (!same || tile.piece.len() != tile.kept.len()).then_some(*number)
            })
            .collect();
        drop(keep);
        (self.level, self.table, self.finish) = (level, table, finish.clone());

        let mut work = std::mem::take(&mut self.tiles);
        let every = points || holes;
        let mut again: Vec<u32> = changed.iter().chain(&gone).flat_map(|&t| BACK.iter().filter_map(move |&by| onward(t, by)).chain([t])).filter(|t| work.contains_key(t)).collect();
        if every {
            again = work.keys().copied().collect();
        }
        again.sort_unstable();
        again.dedup();

        let mut new: Vec<Part> = Vec::new();
        // Tiles whose parts are made anew; of others the parts stay.
        let mut redone: Vec<u32> = again.clone();
        let (mut corners, mut triangles) = (0, 0);
        if finish.points {
            corners = work.values().map(|t| t.kept.len()).sum();
            new = again.par_iter().filter(|t| !work[t].kept.is_empty()).map(|t| Part::new(t * 2 * PIECES, work[t].kept.to_vec(), Vec::new())).collect();
        } else {
            let drafts: Vec<(Draft, Vec<(u32, u32)>)> = again.par_iter().map(|&t| mesh(t, &work)).collect();
            let drafts: HashMap<u32, (Draft, Vec<(u32, u32)>)> = again.iter().copied().zip(drafts).collect();
            work.par_iter_mut().for_each(|(number, tile)| {
                if let Some((draft, from)) = drafts.get(number) {
                    pieces(tile, draft, from);
                    tile.shown.clear();
                }
            });
            redone = judge(&mut work, &again, smallest_piece(self.spacing));
            for tile in work.values() {
                for (size, _) in tile.size.iter().zip(&tile.shown).filter(|s| *s.1) {
                    (triangles, corners) = (triangles + size[0] as usize, corners + size[1] as usize);
                }
            }
            let made: Vec<Vec<Part>> = redone
                .par_iter()
                .map(|&t| {
                    let own;
                    let draft = match drafts.get(&t) {
                        Some(d) => &d.0,
                        None => {
                            own = mesh(t, &work).0;
                            &own
                        }
                    };
                    cut(t * 2 * PIECES, &draft.corners, &work[&t].left(draft), &mut vec![NONE; draft.corners.len()])
                })
                .collect();
            new.extend(made.into_iter().flatten());
        }
        self.tiles = work;
        redone.extend(gone);
        let mut old: BTreeMap<u32, Arc<Part>> = BTreeMap::new();
        for t in &redone {
            let first = t * 2 * PIECES;
            old.extend(self.parts.range(first..first + PIECES).map(|(k, p)| (*k, p.clone())));
        }
        self.unfilled.extend(&redone);
        if refill {
            let began = Instant::now();
            let redone = std::mem::take(&mut self.unfilled);
            self.filling = 0;
            if let Some(most) = finish.holes.most().filter(|_| !finish.points) {
                let (fills, count) = self.fill(&redone, most);
                self.filling = count;
                new.extend(fills);
            }
            old.extend(self.parts.iter().filter(|p| p.0 / PIECES % 2 == 1).map(|(k, p)| (*k, p.clone())));
            self.fill_due = Some(Instant::now() + began.elapsed() * 10);
        }
        triangles += self.filling;
        self.replace(old, new);

        let mut parts: Vec<Arc<Part>> = self.parts.values().cloned().collect();
        parts.sort_unstable_by_key(|p| p.stamp);
        let place = finish.placing.now();
        let (base, level) = (level, place.after(&level));
        Model {
            version: self.version,
            epoch: self.epoch,
            spacing,
            level,
            base,
            place,
            bounds: bounds(self.parts.values(), corners, spacing, &level),
            corners,
            triangles,
            parts,
            tiles,
            finish: finish.clone(),
            table,
            behind: more,
            ..Model::default()
        }
    }

    /// Puts `new` in place of `old`. What is the same keeps its stamp.
    fn replace(&mut self, mut old: BTreeMap<u32, Arc<Part>>, new: Vec<Part>) {
        for mut part in new {
            if old.remove(&part.key).is_some_and(|p| (&p.corners, &p.triangles) == (&part.corners, &part.triangles)) {
                continue;
            }
            self.stamp += 1;
            part.stamp = self.stamp;
            self.parts.insert(part.key, Arc::new(part));
        }
        for (key, _) in old.into_iter().filter(|p| !p.1.corners.is_empty()) {
            self.stamp += 1;
            self.parts.insert(key, Arc::new(Part::gone(key, self.stamp)));
        }
    }

    /// The parts that close the holes, and how many triangles they have.
    fn fill(&mut self, redone: &BTreeSet<u32>, most: f64) -> (Vec<Part>, usize) {
        let new: Vec<(u32, Vec<(u32, Edge)>)> = redone
            .par_iter()
            .filter(|t| self.tiles.contains_key(t))
            .map(|&t| {
                let draft = mesh(t, &self.tiles).0;
                (t, edges(&Draft { triangles: self.tiles[&t].left(&draft), ..draft }))
            })
            .collect();
        for (t, edges) in new {
            self.tiles.get_mut(&t).expect("looked up above").edges = edges;
        }
        // An edge can be shared with the tiles onward of the one it is counted in.
        const ALL: [[u32; 3]; 8] = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [1, 1, 0], [1, 0, 1], [0, 1, 1], [1, 1, 1]];
        let mut look: Vec<u32> = redone.iter().flat_map(|&t| ALL.iter().filter_map(move |&by| back(t, by))).filter(|t| self.tiles.contains_key(t)).collect();
        look.sort_unstable();
        look.dedup();
        let open: Vec<Vec<Edge>> = look
            .par_iter()
            .map(|&home| {
                let mut all: Vec<Edge> = Vec::new();
                for other in ALL.iter().filter_map(|&by| onward(home, by)).filter_map(|t| self.tiles.get(&t)) {
                    let from = other.edges.partition_point(|e| e.0 < home);
                    all.extend(other.edges[from..].iter().take_while(|e| e.0 == home).map(|e| e.1));
                }
                all.sort_unstable();
                all.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).flat_map(unmatched).copied().collect()
            })
            .collect();
        for (t, open) in look.iter().zip(open) {
            self.tiles.get_mut(t).expect("listed above").open = open;
        }
        let open: Vec<Edge> = self.tiles.values().flat_map(|t| t.open.iter().copied()).collect();
        let mut ids: Vec<u64> = open.iter().flat_map(|e| [e.0, e.1]).collect();
        ids.par_sort_unstable();
        ids.dedup();
        let corners: Vec<Corner> = ids
            .par_iter()
            .map(|id| {
                let there = &self.tiles[&tile_of(cube_of(*id))].kept;
                there[there.binary_search_by_key(id, cube_id).expect("its triangle has it")]
            })
            .collect();
        let number = |id: u64| ids.binary_search(&id).expect("listed above") as u32;
        // Turned round, as the filling has to go.
        let mut open: Vec<(u32, u32)> = open.par_iter().map(|&(a, b, turned)| (number(a), number(b), turned)).map(|(a, b, turned)| if turned { (a, b) } else { (b, a) }).collect();
        open.par_sort_unstable();
        let filling = patches(&open, &corners, self.spacing, most);
        let mut by_tile: BTreeMap<u32, Vec<[u32; 3]>> = BTreeMap::new();
        for t in &filling {
            by_tile.entry(tile_of(cube(&corners[t[0] as usize]))).or_default().push(*t);
        }
        let mut room = vec![NONE; corners.len()];
        (by_tile.iter().flat_map(|(tile, triangles)| cut((tile * 2 + 1) * PIECES, &corners, triangles, &mut room)).collect(), filling.len())
    }
}

/// Finds out which loose pieces are too small to show, across all tiles. Returns the tiles
/// for which that is news, and those of `again`.
fn judge(tiles: &mut BTreeMap<u32, Tile>, again: &[u32], least: u32) -> Vec<u32> {
    let mut first = HashMap::with_capacity(tiles.len());
    let mut count = 0;
    for (number, tile) in tiles.iter() {
        first.insert(*number, count);
        count += tile.size.len() as u32;
    }
    let mut parent: Vec<u32> = (0..count).collect();
    for (number, tile) in tiles.iter() {
        let here = first[number];
        let mut last = (NONE, NONE);
        for &(other, corner, piece) in &tile.links {
            let there = first[&other] + tiles[&other].piece[corner as usize];
            // Neighbours in a row nearly always say the same.
            if last != (there, piece) {
                last = (there, piece);
                let (a, b) = (root(&mut parent, here + piece), root(&mut parent, there));
                parent[b as usize] = a;
            }
        }
    }
    let mut size = vec![0u32; count as usize];
    for (number, tile) in tiles.iter() {
        for (i, s) in (first[number]..).zip(&tile.size) {
            size[root(&mut parent, i) as usize] += s[0];
        }
    }
    let mut redone = again.to_vec();
    for (number, tile) in tiles.iter_mut() {
        let shown: Vec<bool> = (first[number]..).take(tile.size.len()).map(|i| size[root(&mut parent, i) as usize] >= least).collect();
        if tile.shown != shown {
            tile.shown = shown;
            redone.push(*number);
        }
    }
    redone.sort_unstable();
    redone.dedup();
    redone
}

/// Where most of the model is; a few far bits should not decide what is shown.
fn bounds<'a>(parts: impl Iterator<Item = &'a Arc<Part>>, corners: usize, spacing: f64, level: &Pose) -> Option<[[f64; 3]; 2]> {
    let every = corners / 20_000 + 1;
    let mut some = Vec::new();
    let mut skip = 0;
    for part in parts {
        some.extend(part.corners.iter().skip(skip).step_by(every).map(|c| level.apply(position(c, spacing))));
        // On at the same pace in the next part.
        skip = (skip + every - part.corners.len() % every) % every;
    }
    if some.is_empty() {
        return None;
    }
    let sides: [[f64; 2]; 3] = std::array::from_fn(|k| {
        let mut v: Vec<f64> = some.iter().map(|p| p[k]).collect();
        v.sort_unstable_by(f64::total_cmp);
        [0.02, 0.98].map(|share| v[(v.len() as f64 * share) as usize])
    });
    Some([0, 1].map(|i| sides.map(|s| s[i])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finish::{Cut, Holes};

    #[test]
    fn a_finished_mesh_comes_out_whole_in_parts() {
        let side = 600u32;
        let corners: Vec<Corner> = (0..side * side).map(|i| [(i % side * 40) | (i / side * 40) << 16, 7, i, 4]).collect();
        let at = |x: u32, y: u32| y * side + x;
        let triangles: Vec<[u32; 3]> = (0..(side - 1).pow(2)).map(|i| (i % (side - 1), i / (side - 1))).flat_map(|(x, y)| [[at(x, y), at(x + 1, y), at(x, y + 1)], [at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)]]).collect();
        // The colour tells which corner it is.
        let turned = |t: [u32; 3]| { let k = (0..3).min_by_key(|&k| t[k]).unwrap(); [t[k], t[(k + 1) % 3], t[(k + 2) % 3]] };
        let sorted = |mut all: Vec<[u32; 3]>| { all.sort_unstable(); all };
        let whole = Model::finished(Mesh { corners: corners.clone(), triangles: triangles.clone() }, 1.0, Pose::default(), 3);
        let shown = whole.parts.iter().flat_map(|p| p.triangles.iter().map(|t| turned(t.map(|i| p.corners[i as usize][2])))).collect();
        assert!(sorted(shown) == sorted(triangles.into_iter().map(turned).collect()));
        assert!(whole.parts.len() > 1 && whole.parts.iter().zip(1..).all(|(p, n)| p.stamp == n && u64::from(p.key) + 1 == n));
        let cloud = Model::finished(Mesh { corners, triangles: Vec::new() }, 1.0, Pose::default(), 4);
        let mut points: Vec<u32> = cloud.parts.iter().flat_map(|p| p.corners.iter().map(|c| c[2])).collect();
        points.sort_unstable();
        assert!(points.into_iter().eq(0..side * side) && cloud.triangles == 0);
    }

    /// The surface of some balls and a floor with a hole and gaps, as the graphics card would
    /// give it: a corner in every cube whose eight points are not all on one side.
    fn surface(balls: &[([f64; 3], f64)], floor: bool) -> Tiles {
        let far = |p: [u32; 3]| {
            let p = p.map(f64::from);
            let ball = |b: &([f64; 3], f64)| (0..3).map(|k| (p[k] - b.0[k]).powi(2)).sum::<f64>().sqrt() - b.1;
            let floor = if floor { p[2] - 60.3 - 3.0 * (p[0] / 9.0).sin() } else { f64::INFINITY };
            balls.iter().map(ball).fold(floor, f64::min)
        };
        let known = |p: [u32; 3]| (p[0] / 7 + p[1] / 5 + p[2]) % 23 != 0 || p[0] % 7 > 2;
        const N: u32 = 200;
        let at = |[x, y, z]: [u32; 3]| ((z * (N + 1) + y) * (N + 1) + x) as usize;
        let values: Vec<f64> = (0..(N + 1).pow(3)).into_par_iter().map(|i| far([i % (N + 1), i / (N + 1) % (N + 1), i / (N + 1).pow(2)])).collect();
        let found: Vec<Corner> = (0..N.pow(3))
            .into_par_iter()
            .map(|i| [i % N, i / N % N, i / N / N])
            .filter(|&c| known(c))
            .filter_map(|c| {
                let v: [f64; 8] = std::array::from_fn(|k| values[at([c[0] + (k as u32 & 1), c[1] + (k as u32 >> 1 & 1), c[2] + (k as u32 >> 2)])]);
                let below = v.iter().filter(|v| **v < 0.0).count();
                (1..8).contains(&below).then(|| {
                    let mut edges = 0;
                    for axis in 0..3 {
                        if (v[0] < 0.0) != (v[1 << axis] < 0.0) {
                            edges |= if v[0] < 0.0 { 2 } else { 1 } << (2 * axis);
                        }
                    }
                    let mix = c[0] * 7 + c[1] * 13 + c[2] * 29;
                    let p = [0, 1, 2].map(|k| c[k] * 32 + (mix >> k) % 32);
                    [p[0] | p[1] << 16, p[2] | (mix & 0xff) << 16 | 0x80 << 24, 0x0080_4020 | edges << 24, 40]
                })
            })
            .collect();
        let mut tiles: BTreeMap<u32, Vec<Corner>> = BTreeMap::new();
        for c in found {
            tiles.entry(tile_of(cube(&c))).or_default().push(c);
        }
        tiles.into_iter().map(|(t, mut c)| {
            c.sort_unstable_by_key(cube_id);
            (t, Arc::new(c))
        }).collect()
    }

    /// Triangles by the places of their corners, each beginning with the lowest.
    fn places(triangles: impl Iterator<Item = [Corner; 3]>) -> Vec<[Corner; 3]> {
        let mut all: Vec<_> = triangles.map(|mut t| {
            let low = (0..3).min_by_key(|&i| t[i]).unwrap();
            t.rotate_left(low);
            t
        }).collect();
        all.sort_unstable();
        all
    }

    /// The edges that no other triangle uses the other way.
    fn rim(triangles: &[[u16; 3]]) -> BTreeMap<(u16, u16), i32> {
        let mut uses = BTreeMap::new();
        for (a, b) in triangles.iter().flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]) {
            *uses.entry((a.min(b), a.max(b))).or_insert(0) += if a < b { 1 } else { -1 };
        }
        uses.retain(|_, n| *n != 0);
        uses
    }

    /// What someone has who keeps up with the parts by their stamps.
    #[derive(Default)]
    struct Viewer {
        epoch: u64,
        stamp: u64,
        held: BTreeMap<u32, Arc<Part>>,
        got: usize,
    }

    impl Viewer {
        /// Takes what is new and compares all of it with the model built in one go.
        fn check(&mut self, model: &Model, what: &str) {
            if model.epoch != self.epoch {
                *self = Viewer { epoch: model.epoch, ..Viewer::default() };
            }
            let new = model.since(self.stamp);
            self.got = new.len();
            for part in new {
                assert!(part.stamp > self.stamp);
                self.stamp = part.stamp;
                if part.corners.is_empty() {
                    self.held.remove(&part.key);
                } else {
                    self.held.insert(part.key, part.clone());
                }
            }
            let whole = model.mesh();
            for part in self.held.values() {
                // The edge is the same however coarse, so no gaps open next to other parts.
                let edge = rim(&part.triangles);
                assert!(part.coarser.iter().all(|c| rim(c) == edge), "{what}");
                // Coarser means far fewer, and still something, except across filled holes.
                if part.key / PIECES % 2 == 1 {
                    continue;
                }
                let (all, some) = if part.triangles.is_empty() { (part.corners.len(), part.fewer) } else { (part.triangles.len(), part.coarser.each_ref().map(Vec::len)) };
                assert!(all < 1000 || some[0] * 2 < all && some[1] * 4 < some[0] * 3 && some[1] > all / 50, "{what}: {all}, {some:?}");
            }
            assert_eq!((model.corners, model.triangles), (whole.corners.len(), whole.triangles.len()), "{what}");
            if whole.triangles.is_empty() {
                let mut here: Vec<Corner> = self.held.values().flat_map(|p| p.corners.iter().copied()).collect();
                here.sort_unstable();
                let mut there = whole.corners.clone();
                there.sort_unstable();
                assert!(here == there, "{what}");
                return;
            }
            let here = places(self.held.values().flat_map(|p| p.triangles.iter().map(|t| t.map(|i| p.corners[i as usize]))));
            let there = places(whole.triangles.iter().map(|t| t.map(|i| whole.corners[i as usize])));
            assert!(here == there, "{what}: {} and {} triangles", here.len(), there.len());
        }
    }

    #[test]
    fn parts_are_the_same_as_the_whole() {
        let big = ([100.0, 90.0, 80.0], 50.0);
        // Goes on in several tiles, but has less than 400 triangles in each.
        let small = ([64.0, 128.0, 128.0], 6.5);
        let speck = ([128.0, 20.0, 128.0], 4.0);
        let mut view = [0.0; 16];
        (view[0], view[5], view[10], view[15]) = (0.01, 0.01, 0.01, 1.0);
        let cut = Cut::new(&view, &[0.5, 0.5, 1.5, 0.5, 1.5, 1.5, 0.5, 1.5]).unwrap();
        let level = Pose { t: [0.0, 0.0, -58.0], ..Pose::default() };
        let plain = Finish::default();
        let finishes = [
            plain.clone(),
            Finish { holes: Holes::Small, ..plain.clone() },
            Finish { holes: Holes::All, cuts: vec![cut.clone()], ..plain.clone() },
            Finish { holes: Holes::All, no_table: true, ..plain.clone() },
            Finish { points: true, cuts: vec![cut.clone()], ..plain.clone() },
            Finish { cuts: vec![cut], ..plain.clone() },
            plain.clone(),
        ];
        let mut scenes = vec![surface(&[big], false), surface(&[big, small, speck], false), surface(&[big, small, speck], true), surface(&[small, speck], true), surface(&[speck], false)];
        // What did not change is the very same tile, as the volume keeps it.
        for i in 1..scenes.len() {
            let before = scenes[i - 1].clone();
            for (t, c) in &mut scenes[i] {
                if let Some(old) = before.get(t).filter(|old| *old == c) {
                    *c = old.clone();
                }
            }
        }
        let (mut parts, mut viewer) = (Parts::default(), Viewer::default());
        for (f, finish) in finishes.iter().enumerate() {
            for (s, scene) in scenes.iter().chain(scenes.iter().rev()).enumerate() {
                viewer.check(&parts.build((1, 0), false, scene.clone(), 1.0, level, true, finish), &format!("finish {f}, scene {s}"));
            }
            // Nothing changed, so there is nothing to send.
            viewer.check(&parts.build((1, 0), false, scenes[0].clone(), 1.0, level, true, finish), "same");
            assert_eq!(viewer.got, 0);
            // Holes that waited are filled in the end, for all that changed meanwhile.
            for scene in &scenes[..3] {
                parts.fill_due = Some(Instant::now() + std::time::Duration::from_secs(60));
                parts.build((1, 0), true, scene.clone(), 1.0, level, true, finish);
            }
            viewer.check(&parts.build((1, 0), false, scenes[2].clone(), 1.0, level, true, finish), &format!("finish {f}, after waiting"));
            // All ways of finishing one after the other, on a model that stays.
            for (g, other) in finishes.iter().enumerate() {
                viewer.check(&parts.build((1, 0), false, scenes[2].clone(), 1.0, level, true, other), &format!("finish {f}, then {g}"));
            }
            viewer.check(&parts.build((1, 0), false, scenes[2].clone(), 1.0, Pose::default(), false, finish), "turned");
        }
        let epoch = viewer.epoch;
        viewer.check(&parts.build((2, 0), false, scenes[2].clone(), 1.0, level, true, &plain), "another scan");
        assert!(viewer.epoch > epoch && viewer.got > 0);
    }

    #[test]
    fn big_parts_are_cut_and_small_changes_stay_small() {
        // Far more corners than two bytes can number.
        let corner = |i: u32| -> Corner { [i % 1000 * 32 | (i / 1000 * 32) << 16, 0, 0, 0] };
        let corners: Vec<Corner> = (0..150_000).map(corner).collect();
        let triangles: Vec<[u32; 3]> = (0..149_998).map(|i| [i, i + 1, i + 2]).collect();
        let parts = cut(0, &corners, &triangles, &mut vec![NONE; corners.len()]);
        assert!(parts.len() == 3 && parts.iter().all(|p| p.corners.len() <= MOST));
        let back: Vec<_> = parts.iter().flat_map(|p| p.triangles.iter().map(|t| t.map(|i| p.corners[i as usize]))).collect();
        assert_eq!(back, triangles.iter().map(|t| t.map(|i| corners[i as usize])).collect::<Vec<_>>());

        let (mut all, mut viewer) = (Parts::default(), Viewer::default());
        let mut scene = surface(&[([100.0, 90.0, 80.0], 50.0)], true);
        viewer.check(&all.build((1, 0), false, scene.clone(), 1.0, Pose::default(), false, &Finish::default()), "first");
        let whole = viewer.got;
        // Another colour in the middle of one tile.
        let inside = |c: &Corner| cube(c).iter().all(|v| (20..40).contains(&(v % 64)));
        let (tile, i) = scene.values_mut().find_map(|t| t.iter().position(inside).map(|i| (t, i))).unwrap();
        let mut new = tile.to_vec();
        new[i][2] ^= 1;
        *tile = Arc::new(new);
        viewer.check(&all.build((1, 0), false, scene, 1.0, Pose::default(), false, &Finish::default()), "touched");
        assert!(viewer.got == 1 && whole > 10, "{} of {whole}", viewer.got);
    }
}
