//! Compares a scan with a model of how the thing should be: lays the two together by their
//! shape, measures how far each scanned point is from where it should be, and tells it in
//! numbers, in colours and on a page.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::both;
use crate::calibration::{mul, Vec3};
use crate::export;
use crate::finish::{minus, Cut, Finish, Holes};
use crate::frames::{Notes, Recording};
use crate::gpu::Card;
use crate::live::Joining;
use crate::make::Tree;
use crate::mesh::{direction, folded, position, Mesh};
use crate::parts::{next_version, Model, ASIDE};
use crate::picture::{self, Camera, Show};
use crate::planes::{cross, normalize};
use crate::refine::{self, Progress, STOPPED};
use crate::reference::{self, Reference, UNITS};
use crate::report::{Report, Table, LEFT, WIDE};
use crate::scan::{Scan, RANGE};
use crate::shape::Pair;
use crate::thing::{coarse, cube, Dot, Spot, Thing, FINE};
use crate::track::{dot, solve, Pose};

/// So many ways are looked at closely, so many are offered, and with so many scanned points.
const MOST: usize = 24;
const OFFERED: usize = 8;
const SAMPLES: usize = 30_000;
/// The scanned surface has to face about the same way as the reference it is compared with, so
/// that the two sides of a thin wall are not mixed up.
const SAME: f64 = 0.3;
/// Once it lies right, only the far side of a wall is left out. At a noisy spot the way the
/// scan faces says too little for more.
const OTHER: f64 = -0.3;
/// What counts as right, in mm, unless someone says otherwise: about what the scanner can tell.
pub const WITHIN: f64 = 0.2;
/// So many times the tolerance has the strongest colour.
pub const STRONGEST: f64 = 5.0;

/// How a reference can lie on the scan.
#[derive(Clone, Copy, Debug)]
pub struct Way {
    /// From the reference's space to the levelled one.
    pub place: Pose,
    /// The share of the scanned points that lie within 1 mm of it.
    pub near: f64,
    /// How far half of those are from it at most, in mm.
    pub apart: f64,
    /// The mean distance of all of them, where more than 1 mm counts as that. Flat faces that
    /// lie right do not hide others that are aside.
    off: f64,
    /// The share of the reference that is where the scanner saw nothing, and how firmly the
    /// shape holds it.
    against: f64,
    hold: f64,
    /// How large the reference is, as a share of what was scanned: no more than this can lie
    /// near it. At least `LITTLE_OF` and at most 1.
    part: f64,
}

/// A reference of a smaller part of the scan than this says too little by its shape.
const LITTLE_OF: f64 = 0.3;

fn part_of(reference: &Reference, points: &[Spot]) -> f64 {
    // Counted in cubes larger than the steps of a coarse scan, or it would seem smaller. Which
    // way the surface faces does not count: the triangles of a fine one face every way.
    let count = |spots: &[Spot]| spots.iter().map(|s| cube(s.at, 4.0 * FINE)).collect::<HashSet<_>>().len() as f64;
    (count(&reference.spots(FINE)) / count(points).max(1.0)).clamp(LITTLE_OF, 1.0)
}

impl Way {
    /// Why this cannot be trusted, if so. How far the scan is off is no reason up to 1 mm: that
    /// is what is to be measured.
    fn doubt(&self) -> Option<&'static str> {
        if self.near < 0.5 * self.part || self.against > 0.025 {
            Some("The reference does not lie on the scan well anywhere")
        } else if self.hold < 0.0005 {
            Some("The reference would fit just as well a little aside")
        } else {
            None
        }
    }

    fn json(&self) -> Value {
        json!({ "place": self.place.columns(), "near_share": round(self.near), "apart_mm": round(self.apart) })
    }
}

/// A reference, ready to look for the nearest place on it.
struct Surface<'a> {
    of: &'a Reference,
    tree: Tree<'a>,
    facing: Vec<Vec3>,
    /// Which points lie on a border, where the surface ends. A solid has none.
    border: Vec<bool>,
}

impl<'a> Surface<'a> {
    fn new(of: &'a Reference) -> Self {
        let facing = of.triangles.par_iter().map(|t| {
            let [a, b, c] = t.map(|i| of.points[i as usize]);
            normalize(cross(minus(b, a), minus(c, a)))
        });
        let tree = Tree::new(&of.points, &of.triangles);
        let mut border = vec![false; of.points.len()];
        if !of.closed {
            let mut sides: HashMap<[u32; 2], (u32, u32)> = HashMap::new();
            for (i, t) in of.triangles.iter().enumerate() {
                (0..3).for_each(|k| sides.entry([t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3])]).or_insert((0, i as u32)).0 += 1);
            }
            let lone: Vec<([u32; 2], u32)> = sides.into_iter().filter(|s| s.1.0 == 1).map(|(ends, (_, t))| (ends, t)).collect();
            // In files where triangles next to each other do not share their corners exactly, the
            // surface goes on all the same.
            let ends = lone.par_iter().filter(|(ends, own)| {
                let [a, b] = ends.map(|i| of.points[i as usize]);
                tree.closest(std::array::from_fn(|k| (a[k] + b[k]) / 2.0), 0.01, |t| t != *own).is_none()
            });
            ends.map(|e| e.0).collect::<Vec<_>>().into_iter().flatten().for_each(|i| border[i as usize] = true);
        }
        Surface { facing: facing.collect(), tree, border, of }
    }

    /// The surface ends here, and what was scanned goes on: there is nothing to compare it with.
    fn ends(&self, at: Vec3, t: u32) -> bool {
        let corners = self.of.triangles[t as usize];
        let on = corners.map(|i| self.border[i as usize]);
        let p = corners.map(|i| self.of.points[i as usize]);
        let length = |v: Vec3| dot(v, v).sqrt();
        (0..3).any(|k| {
            let (a, b) = (p[k], p[(k + 1) % 3]);
            let side = length(minus(b, a));
            // An inner side between two points of the border hardly matters.
            on[k] && length(minus(at, a)) < 1e-6 * (1.0 + side) || on[k] && on[(k + 1) % 3] && length(cross(minus(at, a), minus(b, a))) < 1e-6 * (1.0 + side) * side
        })
    }

    /// The nearest place that faces about the same way, and the triangle it is on.
    fn closest(&self, at: Vec3, facing: Vec3, most: f64, same: f64) -> Option<(Vec3, u32)> {
        self.tree.closest(at, most, |t| dot(self.facing[t as usize], facing) > same).map(|(_, at, t)| (at, t))
    }
}

/// The scanned points of the thing itself, in the levelled space.
pub fn points(m: &Model, thing: &Thing, level: &Pose) -> Vec<Spot> {
    let back = level.inverse();
    m.mesh().corners.par_iter().map(|c| spot(m, c)).filter(|s| thing.holds(back.apply(s.at))).collect()
}

fn spot(m: &Model, c: &crate::volume::Corner) -> Spot {
    Spot { at: m.level.apply(position(c, m.spacing)), facing: mul(&m.level.r, direction(c).map(f64::from)) }
}

fn few(points: &[Spot]) -> Vec<Spot> {
    points.iter().step_by(points.len().div_ceil(SAMPLES).max(1)).copied().collect()
}

/// Finds how the reference lies on the scan, the best way first, or why that cannot be told.
/// `level` takes the thing to the levelled space, where the points are.
pub fn ways(thing: &Thing, level: &Pose, points: &[Spot], reference: &Reference, progress: Progress) -> Result<Result<Vec<Way>, String>, String> {
    if !progress("Finding how the reference lies", 0.0) {
        return Err(STOPPED.into());
    }
    let model = Thing::made(coarse(&reference.spots(FINE), FINE), Vec::new(), None, Default::default());
    let part = part_of(reference, points);
    let size = sizes(points, reference);
    let pair = Pair::new(thing, &model);
    let fits = pair.places();
    if !progress("Finding how the reference lies", 0.6) {
        return Err(STOPPED.into());
    }
    if fits.is_empty() {
        return Ok(Err(format!("The reference does not fit anywhere. {size}")));
    }
    let surface = Surface::new(reference);
    let few = few(points);
    // How well they fit from afar counts only what lies within a quarter of a mm. That says
    // nothing about a part that is off by more all over, so all of them are laid on the exact
    // surface, with few points first.
    let fewer: Vec<Spot> = few.iter().step_by(10).copied().collect();
    let mut rough: Vec<(f64, usize)> = Vec::new();
    for (k, f) in fits.iter().take(MOST).enumerate() {
        if !progress("Finding how the reference lies", 0.6 + 0.01 * k as f64) {
            return Err(STOPPED.into());
        }
        rough.push((settle(&surface, &fewer, level.after(&f.pose), 2.0).off, k));
    }
    rough.sort_by(|a, b| a.0.total_cmp(&b.0));
    let least = 0.8 * (1.0 - rough[0].0);
    rough.retain(|w| 1.0 - w.0 >= least);
    let mut ways: Vec<Way> = Vec::new();
    for (i, (_, k)) in rough.iter().enumerate() {
        if !progress("Finding how the reference lies", 0.85 + 0.15 * i as f64 / rough.len() as f64) {
            return Err(STOPPED.into());
        }
        let f = &fits[*k];
        ways.push(Way { against: f.against, hold: f.hold, part, ..settle(&surface, &few, level.after(&f.pose), 2.0) });
    }
    let mut ways = judged(&pair, [thing, &model], level, &few, ways);
    if let Some(doubt) = ways[0].doubt() {
        return Ok(Err(format!("{doubt}. {size}")));
    }
    ways.retain(|w| w.doubt().is_none());
    Ok(Ok(ways))
}

/// From here on the shape of a detail holds it on a much larger reference. Below it may be the
/// roughness of a flat strip that could as well lie further along.
const FIRM: f64 = 0.01;

