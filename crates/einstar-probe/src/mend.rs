//! Repairs on the mesh in work. Everything is tried on it first, and taken back when it does not
//! come out well. What does goes in as one edit.

use std::collections::{HashMap, HashSet};

use crate::calibration::Vec3;
use crate::closed::mates;
use crate::edit::{How, Work, NONE};
use crate::fill::{self, Follow, Patch, Place};
use crate::finish::{length, minus, rims};
use crate::history::Change;
use crate::mesh::{folded, root};
use crate::planes::cross;
use crate::problems::{crossing, Problem, Span, What};
use crate::refine::STOPPED;
use crate::volume::{steps, Corner, GRID, PARTS};

/// Most triangles around a hole that are looked at to see how the surface goes there.
const AROUND: usize = 30_000;
/// So many times a ring more is taken away when a place cannot be closed.
const TRIES: usize = 4;

/// How far surfaces that touched are pulled apart, as a share of the way to the corners around.
const APART: f64 = 0.1;

type Edge = (u32, u32);

/// Is told the share that is done, and answers whether to go on.
pub type Go<'a> = &'a mut dyn FnMut(f64) -> bool;

fn sides(t: [u32; 3]) -> [Edge; 3] {
    [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]
}

/// What a repair of several places came to.
#[derive(Default, Debug, PartialEq)]
pub struct Mended {
    pub done: usize,
    /// Those that could not be repaired, and why.
    pub failed: Vec<(u64, String)>,
}

pub enum Step {
    Out(u32),
    /// A triangle and a corner at the end.
    Triangle,
    Corner([u32; 3]),
}

/// An edit that is being tried.
pub struct Trial<'a> {
    pub w: &'a mut Work,
    steps: Vec<Step>,
    /// How many corners and triangles there were.
    corners: usize,
    triangles: usize,
    /// Where corners are, as no two may be in one place: programs would take them for one.
    places: HashSet<[u32; 3]>,
}

impl<'a> Trial<'a> {
    pub fn new(w: &'a mut Work) -> Self {
        let places = w.corners.iter().map(steps).collect();
        Trial { steps: Vec::new(), corners: w.corners.len(), triangles: w.triangles.len(), places, w }
    }

    pub fn out(&mut self, slots: &[u32]) {
        for &n in slots {
            if !self.w.gone[n as usize] {
                self.w.out(n);
                self.steps.push(Step::Out(n));
            }
        }
    }

    /// Takes back what was tried since there were so many steps.
    pub fn back(&mut self, to: usize) {
        for step in self.steps.drain(to..).rev() {
            match step {
                Step::Out(n) => self.w.back_in(n),
                Step::Triangle => self.w.drop_triangle(),
                Step::Corner(at) => {
                    self.w.drop_corner();
                    self.places.remove(&at);
                }
            }
        }
    }

    /// Puts in what was tried, and chooses the new triangles. Nothing happens if nothing came
    /// of it.
    pub fn keep(mut self, name: &str) -> Result<(), String> {
        let mut gone: Vec<u32> = self.steps.iter().filter_map(|s| if let Step::Out(n) = s { Some(*n) } else { None }).filter(|&n| (n as usize) < self.triangles).collect();
        gone.sort_unstable();
        let (corners, triangles) = (self.corners as u32, self.triangles);
        let mut number: HashMap<u32, u32> = HashMap::new();
        let mut new = Change { name: name.into(), gone, ..Change::default() };
        for n in triangles..self.w.triangles.len() {
            if self.w.gone[n] {
                continue;
            }
            let t = self.w.triangles[n].map(|c| {
                if c < corners {
                    return c;
                }
                *number.entry(c).or_insert_with(|| {
                    new.corners.push(self.w.corners[c as usize]);
                    corners + new.corners.len() as u32 - 1
                })
            });
            new.triangles.push(t);
        }
        self.back(0);
        if new.is_empty() {
            return Ok(());
        }
        let count = new.triangles.len();
        self.w.edit(new)?;
        let from = triangles as u32;
        self.w.take(&(from..from + count as u32).collect::<Vec<_>>(), How::Replace);
        Ok(())
    }

