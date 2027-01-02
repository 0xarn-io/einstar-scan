//! A piece of surface whose triangles can be divided and whose edges can be turned.

use std::collections::{BinaryHeap, HashMap, HashSet};

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::edit::NONE;
use crate::fewer::Shape;
use crate::finish::{length, minus};
use crate::make::Tree;
use crate::mend::Go;
use crate::mesh::root;
use crate::planes::cross;
use crate::refine::STOPPED;

/// Edges are turned only where the surface is as flat as this (the cosine), so that it stays
/// where it is.
pub const FLAT: f64 = 0.999;
/// Most times all edges are looked at to turn them.
const ROUNDS: usize = 4;
/// So often in between it is told how far it is.
const TELL: usize = 20_000;

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

pub struct Net {
    points: Vec<Vec3>,
    looks: Vec<[f32; 4]>,
    /// Corners that other triangles use as well.
    held: Vec<bool>,
    /// Edges that other triangles have as well.
    shared: HashSet<(u32, u32)>,
    triangles: Vec<[u32; 3]>,
    /// The triangles at each corner.
    at: Vec<Vec<u32>>,
    /// Sharp edges and rims, which stay where they are. Only known while triangles are made even.
    sharp: HashSet<(u32, u32)>,
}

impl Net {
    pub fn new(shape: Shape, held: &[bool], shared: HashSet<(u32, u32)>) -> Self {
        let mut at = vec![Vec::new(); shape.points.len()];
        for (n, t) in (0u32..).zip(&shape.triangles) {
            t.iter().for_each(|&c| at[c as usize].push(n));
        }
        Net { points: shape.points, looks: shape.looks, held: held.to_vec(), shared, triangles: shape.triangles, at, sharp: HashSet::new() }
    }

    /// The corners keep their numbers, and new ones come after them.
    pub fn shape(self) -> Shape {
        Shape { points: self.points, looks: self.looks, triangles: self.triangles }
    }

    /// The triangles at an edge.
    fn beside(&self, a: u32, b: u32) -> Vec<u32> {
        self.at[a as usize].iter().copied().filter(|&n| self.triangles[n as usize].contains(&b)).collect()
    }

    fn far(&self, a: u32, b: u32) -> f64 {
        length(minus(self.points[a as usize], self.points[b as usize]))
    }

