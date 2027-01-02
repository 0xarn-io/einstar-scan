//! The object in a saved scan, apart from what it stood on and what else was there. That is
//! what two scans have in common when it was turned over in between.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::calibration::{mul, Vec3};
use crate::depth::cores;
use crate::finish::{Cut, Finish};
use crate::frames::{Notes, Recording};
use crate::planes::normalize;
use crate::refine::{spread, Progress, STOPPED};
use crate::scan::{half_size, PICTURE, RANGE};
use crate::track::{dot, Pose, Surface};
use crate::upright;
pub use crate::upright::FLOOR;

/// More frames only take longer.
const FRAMES: usize = 300;
/// So many of them are kept, to tell where there is nothing.
const VIEWS: usize = 100;
/// Side of the little cubes the surface is gathered in, in mm.
pub const FINE: f64 = 1.5;
/// Pieces no further apart than so many cubes belong together.
const GAP: i32 = 2;

/// A spot of a surface.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    pub at: Vec3,
    pub facing: Vec3,
}

/// A spot to be looked at. Its colour is from 0 to 255.
#[derive(Clone, Copy, Debug)]
pub struct Dot {
    pub at: Vec3,
    pub facing: Vec3,
    pub color: Option<Vec3>,
}

/// What one frame saw.
#[derive(Clone)]
pub struct View {
    /// From the scan's space into the frame's.
    pub into: Pose,
    pub lens: [f64; 3],
    pub size: (usize, usize),
    /// In mm, 0 where unknown.
    pub depth: Vec<f32>,
}

/// Whether what these frames saw lies behind a place, by more than `clear` mm.
pub fn through(views: &[View], p: Vec3, clear: f64) -> bool {
    let (mut through, mut there) = (0, 0);
    for v in views {
        let q = v.into.apply(p);
        let [f, cx, cy] = v.lens;
        let (x, y) = (q[0] / q[2] * f + cx, q[1] / q[2] * f + cy);
        if q[2] < 50.0 || x < 0.0 || y < 0.0 || x >= v.size.0 as f64 || y >= v.size.1 as f64 {
            continue;
        }
        let z = f64::from(v.depth[y as usize * v.size.0 + x as usize]);
        if z > 0.0 {
            through += usize::from(z > q[2] + clear);
            there += usize::from((z - q[2]).abs() <= clear);
        }
    }
    through > 1 && through > 2 * there
}

pub struct Thing {
    /// Its surface, in the space of the scan's places.
    pub spots: Vec<Spot>,
    pub views: Vec<View>,
    /// From the scan's space to where the table lies at height 0, if it stood on one.
    pub table: Option<Pose>,
    /// Cubes it fills, and those next to them.
    near: HashSet<[i32; 3]>,
    /// What was cut away, and the space that was done in.
    cuts: (Vec<Cut>, Pose),
    /// There is no table to tell by, and much that does not hang together.
    mixed: bool,
}

/// A scan taken apart.
pub struct Split {
    /// All it shows.
    pub whole: Thing,
    /// The same without the table, if there is one and something on it.
    pub above: Option<Thing>,
    /// The object alone, or why none can be made out.
    pub object: Result<Thing, String>,
}

/// The cube and roughly which way it faces, so that both sides of a thin wall stay apart.
type Key = ([i32; 3], u8);
/// Places and directions added up, how many, and how many of them in the middle of a picture.
type Sums = HashMap<Key, ([f64; 3], [f64; 3], f64, f64)>;

pub fn cube(p: Vec3, side: f64) -> [i32; 3] {
    p.map(|v| (v / side).floor() as i32)
}

fn key(at: Vec3, facing: Vec3, side: f64) -> Key {
    let most = (0..3).max_by(|&a, &b| facing[a].abs().total_cmp(&facing[b].abs())).unwrap_or(0);
    (cube(at, side), most as u8 * 2 + u8::from(facing[most] < 0.0))
}

fn add(sums: &mut Sums, key: Key, at: Vec3, facing: Vec3, n: f64, aimed: f64) {
    let s = sums.entry(key).or_default();
    for k in 0..3 {
        s.0[k] += at[k];
        s.1[k] += facing[k];
    }
    s.2 += n;
    s.3 += aimed;
}

impl Thing {
    /// Reads the scan in a folder. What was cut away of its model does not count.
    pub fn of(recording: &Recording, notes: &Notes, progress: Progress) -> Result<Self, String> {
        Thing::split(recording, notes, progress)?.object
    }

