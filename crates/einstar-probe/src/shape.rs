//! Finds how two scans of an object lie to each other by its shape alone. Each scan knows
//! where the surface is and also where there is nothing, as it looked through there. The
//! right place puts surface on surface and nothing where the other one saw that it is empty.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::calibration::{mul, Vec3};
use crate::planes::{cross, normalize};
use crate::thing::{coarse, cube, Spot, Thing, FINE, FLOOR};
use crate::track::{dot, solve, Pose};

/// Cubes along the longest side of an object.
const ACROSS: f64 = 64.0;
/// Spots that are compared to tell how well a place fits.
const SAMPLES: usize = 1500;
/// Spots that pairs are made of.
const ENDS: usize = 900;
/// Spots that guesses start from.
const STARTS: usize = 500;
/// Guesses that are looked at closely.
const CLOSELY: usize = 400;
/// Steps of a direction between two spots: 15 degrees.
const TURNS: f64 = 12.0;
/// Surfaces this close, in mm, lie on each other as well as the scanner can tell.
const RIGHT: f64 = 0.25;
/// And this close they may still do.
const NEAR: f64 = 1.0;
/// The shape holds objects at their place less firmly than this when only walls along one
/// direction are in common, or something round.
const LOOSE: f64 = 0.005;
/// How much the table an object lay on counts then, compared with all of its surface.
const TABLE: f64 = 0.01;
/// An object was moved if this much of it is where the other scan saw nothing, and that is more
/// than `RATHER` of what can be compared. At edges some always is.
const MOVED: f64 = 0.15;
const RATHER: f64 = 0.35;
/// Turns about a direction that are told apart.
const ROUND: usize = 36;

#[derive(Clone, Copy, PartialEq)]
enum Cell {
    Unknown,
    Empty,
    /// The surface is near: the number of the closest spot.
    Near(u32),
}

/// An object in little cubes, each knowing whether the surface is near or there is nothing.
pub struct Room {
    low: Vec3,
    side: f64,
    count: [usize; 3],
    cells: Vec<Cell>,
    spots: Vec<Spot>,
    /// Some of the spots, spread evenly.
    samples: Vec<Spot>,
    /// Half its longest side.
    reach: f64,
    middle: Vec3,
}

fn minus(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|k| a[k] - b[k])
}

/// Spreads evenly over a list that is sorted by place.
fn some<T: Copy>(all: &[T], most: usize) -> Vec<T> {
    let step = (all.len() as f64 / most as f64).max(1.0);
    (0..).map(|k| (k as f64 * step) as usize).take_while(|&i| i < all.len()).map(|i| all[i]).collect()
}

/// In an order that has nothing to do with the place.
fn mixed(mut all: Vec<Spot>) -> Vec<Spot> {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    for i in (1..all.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        all.swap(i, (seed % (i as u64 + 1)) as usize);
    }
    all
}

impl Room {
    pub fn new(thing: &Thing) -> Self {
        let bounds: [[f64; 2]; 3] = std::array::from_fn(|k| thing.spots.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |m, s| [m[0].min(s.at[k]), m[1].max(s.at[k])]));
        let long = bounds.iter().map(|b| b[1] - b[0]).fold(0.0, f64::max);
        let side = (long / ACROSS).max(1.5);
        let spots = mixed(coarse(&thing.spots, side));
        // Around it, too: the other one may reach there.
        let around = (long * 0.4).max(4.0 * side);
        let low = bounds.map(|b| b[0] - around);
        let count = bounds.map(|b| ((b[1] - b[0] + 2.0 * around) / side).ceil() as usize + 1);
        let centre = |i: usize| -> Vec3 {
            let c = [i % count[0], i / count[0] % count[1], i / count[0] / count[1]];
            std::array::from_fn(|k| low[k] + (c[k] as f64 + 0.5) * side)
        };
        // A little in front of the surface can be noise.
        let clear = 1.5 * side + 1.0;
        let mut cells: Vec<Cell> = (0..count.iter().product()).into_par_iter().map(|i| {
            let p = centre(i);
            let (mut through, mut there) = (0, 0);
            for v in &thing.views {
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
            let sunk = thing.table.is_some_and(|t| t.apply(p)[2] < -clear - FLOOR);
            if sunk || through > 1 && through > 2 * there { Cell::Empty } else { Cell::Unknown }
        }).collect();
        // The closest spot of every cube near the surface.
        let mut close: HashMap<usize, (f64, u32)> = HashMap::new();
        for (n, s) in spots.iter().enumerate() {
            let c: [i64; 3] = std::array::from_fn(|k| ((s.at[k] - low[k]) / side) as i64);
            for x in c[0] - 2..=c[0] + 2 {
                for y in c[1] - 2..=c[1] + 2 {
                    for z in c[2] - 2..=c[2] + 2 {
                        let i = z as usize * count[0] * count[1] + y as usize * count[0] + x as usize;
                        let d = minus(centre(i), s.at);
                        let best = close.entry(i).or_insert((f64::INFINITY, 0));
                        if dot(d, d) < best.0 {
                            *best = (dot(d, d), n as u32);
                        }
                    }
                }
            }
        }
        close.into_iter().for_each(|(i, (_, n))| cells[i] = Cell::Near(n));
        let middle = bounds.map(|b| (b[0] + b[1]) / 2.0);
        let samples = some(&spots, SAMPLES);
        Room { low, side, count, cells, spots, samples, reach: (long / 2.0).max(1.0), middle }
    }

