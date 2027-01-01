//! Closes a hole with new surface that goes on the way the surface around it does, and lays a
//! bridge over a long one. Only shapes here: `mend` takes them from the mesh and puts them in.
//!
//! The first triangles are those that bend least (Liepa, "Filling holes in meshes", 2003), found
//! the way SolidCraft's `solidcore-faceted` does (Copyright (c) 2020-2026 NVIDIA CORPORATION &
//! AFFILIATES, Apache-2.0). They are divided until they are as fine as those around, and then the
//! new corners go where the surface bends evenly (Botsch and Kobbelt, 2004).

use std::collections::{HashMap, HashSet, VecDeque};

use crate::calibration::Vec3;
use crate::finish::{ears, length, minus};
use crate::planes::cross;
use crate::track::dot;

/// What the new surface goes by.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Follow {
    /// Straight from rim to rim, like a skin.
    Flat,
    /// Leaves the rim the way the surface arrives there.
    Slope,
    /// Also goes on with the curve the surface has around the hole.
    Curve,
}

impl Follow {
    pub const NAMES: [&str; 3] = ["flat", "slope", "curve"];

    pub fn named(name: &str) -> Option<Self> {
        [Follow::Flat, Follow::Slope, Follow::Curve].into_iter().zip(Self::NAMES).find(|f| f.1 == name).map(|f| f.0)
    }
}

/// A hole and what is around it.
#[derive(Clone, Default)]
pub struct Place {
    /// First the corners of the rim, in the order the filling goes round, then others.
    pub points: Vec<Vec3>,
    /// Red, green, blue and how well it was seen.
    pub looks: Vec<[f32; 4]>,
    pub rim: usize,
    /// The triangles around the hole.
    pub around: Vec<[u32; 3]>,
}

/// New surface: its triangles are between the corners of the place and, after those, its own.
#[derive(Clone, Default, Debug)]
pub struct Patch {
    pub points: Vec<Vec3>,
    pub looks: Vec<[f32; 4]>,
    pub triangles: Vec<[u32; 3]>,
}

/// Rims with more corners are closed corner by corner, as the best way takes too long to find.
const MOST_BEST: usize = 300;
/// So many new corners at most; what is large is made with larger triangles in the middle.
const MOST_NEW: usize = 6000;
/// By how much triangles may grow from one to the next away from the rim.
const GROWTH: f64 = 1.25;

fn plus(a: Vec3, b: Vec3, by: f64) -> Vec3 {
    std::array::from_fn(|k| a[k] + b[k] * by)
}

/// Twice the area, the way the triangle faces.
fn facing(p: [Vec3; 3]) -> Vec3 {
    cross(minus(p[1], p[0]), minus(p[2], p[0]))
}

fn unit(v: Vec3) -> Option<Vec3> {
    let l = length(v);
    (l > 1e-12).then(|| v.map(|x| x / l))
}

fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

fn sides(t: [u32; 3]) -> [(u32, u32); 3] {
    [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]
}

/// How far two triangles are turned against each other, 0 to half a turn.
fn bend(a: Option<Vec3>, b: Option<Vec3>) -> f64 {
    match (a, b) {
        (Some(a), Some(b)) => length(cross(a, b)).atan2(dot(a, b)),
        _ => 0.0,
    }
}

/// Fills the hole. `taken` tells whether the mesh has an edge between two corners of the place
/// already; the filling may not use it again.
pub fn fill(place: &Place, follow: Follow, taken: &dyn Fn(u32, u32) -> bool) -> Result<Patch, String> {
    let first = first(place, taken)?;
    let mut factor = 1.0;
    loop {
        let mut patch = Draft::new(place, first.clone(), taken);
        if patch.divide(factor) {
            return patch.shaped(follow);
        }
        factor *= 1.5;
    }
}

/// The triangles between the corners of the rim alone.
fn first(place: &Place, taken: &dyn Fn(u32, u32) -> bool) -> Result<Vec<[u32; 3]>, String> {
    const CROSSES: &str = "the hole cannot be closed without running into the mesh";
    let n = place.rim;
    if n < 3 {
        return Err("this is not a hole".into());
    }
    if n == 3 {
        return Ok(vec![[0, 1, 2]]);
    }
    // What is behind each edge of the rim.
    let mut behind: HashMap<(u32, u32), Option<Vec3>> = HashMap::new();
    for t in &place.around {
        for (a, b) in sides(*t) {
            if (a as usize) < n && (b as usize) < n {
                behind.insert((b, a), unit(facing(t.map(|i| place.points[i as usize]))));
            }
        }
    }
    let of = |i: usize, k: usize| behind.get(&(i as u32, k as u32)).copied().flatten();
    if n <= MOST_BEST {
        return least_bent(&place.points[..n], of, taken).ok_or_else(|| CROSSES.into());
    }
    let points = &place.points[..n];
    let around = (0..n).map(|i| length(minus(points[i], points[(i + 1) % n]))).sum();
    let way = |i: usize| of(i, (i + 1) % n).or(of((i + n - 1) % n, i)).unwrap_or_default();
    let mut new: HashSet<(u32, u32)> = HashSet::new();
    let (all, left) = ears(points, around, way, |a, b| !taken(a as u32, b as u32) && new.insert(key(a as u32, b as u32)));
    if left.is_empty() { Ok(all.into_iter().map(|t| t.map(|i| i as u32)).collect()) } else { Err(CROSSES.into()) }
}

