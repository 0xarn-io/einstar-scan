//! Makes do with fewer triangles: pulls the two corners of an edge together where that changes
//! the shape least, again and again. Flat parts end up with few large triangles and curved
//! ones keep many small ones.
//!
//! The mesh is worked on in blocks of about the same size, all at the same time, each up to the
//! same error; what lies on the border of a block waits for the next round, when the blocks are
//! others.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
#[cfg(test)]
use std::collections::HashMap;

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::finish::{length, minus};
use crate::make::{curve, nearest};
use crate::planes::cross;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fewer {
    /// At most about so many triangles.
    Count(usize),
    /// As few as keep every point of the mesh there was within this distance in mm.
    Within(f64),
}

/// A mesh with what its corners carry along.
#[derive(Clone, Default)]
pub struct Shape {
    pub points: Vec<Vec3>,
    /// Red, green, blue and how well it was seen.
    pub looks: Vec<[f32; 4]>,
    pub triangles: Vec<[u32; 3]>,
}

/// So many triangles go into a block.
const BLOCK: usize = 50_000;
/// The last steps are done in one block when there are not more triangles than this.
const ONE: usize = 600_000;
/// No triangle may turn further than this at once (the cosine).
const TURN: f64 = 0.5;
/// No side gets shorter than so many steps.
const SHORTEST: f64 = 4.0;
/// How much an open rim counts compared with the surface.
const RIM: f64 = 4.0;
/// The error allowed in the first round and in the last, in mm.
const FIRST: f64 = 0.01;
const MOST: f64 = 20.0;
/// Two corners with more triangles than this stay, or there would be needles, and it takes long.
const AROUND: usize = 40;
const NONE: u32 = u32::MAX;

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The squares of the distances to some planes, added up: a symmetric 3 x 3 part, a vector
/// and a number, and how much area that stands for.
#[derive(Clone, Copy, Default)]
struct Error {
    a: [f64; 6],
    b: Vec3,
    c: f64,
    area: f64,
}

impl Error {
    /// To the plane through `p` with this direction.
    fn plane(n: Vec3, p: Vec3, weight: f64, area: f64) -> Self {
        let d = -dot(n, p);
        let a = [n[0] * n[0], n[0] * n[1], n[0] * n[2], n[1] * n[1], n[1] * n[2], n[2] * n[2]];
        Error { a: a.map(|v| v * weight), b: n.map(|v| v * d * weight), c: d * d * weight, area }
    }

    fn plus(&self, o: &Self) -> Self {
        Error { a: std::array::from_fn(|k| self.a[k] + o.a[k]), b: std::array::from_fn(|k| self.b[k] + o.b[k]), c: self.c + o.c, area: self.area + o.area }
    }

    /// The mean square of the distances from `p`.
    fn at(&self, p: Vec3) -> f64 {
        let a = &self.a;
        let m = [a[0] * p[0] + a[1] * p[1] + a[2] * p[2], a[1] * p[0] + a[3] * p[1] + a[4] * p[2], a[2] * p[0] + a[4] * p[1] + a[5] * p[2]];
        ((dot(m, p) + 2.0 * dot(self.b, p) + self.c) / self.area.max(1e-12)).max(0.0)
    }

    /// Where it is least. In a plane or along an edge that is not one point; `near` decides then.
    fn least(&self, near: Vec3) -> Vec3 {
        let bit = 1e-3 * (self.a[0] + self.a[3] + self.a[5]) + 1e-12;
        let [xx, xy, xz, yy, yz, zz] = self.a;
        let (xx, yy, zz) = (xx + bit, yy + bit, zz + bit);
        let r: Vec3 = std::array::from_fn(|k| bit * near[k] - self.b[k]);
        let (c0, c1, c2) = (yy * zz - yz * yz, xz * yz - xy * zz, xy * yz - xz * yy);
        let whole = xx * c0 + xy * c1 + xz * c2;
        if whole.abs() < 1e-30 {
            return near;
        }
        [
            (c0 * r[0] + c1 * r[1] + c2 * r[2]) / whole,
            (c1 * r[0] + (xx * zz - xz * xz) * r[1] + (xy * xz - xx * yz) * r[2]) / whole,
            (c2 * r[0] + (xy * xz - xx * yz) * r[1] + (xx * yy - xy * xy) * r[2]) / whole,
        ]
    }
}