    fn at(&self, p: Vec3) -> Cell {
        let c: [f64; 3] = std::array::from_fn(|k| (p[k] - self.low[k]) / self.side);
        if (0..3).any(|k| c[k] < 0.0 || c[k] >= self.count[k] as f64) {
            return Cell::Unknown;
        }
        self.cells[c[2] as usize * self.count[0] * self.count[1] + c[1] as usize * self.count[0] + c[0] as usize]
    }

    /// What is at the place of a spot of the other object: how far its surface is from this
    /// one's, and the way this one faces there.
    fn meets(&self, at: Vec3, facing: Vec3) -> Meets {
        match self.at(at) {
            Cell::Empty => Meets::Nothing,
            Cell::Unknown => Meets::Unknown,
            Cell::Near(n) => {
                let s = &self.spots[n as usize];
                let off = dot(minus(s.at, at), s.facing);
                if dot(s.facing, facing) > 0.8 { Meets::Surface(off, s.facing) } else { Meets::Other }
            }
        }
    }
}

enum Meets {
    Unknown,
    /// It is empty there.
    Nothing,
    /// Near surface that faces another way, as at an edge.
    Other,
    Surface(f64, Vec3),
}

/// How well two objects fit at some place.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    /// From the second one's space to the first one's.
    pub pose: Pose,
    /// The share of what could be compared that is where the other saw nothing.
    pub against: f64,
    /// The usual distance between the surfaces that lie together, in mm.
    pub apart: f64,
    /// The share of both surfaces that lies within `RIGHT` of the other, and within `NEAR`.
    pub tight: f64,
    pub near: f64,
    /// How firmly the shape holds it there, 0 to 1.
    pub hold: f64,
}

impl Fit {
    /// Why this cannot be trusted, if so.
    pub fn doubt(&self) -> Option<&'static str> {
        if self.tight < 0.12 {
            Some("They have too little of the object in common")
        } else if self.against > 0.05 || self.clean() < 0.5 {
            Some("They do not lie on each other well anywhere")
        } else if self.hold < 0.0005 {
            Some("What they have in common would fit just as well a little aside")
        } else {
            None
        }
    }

    /// How much of what is near the other surface lies right on it.
    pub fn clean(&self) -> f64 {
        self.tight / self.near.max(1e-9)
    }

    /// How well it fits: what lies together, less what speaks against it.
    pub fn score(&self) -> f64 {
        self.tight * (1.0 - 4.0 * self.against).max(0.0)
    }
}