/// The triangles over a rim whose sharpest bend is the least, and of those with the least area.
/// The best ones over a part of the rim are made of the best ones over two smaller parts.
fn least_bent(p: &[Vec3], behind: impl Fn(usize, usize) -> Option<Vec3>, taken: &dyn Fn(u32, u32) -> bool) -> Option<Vec<[u32; 3]>> {
    const NEVER: f64 = 10.0;
    let n = p.len();
    let at = |i: usize, k: usize| i * n + k;
    let mut cost = vec![(0.0f64, 0.0f64); n * n];
    let mut by = vec![0usize; n * n];
    let mut way: Vec<Option<Vec3>> = vec![None; n * n];
    (0..n - 1).for_each(|i| way[at(i, i + 1)] = behind(i, i + 1));
    for span in 2..n {
        for i in 0..n - span {
            let k = i + span;
            let mut best: Option<((f64, f64), usize, Option<Vec3>)> = None;
            // The last edge is one of the rim.
            let barred = span < n - 1 && taken(i as u32, k as u32);
            for m in i + 1..k {
                let (left, right) = (cost[at(i, m)], cost[at(m, k)]);
                let face = facing([p[i], p[m], p[k]]);
                let own = unit(face);
                let mut bent = if barred {
                    NEVER
                } else if own.is_none() {
                    std::f64::consts::PI
                } else {
                    bend(own, way[at(i, m)]).max(bend(own, way[at(m, k)]))
                };
                if span == n - 1 {
                    bent = bent.max(bend(own, behind(k, i)));
                }
                let all = (bent.max(left.0).max(right.0), left.1 + right.1 + length(face));
                if best.is_none_or(|(b, _, _)| if (all.0 - b.0).abs() > 1e-9 { all.0 < b.0 } else { all.1 < b.1 }) {
                    best = Some((all, m, own));
                }
            }
            let (all, m, own) = best?;
            (cost[at(i, k)], by[at(i, k)], way[at(i, k)]) = (all, m, own);
        }
    }
    if cost[at(0, n - 1)].0 >= NEVER {
        return None;
    }
    let (mut all, mut parts) = (Vec::with_capacity(n - 2), vec![(0, n - 1)]);
    while let Some((i, k)) = parts.pop() {
        if k >= i + 2 {
            let m = by[at(i, k)];
            all.push([i as u32, m as u32, k as u32]);
            parts.extend([(i, m), (m, k)]);
        }
    }
    Some(all)
}

/// A filling in work.
#[derive(Clone)]
struct Draft<'a> {
    place: &'a Place,
    taken: &'a dyn Fn(u32, u32) -> bool,
    /// Those of the place and then the new ones.
    points: Vec<Vec3>,
    looks: Vec<[f32; 4]>,
    /// How long edges are to be at each corner.
    size: Vec<f64>,
    triangles: Vec<[u32; 3]>,
    /// The triangle each side belongs to, by the way it goes.
    on: HashMap<(u32, u32), u32>,
}

impl<'a> Draft<'a> {
    fn new(place: &'a Place, triangles: Vec<[u32; 3]>, taken: &'a dyn Fn(u32, u32) -> bool) -> Self {
        let (n, p) = (place.rim, &place.points);
        let edge = |i: usize| length(minus(p[i], p[(i + 1) % n]));
        let mut size = vec![0.0; p.len()];
        (0..n).for_each(|i| size[i] = (edge(i) + edge((i + n - 1) % n)) / 2.0);
        let on = (0..).zip(&triangles).flat_map(|(k, t)| sides(*t).map(|s| (s, k))).collect();
        Draft { place, taken, points: p.clone(), looks: place.looks.clone(), size, triangles, on }
    }

    fn new_ones(&self) -> std::ops::Range<usize> {
        self.place.points.len()..self.points.len()
    }

    /// Divides triangles until they are as fine as the rim, or `factor` times as large. False
    /// when that gets too many.
    fn divide(&mut self, factor: f64) -> bool {
        (0..self.place.rim).for_each(|i| self.size[i] *= factor);
        self.turn_edges();
        for _ in 0..40 {
            let mut more = false;
            for n in 0..self.triangles.len() {
                let t = self.triangles[n];
                let p = t.map(|i| self.points[i as usize]);
                let middle: Vec3 = std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
                let size = t.iter().map(|i| self.size[*i as usize]).sum::<f64>() / 3.0;
                let far = |k: usize| std::f64::consts::SQRT_2 * length(minus(middle, p[k]));
                if (0..3).all(|k| far(k) > size && far(k) > self.size[t[k] as usize]) {
                    self.split(n as u32, middle, size * GROWTH);
                    more = true;
                }
            }
            if self.new_ones().len() > MOST_NEW {
                return false;
            }
            if !more {
                break;
            }
            self.turn_edges();
        }
        true
    }

    /// Puts a corner into a triangle.
    fn split(&mut self, n: u32, at: Vec3, size: f64) {
        let [a, b, c] = self.triangles[n as usize];
        let new = self.points.len() as u32;
        self.looks.push(std::array::from_fn(|k| [a, b, c].iter().map(|i| self.looks[*i as usize][k]).sum::<f32>() / 3.0));
        self.points.push(at);
        self.size.push(size);
        let more = self.triangles.len() as u32;
        self.put(n, [a, b, new]);
        self.triangles.extend([[0; 3]; 2]);
        self.put(more, [b, c, new]);
        self.put(more + 1, [c, a, new]);
    }

    fn put(&mut self, n: u32, t: [u32; 3]) {
        self.triangles[n as usize] = t;
        sides(t).into_iter().for_each(|s| _ = self.on.insert(s, n));
    }

