//! A mesh that is being worked on: what is chosen on it, what was done to it, and the model in
//! parts that shows it. The mesh that was made stays as it is on disk; see `history`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::{matmul, mul, Mat3, Vec3};
use crate::finish::{length, minus};
use crate::history::{self, Aside, Change, History};
use crate::make::Made;
use crate::mesh::{position, Mesh};
use crate::parts::{cut_up, next_version, Model, Part};
use crate::planes::{cross, normalize};
use crate::problems::Problem;
use crate::track::{dot, Pose};
use crate::volume::{cube, tile_of, Corner, PARTS};

pub const NONE: u32 = u32::MAX;

/// A mesh in work. Nothing in it is ever renumbered: what goes is only marked, and what comes
/// is put at the end, so that taking back is quick whatever the size of the mesh.
pub struct Work {
    pub spacing: f64,
    /// From grid space to the space the scan is shown in.
    pub level: Pose,
    pub corners: Vec<Corner>,
    pub triangles: Vec<[u32; 3]>,
    pub gone: Vec<bool>,
    pub chosen: Vec<bool>,
    /// How many are chosen.
    pub count: usize,
    /// How many triangles there are without those that are gone.
    pub live: usize,
    /// The last triangle put at each corner, and for each corner of a triangle the one put
    /// there before: three times its number and which corner. Those that are gone stay in.
    first: Vec<u32>,
    next: Vec<u32>,
    /// How many triangles that are not gone each corner has.
    uses: Vec<u32>,
    /// Which of `tiles` each triangle is in.
    home: Vec<u32>,
    pub tiles: Vec<Tile>,
    named: HashMap<u32, u32>,
    history: History,
    model: Arc<Model>,
    stamp: u64,
    key: u32,
    /// Counts the changes of what is chosen.
    version: u64,
    shown: Arc<Chosen>,
    /// The loose piece each corner belongs to, when that was asked for since the last edit.
    pieces: Option<Arc<Vec<u32>>>,
    /// The same for what is wrong with the mesh.
    pub problems: Option<Arc<Vec<Problem>>>,
    /// Somebody wants to be told whenever that changes.
    pub watched: bool,
    /// Problems that could not be repaired.
    pub failed: HashSet<u64>,
    /// The edits that hold and made it larger or smaller, by number.
    scales: Vec<(usize, Scaled)>,
}

/// Triangles that lie together.
#[derive(Default)]
pub struct Tile {
    /// Their numbers, as the parts have them one after the other.
    pub slots: Vec<u32>,
    parts: Vec<Arc<Part>>,
    /// The lowest and the highest grid cube of their corners.
    pub span: [[u32; 3]; 2],
    /// Something in it came, went or moved.
    stale: bool,
    /// What is chosen in it is not what was last shown.
    touched: bool,
}

/// What is chosen in a part of the model.
pub struct Patch {
    pub key: u32,
    /// The stamp of the part it is for.
    pub of: u64,
    /// Counts the changes; every patch has another one.
    pub stamp: u64,
    /// Between the corners of the part. None when nothing of it is chosen any more.
    pub triangles: Vec<[u16; 3]>,
}

/// What is chosen, to be drawn over the model. Never changed, only replaced by the next one.
#[derive(Default)]
pub struct Chosen {
    /// Counts the changes.
    pub version: u64,
    /// That of the model.
    pub epoch: u64,
    /// The latest change last.
    pub patches: Vec<Arc<Patch>>,
}

/// What the page and the window show about the editing.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct About {
    pub chosen: usize,
    pub area: f64,
    pub version: u64,
    /// Edits that hold, and those that can be done again.
    pub done: usize,
    pub undone: usize,
    pub undo: Option<String>,
    pub redo: Option<String>,
    /// How much larger it was made.
    pub scaled: Option<Scaled>,
}

impl About {
    pub fn json(&self) -> Value {
        json!({
            "chosen": self.chosen, "chosen_mm2": (self.area * 10.0).round() / 10.0, "version": self.version,
            "done": self.done, "undone": self.undone, "undo": self.undo, "redo": self.redo,
        })
    }
}

/// What the edit is called that leaves only what is chosen.
pub const KEEP: &str = "Keep only this";
/// What the edit is called that repairs all of the mesh.
pub const REPAIR_ALL: &str = "Repair all";
/// The same for the one that takes the loose bits away.
pub const REMOVE_LOOSE: &str = "Remove loose bits";
/// What the edit is called that makes the mesh larger or smaller.
pub const SCALE: &str = "Scale";

/// Made larger by this and moved by so much after that, in grid space: there it stays right when
/// the scan is moved or turned afterwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scaled {
    by: Mat3,
    to: Vec3,
}

