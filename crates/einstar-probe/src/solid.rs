//! Makes one solid body of a mesh that has holes, as a print needs it. For any place it can be
//! told how much of all around it is covered by the mesh as seen from there: all of it inside of
//! a closed thing, nothing outside, and a part of it where there are holes. The new surface is
//! where that is as much as on the old surface near there, in the middle between its two sides:
//! half on a closed thing, less where much is missing. So it lies on the old one wherever there is
//! one, goes on from its edges the way it bends, is always closed, and never runs through itself.

use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::finish::{length, minus, rims};
use crate::make::curve;
use crate::mesh::root;
use crate::planes::cross;
use crate::slim::slim;
use crate::track::dot;

/// Groups of triangles further away than so many times their size are taken as a whole.
const FAR: f64 = 2.2;
const LEAF: usize = 8;
/// The same for how much is covered on the surface, which need not be as exact.
const EVENLY: f64 = 1.5;
/// Surface that covers less than this share of all around itself is almost flat, and the share
/// the new surface goes by where it is flat.
const ROUND: f64 = 0.12;
const FLAT: f64 = 0.3;
/// An edge goes around like that of a cloth when it has this share of the area a circle as long
/// as it would have.
const CLOTH: f64 = 0.1;
/// And when the surface at the edge looks up like this on the whole (the cosine). Around the open
/// back of a thing it looks sideways.
const LIES: f64 = 0.5;
/// The wall below an edge is evened out over so many steps each way.
const EVEN: f64 = 4.0;
/// New corners keep this share of an edge of the lattice away from its ends, so that no triangle
/// is so thin that rounding could turn it over.
const CLEAR: f64 = 0.06;
/// Edges shorter than this share of a step are pulled together in the end.
const SHORT: f64 = 0.4;
/// So many places are looked at before anyone is told.
const SOME: usize = 1 << 16;

/// Triangles that lie together.
#[derive(Clone, Copy)]
struct Group {
    low: Vec3,
    high: Vec3,
    /// The middle of its surface, and how far from there it goes.
    at: Vec3,
    reach: f64,
    area: f64,
    /// Its faces summed up, and the same times how far each is from the middle.
    way: Vec3,
    bend: [Vec3; 3],
    /// And times that once more. Of its places k and l only those in `PAIRS`, as it is the same
    /// the other way round.
    curl: [[f64; 6]; 3],
    /// How much is covered on the surface itself, in the middle between its two sides.
    lean: f64,
}

const PAIRS: [(usize, usize); 6] = [(0, 0), (1, 1), (2, 2), (0, 1), (0, 2), (1, 2)];

const NOTHING: Group = Group { low: [f64::INFINITY; 3], high: [f64::NEG_INFINITY; 3], at: [0.0; 3], reach: 0.0, area: 0.0, way: [0.0; 3], bend: [[0.0; 3]; 3], curl: [[0.0; 6]; 3], lean: 0.0 };

impl Group {
    /// How far along a line, between `near` and `far`, its box begins.
    fn entered(&self, p: Vec3, way: Vec3, mut near: f64, mut far: f64) -> Option<f64> {
        // One without faces has no sides to pass by.
        if self.low[0] > self.high[0] {
            return None;
        }
        for k in 0..3 {
            if way[k].abs() < 1e-12 {
                if p[k] < self.low[k] || p[k] > self.high[k] {
                    return None;
                }
                continue;
            }
            let (a, b) = ((self.low[k] - p[k]) / way[k], (self.high[k] - p[k]) / way[k]);
            (near, far) = (near.max(a.min(b)), far.min(a.max(b)));
        }
        (near <= far).then_some(near)
    }
}

fn joined<'a>(parts: impl Iterator<Item = &'a Group> + Clone) -> Group {
    let mut g = NOTHING;
    for p in parts.clone() {
        g.area += p.area;
        for k in 0..3 {
            (g.low[k], g.high[k]) = (g.low[k].min(p.low[k]), g.high[k].max(p.high[k]));
            g.at[k] += p.at[k] * p.area;
            g.way[k] += p.way[k];
        }
    }
    if g.area <= 0.0 {
        g.at = std::array::from_fn(|k| if g.low[k] <= g.high[k] { (g.low[k] + g.high[k]) / 2.0 } else { 0.0 });
    } else {
        g.at = g.at.map(|v| v / g.area);
    }
    for p in parts {
        let from = minus(p.at, g.at);
        for i in 0..3 {
            for j in 0..3 {
                g.bend[i][j] += p.bend[i][j] + p.way[i] * from[j];
            }
            for (n, (k, l)) in PAIRS.into_iter().enumerate() {
                g.curl[i][n] += p.curl[i][n] + p.bend[i][k] * from[l] + p.bend[i][l] * from[k] + p.way[i] * from[k] * from[l];
            }
        }
    }
    let far: Vec3 = std::array::from_fn(|k| (g.high[k] - g.at[k]).max(g.at[k] - g.low[k]).max(0.0));
    g.reach = length(far);
    g
}

/// The triangles of a mesh in groups of groups, to tell quickly what is inside of it and what a
/// line meets.
pub struct Body {
    faces: Vec<[Vec3; 3]>,
    /// Group 1 holds all; those of group n are 2 n and 2 n + 1. The last `leaves` hold faces.
    groups: Vec<Group>,
    leaves: usize,
}

