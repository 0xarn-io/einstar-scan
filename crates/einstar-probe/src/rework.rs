//! Tools that work a part of the mesh anew: what is chosen, or all of it when nothing is. Each
//! takes a copy of that part, works on the copy, and puts it back as one edit. Where the part
//! meets the rest of the mesh its corners are held, so that the two always fit.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use crate::brush::{self, Does};
use crate::calibration::Vec3;
use crate::edit::{How, Work, NONE, SCALE};
use crate::even;
use crate::fill::Follow;
use crate::flat;
use crate::fewer::{fewer_held, Fewer, Shape};
use crate::finish::{length, minus};
use crate::history::Change;
use crate::hollow;
use crate::mend::Go;
use crate::mesh::folded;
use crate::net::{Net, FLAT};
use crate::planes::cross;
use crate::problems::Faces;
use crate::refine::STOPPED;
use crate::sharpen;
use crate::volume::{steps, Corner, GRID, PARTS};

/// Most triangles a part may come to.
const MOST: usize = 12_000_000;
/// No side is made shorter than so many of the steps corners are kept in.
const LEAST: f64 = 8.0;

/// A copy of the part that is worked on.
pub struct Piece {
    slots: Vec<u32>,
    /// Which corner of the mesh each of its corners is.
    numbers: Vec<u32>,
    /// Corners that the rest of the mesh uses too.
    pub held: Vec<bool>,
    pub shape: Shape,
    /// Nothing was chosen, so it is all of the mesh.
    whole: bool,
}

impl Piece {
    /// How long a side is in the middle.
    fn side(&self) -> f64 {
        let all: f64 = self.shape.triangles.par_iter().map(|t| {
            let p = t.map(|i| self.shape.points[i as usize]);
            (0..3).map(|k| length(minus(p[k], p[(k + 1) % 3]))).sum::<f64>() / 3.0
        }).sum();
        all / self.slots.len().max(1) as f64
    }
}

/// What came of a wall.
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Wall {
    /// Pairs of triangles that run through each other all the same.
    pub crossing: usize,
    /// How thick it is where it is thinnest, in mm, and how much of it is thinner than asked
    /// for, of a hundred.
    pub thinnest: f64,
    pub thinner: f64,
}

/// How many triangles the part had and has.
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Reworked {
    pub before: usize,
    pub after: usize,
}

fn angle(p: [Vec3; 3], k: usize) -> f64 {
    let (a, b) = (minus(p[(k + 1) % 3], p[k]), minus(p[(k + 2) % 3], p[k]));
    length(cross(a, b)).atan2(a.iter().zip(b).map(|(a, b)| a * b).sum())
}

/// What a triangle adds to the way the surface faces at its corner `k`: by the angle there, so
/// that it does not matter how a face is divided.
fn way_at(p: [Vec3; 3], k: usize) -> Vec3 {
    let n = cross(minus(p[1], p[0]), minus(p[2], p[0]));
    let by = angle(p, k) / length(n).max(1e-12);
    n.map(|v| v * by)
}

fn packed([x, y, z]: [u32; 3], look: [f32; 4], way: Vec3) -> Corner {
    let [r, g, b, seen] = look.map(|v| v.round().clamp(0.0, 255.0) as u32);
    let l = length(way).max(1e-12);
    [x & 0xffff | y << 16, z & 0xffff | folded(way.map(|v| (v / l) as f32)) << 16, r | g << 8 | b << 16, seen | x >> 16 << 8 | y >> 16 << 16 | z >> 16 << 24]
}

fn look(c: &Corner) -> [f32; 4] {
    [c[2] & 0xff, c[2] >> 8 & 0xff, c[2] >> 16 & 0xff, c[3] & 0xff].map(|v| v as f32)
}

/// Takes a free place at or next to this one: programs take two corners in one place for one.
fn free(taken: &mut HashSet<[u32; 3]>, at: [u32; 3]) -> Option<[u32; 3]> {
    let most = (GRID * PARTS - 1) as i64;
    let to = |v: u32, by: i64| (i64::from(v) + by).clamp(0, most) as u32;
    // Further away only where many corners come together.
    [5u32, 17].into_iter().flat_map(|wide| {
        let by = move |i: u32| { let i = i64::from(i % wide); if i % 2 == 1 { (i + 1) / 2 } else { -i / 2 } };
        (0..wide.pow(3)).map(move |i| [by(i), by(i / wide), by(i / wide / wide)])
    }).map(|by| [0, 1, 2].map(|k| to(at[k], by[k]))).find(|p| taken.insert(*p))
}

fn span(points: &[Vec3]) -> [Vec3; 2] {
    points.iter().fold([[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]], |r, p| [std::array::from_fn(|k| r[0][k].min(p[k])), std::array::from_fn(|k| r[1][k].max(p[k]))])
}

impl Work {
    /// The size of the steps corners are kept in, in mm.
    fn step(&self) -> f64 {
        self.spacing / PARTS as f64
    }

    fn whole_steps(&self, p: Vec3) -> [u32; 3] {
        p.map(|v| (v / self.step()).round().clamp(0.0, (GRID * PARTS - 1) as f64) as u32)
    }

    /// A copy of what is chosen, or of the whole mesh.
    pub fn piece(&self) -> Piece {
        self.piece_of(self.count == 0)
    }

    fn piece_of(&self, whole: bool) -> Piece {
        self.piece_from(if whole { self.slots().collect() } else { self.all_chosen() }, whole)
    }

    fn piece_from(&self, slots: Vec<u32>, whole: bool) -> Piece {
        let mut local = vec![NONE; self.corners.len()];
        let (mut numbers, mut uses) = (Vec::new(), Vec::new());
        let triangles = slots.iter().map(|&n| self.triangles[n as usize].map(|c| {
            let l = &mut local[c as usize];
            if *l == NONE {
                *l = numbers.len() as u32;
                numbers.push(c);
                uses.push(0);
            }
            uses[*l as usize] += 1;
            *l
        })).collect();
        let held = numbers.par_iter().zip(&uses).map(|(&c, &uses)| !whole && self.around(c).count() != uses).collect();
        let shape = Shape { points: numbers.iter().map(|&c| self.point(c)).collect(), looks: numbers.iter().map(|&c| look(&self.corners[c as usize])).collect(), triangles };
        Piece { slots, numbers, held, shape, whole }
    }