/// What of a reference lies around the scan, if that is the smaller part of it. Seen from the
/// middle of a large part, a detail of it always seems loose, and too few spots are near it to
/// tell what speaks against the place.
fn around(model: &Thing, place: &Pose, few: &[Spot]) -> Option<Thing> {
    let ends: [[f64; 2]; 3] = std::array::from_fn(|k| few.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |e, s| [e[0].min(s.at[k]), e[1].max(s.at[k])]));
    let more = 0.4 * ends.iter().map(|e| e[1] - e[0]).fold(0.0, f64::max);
    let near = |s: &&Spot| {
        let at = place.apply(s.at);
        (0..3).all(|k| at[k] > ends[k][0] - more && at[k] < ends[k][1] + more)
    };
    let spots: Vec<Spot> = model.spots.iter().filter(near).copied().collect();
    (!spots.is_empty() && spots.len() < model.spots.len() / 2).then(|| Thing::made(spots, Vec::new(), None, Default::default()))
}

/// Those that came to the same place are one, and each is judged by where it lies now, the best
/// first. Until then it has what spoke against the place it started from, which may have been
/// elsewhere: a mesh made from the scan itself was refused for that.
fn judged(pair: &Pair, things: [&Thing; 2], level: &Pose, few: &[Spot], mut ways: Vec<Way>) -> Vec<Way> {
    ways.sort_by(|a, b| a.off.total_cmp(&b.off));
    let apart = |a: &Way, b: &Way| few.iter().step_by(50).map(|s| minus(a.place.inverse().apply(s.at), b.place.inverse().apply(s.at))).map(|d| dot(d, d).sqrt()).fold(0.0, f64::max);
    let mut kept: Vec<Way> = Vec::new();
    for w in ways {
        if kept.iter().all(|k| apart(k, &w) > 1.0) {
            kept.push(w);
        }
    }
    for w in &mut kept {
        let there = level.inverse().after(&w.place);
        if let Some(f) = pair.at(there, FINE) {
            (w.against, w.hold) = (f.against, f.hold);
        }
        let Some(near) = around(things[1], &w.place, few) else { continue };
        if let Some(f) = Pair::new(things[0], &near).at(there, FINE) {
            w.against = f.against;
            if f.hold > FIRM {
                w.hold = f.hold;
            }
        }
    }
    kept
}

const TOO_MANY: &str = "The reference fits in more ways than can be told apart";

/// How large both are, as a wrong unit is what goes wrong most often.
fn sizes(points: &[Spot], reference: &Reference) -> String {
    let ends = points.iter().fold([[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]], |e, s| [std::array::from_fn(|k| e[0][k].min(s.at[k])), std::array::from_fn(|k| e[1][k].max(s.at[k]))]);
    let long = |v: Vec3| dot(v, v).sqrt();
    let (ours, theirs) = (if points.is_empty() { 0.0 } else { long(minus(ends[1], ends[0])) }, long(reference.size()));
    let times = ours / theirs.max(1e-9);
    let unit = if (0.2..5.0).contains(&times) || ours == 0.0 {
        String::new()
    } else {
        // The unit with which both would be about as large. It is said and never taken.
        let off = |f: f64| (times * reference.unit / f).ln().abs();
        match UNITS.iter().filter(|u| u.1 != reference.unit && off(u.1) < 1.5_f64.ln()).min_by(|a, b| off(a.1).total_cmp(&off(b.1))) {
            Some((name, _)) => format!(". Both would be about as large if one unit in its file is 1 {name}"),
            None => ". Is its file in another unit?".into(),
        }
    };
    format!("From corner to corner the scan is {ours:.0} mm and the reference {} mm{unit}", if theirs < 10.0 { format!("{theirs:.2}") } else { format!("{theirs:.0}") })
}

/// From a place that someone told, which may be some mm off.
fn told_by(points: &[Spot], reference: &Reference, place: Pose) -> Way {
    Way { part: part_of(reference, points), ..settle(&Surface::new(reference), &few(points), place, 6.0) }
}

/// Moves the reference until the scanned points lie on it. Points further off than nearly all
/// others, as where a dent is, count less and less, so that they show and do not pull.
fn settle(surface: &Surface, points: &[Spot], place: Pose, off: f64) -> Way {
    settled(surface, points, place, off, 60)
}

/// In no more than so many steps. With none it stays where it is, and this tells how it fits.
fn settled(surface: &Surface, points: &[Spot], place: Pose, off: f64, steps: usize) -> Way {
    // Here the points are moved over the reference, which is the same the other way round.
    let mut pose = place.inverse();
    let size = surface.of.size();
    let reach = (dot(size, size).sqrt() / 2.0).max(1.0);
    let meets = |pose: &Pose, gate: f64| -> Vec<(Vec3, Vec3, f64)> {
        points
            .par_iter()
            .filter_map(|s| {
                let (at, facing) = (pose.apply(s.at), mul(&pose.r, s.facing));
                let (on, t) = surface.closest(at, facing, gate, SAME).filter(|(on, t)| !surface.ends(*on, *t))?;
                let n = surface.facing[t as usize];
                Some((at, n, dot(minus(on, at), n)))
            })
            .collect()
    };
    let mut gate = off;
    for round in 0..steps {
        let found = meets(&pose, gate);
        if found.len() < 50 {
            break;
        }
        let pivot: Vec3 = std::array::from_fn(|k| found.iter().map(|f| f.0[k]).sum::<f64>() / found.len() as f64);
        let (mut m, mut r, mut all) = ([[0.0; 6]; 6], [0.0; 6], 0.0);
        for (at, n, d) in &found {
            let soft = (1.0 - (d / gate).powi(2)).max(0.0).powi(2);
            let turn = cross(minus(*at, pivot).map(|v| v / reach), *n);
            let row = [turn[0], turn[1], turn[2], n[0], n[1], n[2]];
            for i in 0..6 {
                (0..=i).for_each(|j| m[i][j] += soft * row[i] * row[j]);
                r[i] += soft * row[i] * d;
            }
            all += soft;
        }
        // What the shape does not hold stays where it is.
        (0..6).for_each(|i| m[i][i] += 1e-5 * all);
        let Some(step) = solve(&m, &r) else { break };
        pose = pose.moved(&step, pivot, reach);
        let moved = step.iter().map(|v| v.abs()).fold(0.0, f64::max);
        let mut far: Vec<f64> = found.iter().map(|f| f.2.abs()).collect();
        // Not by half of them: those may lie on faces that say nothing about one direction.
        let nearly = *far.select_nth_unstable_by(found.len() * 9 / 10, f64::total_cmp).1;
        let next = (3.0 * nearly).max(0.3).max(gate * 0.7).min(gate);
        if round > 5 && moved < 1e-5 && next > gate * 0.999 {
            break;
        }
        gate = next;
    }
    let mut far: Vec<f64> = meets(&pose, 1.0).iter().map(|f| f.2.abs()).collect();
    let n = points.len().max(1) as f64;
    let (near, off) = (far.len() as f64 / n, (far.iter().sum::<f64>() + n - far.len() as f64) / n);
    let apart = if far.is_empty() { 1.0 } else { let half = far.len() / 2; *far.select_nth_unstable_by(half, f64::total_cmp).1 };
    Way { place: pose.inverse(), near, apart, off, against: 0.0, hold: 1.0, part: 1.0 }
}

/// How a person or an agent says how the reference lies, when that was not clear.
#[derive(Clone)]
pub enum Told {
    /// One of the ways that were found.
    Way(usize),
    /// Places on the scan as it stands, and the same ones on the reference as in its file.
    Points(Vec<(Vec3, Vec3)>),
    /// Exactly there, by holes or faces named as datums: from the reference to the scan as it
    /// stands. Nothing is fitted any more.
    Datums(Pose),
}

/// What there is to do for a comparison.
#[derive(Clone)]
pub enum Ask {
    Open { file: PathBuf, unit: Option<f64>, within: f64 },
    Place(Told),
}

/// The scan as it is compared. What changes it makes the comparison a thing of the past.
#[derive(Clone, PartialEq)]
pub struct Basis {
    frames: usize,
    /// Not the same after a scan began anew.
    first: u64,
    asked: u64,
    cuts: Vec<Cut>,
    no_table: bool,
}

impl Basis {
    pub fn of(j: &Joining) -> Self {
        Basis { frames: j.frames, first: j.first, asked: j.asked, cuts: j.finish.cuts.clone(), no_table: j.finish.no_table }
    }

    #[cfg(test)]
    pub fn none() -> Self {
        Basis { frames: 0, first: 0, asked: 0, cuts: Vec::new(), no_table: false }
    }
}

/// Both sides of a comparison.
struct Sides {
    reference: Reference,
    model: Model,
    thing: Thing,
    points: Vec<Spot>,
    /// The two alone, for choosing the same places on both.
    alone: [Arc<Model>; 2],
}

/// A comparison that is going on.
#[derive(Clone)]
pub struct Comparing {
    pub file: PathBuf,
    pub basis: Basis,
    sides: Arc<Sides>,
    how: &'static str,
    /// Why it is not sure how the reference lies.
    pub why: Option<String>,
    /// What to bear in mind with the numbers.
    note: Option<&'static str>,
    ways: Vec<Way>,
    /// Both laid together in each of the ways, as long as one has to be chosen.
    drawn: Vec<Arc<Model>>,
    /// Which of them is looked at, then the scan alone and the reference alone.
    look: usize,
    pub within: f64,
    found: Option<Arc<Found>>,
    numbers: Value,
    colored: Option<Arc<Model>>,
    /// It is drawn in place of the model.
    pub shown: bool,
    /// The scan was put upright since, which leaves this behind.
    pub turned: bool,
    /// Where a person has put the scan, and the scan alone there. All is laid and measured as the
    /// program levelled it; only what is shown and told goes along.
    place: Pose,
    scan: Arc<Model>,
}

/// Another way has to be clearly worse for the best one to be sure.
fn open_between(best: &Way, other: &Way) -> bool {
    1.0 - other.off > 0.9 * (1.0 - best.off)
}