impl Body {
    pub fn new(points: &[Vec3], triangles: &[[u32; 3]]) -> Self {
        let used = || triangles.par_iter().flat_map_iter(|t| t.iter().map(|&c| points[c as usize]));
        let low = used().reduce(|| [f64::INFINITY; 3], |a, b| std::array::from_fn(|k| a[k].min(b[k])));
        let high = used().reduce(|| [f64::NEG_INFINITY; 3], |a, b| std::array::from_fn(|k| a[k].max(b[k])));
        let size = (0..3).map(|k| high[k] - low[k]).fold(1e-9, f64::max);
        let corners = |t: &[u32; 3]| t.map(|c| points[c as usize]);
        let mut keys: Vec<(u64, u32)> = triangles.par_iter().zip(0u32..triangles.len() as u32).map(|(t, n)| { let p = corners(t); (curve(std::array::from_fn(|k| ((p[0][k] + p[1][k] + p[2][k]) / 3.0 - low[k]) / size)), n) }).collect();
        keys.par_sort_unstable();
        let order: Vec<u32> = keys.into_iter().map(|k| k.1).collect();
        let faces: Vec<[Vec3; 3]> = order.par_iter().map(|&n| corners(&triangles[n as usize])).collect();
        let leaves = faces.len().div_ceil(LEAF).next_power_of_two();
        let one = |p: &[Vec3; 3]| {
            let way = cross(minus(p[1], p[0]), minus(p[2], p[0])).map(|v| v / 2.0);
            let at: Vec3 = std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
            // How a triangle is spread around its middle.
            let spread = PAIRS.map(|(k, l)| p.iter().map(|c| (c[k] - at[k]) * (c[l] - at[l])).sum::<f64>() / 12.0);
            Group { low: std::array::from_fn(|k| p[0][k].min(p[1][k]).min(p[2][k])), high: std::array::from_fn(|k| p[0][k].max(p[1][k]).max(p[2][k])), at, area: length(way), way, curl: way.map(|w| spread.map(|s| w * s)), ..NOTHING }
        };
        let last: Vec<Group> = faces.par_chunks(LEAF).map(|some| joined(some.iter().map(one).collect::<Vec<_>>().iter())).collect();
        let mut groups = vec![NOTHING; leaves];
        groups.extend(last);
        groups.resize(2 * leaves, NOTHING);
        for n in (1..leaves).rev() {
            groups[n] = joined(groups[2 * n..2 * n + 2].iter());
        }
        Body { faces, groups, leaves }
    }

    fn of(&self, group: usize) -> std::ops::Range<usize> {
        let first = ((group - self.leaves) * LEAF).min(self.faces.len());
        first..(first + LEAF).min(self.faces.len())
    }

    /// How much of all around is covered as seen from here: 1 inside of a closed thing, 0 outside.
    pub fn covered(&self, p: Vec3) -> f64 {
        let mut sum = 0.0;
        let mut stack = [0usize; 64];
        let mut left = 1;
        stack[0] = 1;
        while left > 0 {
            left -= 1;
            let n = stack[left];
            let g = &self.groups[n];
            if g.low[0] > g.high[0] {
                continue;
            }
            let to = minus(g.at, p);
            let far = dot(to, to);
            if far > (FAR * g.reach).powi(2) && far > 0.0 {
                let one = 1.0 / far.sqrt();
                let three = one * one * one;
                let turned: Vec3 = std::array::from_fn(|i| dot(g.bend[i], to));
                let five = three * one * one;
                sum += three * (dot(g.way, to) + g.bend[0][0] + g.bend[1][1] + g.bend[2][2]) - 3.0 * five * dot(to, turned);
                let c = &g.curl;
                let evenly = (0..3).map(|i| to[i] * (c[i][0] + c[i][1] + c[i][2])).sum::<f64>();
                let along = to[0] * (c[0][0] + c[1][3] + c[2][4]) + to[1] * (c[0][3] + c[1][1] + c[2][5]) + to[2] * (c[0][4] + c[1][5] + c[2][2]);
                let all: f64 = (0..3).map(|i| to[i] * PAIRS.iter().enumerate().map(|(n, &(k, l))| c[i][n] * to[k] * to[l] * if k == l { 1.0 } else { 2.0 }).sum::<f64>()).sum();
                sum += -1.5 * five * (2.0 * along + evenly) + 7.5 * five * one * one * all;
            } else if n >= self.leaves {
                sum += self.faces[self.of(n)].iter().map(|f| seen(f.map(|c| minus(c, p)))).sum::<f64>();
            } else {
                (stack[left], stack[left + 1]) = (2 * n, 2 * n + 1);
                left += 2;
            }
        }
        sum / (4.0 * PI)
    }

    /// How much of all around is covered on the surface itself, in the middle between its two
    /// sides, for each group of faces.
    fn leans(&self, step: f64, covered: impl Fn(Vec3) -> f64 + Sync) -> Vec<f64> {
        (self.leaves..2 * self.leaves).into_par_iter().map(|n| {
            let area = |f: &[Vec3; 3]| length(cross(minus(f[1], f[0]), minus(f[2], f[0])));
            let Some(f) = self.faces[self.of(n)].iter().max_by(|a, b| area(a).total_cmp(&area(b))).filter(|f| area(f) > 0.0) else { return 0.0 };
            let way = cross(minus(f[1], f[0]), minus(f[2], f[0]));
            let way = way.map(|v| v / length(way) * 0.002 * step);
            let at = |side: f64| -> Vec3 { std::array::from_fn(|k| (f[0][k] + f[1][k] + f[2][k]) / 3.0 + side * way[k]) };
            (covered(at(1.0)) + covered(at(-1.0))) / 2.0
        }).collect()
    }