    /// Turns the edge between two triangles round wherever that makes them less pointed.
    fn turn_edges(&mut self) {
        let mut all: VecDeque<(u32, u32)> = self.triangles.iter().flat_map(|t| sides(*t)).filter(|s| s.0 < s.1).collect();
        // Every edge has an end to this; should rounding make two turn for ever, this has one too.
        let mut left = all.len() * 20;
        while let Some((a, b)) = all.pop_front()
            && left > 0
        {
            left -= 1;
            let (Some(&one), Some(&two)) = (self.on.get(&(a, b)), self.on.get(&(b, a))) else { continue };
            let other = |n: u32| self.triangles[n as usize].into_iter().find(|i| *i != a && *i != b);
            let (Some(c), Some(d)) = (other(one), other(two)) else { continue };
            let p = [a, b, c, d].map(|i| self.points[i as usize]);
            let angle = |at: Vec3| {
                let (u, v) = (minus(p[0], at), minus(p[1], at));
                length(cross(u, v)).atan2(dot(u, v))
            };
            if angle(p[2]) + angle(p[3]) <= std::f64::consts::PI + 1e-6 || self.on.contains_key(&(c, d)) || self.on.contains_key(&(d, c)) {
                continue;
            }
            let old = self.place.points.len() as u32;
            if c < old && d < old && (self.taken)(c, d) {
                continue;
            }
            let way = plus(facing([p[0], p[1], p[2]]), facing([p[1], p[0], p[3]]), 1.0);
            if [[p[0], p[3], p[2]], [p[3], p[1], p[2]]].iter().any(|t| dot(facing(*t), way) <= 0.0) {
                continue;
            }
            self.on.remove(&(a, b));
            self.on.remove(&(b, a));
            self.put(one, [a, d, c]);
            self.put(two, [d, b, c]);
            all.extend([(a, d), (d, b), (b, c), (c, a)]);
        }
    }

    /// Puts the new corners where the surface wants them.
    fn shaped(mut self, follow: Follow) -> Result<Patch, String> {
        if !self.new_ones().is_empty() {
            // First like a skin, which is a good start whatever the triangles were like.
            self.relax(None)?;
            self.turn_edges();
            self.relax(None)?;
            if follow != Follow::Flat {
                let base = (follow == Follow::Curve).then(|| Base::around(self.place)).flatten();
                // Where the rim is uneven, corners can slide over it and fold the surface back.
                // Then they only move straight up or down from the skin, or not at all.
                let ways = self.ways();
                let mut best = None;
                for straight in [false, true] {
                    let mut bent = self.clone();
                    let went = (0..2).try_for_each(|_| {
                        bent.relax(Some(base.as_ref()))?;
                        if straight {
                            bent.straighten(&self.points, &ways);
                        }
                        bent.turn_edges();
                        Ok::<_, String>(())
                    });
                    let folds = bent.folds();
                    if went.is_ok() && best.as_ref().is_none_or(|(least, _)| folds < *least) {
                        best = Some((folds, bent));
                    }
                    if best.as_ref().is_some_and(|b| b.0 == 0) {
                        break;
                    }
                }
                if let Some((folds, bent)) = best && (folds == 0 || folds <= self.folds()) {
                    self = bent;
                }
            }
        }
        let old = self.place.points.len();
        Ok(Patch { points: self.points.split_off(old), looks: self.looks.split_off(old), triangles: self.triangles })
    }

    /// The way the surface faces at each corner.
    fn ways(&self) -> Vec<Vec3> {
        let mut ways = vec![[0.0; 3]; self.points.len()];
        for t in &self.triangles {
            let f = facing(t.map(|i| self.points[i as usize]));
            t.iter().for_each(|i| ways[*i as usize] = plus(ways[*i as usize], f, 1.0));
        }
        ways.into_iter().map(|w| unit(w).unwrap_or_default()).collect()
    }

    /// Takes back how far the new corners went aside from where they were.
    fn straighten(&mut self, from: &[Vec3], ways: &[Vec3]) {
        for i in self.new_ones() {
            self.points[i] = plus(from[i], ways[i], dot(minus(self.points[i], from[i]), ways[i]));
        }
    }

    /// At how many edges the new surface is folded back onto itself or what is around it.
    fn folds(&self) -> usize {
        const BACK: f64 = 2.1;
        let rim = self.place.rim;
        let near = self.place.around.iter().filter(|t| t.iter().any(|i| (*i as usize) < rim));
        let way: HashMap<(u32, u32), Option<Vec3>> = self.triangles.iter().chain(near).flat_map(|t| { let f = unit(facing(t.map(|i| self.points[i as usize]))); sides(*t).map(|s| (s, f)) }).collect();
        self.triangles.iter().flat_map(|t| sides(*t)).filter(|s| way.get(&(s.1, s.0)).is_some_and(|other| bend(way[s], *other) > BACK)).count()
    }