    pub fn split(recording: &Recording, notes: &Notes, progress: Progress) -> Result<Split, String> {
        let range = notes.range.unwrap_or(RANGE);
        let placed: Vec<(usize, Pose)> = recording.poses(notes).into_iter().enumerate().filter_map(|(i, p)| Some((i, p?))).collect();
        let picked: Vec<_> = placed.iter().step_by(placed.len().div_ceil(FRAMES).max(1)).collect();
        let (mut all, mut views) = (Sums::new(), Vec::new());
        for (n, part) in picked.chunks(2 * cores()).enumerate() {
            if !progress("Reading the scan", (n * 2 * cores()) as f64 / picked.len() as f64) {
                return Err(STOPPED.into());
            }
            let seen = spread(part.len(), |k| {
                let (i, pose) = part[k];
                let frame = recording.read(*i)?;
                let surface = Surface::new(&frame.depth, frame.size, frame.lens, range, 1);
                let mut sums = Sums::new();
                // What the scanner was aimed at counts for more: that is the object.
                let [f, cx, cy] = frame.lens;
                let (w, h) = frame.size;
                for (p, n, _) in surface.samples(2) {
                    let (at, facing) = (pose.apply(p), mul(&pose.r, n));
                    let (x, y) = ((p[0] / p[2] * f + cx) / w as f64 - 0.5, (p[1] / p[2] * f + cy) / h as f64 - 0.5);
                    add(&mut sums, key(at, facing, FINE), at, facing, 1.0, f64::from(u8::from(x.abs().max(y.abs()) < 0.2)));
                }
                // Every other pixel is plenty.
                let small = (w / 2, h / 2);
                let depth = (0..small.0 * small.1).map(|k| surface.depth[k / small.0 * 2 * w + k % small.0 * 2]).collect();
                Ok::<_, String>((sums, View { into: pose.inverse(), lens: frame.lens.map(|v| v / 2.0), size: small, depth }))
            });
            for seen in seen {
                let (sums, view) = seen?;
                sums.into_iter().for_each(|(key, (at, facing, n, aimed))| add(&mut all, key, at, facing, n, aimed));
                views.push(view);
            }
        }
        let few = views.len().div_ceil(VIEWS).max(1);
        let views: Vec<View> = views.into_iter().step_by(few).collect();
        // One pixel alone is more often wrong than not.
        let mut spots: Vec<(Spot, f64)> = all.into_values().filter(|s| s.2 > 2.0).map(|(at, facing, n, aimed)| (Spot { at: at.map(|v| v / n), facing: normalize(facing) }, aimed)).collect();
        // The same order every time.
        spots.sort_by(|a, b| a.0.at.iter().zip(b.0.at).map(|(a, b)| a.total_cmp(&b)).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal));
        let level = notes.level.map(|l| l.0).unwrap_or_default();
        let finish = Finish::from_json(&notes.finish);
        let table = table(&spots, notes);
        spots.retain(|(s, _)| !finish.cuts.iter().any(|c| c.hides(level.apply(s.at))));
        let whole = Thing::made(large(&spots, &pieces(&spots)), views.clone(), None, (finish.cuts.clone(), level));
        if whole.spots.is_empty() {
            return Err("There is no surface in one of the scans".into());
        }
        spots.retain(|(s, _)| table.is_none_or(|t| t.apply(s.at)[2] > FLOOR));
        let pieces = pieces(&spots);
        let above = Some(large(&spots, &pieces)).filter(|s| table.is_some() && !s.is_empty()).map(|s| Thing::made(s, views.clone(), table, (finish.cuts.clone(), level)));
        let spots = if table.is_some() && finish.cuts.is_empty() { main(&spots, &pieces) } else { large(&spots, &pieces) };
        if spots.is_empty() {
            return Ok(Split { whole, above, object: Err("No object can be made out in one of the scans".into()) });
        }
        // Without a table to tell by, all that was there counts as the object.
        let most = pieces.first().map_or(0, Vec::len);
        let mixed = table.is_none() && finish.cuts.is_empty() && most * 5 < spots.len() * 3;
        Ok(Split { whole, above, object: Ok(Thing { mixed, ..Thing::made(spots, views, table, (finish.cuts, level)) }) })
    }

    pub fn made(spots: Vec<Spot>, views: Vec<View>, table: Option<Pose>, cuts: (Vec<Cut>, Pose)) -> Self {
        let filled: HashSet<[i32; 3]> = spots.iter().map(|s| cube(s.at, 2.0 * FINE)).collect();
        let near = filled.iter().flat_map(|c| (0..27).map(|k| [c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1])).collect();
        Thing { spots, views, table, near, cuts, mixed: false }
    }

    /// Whether what was seen at a place belongs to it.
    pub fn holds(&self, at: Vec3) -> bool {
        let (cuts, level) = &self.cuts;
        self.near.contains(&cube(at, 2.0 * FINE)) && self.table.is_none_or(|t| t.apply(at)[2] > FLOOR) && !cuts.iter().any(|c| c.hides(level.apply(at)))
    }

    /// Whether it was seen that there is nothing at a place.
    pub fn nothing(&self, at: Vec3) -> bool {
        /// A little in front of a surface can be noise.
        const CLEAR: f64 = 3.0;
        !self.near.contains(&cube(at, 2.0 * FINE)) && through(&self.views, at, CLEAR)
    }

    /// How far apart its `dots` are, in mm.
    pub fn grain(&self) -> f64 {
        /// More dots are no better to look at.
        const DOTS: f64 = 100_000.0;
        (FINE * (self.spots.len() as f64 / DOTS).sqrt()).max(0.5)
    }

    /// Its surface for looking at, with the colours of the photos where there are some.
    pub fn dots(&self, recording: &Recording, notes: &Notes, progress: Progress) -> Result<Vec<Dot>, String> {
        /// More only take longer.
        const FRAMES: usize = 120;
        let side = self.grain();
        let placed: Vec<(usize, Pose)> = recording.poses(notes).into_iter().enumerate().filter_map(|(i, p)| Some((i, p?))).collect();
        let picked: Vec<_> = placed.iter().step_by(placed.len().div_ceil(FRAMES).max(1)).collect();
        // Place, direction and colour added up, how many, and how many with a colour.
        let mut all: BTreeMap<Key, ([Vec3; 3], [f64; 2])> = BTreeMap::new();
        for (n, part) in picked.chunks(2 * cores()).enumerate() {
            if !progress("Drawing both", (n * 2 * cores()) as f64 / picked.len() as f64) {
                return Err(STOPPED.into());
            }
            for seen in spread(part.len(), |k| {
                let (i, pose) = part[k];
                let frame = recording.read(*i)?;
                let surface = Surface::new(&frame.depth, frame.size, frame.lens, notes.range.unwrap_or(RANGE), 1);
                let camera = half_size(&frame.camera);
                let photo = frame.color.filter(|c| c.len() == PICTURE.0 * PICTURE.1 * 3);
                let color = |p: Vec3| -> Option<Vec3> {
                    let turned = mul(&camera.r, p);
                    let (x, y) = camera.project(std::array::from_fn(|k| turned[k] + camera.t[k]));
                    let inside = x >= 0.0 && y >= 0.0 && x < PICTURE.0 as f64 && y < PICTURE.1 as f64;
                    let at = 3 * (y as usize * PICTURE.0 + x as usize);
                    photo.as_ref().filter(|_| inside).map(|c| std::array::from_fn(|k| f64::from(c[at + k])))
                };
                Ok::<_, String>(surface.samples(2).into_iter().filter_map(|(p, n, _)| {
                    let at = pose.apply(p);
                    self.holds(at).then(|| Dot { at, facing: mul(&pose.r, n), color: color(p) })
                }).collect::<Vec<_>>())
            }) {
                for d in seen? {
                    let sum = all.entry(key(d.at, d.facing, side)).or_default();
                    for (to, from) in sum.0.iter_mut().zip([d.at, d.facing, d.color.unwrap_or_default()]) {
                        (0..3).for_each(|k| to[k] += from[k]);
                    }
                    sum.1[0] += 1.0;
                    sum.1[1] += f64::from(u8::from(d.color.is_some()));
                }
            }
        }
        // One pixel alone is more often wrong than not.
        let least = if picked.len() > 20 { 2.0 } else { 0.0 };
        Ok(all.into_values().filter(|s| s.1[0] > least).map(|([at, facing, color], [n, colored])| Dot {
            at: at.map(|v| v / n), facing: normalize(facing), color: (colored > 0.0).then(|| color.map(|v| v / colored)),
        }).collect())
    }

    /// Why nothing should be said for certain from its shape, if so.
    pub fn doubt(&self) -> Option<&'static str> {
        if self.views.len() < 5 {
            Some("One of the scans has too few frames to tell")
        } else if self.mixed {
            Some("What belongs to the object cannot be made out in one of the scans. Cut away the rest there first")
        } else {
            None
        }
    }

    /// It is not clear what belongs to the object and what stood beside it.
    pub fn mixed(&self) -> bool {
        self.mixed
    }

    /// The pixels of a frame that show it.
    pub fn seen(&self, surface: &Surface, pose: &Pose) -> Vec<bool> {
        let ([f, cx, cy], w) = (surface.lens, surface.size.0);
        surface.depth.iter().enumerate().map(|(i, &z)| {
            let (x, y, z) = ((i % w) as f64, (i / w) as f64, f64::from(z));
            z > 0.0 && self.holds(pose.apply([(x - cx) * z / f, (y - cy) * z / f, z]))
        }).collect()
    }
}