    fn lean_on(&mut self, leans: Vec<f64>) {
        for (n, lean) in leans.into_iter().enumerate() {
            self.groups[self.leaves + n].lean = lean;
        }
        for n in (1..self.leaves).rev() {
            let (a, b) = (self.groups[2 * n], self.groups[2 * n + 1]);
            self.groups[n].lean = (a.lean * a.area + b.lean * b.area) / (a.area + b.area).max(1e-30);
        }
    }

    /// The same for any place, as the surface all around has it: what is close counts most.
    fn lean(&self, p: Vec3, close: f64) -> f64 {
        let (mut sum, mut all) = (0.0, 0.0);
        let mut stack = [0usize; 64];
        let mut left = 1;
        stack[0] = 1;
        while left > 0 {
            left -= 1;
            let n = stack[left];
            let g = &self.groups[n];
            if g.area <= 0.0 {
                continue;
            }
            let to = minus(g.at, p);
            let far = dot(to, to);
            if n >= self.leaves || far > (EVENLY * g.reach).powi(2) {
                let far = far + close * close;
                let much = g.area / (far * far.sqrt());
                (sum, all) = (sum + much * g.lean, all + much);
            } else {
                (stack[left], stack[left + 1]) = (2 * n, 2 * n + 1);
                left += 2;
            }
        }
        sum / all.max(1e-300)
    }

    /// The first face a line from `p` meets on its way, after `from` and before `most`: how far
    /// it is, and its number among the faces. `way` has the length 1.
    pub fn met(&self, p: Vec3, way: Vec3, from: f64, most: f64) -> Option<(f64, usize)> {
        let (mut best, mut found) = (most, None);
        let enters = |g: &Group, best: f64| g.entered(p, way, from, best);
        let mut stack = [(0usize, 0.0f64); 64];
        let mut left = usize::from(enters(&self.groups[1], best).is_some());
        stack[0] = (1, from);
        while left > 0 {
            left -= 1;
            let (n, near) = stack[left];
            if near > best {
                continue;
            }
            if n >= self.leaves {
                for i in self.of(n) {
                    let [a, b, c] = self.faces[i];
                    let (u, v) = (minus(b, a), minus(c, a));
                    let h = cross(way, v);
                    let d = dot(u, h);
                    if d.abs() < 1e-15 {
                        continue;
                    }
                    let s = minus(p, a);
                    let x = dot(s, h) / d;
                    let q = cross(s, u);
                    let y = dot(way, q) / d;
                    let far = dot(v, q) / d;
                    if x >= 0.0 && y >= 0.0 && x + y <= 1.0 && far > from && far < best {
                        (best, found) = (far, Some(i));
                    }
                }
                continue;
            }
            let (a, b) = (enters(&self.groups[2 * n], best), enters(&self.groups[2 * n + 1], best));
            let mut both = [(2 * n, a), (2 * n + 1, b)];
            // The closer one comes off the stack first.
            if a.unwrap_or(f64::INFINITY) < b.unwrap_or(f64::INFINITY) {
                both.swap(0, 1);
            }
            for (n, near) in both {
                if let Some(near) = near {
                    stack[left] = (n, near);
                    left += 1;
                }
            }
        }
        found.map(|i| (best, i))
    }

    /// The direction a face looks, with the length 1.
    pub fn way(&self, face: usize) -> Vec3 {
        let [a, b, c] = self.faces[face];
        let n = cross(minus(b, a), minus(c, a));
        n.map(|v| v / length(n).max(1e-30))
    }
}

/// How much a triangle covers as seen from 0, of 4 pi in all. More than 0 from behind it.
fn seen([a, b, c]: [Vec3; 3]) -> f64 {
    let (x, y, z) = (length(a), length(b), length(c));
    2.0 * dot(a, cross(b, c)).atan2(x * y * z + dot(a, b) * z + dot(b, c) * x + dot(c, a) * y)
}

/// What came out, in the space the points were given in.
pub struct Solid {
    pub points: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    /// The bodies beside the largest that were left out, each with its volume in cubic mm.
    pub others: Vec<f64>,
    /// Hollows inside that were filled, the same way.
    pub hollows: Vec<f64>,
}

/// A place in the lattice: a cube's corner, or its middle. Its four kinds of neighbours make
/// pyramids with four corners that fill the space and are all alike.
type Node = u64;

const ZERO: i64 = 1 << 20;

fn cell(at: [i64; 3]) -> u64 {
    at.iter().enumerate().fold(0, |key, (k, v)| key | ((v + ZERO) as u64 & 0x1f_ffff) << (21 * k))
}

fn at(cell: u64) -> [i64; 3] {
    std::array::from_fn(|k| (cell >> (21 * k) & 0x1f_ffff) as i64 - ZERO)
}

struct Lattice {
    from: Vec3,
    step: f64,
}

impl Lattice {
    fn place(&self, node: Node) -> Vec3 {
        let (c, half) = (at(node >> 1), if node & 1 == 1 { 0.5 } else { 0.0 });
        std::array::from_fn(|k| self.from[k] + (c[k] as f64 + half) * self.step)
    }