impl Comparing {
    /// Lays the reference on this model of the scan, which has nothing filled in, and measures.
    pub fn begin(model: Model, thing: Thing, file: &Path, unit: Option<f64>, within: f64, basis: Basis, progress: Progress) -> Result<Self, String> {
        if !progress("Reading the reference", 0.0) {
            return Err(STOPPED.into());
        }
        let reference = reference::read(file, unit, progress)?;
        if !progress("Finding how the reference lies", 0.0) {
            return Err(STOPPED.into());
        }
        let level = model.level;
        let points = points(&model, &thing, &level);
        if points.len() < 100 {
            return Err("There is too little of the scan to compare".into());
        }
        let found = ways(&thing, &level, &points, &reference, progress)?;
        let (why, mut ways) = match found {
            Ok(ways) => (None, ways),
            Err(why) => (Some(why), Vec::new()),
        };
        if let Some(best) = ways.first().copied() {
            ways.retain(|w| open_between(&best, w));
        }
        let why = why.or((ways.len() > OFFERED).then(|| TOO_MANY.into()));
        // Seen from few sides, hardly any place is known to be empty, and that is what tells a
        // wrong way.
        let why = why.or((1..5).contains(&basis.frames).then(|| "The scan has too few frames to tell how the reference lies".into()));
        if why.is_some() {
            ways.clear();
        }
        let note = thing.mixed().then_some("There may be other things among what was compared. Cut them away and compare again");
        let why = why.or((ways.len() > 1).then(|| "The reference fits in more than one way".into()));
        let alone = [Model::finished(Mesh { corners: model.mesh().corners.clone(), triangles: model.mesh().triangles.clone() }, model.spacing, level, ASIDE + next_version()), alone(&reference)].map(Arc::new);
        let drawn = if ways.len() > 1 {
            let side = (coarse(&points, 2.0 * FINE).len() as f64 / 60_000.0).sqrt().max(1.0) * FINE;
            let dots = |spots: &[Spot]| coarse(spots, side).into_iter().map(|s| Dot { at: s.at, facing: s.facing, color: None }).collect::<Vec<_>>();
            let (ours, theirs) = (dots(&points), dots(&reference.spots(side)));
            ways.iter().map(|w| both::drawing(&[(&ours, Pose::default(), Some([175; 3])), (&theirs, w.place, Some([70, 130, 230]))], side)).collect()
        } else {
            Vec::new()
        };
        let scan = alone[0].clone();
        let sides = Arc::new(Sides { reference, model, thing, points, alone });
        let c = Comparing { place: Pose::default(), scan, file: file.into(), basis, sides, how: "shape", why, note, ways, drawn, look: 0, within, found: None, numbers: Value::Null, colored: None, shown: true, turned: false };
        if c.why.is_none() { c.measured(progress) } else { Ok(c) }
    }

    /// The same with what someone told.
    pub fn placed(&self, told: &Told, progress: Progress) -> Result<Self, String> {
        if !progress("Laying the reference on the scan", 0.0) {
            return Err(STOPPED.into());
        }
        let mut c = self.clone();
        let (way, how) = match told {
            Told::Way(k) => (*self.ways.get(*k).ok_or("There is no such way")?, "chosen"),
            Told::Points(points) => {
                let back = self.place.inverse();
                let points: Vec<_> = points.iter().map(|(ours, theirs)| (back.apply(*ours), *theirs)).collect();
                (told_by(&self.sides.points, &self.sides.reference, both::by_points(&points)?), "points")
            }
            Told::Datums(place) => {
                let place = self.place.inverse().after(place);
                let s = &self.sides;
                (Way { place, part: part_of(&s.reference, &s.points), ..settled(&Surface::new(&s.reference), &few(&s.points), place, 6.0, 0) }, "datums")
            }
        };
        if way.near < 0.3 * way.part {
            return Err("The scan and the reference do not lie on each other there".into());
        }
        (c.ways, c.drawn, c.how, c.why, c.look, c.shown) = (vec![way], Vec::new(), how, None, 0, true);
        c.measured(progress)
    }

    fn measured(mut self, progress: Progress) -> Result<Self, String> {
        if !progress("Measuring how far it is", 0.5) {
            return Err(STOPPED.into());
        }
        let s = &self.sides;
        let found = Arc::new(measure(&s.model, &s.thing, &s.model.level, &s.reference, &self.ways[0].place)?);
        (self.numbers, self.colored) = (found.numbers(self.within), Some(self.there(found.model(self.within))));
        self.found = Some(found);
        Ok(self)
    }

    /// The same with another tolerance. Takes a moment.
    pub fn with(&self, within: f64) -> Self {
        let mut c = self.clone();
        c.within = within;
        if let Some(found) = &self.found {
            (c.numbers, c.colored) = (found.numbers(within), Some(c.there(found.model(within))));
        }
        c
    }

    /// A model as it was compared, where the scan is now.
    fn there(&self, model: Model) -> Arc<Model> {
        Arc::new(if self.place == Pose::default() { model } else { model.standing(&self.place) })
    }

    /// Goes where a person has put the scan. The reference alone stays as in its file.
    pub fn stand(&mut self, place: &Pose) {
        if self.place == *place {
            return;
        }
        self.place = *place;
        for m in self.drawn.iter_mut().chain(&mut self.colored).chain([&mut self.scan]) {
            *m = Arc::new(m.standing(place));
        }
    }

    /// The numbers and colours of the other one, looked at as this is.
    pub fn taking(&self, new: &Self) -> Self {
        let mut c = Comparing { look: self.look, shown: self.shown, turned: self.turned, ..new.clone() };
        c.stand(&self.place);
        c
    }

    /// Whether both are of the same comparison, and nothing was told since.
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.sides, &other.sides) && self.found.as_ref().map(Arc::as_ptr) == other.found.as_ref().map(Arc::as_ptr)
    }

    pub fn sure(&self) -> bool {
        self.found.is_some()
    }

    /// The reference and how it lies in the levelled space, once that is sure.
    pub fn laid(&self) -> Option<(&Reference, &Pose)> {
        self.found.as_ref().map(|_| (&self.sides.reference, &self.ways[0].place))
    }

    pub fn current(&self, j: &Joining) -> bool {
        !self.turned && self.basis == Basis::of(j)
    }

    pub fn ways(&self) -> &[Way] {
        &self.ways
    }

    /// What is drawn: the distances, one of the ways by its number, or one of the two alone.
    pub fn show(&mut self, what: &str) -> bool {
        let n = self.ways.len();
        let look = match what {
            "nothing" => {
                self.shown = false;
                return true;
            }
            "distance" => self.sure().then_some(0),
            "scan" => Some(n),
            "reference" => Some(n + 1),
            way => way.parse().ok().filter(|&i| i < n && !self.sure()),
        };
        if let Some(look) = look {
            (self.look, self.shown) = (look, true);
        }
        look.is_some()
    }

    pub fn model(&self) -> &Arc<Model> {
        match self.look.checked_sub(self.ways.len()) {
            Some(0) => &self.scan,
            Some(_) => &self.sides.alone[1],
            None => self.colored.as_ref().unwrap_or_else(|| &self.drawn[self.look]),
        }
    }

    pub fn json(&self, current: bool) -> Value {
        let n = self.ways.len();
        let look = if self.look >= n { json!(["scan", "reference"][(self.look - n).min(1)]) } else if self.sure() { json!("distance") } else { json!(self.look) };
        json!({
            "file": self.file.file_name().map(|n| n.to_string_lossy()), "current": current, "shown": self.shown && current,
            "sure": self.sure(), "how": self.how, "why": self.why, "note": self.note, "id": self.scan.version,
            "step": if self.sure() { "done" } else if self.look < n { "way" } else { "points" }, "look": look,
            "ways": self.ways.iter().map(|w| Way { place: self.place.after(&w.place), ..*w }.json()).collect::<Vec<_>>(),
            "within_mm": self.within, "result": placed(&self.numbers, &self.place),
        })
    }

    /// What was drawn on this version stands on the scan as it is.
    pub fn stands(&self, version: u64) -> bool {
        self.scan.version == version || self.colored.as_ref().is_some_and(|m| m.version == version)
    }

    /// The page to save, once it is sure.
    pub fn page(&self, scan: &str) -> Option<Result<Vec<u8>, String>> {
        self.pages(scan, &[])
    }

    /// The same, with what else was measured on the scan in tables after it.
    pub fn pages(&self, scan: &str, tables: &[Table]) -> Option<Result<Vec<u8>, String>> {
        let (title, mut told) = headline(&self.file, scan, self.within, self.how);
        told.extend(self.note.map(String::from));
        self.found.as_ref().map(|f| f.pages(self.within, self.how == "datums", &title, &told, tables, &self.place))
    }
}

/// The reference in even grey, as it stands in its file.
fn alone(r: &Reference) -> Model {
    // Each triangle with corners of its own has sharp edges. Large files go without.
    let sharp = r.triangles.len() < 500_000;
    let normal = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| r.points[i as usize]);
        cross(minus(b, a), minus(c, a))
    };
    let mut facing = vec![[0.0; 3]; if sharp { 0 } else { r.points.len() }];
    if !sharp {
        for t in &r.triangles {
            let n = normal(t);
            t.iter().for_each(|&i| (0..3).for_each(|k| facing[i as usize][k] += n[k]));
        }
    }
    let point = |p: Vec3, n: Vec3| (p.map(|v| v as f32), (folded(normalize(n).map(|v| v as f32)), 0xaf_afaf));
    let points: Vec<_> = if sharp { r.triangles.iter().flat_map(|t| t.map(|i| point(r.points[i as usize], normal(t)))).collect() } else { r.points.iter().zip(&facing).map(|(p, n)| point(*p, *n)).collect() };
    let (corners, spacing, [low, _]) = crate::exstar::gridded(&points, 0.1);
    let triangles = if sharp { (0..r.triangles.len() as u32).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect() } else { r.triangles.clone() };
    Model::finished(Mesh { corners, triangles }, spacing, Pose { t: low.map(f64::from), ..Pose::default() }, ASIDE + next_version())
}