impl Scaled {
    /// From places before and after it, which are at whole steps and so a little off.
    fn between(pairs: impl Iterator<Item = [Vec3; 2]>) -> Self {
        let pairs: Vec<[Vec3; 2]> = pairs.collect();
        let n = pairs.len().max(1) as f64;
        let middle = |k: usize| pairs.iter().fold([0.0; 3], |m: Vec3, p| std::array::from_fn(|i| m[i] + p[k][i] / n));
        let (a, b) = (middle(0), middle(1));
        let (mut left, mut right) = ([[0.0; 3]; 3], [[0.0; 3]; 3]);
        for [p, q] in &pairs {
            for i in 0..3 {
                for k in 0..3 {
                    left[i][k] += (p[i] - a[i]) * (p[k] - a[k]);
                    right[i][k] += (q[i] - b[i]) * (p[k] - a[k]);
                }
            }
        }
        // Where the mesh is flat nothing tells how much larger it is across: then it is as it was.
        let little = 1e-7 * (left[0][0] + left[1][1] + left[2][2]) + 1e-9;
        (0..3).for_each(|k| (left[k][k], right[k][k]) = (left[k][k] + little, right[k][k] + little));
        let by = inverse(&left).map_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], |l| matmul(&right, &l));
        Scaled { by, to: minus(b, mul(&by, a)) }
    }

    fn then(&self, next: &Scaled) -> Scaled {
        let to = mul(&next.by, self.to);
        Scaled { by: matmul(&next.by, &self.by), to: std::array::from_fn(|k| to[k] + next.to[k]) }
    }

    /// Where a place in grid space is after it.
    pub fn done(&self, place: Vec3) -> Vec3 {
        let p = mul(&self.by, place);
        std::array::from_fn(|k| p[k] + self.to[k])
    }

    /// How many times as large it was made, if that is the same in every direction.
    pub fn times(&self) -> Option<f64> {
        let all = (self.by[0][0] + self.by[1][1] + self.by[2][2]) / 3.0;
        let same = |i: usize, k: usize| (self.by[i][k] - if i == k { all } else { 0.0 }).abs() < 3e-4 * all;
        (0..9).all(|n| same(n / 3, n % 3)).then_some(all)
    }

    /// What tells of a place after it how far that was along `way` before it, times a direction.
    pub fn along(&self, way: Vec3) -> Vec3 {
        inverse(&self.by).map_or(way, |b| std::array::from_fn(|k| (0..3).map(|i| b[i][k] * way[i]).sum()))
    }

    /// Which way a surface faced before it that faces `way` after it.
    pub fn faced(&self, way: Vec3) -> Vec3 {
        normalize(std::array::from_fn(|k| (0..3).map(|i| self.by[i][k] * way[i]).sum()))
    }

    /// Where places in grid space were before.
    pub fn undone(&self, places: &[Vec3]) -> Vec<Vec3> {
        let back = inverse(&self.by);
        places.iter().map(|p| back.map_or(*p, |b| mul(&b, minus(*p, self.to)))).collect()
    }
}

fn inverse(m: &Mat3) -> Option<Mat3> {
    let rows = [cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1])];
    let size = dot(m[0], rows[0]);
    (size.abs() > f64::MIN_POSITIVE).then(|| std::array::from_fn(|i| std::array::from_fn(|k| rows[k][i] / size)))
}

/// What there was before several edits that are to become one.
pub struct Several {
    chosen: Vec<u32>,
    aside: Aside,
}

/// How what is picked goes with what is chosen already.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum How {
    Replace,
    Add,
    Remove,
}

impl Work {
    /// For a mesh that was made. Edits kept in `dir` are done again.
    pub fn new(made: &Made, dir: Option<&Path>) -> Result<Self, String> {
        let model = made.model.clone();
        let mesh = model.mesh();
        let (corners, triangles) = (mesh.corners.clone(), mesh.triangles.clone());
        let mut history = History::default();
        let mut holds = 0;
        if let Some(dir) = dir {
            let read = History::load(dir, history::number(&corners, &triangles), corners.len(), triangles.len());
            (history, holds) = read.map_err(|e| format!("The edits of this mesh could not be read: {e}"))?;
        }
        let mut work = Work {
            spacing: model.spacing,
            level: model.level,
            count: 0,
            live: 0,
            gone: Vec::new(),
            chosen: Vec::new(),
            first: vec![NONE; corners.len()],
            next: Vec::new(),
            uses: vec![0; corners.len()],
            home: Vec::new(),
            tiles: Vec::new(),
            named: HashMap::new(),
            history,
            stamp: model.parts.last().map_or(0, |p| p.stamp),
            key: model.parts.iter().map(|p| p.key + 1).max().unwrap_or(0),
            version: next_version(),
            shown: Arc::new(Chosen { epoch: model.epoch, ..Chosen::default() }),
            pieces: None,
            problems: None,
            watched: false,
            failed: HashSet::new(),
            scales: Vec::new(),
            model,
            corners,
            triangles,
        };
        work.sort();
        if holds > 0 {
            (0..holds).for_each(|n| work.swap(n, true));
            work.history.holds = holds;
            work.renew();
        }
        Ok(work)
    }

    /// Goes where the mesh that is shown stands.
    pub fn stand(&mut self, shown: &Arc<Model>) {
        let newest = |m: &Model| (m.epoch, m.parts.last().map(|p| p.stamp));
        if newest(shown) == newest(&self.model) {
            self.model = shown.clone();
        } else if shown.place != self.model.place {
            self.model = Arc::new(self.model.standing(&shown.place));
        }
        let from = std::mem::replace(&mut self.level, self.model.level);
        if let Some(all) = self.problems.as_mut().filter(|_| from != self.model.level) {
            *all = Arc::new(crate::problems::moved(all, &from, &self.model.level));
        }
    }