    /// The twelve pyramids that belong to a cube: around the lines from its middle to the three
    /// next ones.
    fn pyramids(c: u64) -> impl Iterator<Item = [Node; 4]> {
        let here = at(c);
        (0..3usize).flat_map(move |a| {
            let moved = |by: [i64; 3]| cell(std::array::from_fn(|k| here[k] + by[k]));
            let mut next = [0; 3];
            next[a] = 1;
            let ends = [c << 1 | 1, moved(next) << 1 | 1];
            let round = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(x, y)| {
                let mut by = [0; 3];
                (by[a], by[(a + 1) % 3], by[(a + 2) % 3]) = (1, x, y);
                moved(by) << 1
            });
            (0..4).map(move |i| [ends[0], ends[1], round[i], round[(i + 1) % 4]])
        })
    }

    /// For each pyramid of a cube and each of its corners: how far away the cube is that has the
    /// pyramid behind the face across from that corner.
    fn behind() -> [[[i64; 3]; 4]; 12] {
        let cubes = (0..27).map(|i| [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1]);
        let around: Vec<([i64; 3], usize, [Node; 4])> = cubes.flat_map(|c| Self::pyramids(cell(c)).enumerate().map(move |(n, p)| (c, n, p))).collect();
        let mut all = [[[0; 3]; 4]; 12];
        for (_, n, p) in around.iter().filter(|a| a.0 == [0; 3]) {
            for i in 0..4 {
                let other = around.iter().find(|(c, m, q)| (*c, m) != ([0; 3], n) && (0..4).all(|k| k == i || q.contains(&p[k])));
                all[*n][i] = other.expect("there is one behind each face").0;
            }
        }
        all
    }
}

/// The corners of a pyramid so that the ones inside come first, turned as it was.
const TURNS: [[usize; 4]; 16] = {
    let mut all = [[0, 1, 2, 3]; 16];
    all[0b0001] = [0, 1, 2, 3];
    all[0b0010] = [1, 0, 3, 2];
    all[0b0100] = [2, 0, 1, 3];
    all[0b1000] = [3, 0, 2, 1];
    all[0b0011] = [0, 1, 2, 3];
    all[0b0101] = [0, 2, 3, 1];
    all[0b1001] = [0, 3, 1, 2];
    all[0b0110] = [1, 2, 0, 3];
    all[0b1010] = [1, 3, 2, 0];
    all[0b1100] = [2, 3, 0, 1];
    // With one outside that one comes first.
    all[0b1110] = [0, 1, 2, 3];
    all[0b1101] = [1, 0, 3, 2];
    all[0b1011] = [2, 0, 1, 3];
    all[0b0111] = [3, 0, 2, 1];
    all
};

/// The edge of the lattice a new corner is on.
type Edge = (Node, Node);

/// The mean of each and its neighbours up to `wide` places away, going round.
fn evened(all: &[Vec3], wide: usize) -> Vec<Vec3> {
    let (n, many) = (all.len(), (2 * wide + 1) as f64);
    let mut sum = (0..=2 * wide).fold([0.0; 3], |s: Vec3, i| std::array::from_fn(|k| s[k] + all[(i + n - wide) % n][k]));
    (0..n).map(|i| {
        let mean = sum.map(|v| v / many);
        let (gone, new) = (all[(i + n - wide) % n], all[(i + wide + 1) % n]);
        sum = std::array::from_fn(|k| sum[k] + new[k] - gone[k]);
        mean
    }).collect()
}