/// The errors of the corners of a mesh: the planes of the triangles around them and, along
/// open rims, planes standing on those.
fn errors(points: &[Vec3], triangles: &[[u32; 3]]) -> Vec<Error> {
    let mut all = vec![Error::default(); points.len()];
    let mut edges: Vec<(u32, u32, u32)> = triangles.par_iter().zip(0u32..triangles.len() as u32).flat_map_iter(|(t, n)| (0..3).map(move |k| (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]), n))).collect();
    edges.par_sort_unstable();
    let normal = |t: [u32; 3]| {
        let [a, b, c] = t.map(|i| points[i as usize]);
        let n = cross(minus(b, a), minus(c, a));
        let l = length(n);
        (n.map(|v| v / l.max(1e-12)), l / 2.0)
    };
    for t in triangles {
        let (n, area) = normal(*t);
        let one = Error::plane(n, points[t[0] as usize], area, area);
        t.iter().for_each(|&i| all[i as usize] = all[i as usize].plus(&one));
    }
    for same in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).filter(|s| s.len() == 1) {
        let (a, b, t) = same[0];
        let along = minus(points[b as usize], points[a as usize]);
        let out = cross(along, normal(triangles[t as usize]).0);
        let l = length(out).max(1e-12);
        let one = Error::plane(out.map(|v| v / l), points[a as usize], RIM * l * l, 0.0);
        [a, b].iter().for_each(|&i| all[i as usize] = all[i as usize].plus(&one));
    }
    all
}

/// What is known about a corner through all rounds.
#[derive(Clone, Copy, Default)]
struct Corner {
    at: Vec3,
    look: [f32; 4],
    error: Error,
    /// Its number when it has to stay where it is, or NONE.
    held: u32,
}

/// Corners and triangles that are needed again and again, kept to save asking for memory.
#[derive(Default)]
struct Lists {
    by_a: Vec<u32>,
    by_b: Vec<u32>,
    shared: Vec<u32>,
    staying: Vec<u32>,
    watched: Vec<(u32, u32)>,
}

/// A part of the mesh that is worked on by itself.
struct Block {
    corners: Vec<Corner>,
    /// Those that triangles of other blocks use too, which stay.
    fixed: Vec<bool>,
    triangles: Vec<[u32; 3]>,
    /// The triangles around each corner, as chains: corner k of triangle t is 3 t + k.
    first: Vec<u32>,
    next: Vec<u32>,
    changes: Vec<u32>,
    /// Points of the mesh there was, chained by the triangle they are nearest to. Empty if
    /// nobody asked.
    points: Vec<Vec3>,
    first_point: Vec<u32>,
    next_point: Vec<u32>,
}

fn chain(first: u32, next: &[u32]) -> impl Iterator<Item = u32> + '_ {
    std::iter::successors(Some(first).filter(|&i| i != NONE), |&i| Some(next[i as usize]).filter(|&i| i != NONE))
}

impl Block {
    /// `points` come with the number of their triangle.
    fn new(corners: Vec<Corner>, fixed: Vec<bool>, triangles: Vec<[u32; 3]>, points: &[(Vec3, u32)]) -> Self {
        let (mut first, mut next) = (vec![NONE; corners.len()], vec![NONE; triangles.len() * 3]);
        for (i, &c) in (0u32..).zip(triangles.iter().flatten()) {
            next[i as usize] = std::mem::replace(&mut first[c as usize], i);
        }
        let (mut first_point, mut next_point) = (vec![NONE; if points.is_empty() { 0 } else { triangles.len() }], vec![NONE; points.len()]);
        for (i, p) in (0u32..).zip(points) {
            next_point[i as usize] = std::mem::replace(&mut first_point[p.1 as usize], i);
        }
        Block { changes: vec![0; corners.len()], corners, fixed, triangles, first, next, points: points.iter().map(|p| p.0).collect(), first_point, next_point }
    }