/// Compares `b` at `pose` with `a`, both ways, by every `step`th sample.
fn compare(a: &Room, b: &Room, pose: &Pose, step: usize) -> Fit {
    let back = pose.inverse();
    let gate = 0.75 * a.side.max(b.side);
    let (mut all, mut on, mut off, mut tight) = (0.0, 0.0, 0.0, 0.0);
    for (from, to, pose) in [(b, a, pose), (a, b, &back)] {
        // Both count the same, however large they are.
        let (mut n, mut here, mut none, mut soft) = (0.0, 0.0, 0.0, 0.0);
        for s in from.samples.iter().step_by(step) {
            n += 1.0;
            match to.meets(pose.apply(s.at), mul(&pose.r, s.facing)) {
                Meets::Nothing => none += 1.0,
                Meets::Surface(d, _) if d.abs() < gate => {
                    here += 1.0;
                    soft += (1.0 - (d / gate).powi(2)).powi(2);
                }
                _ => {}
            }
        }
        let size = from.spots.len() as f64 * from.side * from.side / n;
        all += n * size;
        on += here * size;
        off += none * size;
        tight += soft * size;
    }
    Fit { pose: *pose, against: off / (on + off).max(1e-9), apart: 0.0, tight: tight / all, near: 0.0, hold: 0.0 }
}

/// Moves `b` until the surfaces lie on each other, comparing spots no further apart than
/// `gate` times the cubes' side.
fn settle(a: &Room, b: &Room, mut pose: Pose, gates: &[f64], step: usize) -> Pose {
    let side = a.side.max(b.side);
    for gate in gates.iter().map(|g| g * side) {
        let back = pose.inverse();
        let pivot = pose.apply(b.middle);
        let mut pull = Pull::new(pivot, b.reach, gate);
        for s in b.samples.iter().step_by(step) {
            let at = pose.apply(s.at);
            if let Meets::Surface(off, n) = a.meets(at, mul(&pose.r, s.facing)) {
                pull.add(at, n, off);
            }
        }
        for s in a.samples.iter().step_by(step) {
            if let Meets::Surface(off, n) = b.meets(back.apply(s.at), mul(&back.r, s.facing)) {
                // The other way round: `b` has to go the opposite way.
                pull.add(s.at, mul(&pose.r, n).map(|v| -v), off);
            }
        }
        let Some(step) = pull.step() else { return pose };
        pose = pose.moved(&step, pivot, b.reach);
    }
    pose
}

/// The surface of an object for close comparisons.
pub struct Skin {
    side: f64,
    spots: Vec<Spot>,
    cells: HashMap<[i32; 3], Vec<u32>>,
    pub samples: Vec<Spot>,
    table: Option<Pose>,
}

impl Skin {
    fn new(thing: &Thing, side: f64) -> Self {
        Skin::of(&thing.spots, thing.table, side, 2 * SAMPLES)
    }

    /// With so many samples of it.
    pub fn of(spots: &[Spot], table: Option<Pose>, side: f64, most: usize) -> Self {
        let spots = if side > FINE { coarse(spots, side) } else { spots.to_vec() };
        let mut cells: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
        spots.iter().enumerate().for_each(|(i, s)| cells.entry(cube(s.at, side)).or_default().push(i as u32));
        let samples = some(&mixed(spots.clone()), most);
        Skin { side, spots, cells, samples, table }
    }

    /// The lowest spots of the other one when it lies at `pose` on the table of this one: where
    /// they are, which way is up, and how high they lie. None when that is no table's height.
    fn touching(&self, other: &Skin, pose: &Pose) -> Vec<(Vec3, Vec3, f64)> {
        const NEAR: f64 = 4.0;
        let Some(table) = self.table else { return Vec::new() };
        let into = table.after(pose);
        let mut heights: Vec<f64> = other.spots.iter().map(|s| into.apply(s.at)[2]).collect();
        // The very lowest ones may be noise.
        let low = *heights.select_nth_unstable_by(other.spots.len() / 500, f64::total_cmp).1;
        if low.abs() > NEAR {
            return Vec::new();
        }
        let touching: Vec<&Spot> = other.spots.iter().filter(|s| (into.apply(s.at)[2] - low).abs() < 0.5).collect();
        some(&touching, 60).iter().map(|s| (pose.apply(s.at), table.r[2], into.apply(s.at)[2])).collect()
    }