/// Walls straight down to the foot from the edges where the mesh ends like a cloth, seen from
/// above. Around a hole in something they would make a shaft, so there are none.
fn skirts(points: &mut Vec<Vec3>, triangles: &[[u32; 3]], step: f64, foot: f64) -> Vec<[u32; 3]> {
    let mut all: Vec<(u32, u32, bool, u32)> = triangles.par_iter().flat_map_iter(|t| (0..3).map(|k| (t[k], t[(k + 1) % 3], t[(k + 2) % 3]))).map(|(a, b, c)| (a.min(b), a.max(b), a > b, c)).collect();
    all.par_sort_unstable();
    // Each with the third corner of its triangle.
    let mut open: Vec<((u32, u32), u32)> = all.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).filter(|s| s.len() == 1).map(|s| (if s[0].2 { (s[0].0, s[0].1) } else { (s[0].1, s[0].0) }, s[0].3)).collect();
    open.sort_unstable();
    let third: HashMap<(u32, u32), u32> = open.iter().copied().collect();
    let open: Vec<(u32, u32)> = open.into_iter().map(|o| o.0).collect();
    let mut walls = Vec::new();
    for rim in rims(&open) {
        let n = rim.len();
        let side = |i: usize| (rim[i], rim[(i + 1) % n]);
        let (mut turned, mut around) = (0.0, 0.0);
        for (a, b) in (0..n).map(side) {
            let (p, q, o) = (points[a as usize], points[b as usize], points[rim[0] as usize]);
            turned += ((p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0])) / 2.0;
            around += (q[0] - p[0]).hypot(q[1] - p[1]);
        }
        // What fills it looks down then, and has some width.
        if -turned < CLOTH * around * around / (4.0 * PI) {
            continue;
        }
        let along = (0..n).map(side).map(|(a, b)| length(minus(points[a as usize], points[b as usize]))).sum::<f64>() / n as f64;
        let wide = ((EVEN * step / along.max(1e-9)).round() as usize).min(n / 8);
        // Which way the surface goes on from its edge. Where that is down, a wall would only
        // stand close behind it.
        let on: Vec<Vec3> = (0..n).map(|i| {
            let (a, b) = side(i);
            let Some(&c) = third.get(&(a, b)) else { return [0.0; 3] };
            let (p, e) = (points[a as usize], minus(points[b as usize], points[a as usize]));
            let to = minus(points[c as usize], p);
            let share = dot(to, e) / dot(e, e).max(1e-18);
            let to: Vec3 = std::array::from_fn(|k| to[k] - e[k] * share);
            to.map(|v| v / length(to).max(1e-9))
        }).collect();
        let down: Vec<bool> = evened(&on, wide).iter().map(|v| v[2] < -0.5 * length(*v)).collect();
        let (mut up, mut edge) = (0.0, 0.0);
        for i in (0..n).filter(|i| !down[*i]) {
            let (a, b) = side(i);
            let Some(&c) = third.get(&(a, b)) else { continue };
            let [a, b, c] = [a, b, c].map(|c| points[c as usize]);
            let (way, long) = (cross(minus(a, b), minus(c, b)), length(minus(b, a)));
            up += long * way[2] / length(way).max(1e-12);
            edge += long;
        }
        if up < LIES * edge {
            continue;
        }
        // An edge is ragged. Each tooth would get a thin pillar, so below it the wall is even.
        let top: Vec<Vec3> = rim.iter().map(|&c| points[c as usize]).collect();
        let even = evened(&evened(&top, wide), wide);
        let first = points.len() as u32;
        points.extend(top.iter().zip(&even).map(|(p, e)| [e[0], e[1], (p[2] - step).max(foot)]));
        points.extend(even.iter().map(|e| [e[0], e[1], foot]));
        for i in (0..n).filter(|i| !down[*i]) {
            let ((a, b), j) = (side(i), (i + 1) % n);
            let [c, d, e, f] = [i, j, n + i, n + j].map(|k| first + k as u32);
            walls.extend([[a, b, d], [a, d, c], [c, d, f], [c, f, e]]);
        }
    }
    walls
}

/// The share of all around that is covered where the new surface goes, for what is covered on the
/// old surface near there. On a round thing both are the same all over, however little of it there
/// is, so the surface goes on round.
fn level(lean: f64) -> f64 {
    // What is almost flat would get a back as deep as it is wide. It gets a shallow one.
    let up = if lean < ROUND { FLAT - (FLAT - ROUND) / ROUND * lean } else { lean };
    // Further away than half from what is covered there the old surface itself would go.
    up.min(lean + 0.42).clamp(0.03, 0.5)
}