/// How far a scan is from its reference, point by point.
pub struct Found {
    /// The thing alone, without what it stood on.
    mesh: Mesh,
    spacing: f64,
    level: Pose,
    /// Of each point, in mm: outside the reference above 0, inside below. Infinite where there
    /// is nothing of it within `reach`.
    off: Vec<f32>,
    /// The same as the points around it say, without single ones that are noise.
    calm: Vec<f32>,
    reach: f64,
    /// The share of the reference that was scanned.
    covered: f64,
}

/// The cube and the way it faces.
type Side = ([i32; 3], u8);

fn side(at: Vec3, facing: Vec3, size: f64) -> Side {
    let most = (0..3).max_by(|&a, &b| facing[a].abs().total_cmp(&facing[b].abs())).unwrap_or(0);
    (cube(at, size), most as u8 * 2 + u8::from(facing[most] < 0.0))
}

/// Measures every point of the thing in this model.
pub fn measure(m: &Model, thing: &Thing, level: &Pose, reference: &Reference, place: &Pose) -> Result<Found, String> {
    let (into, back) = (place.inverse(), level.inverse());
    let surface = Surface::new(reference);
    let size = reference.size();
    let reach = (size.into_iter().fold(0.0, f64::max) / 20.0).clamp(5.0, 50.0);
    // Left out, too far, or how far and where on the reference.
    enum At {
        Out,
        Far,
        On(f32, Side),
    }
    let grain = 1.5 * m.spacing.max(1.0);
    let all: Vec<At> = m.mesh().corners.par_iter().map(|c| {
        let s = spot(m, c);
        if !thing.holds(back.apply(s.at)) {
            return At::Out;
        }
        let (at, facing) = (into.apply(s.at), mul(&into.r, s.facing));
        let Some((on, t)) = surface.closest(at, facing, reach, OTHER) else { return At::Far };
        let d = minus(at, on);
        if dot(d, d) > 0.01 && surface.ends(on, t) {
            return At::Far;
        }
        let n = surface.facing[t as usize];
        // At an edge the way the triangle faces says little; the scan's own says which side.
        let far = dot(d, d).sqrt().copysign(dot(d, n) + dot(d, facing));
        At::On(far as f32, side(on, n, grain))
    }).collect();
    let seen: HashSet<Side> = all.iter().filter_map(|a| if let At::On(_, s) = a { Some(*s) } else { None }).collect();
    let spots = reference.spots(FINE);
    let there = spots.par_iter().filter(|s| {
        let (c, way) = side(s.at, s.facing, grain);
        (0..27).any(|k| seen.contains(&([c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1], way)))
    }).count();
    let mut number = vec![u32::MAX; all.len()];
    let (mut corners, mut off) = (Vec::new(), Vec::new());
    for (i, a) in all.iter().enumerate() {
        let far = match a {
            At::Out => continue,
            At::Far => f32::INFINITY,
            At::On(far, _) => *far,
        };
        number[i] = corners.len() as u32;
        corners.push(m.mesh().corners[i]);
        off.push(far);
    }
    if !off.iter().any(|f| f.is_finite()) {
        return Err("Nothing of the scan lies near the reference".into());
    }
    let triangles: Vec<[u32; 3]> = m.mesh().triangles.iter().map(|t| t.map(|i| number[i as usize])).filter(|t| !t.contains(&u32::MAX)).collect();
    lone_bits(&triangles, &mut off);
    let calm = calmed(&triangles, &off);
    Ok(Found { mesh: Mesh { corners, triangles }, spacing: m.spacing, level: m.level, off, calm, reach, covered: there as f64 / spots.len().max(1) as f64 })
}

/// The one that stands for all that are joined with this one.
fn root(of: &mut [u32], mut i: u32) -> u32 {
    while of[i as usize] != i {
        of[i as usize] = of[of[i as usize] as usize];
        i = of[i as usize];
    }
    i
}

/// Where the reference ends and the scan goes on, some points beyond find another side of the
/// reference nearby. They are bits among points with nothing to compare them with, and lie
/// nowhere on the reference: there is nothing to compare these with either.
fn lone_bits(triangles: &[[u32; 3]], off: &mut [f32]) {
    let mut of: Vec<u32> = (0..off.len() as u32).collect();
    for t in triangles {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            if off[a as usize].is_finite() && off[b as usize].is_finite() {
                let (a, b) = (root(&mut of, a), root(&mut of, b));
                of[a as usize] = b;
            }
        }
    }
    // How many points each has, how near it comes, and whether it ends where nothing is compared.
    let mut bits = vec![(0_u32, f32::INFINITY, false); off.len()];
    for i in 0..off.len() {
        let bit = &mut bits[root(&mut of, i as u32) as usize];
        (bit.0, bit.1) = (bit.0 + u32::from(off[i].is_finite()), bit.1.min(off[i].abs()));
    }
    for t in triangles.iter().filter(|t| t.iter().any(|&i| off[i as usize].is_infinite())) {
        t.iter().for_each(|&i| bits[root(&mut of, i) as usize].2 = true);
    }
    let most = bits.iter().map(|b| b.0).max().unwrap_or(0);
    for i in 0..off.len() {
        let (count, least, ends) = bits[root(&mut of, i as u32) as usize];
        if ends && least > 1.0 && count < most {
            off[i] = f32::INFINITY;
        }
    }
}

/// For each point the middle one of its own value and those of the points it has an edge with.
fn calmed(triangles: &[[u32; 3]], off: &[f32]) -> Vec<f32> {
    let mut edges: Vec<(u32, u32)> = triangles.par_iter().flat_map_iter(|&[a, b, c]| [(a, b), (b, a), (b, c), (c, b), (c, a), (a, c)]).collect();
    edges.par_sort_unstable();
    edges.dedup();
    let mut calm = vec![f32::INFINITY; off.len()];
    for around in edges.chunk_by(|a, b| a.0 == b.0) {
        let i = around[0].0 as usize;
        let mut near: Vec<f32> = around.iter().map(|e| off[e.1 as usize]).chain([off[i]]).filter(|f| f.is_finite()).collect();
        // Two alone do not say which of them is right.
        if off[i].is_finite() && near.len() > 2 {
            near.sort_unstable_by(f32::total_cmp);
            let [low, high] = [near[(near.len() - 1) / 2], near[near.len() / 2]];
            calm[i] = if low.abs() < high.abs() { low } else { high };
        }
    }
    calm
}

/// Red where there is too much, blue where too little is, grey where it is right.
fn color(off: f64, within: f64) -> [u8; 3] {
    const RIGHT: Vec3 = [206.0, 208.0, 204.0];
    const MUCH: [Vec3; 3] = [[250.0, 205.0, 120.0], [238.0, 120.0, 60.0], [165.0, 20.0, 35.0]];
    const LITTLE: [Vec3; 3] = [[150.0, 210.0, 240.0], [65.0, 135.0, 215.0], [25.0, 45.0, 140.0]];
    if !off.is_finite() {
        return [92, 92, 98];
    }
    if off.abs() <= within {
        return RIGHT.map(|v| v as u8);
    }
    let t = ((off.abs() / within.max(1e-9) - 1.0) / (STRONGEST - 1.0)).min(1.0) * 2.0;
    let way = if off > 0.0 { MUCH } else { LITTLE };
    let k = (t as usize).min(1);
    std::array::from_fn(|i| (way[k][i] + (way[k + 1][i] - way[k][i]) * (t - k as f64)) as u8)
}