    /// Puts a filling into a hole. The corners of its place are these ones of the mesh.
    pub fn put(&mut self, numbers: &[u32], patch: &Patch) -> Result<Vec<u32>, String> {
        let old = numbers.len();
        let all = |i: u32| if (i as usize) < old { self.w.point(numbers[i as usize]) } else { patch.points[i as usize - old] };
        let mut ways = vec![[0.0; 3]; patch.points.len()];
        for t in &patch.triangles {
            let p = t.map(all);
            let n = cross(minus(p[1], p[0]), minus(p[2], p[0]));
            for &i in t.iter().filter(|i| (**i as usize) >= old) {
                let way: &mut Vec3 = &mut ways[i as usize - old];
                *way = std::array::from_fn(|k| way[k] + n[k]);
            }
        }
        let mut numbers = numbers.to_vec();
        for ((p, look), way) in patch.points.iter().zip(&patch.looks).zip(ways) {
            let Some([x, y, z]) = self.free(*p) else { return Err("there is no room for the new surface".into()) };
            let l = length(way).max(1e-12);
            let [r, g, b] = [0, 1, 2].map(|k| look[k].round().clamp(0.0, 255.0) as u32);
            // The scanner never saw any of it, which the last byte says.
            let corner: Corner = [x & 0xffff | y << 16, z & 0xffff | folded(way.map(|v| (v / l) as f32)) << 16, r | g << 8 | b << 16, 1 | x >> 16 << 8 | y >> 16 << 16 | z >> 16 << 24];
            numbers.push(self.corner(corner, [x, y, z]));
        }
        Ok(patch.triangles.iter().map(|t| {
            self.steps.push(Step::Triangle);
            self.w.add_triangle(t.map(|i| numbers[i as usize]))
        }).collect())
    }

    /// Closes the hole with this rim. On failure everything is as it was. `fine`: also when the
    /// new surface comes out folded or with triangles like needles.
    fn close(&mut self, rim: &[u32], follow: Follow, fine: bool) -> Result<Vec<u32>, String> {
        let (place, numbers) = self.w.place(rim);
        let patch = {
            let w = &*self.w;
            fill::fill(&place, follow, &|a, b| w.joined(numbers[a as usize], numbers[b as usize]))?
        };
        self.fit(&numbers, &patch, fine)
    }

    /// Puts it in if it does not run through the mesh.
    fn fit(&mut self, numbers: &[u32], patch: &Patch, fine: bool) -> Result<Vec<u32>, String> {
        let from = self.steps.len();
        let new = self.put(numbers, patch).and_then(|new| {
            if self.w.hits(&new) {
                return Err("the new surface would run through the mesh".into());
            }
            if fine && new.iter().any(|&n| self.w.misshapen(n).is_some()) {
                return Err("the edge around it is too uneven".into());
            }
            Ok(new)
        });
        if new.is_err() {
            self.back(from);
        }
        new
    }

    /// Closes all of these or none.
    fn close_all(&mut self, rims: &[Vec<u32>], follow: Follow, fine: bool) -> Result<Vec<u32>, String> {
        let begun = self.steps.len();
        let mut new = Vec::new();
        for rim in rims {
            match self.close(rim, follow, fine).or_else(|_| self.close(rim, Follow::Flat, fine)) {
                Ok(n) => new.extend(n),
                Err(e) => {
                    self.back(begun);
                    return Err(e);
                }
            }
        }
        Ok(new)
    }