/// Makes a solid of these triangles, with corners about `step` apart. With `foot` it stands on
/// a flat face at this height, and what is missing between it and there is made up. Only the
/// largest body stays, without hollows; with `all`, every one and every hollow that has at least
/// this share of its surface.
pub fn solid(points: &[Vec3], triangles: &[[u32; 3]], step: f64, foot: Option<f64>, all: Option<f64>, go: &mut dyn FnMut(f64) -> bool) -> Result<Option<Solid>, String> {
    let (mut points, mut triangles) = (points.to_vec(), triangles.to_vec());
    if let Some(foot) = foot {
        let walls = skirts(&mut points, &triangles, step, foot);
        triangles.extend(walls);
    }
    let mut body = Body::new(&points, &triangles);
    let room = body.groups[1];
    if room.low[0] > room.high[0] {
        return Err("there is nothing of the mesh to make a solid of".into());
    }
    // The foot lies a quarter of a step above one layer and below the next, so that each corner
    // in it has its place in the middle of an edge.
    let low = foot.map_or(room.low[2], |f| f.min(room.low[2]));
    // Sideways it lies a little beside everything, or a straight wall could go right through its
    // places, and those are then neither inside nor outside.
    let from = [room.low[0] - 0.37 * step, room.low[1] - 0.41 * step, foot.map_or(low - 0.39 * step, |f| f - 0.25 * step)];
    let grid = Lattice { from, step };
    if (0..3).any(|k| (room.high[k] - room.low[k]) / step > (ZERO / 2) as f64) {
        return Err("the mesh is too large for so much detail".into());
    }
    // Over 0 inside. What is missing at the foot is closed by the same mesh upside down below it.
    let covered = |body: &Body, p: Vec3| body.covered(p) + foot.map_or(0.0, |f| body.covered([p[0], p[1], 2.0 * f - p[2]]));
    let leans = body.leans(step, |p| covered(&body, p));
    body.lean_on(leans);
    let inside = |p: Vec3| -> f64 {
        if foot.is_some_and(|f| p[2] < f) {
            return -0.5;
        }
        covered(&body, p) - level(body.lean(p, step))
    };

    // All cubes the old surface goes through, and then on from each the new one goes through.
    let mut next: Vec<u64> = body
        .faces
        .par_iter()
        .flat_map_iter(|f| {
            let low: [i64; 3] = std::array::from_fn(|k| ((f[0][k].min(f[1][k]).min(f[2][k]) - from[k]) / step).floor() as i64);
            let high: [i64; 3] = std::array::from_fn(|k| ((f[0][k].max(f[1][k]).max(f[2][k]) - from[k]) / step).floor() as i64);
            (low[2]..=high[2]).flat_map(move |z| (low[1]..=high[1]).flat_map(move |y| (low[0]..=high[0]).map(move |x| cell([x, y, z]))))
        })
        .collect();
    next.par_sort_unstable();
    next.dedup();
    let (mut done, mut known): (HashSet<u64>, HashMap<Node, f32>) = Default::default();
    let mut pieces: Vec<[Node; 4]> = Vec::new();
    // Nobody can know how far it goes across the holes.
    let expected = next.len() as f64 * 4.0;
    let behind = Lattice::behind();
    while !next.is_empty() {
        done.extend(&next);
        let mut new: Vec<Node> = next.par_iter().flat_map_iter(|&c| Lattice::pyramids(c).flatten()).collect();
        new.par_sort_unstable();
        new.dedup();
        new.retain(|n| !known.contains_key(n));
        for some in new.chunks(SOME) {
            if !go(0.05 + 0.55 * (known.len() as f64 / (known.len() as f64 + expected))) {
                return Ok(None);
            }
            let values: Vec<f32> = some.par_iter().map(|&n| inside(grid.place(n)) as f32).collect();
            known.extend(some.iter().copied().zip(values));
        }
        let found: Vec<(Vec<[Node; 4]>, Vec<u64>)> = next.par_iter().map(|&c| {
            let (here, mut split, mut on) = (at(c), Vec::new(), Vec::new());
            for (n, p) in Lattice::pyramids(c).enumerate() {
                let inside = p.map(|n| known[&n] > 0.0);
                let count = inside.iter().filter(|i| **i).count();
                if count == 0 || count == 4 {
                    continue;
                }
                split.push(p);
                for i in 0..4 {
                    // The surface goes through a face when its corners are not all on one side.
                    let others = count - usize::from(inside[i]);
                    if others > 0 && others < 3 {
                        on.push(cell(std::array::from_fn(|k| here[k] + behind[n][i][k])));
                    }
                }
            }
            (split, on)
        }).collect();
        next = found.par_iter().flat_map_iter(|f| f.1.iter().copied()).collect();
        next.par_sort_unstable();
        next.dedup();
        next.retain(|c| !done.contains(c));
        pieces.extend(found.into_iter().flat_map(|f| f.0));
    }
    drop(done);

    let corners = |p: &[Node; 4]| -> ([Edge; 4], usize, bool) {
        let mask = (0..4).fold(0, |m, k| m | usize::from(known[&p[k]] > 0.0) << k);
        let [a, b, c, d] = TURNS[mask].map(|k| p[k]);
        match mask.count_ones() {
            1 => ([(a, b), (a, c), (a, d), (a, d)], 3, false),
            2 => ([(a, c), (a, d), (b, d), (b, c)], 4, false),
            _ => ([(b, a), (c, a), (d, a), (d, a)], 3, true),
        }
    };
    let mut edges: Vec<Edge> = pieces.par_iter().flat_map_iter(|p| { let (e, n, _) = corners(p); e.into_iter().take(n) }).collect();
    edges.par_sort_unstable();
    edges.dedup();
    let mut made: Vec<Vec3> = Vec::with_capacity(edges.len());
    for some in edges.chunks(SOME) {
        if !go(0.6 + 0.3 * made.len() as f64 / edges.len() as f64) {
            return Ok(None);
        }
        made.par_extend(some.par_iter().map(|&(a, b)| {
            let (p, q) = (grid.place(a), grid.place(b));
            let on = |t: f64| -> Vec3 { std::array::from_fn(|k| p[k] + (q[k] - p[k]) * t) };
            let (mut low, mut high) = ((0.0, f64::from(known[&a])), (1.0, f64::from(known[&b])));
            if let Some(f) = foot.filter(|f| q[2] < *f) {
                let t = (p[2] - f) / (p[2] - q[2]);
                let mut at = on(t);
                at[2] = f;
                let value = inside(at);
                if value > 0.0 {
                    return at;
                }
                high = (t, value);
            }
            // Where there is a surface it jumps, and elsewhere it goes evenly. With a single
            // surface on the way, seen alike from both ends, that is the place.
            if low.1 - high.1 > 0.5 {
                let (from, to) = (on(low.0), on(high.0));
                let long = length(minus(to, from));
                let way = minus(to, from).map(|v| v / long);
                if let (Some((a, face)), Some((b, _))) = (body.met(from, way, 0.0, long), body.met(to, way.map(|v| -v), 0.0, long)) {
                    if (a + b - long).abs() < 1e-6 * step && dot(body.way(face), way) > 0.0 {
                        return on((low.0 + (high.0 - low.0) * a / long).clamp(CLEAR, 1.0 - CLEAR));
                    }
                }
            }
            for _ in 0..6 {
                if low.1 - high.1 < 0.2 {
                    break;
                }
                let t = (low.0 + high.0) / 2.0;
                let value = inside(on(t));
                if value > 0.0 { low = (t, value) } else { high = (t, value) }
            }
            let t = low.0 + (high.0 - low.0) * low.1 / (low.1 - high.1).max(1e-12);
            on(t.clamp(CLEAR, 1.0 - CLEAR))
        }));
    }
    let number = |e: &Edge| edges.binary_search(e).expect("all are in there") as u32;
    let triangles: Vec<[u32; 3]> = pieces.par_iter().flat_map_iter(|p| {
        let (e, n, turned) = corners(p);
        let c = e.map(|e| number(&e));
        let apart = |a: u32, b: u32| length(minus(made[a as usize], made[b as usize]));
        let two = match n {
            3 if turned => [Some([c[0], c[2], c[1]]), None],
            3 => [Some([c[0], c[1], c[2]]), None],
            _ if apart(c[0], c[2]) < apart(c[1], c[3]) => [Some([c[0], c[1], c[2]]), Some([c[0], c[2], c[3]])],
            _ => [Some([c[0], c[1], c[3]]), Some([c[1], c[2], c[3]])],
        };
        two.into_iter().flatten()
    }).collect();
    if !go(0.9) {
        return Ok(None);
    }
    let mut out = largest(made, triangles, all)?;
    // What lies in the foot stays in it.
    (out.points, out.triangles) = slim(out.points, out.triangles, SHORT * step, |p| foot.is_some_and(|f| (p[2] - f).abs() < 1e-9 * step.max(1.0)));
    Ok(Some(out))
}

