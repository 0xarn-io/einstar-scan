//! Pulls the short edges of a closed mesh together, so that no triangle is as thin as a needle.
//! Corners are kept in small steps, and that would tip a needle over: what is smooth would look
//! rough. Corners stay where they are or go, and the mesh stays closed.

use std::collections::HashSet;

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::finish::{length, minus};
use crate::planes::cross;
use crate::problems::Faces;
use crate::track::dot;
use crate::volume::Corner;

const NONE: u32 = u32::MAX;
/// A triangle as low as this share of a short edge is a needle, and the way it faces says nothing.
const NEEDLE: f64 = 0.3;
/// Needles often lie in a bunch. One of them may get this much lower while another goes.
const LOWER: f64 = 0.3;
/// None gets longer than so many short edges, or corner after corner would go to the same one
/// where it is flat.
const LONG: f64 = 6.0;
/// None gets lower than this share of its longest edge, or it would count as a problem.
const FLAT: f64 = 0.02;
/// The others may turn this far (the cosine), which is about 18 degrees.
const TURN: f64 = 0.95;
/// And so far in all, about 32 degrees, however often something beside them goes.
const ALL: f64 = 0.85;
/// What was a needle has to face about the way all around it do.
const ABOUT: f64 = 0.5;
/// A corner has at most so many triangles afterwards.
const AROUND: usize = 14;
/// Pulling together makes other edges short.
const ROUNDS: usize = 8;
/// Where walls that are close together would run through each other, it is done again without
/// touching that place, at most so many times.
const TRIES: usize = 4;
/// The largest number a place can have there.
const MOST: u32 = (1 << 24) - 1;

struct Net<'a> {
    points: &'a [Vec3],
    triangles: Vec<[u32; 3]>,
    /// How each faced before anything went, with the length 1. Nothing for a needle.
    faced: Vec<[f32; 3]>,
    /// The triangles of each corner as a chain: side 3 n + k is corner k of triangle n.
    first: Vec<u32>,
    last: Vec<u32>,
    next: Vec<u32>,
}

impl Net<'_> {
    /// The triangles around a corner that are still there.
    fn around(&self, c: u32) -> impl Iterator<Item = u32> + '_ {
        std::iter::successors(Some(self.first[c as usize]).filter(|s| *s != NONE), |s| Some(self.next[*s as usize]).filter(|s| *s != NONE)).map(|s| s / 3).filter(|t| self.triangles[*t as usize][0] != NONE)
    }

    /// How a triangle faces, as long as twice its area, its height and its longest edge.
    fn faces(&self, t: [u32; 3]) -> (Vec3, f64, f64) {
        let [a, b, c] = t.map(|c| self.points[c as usize]);
        let n = cross(minus(b, a), minus(c, a));
        let long = length(minus(b, a)).max(length(minus(c, b))).max(length(minus(a, c)));
        (n, length(n) / long.max(1e-12), long)
    }

    /// Whether `from` can go where `to` is: how well the triangles then face, 1 at best.
    fn fits(&self, from: u32, to: u32, short: f64, held: &impl Fn(Vec3) -> bool) -> Option<f64> {
        if held(self.points[from as usize]) && !held(self.points[to as usize]) {
            return None;
        }
        let ring = |c: u32| { let mut all: Vec<u32> = self.around(c).flat_map(|t| self.triangles[t as usize]).filter(|o| *o != c).collect(); all.sort_unstable(); all.dedup(); all };
        let (a, b) = (ring(from), ring(to));
        // Only then the surface stays one: the two have nothing in common but the two triangles between them.
        let common = a.iter().filter(|c| b.binary_search(c).is_ok()).count();
        let between = self.around(from).filter(|t| self.triangles[*t as usize].contains(&to)).count();
        if common != 2 || between != 2 || a.len() + b.len() > AROUND + 4 || a.len() + b.len() < 8 {
            return None;
        }
        let mut way = [0.0; 3];
        for t in self.around(from).chain(self.around(to)) {
            let n = self.faces(self.triangles[t as usize]).0;
            (0..3).for_each(|k| way[k] += n[k]);
        }
        let (thin, mut worst) = (NEEDLE * short, 1.0f64);
        for n in self.around(from).filter(|n| !self.triangles[*n as usize].contains(&to)) {
            let t = self.triangles[n as usize];
            let first = self.faced[n as usize].map(f64::from);
            let ((old, before, was), (new, now, long)) = (self.faces(t), self.faces(t.map(|c| if c == from { to } else { c })));
            let like = |a: Vec3, b: Vec3| dot(a, b) / (length(a) * length(b)).max(1e-30);
            // What is small all around goes as well, later on.
            if long < short {
                // But not if it is folded over by that.
                if dot(first, new) < 0.0 || like(way, new) < 0.0 && like(way, old) >= 0.0 {
                    return None;
                }
                continue;
            }
            if long > was.max(LONG * short) {
                return None;
            }
            if now < thin.min(LOWER * before) || now < before.min(FLAT * long) {
                return None;
            }
            let (good, least) = if before < thin { (like(way, new), ABOUT) } else { (like(old, new), TURN) };
            if good < least || first != [0.0; 3] && like(first, new) < ALL {
                return None;
            }
            worst = worst.min(good);
        }
        Some(worst)
    }

    fn pull(&mut self, from: u32, to: u32) {
        for t in self.around(from).collect::<Vec<_>>() {
            let t = &mut self.triangles[t as usize];
            if t.contains(&to) {
                *t = [NONE; 3];
            } else {
                t.iter_mut().filter(|c| **c == from).for_each(|c| *c = to);
            }
        }
        let (end, start) = (self.last[to as usize], self.first[from as usize]);
        self.next[end as usize] = start;
        self.last[to as usize] = self.last[from as usize];
        self.first[from as usize] = NONE;
    }
}