    /// The same for one, and when that does not come out well with less of the uneven surface at
    /// its rim.
    fn close_well(&mut self, rim: &[u32], follow: Follow) -> Result<Vec<u32>, String> {
        let from = self.steps.len();
        let first = vec![rim.to_vec()];
        let mut rims = first.clone();
        let mut why = String::new();
        let mut touched = rim.to_vec();
        let had = self.w.crumbs(&touched);
        for turn in 0..TRIES {
            match self.close_all(&rims, follow, true) {
                Ok(_) if turn > 0 && !had && self.w.crumbs(&touched) => break,
                Ok(new) => return Ok(new),
                Err(e) => why = e,
            }
            // One ring less around it.
            let mut ring: Vec<u32> = rims.iter().flatten().flat_map(|&c| self.w.around(c)).collect();
            ring.sort_unstable();
            ring.dedup();
            touched.extend(ring.iter().flat_map(|&n| self.w.triangles[n as usize]));
            let before: HashSet<Edge> = ring.iter().flat_map(|&n| self.w.triangles[n as usize]).flat_map(|c| self.w.open_from(c)).collect();
            let (new, edge) = self.take_out(&ring);
            // Not so far that it runs into another hole.
            if edge || new.is_empty() || new.iter().flat_map(|r| edges(r)).any(|e| before.contains(&e)) {
                break;
            }
            rims = new;
        }
        self.back(from);
        // Closed and not pretty is still better than open.
        self.close_all(&first, follow, false).map_err(|_| why)
    }

    /// Closes a hole that was found before, also when what was repaired next to it has changed it
    /// since. Others that touch it stay open.
    fn close_hole(&mut self, rim: &[u32], follow: Follow) -> Result<(), String> {
        let from = self.steps.len();
        let there = if edges(rim).all(|e| self.w.open_from(e.0).contains(&e)) {
            vec![rim.to_vec()]
        } else {
            let its: HashSet<u32> = rim.iter().copied().collect();
            let mut all = self.w.rims_from(rim);
            // A triangle too many or one turned round is no hole.
            all.retain(|r| edges(r).any(|(a, b)| self.w.uses_of(b, a) == (1, 0)));
            let count = all.len();
            all.retain(|r| r.iter().filter(|c| its.contains(c)).count() * 2 > r.len());
            if all.is_empty() && count > 0 {
                return Err("it is part of a larger hole now".into());
            }
            all
        };
        let result = there.iter().try_for_each(|r| self.close_well(r, follow).map(|_| ()));
        if result.is_err() {
            self.back(from);
        }
        result
    }

    /// Takes triangles out and tells the rims that leaves. Those that are mostly the edge the
    /// mesh had before are left out, and the second says whether there were any.
    fn take_out(&mut self, slots: &[u32]) -> (Vec<Vec<u32>>, bool) {
        let corners: HashSet<u32> = slots.iter().flat_map(|&n| self.w.triangles[n as usize]).collect();
        let open = |w: &Work| -> HashSet<Edge> { corners.iter().flat_map(|&c| w.open_from(c)).collect() };
        let before = open(self.w);
        self.out(slots);
        let new: HashSet<Edge> = open(self.w).difference(&before).copied().collect();
        let mut all = self.w.rims_from(&new.iter().map(|e| e.0).collect::<Vec<_>>());
        all.retain(|r| edges(r).any(|e| new.contains(&e)));
        let count = all.len();
        all.retain(|r| {
            let long = |e: Edge| length(minus(self.w.point(e.0), self.w.point(e.1)));
            edges(r).map(|e| if new.contains(&e) { long(e) } else { -long(e) }).sum::<f64>() > 0.0
        });
        let edge = all.len() < count;
        (all, edge)
    }

    /// Takes a bad spot out and closes the place, with more and more of what is around it.
    fn renew_spot(&mut self, slots: &[u32], follow: Follow) -> Result<(), String> {
        let from = self.steps.len();
        let spot: Vec<u32> = slots.iter().copied().filter(|&n| !self.w.gone[n as usize]).collect();
        let mut slots = spot.clone();
        slots.sort_unstable();
        let mut why = String::new();
        for turn in 0..=TRIES {
            // The last time without anything around it, as that is better than to leave it.
            slots = if turn < TRIES { self.w.with_ring(&slots) } else { spot.clone() };
            let corners: Vec<u32> = slots.iter().flat_map(|&n| self.w.triangles[n as usize]).collect();
            let (before, had) = (self.w.rims_from(&corners).len(), self.w.crumbs(&corners));
            let (rims, edge) = self.take_out(&slots);
            // Nothing open at all: it was a thing of its own that only touched the rest.
            match self.close_all(&rims, follow, turn < TRIES) {
                Ok(_) if !had && self.w.crumbs(&corners) => why = "only crumbs would be left there".into(),
                Ok(_) if !edge => return Ok(()),
                // At the edge of the mesh it can just as well stay away, if that leaves one edge.
                Ok(_) if self.w.rims_from(&corners).len() <= before => return Ok(()),
                Ok(_) => why = "it is at the edge of the mesh".into(),
                Err(e) => why = e,
            }
            self.back(from);
        }
        Err(why)
    }