    /// Finds out which triangles are in which part and around which corner.
    fn sort(&mut self) {
        let count = self.triangles.len();
        (self.gone, self.chosen, self.live) = (vec![false; count], vec![false; count], count);
        // In the order of `Model::finished`, which has cut the mesh into its parts.
        let mut order: Vec<(u32, u32)> = self.triangles.par_iter().enumerate().map(|(n, t)| (tile_of(cube(&self.corners[t[0] as usize])), n as u32)).collect();
        order.par_sort_unstable();
        let mut parts: Vec<&Arc<Part>> = self.model.parts.iter().collect();
        parts.sort_by_key(|p| p.key);
        let mut parts = parts.into_iter();
        self.home = vec![0; count];
        for some in order.chunk_by(|a, b| a.0 == b.0) {
            let tile = self.tiles.len() as u32;
            some.iter().for_each(|(_, n)| self.home[*n as usize] = tile);
            self.named.insert(some[0].0, tile);
            let (mut left, mut its) = (some.len(), Vec::new());
            while left > 0 {
                let Some(part) = parts.next() else { break };
                left = left.saturating_sub(part.triangles.len());
                its.push(part.clone());
            }
            self.tiles.push(Tile { slots: some.iter().map(|s| s.1).collect(), span: span(&its), parts: its, ..Tile::default() });
        }
        self.next = vec![NONE; 3 * count];
        for (n, t) in self.triangles.iter().enumerate() {
            for (k, &c) in t.iter().enumerate() {
                let e = 3 * n + k;
                self.next[e] = std::mem::replace(&mut self.first[c as usize], e as u32);
                self.uses[c as usize] += 1;
            }
        }
    }

    pub fn point(&self, corner: u32) -> Vec3 {
        position(&self.corners[corner as usize], self.spacing)
    }

    /// The corners of a triangle, in grid space.
    pub fn points(&self, slot: u32) -> [Vec3; 3] {
        self.triangles[slot as usize].map(|c| self.point(c))
    }