    /// The closest spot that faces about the same way, as far as its neighbouring cubes reach:
    /// how far the surface is there, and which way it faces.
    pub fn meets(&self, at: Vec3, facing: Vec3) -> Option<(f64, Vec3)> {
        let c = cube(at, self.side);
        let mut best = (f64::INFINITY, 0);
        for k in 0..27 {
            let Some(list) = self.cells.get(&[c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1]) else { continue };
            for &i in list {
                let s = &self.spots[i as usize];
                let d = minus(s.at, at);
                if dot(d, d) < best.0 && dot(s.facing, facing) > 0.8 {
                    best = (dot(d, d), i);
                }
            }
        }
        let s = &self.spots[best.1 as usize];
        best.0.is_finite().then(|| (dot(minus(s.at, at), s.facing), s.facing))
    }
}

/// Where one of two objects touches the table of the other, in the space of `a`: where, which way
/// is up and how far `b` has to go along that.
///
/// The side it stood on in one scan is the upper one in the other, so that one has to touch the
/// table. Where only its walls are in both, nothing else tells the height.
pub fn rests(a: &Skin, b: &Skin, pose: &Pose) -> Vec<(Vec3, Vec3, f64)> {
    let on_a = a.touching(b, pose).into_iter().map(|(at, up, high)| (at, up, -high));
    let on_b = b.touching(a, &pose.inverse()).into_iter().map(|(at, up, high)| (pose.apply(at), mul(&pose.r, up), high));
    on_a.chain(on_b).collect()
}

/// The same as `settle` for close comparisons. Also tells how firmly they are held there.
fn adjust(a: &Skin, b: &Skin, pivot: Vec3, reach: f64, mut pose: Pose, gates: &[f64]) -> (Pose, f64) {
    let mut hold = 0.0;
    for gate in gates.iter().map(|g| g * a.side) {
        let back = pose.inverse();
        let middle = pose.apply(pivot);
        let mut pull = Pull::new(middle, reach, gate);
        for s in &b.samples {
            let at = pose.apply(s.at);
            if let Some((off, n)) = a.meets(at, mul(&pose.r, s.facing)) {
                pull.add(at, n, off);
            }
        }
        for s in &a.samples {
            if let Some((off, n)) = b.meets(back.apply(s.at), mul(&back.r, s.facing)) {
                pull.add(s.at, mul(&pose.r, n).map(|v| -v), off);
            }
        }
        if pull.loose() {
            pull.rest(rests(a, b, &pose));
        }
        hold = pull.hold();
        match pull.step() {
            Some(step) => pose = pose.moved(&step, middle, reach),
            None => break,
        }
    }
    (pose, hold)
}

/// The share of the samples that lie right on the other surface, the share that lies near it,
/// and how far from it those are on average.
fn closeness(a: &Skin, b: &Skin, pose: &Pose, scale: f64) -> (f64, f64, f64) {
    let back = pose.inverse();
    let mut all: Vec<f64> = b.samples.iter().filter_map(|s| a.meets(pose.apply(s.at), mul(&pose.r, s.facing))).map(|m| m.0.abs()).collect();
    all.extend(a.samples.iter().filter_map(|s| b.meets(back.apply(s.at), mul(&back.r, s.facing))).map(|m| m.0.abs()));
    all.retain(|d| *d < NEAR * scale);
    let of = (a.samples.len() + b.samples.len()) as f64;
    (all.iter().filter(|d| **d < RIGHT * scale).count() as f64 / of, all.len() as f64 / of, all.iter().sum::<f64>() / all.len().max(1) as f64)
}

/// What pulls an object to its place.
pub struct Pull {
    pivot: Vec3,
    reach: f64,
    gate: f64,
    /// Only what is left of the diagonal and on it.
    pub m: [[f64; 6]; 6],
    pub r: [f64; 6],
    weight: f64,
}

impl Pull {
    pub fn new(pivot: Vec3, reach: f64, gate: f64) -> Self {
        Pull { pivot, reach, gate, m: [[0.0; 6]; 6], r: [0.0; 6], weight: 0.0 }
    }

    pub fn add(&mut self, at: Vec3, n: Vec3, off: f64) {
        let soft = (1.0 - (off / self.gate).powi(2)).max(0.0);
        self.push(at, n, off, soft * soft);
    }