    /// Where surfaces touch along an edge or at a corner, gives each its own corners, a little
    /// apart. Takes nothing of them away.
    fn part(&mut self, slots: &[u32]) -> Result<(), String> {
        const NOT: &str = "the surfaces there cannot be told apart";
        let there: Vec<u32> = slots.iter().flat_map(|&n| self.w.triangles[n as usize]).collect();
        let had = self.w.crumbs(&there);
        let from = self.steps.len();
        let mut ends: Vec<u32> = Vec::new();
        for &n in slots.iter().filter(|n| !self.w.gone[**n as usize]) {
            for (a, b) in sides(self.w.triangles[n as usize]) {
                let (on, back) = self.w.uses_of(a, b);
                if on != back && on + back > 1 {
                    return Err(NOT.into());
                }
                if on > 1 {
                    ends.extend([a, b]);
                }
            }
        }
        ends.sort_unstable();
        ends.dedup();
        for &c in &ends {
            let all: Vec<u32> = self.w.around(c).collect();
            let mut number: HashMap<u32, u32> = HashMap::new();
            let mut points = Vec::new();
            let local: Vec<[u32; 3]> = all.iter().map(|&n| self.w.triangles[n as usize].map(|o| *number.entry(o).or_insert_with(|| {
                points.push(self.w.point(o));
                points.len() as u32 - 1
            }))).collect();
            // Triangles that go on into each other at this corner.
            let mates = mates(&points, &local);
            let mut fan: Vec<u32> = (0..all.len() as u32).collect();
            for (s, m) in (0u32..).zip(&mates).filter(|(_, m)| **m != NONE) {
                let t = self.w.triangles[all[s as usize / 3] as usize];
                if t[s as usize % 3] == c || t[(s as usize + 1) % 3] == c {
                    let (a, b) = (root(&mut fan, s / 3), root(&mut fan, m / 3));
                    fan[a.max(b) as usize] = a.min(b);
                }
            }
            let mut fans: HashMap<u32, Vec<u32>> = HashMap::new();
            (0..all.len() as u32).for_each(|k| fans.entry(root(&mut fan, k)).or_default().push(all[k as usize]));
            let mut fans: Vec<Vec<u32>> = fans.into_values().collect();
            fans.sort_by_key(|f| (std::cmp::Reverse(f.len()), f[0]));
            for its in &fans[1..] {
                // A little way into its own surface.
                let p = self.w.point(c);
                let others: Vec<Vec3> = its.iter().flat_map(|&n| self.w.triangles[n as usize]).filter(|o| *o != c).map(|o| minus(self.w.point(o), p)).collect();
                let way = others.iter().fold([0.0; 3], |s: Vec3, d| std::array::from_fn(|k| s[k] + d[k] * APART / others.len() as f64));
                let step = self.w.spacing / PARTS as f64;
                let grown = (step / way.iter().fold(1e-12, |m: f64, v| m.max(v.abs()))).max(1.0);
                let old = self.w.corners[c as usize];
                let Some(at) = self.free(std::array::from_fn(|k| p[k] + way[k] * grown)) else {
                    self.back(from);
                    return Err(NOT.into());
                };
                let new = self.corner([at[0] & 0xffff | at[1] << 16, at[2] & 0xffff | old[1] & 0xffff_0000, old[2], old[3] & 0xff | at[0] >> 16 << 8 | at[1] >> 16 << 16 | at[2] >> 16 << 24], at);
                for &n in its {
                    let t = self.w.triangles[n as usize].map(|o| if o == c { new } else { o });
                    self.out(&[n]);
                    self.steps.push(Step::Triangle);
                    self.w.add_triangle(t);
                }
            }
        }
        // Specks that only hung on there are not worth anything by themselves.
        if !had {
            let all: Vec<u32> = there.iter().copied().chain(self.corners as u32..self.w.corners.len() as u32).collect();
            let crumbs = self.w.crumbs_at(&all);
            let size = 10.0 * self.w.spacing;
            if crumbs.iter().all(|&n| self.w.points(n).iter().any(|p| ends.iter().any(|&c| length(minus(*p, self.w.point(c))) < size))) {
                self.out(&crumbs);
            }
        }
        // Two fans can still have both ends of an edge in common.
        let still = ends.iter().flat_map(|&c| self.w.around(c)).any(|n| sides(self.w.triangles[n as usize]).into_iter().any(|(a, b)| { let (on, back) = self.w.uses_of(a, b); on > 1 || back > 1 }));
        if still {
            self.back(from);
            return Err(NOT.into());
        }
        Ok(())
    }