/// The numbers, with the places they name where the scan was put.
fn placed(numbers: &Value, place: &Pose) -> Value {
    // There are none while it is not sure, and asking for one would make some.
    if numbers.is_null() {
        return Value::Null;
    }
    let mut n = numbers.clone();
    for end in ["outside_at", "inside_at"] {
        if let Some(at) = crate::frames::numbers::<3>(&n[end]) {
            n[end] = json!(place.apply(at).map(round));
        }
    }
    for spot in n["places"].as_array_mut().into_iter().flatten() {
        if let (Some(at), Some(facing)) = (crate::frames::numbers::<3>(&spot["at"]), crate::frames::numbers::<3>(&spot["facing"])) {
            spot["at"] = json!(place.apply(at).map(round));
            spot["facing"] = json!(mul(&place.r, facing).map(round));
        }
    }
    n
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

impl Found {
    /// The thing with its distances as colours.
    pub fn model(&self, within: f64) -> Model {
        let corners = self.mesh.corners.iter().zip(&self.off).map(|(c, off)| {
            let [r, g, b] = color(f64::from(*off), within).map(u32::from);
            [c[0], c[1], c[2] & 0xff00_0000 | r | g << 8 | b << 16, c[3]]
        }).collect();
        Model::finished(Mesh { corners, triangles: self.mesh.triangles.clone() }, self.spacing, self.level, ASIDE + next_version())
    }

    fn at(&self, i: usize) -> Vec3 {
        self.level.apply(position(&self.mesh.corners[i], self.spacing))
    }

    /// The places that are further off than that, the furthest first, and how many there are.
    /// Points next to each other on the same side belong to one place. A few alone are noise.
    fn places(&self, within: f64) -> (Vec<Value>, usize) {
        const TOLD: usize = 10;
        const FEW: usize = 6;
        let way = |i: u32| {
            let f = f64::from(self.calm[i as usize]);
            if f.is_finite() && f.abs() > within { f.signum() as i8 } else { 0 }
        };
        let mut of: Vec<u32> = (0..self.calm.len() as u32).collect();
        for t in &self.mesh.triangles {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                if way(a) != 0 && way(a) == way(b) {
                    let (a, b) = (root(&mut of, a), root(&mut of, b));
                    of[a as usize] = b;
                }
            }
        }
        let mut all: HashMap<u32, (Vec<u32>, f64)> = HashMap::new();
        for i in (0..of.len() as u32).filter(|i| way(*i) != 0) {
            all.entry(root(&mut of, i)).or_default().0.push(i);
        }
        all.retain(|_, place| place.0.len() >= FEW);
        for t in self.mesh.triangles.iter().filter(|t| way(t[0]) != 0 && way(t[0]) == way(t[1]) && way(t[0]) == way(t[2])) {
            if let Some(place) = all.get_mut(&root(&mut of, t[0])) {
                let [a, b, c] = t.map(|i| self.at(i as usize));
                let n = cross(minus(b, a), minus(c, a));
                place.1 += dot(n, n).sqrt() / 2.0;
            }
        }
        let far = |i: u32| f64::from(self.calm[i as usize]);
        let mut found: Vec<(u32, Vec<u32>, f64)> = all.into_values().filter_map(|(points, area)| Some((points.iter().copied().max_by(|a, b| far(*a).abs().total_cmp(&far(*b).abs()))?, points, area))).collect();
        // Of equal ones the same is always first.
        found.sort_by(|a, b| far(b.0).abs().total_cmp(&far(a.0).abs()).then(a.0.cmp(&b.0)));
        let told = found.iter().take(TOLD).map(|(deepest, points, area)| {
            // From one end to the other: the furthest from any point is an end.
            let from = |p: Vec3| points.iter().map(|i| self.at(*i as usize)).map(|q| (dot(minus(q, p), minus(q, p)).sqrt(), q)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((0.0, p));
            let at = self.at(*deepest as usize);
            json!({ "off_mm": round(far(*deepest)), "at": at.map(round), "facing": mul(&self.level.r, direction(&self.mesh.corners[*deepest as usize]).map(f64::from)).map(round), "across_mm": round(from(from(at).1).0), "area_mm2": round(*area) })
        }).collect();
        (told, found.len())
    }

    /// What there is to say about it. All in mm.
    pub fn numbers(&self, within: f64) -> Value {
        let known = || self.off.iter().enumerate().filter(|f| f.1.is_finite()).map(|(i, f)| (i, f64::from(*f)));
        let mut far: Vec<f64> = known().map(|f| f.1.abs()).collect();
        far.par_sort_unstable_by(f64::total_cmp);
        let n = far.len() as f64;
        let at = |share: f64| far[((n - 1.0) * share) as usize];
        // The furthest that the points around it confirm.
        let calm = || self.calm.iter().enumerate().filter(|f| f.1.is_finite()).map(|(i, f)| (i, f64::from(*f)));
        let end = |way: f64| calm().max_by(|a, b| (a.1 * way).total_cmp(&(b.1 * way))).filter(|f| f.1 * way > 0.0).map(|(i, f)| (round(f), self.at(i).map(round)));
        let (outside, inside) = (end(1.0), end(-1.0));
        let (places, count) = self.places(within);
        json!({
            "within_mm": within,
            "within_share": round(far.partition_point(|f| *f <= within) as f64 / n),
            "half_mm": round(at(0.5)), "most_mm": round(at(0.95)), "worst_mm": round(calm().map(|f| f.1.abs()).fold(0.0, f64::max)),
            "mean_mm": round(known().map(|f| f.1).sum::<f64>() / n),
            "outside_mm": outside.map_or(0.0, |e| e.0), "outside_at": outside.map(|e| e.1),
            "inside_mm": inside.map_or(0.0, |e| e.0), "inside_at": inside.map(|e| e.1),
            "places": places, "places_count": count,
            "points": far.len(),
            "reach_mm": round(self.reach),
            "beyond_share": round(1.0 - n / self.off.len() as f64),
            "seen_share": round(self.covered),
        })
    }

    /// How many points are how far off, in steps of the tolerance's tenth, as shares.
    fn heap(&self, within: f64, steps: usize) -> Vec<f64> {
        let mut heap = vec![0.0; steps];
        let (most, mut all) = (STRONGEST * within, 0.0);
        for f in self.off.iter().filter(|f| f.is_finite()) {
            let k = ((f64::from(*f) / most + 1.0) / 2.0 * steps as f64).clamp(0.0, steps as f64 - 1.0);
            heap[k as usize] += 1.0;
            all += 1.0;
        }
        heap.iter().map(|h| h / all).collect()
    }

    /// The two sides to look from that show most of it, those with something wrong first.
    fn sides(&self, within: f64, place: &Pose) -> [(f64, f64); 2] {
        let every = self.off.len() / 20_000 + 1;
        let some: Vec<(Vec3, f64)> = self.mesh.corners.iter().zip(&self.off).step_by(every).filter(|s| s.1.is_finite()).map(|(c, f)| (mul(&place.r, mul(&self.level.r, direction(c).map(f64::from))), 1.0 + 2.0 * f64::from(f.abs()) / within.max(1e-9))).map(|(n, w)| (n, w.min(10.0))).collect();
        let from: Vec<(f64, f64)> = [-25.0, 25.0, 60.0].into_iter().flat_map(|pitch| (0..8).map(move |k| (f64::from(k) * 45.0 + 20.0, pitch))).collect();
        let shows = |(yaw, pitch): (f64, f64), n: Vec3| (-dot(Camera::new(yaw, pitch, [1, 1]).forward, n)).max(0.0);
        let best = |but: Option<(f64, f64)>| {
            let score = |side: (f64, f64)| some.iter().map(|(n, w)| w * shows(side, *n) * if but.is_some_and(|b| shows(b, *n) > 0.25) { 0.1 } else { 1.0 }).sum::<f64>();
            from.iter().copied().map(|side| (score(side), side)).max_by(|a, b| a.0.total_cmp(&b.0)).map_or((20.0, 25.0), |b| b.1)
        };
        let first = best(None);
        [first, best(Some(first))]
    }

    /// A page with the numbers and two views, as PDF, and after it the places that are too far
    /// off and these tables. `told` is what it says below the title, `datums` that the
    /// reference lies by datums.
    pub fn pages(&self, within: f64, datums: bool, title: &str, told: &[String], tables: &[Table], place: &Pose) -> Result<Vec<u8>, String> {
        let model = self.model(within).standing(place);
        let views = self.sides(within, place).map(|(yaw, pitch)| picture::model(&model, Camera::new(yaw, pitch, [1100, 960]), None, None, Show::Scale));
        let mut page = Report::new(title);
        for (k, view) in views.into_iter().enumerate() {
            let view = view?;
            let mut out = Vec::new();
            let mut encoder = jpeg_encoder::Encoder::new(&mut out, 90);
            encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
            encoder.encode(&view.rgb, view.camera.size[0] as u16, view.camera.size[1] as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| format!("The picture could not be made: {e}"))?;
            // They take 89 x 77.7 mm each.
            page.image(view.camera.size, out, [15.0 + 91.0 * k as f64, 63.0, 89.0, 89.0 * 960.0 / 1100.0]);
        }
        let n = placed(&self.numbers(within), place);
        let number = |name: &str| n[name].as_f64().unwrap_or_default();
        let share = |v: f64| format!("{:.1} %", v * 100.0);
        page.lines(told, 3.4);
        let end = |name: &str| format!("{:+.2} mm", number(name));
        let big = [
            (share(number("within_share")), format!("within {within} mm")),
            (format!("{:.2} mm", number("half_mm")), "half is closer than".into()),
            (format!("{:.2} mm", number("most_mm")), "95 % is closer than".into()),
            (end("outside_mm"), "furthest outside".into()),
            (end("inside_mm"), "furthest inside".into()),
        ];
        for (k, (value, name)) in big.iter().enumerate() {
            let x = 15.0 + 36.5 * k as f64;
            page.text(x, 52.0, 5.4, true, value);
            page.text(x, 57.0, 3.0, false, name);
        }
        // How many points are how far off, in the colours of the views, which makes it their scale.
        const STEPS: usize = 100;
        let heap = self.heap(within, STEPS);
        let most = heap.iter().copied().fold(1e-9, f64::max);
        let (left, bottom, wide, high) = (LEFT, 207.0, WIDE, 42.0);
        for (k, share) in heap.iter().enumerate() {
            let off = ((k as f64 + 0.5) / STEPS as f64 * 2.0 - 1.0) * STRONGEST * within;
            let step = wide / STEPS as f64;
            let fill = color(off, within);
            if *share > 0.0 {
                let h = (share / most * high).max(0.3);
                page.fill([left + k as f64 * step, bottom - h, step, h], fill);
            }
            page.fill([left + k as f64 * step, bottom + 1.0, step, 3.0], fill);
        }
        for k in -(STRONGEST as i32)..=STRONGEST as i32 {
            let x = left + wide * (f64::from(k) / STRONGEST + 1.0) / 2.0;
            page.fill([x - 0.1, bottom + 4.0, 0.2, 1.2], [90; 3]);
            let off = f64::from(k) * within;
            // About in the middle below the line.
            let words = if k == 0 { "0".into() } else { format!("{off:+.2}") };
            page.text(x - 0.9 * words.len() as f64, bottom + 9.0, 3.2, false, &words);
        }
        page.text(left, bottom + 14.5, 3.0, false, "mm from the reference: blue lies inside it, red outside, grey within the tolerance. The ends also hold what is further off.");
        let mut lines = vec![
            format!("{} scanned points were compared, each with the nearest place of the reference that faces about the same way.", number("points")),
            format!("{} of the reference was scanned. What is missing there is in none of the numbers.", share(number("seen_share"))),
        ];
        if number("beyond_share") > 0.0005 {
            lines.push(format!("{} of the scan has nothing of the reference within {} mm, or lies past its border. It is dark in the views and in none of the numbers.", share(number("beyond_share")), number("reach_mm")));
        }
        for end in ["outside", "inside"] {
            if let (mm, Some([x, y, z])) = (number(&format!("{end}_mm")), n[format!("{end}_at")].as_array().map(|a| [0, 1, 2].map(|k| a[k].as_f64().unwrap_or_default()))) {
                lines.push(format!("Furthest {end}: {mm:+.2} mm at x {x:.1}, y {y:.1}, z {z:.1} mm of the model."));
            }
        }
        if datums {
            lines.push("The reference lies on the scan by the holes or faces that were named as datums, not where most of it fits best.".into());
        } else {
            lines.push("The reference was laid on the scan so that most of it fits best, not by holes or faces named as a datum.".into());
            lines.push("Of something scanned mostly from one side an even error can stay hidden: fitting the two takes it for a shift.".into());
        }
        for (k, line) in lines.iter().enumerate() {
            page.text(left, 232.0 + 5.0 * k as f64, 3.2, false, line);
        }
        page.end_page();
        if let Some(places) = listed(&n, within) {
            page.table(&places);
        }
        for t in tables {
            page.table(t);
        }
        Ok(page.pdf())
    }
}

/// The places that are too far off, if there are any, as on the scan: the worst is number 1.
fn listed(n: &Value, within: f64) -> Option<Table> {
    let places = n["places"].as_array().filter(|p| !p.is_empty())?;
    let mm = |v: &Value, signs: usize| format!("{:.signs$}", v.as_f64().unwrap_or_default());
    let rows = places.iter().enumerate().map(|(k, p)| {
        let at = |i: usize| mm(&p["at"][i], 1);
        (vec![(k + 1).to_string(), format!("{:+.2}", p["off_mm"].as_f64().unwrap_or_default()), mm(&p["across_mm"], 1), mm(&p["area_mm2"], 1), at(0), at(1), at(2)], None)
    });
    let count = n["places_count"].as_u64().unwrap_or_default() as usize;
    let more = if count > places.len() { format!(" These are the worst of {count}.") } else { String::new() };
    Some(Table {
        title: format!("Places further off than {within} mm"),
        head: ["No.", "Off, mm", "Across, mm", "Area, mm\u{b2}", "x", "y", "z"].map(String::from).to_vec(),
        rows: rows.collect(),
        note: format!("+ is outside the reference, - inside. x, y and z say where it is furthest off, in mm of the model.{more}"),
    })
}

/// The same pages without a comparison: only the lines and the tables.
pub fn tables(title: &str, told: &[String], tables: &[Table]) -> Vec<u8> {
    let mut page = Report::new(title);
    page.lines(told, 3.4);
    tables.iter().for_each(|t| page.table(t));
    page.pdf()
}

/// What stands below the title of a page.
fn headline(reference: &Path, scan: &str, within: f64, how: &str) -> (String, Vec<String>) {
    let name = reference.file_name().unwrap_or_default().to_string_lossy();
    let how = match how {
        "chosen" => "How the reference lies was chosen by hand from several ways.",
        "points" => "Where the reference lies was told by places chosen on both, then made exact.",
        _ => "",
    };
    (format!("Compared with {name}"), vec![format!("Scan: {scan}"), format!("Tolerance: {within} mm to either side. {how}")])
}

/// Offline: compares a saved scan, which stays as it is, with a reference.
pub fn run(dir: &Path, file: &Path, unit: Option<f64>, within: f64, out: Option<&Path>) -> Result<Value, String> {
    if let Some(out) = out {
        if !out.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
            return Err("the page's name must end in .pdf".into());
        }
        if out.exists() {
            return Err(format!("{} is there already", out.display()));
        }
    }
    let recording = Recording::open(dir)?;
    let mut notes = Notes::load(dir)?;
    let card = Card::open().map_err(|e| format!("this needs a graphics card: {e}"))?;
    let spacing = notes.spacing.unwrap_or(1.0);
    let mut scan = Scan::new(&card, spacing)?;
    scan.range = notes.range.unwrap_or(RANGE);
    let mut progress = |_: &'static str, _: f64| true;
    refine::rebuild(&mut scan, &recording, &mut notes, spacing, &mut progress)?;
    let m = bare(&mut scan, &Finish::from_json(&notes.finish))?;
    let frames = scan.frames;
    drop(scan);
    let started = Instant::now();
    let thing = Thing::of(&recording, &notes, &mut progress)?;
    let basis = Basis { frames, first: 0, asked: 0, cuts: Vec::new(), no_table: false };
    let compared = Comparing::begin(m, thing, file, unit, within, basis, &mut progress)?;
    let mut told = compared.json(true);
    told["seconds"] = json!(round(started.elapsed().as_secs_f64()));
    if let Some(out) = out {
        let scan = dir.file_name().unwrap_or_default().to_string_lossy();
        let page = compared.page(&scan).ok_or_else(|| format!("{}. Without knowing how it lies there is no page to save", compared.why.as_deref().unwrap_or_default()))??;
        export::put(&[(out.into(), &page)], false).map_err(|(f, e)| format!("{}: {}", f.display(), e.map_or("is there already".into(), |e| e.to_string())))?;
        told["file"] = json!(out);
    }
    Ok(told)
}