    /// The triangles around a corner.
    fn around(&self, c: u32) -> impl Iterator<Item = u32> + '_ {
        chain(self.first[c as usize], &self.next).map(|i| i / 3)
    }

    /// The corners next to one, each once, sorted.
    fn beside(&self, c: u32, out: &mut Vec<u32>) {
        out.clear();
        out.extend(self.around(c).flat_map(|t| self.triangles[t as usize]).filter(|&o| o != c));
        out.sort_unstable();
        out.dedup();
    }

    fn cost(&self, a: u32, b: u32) -> (f64, Vec3) {
        let (p, q) = (&self.corners[a as usize], &self.corners[b as usize]);
        let both = p.error.plus(&q.error);
        let middle = std::array::from_fn(|k| (p.at[k] + q.at[k]) / 2.0);
        let best = both.least(middle);
        // On a flat part all edges cost nothing; the short ones go first, for even triangles.
        let edge = minus(p.at, q.at);
        (both.at(best) + 1e-7 * dot(edge, edge), best)
    }

    /// Pulls edges together that cost no more than `most`, the cheapest first, until `goal`
    /// triangles are left. `within` is how far the points may get from the surface.
    /// They are `left` now; returns how many there are then.
    fn reduce(&mut self, most: f64, goal: usize, within: f64, step: f64, mut left: usize) -> usize {
        // Costs as whole numbers, to sort them.
        let rank = |v: f64| (v as f32).to_bits();
        let limit = rank(most);
        let entry = |me: &Block, a: u32, b: u32| {
            let (a, b) = (a.min(b), a.max(b));
            let cost = if me.fixed[a as usize] || me.fixed[b as usize] { u32::MAX } else { rank(me.cost(a, b).0) };
            (cost <= limit).then(|| Reverse((cost, a, b, me.changes[a as usize].wrapping_add(me.changes[b as usize]))))
        };
        let mut edges: Vec<(u32, u32)> = self.triangles.iter().filter(|t| t[0] != NONE).flat_map(|t| (0..3).map(|k| (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3])))).collect();
        edges.sort_unstable();
        edges.dedup();
        let mut queue: BinaryHeap<Reverse<(u32, u32, u32, u32)>> = edges.into_iter().filter_map(|(a, b)| entry(self, a, b)).collect();
        let mut lists = Lists::default();
        while left > goal {
            let Some(Reverse((_, a, b, changes))) = queue.pop() else { break };
            if self.changes[a as usize] == NONE || self.changes[b as usize] == NONE || self.changes[a as usize].wrapping_add(self.changes[b as usize]) != changes {
                continue;
            }
            let best = self.cost(a, b).1.map(|v| (v / step).round() * step);
            let Some(gone) = self.pull(a, b, best, within, step, &mut lists) else { continue };
            left -= gone;
            self.beside(a, &mut lists.by_a);
            queue.extend(lists.by_a.iter().filter_map(|&o| entry(self, a, o)));
        }
        left
    }

    /// Puts both corners at `to`, as the first one, if nothing bad comes of it. Returns how many
    /// triangles went.
    fn pull(&mut self, a: u32, b: u32, to: Vec3, within: f64, step: f64, lists: &mut Lists) -> Option<usize> {
        let Lists { by_a, by_b, shared, staying, watched } = lists;
        shared.clear();
        staying.clear();
        let (mut count_a, mut count_b) = (0, 0);
        for t in self.around(a) {
            count_a += 1;
            if self.triangles[t as usize].contains(&b) { shared.push(t) } else { staying.push(t) }
            if count_a > AROUND {
                return None;
            }
        }
        for t in self.around(b) {
            count_b += 1;
            if !self.triangles[t as usize].contains(&a) {
                staying.push(t);
            }
            if count_a + count_b > AROUND {
                return None;
            }
        }
        // The corners opposite the edge are all the two may have in common, or the surface
        // would close up on itself.
        self.beside(a, by_a);
        self.beside(b, by_b);
        let common = by_a.iter().filter(|c| by_b.binary_search(c).is_ok()).count();
        if common != shared.len() || shared.is_empty() || shared.len() > 2 {
            return None;
        }
        // An open rim has one triangle less than corners around.
        let (rim_a, rim_b) = (count_a < by_a.len(), count_b < by_b.len());
        if rim_a && rim_b && shared.len() == 2 {
            return None;
        }
        // Something has to be left: a tetrahedron, or a triangle.
        if by_a.len() + by_b.len() - common < if rim_a || rim_b { 4 } else { 6 } {
            return None;
        }
        let corner = |c: u32| if c == a || c == b { to } else { self.corners[c as usize].at };
        let normal = |[p, q, r]: [Vec3; 3]| cross(minus(q, p), minus(r, p));
        // The way all of it faces, for triangles that are so thin that they face nowhere.
        let facing = staying.iter().fold([0.0; 3], |sum: Vec3, &t| {
            let n = normal(self.triangles[t as usize].map(|c| self.corners[c as usize].at));
            std::array::from_fn(|k| sum[k] + n[k])
        });
        for &t in &*staying {
            let t = self.triangles[t as usize];
            let [p, q, r] = t.map(|c| self.corners[c as usize].at);
            let [x, y, z] = t.map(corner);
            let (old, new) = (normal([p, q, r]), normal([x, y, z]));
            let nothing = length(old) < 1e-9;
            if nothing && length(new) < 1e-9 {
                continue;
            }
            let old = if nothing { facing } else { old };
            let square = |a: Vec3, b: Vec3| dot(minus(a, b), minus(a, b));
            let (sides, were) = ([square(y, x), square(z, y), square(x, z)], [square(q, p), square(r, q), square(p, r)]);
            let longest = sides.iter().fold(0.0f64, |a, &b| a.max(b));
            let before = were.iter().fold(0.0f64, |a, &b| a.max(b));
            // Neither turned over nor a needle, unless it was one already.
            let thin = |twice: f64, side: f64| twice < 0.03 * side;
            if dot(old, new) <= TURN * length(old) * length(new) || thin(length(new), longest) && !thin(length(old), before) || sides.iter().zip(were).any(|(&now, was)| now < (SHORTEST * step).powi(2) && now < was) {
                return None;
            }
        }
        if !self.first_point.is_empty() {
            // Every point there was goes to the nearest of the triangles that are left here.
            watched.clear();
            for &t in staying.iter().chain(&*shared) {
                for i in chain(self.first_point[t as usize], &self.next_point) {
                    let p = self.points[i as usize];
                    let mut best = (f64::INFINITY, 0);
                    for &s in &*staying {
                        let d = minus(p, nearest(p, self.triangles[s as usize].map(corner)));
                        let d = dot(d, d);
                        if d < best.0 {
                            best = (d, s);
                        }
                    }
                    if best.0 > within * within {
                        return None;
                    }
                    watched.push((best.1, i));
                }
            }
            staying.iter().chain(&*shared).for_each(|&t| self.first_point[t as usize] = NONE);
            for &(t, i) in &*watched {
                self.next_point[i as usize] = std::mem::replace(&mut self.first_point[t as usize], i);
            }
        }
        let (p, q) = (self.corners[a as usize], self.corners[b as usize]);
        // The looks are those of the place on the edge that is nearest.
        let edge = minus(q.at, p.at);
        let share = (dot(minus(to, p.at), edge) / dot(edge, edge).max(1e-12)).clamp(0.0, 1.0) as f32;
        self.corners[a as usize] = Corner { at: to, look: std::array::from_fn(|k| p.look[k] + (q.look[k] - p.look[k]) * share), error: p.error.plus(&q.error), held: NONE };
        for &t in &*shared {
            for k in 0..3 {
                self.unlink(self.triangles[t as usize][k], t * 3 + k as u32);
            }
            self.triangles[t as usize] = [NONE; 3];
        }
        // What is left around `b` goes to the front of the chain of `a`.
        let mut last = NONE;
        let mut at = self.first[b as usize];
        while at != NONE {
            self.triangles[at as usize / 3][at as usize % 3] = a;
            (last, at) = (at, self.next[at as usize]);
        }
        if last != NONE {
            self.next[last as usize] = self.first[a as usize];
            self.first[a as usize] = self.first[b as usize];
        }
        (self.first[b as usize], self.changes[b as usize]) = (NONE, NONE);
        self.changes[a as usize] += 1;
        Some(shared.len())
    }

    /// Takes a triangle out of the chain of a corner.
    fn unlink(&mut self, c: u32, entry: u32) {
        let after = self.next[entry as usize];
        if self.first[c as usize] == entry {
            self.first[c as usize] = after;
            return;
        }
        let before = chain(self.first[c as usize], &self.next).find(|&i| self.next[i as usize] == entry).expect("is in the chain");
        self.next[before as usize] = after;
    }
}