    /// The step nearest to a place that no corner has.
    pub fn free(&self, p: Vec3) -> Option<[u32; 3]> {
        let at = p.map(|v| (v * PARTS as f64 / self.w.spacing).round());
        if at.iter().any(|v| !(3.0..=(GRID * PARTS - 4) as f64).contains(v)) {
            return None;
        }
        let (at, by) = (at.map(|v| v as i64), |i: usize| [0, 1, -1, 2, -2][i % 5]);
        (0..125).map(|i| [at[0] + by(i), at[1] + by(i / 5), at[2] + by(i / 25)].map(|v| v as u32)).find(|p| !self.places.contains(p))
    }

    pub fn triangle(&mut self, t: [u32; 3]) {
        self.steps.push(Step::Triangle);
        self.w.add_triangle(t);
    }

    pub fn corner(&mut self, corner: Corner, at: [u32; 3]) -> u32 {
        self.places.insert(at);
        self.steps.push(Step::Corner(at));
        self.w.add_corner(corner)
    }
}

fn edges(rim: &[u32]) -> impl Iterator<Item = Edge> + '_ {
    (0..rim.len()).map(|i| (rim[i], rim[(i + 1) % rim.len()]))
}

impl Work {
    /// How many triangles go along this edge, and how many the other way.
    fn uses_of(&self, a: u32, b: u32) -> (usize, usize) {
        let all = || self.around(a).flat_map(|n| sides(self.triangles[n as usize]));
        (all().filter(|s| *s == (a, b)).count(), all().filter(|s| *s == (b, a)).count())
    }

    /// Whether something at these corners hangs together with only a few triangles.
    fn crumbs(&self, corners: &[u32]) -> bool {
        !self.crumbs_at(corners).is_empty()
    }

    /// The triangles of all such.
    fn crumbs_at(&self, corners: &[u32]) -> Vec<u32> {
        const FEW: usize = 50;
        let mut seen: HashSet<u32> = HashSet::new();
        let mut all = Vec::new();
        for start in corners.iter().flat_map(|&c| self.around(c)) {
            if !seen.insert(start) {
                continue;
            }
            let mut piece = vec![start];
            let mut at = 0;
            while let Some(&n) = piece.get(at)
                && piece.len() < FEW
            {
                at += 1;
                for c in self.triangles[n as usize] {
                    piece.extend(self.around(c).filter(|b| seen.insert(*b)));
                }
            }
            // One that ran into a larger one that was left before has neighbours outside of itself.
            let its: HashSet<u32> = piece.iter().copied().collect();
            if piece.len() < FEW && !piece.iter().flat_map(|&n| self.triangles[n as usize]).flat_map(|c| self.around(c)).any(|n| !its.contains(&n)) {
                all.extend(piece);
            }
        }
        all
    }

    /// Whether the mesh has an edge between these.
    fn joined(&self, a: u32, b: u32) -> bool {
        self.around(a).any(|n| self.triangles[n as usize].contains(&b))
    }