    /// Moves the new corners. None: to where the skin is smallest. Otherwise to where it bends
    /// as evenly as it can, compared with the base if there is one, and leaves the rim the way
    /// the surface arrives there.
    fn relax(&mut self, bent: Option<Option<&Base>>) -> Result<(), String> {
        let new = self.new_ones();
        let (old, rim) = (new.start, self.place.rim);
        // Only what touches the rim counts of the surface around.
        let near = self.place.around.iter().filter(|t| t.iter().any(|i| (*i as usize) < rim));
        let triangles: Vec<[u32; 3]> = self.triangles.iter().chain(near.filter(|_| bent.is_some())).copied().collect();
        let mut points = self.points.clone();
        if let Some(base) = bent {
            self.steady(&triangles, base, &mut points);
        }
        // How much each edge pulls, the area around each corner, and whether it has triangles all
        // around.
        let mut pull: HashMap<(u32, u32), f64> = HashMap::new();
        let mut area = vec![0.0; points.len()];
        let mut open: HashMap<(u32, u32), i32> = HashMap::new();
        for t in &triangles {
            let p = t.map(|i| points[i as usize]);
            let double = length(facing(p)).max(1e-12);
            for k in 0..3 {
                let (a, b, c) = (k, (k + 1) % 3, (k + 2) % 3);
                let (u, v) = (minus(p[a], p[c]), minus(p[b], p[c]));
                // Very pointed triangles must not outweigh all others.
                *pull.entry(key(t[a], t[b])).or_default() += (dot(u, v) / double).clamp(-2.0, 10.0) / 2.0;
                area[t[k] as usize] += double / 6.0;
                *open.entry(key(t[a], t[b])).or_default() += 1;
            }
        }
        let mut whole = vec![true; points.len()];
        open.iter().filter(|e| *e.1 != 2).for_each(|((a, b), _)| (whole[*a as usize], whole[*b as usize]) = (false, false));
        let mut beside: Vec<Vec<(u32, f64)>> = vec![Vec::new(); points.len()];
        let mut edges: Vec<_> = pull.into_iter().map(|(e, w)| (e, w.max(0.01))).collect();
        edges.sort_unstable_by_key(|e| e.0);
        for ((a, b), w) in edges {
            beside[a as usize].push((b, w));
            beside[b as usize].push((a, w));
        }
        let wanted: Option<Vec<Vec3>> = bent.flatten().map(|base| points.iter().map(|p| base.under(*p)).collect());
        // One row for each corner that counts: how far it is from the middle of those beside it.
        let row = |v: usize| -> Vec<(u32, f64)> {
            let sum: f64 = beside[v].iter().map(|b| b.1).sum();
            beside[v].iter().map(|(o, w)| (*o, -w)).chain([(v as u32, sum)]).collect()
        };
        let count = new.len();
        let mut system = System::new(count);
        let free = |i: u32| (i as usize >= old).then(|| i as usize - old);
        let add = |rows: &[(u32, f64)], weight: f64, system: &mut System| {
            for &(i, a) in rows {
                let Some(r) = free(i) else { continue };
                for &(j, b) in rows {
                    match free(j) {
                        Some(c) => system.add(r, c, a * b * weight),
                        None => (0..3).for_each(|k| system.right[r][k] -= a * b * weight * points[j as usize][k]),
                    }
                }
                if let Some(wanted) = &wanted {
                    let turn = rows.iter().fold([0.0; 3], |s, (j, b)| plus(s, wanted[*j as usize], *b));
                    system.right[r] = plus(system.right[r], turn, a * weight);
                }
            }
        };
        if bent.is_some() {
            for v in (old..points.len()).chain((0..rim).filter(|&v| whole[v])) {
                add(&row(v), 1.0 / area[v].max(1e-12), &mut system);
            }
        } else {
            for v in old..points.len() {
                for &(o, w) in beside[v].iter().filter(|b| (b.0 as usize) < v || (b.0 as usize) < old) {
                    add(&[(v as u32, 1.0), (o, -1.0)], w, &mut system);
                }
            }
        }
        let found = system.solve().ok_or("the hole has a shape that no surface could be found for")?;
        // Something far off is a mistake in the numbers and not a surface.
        let size = (0..rim).map(|i| length(minus(self.points[i], self.points[0]))).fold(0.0, f64::max);
        if found.iter().any(|p| length(minus(*p, self.points[0])) > 4.0 * size) {
            return Err("the surface around the hole is too uneven for that".into());
        }
        self.points[old..].copy_from_slice(&found);
        Ok(())
    }

    /// The surface next to the rim as it is without the noise of the scan: a slope taken from the
    /// nearest corners alone would be mostly noise.
    fn steady(&self, triangles: &[[u32; 3]], base: Option<&Base>, points: &mut [Vec3]) {
        let rim = self.place.rim;
        let old = self.place.points.len();
        let mut at: HashMap<u32, Vec<u32>> = HashMap::new();
        for t in triangles {
            for (a, b) in sides(*t).into_iter().flat_map(|(a, b)| [(a, b), (b, a)]) {
                if (rim..old).contains(&(a as usize)) && (b as usize) < rim {
                    let all = at.entry(a).or_default();
                    if !all.contains(&b) {
                        all.push(b);
                    }
                }
            }
        }
        let p = &self.place.points;
        let edge = (0..rim).map(|i| length(minus(p[i], p[(i + 1) % rim]))).sum::<f64>() / rim as f64;
        let reach = 5.0 * edge;
        let faces: Vec<(Vec3, Vec3)> = self.place.around.iter().map(|t| t.map(|i| p[i as usize])).map(|t| (std::array::from_fn(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0), facing(t))).collect();
        for (q, with) in at {
            let n = with.len() as f64;
            let middle: Vec3 = with.iter().fold([0.0; 3], |s, i| plus(s, p[*i as usize], 1.0 / n));
            let here = p[q as usize];
            points[q as usize] = match base {
                Some(base) => {
                    // As far from the base as the rim is beside it.
                    let off: f64 = with.iter().map(|i| base.height(p[*i as usize])).sum::<f64>() / n;
                    plus(here, base.up, off - base.height(here))
                }
                None => {
                    let way = faces.iter().filter(|f| length(minus(f.0, middle)) < reach).fold([0.0; 3], |s, f| plus(s, f.1, 1.0));
                    unit(way).map_or(here, |way| plus(here, way, -dot(way, minus(here, middle))))
                }
            };
        }
    }
}

/// The curve of the surface around a hole: a height over a plane, with its bends.
struct Base {
    from: Vec3,
    right: Vec3,
    ahead: Vec3,
    up: Vec3,
    scale: f64,
    numbers: [f64; 6],
}