/// The scan as it was scanned: without what is cut away, and with nothing filled in.
pub fn bare(scan: &mut Scan, finish: &Finish) -> Result<Model, String> {
    let finish = Finish { holes: Holes::Keep, points: false, ..finish.clone() };
    Ok(Model::finished(finish.build(scan.corners()?, scan.spacing(), &scan.level, scan.table), scan.spacing(), scan.level, next_version()))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::volume::PARTS;

    /// A block of 60 x 40 x 20 mm with a step on it, so that it fits in one way only. Every face
    /// is made of squares of 1 mm.
    fn steps() -> Reference {
        block(32)
    }

    /// With the step up to `top`; without one it fits in four ways.
    fn block(top: i32) -> Reference {
        let filled = |p: [i32; 3]| (0..60).contains(&p[0]) && (0..40).contains(&p[1]) && p[2] >= 0 && p[2] < if p[0] < 25 && p[1] < 15 { top } else { 20 };
        let (mut points, mut triangles) = (Vec::new(), Vec::new());
        for i in 0..60 * 40 * 32 {
            let at = [i % 60, i / 60 % 40, i / 2400];
            for (axis, way) in (0..3).flat_map(|a| [(a, 0), (a, 1)]) {
                let mut next = at;
                next[axis] += way * 2 - 1;
                if !filled(at) || filled(next) {
                    continue;
                }
                let corner = |u: i32, v: i32| -> Vec3 {
                    let mut p = at;
                    p[axis] += way;
                    p[(axis + 1) % 3] += u;
                    p[(axis + 2) % 3] += v;
                    p.map(f64::from)
                };
                let first = points.len() as u32;
                points.extend([corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1)]);
                let [a, b, c, d] = [0, 1, 2, 3].map(|k| first + k);
                triangles.extend(if way == 1 { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] });
            }
        }
        Reference::new(points, triangles, 1.0).unwrap()
    }

    /// As if scanned: in the middle of a grid of half a millimetre, `dent` moves places.
    fn scanned(r: &Reference, dent: impl Fn(Vec3) -> f64) -> Model {
        let spacing = 0.5;
        let mut facing = vec![[0.0; 3]; r.points.len()];
        for t in &r.triangles {
            let [a, b, c] = t.map(|i| r.points[i as usize]);
            let n = cross(minus(b, a), minus(c, a));
            t.iter().for_each(|&i| facing[i as usize] = std::array::from_fn(|k| facing[i as usize][k] + n[k]));
        }
        let corners = r.points.iter().zip(&facing).map(|(p, n)| {
            let n = normalize(*n);
            let d = dent(*p);
            let g: [u32; 3] = std::array::from_fn(|k| ((p[k] + n[k] * d + 60.0) / spacing * PARTS as f64).round() as u32);
            [g[0] | g[1] << 16, g[2] | folded(n.map(|v| v as f32)) << 16, 0x80_8080, 40]
        }).collect();
        Model::finished(Mesh { corners, triangles: r.triangles.clone() }, spacing, Pose { t: [-60.0; 3], ..Pose::default() }, 1)
    }

    /// All of a model as the thing, in the space of its grid.
    fn whole(m: &Model) -> Thing {
        let spots: Vec<Spot> = m.mesh().corners.iter().map(|c| Spot { at: position(c, m.spacing), facing: direction(c).map(f64::from) }).collect();
        Thing::made(coarse(&spots, FINE), Vec::new(), None, Default::default())
    }

    fn turned() -> Pose {
        Pose { r: crate::depth::rotation([0.7, -1.1, 2.0]), t: [130.0, -45.0, 300.0] }
    }

    fn known(r: &Reference, place: &Pose) -> Reference {
        let back = place.inverse();
        Reference { points: r.points.iter().map(|p| back.apply(*p)).collect(), ..r.clone() }
    }

    /// Any surface moved by this as a file.
    pub fn saved(r: &Reference, place: &Pose, name: &str) -> PathBuf {
        let file = std::env::temp_dir().join(format!("einstar-compare-{}-{name}.stl", std::process::id()));
        let back = place.inverse();
        let mut out = vec![0; 80];
        out.extend((r.triangles.len() as u32).to_le_bytes());
        for t in &r.triangles {
            out.extend([0; 12]);
            t.iter().flat_map(|&i| back.apply(r.points[i as usize])).for_each(|v| out.extend((v as f32).to_le_bytes()));
            out.extend([0; 2]);
        }
        std::fs::write(&file, out).unwrap();
        file
    }

    /// A block with a dent, compared with one without.
    pub fn compared(top: i32, basis: Basis) -> Comparing {
        let r = block(top);
        let m = scanned(&r, |p| -1.0 * (1.0 - dot(minus(p, [60.0, 20.0, 10.0]), minus(p, [60.0, 20.0, 10.0])) / 64.0).max(0.0));
        let file = saved(&r, &turned(), &format!("block {top} {}", next_version()));
        let thing = whole(&m);
        let c = Comparing::begin(m, thing, &file, None, 0.1, nothing(), &mut |_, _| true).unwrap();
        std::fs::remove_file(file).unwrap();
        Comparing { basis, ..c }
    }

    /// One that is sure, with this reference lying so, for what only reads where it lies.
    pub fn exchanged(reference: Reference, place: Pose, basis: Basis) -> Comparing {
        let mut c = compared(32, basis);
        Arc::get_mut(&mut c.sides).unwrap().reference = reference;
        c.ways[0].place = place;
        c
    }

    fn nothing() -> Basis {
        Basis { frames: 0, first: 0, asked: 0, cuts: Vec::new(), no_table: false }
    }

    #[test]
    fn it_asks_when_it_is_not_sure_and_goes_on_with_the_answer() {
        let mut go = |_: &'static str, _: f64| true;
        let sure = compared(32, nothing());
        let told = sure.json(true);
        println!("{told:#}");
        assert!(told["sure"] == true && told["step"] == "done" && told["look"] == "distance" && told["why"].is_null() && told["shown"] == true);
        assert!((told["result"]["inside_mm"].as_f64().unwrap() + 1.0).abs() < 0.05);
        assert_eq!(sure.with(0.5).json(true)["result"]["within_mm"], 0.5);
        // The dent is one place, and there is no other.
        let (places, inside) = (&told["result"]["places"], &told["result"]["inside_mm"]);
        assert!(told["result"]["places_count"] == 1 && places[0]["off_mm"] == *inside && places[0]["at"] == told["result"]["inside_at"]);
        assert!(places[0]["across_mm"].as_f64().unwrap() > 1.0 && places[0]["area_mm2"].as_f64().unwrap() > 0.5);
        assert!(sure.with(5.0).json(true)["result"]["places"].as_array().unwrap().is_empty());

        // A plain block fits just as well turned round, so there are no numbers yet.
        let mut plain = compared(20, nothing());
        let told = plain.json(true);
        println!("{told:#}");
        assert!(told["sure"] == false && told["result"].is_null() && told["step"] == "way" && told["why"].as_str().unwrap().contains("more than one way") && plain.page("x").is_none());
        assert_eq!(told["ways"].as_array().unwrap().len(), 4);
        assert!(plain.show("3") && plain.json(true)["look"] == 3 && !plain.show("4") && !plain.show("distance"));
        let drawn = plain.model().version;
        assert!(plain.show("scan") && plain.json(true)["step"] == "points" && plain.model().version != drawn && plain.model().triangles > 1000);
        assert!(plain.show("reference") && plain.model().triangles > 1000);
        assert!(plain.placed(&Told::Way(4), &mut go).is_err());
        let chosen = plain.placed(&Told::Way(2), &mut go).unwrap();
        assert!(chosen.sure() && chosen.json(true)["how"] == "chosen" && chosen.page("x").is_some() && !chosen.same(&plain));
        // Three places, each a little off; the exact place comes from the surfaces.
        let back = turned().inverse();
        let pairs: Vec<_> = [[60.0, 0.0, 0.0], [0.0, 40.0, 0.0], [0.0, 0.0, 20.0]].into_iter().enumerate().map(|(k, p): (usize, Vec3)| (std::array::from_fn(|i| p[i] + if i == k { 2.0 } else { -1.0 }), back.apply(p))).collect();
        let by_points = plain.placed(&Told::Points(pairs), &mut go).unwrap().json(true);
        assert!(by_points["how"] == "points" && (by_points["result"]["inside_mm"].as_f64().unwrap() + 1.0).abs() < 0.05, "{by_points:#}");
        // And the dent is where it was made.
        assert!((by_points["result"]["inside_at"][0].as_f64().unwrap() - 59.0).abs() < 0.2);
        // By datums it stays exactly where it was told, also where it does not fit best.
        let there = turned().moved(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.3], [0.0; 3], 1.0);
        let fixed = plain.placed(&Told::Datums(there), &mut go).unwrap();
        assert!(fixed.ways()[0].place.t == there.t && fixed.ways()[0].place.r == there.r && fixed.json(true)["how"] == "datums");
        assert!(fixed.json(true)["result"]["half_mm"].as_f64().unwrap() > by_points["result"]["half_mm"].as_f64().unwrap());
        let text = fixed.page("x").unwrap().unwrap();
        assert!(String::from_utf8_lossy(&text).contains("named as datums"));
        let nowhere = [[0.0; 3], [60.0, 0.0, 0.0], [0.0, 40.0, 0.0]].map(|p| (p, back.apply([p[0], p[1], p[2] + 11.0]))).to_vec();
        assert!(plain.placed(&Told::Points(nowhere), &mut go).is_err());
    }

    #[test]
    fn a_comparison_goes_along_when_the_scan_is_moved() {
        let mut go = |_: &'static str, _: f64| true;
        let plain = compared(32, nothing());
        let told = plain.json(true);
        let place = crate::placing::turn(0, 90.0, [5.0; 3]).after(&crate::placing::shift([100.0, 0.0, 7.0]));
        let mut moved = plain.clone();
        moved.stand(&place);
        let now = moved.json(true);
        let at = |v: &Value| crate::frames::numbers::<3>(&v["result"]["inside_at"]).unwrap();
        let same = |a: Vec3, b: Vec3| (0..3).all(|k| (a[k] - b[k]).abs() < 0.01);
        assert!(same(place.apply(at(&told)), at(&now)) && now["result"]["inside_mm"] == told["result"]["inside_mm"] && now["id"] != told["id"]);
        let worst = |v: &Value, of: &str| crate::frames::numbers::<3>(&v["result"]["places"][0][of]).unwrap();
        assert!(same(place.apply(worst(&told, "at")), worst(&now, "at")) && same(mul(&place.r, worst(&told, "facing")), worst(&now, "facing")));
        let level = |c: &Comparing| c.model().level;
        assert!(level(&moved) == place.after(&level(&plain)) && moved.model().version > ASIDE && moved.stands(moved.model().version) && !moved.stands(plain.model().version));
        // Another tolerance and places told on it as it stands.
        let other = moved.with(0.4);
        assert!(level(&other) == level(&moved) && same(at(&other.json(true)), at(&now)) && level(&moved.taking(&plain.with(0.3))) == level(&moved));
        let back = turned().inverse();
        let pairs = [[60.0, 0.0, 0.0], [0.0, 40.0, 0.0], [0.0, 0.0, 20.0]].map(|p| (place.apply(p), back.apply(p))).to_vec();
        let by_points = moved.placed(&Told::Points(pairs), &mut go).unwrap();
        assert!(same(at(&by_points.json(true)), at(&now)) && level(&by_points) == level(&moved), "{:#}", by_points.json(true));
        // By datums named on it as it stands.
        let fixed = moved.placed(&Told::Datums(place.after(&turned())), &mut go).unwrap();
        let unmoved = plain.placed(&Told::Datums(turned()), &mut go).unwrap();
        assert!(same(at(&fixed.json(true)), place.apply(at(&unmoved.json(true)))) && level(&fixed) == level(&moved) && fixed.ways()[0].place.distance(&turned()).0 < 1e-6);
        assert!(moved.page("x").unwrap().is_ok());
        moved.stand(&Pose::default());
        assert_eq!(moved.json(true)["result"], told["result"]);
    }

    #[test]
    fn what_goes_on_past_the_border_of_a_part_is_not_compared() {
        let r = steps();
        let m = scanned(&r, |_| 0.0);
        // Only the top and the sides down to half their height.
        let some: Vec<[u32; 3]> = r.triangles.iter().copied().filter(|t| t.iter().all(|&i| r.points[i as usize][2] > 9.0)).collect();
        let part = Reference::new(r.points.clone(), some, 1.0).unwrap();
        assert!(!part.closed);
        let n = measure(&m, &whole(&m), &m.level, &part, &Pose::default()).unwrap().numbers(0.05);
        println!("{n}");
        assert!(n["worst_mm"].as_f64().unwrap() < 0.11 && n["beyond_share"].as_f64().unwrap() > 0.3 && n["seen_share"].as_f64().unwrap() > 0.99);
    }

    #[test]
    fn a_known_dent_is_found_where_it_is() {
        let r = steps();
        // 1.5 mm deep in the middle of a side, and a bump of 0.8 mm on top.
        let dent = |p: Vec3| {
            let hit = |c: Vec3, r: f64| (1.0 - dot(minus(p, c), minus(p, c)) / r / r).max(0.0);
            0.8 * hit([45.0, 25.0, 20.0], 6.0) - 1.5 * hit([60.0, 20.0, 10.0], 8.0)
        };
        let (m, place) = (scanned(&r, dent), turned());
        let moved = known(&r, &place);
        let thing = whole(&m);
        let points = points(&m, &thing, &m.level);
        let ways = ways(&thing, &m.level, &points, &moved, &mut |_, _| true).unwrap().unwrap();
        let worst = r.points.iter().map(|p| minus(ways[0].place.apply(place.inverse().apply(*p)), *p)).map(|d| dot(d, d).sqrt()).fold(0.0, f64::max);
        println!("{} ways, {worst:.4} mm off, means {:?}", ways.len(), ways.iter().map(|w| (w.off * 1e4).round() / 1e4).collect::<Vec<_>>());
        assert!(worst < 0.02, "{worst}");
        let found = measure(&m, &thing, &m.level, &moved, &ways[0].place).unwrap();
        let n = found.numbers(0.1);
        println!("{n:#}");
        let near = |end: &str, mm: f64, at: Vec3| (n[format!("{end}_mm")].as_f64().unwrap() - mm).abs() < 0.05 && (0..3).all(|k| (n[format!("{end}_at")][k].as_f64().unwrap() - at[k]).abs() < 2.0);
        assert!(near("outside", 0.8, [45.0, 25.0, 20.8]) && near("inside", -1.5, [58.5, 20.0, 10.0]));
        assert!(n["half_mm"].as_f64().unwrap() < 0.02 && n["within_share"].as_f64().unwrap() > 0.95 && n["seen_share"].as_f64().unwrap() > 0.98);
        // The colours say the same.
        let drawn = found.model(0.1);
        let reds = drawn.mesh().corners.iter().filter(|c| c[2] & 0xff > 220 && c[2] >> 16 & 0xff < 150).count();
        assert!(reds > 20, "{reds}");
        let page = found.pages(0.1, false, "Block (1).stl", &["Scan: one".into()], &[], &Pose::default()).unwrap();
        if let Ok(out) = std::env::var("PAGE") {
            std::fs::write(out, &page).unwrap();
        }
        assert!(page.starts_with(b"%PDF-1.4") && page.len() > 20_000);
        let table: usize = String::from_utf8_lossy(&page[page.len() - 40..]).lines().rev().nth(1).unwrap().parse().unwrap();
        // Two pages with two pictures: the numbers, and the places that are too far off.
        assert!(page[table..].starts_with(b"xref\n0 11\n"));
        let text = String::from_utf8_lossy(&page);
        assert!(text.contains("(Places further off than 0.1 mm)") && text.contains(&format!("({:+.2})", n["places"][0]["off_mm"].as_f64().unwrap())));
    }

    #[test]
    fn a_single_stray_point_is_not_the_furthest() {
        // A fan of six triangles around the first point, and one point of no triangle.
        let triangles: Vec<[u32; 3]> = (0..6).map(|k| [0, k + 1, (k + 1) % 6 + 1]).collect();
        let calm = calmed(&triangles, &[3.0, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 9.0]);
        assert!(calm[0] == 0.1 && calm[1] == 0.1 && calm[7].is_infinite());
        // What they all say stays.
        assert!(calmed(&triangles, &[-1.0; 7]).iter().all(|f| *f == -1.0));
    }

    #[test]
    fn a_part_that_is_off_all_over_is_measured_and_not_refused() {
        let r = steps();
        for off in [0.4, -0.4, 0.2, 0.7, -0.7] {
            let m = scanned(&r, |_| off);
            let thing = whole(&m);
            let points = points(&m, &thing, &m.level);
            let found = ways(&thing, &m.level, &points, &r, &mut |_, _| true).unwrap();
            let mut ways = found.clone().unwrap_or_default();
            if let Some(best) = ways.first().copied() {
                ways.retain(|w| open_between(&best, w));
            }
            let aside = |w: &Way| r.points.iter().map(|p| minus(w.place.apply(*p), *p)).map(|d| dot(d, d).sqrt()).fold(0.0, f64::max);
            println!("{off}: {} ways of {}, aside {:?}", ways.len(), found.map_or(0, |f| f.len()), ways.iter().map(|w| (aside(w) * 1e3).round() / 1e3).collect::<Vec<_>>());
            // It may leave open how it lies, but never be sure of a wrong place.
            assert!(ways.len() != 1 || aside(&ways[0]) < 0.5, "{off}: {ways:?}");
            if off.abs() < 0.5 {
                assert_eq!(ways.len(), 1, "{off}");
                let n = measure(&m, &thing, &m.level, &r, &ways[0].place).unwrap().numbers(0.1);
                println!("{n}");
                assert!((n["half_mm"].as_f64().unwrap() - off.abs()).abs() < 0.05 && n["within_share"].as_f64().unwrap() < 0.2);
            }
        }
    }

    #[test]
    fn a_rough_surface_is_no_larger_than_a_smooth_one() {
        // The same sheet of 60 by 60 mm, once with every point facing another way.
        let at = |i: i32| [f64::from(i % 120) / 2.0 + 0.1, f64::from(i / 120) / 2.0 + 0.1, 0.5];
        let smooth: Vec<Spot> = (0..120 * 120).map(|i| Spot { at: at(i), facing: [0.0, 0.0, 1.0] }).collect();
        let points: Vec<Vec3> = (0..60 * 120).map(|i| { let p = at(i); [p[0], p[1], p[2] + f64::from(i * 7 % 5) * 0.2] }).collect();
        let triangles = (0..59 * 120).filter(|i| i % 120 < 119).flat_map(|i| [[i, i + 1, i + 120], [i + 1, i + 121, i + 120]]).collect();
        let half = Reference::new(points, triangles, 1.0).unwrap();
        let part = part_of(&half, &smooth);
        assert!((0.45..0.6).contains(&part), "{part}");
    }

    #[test]
    fn bits_beyond_the_reference_are_not_measured_against_another_side() {
        // A strip of points: on the reference, nothing to compare with, and a bit 8 mm off.
        let strip = |n: u32| -> Vec<[u32; 3]> { (0..n - 2).map(|i| [i, i + 1, i + 2]).collect() };
        let none = f32::INFINITY;
        let mut off = [0.1, 0.0, 0.1, 0.2, none, none, none, 8.0, 8.2, 8.1];
        lone_bits(&strip(10), &mut off);
        assert_eq!(off, [0.1, 0.0, 0.1, 0.2, none, none, none, none, none, none]);
        // A bump that begins on the reference stays, and so does a part that is off all over.
        for kept in [[0.1, 0.5, 2.0, 5.0, 8.0, none, none, none, 0.3, 0.2], [2.0, 2.1, 2.0, 2.0, 2.0, 2.1, 2.0, 2.0, none, none]] {
            let mut off = kept;
            lone_bits(&strip(10), &mut off);
            assert_eq!(off, kept);
        }
    }

    #[test]
    fn what_does_not_fit_or_was_not_scanned_is_said() {
        let r = steps();
        let m = scanned(&r, |_| 0.0);
        let thing = whole(&m);
        let points = points(&m, &thing, &m.level);
        let mut go = |_: &'static str, _: f64| true;
        // In inches.
        let small = Reference { points: r.points.iter().map(|p| p.map(|v| v / 25.4)).collect(), ..r.clone() };
        let why = ways(&thing, &m.level, &points, &small, &mut go).unwrap().unwrap_err();
        assert!(why.contains("1 inch"), "{why}");
        assert!(ways(&thing, &m.level, &points, &r, &mut |_, _| false).is_err());
        // Only the upper half was scanned, and something sticks out far.
        let half: Vec<[u32; 3]> = r.triangles.iter().copied().filter(|t| t.iter().all(|&i| r.points[i as usize][2] > 9.0)).collect();
        let part = Reference::new(r.points.clone(), half, 1.0).unwrap();
        let m = scanned(&part, |p| if p[0] < 1.0 && p[1] < 2.0 { 20.0 } else { 0.0 });
        let thing = whole(&m);
        let n = measure(&m, &thing, &m.level, &r, &Pose::default()).unwrap().numbers(0.05);
        println!("{n}");
        assert!((0.35..0.7).contains(&n["seen_share"].as_f64().unwrap()) && n["beyond_share"].as_f64().unwrap() > 0.0 && n["worst_mm"].as_f64().unwrap() < 5.0);
        assert!(measure(&m, &thing, &m.level, &r, &Pose { t: [500.0, 0.0, 0.0], ..Pose::default() }).is_err());
    }

    #[test]
    fn a_way_is_judged_by_where_it_came_to() {
        let r = steps();
        let m = scanned(&r, |_| 0.0);
        let (thing, model) = (whole(&m), Thing::made(coarse(&r.spots(FINE), FINE), Vec::new(), None, Default::default()));
        let few = few(&points(&m, &thing, &m.level));
        let right = settle(&Surface::new(&r), &few, Pose::default(), 2.0);
        // Both came to the right place, and the first one from a bad one.
        let started = vec![Way { against: 0.06, hold: 0.0, ..right }, Way { against: 0.0, hold: 0.05, ..right }];
        assert!(started[0].doubt().is_some());
        let ways = judged(&Pair::new(&thing, &model), [&thing, &model], &m.level, &few, started);
        println!("{ways:?}");
        assert!(ways.len() == 1 && ways[0].doubt().is_none());
    }

    #[test]
    fn a_detail_of_a_large_part_is_held_by_its_own_shape() {
        // The block at one end of a plate of 1.6 m.
        let r = steps();
        let m = scanned(&r, |_| 0.0);
        let thing = whole(&m);
        let (mut points, mut triangles) = (r.points.clone(), r.triangles.clone());
        for (x, y) in (0..320).flat_map(|x| (0..40).map(move |y| (x, y))) {
            let first = points.len() as u32;
            points.extend([[0, 0], [1, 0], [1, 1], [0, 1]].map(|[u, v]| [f64::from(x + u) * 5.0 - 5.0, f64::from(y + v) * 5.0 - 80.0, -6.0]));
            triangles.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
        }
        let large = Reference::new(points, triangles, 1.0).unwrap();
        let model = Thing::made(coarse(&large.spots(FINE), FINE), Vec::new(), None, Default::default());
        let few = few(&super::points(&m, &thing, &m.level));
        let at = |place: Pose| settle(&Surface::new(&large), &few, place, 2.0);
        let pair = Pair::new(&thing, &model);
        let ways = judged(&pair, [&thing, &model], &m.level, &few, vec![at(Pose::default())]);
        let before = pair.at(m.level.inverse().after(&ways[0].place), FINE).unwrap().hold;
        println!("held {:.5}, from the middle of the large one {before:.5}", ways[0].hold);
        assert!(ways[0].hold > FIRM && before < 0.2 * ways[0].hold && ways[0].doubt().is_none());
    }

    #[test]
    fn a_place_told_roughly_is_made_exact() {
        let r = steps();
        let m = scanned(&r, |p| if p[2] > 31.0 { 1.0 } else { 0.0 });
        let points = points(&m, &whole(&m), &m.level);
        let rough = Pose { r: crate::depth::rotation([0.03, -0.02, 0.03]), t: [1.0, -1.5, 1.0] };
        let way = told_by(&points, &r, rough);
        let off = dot(way.place.t, way.place.t).sqrt();
        println!("{way:?} {off:.4}");
        assert!(off < 0.03);
    }

    #[test]
    fn colours_go_from_blue_to_red() {
        assert_eq!((color(0.1, 0.2), color(-0.2, 0.2)), (color(0.0, 0.2), color(0.0, 0.2)));
        assert!(color(1.0, 0.2)[0] > 150 && color(1.0, 0.2)[2] < 50 && color(-9.0, 0.2)[2] > 130 && color(-9.0, 0.2)[0] < 50);
        assert_eq!(color(f64::INFINITY, 0.2), [92, 92, 98]);
    }
}