/// Without edges shorter than `short`, as far as that is possible. What is `held` only goes to
/// where that is so as well.
pub fn slim(points: Vec<Vec3>, triangles: Vec<[u32; 3]>, short: f64, held: impl Fn(Vec3) -> bool) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    // Boxes in which nothing goes, and those around them.
    let size = 5.0 * short;
    let of = |p: Vec3| p.map(|v| (v / size).floor() as i64);
    let (mut spots, mut still): (HashSet<[i64; 3]>, HashSet<[i64; 3]>) = Default::default();
    for _ in 0..TRIES {
        let (new, left) = once(&points, triangles.clone(), short, &held, |p| !still.is_empty() && still.contains(&of(p)));
        let found: Vec<[i64; 3]> = crossed(&new, &left, short / 24.0).into_iter().flat_map(|n| left[n as usize]).map(|c| of(new[c as usize])).filter(|s| !spots.contains(s)).collect();
        // What is left was so before.
        if found.is_empty() {
            return (new, left);
        }
        for s in found {
            spots.insert(s);
            still.extend((0..27).map(|i| [s[0] + i % 3 - 1, s[1] + i / 3 % 3 - 1, s[2] + i / 9 - 1]));
        }
    }
    (points, triangles)
}

/// The triangles that run through others, when corners are at whole steps.
pub fn crossed(points: &[Vec3], triangles: &[[u32; 3]], step: f64) -> Vec<u32> {
    let low = points.par_iter().copied().reduce(|| [f64::INFINITY; 3], |a, b| std::array::from_fn(|k| a[k].min(b[k])));
    let high = points.par_iter().copied().reduce(|| [f64::NEG_INFINITY; 3], |a, b| std::array::from_fn(|k| a[k].max(b[k])));
    // Places are told in whole steps there, as fine as they have room for.
    let wide = (0..3).map(|k| high[k] - low[k]).fold(0.0, f64::max);
    let step = step.max(wide / f64::from(MOST));
    let corners: Vec<Corner> = points.par_iter().map(|p| {
        let [x, y, z]: [u32; 3] = std::array::from_fn(|k| ((p[k] - low[k]) / step).round() as u32);
        [x & 0xffff | y << 16, z & 0xffff, 0, x >> 16 << 8 | y >> 16 << 16 | z >> 16 << 24]
    }).collect();
    let faces = Faces { corners: &corners, triangles };
    let all: Vec<u32> = (0..triangles.len() as u32).collect();
    faces.crossed(&all, |_| true).into_iter().flat_map(|(a, b)| [a, b]).collect()
}