    pub fn middle(&self, slot: u32) -> Vec3 {
        let [a, b, c] = self.points(slot);
        std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0)
    }

    fn area(&self, slot: u32) -> f64 {
        let [a, b, c] = self.points(slot);
        length(cross(minus(b, a), minus(c, a))) / 2.0
    }

    /// The triangles at a corner.
    pub fn around(&self, corner: u32) -> impl Iterator<Item = u32> + '_ {
        let mut at = self.first[corner as usize];
        std::iter::from_fn(move || {
            (at != NONE).then(|| {
                let slot = at / 3;
                at = self.next[at as usize];
                slot
            })
        })
        .filter(|&n| !self.gone[n as usize])
    }

    /// The triangles on the other side of each edge of this one, as far as there are any.
    pub fn beside(&self, slot: u32) -> impl Iterator<Item = u32> + '_ {
        let t = self.triangles[slot as usize];
        (0..3).flat_map(move |k| {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            self.around(a).filter(move |&n| n != slot && self.triangles[n as usize].contains(&b))
        })
    }

    /// For every corner one that stands for all it is joined with.
    pub fn pieces(&mut self) -> Arc<Vec<u32>> {
        if let Some(pieces) = &self.pieces {
            return pieces.clone();
        }
        let mut parent: Vec<u32> = (0..self.corners.len() as u32).collect();
        for (t, _) in self.triangles.iter().zip(&self.gone).filter(|t| !t.1) {
            let a = crate::mesh::root(&mut parent, t[0]);
            for &other in &t[1..] {
                let b = crate::mesh::root(&mut parent, other);
                parent[b.max(a) as usize] = a.min(b);
            }
        }
        // The lowest number stands for a piece, so this finds all of them in one go.
        for i in 0..parent.len() {
            parent[i] = parent[parent[i] as usize];
        }
        let pieces = Arc::new(parent);
        self.pieces = Some(pieces.clone());
        pieces
    }

    /// Chooses these triangles, or no longer. Says whether that changed anything.
    pub fn take(&mut self, picked: &[u32], how: How) -> bool {
        let mut picked = picked.to_vec();
        if how == How::Replace {
            let mut keep = vec![false; self.triangles.len()];
            picked.iter().for_each(|&n| keep[n as usize] = true);
            let old: Vec<u32> = self.all_chosen().into_iter().filter(|&n| !keep[n as usize]).collect();
            self.mark(&old, false);
        }
        picked.retain(|&n| !self.gone[n as usize]);
        self.mark(&picked, how != How::Remove);
        self.show()
    }

    fn mark(&mut self, slots: &[u32], chosen: bool) {
        for &n in slots {
            if std::mem::replace(&mut self.chosen[n as usize], chosen) != chosen {
                self.count = if chosen { self.count + 1 } else { self.count - 1 };
                self.tiles[self.home[n as usize] as usize].touched = true;
            }
        }
    }

    pub fn all_chosen(&self) -> Vec<u32> {
        match self.count {
            0 => Vec::new(),
            _ => self.slots().filter(|&n| self.chosen[n as usize]).collect(),
        }
    }

    /// The triangles there are, in parallel.
    pub fn slots(&self) -> impl ParallelIterator<Item = u32> + '_ {
        (0..self.triangles.len() as u32).into_par_iter().with_min_len(1 << 14).filter(|&n| !self.gone[n as usize])
    }

    /// Takes the triangles that are chosen away.
    pub fn delete(&mut self) -> Result<(), String> {
        let gone = self.all_chosen();
        if gone.is_empty() {
            return Err("nothing of the mesh is chosen".into());
        }
        if gone.len() == self.live {
            return Err("that would be the whole mesh".into());
        }
        self.edit(Change { name: "Delete".into(), gone, ..Change::default() })
    }

    /// Does an edit and keeps it. Nothing has changed when it cannot be kept.
    pub fn edit(&mut self, change: Change) -> Result<(), String> {
        if change.is_empty() {
            return Err("there is nothing to change".into());
        }
        self.history.add(change).map_err(|e| format!("the edit could not be saved with the scan: {e}"))?;
        self.swap(self.history.holds - 1, true);
        self.renew();
        Ok(())
    }

    /// What is done from here on becomes one edit with `as_one`, or none with `not_done`.
    pub fn several(&mut self) -> Several {
        Several { chosen: self.all_chosen(), aside: self.history.aside() }
    }

    /// Takes all back that was done since then.
    pub fn not_done(&mut self, kept: Several) -> Result<(), String> {
        self.go_to(kept.aside.from)?;
        self.history.back(kept.aside);
        self.take(&kept.chosen, How::Replace);
        Ok(())
    }

    /// Makes one edit of all that was done since then. What is chosen now stays chosen. When it
    /// cannot be kept, nothing was done.
    pub fn as_one(&mut self, kept: Several, name: &str) -> Result<(), String> {
        let edits = &self.history.edits[kept.aside.from..self.history.holds];
        let corners = self.corners.len() - edits.iter().map(|e| e.corners.len()).sum::<usize>();
        let triangles = self.triangles.len() - edits.iter().map(|e| e.triangles.len()).sum::<usize>();
        let mut gone: Vec<u32> = edits.iter().flat_map(|e| &e.gone).copied().filter(|&n| (n as usize) < triangles).collect();
        gone.sort_unstable();
        let mut moved: Vec<u32> = edits.iter().flat_map(|e| &e.moved).map(|m| m.0).filter(|&c| (c as usize) < corners && self.uses[c as usize] > 0).collect();
        moved.sort_unstable();
        moved.dedup();
        let mut moved: Vec<(u32, Corner)> = moved.into_iter().map(|c| (c, self.corners[c as usize])).collect();
        let (mut number, mut place) = (HashMap::new(), HashMap::new());
        let mut change = Change { name: name.into(), gone, ..Change::default() };
        for n in (triangles..self.triangles.len()).filter(|&n| !self.gone[n]) {
            place.insert(n as u32, (triangles + change.triangles.len()) as u32);
            let t = self.triangles[n].map(|c| {
                if (c as usize) < corners {
                    return c;
                }
                *number.entry(c).or_insert_with(|| {
                    change.corners.push(self.corners[c as usize]);
                    (corners + change.corners.len()) as u32 - 1
                })
            });
            change.triangles.push(t);
        }
        let chosen: Vec<u32> = self.all_chosen().into_iter().filter_map(|n| if (n as usize) < triangles { Some(n) } else { place.get(&n).copied() }).collect();
        self.not_done(kept)?;
        moved.retain(|m| self.corners[m.0 as usize] != m.1);
        change.moved = moved;
        self.edit(change)?;
        self.take(&chosen, How::Replace);
        Ok(())
    }

    /// Takes edits back or does them again until so many hold. What came back is chosen.
    pub fn go_to(&mut self, count: usize) -> Result<(), String> {
        let (count, now) = (count.min(self.history.edits.len()), self.history.holds);
        if count == now {
            return Ok(());
        }
        self.history.hold(count).map_err(|e| format!("this could not be saved with the scan: {e}"))?;
        if count < now {
            // Where corners only moved, what is chosen stays.
            let chosen = self.all_chosen();
            (count..now).rev().for_each(|n| self.swap(n, false));
            let only_moved = self.history.edits[count..now].iter().all(|e| e.gone.is_empty() && e.triangles.is_empty());
            // What was only mended here and there, with the rest of it moved, stays chosen or not.
            let one = &self.history.edits[now - 1];
            let mended = count + 1 == now && !one.moved.is_empty() && !one.gone.is_empty() && (chosen.is_empty() || (chosen[0] as usize) < self.triangles.len());
            let back: Vec<u32> = if only_moved { chosen } else if count + 1 == now && one.name == KEEP {
                // That was chosen which stayed.
                self.slots().filter(|n| one.gone.binary_search(n).is_err()).collect()
            } else if count + 1 == now && (one.name == REPAIR_ALL || one.name == REMOVE_LOOSE) {
                // Crumbs all over the mesh, which nobody wants chosen.
                Vec::new()
            } else if mended {
                let gone: &[u32] = if chosen.is_empty() { &[] } else { &one.gone };
                chosen.iter().chain(gone).copied().filter(|&n| self.gone.get(n as usize) == Some(&false)).collect()
            } else {
                // What the first of them took away, but for what a later one had put there.
                let first = self.history.edits[count..now].iter().map(|e| &e.gone).find(|g| !g.is_empty());
                // Where things only came, what was chosen of the rest stays.
                first.unwrap_or(&chosen).iter().copied().filter(|&n| self.gone.get(n as usize) == Some(&false)).collect()
            };
            // All of it was worked on when nothing was chosen.
            let back = if back.len() == self.live && self.history.edits[count..now].iter().any(|e| !e.gone.is_empty()) { Vec::new() } else { back };
            self.renew();
            self.take(&back, How::Replace);
        } else {
            let mut chosen = self.all_chosen();
            (now..count).for_each(|n| self.swap(n, true));
            let edits = &self.history.edits[now..count];
            if !edits.iter().all(|e| e.gone.is_empty() && e.triangles.is_empty()) {
                // What it was done to was chosen, and now what came of it is.
                let same = !chosen.is_empty() && edits[0].gone == chosen;
                let new = edits[edits.len() - 1].triangles.len();
                let mended = edits.len() == 1 && !edits[0].moved.is_empty() && !same && !chosen.is_empty() && edits[0].gone.iter().all(|n| chosen.binary_search(n).is_ok());
                chosen = if edits.iter().all(|e| e.gone.is_empty()) { chosen } else if same || mended {
                    let new = (self.triangles.len() - new..self.triangles.len()).map(|n| n as u32);
                    chosen.into_iter().chain(new).filter(|&n| !self.gone[n as usize]).collect()
                } else { Vec::new() };
            }
            self.renew();
            self.take(&chosen, How::Replace);
        }
        Ok(())
    }

    pub fn holds(&self) -> usize {
        self.history.holds
    }

    /// Does the edit with this number or takes it back. They have to go in order.
    fn swap(&mut self, number: usize, forth: bool) {
        let all: Vec<u32> = self.all_chosen();
        self.mark(&all, false);
        (self.pieces, self.problems) = (None, None);
        // So that the rest of this can be changed meanwhile.
        let mut edit = std::mem::take(&mut self.history.edits[number]);
        if forth {
            for &n in &edit.gone {
                self.count_in(n, false);
            }
            self.corners.extend(&edit.corners);
            self.first.resize(self.corners.len(), NONE);
            self.uses.resize(self.corners.len(), 0);
            for &t in &edit.triangles {
                self.put(t);
            }
        } else {
            for _ in &edit.triangles {
                self.pull();
            }
            self.corners.truncate(self.corners.len() - edit.corners.len());
            self.first.truncate(self.corners.len());
            self.uses.truncate(self.corners.len());
            for &n in &edit.gone {
                self.count_in(n, true);
                self.tiles[self.home[n as usize] as usize].slots.push(n);
            }
        }
        for (i, c) in &mut edit.moved {
            std::mem::swap(&mut self.corners[*i as usize], c);
            let homes: Vec<u32> = self.around(*i).map(|n| self.home[n as usize]).collect();
            homes.into_iter().for_each(|t| self.tiles[t as usize].stale = true);
        }
        if edit.name == SCALE && forth {
            // While it holds, it has the corners as they were.
            self.scales.push((number, Scaled::between(edit.moved.iter().map(|(i, old)| [old, &self.corners[*i as usize]].map(|c| position(c, self.spacing))))));
        } else if !forth {
            self.scales.retain(|s| s.0 < number);
        }
        self.history.edits[number] = edit;
    }

    /// Counts a triangle in or out.
    fn count_in(&mut self, slot: u32, there: bool) {
        self.gone[slot as usize] = !there;
        for c in self.triangles[slot as usize] {
            let uses = &mut self.uses[c as usize];
            *uses = if there { *uses + 1 } else { *uses - 1 };
        }
        self.live = if there { self.live + 1 } else { self.live - 1 };
        self.tiles[self.home[slot as usize] as usize].stale = true;
    }

    /// Puts a triangle at the end.
    fn put(&mut self, t: [u32; 3]) {
        let slot = self.triangles.len() as u32;
        for (k, c) in (0..).zip(t) {
            self.next.push(std::mem::replace(&mut self.first[c as usize], 3 * slot + k));
        }
        let name = tile_of(cube(&self.corners[t[0] as usize]));
        let tile = *self.named.entry(name).or_insert_with(|| {
            self.tiles.push(Tile { span: span(&[]), ..Tile::default() });
            self.tiles.len() as u32 - 1
        });
        self.triangles.push(t);
        self.home.push(tile);
        self.gone.push(true);
        self.chosen.push(false);
        let cubes = t.map(|c| cube(&self.corners[c as usize]));
        let tile = &mut self.tiles[tile as usize];
        tile.slots.push(slot);
        tile.span = cubes.iter().fold(tile.span, |s, c| [std::array::from_fn(|k| s[0][k].min(c[k])), std::array::from_fn(|k| s[1][k].max(c[k]))]);
        self.count_in(slot, true);
    }

    /// Takes the last triangle away again.
    fn pull(&mut self) {
        let slot = self.triangles.len() - 1;
        self.count_in(slot as u32, false);
        let t = self.triangles.pop().expect("there is one");
        for k in (0..3).rev() {
            self.first[t[k] as usize] = self.next.pop().expect("three for each");
        }
        (self.home.pop(), self.gone.pop(), self.chosen.pop());
    }

    /// For `mend`, which tries things out and takes them back in the same order. Nothing that is
    /// shown changes until an edit does it again.
    pub fn out(&mut self, slot: u32) {
        self.count_in(slot, false);
    }

    pub fn back_in(&mut self, slot: u32) {
        self.count_in(slot, true);
    }

    pub fn add_corner(&mut self, corner: Corner) -> u32 {
        self.corners.push(corner);
        self.first.push(NONE);
        self.uses.push(0);
        self.corners.len() as u32 - 1
    }

    pub fn drop_corner(&mut self) {
        (self.corners.pop(), self.first.pop(), self.uses.pop());
    }

    pub fn add_triangle(&mut self, t: [u32; 3]) -> u32 {
        self.put(t);
        self.triangles.len() as u32 - 1
    }

    pub fn drop_triangle(&mut self) {
        let last = self.home.last().copied().expect("there is one");
        self.tiles[last as usize].slots.pop();
        self.pull();
    }

    /// The triangles of all tiles that reach into this box, in steps.
    pub fn slots_in(&self, [low, high]: [[u32; 3]; 2]) -> Vec<u32> {
        let meets = |s: &[[u32; 3]; 2]| (0..3).all(|k| s[0][k] <= high[k] / PARTS as u32 && s[1][k] >= low[k] / PARTS as u32);
        self.tiles.iter().filter(|t| meets(&t.span)).flat_map(|t| &t.slots).copied().filter(|&n| !self.gone[n as usize]).collect()
    }

    /// Makes the parts anew in which something has changed, and the model of them.
    fn renew(&mut self) {
        let (corners, triangles, gone) = (&self.corners, &self.triangles, &self.gone);
        let fresh: Vec<Option<Vec<Part>>> = self
            .tiles
            .par_iter_mut()
            .map(|tile| {
                tile.stale.then(|| {
                    tile.slots.retain(|&n| gone.get(n as usize) == Some(&false));
                    tile.slots.sort_unstable();
                    tile.slots.dedup();
                    cut_up(corners, tile.slots.iter().map(|&n| triangles[n as usize]).collect())
                })
            })
            .collect();
        let mut new = Vec::new();
        for (tile, fresh) in self.tiles.iter_mut().zip(fresh) {
            let Some(fresh) = fresh else { continue };
            let mut keys: Vec<u32> = tile.parts.iter().map(|p| p.key).collect();
            keys.reverse();
            let mut stamp = || {
                self.stamp += 1;
                self.stamp
            };
            tile.parts = fresh
                .into_iter()
                .map(|p| {
                    let key = keys.pop().unwrap_or_else(|| {
                        self.key += 1;
                        self.key - 1
                    });
                    Arc::new(Part { key, stamp: stamp(), ..p })
                })
                .collect();
            new.extend(tile.parts.iter().cloned());
            new.extend(keys.into_iter().map(|key| Arc::new(Part::gone(key, stamp()))));
            (tile.span, tile.stale, tile.touched) = (span(&tile.parts), false, true);
        }
        let mesh = self.whole();
        self.model = Arc::new(self.model.edited(new, mesh, next_version()));
        self.show();
    }

    /// The mesh as it is now, in one piece.
    fn whole(&self) -> Mesh {
        let mut number = vec![0u32; self.corners.len()];
        let mut count = 0;
        for (n, uses) in number.iter_mut().zip(&self.uses) {
            *n = count;
            count += u32::from(*uses > 0);
        }
        let corners = self.corners.par_iter().zip(&self.uses).filter(|c| *c.1 > 0).map(|c| *c.0).collect();
        let triangles = self.triangles.par_iter().zip(&self.gone).filter(|t| !t.1).map(|t| t.0.map(|c| number[c as usize])).collect();
        Mesh { corners, triangles }
    }

    pub fn model(&self) -> &Arc<Model> {
        &self.model
    }

    /// Lists anew what is chosen where that has changed. Says whether it has.
    fn show(&mut self) -> bool {
        if !self.tiles.iter().any(|t| t.touched) {
            return false;
        }
        let had: HashMap<u32, &Arc<Patch>> = self.shown.patches.iter().map(|p| (p.key, p)).collect();
        let chosen = &self.chosen;
        let new: Vec<(u32, Option<Patch>)> = self
            .tiles
            .par_iter()
            .filter(|t| t.touched)
            .flat_map_iter(|tile| {
                let mut slots = tile.slots.iter();
                tile.parts.iter().map(move |p| {
                    let of_part = p.triangles.iter().zip(slots.by_ref());
                    let triangles: Vec<[u16; 3]> = of_part.filter(|t| chosen[*t.1 as usize]).map(|t| *t.0).collect();
                    (p.key, Some(Patch { key: p.key, of: p.stamp, stamp: 0, triangles }))
                }).collect::<Vec<_>>()
            })
            .collect();
        // Those of parts that are no more go as well.
        let there: HashMap<u32, ()> = self.tiles.iter().flat_map(|t| &t.parts).map(|p| (p.key, ())).collect();
        let lost = had.keys().filter(|k| !there.contains_key(k)).map(|k| (*k, None));
        let mut latest: Vec<Arc<Patch>> = Vec::new();
        for (key, patch) in new.into_iter().chain(lost.collect::<Vec<_>>()) {
            let patch = patch.unwrap_or(Patch { key, of: 0, stamp: 0, triangles: Vec::new() });
            // What was empty and still is need not be told.
            if patch.triangles.is_empty() && had.get(&key).is_none_or(|p| p.triangles.is_empty()) {
                continue;
            }
            // Another number each time, also after the mesh in work had to be begun anew.
            latest.push(Arc::new(Patch { stamp: next_version(), ..patch }));
        }
        self.tiles.iter_mut().for_each(|t| t.touched = false);
        if latest.is_empty() {
            return false;
        }
        let replaced: HashMap<u32, ()> = latest.iter().map(|p| (p.key, ())).collect();
        let patches = self.shown.patches.iter().filter(|p| !replaced.contains_key(&p.key)).cloned().chain(latest).collect();
        self.version = next_version();
        self.shown = Arc::new(Chosen { version: self.version, epoch: self.model.epoch, patches });
        true
    }

    pub fn shown(&self) -> &Arc<Chosen> {
        &self.shown
    }

    pub fn about(&self) -> About {
        let (edits, holds) = (&self.history.edits, self.history.holds);
        let name = |n: Option<&Change>| n.map(|c| c.name.clone());
        About {
            chosen: self.count,
            area: if self.count == 0 { 0.0 } else { self.slots().filter(|&n| self.chosen[n as usize]).map(|n| self.area(n)).sum() },
            version: self.version,
            done: holds,
            undone: edits.len() - holds,
            undo: name(edits[..holds].last()),
            redo: name(edits.get(holds)),
            scaled: self.scales.iter().fold(None, |all: Option<Scaled>, s| Some(all.map_or(s.1, |a| a.then(&s.1)))),
        }
    }
}