    pub fn push(&mut self, at: Vec3, n: Vec3, off: f64, weight: f64) {
        self.weight += weight;
        let turn = cross(minus(at, self.pivot).map(|v| v / self.reach), n);
        let row = [turn[0], turn[1], turn[2], n[0], n[1], n[2]];
        for i in 0..6 {
            (0..=i).for_each(|j| self.m[i][j] += weight * row[i] * row[j]);
            self.r[i] += weight * row[i] * off;
        }
    }

    /// Nothing holds it along some way.
    pub fn loose(&self) -> bool {
        self.hold() < LOOSE
    }

    /// Lets the table count, too.
    pub fn rest(&mut self, on: Vec<(Vec3, Vec3, f64)>) {
        let share = TABLE * self.weight / on.len().max(1) as f64;
        on.into_iter().for_each(|(at, up, off)| self.push(at, up, off, share));
    }

    /// How firmly the least firm way to move is held, 0 to 1.
    fn hold(&self) -> f64 {
        let most = (0..6).map(|k| solve(&self.m, &std::array::from_fn(|i| f64::from(u8::from(i == k)))).map_or(f64::INFINITY, |x| x[k])).fold(0.0, f64::max);
        1.0 / (most * self.weight).max(1e-9)
    }

    fn step(mut self) -> Option<[f64; 6]> {
        // What the shape does not hold stays where it is.
        let all: f64 = (3..6).map(|i| self.m[i][i]).sum::<f64>().max(1e-9);
        (0..6).for_each(|i| self.m[i][i] += 1e-3 * all);
        solve(&self.m, &self.r)
    }
}

/// Two spots and how they lie to each other, whatever way the object is turned.
fn pair(a: &Spot, b: &Spot, step: f64, most: f64) -> Option<u32> {
    let d = minus(b.at, a.at);
    let far = dot(d, d).sqrt();
    if far < 2.0 * step || far > most {
        return None;
    }
    let d = d.map(|v| v / far);
    let (x, y, z) = (dot(a.facing, d), dot(b.facing, d), dot(a.facing, b.facing));
    // Two spots of the same flat part say nothing.
    if z > 0.94 && x.abs() < 0.17 {
        return None;
    }
    let turn = |v: f64| (v.clamp(-1.0, 1.0).acos() / std::f64::consts::PI * TURNS).min(TURNS - 1.0) as u32;
    Some((far / step) as u32 * 4096 + turn(x) * 256 + turn(y) * 16 + turn(z))
}