/// The largest body, and with `all` what else there is of some size.
fn largest(points: Vec<Vec3>, triangles: Vec<[u32; 3]>, all: Option<f64>) -> Result<Solid, String> {
    let mut parent: Vec<u32> = (0..points.len() as u32).collect();
    for t in &triangles {
        let a = root(&mut parent, t[0]);
        for &o in &t[1..] {
            let b = root(&mut parent, o);
            parent[b as usize] = a;
        }
    }
    let piece: Vec<u32> = (0..points.len() as u32).map(|c| root(&mut parent, c)).collect();
    let (mut volumes, mut areas): (HashMap<u32, f64>, HashMap<u32, f64>) = Default::default();
    for t in &triangles {
        // From a corner of the mesh, as far away ones would cost digits.
        let [a, b, c] = t.map(|c| minus(points[c as usize], points[0]));
        *volumes.entry(piece[t[0] as usize]).or_default() += dot(a, cross(b, c)) / 6.0;
        *areas.entry(piece[t[0] as usize]).or_default() += length(cross(minus(b, a), minus(c, a))) / 2.0;
    }
    let Some((&main, _)) = volumes.iter().max_by(|a, b| a.1.total_cmp(b.1)).filter(|v| *v.1 > 0.0) else {
        return Err("this mesh encloses nothing: it is a surface seen from one side only".into());
    };
    let stays = |p: u32| p == main || all.is_some_and(|share| areas[&p] >= share * areas[&main]);
    let list = |sign: f64| { let mut all: Vec<f64> = volumes.iter().filter(|v| !stays(*v.0)).map(|v| v.1 * sign).filter(|v| *v > 0.0).collect(); all.sort_by(|a, b| b.total_cmp(a)); all };
    let (others, hollows) = (list(1.0), list(-1.0));
    let mut number = vec![u32::MAX; points.len()];
    let mut out = Solid { points: Vec::new(), triangles: Vec::new(), others, hollows };
    for t in triangles.iter().filter(|t| stays(piece[t[0] as usize])) {
        out.triangles.push(t.map(|c| {
            let n = &mut number[c as usize];
            if *n == u32::MAX {
                *n = out.points.len() as u32;
                out.points.push(points[c as usize]);
            }
            *n
        }));
    }
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A ball of triangles, without those whose middle is not wanted.
    pub fn ball(radius: f64, wanted: impl Fn(Vec3) -> bool) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        const ROUND: u32 = 96;
        const UP: u32 = 48;
        let point = |i: u32, j: u32| {
            let (a, b) = (f64::from(i) / f64::from(ROUND) * 2.0 * PI, f64::from(j) / f64::from(UP) * PI);
            [radius * b.sin() * a.cos(), radius * b.sin() * a.sin(), -radius * b.cos()]
        };
        let points: Vec<Vec3> = (0..=UP).flat_map(|j| (0..ROUND).map(move |i| point(i, j))).collect();
        let at = |i: u32, j: u32| j * ROUND + i % ROUND;
        let all = (0..UP).flat_map(|j| (0..ROUND).flat_map(move |i| [[at(i, j), at(i + 1, j), at(i + 1, j + 1)], [at(i, j), at(i + 1, j + 1), at(i, j + 1)]]));
        let middle = |t: &[u32; 3]| -> Vec3 { std::array::from_fn(|k| t.iter().map(|&c| points[c as usize][k]).sum::<f64>() / 3.0) };
        let all = all.filter(|t| wanted(middle(t))).collect();
        (points, all)
    }

    /// Every edge has one triangle each way.
    pub fn whole(triangles: &[[u32; 3]]) -> bool {
        let mut sides: HashMap<(u32, u32), i32> = HashMap::new();
        for t in triangles {
            (0..3).for_each(|k| *sides.entry((t[k], t[(k + 1) % 3])).or_default() += 1);
        }
        sides.iter().all(|(e, n)| *n == 1 && sides.get(&(e.1, e.0)) == Some(&1))
    }

    pub fn volume(points: &[Vec3], triangles: &[[u32; 3]]) -> f64 {
        triangles.iter().map(|t| { let [a, b, c] = t.map(|c| points[c as usize]); dot(a, cross(b, c)) / 6.0 }).sum()
    }

    #[test]
    fn a_line_does_not_look_where_nothing_is() {
        // Groups without faces fill up the last places. Going through them took minutes.
        for way in [[0.0, 0.0, 1.0], [0.6, 0.0, 0.8], [0.48, 0.64, -0.6]] {
            assert_eq!(NOTHING.entered([1.0, 2.0, 3.0], way, 0.0, 10.0), None);
        }
        let some = Group { low: [0.0; 3], high: [4.0; 3], ..NOTHING };
        assert_eq!(some.entered([1.0, 2.0, -3.0], [0.0, 0.0, 1.0], 0.0, 10.0), Some(3.0));
    }

    #[test]
    fn what_is_far_away_counts_as_if_it_were_looked_at_closely() {
        let (points, all) = ball(20.0, |p| p[2] < 12.0);
        let body = Body::new(&points, &all);
        for p in [[0.0, 0.0, 0.0], [3.0, -8.0, 15.0], [0.0, 0.0, 12.0], [30.0, 5.0, 1.0], [19.0, 0.0, 0.0], [0.0, 1.0, 60.0]] {
            let exact = all.iter().map(|t| seen(t.map(|c| minus(points[c as usize], p)))).sum::<f64>() / (4.0 * PI);
            assert!((body.covered(p) - exact).abs() < 0.005, "{p:?}: {} and {exact}", body.covered(p));
        }
    }

    #[test]
    fn a_line_meets_the_nearest_face() {
        let (points, all) = ball(20.0, |_| true);
        let body = Body::new(&points, &all);
        let (far, face) = body.met([0.0, 0.0, 0.0], [0.6, 0.0, 0.8], 0.0, 100.0).unwrap();
        assert!((far - 20.0).abs() < 0.1 && dot(body.way(face), [0.6, 0.0, 0.8]) > 0.99, "{far}");
        assert!(body.met([0.0, 0.0, 30.0], [0.0, 0.0, 1.0], 0.0, 100.0).is_none());
        assert!((body.met([0.0, 1.0, 30.0], [0.0, 0.0, -1.0], 0.0, 100.0).unwrap().0 - 10.0).abs() < 0.1);
    }

    #[test]
    fn a_ball_with_a_hole_and_a_cut_foot_is_made_whole() {
        // Open at the bottom, as on a table, and with a hole in its side that reaches down to there.
        let (points, all) = ball(20.0, |p| p[2] > -14.0 && !(p[0] > 14.0 && p[2] < 2.0));
        let s = solid(&points, &all, 1.0, Some(-15.0), None, &mut |_| true).unwrap().unwrap();
        assert!(whole(&s.triangles) && s.others.is_empty() && s.hollows.is_empty());
        let low = s.points.iter().filter(|p| p[2] == -15.0).count();
        assert!(low > 300 && s.points.iter().all(|p| p[2] >= -15.0), "{low}");
        // A ball without the cap under the foot, and a little less where the hole was.
        let full = 4.0 / 3.0 * PI * 8000.0 - PI * 25.0 * (60.0 - 5.0) / 3.0;
        let v = volume(&s.points, &s.triangles);
        assert!(v < full * 1.03 && v > full * 0.95, "{v} of {full}");
        // Away from the holes it lies where the ball was.
        let off = s.points.iter().filter(|p| p[2] > 5.0).map(|p| (length(*p) - 20.0).abs()).fold(0.0, f64::max);
        assert!(off < 0.12, "{off}");
        assert!(solid(&points, &all, 1.0, None, None, &mut |share| share < 0.3).unwrap().is_none(), "it can be stopped");
    }

    #[test]
    fn what_floats_inside_or_beside_goes() {
        let (mut points, mut all) = ball(20.0, |_| true);
        for (radius, at, turned) in [(8.0, [0.0; 3], true), (5.0, [40.0, 0.0, 0.0], false)] {
            let (more, its) = ball(radius, |_| true);
            let from = points.len() as u32;
            points.extend(more.iter().map(|p| std::array::from_fn::<f64, 3, _>(|k| p[k] + at[k])));
            all.extend(its.iter().map(|t| { let t = t.map(|c| c + from); if turned { [t[0], t[2], t[1]] } else { t } }));
        }
        let s = solid(&points, &all, 1.0, None, None, &mut |_| true).unwrap().unwrap();
        assert!(whole(&s.triangles) && s.others.len() == 1 && s.hollows.len() == 1);
        assert!((volume(&s.points, &s.triangles) / (4.0 / 3.0 * PI * 8000.0) - 1.0).abs() < 0.01);
        assert!((s.hollows[0] / (4.0 / 3.0 * PI * 512.0) - 1.0).abs() < 0.03);
    }

    #[test]
    fn a_sheet_alone_is_no_body_but_stands_on_a_foot() {
        let points: Vec<Vec3> = (0..=40).flat_map(|y| (0..=40).map(move |x| [f64::from(x), f64::from(y), 10.0])).collect();
        let sheet: Vec<[u32; 3]> = (0..40).flat_map(|y| (0..40).map(move |x| y * 41 + x)).flat_map(|c| [[c, c + 1, c + 42], [c, c + 42, c + 41]]).collect();
        let s = solid(&points, &sheet, 1.0, Some(0.0), None, &mut |_| true).unwrap().unwrap();
        let v = volume(&s.points, &s.triangles);
        assert!(whole(&s.triangles) && (v / 16_000.0 - 1.0).abs() < 0.04, "{v}");
    }
}