/// The mesh while it is being worked on.
struct Whole {
    corners: Vec<Corner>,
    triangles: Vec<[u32; 3]>,
    /// Points of the mesh there was and the triangle each is nearest to, sorted by that. Empty
    /// if nobody asked.
    points: Vec<(u32, Vec3)>,
}

impl Whole {
    /// One round in blocks. Another `shift`, from 0 to 1, gives others.
    fn round(&mut self, shift: f64, most: f64, share: f64, within: f64, step: f64) {
        let at = |i: u32| self.corners[i as usize].at;
        let side = self.corners.iter().flat_map(|c| c.at).fold(1e-9, f64::max);
        let place = |t: &[u32; 3]| curve(std::array::from_fn(|k| (t.iter().map(|&i| at(i)[k]).sum::<f64>() / 3.0 / side + shift) / 2.0));
        let mut order: Vec<(u64, u32)> = self.triangles.par_iter().zip(0u32..self.triangles.len() as u32).map(|(t, n)| (place(t), n)).collect();
        order.par_sort_unstable();
        let blocks: Vec<&[(u64, u32)]> = order.chunks(BLOCK).collect();
        // Which block uses each corner; `NONE - 1` for more than one.
        let mut user = vec![NONE; self.corners.len()];
        for (n, list) in (0u32..).zip(&blocks) {
            for &(_, t) in *list {
                for c in self.triangles[t as usize] {
                    let u = &mut user[c as usize];
                    *u = if *u == NONE || *u == n { n } else { NONE - 1 };
                }
            }
        }
        let done: Vec<(Vec<u32>, Block)> = blocks
            .par_iter()
            .map(|list| {
                let mut used: Vec<u32> = list.iter().flat_map(|&(_, t)| self.triangles[t as usize]).collect();
                used.sort_unstable();
                used.dedup();
                let triangles: Vec<[u32; 3]> = list.iter().map(|&(_, t)| self.triangles[t as usize].map(|c| used.binary_search(&c).expect("listed above") as u32)).collect();
                let mut points = Vec::new();
                if !self.points.is_empty() {
                    for (n, &(_, t)) in (0u32..).zip(*list) {
                        let from = self.points.partition_point(|p| p.0 < t);
                        points.extend(self.points[from..].iter().take_while(|p| p.0 == t).map(|p| (p.1, n)));
                    }
                }
                let goal = (triangles.len() as f64 * share) as usize;
                let corners = used.iter().map(|&c| self.corners[c as usize]).collect();
                let fixed = used.iter().map(|&c| user[c as usize] == NONE - 1 || self.corners[c as usize].held != NONE).collect();
                let mut block = Block::new(corners, fixed, triangles, &points);
                block.reduce(most, goal, within, step, list.len());
                (used, block)
            })
            .collect();
        *self = Whole::from(done, self.corners.len());
    }