    /// The edges that start at a corner and have no triangle that goes along them, in the way a
    /// filling would go. Counted as in `finish::open_edges`.
    pub fn open_from(&self, c: u32) -> Vec<Edge> {
        let mut ends: Vec<(u32, i32)> = Vec::new();
        for n in self.around(c) {
            for (a, b) in sides(self.triangles[n as usize]) {
                let (other, one) = if b == c { (a, 1) } else if a == c { (b, -1) } else { continue };
                match ends.iter_mut().find(|e| e.0 == other) {
                    Some(e) => e.1 += one,
                    None => ends.push((other, one)),
                }
            }
        }
        ends.into_iter().flat_map(|(o, n)| (0..n.max(0)).map(move |_| (c, o))).collect()
    }

    /// The rims that go through these corners.
    pub fn rims_from(&self, corners: &[u32]) -> Vec<Vec<u32>> {
        let wanted: HashSet<u32> = corners.iter().copied().collect();
        let mut queue: Vec<u32> = wanted.iter().copied().collect();
        let mut seen = wanted.clone();
        let mut open = Vec::new();
        while let Some(c) = queue.pop() {
            for e in self.open_from(c) {
                if seen.insert(e.1) {
                    queue.push(e.1);
                }
                open.push(e);
            }
        }
        open.sort_unstable();
        let mut all = rims(&open);
        all.retain(|r| r.iter().any(|c| wanted.contains(c)));
        all
    }

    /// A rim with what is around it, and which corners of the mesh those are.
    fn place(&self, rim: &[u32]) -> (Place, Vec<u32>) {
        let p: Vec<Vec3> = rim.iter().map(|&c| self.point(c)).collect();
        let edge = (0..p.len()).map(|i| length(minus(p[i], p[(i + 1) % p.len()]))).sum::<f64>() / p.len() as f64;
        let size = p.iter().map(|q| length(minus(*q, p[0]))).fold(0.0, f64::max);
        let reach = (size / 2.0).max(6.0 * edge);
        let mut number: HashMap<u32, u32> = (0..).zip(rim).map(|(k, c)| (*c, k)).collect();
        let (mut numbers, mut around) = (rim.to_vec(), Vec::new());
        let mut far: HashMap<u32, f64> = rim.iter().map(|c| (*c, 0.0)).collect();
        let mut seen: HashSet<u32> = HashSet::new();
        let mut at = 0;
        // Ring by ring, as far as half the hole is wide.
        while at < numbers.len() && around.len() < AROUND {
            let c = numbers[at];
            at += 1;
            if far[&c] > reach {
                continue;
            }
            for n in self.around(c) {
                if !seen.insert(n) {
                    continue;
                }
                let t = self.triangles[n as usize];
                for o in t {
                    let there = far[&c] + length(minus(self.point(c), self.point(o)));
                    far.entry(o).and_modify(|f| *f = f.min(there)).or_insert(there);
                }
                around.push(t.map(|o| {
                    *number.entry(o).or_insert_with(|| {
                        numbers.push(o);
                        numbers.len() as u32 - 1
                    })
                }));
            }
        }
        let look = |c: &Corner| [c[2] & 0xff, c[2] >> 8 & 0xff, c[2] >> 16 & 0xff, c[3] & 0xff].map(|v| v as f32);
        let place = Place {
            points: numbers.iter().map(|&c| self.point(c)).collect(),
            looks: numbers.iter().map(|&c| look(&self.corners[c as usize])).collect(),
            rim: rim.len(),
            around,
        };
        (place, numbers)
    }

    /// Whether any of these triangles runs through others.
    fn hits(&self, new: &[u32]) -> bool {
        if new.is_empty() {
            return false;
        }
        let meets = |a: &Span, b: &Span| (0..3).all(|k| a[0][k] <= b[1][k] && b[0][k] <= a[1][k]);
        let its: Vec<(u32, Span)> = new.iter().map(|&n| (n, self.span(n))).collect();
        let all = its.iter().fold([[u32::MAX; 3], [0; 3]], |s: Span, (_, b)| [std::array::from_fn(|k| s[0][k].min(b[0][k])), std::array::from_fn(|k| s[1][k].max(b[1][k]))]);
        let near: Vec<(u32, Span)> = self.slots_in(all).into_iter().map(|n| (n, self.span(n))).filter(|(_, b)| meets(b, &all)).collect();
        if its.len() * near.len() > 1 << 20 {
            let its: HashSet<u32> = new.iter().copied().collect();
            return !self.crossed(&near.iter().map(|n| n.0).collect::<Vec<_>>(), |n| its.contains(&n)).is_empty();
        }
        its.iter().any(|(n, b)| near.iter().any(|(m, c)| m != n && meets(b, c) && crossing(self, *n, *m)))
    }