impl Base {
    /// None when the surface around is no height over any plane, or too uneven to tell.
    fn around(place: &Place) -> Option<Self> {
        let p = &place.points;
        let way = place.around.iter().fold([0.0; 3], |s, t| plus(s, facing(t.map(|i| p[i as usize])), 1.0));
        let up = unit(way)?;
        // Nearly all of it has to face the same side.
        let (mut with, mut all) = (0.0, 0.0);
        for t in &place.around {
            let f = facing(t.map(|i| p[i as usize]));
            all += length(f);
            with += if dot(f, up) > 0.3 * length(f) { length(f) } else { 0.0 };
        }
        if with < 0.95 * all {
            return None;
        }
        let side = if up[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let right = unit(cross(side, up))?;
        let from = p[..place.rim].iter().fold([0.0; 3], |s, q| plus(s, *q, 1.0 / place.rim as f64));
        let scale = p[..place.rim].iter().map(|q| length(minus(*q, from))).fold(0.0, f64::max).max(1e-9);
        let mut base = Base { from, right, ahead: cross(up, right), up, scale, numbers: [0.0; 6] };
        // What does not go with the rest, such as an edge or a screw nearby, counts less each time.
        let mut weights = vec![1.0; p.len()];
        let mut typical = 0.0;
        for _ in 0..6 {
            let mut m = [[0.0; 7]; 6];
            for (q, w) in p.iter().zip(&weights) {
                let (terms, h) = base.terms(*q);
                for r in 0..6 {
                    (0..6).for_each(|c| m[r][c] += w * terms[r] * terms[c]);
                    m[r][6] += w * terms[r] * h;
                }
            }
            (0..6).for_each(|r| m[r][r] += 1e-9 * p.len() as f64);
            base.numbers = solved(m)?;
            let off: Vec<f64> = p.iter().map(|q| base.height(*q).abs()).collect();
            let mut sorted = off.clone();
            sorted.sort_unstable_by(f64::total_cmp);
            typical = sorted[sorted.len() / 2];
            let most = (4.0 * 1.48 * typical).max(1e-6 * scale);
            weights = off.iter().map(|o| if *o < most { (1.0 - (o / most).powi(2)).powi(2) } else { 0.0 }).collect();
        }
        // The rim itself has to go with it, or the filling would jump there.
        let mut rim: Vec<f64> = p[..place.rim].iter().map(|q| base.height(*q).abs()).collect();
        rim.sort_unstable_by(f64::total_cmp);
        (typical < 0.05 * scale && rim[rim.len() * 3 / 4] < 0.1 * scale).then_some(base)
    }

    fn terms(&self, p: Vec3) -> ([f64; 6], f64) {
        let d = minus(p, self.from);
        let (x, y) = (dot(d, self.right) / self.scale, dot(d, self.ahead) / self.scale);
        ([1.0, x, y, x * x, x * y, y * y], dot(d, self.up))
    }

    /// How far a point is over the curve.
    fn height(&self, p: Vec3) -> f64 {
        let (terms, h) = self.terms(p);
        h - terms.iter().zip(self.numbers).map(|(a, b)| a * b).sum::<f64>()
    }

    fn under(&self, p: Vec3) -> Vec3 {
        plus(p, self.up, -self.height(p))
    }
}

/// Six equations with six unknowns.
fn solved(mut m: [[f64; 7]; 6]) -> Option<[f64; 6]> {
    for k in 0..6 {
        let best = (k..6).max_by(|a, b| m[*a][k].abs().total_cmp(&m[*b][k].abs()))?;
        m.swap(k, best);
        if m[k][k].abs() < 1e-12 {
            return None;
        }
        for r in 0..6 {
            if r != k {
                let f = m[r][k] / m[k][k];
                (k..7).for_each(|c| m[r][c] -= f * m[k][c]);
            }
        }
    }
    Some(std::array::from_fn(|k| m[k][6] / m[k][k]))
}

/// Many equations of which each has few unknowns, the same both ways (row with column), and
/// three right sides.
struct System {
    rows: Vec<HashMap<u32, f64>>,
    right: Vec<[f64; 3]>,
}

impl System {
    fn new(count: usize) -> Self {
        System { rows: vec![HashMap::new(); count], right: vec![[0.0; 3]; count] }
    }

    fn add(&mut self, r: usize, c: usize, v: f64) {
        *self.rows[r].entry(c as u32).or_default() += v;
    }