    /// Puts blocks together. `corners` is how many there were; those on borders are in
    /// several blocks, unchanged.
    fn from(blocks: Vec<(Vec<u32>, Block)>, corners: usize) -> Self {
        let mut number = vec![NONE; corners];
        let mut whole = Whole { corners: Vec::new(), triangles: Vec::new(), points: Vec::new() };
        for (used, block) in blocks {
            for (n, t) in block.triangles.iter().enumerate().filter(|t| t.1[0] != NONE) {
                let new = whole.triangles.len() as u32;
                whole.triangles.push(t.map(|c| {
                    let n = &mut number[used[c as usize] as usize];
                    if *n == NONE {
                        *n = whole.corners.len() as u32;
                        whole.corners.push(block.corners[c as usize]);
                    }
                    *n
                }));
                if let Some(&first) = block.first_point.get(n) {
                    whole.points.extend(chain(first, &block.next_point).map(|i| (new, block.points[i as usize])));
                }
            }
        }
        whole
    }
}

/// Takes triangles away. Corners are put at whole steps of `step` mm, as they are kept later.
/// `go` gets the share done.
pub fn fewer(shape: Shape, how: Fewer, step: f64, go: &mut dyn FnMut(f64) -> Result<(), String>) -> Result<Shape, String> {
    fewer_held(shape, &[], how, step, go).map(|s| s.0)
}