fn span(parts: &[Arc<Part>]) -> [[u32; 3]; 2] {
    parts.iter().fold([[u32::MAX; 3], [0; 3]], |s, p| [std::array::from_fn(|k| s[0][k].min(p.span[0][k])), std::array::from_fn(|k| s[1][k].max(p.span[1][k]))])
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A wavy sheet of so many cubes each way, over several tiles.
    pub fn sheet(side: u32) -> Mesh {
        let corners = (0..side * side).map(|i| {
            let (x, y) = (i % side, i / side);
            let z = 3200.0 + 300.0 * (f64::from(x) / 9.0).sin() * (f64::from(y) / 11.0).cos();
            [(x + 20) * 32 | (y + 20) * 32 << 16, z as u32 | 0x8080 << 16, i & 0xff_ffff, 20]
        });
        let corners = corners.collect();
        let at = |x: u32, y: u32| y * side + x;
        let triangles = (0..(side - 1).pow(2)).map(|i| (i % (side - 1), i / (side - 1))).flat_map(|(x, y)| [[at(x, y), at(x + 1, y), at(x, y + 1)], [at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)]]).collect();
        Mesh { corners, triangles }
    }

    pub fn work(mesh: Mesh, dir: Option<&Path>) -> Work {
        let level = Pose { t: [-50.0, 10.0, 5.0], ..Pose::default() };
        Work::new(&Made::test(Model::finished(mesh, 0.5, level, next_version())), dir).unwrap()
    }

    /// Without the corners that no triangle has.
    pub fn used(mesh: Mesh) -> Mesh {
        let mut number = HashMap::new();
        let mut corners = Vec::new();
        let triangles = mesh.triangles.iter().map(|t| t.map(|i| *number.entry(i).or_insert_with(|| { corners.push(mesh.corners[i as usize]); corners.len() as u32 - 1 }))).collect();
        Mesh { corners, triangles }
    }

    /// The triangles by where their corners are, whatever their numbers.
    pub fn placed(mesh: &Mesh) -> Vec<[Corner; 3]> {
        let mut all: Vec<[Corner; 3]> = mesh.triangles.iter().map(|t| {
            let k = (0..3).min_by_key(|&k| mesh.corners[t[k] as usize]).unwrap();
            [0, 1, 2].map(|i| mesh.corners[t[(k + i) % 3] as usize])
        }).collect();
        all.sort_unstable();
        all
    }

    /// What is drawn is the same as the mesh, and what is chosen is drawn where it is.
    pub fn sound(w: &Work) {
        let model = w.model();
        let parts = model.parts.iter().flat_map(|p| p.triangles.iter().map(|t| t.map(|i| p.corners[i as usize])));
        let mut drawn: Vec<[Corner; 3]> = parts.map(|t| { let k = (0..3).min_by_key(|&k| t[k]).unwrap(); [t[k], t[(k + 1) % 3], t[(k + 2) % 3]] }).collect();
        drawn.sort_unstable();
        assert!(drawn == placed(model.mesh()), "{} drawn, {} in the mesh", drawn.len(), model.mesh().triangles.len());
        assert_eq!((w.live, model.triangles), (drawn.len(), drawn.len()));
        assert!(model.parts.is_sorted_by(|a, b| a.stamp < b.stamp));
        let keys: std::collections::BTreeSet<u32> = model.parts.iter().map(|p| p.key).collect();
        assert_eq!(keys.len(), model.parts.len());
        // No corner is in the mesh that nothing uses.
        let mut used = vec![false; model.mesh().corners.len()];
        model.mesh().triangles.iter().flatten().for_each(|&i| used[i as usize] = true);
        assert!(used.iter().all(|u| *u));
        let by_key: HashMap<u32, &Arc<Part>> = model.parts.iter().map(|p| (p.key, p)).collect();
        let turned = |t: [Corner; 3]| { let k = (0..3).min_by_key(|&k| t[k]).unwrap(); [t[k], t[(k + 1) % 3], t[(k + 2) % 3]] };
        let mut lit: Vec<[Corner; 3]> = Vec::new();
        for p in w.shown().patches.iter().filter(|p| !p.triangles.is_empty()) {
            let part = by_key[&p.key];
            assert_eq!(part.stamp, p.of);
            lit.extend(p.triangles.iter().map(|t| turned(t.map(|i| part.corners[i as usize]))));
        }
        let mut chosen: Vec<[Corner; 3]> = w.all_chosen().iter().map(|&n| turned(w.triangles[n as usize].map(|c| w.corners[c as usize]))).collect();
        (lit.sort_unstable(), chosen.sort_unstable());
        assert!(lit == chosen, "{} lit, {} chosen", lit.len(), chosen.len());
        assert_eq!(w.count, chosen.len());
        // Every triangle is found around each of its corners, and nowhere else.
        let around: usize = (0..w.corners.len() as u32).map(|c| w.around(c).inspect(|&n| assert!(w.triangles[n as usize].contains(&c))).count()).sum();
        assert_eq!(around, 3 * w.live);
    }

    /// Numbers that look random but are the same every time.
    pub fn dice(seed: u64) -> impl FnMut(usize) -> usize {
        let mut state = seed;
        move |below| {
            state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            (state >> 33) as usize % below.max(1)
        }
    }

    #[test]
    fn every_edit_can_be_taken_back_and_done_again() {
        let dir = std::env::temp_dir().join(format!("einstar-edit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = sheet(150);
        let mut w = work(Mesh { corners: first.corners.clone(), triangles: first.triangles.clone() }, Some(&dir));
        assert!(w.tiles.len() > 4);
        sound(&w);
        let mut dice = dice(7);
        let mut states = vec![placed(&first)];
        for turn in 0..60 {
            match dice(10) {
                0..6 => {
                    // Some triangles go, others come between corners old and new, some move.
                    let gone: std::collections::BTreeSet<u32> = (0..dice(300)).map(|_| dice(w.triangles.len()) as u32).filter(|&n| !w.gone[n as usize]).collect();
                    let corners: Vec<Corner> = (0..1 + dice(20)).map(|_| [dice(1 << 30) as u32 & 0x1fff_1fff, 3200 | 0x8080 << 16, dice(1 << 24) as u32, 9]).collect();
                    let all = w.corners.len() + corners.len();
                    let triangles: Vec<[u32; 3]> = (0..dice(40)).map(|_| { let a = dice(all - 2) as u32; [a, a + 1, a + 2] }).collect();
                    let moved = (0..dice(5)).map(|k| { let i = (dice(w.corners.len() / 5) * 5 + k) as u32; (i, [w.corners[i as usize][0], 3300 | 0x8080 << 16, k as u32, 3]) }).collect();
                    w.edit(Change { name: format!("Edit {turn}"), gone: gone.into_iter().collect(), corners, triangles, moved }).unwrap();
                    states.truncate(w.holds());
                    states.push(placed(w.model().mesh()));
                }
                6..8 => w.go_to(w.holds().saturating_sub(1 + dice(4))).unwrap(),
                8 => w.go_to(w.holds() + 1 + dice(4)).unwrap(),
                _ => {
                    let some: Vec<u32> = (0..200).map(|_| dice(w.triangles.len()) as u32).collect();
                    w.take(&some, [How::Add, How::Remove, How::Replace][dice(3)]);
                }
            }
            sound(&w);
            assert!(placed(w.model().mesh()) == states[w.holds()], "turn {turn}");
            if turn % 9 == 0 {
                // The same comes out of the file.
                let other = work(Mesh { corners: first.corners.clone(), triangles: first.triangles.clone() }, Some(&dir));
                sound(&other);
                assert_eq!((other.holds(), other.about().undone), (w.holds(), w.about().undone));
                assert!(placed(other.model().mesh()) == states[w.holds()]);
            }
        }
        w.go_to(0).unwrap();
        let back = w.model().mesh();
        assert!(back.corners == first.corners && back.triangles == first.triangles);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_is_chosen_goes_and_comes_back_chosen() {
        let mut w = work(sheet(100), None);
        assert!(w.delete().is_err());
        assert!(w.take(&[5, 6, 7, 7], How::Replace) && !w.take(&[6], How::Add));
        w.take(&[6], How::Remove);
        assert_eq!((w.count, w.about().chosen), (2, 2));
        w.delete().unwrap();
        assert_eq!((w.count, w.live, w.about().undo.as_deref()), (0, 99 * 99 * 2 - 2, Some("Delete")));
        w.take(&[5, 8], How::Replace);
        assert_eq!(w.all_chosen(), [8]);
        w.go_to(0).unwrap();
        assert_eq!((w.all_chosen(), w.about().redo.as_deref()), (vec![5, 7], Some("Delete")));
        sound(&w);
        let all: Vec<u32> = (0..w.triangles.len() as u32).collect();
        w.take(&all, How::Add);
        assert!(w.delete().is_err(), "something has to stay");
    }
}