    /// These and all that have a corner with them, in order.
    fn with_ring(&self, slots: &[u32]) -> Vec<u32> {
        let mut all: Vec<u32> = slots.iter().flat_map(|&n| self.triangles[n as usize]).flat_map(|c| self.around(c)).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Repairs these problems as one edit: what is loose goes, what is bad is made anew, and
    /// holes are closed. Those that fail stay as they are. `go` is told the share that is done;
    /// when it says no, everything stays as it was.
    pub fn repair(&mut self, problems: &[Problem], follow: Follow, go: Go) -> Result<Mended, String> {
        let name = if let [one] = problems { one.what.repair() } else { "Repair" };
        let mut mended = Mended::default();
        let mut trial = Trial::new(self);
        let order = |w: What| match w {
            What::Loose => 0,
            What::Bad => 1,
            What::Hole => 2,
        };
        let mut all: Vec<&Problem> = problems.iter().collect();
        all.sort_by_key(|p| order(p.what));
        let count = all.len();
        for (k, p) in all.into_iter().enumerate() {
            if !go(k as f64 / count as f64) {
                trial.back(0);
                return Err(STOPPED.into());
            }
            let result = match p.what {
                What::Loose => {
                    trial.out(&p.slots);
                    Ok(())
                }
                What::Bad if p.slots.iter().all(|&n| trial.w.gone[n as usize]) => Ok(()),
                What::Bad if p.why == "crowded" && trial.part(&p.slots).is_ok() => Ok(()),
                What::Bad => trial.renew_spot(&p.slots, follow),
                What::Hole => trial.close_hole(&p.rim, follow),
            };
            match result {
                Ok(()) => mended.done += 1,
                Err(e) => mended.failed.push((p.id, e)),
            }
        }
        if trial.w.live == 0 {
            trial.back(0);
            return Err("nothing of the mesh would be left".into());
        }
        // Also when it was stopped during the last one.
        if !go(1.0) {
            trial.back(0);
            return Err(STOPPED.into());
        }
        trial.keep(name)?;
        Ok(mended)
    }

    /// Closes the hole with this rim the way that is asked for.
    pub fn fill_hole(&mut self, rim: &[u32], follow: Follow) -> Result<(), String> {
        let mut trial = Trial::new(self);
        if trial.close(rim, follow, false).is_err() {
            // Maybe with less of the uneven surface around it.
            trial.close_well(rim, follow)?;
        }
        trial.keep("Fill hole")
    }

    /// Lays a bridge `wide` mm wide over the hole between the two corners of its rim.
    pub fn bridge(&mut self, rim: &[u32], ends: [usize; 2], wide: f64) -> Result<(), String> {
        let (place, numbers) = self.place(rim);
        let patch = fill::bridge(&place, ends, wide, &|a, b| self.joined(numbers[a as usize], numbers[b as usize]))?;
        let mut trial = Trial::new(self);
        if let Err(e) = trial.fit(&numbers, &patch, false) {
            trial.back(0);
            return Err(e);
        }
        trial.keep("Bridge")
    }

    /// Takes what is chosen away and lets the surface around it go on there. Each connected
    /// part for itself; tells how many were done. `go` as with repairing.
    pub fn erase(&mut self, follow: Follow, go: Go) -> Result<Mended, String> {
        let chosen = self.all_chosen();
        if chosen.is_empty() {
            return Err("nothing of the mesh is chosen".into());
        }
        let parts = self.parted(&chosen);
        let mut mended = Mended::default();
        let mut left = Vec::new();
        let mut trial = Trial::new(self);
        let count = parts.len();
        for (number, part) in (0..).zip(parts) {
            if !go(number as f64 / count as f64) {
                trial.back(0);
                return Err(STOPPED.into());
            }
            let from = trial.steps.len();
            // All of it can have gone with the one next to it.
            if part.iter().all(|&n| trial.w.gone[n as usize]) {
                mended.done += 1;
                continue;
            }
            let whole = part.clone();
            let part = trial.w.tidied(part);
            let result = match trial.take_out(&part) {
                (_, true) => Err("what is chosen reaches the edge of the mesh, where there is nothing to go by".to_string()),
                (rims, _) if rims.is_empty() => Err("nothing around it is left to go by".to_string()),
                (rims, _) => rims.iter().try_for_each(|r| trial.close_well(r, follow).map(|_| ())),
            };
            match result {
                Ok(()) => mended.done += 1,
                Err(e) => {
                    trial.back(from);
                    mended.failed.push((number, e));
                    left.extend(whole);
                }
            }
        }
        if mended.done == 0 {
            trial.back(0);
            return Err(mended.failed.swap_remove(0).1);
        }
        if !go(1.0) {
            trial.back(0);
            return Err(STOPPED.into());
        }
        trial.keep("Erase and fill")?;
        // What could not be closed stays chosen, to see where it is.
        left.retain(|&n| !self.gone[n as usize]);
        if !left.is_empty() {
            self.take(&left, How::Replace);
        }
        Ok(mended)
    }

    /// Divides triangles into those that hang together by their edges.
    fn parted(&self, slots: &[u32]) -> Vec<Vec<u32>> {
        let mut left: HashSet<u32> = slots.iter().copied().collect();
        let mut parts = Vec::new();
        for &n in slots {
            if left.remove(&n) {
                let mut part = vec![n];
                let mut at = 0;
                while let Some(&m) = part.get(at) {
                    at += 1;
                    part.extend(self.beside(m).filter(|b| left.remove(b)));
                }
                parts.push(part);
            }
        }
        parts
    }

    /// The same area with a smoother edge, and with the islands in it that were not chosen. In
    /// order.
    fn tidied(&self, part: Vec<u32>) -> Vec<u32> {
        let mut all: HashSet<u32> = part.iter().copied().collect();
        // What would stick out into the hole with two of its edges.
        let mut look: Vec<u32> = part.clone();
        for _ in 0..8 {
            let mut more: Vec<u32> = look.iter().flat_map(|&n| self.beside(n)).filter(|b| !all.contains(b) && self.beside(*b).filter(|o| all.contains(o)).count() >= 2).collect();
            more.sort_unstable();
            more.dedup();
            if more.is_empty() {
                break;
            }
            all.extend(&more);
            look = more;
        }
        // Islands: what is around it and hangs together, when it is less than the area itself.
        let most = all.len();
        let mut beyond: Vec<u32> = all.iter().flat_map(|&n| self.beside(n)).filter(|b| !all.contains(b)).collect();
        beyond.sort_unstable();
        beyond.dedup();
        let mut seen: HashSet<u32> = HashSet::new();
        let mut islands: Vec<Vec<u32>> = Vec::new();
        for start in beyond {
            if !seen.insert(start) {
                continue;
            }
            let mut piece = vec![start];
            let mut at = 0;
            while let Some(&n) = piece.get(at)
                && piece.len() <= most
            {
                at += 1;
                piece.extend(self.beside(n).filter(|b| !all.contains(b) && seen.insert(*b)));
            }
            // One that runs into another that was given up as too large is no island either.
            let its: HashSet<u32> = piece.iter().copied().collect();
            let whole = at == piece.len() && !piece.iter().any(|&n| self.beside(n).any(|b| !all.contains(&b) && !its.contains(&b)));
            if whole {
                islands.push(piece);
            }
        }
        islands.into_iter().for_each(|i| all.extend(i));
        let mut all: Vec<u32> = all.into_iter().collect();
        all.sort_unstable();
        all
    }
}