/// The same where some corners have to stay as they are, such as those other triangles use too.
/// Also returns which of these each corner is that is left, or NONE. An empty list holds none.
pub fn fewer_held(shape: Shape, held: &[bool], how: Fewer, step: f64, go: &mut dyn FnMut(f64) -> Result<(), String>) -> Result<(Shape, Vec<u32>), String> {
    go(0.0)?;
    let all = shape.triangles.len();
    let error = errors(&shape.points, &shape.triangles);
    let corners: Vec<Corner> = shape.points.iter().zip(&shape.looks).zip(error).zip(0u32..).map(|(((&at, &look), error), n)| Corner { at, look, error, held: if held.get(n as usize) == Some(&true) { n } else { NONE } }).collect();
    let mut whole = Whole { corners, triangles: shape.triangles, points: Vec::new() };
    let (goal, within) = match how {
        Fewer::Count(n) => (n, f64::INFINITY),
        Fewer::Within(mm) => {
            // Each corner there was is watched from one of its triangles.
            let mut seen = vec![false; whole.corners.len()];
            for (n, t) in (0u32..).zip(&whole.triangles) {
                for &c in t {
                    if !std::mem::replace(&mut seen[c as usize], true) {
                        whole.points.push((n, whole.corners[c as usize].at));
                    }
                }
            }
            (0, mm)
        }
    };
    // The error allowed goes up from round to round, so that it is about the same everywhere.
    let last = within.min(MOST);
    let mut most = FIRST.min(last / 4.0);
    let mut still = 0;
    for round in 0u32.. {
        let now = whole.triangles.len();
        // In blocks the number is only met about.
        if now <= goal + goal / 50 {
            break;
        }
        let share = match how {
            Fewer::Count(_) => (all as f64 / now as f64).ln() / (all as f64 / goal.max(1) as f64).ln().max(1e-9),
            Fewer::Within(_) => f64::from(round) / f64::from(round + 4),
        };
        go(share)?;
        // The last steps towards a number take the cheapest edges of all, in one block. With a
        // big one that would take long, and its blocks are much alike anyway.
        if let Fewer::Count(n) = how && (now <= 3 * n && now <= ONE || now <= BLOCK) {
            let used = (0..whole.corners.len() as u32).collect();
            let fixed = whole.corners.iter().map(|c| c.held != NONE).collect();
            let (corners, mut left) = (whole.corners.len(), now);
            let mut block = Block::new(whole.corners, fixed, whole.triangles, &[]);
            // Not at any price: some edges can not be pulled together, and others would pay for them.
            loop {
                let before = left;
                go((all as f64 / left as f64).ln() / (all as f64 / n as f64).ln().max(1e-9))?;
                left = block.reduce(most * most, n, within, step, left);
                if left <= n || most >= MOST || most > 0.5 && left as f64 > 0.97 * before as f64 {
                    break;
                }
                most *= 1.5;
            }
            whole = Whole::from(vec![(used, block)], corners);
            break;
        }
        // Every block may go down to its share of the number, or to where the last steps begin.
        let share = match how {
            Fewer::Count(n) => (if 3 * n <= ONE { 2.5 } else { 1.0 }) * n as f64 / now as f64,
            Fewer::Within(_) => 0.0,
        };
        whole.round([0.0, 0.37, 0.71, 0.19, 0.53][round as usize % 5], most * most, share, within, step);
        let gone = 1.0 - whole.triangles.len() as f64 / now as f64;
        if most >= last {
            // All that is allowed; a few more rounds for what lay on borders.
            still += 1;
            if gone < 0.02 || still > 4 {
                break;
            }
        } else {
            let near = matches!(how, Fewer::Count(n) if whole.triangles.len() < 3 * n);
            most = (most * if near { 1.3 } else if gone < 0.3 { 2.5 } else { 1.5 }).min(last);
        }
    }
    let from = whole.corners.iter().map(|c| c.held).collect();
    Ok((Shape { points: whole.corners.iter().map(|c| c.at).collect(), looks: whole.corners.iter().map(|c| c.look).collect(), triangles: whole.triangles }, from))
}