    /// Edges of a part that triangles of the rest of the mesh have too.
    fn shared(&self, piece: &Piece) -> HashSet<(u32, u32)> {
        let mut count: HashMap<(u32, u32), usize> = HashMap::new();
        for t in &piece.shape.triangles {
            for (a, b) in (0..3).map(|k| (t[k], t[(k + 1) % 3])).filter(|e| piece.held[e.0 as usize] && piece.held[e.1 as usize]) {
                *count.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        count.retain(|e, its| {
            let [a, b] = [e.0, e.1].map(|c| piece.numbers[c as usize]);
            self.around(a).filter(|&n| self.triangles[n as usize].contains(&b)).count() > *its
        });
        count.into_keys().collect()
    }

    /// Where the corners in use are, without those in `but`.
    fn places(&self, but: &[u32]) -> HashSet<[u32; 3]> {
        let mut leave = vec![true; self.corners.len()];
        for n in self.slots().collect::<Vec<_>>() {
            self.triangles[n as usize].iter().for_each(|&c| leave[c as usize] = false);
        }
        but.iter().for_each(|&c| leave[c as usize] = true);
        self.corners.iter().zip(leave).filter(|c| !c.1).map(|c| steps(c.0)).collect()
    }

    /// Puts the corners of a part at other places, and lets the surface there face as it does now.
    /// What was chosen stays chosen.
    fn put_at(&mut self, piece: &Piece, points: &[Vec3], name: &str) -> Result<Reworked, String> {
        let most = (GRID * PARTS - 1) as f64 * self.step();
        if points.iter().flatten().any(|v| !(0.0..=most).contains(v)) {
            return Err("that would reach out of the room a scan has".into());
        }
        let going: Vec<(u32, [u32; 3])> = (0..points.len())
            .map(|i| (piece.numbers[i], self.whole_steps(points[i])))
            .filter(|(c, to)| steps(&self.corners[*c as usize]) != *to)
            .collect();
        let mut taken = self.places(&going.iter().map(|g| g.0).collect::<Vec<_>>());
        let mut at: HashMap<u32, [u32; 3]> = HashMap::with_capacity(going.len());
        for (c, to) in going {
            let Some(to) = free(&mut taken, to) else { return Err("there is no room for the corners there".into()) };
            at.insert(c, to);
        }
        let step = self.step();
        let point = |c: u32| at.get(&c).map_or_else(|| self.point(c), |to| to.map(|v| f64::from(v) * step));
        let mut turned: Vec<u32> = at.keys().flat_map(|&c| self.around(c)).flat_map(|n| self.triangles[n as usize]).collect();
        turned.par_sort_unstable();
        turned.dedup();
        let moved: Vec<(u32, Corner)> = turned
            .into_par_iter()
            .map(|c| {
                let way = self.around(c).fold([0.0; 3], |sum: Vec3, n| {
                    let t = self.triangles[n as usize];
                    let Some(k) = t.iter().position(|&o| o == c) else { return sum };
                    let more = way_at(t.map(point), k);
                    std::array::from_fn(|i| sum[i] + more[i])
                });
                let old = &self.corners[c as usize];
                (c, packed(at.get(&c).copied().unwrap_or_else(|| steps(old)), look(old), way))
            })
            .collect();
        if at.is_empty() {
            return Err("nothing there would change".into());
        }
        self.edit(Change { name: name.into(), moved, ..Change::default() })?;
        if !piece.whole {
            self.take(&piece.slots, How::Replace);
        }
        Ok(Reworked { before: piece.slots.len(), after: piece.slots.len() })
    }

    /// Puts another surface in the place of a part. `from` says for each of its corners which
    /// one of the part it is, unmoved, or NONE for a new one. What comes is chosen if the part was.
    fn put_in(&mut self, piece: &Piece, shape: &Shape, from: &[u32], name: &str) -> Result<Reworked, String> {
        if shape.triangles.is_empty() {
            return Err("nothing would be left there".into());
        }
        let most = (GRID * PARTS - 1) as f64 * self.step();
        if shape.points.iter().flatten().any(|v| !(0.0..=most).contains(v)) {
            return Err("that would reach out of the room a scan has".into());
        }
        let mut stays = vec![false; piece.numbers.len()];
        from.iter().filter(|&&f| f != NONE).for_each(|&f| stays[f as usize] = true);
        let leaving: Vec<u32> = piece.numbers.iter().zip(&stays).filter(|s| !s.1).map(|s| *s.0).collect();
        let mut taken = self.places(&leaving);
        let mut ways = vec![[0.0; 3]; shape.points.len()];
        for t in &shape.triangles {
            let p = t.map(|i| shape.points[i as usize]);
            for (k, &c) in t.iter().enumerate().filter(|c| from[*c.1 as usize] == NONE) {
                let more = way_at(p, k);
                (0..3).for_each(|i| ways[c as usize][i] += more[i]);
            }
        }
        let first = self.corners.len() as u32;
        let (mut corners, mut number) = (Vec::new(), Vec::with_capacity(from.len()));
        for (i, &f) in from.iter().enumerate() {
            if f != NONE {
                number.push(piece.numbers[f as usize]);
                continue;
            }
            let Some(at) = free(&mut taken, self.whole_steps(shape.points[i])) else { return Err("there is no room for the corners there".into()) };
            number.push(first + corners.len() as u32);
            corners.push(packed(at, shape.looks[i], ways[i]));
        }
        let triangles: Vec<[u32; 3]> = shape.triangles.iter().map(|t| t.map(|c| number[c as usize])).collect();
        let (slot, count) = (self.triangles.len() as u32, triangles.len() as u32);
        self.edit(Change { name: name.into(), gone: piece.slots.clone(), corners, triangles, moved: Vec::new() })?;
        if !piece.whole {
            self.take(&(slot..slot + count).collect::<Vec<_>>(), How::Replace);
        }
        Ok(Reworked { before: piece.slots.len(), after: shape.triangles.len() })
    }

    /// Puts more surface on a part: corners and triangles between them and those of the part,
    /// whose numbers come first. `over` turns all of it round, the part as well.
    fn put_on(&mut self, piece: &Piece, more: Shape, over: bool, name: &str) -> Result<Reworked, String> {
        let old = piece.numbers.len();
        let mut taken = self.places(&[]);
        let point = |c: u32| if (c as usize) < old { piece.shape.points[c as usize] } else { more.points[c as usize - old] };
        let mut ways = vec![[0.0; 3]; more.points.len()];
        for t in &more.triangles {
            let p = t.map(point);
            for (k, &c) in t.iter().enumerate().filter(|c| *c.1 as usize >= old) {
                let way = way_at(p, k);
                (0..3).for_each(|i| ways[c as usize - old][i] += if over { -way[i] } else { way[i] });
            }
        }
        let first = self.corners.len() as u32;
        let mut corners = Vec::with_capacity(more.points.len());
        for ((p, look), way) in more.points.iter().zip(&more.looks).zip(ways) {
            if p.iter().any(|v| *v < 0.0 || *v > ((GRID * PARTS - 1) as f64) * self.step()) {
                return Err("that would reach out of the room a scan has".into());
            }
            let Some(at) = free(&mut taken, self.whole_steps(*p)) else { return Err("there is no room for the new surface".into()) };
            corners.push(packed(at, *look, way));
        }
        let number = |c: u32| if (c as usize) < old { piece.numbers[c as usize] } else { first + c - old as u32 };
        let round = |[a, b, c]: [u32; 3]| if over { [a, c, b] } else { [a, b, c] };
        let (mut gone, mut triangles, mut moved) = (Vec::new(), Vec::new(), Vec::new());
        if over {
            gone.clone_from(&piece.slots);
            triangles.extend(piece.shape.triangles.iter().map(|t| round(t.map(number))));
            moved.extend(piece.numbers.iter().zip(&piece.held).filter(|h| !h.1).map(|(&c, _)| {
                let old = &self.corners[c as usize];
                (c, packed(steps(old), look(old), crate::mesh::direction(old).map(|v| -f64::from(v))))
            }));
        }
        triangles.extend(more.triangles.iter().map(|t| round(t.map(number))));
        let after = triangles.len() + if over { 0 } else { piece.slots.len() };
        let from = self.triangles.len() as u32;
        let its = triangles.len() as u32;
        self.edit(Change { name: name.into(), gone, corners, triangles, moved })?;
        if !piece.whole {
            let mut all: Vec<u32> = if over { Vec::new() } else { piece.slots.clone() };
            all.extend(from..from + its);
            self.take(&all, How::Replace);
        }
        Ok(Reworked { before: piece.slots.len(), after })
    }

    /// Lets the surface face the other way.
    pub fn turned_over(&mut self) -> Result<Reworked, String> {
        let piece = self.piece();
        self.put_on(&piece, Shape::default(), true, "Turn over")
    }

    /// Makes a wall `mm` thick of an open surface. It goes behind the surface, which stays as it
    /// was measured, or in front of it when `mm` is less than nothing. In bends that are narrower
    /// than the wall it is as thick as there is room.
    pub fn thickened(&mut self, mm: f64, go: Go) -> Result<(Reworked, Wall), String> {
        let piece = self.piece();
        if piece.held.contains(&true) {
            return Err("choose whole pieces, or nothing for all of the mesh".into());
        }
        if !go(0.1) {
            return Err(STOPPED.into());
        }
        let (mut more, feet) = hollow::second_side(&piece.shape, mm);
        let (thinnest, thinner) = self.with_room(&piece, &mut more, &feet, mm.abs(), go)?;
        let from = if mm < 0.0 { self.triangles.len() + piece.slots.len() } else { self.triangles.len() } as u32;
        let done = self.put_on(&piece, more, mm < 0.0, "Thicken")?;
        let crossing = self.crossed(&self.slots().collect::<Vec<_>>(), |n| n >= from).len();
        Ok((done, Wall { crossing, thinnest, thinner }))
    }

    /// Lets a second side end nearer to the first one where it would run through itself or through
    /// that. Returns how thick the wall is then where it is thinnest, and how much of it is
    /// thinner, of a hundred.
    fn with_room(&self, piece: &Piece, more: &mut Shape, feet: &[Vec3], mm: f64, go: Go) -> Result<(f64, f64), String> {
        const ROUNDS: usize = 14;
        const LESS: f64 = 0.7;
        let (old, first) = (piece.shape.points.len() as u32, piece.shape.triangles.len() as u32);
        let most = (GRID * PARTS - 1) as f64 * self.step();
        if more.points.iter().flatten().any(|v| !(0.0..=most).contains(v)) {
            return Err("that would reach out of the room a scan has".into());
        }
        let triangles: Vec<[u32; 3]> = piece.shape.triangles.iter().chain(&more.triangles).copied().collect();
        let at = |p: &Vec3| packed(self.whole_steps(*p), [0.0; 4], [0.0, 0.0, 1.0]);
        let mut corners: Vec<Corner> = piece.shape.points.iter().chain(&more.points).map(at).collect();
        let slots: Vec<u32> = (0..triangles.len() as u32).collect();
        let far = more.points.clone();
        let least = (3.0 * self.step() / mm).min(1.0);
        let mut share = vec![1.0f64; far.len()];
        let mut asked: Vec<bool> = slots.iter().map(|&n| n >= first).collect();
        for round in 0..ROUNDS {
            if !go(0.1 + 0.8 * round as f64 / ROUNDS as f64) {
                return Err(STOPPED.into());
            }
            let pairs = Faces { corners: &corners, triangles: &triangles }.crossed(&slots, |n| asked[n as usize]);
            let mut hit: Vec<u32> = pairs.iter().flat_map(|p| [p.0, p.1]).filter(|&n| n >= first).flat_map(|n| triangles[n as usize]).filter(|&c| c >= old).collect();
            hit.par_sort_unstable();
            hit.dedup();
            hit.retain(|&c| share[(c - old) as usize] > least);
            if hit.is_empty() {
                break;
            }
            let mut moved = vec![false; corners.len()];
            for c in hit {
                let i = (c - old) as usize;
                share[i] = (share[i] * LESS).max(least);
                more.points[i] = std::array::from_fn(|k| feet[i][k] + (far[i][k] - feet[i][k]) * share[i]);
                (corners[c as usize], moved[c as usize]) = (at(&more.points[i]), true);
            }
            asked = triangles.par_iter().map(|t| t.iter().any(|&c| moved[c as usize])).collect();
        }
        let thinner = share.iter().filter(|s| **s < 0.95).count() as f64 * 100.0 / share.len().max(1) as f64;
        Ok((share.iter().copied().fold(1.0, f64::min) * mm, thinner))
    }

    /// Leaves a wall `mm` thick of a closed body: everything further in goes.
    /// Makes the whole mesh larger or smaller, by these factors along the three directions of
    /// the levelled scan. The middle of its foot stays where it is. Returns how large it is then.
    pub fn scaled(&mut self, by: [f64; 3], go: Go) -> Result<(Reworked, Vec3), String> {
        let piece = self.piece_of(true);
        if !go(0.1) {
            return Err(STOPPED.into());
        }
        let back = self.level.inverse();
        let places: Vec<Vec3> = piece.shape.points.iter().map(|p| self.level.apply(*p)).collect();
        let [low, high] = span(&places);
        let foot = [(low[0] + high[0]) / 2.0, (low[1] + high[1]) / 2.0, low[2]];
        let points: Vec<Vec3> = places.iter().map(|p| back.apply(std::array::from_fn(|k| foot[k] + (p[k] - foot[k]) * by[k]))).collect();
        let chosen = self.all_chosen();
        let done = self.put_at(&piece, &points, SCALE)?;
        self.take(&chosen, How::Replace);
        Ok((done, std::array::from_fn(|k| (high[k] - low[k]) * by[k])))
    }

    /// How large the whole mesh is along the three directions of the levelled scan.
    pub fn size(&self) -> Vec3 {
        let [low, high] = span(&self.piece_of(true).shape.points.iter().map(|p| self.level.apply(*p)).collect::<Vec<_>>());
        std::array::from_fn(|k| high[k] - low[k])
    }

    pub fn hollowed(&mut self, mm: f64, go: Go) -> Result<Reworked, String> {
        let piece = self.piece_of(true);
        let mut inner = hollow::inside(&piece.shape, mm, self.spacing, go)?;
        // Not one triangle is between both.
        let old = piece.numbers.len() as u32;
        inner.triangles.iter_mut().for_each(|t| *t = t.map(|c| c + old));
        // What is chosen has nothing to do with it, and stays chosen.
        let chosen = self.all_chosen();
        let done = self.put_on(&piece, inner, false, "Hollow")?;
        self.take(&chosen, How::Replace);
        Ok(done)
    }

    /// Evens out what goes up and down within about `mm`. With `edges` sharp edges stay sharp.
    pub fn smoothed(&mut self, mm: f64, edges: bool, go: Go) -> Result<Reworked, String> {
        let piece = self.piece();
        let mut points = piece.shape.points.clone();
        if edges {
            even::between_edges(&mut points, &piece.shape.triangles, &piece.held, mm, go)?;
        } else {
            even::all_over(&mut points, &piece.shape.triangles, &piece.held, mm, go)?;
        }
        even::unfolded(&mut points, &piece.shape.points, &piece.shape.triangles);
        self.put_at(&piece, &points, "Smooth")
    }

    /// What a brush does along the lines of one stroke, in the levelled space, with this radius; `strength` is from
    /// 0 to 1. What is chosen has nothing to do with it, and stays chosen.
    pub fn brushed(&mut self, lines: &[Vec<Vec3>], radius: f64, does: Does, strength: f64, go: Go) -> Result<Reworked, String> {
        let mut slots: Vec<u32> = lines.iter().flat_map(|l| self.near(l, radius, false)).collect();
        slots.par_sort_unstable();
        slots.dedup();
        if slots.is_empty() {
            return Err("there is nothing of the mesh under the brush".into());
        }
        let chosen = self.all_chosen();
        let mut piece = self.piece_from(slots, false);
        // So that it is not chosen afterwards.
        piece.whole = true;
        let back = self.level.inverse();
        let lines: Vec<Vec<Vec3>> = lines.iter().map(|l| l.iter().map(|p| back.apply(*p)).collect()).collect();
        let (old, triangles) = (&piece.shape.points, &piece.shape.triangles);
        let mut points = old.clone();
        if does == Does::Flatten {
            brush::flatten(&mut points, triangles, &piece.held, &lines, radius, strength, go)?;
        } else {
            if does == Does::Smooth {
                even::all_over(&mut points, triangles, &piece.held, radius, go)?;
            } else if let Does::Push(mm) = does {
                points.iter_mut().zip(brush::ways(old, triangles, 8)).for_each(|(p, way)| *p = std::array::from_fn(|k| p[k] + mm * way[k]));
            }
            let share = brush::share(old, &lines, radius, go)?;
            for (i, p) in points.iter_mut().enumerate() {
                let by = if piece.held[i] { 0.0 } else { strength * share[i] };
                *p = std::array::from_fn(|k| old[i][k] + (p[k] - old[i][k]) * by);
            }
        }
        let name = match does {
            Does::Smooth => "Smoothing brush",
            Does::Flatten => "Flattening brush",
            Does::Push(_) => "Pushing brush",
        };
        let done = self.put_at(&piece, &points, name)?;
        self.take(&chosen, How::Replace);
        Ok(done)
    }

    /// Moves the surface out by so many mm, or in when it is less than nothing, everywhere as far.
    /// Where the part ends, a slope leads to the rest. Also returns how many pairs of triangles
    /// run through each other then.
    pub fn pushed(&mut self, mm: f64, go: Go) -> Result<(Reworked, usize), String> {
        let piece = self.piece();
        if !go(0.1) {
            return Err(STOPPED.into());
        }
        let mut points = hollow::further(&piece.shape, -mm);
        points.iter_mut().zip(&piece.shape.points).zip(&piece.held).filter(|p| *p.1).for_each(|((p, old), _)| *p = *old);
        let name = if mm < 0.0 { "Push in" } else { "Push out" };
        // In a narrow bend corners come together, and only one of them stays.
        let (mut triangles, free) = (piece.shape.triangles.clone(), piece.held.iter().map(|h| !h).collect::<Vec<_>>());
        hollow::together(&points, &mut triangles, &free, (0.05 * mm.abs()).min(0.1).max(self.step()));
        if triangles.len() == piece.slots.len() {
            let done = self.put_at(&piece, &points, name)?;
            return Ok((done, self.crossed(&piece.slots, |_| true).len()));
        }
        let (mut shape, mut from, mut number) = (Shape::default(), Vec::new(), vec![NONE; points.len()]);
        shape.triangles = triangles.into_iter().map(|t| t.map(|c| {
            let n = &mut number[c as usize];
            if *n == NONE {
                *n = from.len() as u32;
                shape.points.push(points[c as usize]);
                shape.looks.push(piece.shape.looks[c as usize]);
                from.push(if piece.held[c as usize] { c } else { NONE });
            }
            *n
        })).collect();
        let first = self.triangles.len() as u32;
        let done = self.put_in(&piece, &shape, &from, name)?;
        let new: Vec<u32> = (first..self.triangles.len() as u32).collect();
        Ok((done, self.crossed(&new, |_| true).len()))
    }

    /// Makes a rounded edge sharp again: what is on both sides of the chosen strip goes on over
    /// it until it meets.
    pub fn sharpened(&mut self, go: Go) -> Result<Reworked, String> {
        let piece = self.piece();
        if !piece.held.contains(&true) {
            return Err("choose a strip along the rounded edge first, up to where the surfaces beside it begin".into());
        }
        if !go(0.1) {
            return Err(STOPPED.into());
        }
        let sides: Vec<Option<sharpen::Side>> = piece.numbers.par_iter().zip(&piece.held).map(|(&c, &held)| held.then(|| self.beyond(c)).flatten()).collect();
        if !go(0.7) {
            return Err(STOPPED.into());
        }
        let points = sharpen::sharpened(&piece.shape.points, &piece.shape.triangles, &piece.held, &sides);
        self.put_at(&piece, &points, "Sharpen edges")
    }

    /// Where the surface beside what is chosen is near this corner, and the way it faces.
    fn beyond(&self, c: u32) -> Option<sharpen::Side> {
        let free = |n: &u32| !self.chosen[*n as usize];
        let mut near: Vec<u32> = self.around(c).filter(free).collect();
        let mut ring = near.clone();
        for _ in 0..4 {
            let mut next: Vec<u32> = ring.iter().flat_map(|&n| self.beside(n)).filter(free).filter(|n| !near.contains(n)).collect();
            next.sort_unstable();
            next.dedup();
            near.extend(&next);
            ring = next;
        }
        let (mut way, mut middle, mut all) = ([0.0; 3], [0.0; 3], 0.0);
        for n in near {
            let [a, b, c] = self.points(n);
            let more = cross(minus(b, a), minus(c, a));
            let size = length(more);
            for k in 0..3 {
                way[k] += more[k];
                middle[k] += size * (a[k] + b[k] + c[k]) / 3.0;
            }
            all += size;
        }
        let l = length(way);
        (l > 1e-9).then(|| (middle.map(|v| v / all), way.map(|v| v / l)))
    }

    /// Makes a place flat, up to the edge of what is chosen.
    pub fn flattened(&mut self) -> Result<Reworked, String> {
        if self.count == 0 {
            return Err("choose the place that should be flat first".into());
        }
        let piece = self.piece();
        let mut points = piece.shape.points.clone();
        flat::flatten(&mut points, &piece.shape.triangles)?;
        self.put_at(&piece, &points, "Flatten")
    }

    /// Takes corners back that stick out like needles, by more than `mm` or than is usual
    /// there. Also returns how many needles there were.
    pub fn despiked(&mut self, mm: Option<f64>, go: Go) -> Result<(Reworked, usize), String> {
        let piece = self.piece();
        let mut points = piece.shape.points.clone();
        if !go(0.0) {
            return Err(STOPPED.into());
        }
        let count = flat::despike(&mut points, &piece.shape.triangles, &piece.held, mm, 3.0 * self.step());
        if !go(0.9) {
            return Err(STOPPED.into());
        }
        if count == 0 {
            return Ok((Reworked { before: piece.slots.len(), after: piece.slots.len() }, 0));
        }
        let kept = self.several();
        match self.without(&piece, &points, go) {
            Ok(done) => self.as_one(kept, "Remove spikes").map(|()| (done, count)),
            Err(e) => self.not_done(kept).and(Err(e)),
        }
    }

    /// Takes needles back to `points`, and makes the surface anew where triangles lie on each
    /// other then. These are several edits.
    fn without(&mut self, piece: &Piece, points: &[Vec3], go: Go) -> Result<Reworked, String> {
        let moved: Vec<u32> = piece.numbers.iter().zip(points).filter(|(c, p)| steps(&self.corners[**c as usize]) != self.whole_steps(**p)).map(|m| *m.0).collect();
        let mut done = self.put_at(piece, points, "Remove spikes")?;
        let mut near: Vec<u32> = moved.iter().flat_map(|&c| self.around(c)).collect();
        near.sort_unstable();
        near.dedup();
        let bad = |w: &Self, slots: &[u32]| -> Vec<(u32, &'static str)> { slots.iter().filter(|&&n| !w.gone[n as usize]).filter_map(|&n| w.misshapen(n).map(|why| (n, why))).collect() };
        let wrong = bad(self, &near);
        if wrong.is_empty() {
            return Ok(done);
        }
        let (count, first, holds) = (wrong.len(), self.triangles.len() as u32, self.holds());
        let spots = self.spots(wrong, &[]);
        match self.repair(&spots, Follow::Curve, &mut |share| go(0.3 + 0.6 * share)) {
            Err(e) if e == STOPPED => return Err(e),
            Err(_) => return Ok(done),
            Ok(_) => {}
        }
        let new: Vec<u32> = (first..self.triangles.len() as u32).collect();
        near.extend(&new);
        if bad(self, &near).len() >= count {
            self.go_to(holds)?;
        }
        let its: Vec<u32> = piece.slots.iter().chain(&new).copied().filter(|&n| self.gone.get(n as usize) == Some(&false)).collect();
        done.after = its.len();
        self.take(if piece.whole { &[] } else { &its }, How::Replace);
        Ok(done)
    }

    /// Makes all triangles about the same size, with sides of about `mm`, or of the length
    /// they have now in the middle. Also returns that length.
    pub fn evened(&mut self, mm: Option<f64>, go: Go) -> Result<(Reworked, f64), String> {
        let piece = self.piece();
        let step = self.step();
        let least = LEAST * step;
        let mm = mm.unwrap_or(piece.side().max(least));
        if mm < least {
            return Err(format!("sides shorter than {least:.2} mm cannot be kept in this mesh"));
        }
        let mut net = Net::new(piece.shape.clone(), &piece.held, self.shared(&piece));
        net.even(mm, step, MOST, go)?;
        let (shape, from) = net.left();
        Ok((self.put_in(&piece, &shape, &from, "Even triangles")?, mm))
    }

    /// Makes do with fewer triangles.
    pub fn fewer(&mut self, how: Fewer, go: Go) -> Result<Reworked, String> {
        let piece = self.piece();
        let step = self.step();
        let (shape, from) = fewer_held(piece.shape.clone(), &piece.held, how, step, &mut |share| if go(share) { Ok(()) } else { Err(STOPPED.into()) })?;
        if shape.triangles.len() >= piece.slots.len() {
            return Err("there are as few triangles there as there can be".into());
        }
        self.put_in(&piece, &shape, &from, "Fewer triangles")
    }

    /// Divides triangles until no side is longer than `mm`, or about each into four. The
    /// surface stays where it is. Also returns how long a side may be.
    pub fn more(&mut self, mm: Option<f64>, go: Go) -> Result<(Reworked, f64), String> {
        let piece = self.piece();
        let step = self.step();
        let least = LEAST * step;
        let most = mm.unwrap_or((0.75 * piece.side()).max(least));
        if most < least {
            return Err(format!("sides shorter than {least:.2} mm cannot be kept in this mesh"));
        }
        let mut net = Net::new(piece.shape.clone(), &piece.held, self.shared(&piece));
        net.split(most, step, MOST, go)?;
        net.turn(step, FLAT, go)?;
        let shape = net.shape();
        if shape.triangles.len() == piece.slots.len() {
            return Err(format!("no side there is longer than {most:.2} mm"));
        }
        let old = piece.numbers.len() as u32;
        let from: Vec<u32> = (0..shape.points.len() as u32).map(|i| if i < old { i } else { NONE }).collect();
        Ok((self.put_in(&piece, &shape, &from, "More triangles")?, most))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::tests::{dice, placed, sheet, sound, work};
    use crate::finish::tests::ball;
    use crate::mesh::{position, Mesh};
    use crate::problems::tests::wrong_edges;

    fn on(_: f64) -> bool {
        true
    }

    /// A flat sheet with a step in the middle, 90 degrees on both sides, and noise of so many steps.
    fn stepped(side: u32, noise: usize) -> Mesh {
        let mut mesh = sheet(side);
        let mut dice = dice(3);
        for (i, c) in (0..).zip(&mut mesh.corners) {
            let (x, y) = (i % side, i / side);
            // Three rows stand on top of each other.
            let (x, z) = if x < side / 2 { (x, 0) } else if x < side / 2 + 8 { (side / 2 - 1, x - side / 2 + 1) } else { (x - 8, 8) };
            let rough = if noise == 0 { 0 } else { dice(2 * noise + 1) as u32 };
            *c = [(x + 20) * 32 | (y + 20) * 32 << 16, 3200 + z * 32 + rough | 0x8080 << 16, 0x0080_8080, 20];
        }
        mesh
    }

    fn rough(w: &Work, slots: &[u32], flat: impl Fn(Vec3) -> f64) -> f64 {
        let mut all: Vec<u32> = slots.iter().flat_map(|&n| w.triangles[n as usize]).collect();
        all.sort_unstable();
        all.dedup();
        (all.iter().map(|&c| flat(w.point(c)).powi(2)).sum::<f64>() / all.len() as f64).sqrt()
    }

    fn box_of(w: &Work, low: [f64; 2], high: [f64; 2]) -> Vec<u32> {
        w.slots().filter(|&n| { let p = w.middle(n); (0..2).all(|k| p[k] > low[k] && p[k] < high[k]) }).collect()
    }

    #[test]
    fn noise_goes_where_it_was_chosen_and_only_there() {
        for edges in [false, true] {
            let mut w = work(stepped(100, 6), None);
            let first = placed(w.model().mesh());
            // All on the lower side, well away from the step.
            let part = box_of(&w, [12.0, 15.0], [27.0, 50.0]);
            w.take(&part, How::Replace);
            let middle = 50.0 + 3.0 / 32.0;
            let inner = box_of(&w, [15.0, 18.0], [24.0, 47.0]);
            let before = rough(&w, &inner, |p| p[2] - middle * 1.0);
            let (held, others) = (w.piece().held, w.corners.clone());
            assert!(held.iter().filter(|h| **h).count() > 50);
            let done = w.smoothed(4.0, edges, &mut on).unwrap();
            assert_eq!((done.before, done.after), (part.len(), part.len()));
            let after = rough(&w, &inner, |p| p[2] - middle * 1.0);
            assert!(after < before * 0.45, "{edges}: {before} {after}");
            // What was not chosen is where it was.
            let mut inside = vec![false; w.corners.len()];
            part.iter().flat_map(|&n| w.triangles[n as usize]).for_each(|c| inside[c as usize] = true);
            assert!((0..others.len()).all(|i| inside[i] || steps(&w.corners[i]) == steps(&others[i])));
            assert_eq!(w.all_chosen(), part);
            sound(&w);
            w.go_to(0).unwrap();
            assert!(placed(w.model().mesh()) == first);
        }
    }

    #[test]
    fn edges_stay_when_they_should() {
        let corner = |w: &Work| {
            // How far the upper edge of the step is from where it was.
            let edge = (100 / 2 + 7 + 50 * 100) as u32;
            length(minus(w.point(edge), [(20.0 + 49.0) * 0.5, 35.0, 54.0]))
        };
        let (mut kept, mut lost) = (work(stepped(100, 0), None), work(stepped(100, 0), None));
        kept.smoothed(4.0, true, &mut on).unwrap_or(Reworked { before: 0, after: 0 });
        lost.smoothed(4.0, false, &mut on).unwrap();
        assert!(corner(&kept) < 0.1 && corner(&lost) > 0.25, "{} {}", corner(&kept), corner(&lost));
    }

    #[test]
    fn a_ball_does_not_shrink() {
        let mut w = work(ball(|_| false), None);
        let size = |w: &Work| {
            let m = w.model().mesh();
            let p = m.corners.iter().map(|c| position(c, w.spacing)).collect::<Vec<_>>();
            m.triangles.iter().map(|t| { let [a, b, c] = t.map(|i| p[i as usize]); let n = cross(a, b); n[0] * c[0] + n[1] * c[1] + n[2] * c[2] }).sum::<f64>() / 6.0
        };
        let before = size(&w);
        w.smoothed(4.0, false, &mut on).unwrap();
        assert!((size(&w) / before - 1.0).abs() < 0.01, "{before} {}", size(&w));
        sound(&w);
    }

    #[test]
    fn smoothing_folds_nothing_where_the_mesh_is_bad() {
        let mut mesh = stepped(100, 3);
        // Corners that nearly lie on the next.
        for i in (305..9000).step_by(97) {
            mesh.corners[i][0] += 29;
        }
        let bad = |w: &Work| w.slots().filter(|&n| w.misshapen(n).is_some()).count();
        for edges in [true, false] {
            let mut w = work(Mesh { corners: mesh.corners.clone(), triangles: mesh.triangles.clone() }, None);
            let before = bad(&w);
            w.smoothed(4.0, edges, &mut on).unwrap();
            assert!(bad(&w) <= before, "{before} {}", bad(&w));
        }
    }

    #[test]
    fn a_part_gets_fewer_and_more_triangles_without_gaps() {
        let mut w = work(sheet(120), None);
        let first = placed(w.model().mesh());
        let open = wrong_edges(w.model().mesh());
        let part = box_of(&w, [20.0, 20.0], [50.0, 50.0]);
        w.take(&part, How::Replace);
        let done = w.fewer(Fewer::Count(part.len() / 4), &mut on).unwrap();
        assert!(done.before == part.len() && done.after < part.len() / 3, "{done:?}");
        assert_eq!((w.count, wrong_edges(w.model().mesh())), (done.after, open));
        sound(&w);
        let (again, mm) = w.more(Some(0.6), &mut on).unwrap();
        assert!(again.before == done.after && again.after > again.before && mm == 0.6);
        assert_eq!((w.count, wrong_edges(w.model().mesh())), (again.after, open));
        sound(&w);
        // No side is longer now, but for those at the edge of what was chosen.
        let piece = w.piece();
        for t in &piece.shape.triangles {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let far = length(minus(piece.shape.points[a as usize], piece.shape.points[b as usize]));
                assert!(far <= 0.65 || piece.held[a as usize] && piece.held[b as usize], "{far}");
            }
        }
        w.go_to(0).unwrap();
        assert!(placed(w.model().mesh()) == first);
    }

    #[test]
    fn the_whole_mesh_when_nothing_is_chosen_and_nothing_when_stopped() {
        let mut w = work(ball(|_| false), None);
        let (all, open) = (w.live, wrong_edges(w.model().mesh()));
        let done = w.more(None, &mut on).unwrap().0;
        assert!((2 * all..9 * all).contains(&done.after) && w.count == 0 && w.live == done.after, "{all} {done:?}");
        assert_eq!(wrong_edges(w.model().mesh()), open);
        sound(&w);
        let done = w.fewer(Fewer::Count(all / 2), &mut on).unwrap();
        assert!(done.after < all * 6 / 10 && wrong_edges(w.model().mesh()) == open, "{done:?}");
        sound(&w);
        let holds = w.holds();
        assert_eq!(w.fewer(Fewer::Count(10), &mut |_| false).unwrap_err(), STOPPED);
        assert_eq!(w.more(None, &mut |_| false).unwrap_err(), STOPPED);
        assert_eq!(w.smoothed(2.0, false, &mut |_| false).unwrap_err(), STOPPED);
        assert_eq!(w.smoothed(2.0, true, &mut |_| false).unwrap_err(), STOPPED);
        assert!(w.holds() == holds && w.more(Some(0.001), &mut on).is_err());
    }

    #[test]
    fn a_place_becomes_flat() {
        let mut w = work(stepped(100, 6), None);
        assert!(w.flattened().unwrap_err().starts_with("choose"));
        let part = box_of(&w, [12.0, 15.0], [27.0, 50.0]);
        w.take(&part, How::Replace);
        w.flattened().unwrap();
        let p: Vec<Vec3> = part.iter().flat_map(|&n| w.points(n)).collect();
        let (centre, n) = crate::planes::fit(&p);
        let far = p.iter().map(|q| minus(*q, centre).iter().zip(n).map(|(a, b)| a * b).sum::<f64>().abs()).fold(0.0, f64::max);
        assert!(far < 0.02 && n[2].abs() > 0.999, "{far} {n:?}");
        assert_eq!(w.all_chosen(), part);
        sound(&w);
        // Not both floors of the step with the wall between.
        let part = box_of(&w, [43.0, 15.0], [46.0, 50.0]);
        let wall: Vec<u32> = w.slots().filter(|&n| (34.4..34.6).contains(&w.middle(n)[0])).collect();
        w.take(&part, How::Replace);
        w.take(&wall, How::Add);
        let _unused = w.flattened();
        sound(&w);
    }

    #[test]
    fn needles_go_and_edges_stay() {
        let mut mesh = stepped(100, 2);
        for i in [20 + 20 * 100, 21 + 60 * 100, 30 + 80 * 100] {
            mesh.corners[i] = [mesh.corners[i][0], mesh.corners[i][1] + 2 * 32, mesh.corners[i][2], mesh.corners[i][3]];
        }
        let was = mesh.corners.clone();
        let mut w = work(mesh, None);
        let (_, count) = w.despiked(None, &mut on).unwrap();
        assert_eq!(count, 3);
        let moved: Vec<usize> = (0..was.len()).filter(|&i| steps(&was[i]) != steps(&w.corners[i])).collect();
        // The needles, and next to nothing of what is right beside them.
        let needles = [20 + 20 * 100, 21 + 60 * 100, 30 + 80 * 100];
        assert!(needles.iter().all(|i| moved.contains(i)) && moved.len() <= 21, "{moved:?}");
        assert!(moved.iter().all(|&i| steps(&w.corners[i])[2] <= 3206));
        assert!(moved.iter().all(|i| needles.contains(i) || length(minus(position(&was[*i], 0.5), w.point(*i as u32))) < 0.15));
        sound(&w);
        assert_eq!((w.despiked(None, &mut on).unwrap().1, w.holds()), (0, 1));
    }

    /// A needle whose foot is folded over what is beside it.
    fn crooked() -> Mesh {
        let mut mesh = stepped(100, 2);
        for (i, x) in [(20 + 20 * 100, 90), (21 + 20 * 100, -60), (20 + 21 * 100, 70)] {
            let at = steps(&mesh.corners[i]);
            mesh.corners[i] = packed([(at[0] as i32 + x) as u32, at[1], at[2] + 64], look(&mesh.corners[i]), [0.0, 0.0, 1.0]);
        }
        mesh
    }

    #[test]
    fn several_edits_become_one() {
        let mut w = work(crooked(), None);
        let (first, part) = (placed(w.model().mesh()), box_of(&w, [5.0, 5.0], [16.0, 16.0]));
        w.take(&part, How::Replace);
        let kept = w.several();
        w.smoothed(2.0, false, &mut on).unwrap();
        w.more(None, &mut on).unwrap();
        w.fewer(Fewer::Count(part.len()), &mut on).unwrap();
        let (then, chosen) = (placed(w.model().mesh()), w.count);
        w.as_one(kept, "All of it").unwrap();
        assert!((w.holds(), w.count) == (1, chosen) && placed(w.model().mesh()) == then && w.about().undo.as_deref() == Some("All of it"));
        sound(&w);
        w.go_to(0).unwrap();
        assert!(placed(w.model().mesh()) == first && w.all_chosen() == part);
        w.go_to(1).unwrap();
        assert!(placed(w.model().mesh()) == then);
        // Or nothing at all, and what was taken back can still be done again.
        w.go_to(0).unwrap();
        let kept = w.several();
        w.smoothed(2.0, false, &mut on).unwrap();
        w.not_done(kept).unwrap();
        assert!(placed(w.model().mesh()) == first && w.all_chosen() == part);
        w.go_to(1).unwrap();
        assert!(placed(w.model().mesh()) == then);
        sound(&w);
    }

    #[test]
    fn nothing_stays_folded_where_a_needle_was() {
        // Taking a needle back puts a corner beyond the one next to it, so that it lies on others.
        let beyond = |w: &Work, mm: f64| {
            let piece = w.piece();
            let mut points = piece.shape.points.clone();
            let far = |p: &Vec3| (p[0] - 20.0).hypot(p[1] - 20.0);
            let c = (0..points.len()).min_by(|a, b| far(&points[*a]).total_cmp(&far(&points[*b]))).unwrap();
            points[c][0] += mm;
            (piece, points)
        };
        let bad = |w: &Work| w.slots().filter(|&n| w.misshapen(n).is_some()).count();
        for mm in [0.8, 1.3] {
            for some in [false, true] {
                let mut w = work(stepped(100, 2), None);
                let (first, open) = (placed(w.model().mesh()), wrong_edges(w.model().mesh()));
                let (was, part) = (bad(&w), box_of(&w, [15.0, 15.0], [25.0, 25.0]));
                if some {
                    w.take(&part, How::Replace);
                }
                let (piece, points) = beyond(&w, mm);
                w.put_at(&piece, &points, "Needle").unwrap();
                let folded = bad(&w);
                w.go_to(0).unwrap();
                let kept = w.several();
                w.without(&piece, &points, &mut on).unwrap();
                w.as_one(kept, "Remove spikes").unwrap();
                println!("{mm} mm: {was} at first, {folded} folded, {} after the repair", bad(&w));
                assert!(folded > was && bad(&w) <= was && w.holds() == 1 && (w.count > 0) == some);
                assert_eq!(wrong_edges(w.model().mesh()), open);
                sound(&w);
                w.go_to(0).unwrap();
                assert!(placed(w.model().mesh()) == first && (w.count > 0) == some);
            }
        }
    }

    #[test]
    fn triangles_become_even() {
        for chosen in [false, true] {
            let mut w = work(stepped(100, 0), None);
            w.fewer(Fewer::Count(3000), &mut on).unwrap();
            let open = wrong_edges(w.model().mesh());
            if chosen {
                let part = box_of(&w, [14.0, 15.0], [55.0, 50.0]);
                w.take(&part, How::Replace);
            }
            let (done, mm) = w.evened(Some(1.0), &mut on).unwrap();
            assert!(mm == 1.0 && done.after > 1000, "{done:?}");
            sound(&w);
            let piece = w.piece();
            let p = &piece.shape.points;
            let sides: Vec<f64> = piece.shape.triangles.iter().filter(|t| t.iter().all(|&c| !piece.held[c as usize])).flat_map(|t| (0..3).map(|k| length(minus(p[t[k] as usize], p[t[(k + 1) % 3] as usize])))).collect();
            let even = sides.iter().filter(|s| (0.6..1.45).contains(*s)).count();
            assert!(even as f64 > 0.95 * sides.len() as f64, "{chosen}: {even} of {}", sides.len());
            if !chosen {
                // The step is where it was: everything is on one of its three faces, and its rim is whole.
                assert!(p.iter().all(|p| (p[2] - 50.0).abs() < 0.05 || (p[2] - 54.0).abs() < 0.05 || (p[0] - 34.5).abs() < 0.05));
            } else {
                assert_eq!(wrong_edges(w.model().mesh()), open);
            }
        }
    }

    fn volume(w: &Work) -> f64 {
        w.slots().map(|n| { let [a, b, c] = w.points(n); let n = cross(a, b); (n[0] * c[0] + n[1] * c[1] + n[2] * c[2]) / 6.0 }).sum()
    }

    #[test]
    fn a_sheet_gets_a_wall_and_a_ball_gets_hollow() {
        for mm in [1.0, -1.0] {
            let mut w = work(stepped(100, 0), None);
            let first = placed(w.model().mesh());
            let (done, wall) = w.thickened(mm, &mut on).unwrap();
            println!("{mm}: {wall:?}");
            assert!(done.after * 10 > 18 * done.before && wall.crossing == 0 && w.count == 0, "{done:?} {wall:?}");
            assert_eq!(wrong_edges(w.model().mesh()), 0);
            sound(&w);
            let area = 40.5 * 49.5 + 4.0 * 49.5 + 4.5 * 49.5;
            assert!((volume(&w) / area - 1.0).abs() < 0.15, "{mm}: {} {area}", volume(&w));
            w.go_to(0).unwrap();
            assert!(placed(w.model().mesh()) == first);
        }
        let mut w = work(ball(|_| false), None);
        let before = volume(&w);
        w.hollowed(2.0, &mut on).unwrap();
        assert!((volume(&w) / before - (1.0 - 0.8f64.powi(3))).abs() < 0.03, "{before} {}", volume(&w));
        assert_eq!(wrong_edges(w.model().mesh()), 0);
        sound(&w);
    }

    #[test]
    fn what_is_turned_over_faces_the_other_way() {
        let mut w = work(ball(|_| false), None);
        let before = volume(&w);
        w.turned_over().unwrap();
        assert!((volume(&w) + before).abs() < 1e-6 * before.abs());
        sound(&w);
        let n = w.slots().collect::<Vec<_>>()[500];
        let [a, b, c] = w.points(n);
        let way = cross(minus(b, a), minus(c, a));
        assert!(w.facing(n).iter().zip(way).map(|(a, b)| a * b).sum::<f64>() > 0.0);
    }

    /// By hand: MESHES are folders with the mesh of a scan, with a ; between. Changes nothing.
    #[test]
    #[ignore]
    fn measures_meshes_of_real_scans() {
        use crate::finish::open_edges;
        for dir in std::env::var("MESHES").unwrap().split(';') {
            let made = crate::make::Made::load(std::path::Path::new(dir), Vec::new()).unwrap().unwrap();
            println!("{dir}: {} triangles, {} mm", made.model.triangles, made.model.spacing);
            let first = made.model.mesh();
            let points = first.positions(made.model.spacing);
            type Job = fn(&mut Work) -> Result<Reworked, String>;
            let jobs: [(&str, Job); 11] = [
                ("smooth 3 mm, edges kept", |w| w.smoothed(3.0, true, &mut on)),
                ("smooth 3 mm", |w| w.smoothed(3.0, false, &mut on)),
                ("smooth 20 mm", |w| w.smoothed(20.0, false, &mut on)),
                ("fewer, half", |w| w.fewer(Fewer::Count(if w.count == 0 { w.live } else { w.count } / 2), &mut on)),
                ("fewer, within 0.05 mm", |w| w.fewer(Fewer::Within(0.05), &mut on)),
                ("more", |w| w.more(None, &mut on).map(|r| r.0)),
                ("even", |w| w.evened(None, &mut on).map(|r| r.0)),
                ("spikes", |w| w.despiked(None, &mut on).map(|r| { println!("  {} spikes", r.1); r.0 })),
                ("thicken 1 mm", |w| { let all = w.all_chosen(); let whole = w.whole_pieces(&all); w.take(&whole, How::Replace); w.thickened(1.0, &mut on).map(|r| { println!("  {:?}", r.1); r.0 }) }),
                ("hollow 2 mm", |w| w.hollowed(2.0, &mut on)),
                ("push 0.3 mm", |w| w.pushed(0.3, &mut on).map(|r| { println!("  {} crossing", r.1); r.0 })),
            ];
            for part in [false, true] {
                // JOBS: only those with one of these words, so that several runs share the work.
                for (name, job) in jobs.into_iter().filter(|j| std::env::var("JOBS").map_or(true, |w| w.split(',').any(|w| j.0.contains(w)))) {
                    let mut w = Work::new(&made, None).unwrap();
                    if part {
                        let middle = w.slots().collect::<Vec<_>>()[w.live / 2];
                        let at = w.level.apply(w.middle(middle));
                        let near = w.near(&[at], 15.0, false);
                        w.take(&near, How::Replace);
                    }
                    let bad = |w: &Work| w.slots().filter(|&n| w.misshapen(n).is_some()).count();
                    let holes = |w: &mut Work| w.problems().iter().filter(|p| p.what == crate::problems::What::Hole).count();
                    let (open, wrong, rims) = (open_edges(w.model().mesh()).len(), bad(&w), holes(&mut w));
                    let began = std::time::Instant::now();
                    let done = job(&mut w);
                    let took = began.elapsed().as_secs_f64();
                    let left = holes(&mut w);
                    let mesh = w.model().mesh();
                    let off = crate::make::apart(&points, &mesh.positions(w.spacing), &mesh.triangles);
                    println!("  {name}{}: {done:?}, {took:.2} s, open edges {open} -> {}, thin or folded {wrong} -> {}, holes {rims} -> {}, off {:.3} half, {:.3} most, {:.3} worst mm", if part { " on a part" } else { "" }, open_edges(mesh).len(), bad(&w), left, off.half, off.most, off.worst);
                }
            }
        }
    }

    #[test]
    fn a_brush_works_under_it_and_leaves_what_is_chosen() {
        let whole = 99 * 99 * 2;
        for does in [Does::Smooth, Does::Flatten, Does::Push(0.5), Does::Push(-0.5)] {
            // Flat and rough, at about 50 mm.
            let mut w = work(stepped(100, 3), None);
            let before: Vec<Vec3> = (0..w.corners.len() as u32).map(|c| w.point(c)).collect();
            let other = box_of(&w, [12.0, 50.0], [20.0, 58.0]);
            w.take(&other, How::Replace);
            let line = [[18.0, 25.0, 50.0], [26.0, 30.0, 50.0]].map(|p| w.level.apply(p)).to_vec();
            // Going over it twice is the same as once.
            w.brushed(&[line.clone(), line.clone()], 4.0, does, 1.0, &mut on).unwrap();
            assert_eq!((w.live, w.all_chosen()), (whole, other.clone()));
            sound(&w);
            let back = w.level.inverse();
            let inner: Vec<Vec3> = line.iter().map(|p| back.apply(*p)).collect();
            let share = brush::share(&before, &[inner], 4.0, &mut on).unwrap();
            let moved: Vec<f64> = (0..before.len()).map(|i| w.point(i as u32)[2] - before[i][2]).collect();
            assert!(moved.iter().zip(&share).all(|(m, s)| *s > 0.0 || m.abs() < 1e-9), "{does:?}");
            let middle: Vec<usize> = (0..before.len()).filter(|&i| share[i] > 0.9).collect();
            assert!(middle.len() > 20);
            let mean = middle.iter().map(|&i| moved[i]).sum::<f64>() / middle.len() as f64;
            let scatter = |z: &dyn Fn(usize) -> f64| { let m = middle.iter().map(|&i| z(i)).sum::<f64>() / middle.len() as f64; (middle.iter().map(|&i| (z(i) - m).powi(2)).sum::<f64>() / middle.len() as f64).sqrt() };
            match does {
                Does::Push(mm) => assert!((mean - 0.95 * mm).abs() < 0.06, "{mean}"),
                _ => assert!(mean.abs() < 0.02 && scatter(&|i| w.point(i as u32)[2]) < 0.5 * scatter(&|i| before[i][2]), "{does:?} {mean}"),
            }
            w.go_to(0).unwrap();
            assert_eq!(w.all_chosen(), other);
        }
        let mut w = work(stepped(100, 0), None);
        assert!(w.brushed(&[vec![[500.0; 3]]], 4.0, Does::Smooth, 1.0, &mut on).unwrap_err().contains("under the brush"));
    }

    #[test]
    fn a_ball_is_pushed_out_and_in() {
        for mm in [0.6, -0.6] {
            let mut w = work(ball(|_| false), None);
            let size = |w: &Work| {
                let all: Vec<Vec3> = w.slots().collect::<Vec<_>>().iter().map(|&n| w.middle(n)).collect();
                let centre: Vec3 = std::array::from_fn(|k| all.iter().map(|p| p[k]).sum::<f64>() / all.len() as f64);
                all.iter().map(|p| length(minus(*p, centre))).sum::<f64>() / all.len() as f64
            };
            let before = size(&w);
            let (done, crossing) = w.pushed(mm, &mut on).unwrap();
            assert!(done.before == w.live && crossing == 0);
            assert!((size(&w) - before - mm).abs() < 0.03, "{} {before}", size(&w));
            sound(&w);
        }
    }

    #[test]
    fn a_ball_is_scaled_on_its_foot() {
        let mut w = work(ball(|_| false), None);
        let was = w.size();
        let low = |w: &Work| (0..w.corners.len() as u32).filter(|&c| w.around(c).next().is_some()).map(|c| w.level.apply(w.point(c))[2]).fold(f64::INFINITY, f64::min);
        let (foot, some) = (low(&w), w.slots().collect::<Vec<_>>()[..50].to_vec());
        w.take(&some, How::Replace);
        let (done, size) = w.scaled([1.1, 0.5, 1.0], &mut on).unwrap();
        assert!(done.before == w.live && w.all_chosen() == some);
        for k in 0..3 {
            assert!((size[k] - was[k] * [1.1, 0.5, 1.0][k]).abs() < 1e-9 && (w.size()[k] - size[k]).abs() < 0.05, "{size:?} {:?}", w.size());
        }
        assert!((low(&w) - foot).abs() < 0.03);
        // Where each place was is known, also after another one on top and some other edit.
        let c = w.triangles[some[7] as usize][0];
        let then = { w.go_to(0).unwrap(); w.point(c) };
        w.go_to(1).unwrap();
        w.scaled([0.9; 3], &mut on).unwrap();
        w.turned_over().unwrap();
        let is = w.about().scaled.unwrap().undone(&[w.point(c)])[0];
        assert!(length(minus(is, then)) < 0.05, "{is:?} {then:?}");
        // And when it lay askew while it was made larger by different amounts, and was moved after that.
        w.go_to(0).unwrap();
        let levelled = w.level;
        w.level = crate::track::Pose { r: crate::depth::rotation([0.3, -0.5, 0.8]), t: [4.0, 5.0, 6.0] }.after(&levelled);
        w.scaled([1.4, 0.7, 1.1], &mut on).unwrap();
        w.level = levelled;
        let is = w.about().scaled.unwrap().undone(&[w.point(c)])[0];
        assert!(length(minus(is, then)) < 0.05, "{is:?} {then:?}");
        w.go_to(0).unwrap();
        w.scaled([1.1, 0.5, 1.0], &mut on).unwrap();
        w.go_to(1).unwrap();
        assert!(w.about().scaled.is_some());
        sound(&w);
        assert!(w.scaled([1e6; 3], &mut on).err().unwrap().contains("room"));
        w.go_to(0).unwrap();
        assert!(w.size() == was && w.all_chosen() == some && w.about().scaled.is_none());
    }

    #[test]
    fn a_rounded_edge_becomes_sharp() {
        // Flat, then down, with a rounding of 3 mm between them. The edge was at x = 30, z = 40.
        let mut mesh = sheet(100);
        let bend = 3.0 * std::f64::consts::FRAC_PI_2;
        for (i, c) in (0u32..).zip(&mut mesh.corners) {
            let (s, y) = (f64::from(i % 100) * 0.5, i / 100);
            let (x, z) = if s < 17.0 { (10.0 + s, 40.0) } else if s < 17.0 + bend {
                let a = (s - 17.0) / 3.0;
                (27.0 + 3.0 * a.sin(), 37.0 + 3.0 * a.cos())
            } else { (30.0, 37.0 - (s - 17.0 - bend)) };
            let [x, z] = [x, z].map(|v| (v * 64.0).round() as u32);
            *c = [x | (y + 20) * 32 << 16, z | 0x8080 << 16, 0x0080_8080, 20];
        }
        let mut w = work(mesh, None);
        let off = |w: &Work| w.slots().collect::<Vec<_>>().iter().flat_map(|&n| w.points(n)).map(|p| (30.0 - p[0]).min(40.0 - p[2]).abs()).fold(0.0, f64::max);
        assert!(w.sharpened(&mut on).unwrap_err().contains("strip"));
        assert!(off(&w) > 0.7);
        let strip: Vec<u32> = w.slots().filter(|&n| { let p = w.middle(n); p[0] > 26.4 && p[2] > 36.4 }).collect();
        w.take(&strip, How::Replace);
        w.sharpened(&mut on).unwrap();
        assert!(off(&w) < 0.05, "{}", off(&w));
        // And it goes all the way.
        let reach = w.slots().collect::<Vec<_>>().iter().flat_map(|&n| w.points(n)).map(|p| length([30.0 - p[0], 0.0, 40.0 - p[2]])).fold(f64::INFINITY, f64::min);
        assert!(reach < 0.05, "{reach}");
        assert_eq!(w.all_chosen(), strip);
        sound(&w);
    }

    /// A mesh of corners at these places in mm.
    fn of(points: &[Vec3], triangles: Vec<[u32; 3]>) -> Mesh {
        let corners = points.iter().map(|p| { let [x, y, z] = p.map(|v| (v * 64.0).round() as u32); [x | y << 16, z | 0x8080 << 16, 0x0080_8080, 20] }).collect();
        Mesh { corners, triangles }
    }

    #[test]
    fn dividing_ends_beside_long_sides_that_have_to_stay() {
        // A plate of two triangles, with a rim of others around it.
        let plate = [[20.0, 20.0, 9.0], [120.0, 20.0, 9.0], [120.0, 50.0, 9.0], [20.0, 50.0, 9.0], [10.0, 10.0, 9.0], [130.0, 10.0, 9.0], [130.0, 60.0, 9.0], [10.0, 60.0, 9.0]];
        let mut triangles = vec![[0, 1, 2], [0, 2, 3]];
        (0..4).for_each(|k| triangles.extend([[k, k + 4, (k + 1) % 4], [(k + 1) % 4, k + 4, (k + 1) % 4 + 4]]));
        for mm in [5.0, 20.0, 40.0, 60.0] {
            let mut w = work(of(&plate, triangles.clone()), None);
            w.take(&[0, 1], How::Replace);
            let done = w.more(Some(mm), &mut on).map(|r| r.0);
            assert!(done.as_ref().is_ok_and(|d| d.after < 12_000), "{mm}: {done:?}");
            sound(&w);
            // Only the four sides of its own rim are open.
            assert_eq!(wrong_edges(w.model().mesh()), 4, "{mm}");
            let area: f64 = w.slots().collect::<Vec<_>>().iter().map(|&n| { let [a, b, c] = w.points(n); cross(minus(b, a), minus(c, a))[2] / 2.0 }).inspect(|a| assert!(*a >= 0.0)).sum();
            assert!((area - 6000.0).abs() < 1.0, "{mm}: {area}");
        }
    }

    #[test]
    fn an_edge_of_three_triangles_stays_whole_when_one_is_not_chosen() {
        let places = [[20.0, 20.0, 9.0], [60.0, 20.0, 9.0], [40.0, 50.0, 9.0], [40.0, 10.0, 9.0], [40.0, 20.0, 40.0]];
        let mut w = work(of(&places, vec![[0, 1, 2], [1, 0, 3], [0, 1, 4]]), None);
        w.take(&[0, 1], How::Replace);
        w.more(Some(15.0), &mut on).unwrap();
        assert!(w.around(0).filter(|&n| w.triangles[n as usize].contains(&1)).count() == 3);
    }

    #[test]
    fn what_was_chosen_is_chosen_after_taking_back_and_doing_again() {
        let mut w = work(stepped(100, 2), None);
        let part = box_of(&w, [12.0, 12.0], [25.0, 40.0]);
        w.take(&part, How::Replace);
        w.smoothed(3.0, true, &mut on).unwrap();
        w.go_to(0).unwrap();
        w.go_to(1).unwrap();
        assert_eq!(w.all_chosen(), part);
        let done = w.fewer(Fewer::Count(part.len() / 2), &mut on).unwrap();
        w.go_to(1).unwrap();
        assert_eq!(w.all_chosen(), part);
        w.go_to(2).unwrap();
        assert_eq!(w.count, done.after);
        w.go_to(0).unwrap();
        assert_eq!(w.all_chosen(), part);
        // Thickening takes nothing away.
        let all: Vec<u32> = w.slots().collect();
        w.take(&all, How::Replace);
        w.thickened(-1.0, &mut on).unwrap();
        w.go_to(0).unwrap();
        w.take(&all, How::Replace);
        w.thickened(1.0, &mut on).unwrap();
        w.go_to(0).unwrap();
        assert_eq!(w.all_chosen(), all);
        // Nothing was chosen, so nothing is afterwards.
        w.take(&[], How::Replace);
        w.fewer(Fewer::Count(w.live / 2), &mut on).unwrap();
        w.go_to(0).unwrap();
        assert_eq!(w.count, 0);
        sound(&w);
    }
}