/// Takes the scan's space to where the table lies at height 0, if there is one.
fn table(spots: &[(Spot, f64)], notes: &Notes) -> Option<Pose> {
    /// More only take longer.
    const SAMPLES: usize = 30_000;
    let some: Vec<(Vec3, Vec3)> = spots.iter().step_by((spots.len() / SAMPLES).max(1)).map(|(s, _)| (s.facing, s.at)).collect();
    let known = notes.level.filter(|l| l.1 && upright::stands(&some, &l.0, true)).map(|l| l.0);
    known.or_else(|| upright::flats(&some, FINE).into_iter().find(|l| upright::stands(&some, l, false)))
}

/// The piece the scanner was aimed at, and what lies within its bounds: those are parts of it
/// with a gap in between.
fn main(spots: &[(Spot, f64)], pieces: &[Vec<usize>]) -> Vec<Spot> {
    let aimed = |p: &Vec<usize>| p.iter().map(|&i| spots[i].1).sum::<f64>();
    let Some(best) = pieces.iter().max_by(|a, b| aimed(a).total_cmp(&aimed(b))) else { return Vec::new() };
    let bounds: [[f64; 2]; 3] = std::array::from_fn(|k| best.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |m, &i| [m[0].min(spots[i].0.at[k]), m[1].max(spots[i].0.at[k])]));
    let inside = |p: &[usize]| p.iter().filter(|&&i| (0..3).all(|k| (bounds[k][0]..=bounds[k][1]).contains(&spots[i].0.at[k]))).count();
    pieces.iter().filter(|p| p.len() > FEW && inside(p) * 10 > p.len() * 9).flatten().map(|&i| spots[i].0).collect()
}