fn once(points: &[Vec3], triangles: Vec<[u32; 3]>, short: f64, held: &impl Fn(Vec3) -> bool, still: impl Fn(Vec3) -> bool + Sync) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let mut net = Net { first: vec![NONE; points.len()], last: vec![NONE; points.len()], next: vec![NONE; triangles.len() * 3], points, triangles, faced: Vec::new() };
    net.faced = net.triangles.par_iter().map(|t| { let (n, height, _) = net.faces(*t); if height < NEEDLE * short { [0.0; 3] } else { n.map(|v| (v / length(n)) as f32) } }).collect();
    let still: Vec<bool> = points.par_iter().map(|p| still(*p)).collect();
    for s in 0..net.next.len() as u32 {
        let c = net.triangles[s as usize / 3][s as usize % 3] as usize;
        if net.first[c] == NONE { net.first[c] = s } else { net.next[net.last[c] as usize] = s }
        net.last[c] = s;
    }
    for _ in 0..ROUNDS {
        let mut edges: Vec<(f64, u32, u32)> = net.triangles.par_iter().filter(|t| t[0] != NONE).flat_map_iter(|t| (0..3).map(|k| (t[k], t[(k + 1) % 3])))
            .filter(|(a, b)| a < b).map(|(a, b)| (length(minus(points[a as usize], points[b as usize])), a, b)).filter(|e| e.0 < short).collect();
        edges.par_sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        let mut done = 0;
        for (_, a, b) in edges {
            if net.first[a as usize] == NONE || net.first[b as usize] == NONE {
                continue;
            }
            let goes = |from: u32, to: u32| if still[from as usize] { None } else { net.fits(from, to, short, held) };
            let (there, back) = (goes(a, b), goes(b, a));
            match (there, back) {
                (None, None) => continue,
                (Some(x), y) if y.is_none_or(|y| x >= y) => net.pull(a, b),
                _ => net.pull(b, a),
            }
            done += 1;
        }
        if done == 0 {
            break;
        }
    }
    let mut number = vec![NONE; points.len()];
    let (mut kept, mut left) = (Vec::new(), Vec::new());
    for t in net.triangles.iter().filter(|t| t[0] != NONE) {
        left.push(t.map(|c| {
            let n = &mut number[c as usize];
            if *n == NONE {
                *n = kept.len() as u32;
                kept.push(points[c as usize]);
            }
            *n
        }));
    }
    (kept, left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fewer::flaws;
    use crate::mesh::Mesh;
    use crate::problems::tests::ball;
    use crate::solid::tests::volume;

    #[test]
    fn short_edges_go_and_it_stays_closed() {
        let mut mesh = Mesh::default();
        ball(&mut mesh, [60.0; 3], 20.0, 40);
        let (mut points, triangles) = (mesh.positions(0.5), mesh.triangles);
        assert_eq!(flaws(&triangles), 0);
        // Some corners go close to the one before them.
        let count = triangles.len();
        for t in triangles.iter().step_by(7) {
            let (a, b) = (points[t[0] as usize], points[t[1] as usize]);
            points[t[1] as usize] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * 0.1);
        }
        let shortest = |p: &[Vec3], t: &[[u32; 3]]| t.iter().flat_map(|t| (0..3).map(|k| length(minus(p[t[k] as usize], p[t[(k + 1) % 3] as usize])))).filter(|l| *l < 0.3).count();
        let before = (shortest(&points, &triangles), volume(&points, &triangles));
        let old = points.clone();
        let (points, triangles) = slim(points, triangles, 0.3, |_| false);
        let tree = crate::make::Tree::new(&points, &triangles);
        let moved = old.iter().map(|p| tree.distance(*p, 1.0)).fold(0.0, f64::max);
        println!("the surface moved {moved:.4} mm at most");
        assert!(moved < 0.05, "{moved}");
        println!("{count} triangles with {} short sides, now {} with {}", before.0, triangles.len(), shortest(&points, &triangles));
        assert!(flaws(&triangles) == 0 && triangles.len() < count, "{}", flaws(&triangles));
        assert!(shortest(&points, &triangles) * 5 < before.0);
        assert!((volume(&points, &triangles) - before.1).abs() < 0.01 * before.1);
    }

    #[test]
    fn walls_close_together_do_not_cross() {
        // A hollow that comes as near as 0.03 mm to the outside on one side only.
        let mut mesh = Mesh::default();
        ball(&mut mesh, [60.0; 3], 20.0, 40);
        let first = mesh.corners.len();
        ball(&mut mesh, [60.5, 60.0, 60.0], 20.0, 40);
        let mut points = mesh.positions(0.5);
        for p in &mut points[..first] {
            *p = std::array::from_fn(|k| 60.0 + (p[k] - 60.0) * 1.0265);
        }
        let mut triangles = mesh.triangles;
        let half = triangles.len() / 2;
        triangles[half..].iter_mut().for_each(|t| t.swap(1, 2));
        assert!(crossed(&points, &triangles, 1.5 / 24.0).is_empty());
        let (p, t) = once(&points, triangles.clone(), 1.5, &|_| false, |_| false);
        assert!(!crossed(&p, &t, 1.5 / 24.0).is_empty(), "this tries nothing");
        let count = triangles.len();
        let (p, t) = slim(points, triangles, 1.5, |_| false);
        println!("{count} triangles, now {}", t.len());
        assert!(crossed(&p, &t, 1.5 / 24.0).is_empty() && flaws(&t) == 0 && t.len() * 4 < count * 3, "{}", t.len());
    }

    #[test]
    fn the_smallest_body_there_is_stays() {
        let points = vec![[0.0; 3], [0.1, 0.0, 0.0], [0.0, 0.1, 0.0], [0.0, 0.0, 0.1]];
        let all = vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
        let (points, left) = slim(points, all, 1.0, |_| false);
        assert!(points.len() == 4 && left.len() == 4 && flaws(&left) == 0);
    }
}