    /// Those next to each other get numbers close to each other, then each is taken out of the
    /// ones after it (Cholesky).
    fn solve(&self) -> Option<Vec<Vec3>> {
        let n = self.rows.len();
        let mut number = vec![u32::MAX; n];
        let mut order: Vec<usize> = Vec::with_capacity(n);
        for start in 0..n {
            if number[start] != u32::MAX {
                continue;
            }
            // From an end of the patch on, which is as far from anywhere as one gets.
            let mut from = start;
            for _ in 0..2 {
                let mut seen: HashSet<usize> = HashSet::from([from]);
                let mut queue = VecDeque::from([from]);
                while let Some(at) = queue.pop_front() {
                    from = at;
                    let mut next: Vec<usize> = self.rows[at].keys().map(|k| *k as usize).collect();
                    next.sort_unstable();
                    queue.extend(next.into_iter().filter(|o| seen.insert(*o)));
                }
            }
            let mut head = order.len();
            number[from] = order.len() as u32;
            order.push(from);
            while head < order.len() {
                let mut next: Vec<usize> = self.rows[order[head]].keys().map(|k| *k as usize).filter(|o| number[*o] == u32::MAX).collect();
                next.sort_unstable_by_key(|o| (self.rows[*o].len(), *o));
                for o in next {
                    number[o] = order.len() as u32;
                    order.push(o);
                }
                head += 1;
            }
        }
        // Each row from its first number that is not nothing up to the diagonal.
        let mut rows: Vec<(usize, Vec<f64>)> = Vec::with_capacity(n);
        for (i, old) in order.iter().enumerate() {
            let begin = self.rows[*old].keys().map(|k| number[*k as usize] as usize).min().unwrap_or(i).min(i);
            let mut row = vec![0.0; i - begin + 1];
            for (k, v) in &self.rows[*old] {
                let c = number[*k as usize] as usize;
                if c <= i {
                    row[c - begin] += v;
                }
            }
            let own = row[i - begin];
            for c in begin..i {
                let (from, other): &(usize, Vec<f64>) = &rows[c];
                let low = begin.max(*from);
                let sum: f64 = row[low - begin..c - begin].iter().zip(&other[low - from..c - from]).map(|(a, b)| a * b).sum();
                row[c - begin] = (row[c - begin] - sum) / other[c - from];
            }
            let rest = own - row[..i - begin].iter().map(|v| v * v).sum::<f64>();
            if !(rest > 1e-13 * own.abs()) {
                return None;
            }
            row[i - begin] = rest.sqrt();
            rows.push((begin, row));
        }
        let mut x: Vec<[f64; 3]> = order.iter().map(|o| self.right[*o]).collect();
        for i in 0..n {
            let (begin, row) = &rows[i];
            for k in 0..3 {
                let sum: f64 = row[..i - begin].iter().zip(&x[*begin..i]).map(|(a, b)| a * b[k]).sum();
                x[i][k] = (x[i][k] - sum) / row[i - begin];
            }
        }
        for i in (0..n).rev() {
            let (begin, row) = &rows[i];
            for k in 0..3 {
                x[i][k] /= row[i - begin];
                let now = x[i][k];
                row[..i - begin].iter().zip(&mut x[*begin..i]).for_each(|(a, b)| b[k] -= a * now);
            }
        }
        let mut out = vec![[0.0; 3]; n];
        order.iter().zip(x).for_each(|(o, v)| out[*o] = v);
        out.iter().flatten().all(|v| v.is_finite()).then_some(out)
    }
}

/// A strip across the hole that leaves two smaller ones. `ends` are the two places on the rim
/// it goes between, by number, and `wide` how wide it is to be, in mm.
pub fn bridge(place: &Place, ends: [usize; 2], wide: f64, taken: &dyn Fn(u32, u32) -> bool) -> Result<Patch, String> {
    let (n, p) = (place.rim, &place.points);
    // So many steps to both sides of each end.
    let reach = |at: usize, way: usize| {
        let (mut far, mut k) = (0.0, 0);
        while far < wide / 2.0 && k < n / 4 {
            let here = (at + way * k) % n;
            let next = (here + way) % n;
            far += length(minus(p[here], p[next]));
            k += 1;
        }
        k.max(1)
    };
    // Backwards round the rim is n - 1 steps forwards.
    let [a, b] = ends.map(|e| (((e % n) + n - reach(e % n, n - 1)) % n, reach(e % n, n - 1) + reach(e % n, 1)));
    let along = |(from, steps): (usize, usize)| (0..=steps).map(move |k| (from + k) % n);
    let (one, two): (Vec<usize>, Vec<usize>) = (along(a).collect(), along(b).collect());
    if one.iter().any(|i| two.contains(i)) {
        return Err("the two places are too close to each other along the rim".into());
    }
    // Both sides of the strip curve from rim to rim, leaving each the way the surface arrives.
    let mut ways: HashMap<usize, Vec3> = HashMap::new();
    for t in &place.around {
        for (x, y) in sides(*t).into_iter().filter(|s| (s.0 as usize) < n && (s.1 as usize) < n) {
            // From the surface out into the hole, along the surface.
            let out = cross(minus(p[y as usize], p[x as usize]), facing(t.map(|i| p[i as usize])));
            for i in [x, y] {
                let way = ways.entry(i as usize).or_default();
                *way = plus(*way, unit(out).unwrap_or_default(), 1.0);
            }
        }
    }
    // Each end leaves as a whole: a single corner of an uneven rim can point anywhere.
    let whole = |end: &[usize]| unit(end.iter().filter_map(|i| ways.get(i)).fold([0.0; 3], |s, w| plus(s, unit(*w).unwrap_or_default(), 1.0))).unwrap_or_default();
    let out = [whole(&one), whole(&two)];
    let up = place.around.iter().filter(|t| t.iter().any(|i| one.contains(&(*i as usize)) || two.contains(&(*i as usize)))).fold([0.0; 3], |s, t| plus(s, facing(t.map(|i| p[i as usize])), 1.0));
    let size = (0..n).map(|i| length(minus(p[i], p[(i + 1) % n]))).sum::<f64>() / n as f64;
    let mut loop_: Vec<u32> = one.iter().map(|i| *i as u32).collect();
    let (mut extra, mut looks) = (Vec::new(), Vec::new());
    let mut side = |from: usize, to: usize, out: [Vec3; 2], loop_: &mut Vec<u32>| -> Result<(), String> {
        let (s, e) = (p[from], p[to]);
        let far = length(minus(e, s));
        // Up and down with the surface, but not aside, where the two sides would meet.
        let aside = unit(cross(up, minus(e, s))).unwrap_or_default();
        let way = |w: Vec3| plus(w, aside, -dot(w, aside)).map(|v| v * far);
        let (u, v) = (way(out[0]), way(out[1]).map(|v| -v));
        let steps = (far / size).ceil().clamp(1.0, 400.0) as usize;
        if steps == 1 && (from + 1) % n != to && taken(from as u32, to as u32) {
            return Err("the two places are joined already".into());
        }
        for k in 1..steps {
            let t = k as f64 / steps as f64;
            let (t2, t3) = (t * t, t * t * t);
            loop_.push((place.points.len() + extra.len()) as u32);
            extra.push(std::array::from_fn(|i| (2.0 * t3 - 3.0 * t2 + 1.0) * s[i] + (t3 - 2.0 * t2 + t) * u[i] + (3.0 * t2 - 2.0 * t3) * e[i] + (t3 - t2) * v[i]));
            looks.push(std::array::from_fn(|i| place.looks[from][i] + (place.looks[to][i] - place.looks[from][i]) * t as f32));
        }
        Ok(())
    };
    side(*one.last().ok_or("")?, two[0], out, &mut loop_)?;
    loop_.extend(two.iter().map(|i| *i as u32));
    side(*two.last().ok_or("")?, one[0], [out[1], out[0]], &mut loop_)?;
    // The strip itself is a filling with its edge as the rim.
    let mut number: HashMap<u32, u32> = (0..).zip(&loop_).map(|(k, i)| (*i, k)).collect();
    let (all, looks_all): (Vec<Vec3>, Vec<[f32; 4]>) = (p.iter().chain(&extra).copied().collect(), place.looks.iter().chain(&looks).copied().collect());
    let mut order = loop_.clone();
    for i in place.around.iter().flatten() {
        number.entry(*i).or_insert_with(|| {
            order.push(*i);
            order.len() as u32 - 1
        });
    }
    let strip = Place {
        points: order.iter().map(|i| all[*i as usize]).collect(),
        looks: order.iter().map(|i| looks_all[*i as usize]).collect(),
        rim: loop_.len(),
        around: place.around.iter().map(|t| t.map(|i| number[&i])).collect(),
    };
    let old = p.len() as u32;
    let used = |a: u32, b: u32| {
        let (a, b) = (order[a as usize], order[b as usize]);
        a < old && b < old && taken(a, b)
    };
    let made = fill(&strip, Follow::Slope, &used)?;
    let from = all.len() as u32;
    let back = |i: u32| order.get(i as usize).copied().unwrap_or_else(|| from + i - order.len() as u32);
    extra.extend(made.points);
    looks.extend(made.looks);
    Ok(Patch { points: extra, looks, triangles: made.triangles.iter().map(|t| t.map(back)).collect() })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A square sheet over x and y from -30 to 30 mm at some height, without what is nearer to
    /// the middle than `hole` says, with `noise` mm of noise.
    pub fn place(step: f64, height: impl Fn(f64, f64) -> f64, hole: impl Fn(f64, f64) -> bool, noise: f64) -> Place {
        let n = (60.0 / step) as i32;
        let mut dice = 1u64;
        let mut number = HashMap::new();
        let (mut points, mut triangles) = (Vec::new(), Vec::new());
        for y in 0..=n {
            for x in 0..=n {
                let [u, v] = [x, y].map(|i| f64::from(i) * step - 30.0);
                dice = dice.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                points.push([u, v, height(u, v) + ((dice >> 40) as f64 / (1u64 << 24) as f64 - 0.5) * 2.0 * noise]);
                number.insert((x, y), points.len() as u32 - 1);
            }
        }
        for (x, y) in (0..n * n).map(|i| (i % n, i / n)) {
            let [a, b, c, d] = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)].map(|k| number[&k]);
            triangles.extend([[a, b, c], [b, d, c]]);
        }
        triangles.retain(|t| !t.iter().any(|i| hole(points[*i as usize][0], points[*i as usize][1])));
        // The rim: sides without a partner, turned round; the outer one is longer.
        let on: HashSet<(u32, u32)> = triangles.iter().flat_map(|t| sides(*t)).collect();
        let mut next: HashMap<u32, u32> = on.iter().filter(|s| !on.contains(&(s.1, s.0))).map(|s| (s.1, s.0)).collect();
        let outer = |i: u32| points[i as usize][0].abs().max(points[i as usize][1].abs()) > 29.99;
        next.retain(|a, b| !outer(*a) || !outer(*b));
        let first = *next.keys().min().unwrap();
        let mut rim = vec![first];
        while let Some(&to) = next.get(rim.last().unwrap()).filter(|t| **t != first) {
            rim.push(to);
        }
        let mut order = rim.clone();
        let mut new: HashMap<u32, u32> = (0..).zip(&rim).map(|(k, i)| (*i, k)).collect();
        for i in triangles.iter().flatten() {
            new.entry(*i).or_insert_with(|| {
                order.push(*i);
                order.len() as u32 - 1
            });
        }
        Place {
            points: order.iter().map(|i| points[*i as usize]).collect(),
            looks: vec![[100.0, 120.0, 140.0, 40.0]; order.len()],
            rim: rim.len(),
            around: triangles.iter().map(|t| t.map(|i| new[&i])).collect(),
        }
    }

    fn taken(place: &Place) -> impl Fn(u32, u32) -> bool {
        let edges: HashSet<(u32, u32)> = place.around.iter().flat_map(|t| sides(*t)).map(|(a, b)| key(a, b)).collect();
        move |a, b| edges.contains(&key(a, b))
    }

    /// Edges of both together that do not have one triangle each way, without the sheet's own end.
    fn open(place: &Place, patch: &Patch) -> usize {
        let mut count: HashMap<(u32, u32), i32> = HashMap::new();
        place.around.iter().chain(&patch.triangles).flat_map(|t| sides(*t)).for_each(|s| *count.entry(s).or_default() += 1);
        let at = |i: u32| place.points.get(i as usize).copied().unwrap_or_default();
        let outer = |i: u32| at(i)[0].abs().max(at(i)[1].abs()) > 29.99;
        count.iter().filter(|((a, b), n)| **n != 1 || count.get(&(*b, *a)) != Some(&1) && !(outer(*a) && outer(*b))).count()
    }

    /// The largest distance from a height.
    fn worst(patch: &Patch, height: impl Fn(f64, f64) -> f64) -> f64 {
        patch.points.iter().map(|p| (p[2] - height(p[0], p[1])).abs()).fold(0.0, f64::max)
    }

    #[test]
    fn a_filling_goes_on_as_the_surface_does() {
        let ball = |x: f64, y: f64| (60.0f64 * 60.0 - x * x - y * y).sqrt() - 60.0;
        let round = |x: f64, y: f64| x * x + y * y < 144.0;
        for (noise, limits) in [(0.0, [1.5, 0.35, 0.1]), (0.05, [1.5, 0.5, 0.15])] {
            let place = place(1.0, ball, round, noise);
            let mut off = Vec::new();
            for (follow, limit) in [Follow::Flat, Follow::Slope, Follow::Curve].into_iter().zip(limits) {
                let patch = fill(&place, follow, &taken(&place)).unwrap();
                assert_eq!(open(&place, &patch), 0);
                let far = worst(&patch, ball);
                println!("noise {noise}: {follow:?} {} new corners, {far:.3} mm off at most", patch.points.len());
                assert!(far < limit, "{follow:?} {far}");
                off.push(far);
            }
            assert!(off[2] < off[0] / 5.0);
        }
    }

    #[test]
    fn a_flat_hole_is_filled_flat() {
        let tilted = |x: f64, y: f64| 0.3 * x - 0.5 * y + 3.0;
        for follow in [Follow::Flat, Follow::Slope, Follow::Curve] {
            // Not round, and with a part that reaches in.
            let place = place(1.0, tilted, |x, y| x.abs() < 15.0 && y.abs() < 10.0 && !(x.abs() < 3.0 && y > -4.0), 0.0);
            let patch = fill(&place, follow, &taken(&place)).unwrap();
            assert_eq!(open(&place, &patch), 0);
            assert!(worst(&patch, tilted) < 1e-6, "{follow:?}");
            // None of it is folded over.
            let p: Vec<Vec3> = place.points.iter().chain(&patch.points).copied().collect();
            assert!(patch.triangles.iter().all(|t| facing(t.map(|i| p[i as usize]))[2] > 0.0), "{follow:?}");
        }
    }

    #[test]
    fn a_large_hole_has_larger_triangles_in_the_middle() {
        let flat = |_: f64, _: f64| 0.0;
        let place = place(0.25, flat, |x, y| x * x + y * y < 625.0, 0.0);
        let from = std::time::Instant::now();
        let patch = fill(&place, Follow::Curve, &taken(&place)).unwrap();
        println!("{} corners around, {} new, {:?}", place.rim, patch.points.len(), from.elapsed());
        assert!(patch.points.len() <= MOST_NEW && patch.points.len() > 500 && open(&place, &patch) == 0);
    }

    #[test]
    fn a_bridge_over_a_round_hole_is_not_twisted() {
        // A waved surface whose rim goes in steps, so its corners point all ways.
        let wave = |x: f64, y: f64| 4.7 * ((x + 3.0) / 4.5).sin() * ((y - 2.0) / 5.5).cos();
        for (x, y) in [(1.0, 0.0), (0.0, 1.0), (0.6, 0.8), (-0.8, 0.6)] {
            let place = place(0.5, wave, |x, y| x * x + y * y < 64.0, 0.02);
            let near = |x: f64, y: f64| (0..place.rim).min_by(|a, b| length(minus(place.points[*a], [x, y, wave(x, y)])).total_cmp(&length(minus(place.points[*b], [x, y, wave(x, y)])))).unwrap();
            let patch = bridge(&place, [near(8.0 * x, 8.0 * y), near(-8.0 * x, -8.0 * y)], 5.0, &taken(&place)).unwrap();
            let p: Vec<Vec3> = place.points.iter().chain(&patch.points).copied().collect();
            let back = patch.triangles.iter().filter(|t| facing(t.map(|i| p[i as usize]))[2] <= 0.0).count();
            assert_eq!(back, 0, "towards {x} {y}, of {}", patch.triangles.len());
        }
    }

    #[test]
    fn a_bridge_leaves_two_holes() {
        let pipe = |_: f64, y: f64| (40.0f64 * 40.0 - y * y).sqrt() - 40.0;
        let place = place(1.0, pipe, |x, y| x.abs() < 22.0 && y.abs() < 8.0, 0.02);
        let near = |x: f64, y: f64| (0..place.rim).min_by(|a, b| length(minus(place.points[*a], [x, y, pipe(x, y)])).total_cmp(&length(minus(place.points[*b], [x, y, pipe(x, y)])))).unwrap();
        let patch = bridge(&place, [near(0.0, -8.0), near(0.0, 8.0)], 5.0, &taken(&place)).unwrap();
        let far = worst(&patch, pipe);
        println!("{} new corners, {far:.3} mm off", patch.points.len());
        assert!(far < 0.3);
        // What is open now are two rims.
        let all: Vec<[u32; 3]> = place.around.iter().chain(&patch.triangles).copied().collect();
        let on: HashSet<(u32, u32)> = all.iter().flat_map(|t| sides(*t)).collect();
        assert_eq!(on.len(), all.len() * 3);
        let mut open: Vec<(u32, u32)> = on.iter().filter(|s| !on.contains(&(s.1, s.0))).map(|s| (s.1, s.0)).collect();
        open.sort_unstable();
        // The sheet's own end is the third.
        assert_eq!(crate::finish::rims(&open).len(), 3);
        assert!(bridge(&place, [3, 5], 5.0, &taken(&place)).is_err());
    }
}