/// How many edges do not have exactly two triangles, one in each direction.
#[cfg(test)]
pub fn flaws(triangles: &[[u32; 3]]) -> usize {
    let mut edges: HashMap<(u32, u32), [u32; 2]> = HashMap::with_capacity(triangles.len() * 2);
    for t in triangles {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            edges.entry((a.min(b), a.max(b))).or_default()[usize::from(a > b)] += 1;
        }
    }
    edges.values().filter(|e| **e != [1, 1]).count()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A box with rounded noise on it: 30 x 20 x 10 mm, with a corner every `step` mm.
    pub fn block(step: f64, noise: f64) -> Shape {
        let size = [30.0, 20.0, 10.0];
        let n = size.map(|s: f64| (s / step).round() as i32);
        let mut number: HashMap<[i32; 3], u32> = HashMap::new();
        let mut shape = Shape::default();
        let mut corner = |at: [i32; 3], shape: &mut Shape| {
            *number.entry(at).or_insert_with(|| {
                let bump = |k: usize| noise * ((at[0] * 7919 + at[1] * 104_729 + at[2] * 1_299_709 + k as i32 * 15_485_863) as f64 * 0.618).sin();
                shape.points.push(std::array::from_fn(|k| f64::from(at[k]) * step + bump(k)));
                shape.looks.push([f64::from(at[0]) as f32, 0.0, 0.0, 8.0]);
                shape.points.len() as u32 - 1
            })
        };
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for side in [0, n[axis]] {
                for i in 0..n[u] {
                    for j in 0..n[v] {
                        let mut at = |di: i32, dj: i32| {
                            let mut c = [0; 3];
                            (c[axis], c[u], c[v]) = (side, i + di, j + dj);
                            corner(c, &mut shape)
                        };
                        let [a, b, c, d] = [at(0, 0), at(1, 0), at(1, 1), at(0, 1)];
                        shape.triangles.extend(if side > 0 { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] });
                    }
                }
            }
        }
        shape
    }

    pub fn volume(shape: &Shape) -> f64 {
        shape.triangles.iter().map(|t| { let [a, b, c] = t.map(|i| shape.points[i as usize]); dot(a, cross(b, c)) / 6.0 }).sum()
    }

    fn off(from: &Shape, to: &Shape) -> f64 {
        crate::make::apart(&from.points, &to.points, &to.triangles).worst
    }

    #[test]
    fn a_box_needs_few_triangles() {
        let whole = block(0.25, 0.01);
        assert_eq!(flaws(&whole.triangles), 0);
        let small = fewer(whole.clone(), Fewer::Within(0.05), 0.001, &mut |_| Ok(())).unwrap();
        println!("{} triangles to {}, {:.3} mm off, volume {:.1} to {:.1}", whole.triangles.len(), small.triangles.len(), off(&whole, &small), volume(&whole), volume(&small));
        assert!(small.triangles.len() < whole.triangles.len() / 50 && off(&whole, &small) <= 0.0501 && flaws(&small.triangles) == 0);
        assert!((volume(&small) / volume(&whole) - 1.0).abs() < 0.005);
        // A number is kept to, and the whole thing stays closed.
        let some = fewer(whole.clone(), Fewer::Count(500), 0.01, &mut |_| Ok(())).unwrap();
        println!("asked for 500: {} triangles, {:.3} mm off", some.triangles.len(), off(&whole, &some));
        assert!(some.triangles.len() <= 500 && some.triangles.len() > 450 && off(&whole, &some) < 0.2 && flaws(&some.triangles) == 0);
        assert!(fewer(whole, Fewer::Count(500), 0.01, &mut |_| Err("stopped".into())).is_err());
    }

    #[test]
    fn an_open_rim_stays_where_it_is() {
        let mut whole = block(0.5, 0.0);
        // Without its top.
        whole.triangles.retain(|t| t.iter().any(|&i| whole.points[i as usize][2] < 9.9));
        let whole = crate::closed::used(whole);
        let rim = |s: &Shape| { let high = s.points.iter().map(|p| p[2]).fold(0.0, f64::max); let wide = s.points.iter().map(|p| p[0]).fold(0.0, f64::max); (high, wide) };
        let small = fewer(whole.clone(), Fewer::Within(0.05), 0.01, &mut |_| Ok(())).unwrap();
        println!("{} triangles to {}", whole.triangles.len(), small.triangles.len());
        assert!(small.triangles.len() < 200 && off(&whole, &small) <= 0.0501);
        assert!((rim(&small).0 - 10.0).abs() < 0.05 && (rim(&small).1 - 30.0).abs() < 0.05);
    }
}