/// Turns a spot to the origin, facing along x.
fn upfront(s: &Spot) -> Pose {
    let x = s.facing;
    let y = normalize(cross(x, if x[0].abs() < 0.8 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    let r = [x, y, cross(x, y)];
    Pose { r, t: mul(&r, s.at).map(|v| -v) }
}

/// The turn about x of a place seen from `upfront`.
fn round(front: &Pose, p: Vec3) -> f64 {
    let q = front.apply(p);
    q[2].atan2(q[1])
}

/// Places where many pairs of spots are alike, by voting.
fn guesses(a: &Room, b: &Room) -> Vec<Pose> {
    let size = a.reach.min(b.reach);
    let (step, most) = (size / 12.0, 1.6 * size);
    let (ends, others) = (some(&a.spots, ENDS), some(&b.spots, ENDS));
    let fronts: Vec<Pose> = ends.iter().map(upfront).collect();
    let mut pairs: Vec<(u32, u16, f32)> = (0..ends.len()).into_par_iter().flat_map_iter(|i| {
        let (ends, fronts) = (&ends, &fronts);
        (0..ends.len()).filter(move |&j| j != i).filter_map(move |j| Some((pair(&ends[i], &ends[j], step, most)?, i as u16, round(&fronts[i], ends[j].at) as f32)))
    }).collect();
    pairs.par_sort_unstable_by_key(|p| (p.0, p.1));
    let mut of: HashMap<u32, (usize, usize)> = HashMap::new();
    let mut from = 0;
    for same in pairs.chunk_by(|a, b| a.0 == b.0) {
        of.insert(same[0].0, (from, same.len()));
        from += same.len();
    }
    /// Pairs as common as this say little; a part of them is enough.
    const COMMON: usize = 400;
    some(&others, STARTS).par_iter().flat_map_iter(|s| {
        let front = upfront(s);
        let mut votes = vec![0.0f32; ends.len() * ROUND];
        for o in &others {
            let Some(&(from, n)) = pair(s, o, step, most).and_then(|k| of.get(&k)) else { continue };
            let turn = round(&front, o.at) as f32;
            let every = n.div_ceil(COMMON);
            let weight = 1.0 / (n as f32).sqrt().max(4.0);
            for &(_, i, other) in pairs[from..from + n].iter().step_by(every) {
                let k = (((other - turn) / std::f32::consts::TAU).rem_euclid(1.0) * ROUND as f32) as usize % ROUND;
                votes[usize::from(i) * ROUND + k] += weight * every as f32;
            }
        }
        let mut best: Vec<(f32, usize)> = Vec::new();
        for i in 0..ends.len() {
            // Votes near a border go to both sides.
            let of = |k: usize| votes[i * ROUND + k % ROUND];
            let Some(top) = (0..ROUND).map(|k| (of(k) + of(k + 1), i * ROUND + k)).max_by(|a, b| a.0.total_cmp(&b.0)) else { continue };
            best.push(top);
        }
        best.sort_by(|a, b| b.0.total_cmp(&a.0));
        best.truncate(20);
        let fronts = &fronts;
        best.into_iter().map(move |(_, k)| {
            let (i, turn) = (k / ROUND, ((k % ROUND) as f64 + 1.0) / ROUND as f64 * std::f64::consts::TAU);
            let (sin, cos) = turn.sin_cos();
            let about = Pose { r: [[1.0, 0.0, 0.0], [0.0, cos, -sin], [0.0, sin, cos]], t: [0.0; 3] };
            fronts[i].inverse().after(&about).after(&front)
        })
    }).collect()
}

/// How far spots of `b` are apart between two places, on average, in mm.
fn shift(b: &Room, p: &Pose, q: &Pose) -> f64 {
    let few = some(&b.samples, 60);
    few.iter().map(|s| { let d = minus(p.apply(s.at), q.apply(s.at)); dot(d, d).sqrt() }).sum::<f64>() / few.len().max(1) as f64
}

/// The share of what one of them shows that the other one saw to be empty there, whichever is
/// more.
fn clash(a: &Room, b: &Room, pose: &Pose) -> f64 {
    let share = |from: &Room, to: &Room, pose: &Pose| {
        let empty = from.samples.iter().filter(|s| matches!(to.meets(pose.apply(s.at), mul(&pose.r, s.facing)), Meets::Nothing)).count();
        empty as f64 / from.samples.len().max(1) as f64
    };
    share(b, a, pose).max(share(a, b, &pose.inverse()))
}

/// Whether much of what both scans saw is elsewhere when they lie like this.
pub fn moved(a: &Room, b: &Room, pose: &Pose) -> bool {
    clash(a, b, pose) > MOVED && compare(a, b, pose, 1).against > RATHER
}

/// Two objects to be laid together.
pub struct Pair<'a> {
    things: [&'a Thing; 2],
    rooms: [Room; 2],
}

impl<'a> Pair<'a> {
    pub fn new(first: &'a Thing, second: &'a Thing) -> Self {
        let (a, b) = rayon::join(|| Room::new(first), || Room::new(second));
        Pair { things: [first, second], rooms: [a, b] }
    }

    /// How far the second object lies from itself between two places, on average, in mm.
    pub fn between(&self, p: &Pose, q: &Pose) -> f64 {
        shift(&self.rooms[1], p, q)
    }

    /// Places nearer to each other than this, in mm, are taken for the same one.
    fn near(&self) -> f64 {
        self.rooms[0].reach.min(self.rooms[1].reach) * 0.08
    }

    /// Takes out what is about the same as a better one before it.
    fn different(&self, fits: Vec<Fit>, most: usize) -> Vec<Fit> {
        let mut out: Vec<Fit> = Vec::new();
        for f in fits {
            if out.len() < most && out.iter().all(|p| shift(&self.rooms[1], &p.pose, &f.pose) > self.near()) {
                out.push(f);
            }
        }
        out
    }

    /// The places that fit best and are not about the same, the best first.
    pub fn places(&self) -> Vec<Fit> {
        let [a, b] = &self.rooms;
        // A rough look at all guesses, then a closer one at the best that differ.
        let mut rough: Vec<Fit> = guesses(a, b).par_iter().map(|g| compare(a, b, &settle(a, b, *g, &[2.5, 2.5], 8), 6)).collect();
        rough.par_sort_by(|a, b| b.score().total_cmp(&a.score()));
        const GATES: [f64; 15] = [3.0, 3.0, 3.0, 2.5, 2.5, 2.0, 2.0, 2.0, 1.5, 1.5, 1.5, 1.0, 1.0, 1.0, 1.0];
        let picked = self.different(rough, CLOSELY);
        let mut fits: Vec<Fit> = picked.par_iter().map(|f| compare(a, b, &settle(a, b, f.pose, &GATES, 2), 1)).collect();
        fits.sort_by(|a, b| b.score().total_cmp(&a.score()));
        self.closely(self.different(fits, 60), a.side.max(b.side) / 2.0)
    }

    /// Whether the object itself is elsewhere when all around it lies like this.
    pub fn moved(&self, pose: &Pose) -> bool {
        moved(&self.rooms[0], &self.rooms[1], pose)
    }

    /// How they lie together just there, without moving anything.
    pub fn there(&self, pose: Pose) -> Fit {
        let [a, b] = &self.rooms;
        let (x, y) = rayon::join(|| Skin::new(self.things[0], FINE), || Skin::new(self.things[1], FINE));
        let (tight, near, apart) = closeness(&x, &y, &pose, 1.0);
        Fit { tight, near, apart, ..compare(a, b, &pose, 1) }
    }

    /// What becomes of a place that is known to about `off` mm.
    pub fn at(&self, pose: Pose, off: f64) -> Option<Fit> {
        self.closely(vec![Fit { pose, against: 0.0, apart: 0.0, tight: 0.0, near: 0.0, hold: 0.0 }], off.max(FINE)).pop()
    }

    /// Lays them together ever more exactly, from spots this far apart to all of them.
    fn closely(&self, mut fits: Vec<Fit>, mut side: f64) -> Vec<Fit> {
        let [a, b] = &self.rooms;
        loop {
            side = side.max(FINE);
            let last = side <= FINE;
            let (x, y) = rayon::join(|| Skin::new(self.things[0], side), || Skin::new(self.things[1], side));
            let gates: &[f64] = if last { &[1.5, 1.2, 1.0, 1.0, 1.0, 0.7, 0.7, 0.7, 0.7, 0.7] } else { &[1.5, 1.5, 1.2, 1.2, 1.0, 1.0, 1.0] };
            fits.truncate(if side > 2.0 * FINE { 60 } else { 24 });
            fits.par_iter_mut().for_each(|f| {
                let (pose, hold) = adjust(&x, &y, b.middle, b.reach, f.pose, gates);
                let (tight, near, apart) = closeness(&x, &y, &pose, side / FINE);
                *f = Fit { tight, near, apart, hold, ..compare(a, b, &pose, 1) };
            });
            fits.sort_by(|a, b| b.score().total_cmp(&a.score()));
            fits = self.different(fits, 60);
            if last {
                return fits;
            }
            side /= 2.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn very_small_things_do_no_harm() {
        for half in [0.0, 1.0, 3.5] {
            let spots: Vec<Spot> = (0..600).map(|i| {
                let (axis, up) = (i % 3, f64::from(i / 3 % 2) * 2.0 - 1.0);
                let (u, v) = (f64::from(i / 6 % 10) / 4.5 - 1.0, f64::from(i / 60) / 4.5 - 1.0);
                let turn = |p: [f64; 3]| -> Vec3 { std::array::from_fn(|k| p[(k + axis as usize) % 3]) };
                Spot { at: turn([up, u, v]).map(|v| v * half), facing: turn([up, 0.0, 0.0]) }
            }).collect();
            let thing = Thing::made(spots, Vec::new(), None, Default::default());
            let places = Pair::new(&thing, &thing).places();
            println!("{half} {}", places.len());
            assert!(places.iter().all(|f| f.pose.t.iter().all(|v| v.is_finite())));
        }
    }
}