/// All but the crumbs.
fn large(spots: &[(Spot, f64)], pieces: &[Vec<usize>]) -> Vec<Spot> {
    let most = pieces.first().map_or(0, Vec::len);
    pieces.iter().filter(|p| p.len() > FEW.max(most / 100)).flatten().map(|&i| spots[i].0).collect()
}

/// Pieces of no more spots than this are noise.
const FEW: usize = 30;

/// What hangs together, the largest first.
fn pieces(spots: &[(Spot, f64)]) -> Vec<Vec<usize>> {
    let mut left: HashMap<[i32; 3], Vec<usize>> = HashMap::new();
    spots.iter().enumerate().for_each(|(i, (s, _))| left.entry(cube(s.at, FINE)).or_default().push(i));
    let mut pieces = Vec::new();
    for (s, _) in spots {
        let first = cube(s.at, FINE);
        let Some(mut piece) = left.remove(&first) else { continue };
        let mut edge = vec![first];
        while let Some(c) = edge.pop() {
            for x in -GAP..=GAP {
                for y in -GAP..=GAP {
                    for z in -GAP..=GAP {
                        let next = [c[0] + x, c[1] + y, c[2] + z];
                        if let Some(more) = left.remove(&next) {
                            piece.extend(more);
                            edge.push(next);
                        }
                    }
                }
            }
        }
        pieces.push(piece);
    }
    pieces.sort_by_key(|p| std::cmp::Reverse(p.len()));
    pieces
}

/// The same surface with one spot for every cube of this side, in mm.
pub fn coarse(spots: &[Spot], side: f64) -> Vec<Spot> {
    let mut sums: BTreeMap<Key, (Vec3, Vec3, f64)> = BTreeMap::new();
    for s in spots {
        let sum = sums.entry(key(s.at, s.facing, side)).or_default();
        for k in 0..3 {
            sum.0[k] += s.at[k];
            sum.1[k] += s.facing[k];
        }
        sum.2 += 1.0;
    }
    sums.into_values().filter(|s| dot(s.1, s.1) > 0.25 * s.2 * s.2).map(|(at, facing, n)| Spot { at: at.map(|v| v / n), facing: normalize(facing) }).collect()
}