    fn edges(&self) -> Vec<(u32, u32)> {
        let mut all: Vec<(u32, u32)> = self.triangles.iter().filter(|t| t[0] != NONE).flat_map(|t| (0..3).map(|k| (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3])))).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    fn replace(&mut self, n: u32, t: [u32; 3]) {
        for c in self.triangles[n as usize] {
            self.at[c as usize].retain(|&m| m != n);
        }
        self.triangles[n as usize] = t;
        t.iter().for_each(|&c| self.at[c as usize].push(n));
    }

    /// Divides the longest side again and again until none is longer than `mm`. Those where the
    /// piece meets other triangles stay, or there would be gaps. Corners are at whole steps.
    pub fn split(&mut self, mm: f64, step: f64, most: usize, go: Go) -> Result<(), String> {
        let rank = |v: f64| (v as f32).to_bits();
        let mut queue: BinaryHeap<(u32, u32, u32)> = self.edges().into_iter().map(|(a, b)| (rank(self.far(a, b)), a, b)).filter(|e| f64::from(f32::from_bits(e.0)) > mm).collect();
        let longest = queue.peek().map_or(mm, |e| f64::from(f32::from_bits(e.0)));
        let normal = |p: [Vec3; 3]| cross(minus(p[1], p[0]), minus(p[2], p[0]));
        // Sides that are not divided: those that are shared, and those where it would do harm.
        let mut whole = self.shared.clone();
        let mut turn = 0;
        while let Some((far, a, b)) = queue.pop() {
            if turn % TELL == 0 {
                // The longest go first, and there are four times as many of half the length.
                let share = (mm / f64::from(f32::from_bits(far))).powi(2) - (mm / longest).powi(2);
                if !go(0.9 * share / (1.0 - (mm / longest).powi(2)).max(1e-9)) {
                    return Err(STOPPED.into());
                }
            }
            turn += 1;
            let its = self.beside(a, b);
            if its.is_empty() || whole.contains(&key(a, b)) {
                continue;
            }
            // Beside a longer side that stays, a triangle would only get flatter and flatter.
            let flat = its.iter().any(|&n| {
                let t = self.triangles[n as usize];
                let high = length(normal(t.map(|c| self.points[c as usize])));
                (0..3).map(|k| (t[k], t[(k + 1) % 3])).any(|(c, e)| {
                    let long = self.far(c, e);
                    whole.contains(&key(c, e)) && long >= self.far(a, b) && high / long < mm / 4.0
                })
            });
            // At a whole step near the middle, where no triangle turns over.
            let (p, q) = (self.points[a as usize], self.points[b as usize]);
            let middle: Vec3 = std::array::from_fn(|k| (p[k] + q[k]) / 2.0 / step);
            let mut places: Vec<Vec3> = vec![middle.map(f64::round)];
            places.extend((0..8).map(|i| std::array::from_fn(|k| if i >> k & 1 == 0 { middle[k].floor() } else { middle[k].ceil() })));
            let fine = |at: &Vec3| its.iter().all(|&n| {
                let t = self.triangles[n as usize];
                let old = normal(t.map(|c| self.points[c as usize]));
                let with = |gone: u32| normal(t.map(|c| if c == gone { at.map(|v| v * step) } else { self.points[c as usize] }));
                length(old) < 1e-9 || dot(old, with(a)) > 0.0 && dot(old, with(b)) > 0.0
            });
            let Some(at) = places.into_iter().find(fine).filter(|_| !flat) else {
                whole.insert(key(a, b));
                continue;
            };
            if self.triangles.len() + its.len() > most {
                return Err("that would be too many triangles".into());
            }
            let new = self.points.len() as u32;
            self.points.push(at.map(|v| v * step));
            let (p, q) = (self.looks[a as usize], self.looks[b as usize]);
            self.looks.push(std::array::from_fn(|k| (p[k] + q[k]) / 2.0));
            self.held.push(false);
            self.at.push(Vec::new());
            let mut sides = vec![(a, new), (b, new)];
            if self.sharp.remove(&key(a, b)) {
                self.sharp.extend([key(a, new), key(b, new)]);
            }
            for n in its {
                let t = self.triangles[n as usize];
                sides.extend(t.iter().filter(|&&c| c != a && c != b).map(|&c| (c, new)));
                self.replace(n, t.map(|c| if c == b { new } else { c }));
                let other = t.map(|c| if c == a { new } else { c });
                let number = self.triangles.len() as u32;
                self.triangles.push(other);
                other.iter().for_each(|&c| self.at[c as usize].push(number));
            }
            for (a, b) in sides {
                let far = self.far(a, b);
                if f64::from(far as f32) > mm {
                    queue.push((rank(far), a, b));
                }
            }
        }
        Ok(())
    }

    /// Turns edges where that gives better triangles and the surface stays as it is.
    pub fn turn(&mut self, step: f64, flat: f64, go: Go) -> Result<(), String> {
        for round in 0..ROUNDS {
            if !go(0.9 + 0.1 * round as f64 / ROUNDS as f64) {
                return Err(STOPPED.into());
            }
            let mut turned = 0;
            for (a, b) in self.edges() {
                turned += usize::from(self.turned(a, b, step, flat));
            }
            if turned == 0 {
                break;
            }
        }
        if go(1.0) { Ok(()) } else { Err(STOPPED.into()) }
    }

    fn turned(&mut self, a: u32, b: u32, step: f64, flat: f64) -> bool {
        if self.sharp.contains(&key(a, b)) {
            return false;
        }
        if self.shared.contains(&key(a, b)) {
            return false;
        }
        let its = self.beside(a, b);
        let &[m, n] = &its[..] else { return false };
        let along = |t: [u32; 3]| (0..3).any(|k| (t[k], t[(k + 1) % 3]) == (a, b));
        let (m, n) = if along(self.triangles[m as usize]) { (m, n) } else { (n, m) };
        let (one, two) = (self.triangles[m as usize], self.triangles[n as usize]);
        // One each way, or the surface is not right there.
        if !along(one) || along(two) {
            return false;
        }
        let other = |t: [u32; 3]| t.into_iter().find(|&c| c != a && c != b);
        let (Some(c), Some(d)) = (other(one), other(two)) else { return false };
        // The rest of the mesh could have that edge too.
        if c == d || self.held[c as usize] && self.held[d as usize] || !self.beside(c, d).is_empty() {
            return false;
        }
        if self.far(c, d) > self.far(a, b) {
            return false;
        }
        let face = |t: [u32; 3]| {
            let p = t.map(|i| self.points[i as usize]);
            cross(minus(p[1], p[0]), minus(p[2], p[0]))
        };
        let (new, next) = ([a, d, c], [d, b, c]);
        let (f, g, u, v) = (face(one), face(two), face(new), face(next));
        let alike = |p: Vec3, q: Vec3| dot(p, q) >= flat * length(p) * length(q);
        let least = (4.0 * step).powi(2);
        if !alike(f, g) || !alike(f, u) || !alike(f, v) || length(u) < least || length(v) < least {
            return false;
        }
        // Better is where the two corners across see the edge under a smaller angle.
        let angle = |at: u32| {
            let (p, q) = (minus(self.points[a as usize], self.points[at as usize]), minus(self.points[b as usize], self.points[at as usize]));
            length(cross(p, q)).atan2(dot(p, q))
        };
        if angle(c) + angle(d) <= std::f64::consts::PI + 0.02 {
            return false;
        }
        self.replace(m, new);
        self.replace(n, next);
        true
    }

    /// Finds the edges where the surface bends by more than so much (the cosine), and its rims.
    /// A few alone are noise.
    fn find_sharp(&mut self, bend: f64) {
        const FEW: usize = 6;
        let face = |n: u32| {
            let p = self.triangles[n as usize].map(|i| self.points[i as usize]);
            cross(minus(p[1], p[0]), minus(p[2], p[0]))
        };
        let all: Vec<((u32, u32), bool)> = self.edges().into_par_iter().filter_map(|(a, b)| {
            let its = self.beside(a, b);
            let &[m, n] = &its[..] else { return Some(((a, b), true)) };
            let (f, g) = (face(m), face(n));
            (dot(f, g) < bend * length(f) * length(g)).then_some(((a, b), false))
        }).collect();
        let mut parent: Vec<u32> = (0..self.points.len() as u32).collect();
        for ((a, b), _) in &all {
            let (a, b) = (root(&mut parent, *a), root(&mut parent, *b));
            parent[a.max(b) as usize] = a.min(b);
        }
        let mut count: HashMap<u32, usize> = HashMap::new();
        all.iter().for_each(|e| *count.entry(root(&mut parent, e.0.0)).or_default() += 1);
        self.sharp = all.into_iter().filter(|(e, rim)| *rim || count[&root(&mut parent, e.0)] >= FEW).map(|e| e.0).collect();
    }

    /// The corners along sharp edges, and how many of those each has.
    fn along(&self) -> HashMap<u32, usize> {
        let mut all = HashMap::new();
        self.sharp.iter().flat_map(|e| [e.0, e.1]).for_each(|c| *all.entry(c).or_default() += 1);
        all
    }

    /// Makes all sides about `mm` long. Corners stay on the surface there was, sharp edges stay,
    /// and so do corners that are held.
    pub fn even(&mut self, mm: f64, step: f64, most: usize, go: Go) -> Result<(), String> {
        const TURNS: usize = 5;
        let (corners, triangles) = (self.points.clone(), self.triangles.clone());
        let tree = Tree::new(&corners, &triangles);
        let facing: Vec<Vec3> = triangles.iter().map(|t| { let p = t.map(|i| corners[i as usize]); cross(minus(p[1], p[0]), minus(p[2], p[0])) }).collect();
        self.find_sharp(0.75);
        for turn in 0..TURNS {
            let mut told = |share: f64| go((turn as f64 + share) / TURNS as f64);
            self.split(mm * 4.0 / 3.0, step, most, &mut |s| told(s * 0.4))?;
            if !told(0.45) {
                return Err(STOPPED.into());
            }
            self.pull_together(mm, step);
            self.turn(step, 0.94, &mut |s| told(0.6 + 0.2 * s))?;
            self.ease(&tree, &facing, mm, step);
        }
        self.turn(step, 0.94, &mut |_| go(0.99))
    }

    /// Takes sides that are much too short away, the shortest first.
    fn pull_together(&mut self, mm: f64, step: f64) {
        let along = self.along();
        // Where a sharp edge or a rim turns, its corner stays, as the end of one does.
        let straight: HashSet<u32> = along.iter().filter(|a| *a.1 == 2).map(|a| *a.0).filter(|&c| {
            let ways: Vec<Vec3> = self.next_to(c).into_iter().filter(|&o| self.sharp.contains(&key(c, o))).map(|o| minus(self.points[o as usize], self.points[c as usize])).collect();
            matches!(ways[..], [a, b] if dot(a, b) < -0.9 * length(a) * length(b))
        }).collect();
        let bend = |c: u32| along.get(&c).copied().unwrap_or(0);
        let mut short: Vec<(f64, u32, u32)> = self.edges().into_iter().map(|(a, b)| (self.far(a, b), a, b)).filter(|e| e.0 < mm * 0.8).collect();
        short.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, a, b) in short {
            if self.beside(a, b).is_empty() || self.far(a, b) >= mm * 0.8 {
                continue;
            }
            // Which of them goes. One along a sharp edge only goes along it, and its ends stay.
            let may = |c: u32, other: u32| !self.held[c as usize] && match bend(c) {
                0 => true,
                2 => straight.contains(&c) && self.sharp.contains(&key(c, other)),
                _ => false,
            };
            let (gone, kept) = match (may(a, b), may(b, a)) {
                (true, _) if bend(a) == 0 || !may(b, a) || bend(b) > 0 => (a, b),
                (_, true) => (b, a),
                _ => continue,
            };
            let both = bend(a) == 0 && bend(b) == 0 && !self.held[kept as usize];
            let to = if both { std::array::from_fn(|k| ((self.points[a as usize][k] + self.points[b as usize][k]) / 2.0 / step).round() * step) } else { self.points[kept as usize] };
            self.pull(gone, kept, to, mm * 4.0 / 3.0, step);
        }
    }

    fn next_to(&self, c: u32) -> Vec<u32> {
        let mut all: Vec<u32> = self.at[c as usize].iter().flat_map(|&n| self.triangles[n as usize]).filter(|&o| o != c).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Puts two corners together as the second one, if nothing bad comes of it.
    fn pull(&mut self, gone: u32, kept: u32, to: Vec3, longest: f64, step: f64) {
        let shared = self.beside(gone, kept);
        let (by_gone, by_kept) = (self.next_to(gone), self.next_to(kept));
        let common = by_gone.iter().filter(|c| by_kept.binary_search(c).is_ok()).count();
        if common != shared.len() || shared.len() > 2 || by_gone.len() + by_kept.len() - common < 6 {
            return;
        }
        for &o in by_gone.iter().filter(|o| **o != kept && by_kept.binary_search(o).is_err()) {
            // The rest of the mesh could have that edge too.
            if length(minus(self.points[o as usize], to)) > longest || self.held[o as usize] && self.held[kept as usize] {
                return;
            }
        }
        let corner = |c: u32| if c == gone || c == kept { to } else { self.points[c as usize] };
        let normal = |p: [Vec3; 3]| cross(minus(p[1], p[0]), minus(p[2], p[0]));
        for &n in self.at[gone as usize].iter().chain(&self.at[kept as usize]).filter(|n| !shared.contains(n)) {
            let t = self.triangles[n as usize];
            let (old, new) = (normal(t.map(|c| self.points[c as usize])), normal(t.map(corner)));
            if length(new) < (4.0 * step).powi(2) || dot(old, new) <= 0.7 * length(old) * length(new) {
                return;
            }
        }
        let edges: Vec<(u32, u32)> = by_gone.iter().map(|&o| key(gone, o)).filter(|e| self.sharp.contains(e)).collect();
        for e in edges {
            self.sharp.remove(&e);
            let other = if e.0 == gone { e.1 } else { e.0 };
            if other != kept {
                self.sharp.insert(key(other, kept));
            }
        }
        for n in shared {
            for c in self.triangles[n as usize] {
                self.at[c as usize].retain(|&m| m != n);
            }
            self.triangles[n as usize] = [NONE; 3];
        }
        for n in std::mem::take(&mut self.at[gone as usize]) {
            self.triangles[n as usize] = self.triangles[n as usize].map(|c| if c == gone { kept } else { c });
            self.at[kept as usize].push(n);
        }
        self.points[kept as usize] = to;
    }

    /// Moves each corner that may to the middle of those around it, on the surface there was.
    /// Not on the other side of a thin wall: `facing` is how each triangle faces there.
    fn ease(&mut self, tree: &Tree, facing: &[Vec3], mm: f64, step: f64) {
        let along = self.along();
        let normal = |p: [Vec3; 3]| cross(minus(p[1], p[0]), minus(p[2], p[0]));
        let new: Vec<Option<Vec3>> = (0..self.points.len() as u32).into_par_iter().map(|c| {
            if self.held[c as usize] || along.contains_key(&c) || self.at[c as usize].is_empty() {
                return None;
            }
            let (mut sum, mut weight, mut way) = ([0.0; 3], 0.0, [0.0; 3]);
            for &n in &self.at[c as usize] {
                let p = self.triangles[n as usize].map(|i| self.points[i as usize]);
                let face = normal(p);
                (0..3).for_each(|k| way[k] += face[k]);
                let area = length(face);
                (0..3).for_each(|k| sum[k] += area * (p[0][k] + p[1][k] + p[2][k]) / 3.0);
                weight += area;
            }
            let middle = sum.map(|v| v / f64::max(weight, 1e-12));
            let (_, to, _) = tree.closest(middle, 2.0 * mm, |n| dot(facing[n as usize], way) > 0.0)?;
            let to = to.map(|v| (v / step).round() * step);
            // Not where a triangle would fold over.
            let fine = self.at[c as usize].iter().all(|&n| {
                let t = self.triangles[n as usize];
                let (old, new) = (normal(t.map(|i| self.points[i as usize])), normal(t.map(|i| if i == c { to } else { self.points[i as usize] })));
                length(new) >= (4.0 * step).powi(2) && dot(old, new) > 0.8 * length(old) * length(new)
            });
            fine.then_some(to)
        }).collect();
        self.points.iter_mut().zip(new).for_each(|(p, new)| *p = new.unwrap_or(*p));
    }

    /// Without the corners and triangles that went, and which corner each was before. Those
    /// that are held are where they were.
    pub fn left(self) -> (Shape, Vec<u32>) {
        let mut number = vec![NONE; self.points.len()];
        let (mut shape, mut from) = (Shape::default(), Vec::new());
        for t in self.triangles.iter().filter(|t| t[0] != NONE) {
            shape.triangles.push(t.map(|c| {
                let n = &mut number[c as usize];
                if *n == NONE {
                    *n = shape.points.len() as u32;
                    shape.points.push(self.points[c as usize]);
                    shape.looks.push(self.looks[c as usize]);
                    from.push(if self.held[c as usize] { c } else { NONE });
                }
                *n
            }));
        }
        (shape, from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_triangle_turns_over_when_a_thin_one_is_divided() {
        let points: Vec<Vec3> = vec![[0.0; 3], [99.0, 11.0, 0.0], [44.0, 5.0, 0.0], [50.0, -40.0, 0.0]];
        let shape = Shape { looks: vec![[1.0; 4]; 4], points, triangles: vec![[0, 1, 2], [1, 0, 3]] };
        let mut net = Net::new(shape, &[false; 4], HashSet::new());
        net.split(60.0, 1.0, 1000, &mut |_| true).unwrap();
        let shape = net.shape();
        assert!(shape.triangles.len() > 2);
        for t in shape.triangles {
            let p = t.map(|i| shape.points[i as usize]);
            assert!(cross(minus(p[1], p[0]), minus(p[2], p[0]))[2] > 0.0, "{p:?}");
        }
    }
}
