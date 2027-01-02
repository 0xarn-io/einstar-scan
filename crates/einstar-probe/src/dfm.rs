//! Makes the mesh ready to be printed, and tells whether it is: one closed body, nothing
//! through itself, walls that are thick enough, and something to stand on.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::Vec3;
use crate::edit::Work;
use crate::fewer::Shape;
use crate::finish::{length, minus, Cut};
use crate::history::Change;
use crate::make::{mesh_of, singled, Tree};
use crate::mend::Go;
use crate::mesh::{root, Mesh};
use crate::parts::{next_version, Model, ASIDE};
use crate::planes::cross;
use crate::problems::What;
use crate::refine::STOPPED;
use crate::solid::{solid, Body};
use crate::track::dot;
use crate::volume::{GRID, PARTS};

/// The lattice is so many times as wide as the spacing of the mesh. It has corners in the middle
/// of its cubes as well, so no detail goes.
const STEP: f64 = 1.5;
/// And never less than this, whatever is asked for.
const FINEST: f64 = 1.0;
/// About so many triangles at most, or the corners are further apart. So many there are for each
/// square of the lattice.
const MOST: f64 = 2e6;
const EACH: f64 = 11.0;
/// Triangles longer than so many times the spacing were never scanned: they cover a hole.
const COVER: f64 = 4.0;
/// The height up to which an open edge is one of the foot: so many mm, or this share of all.
const FOOT: (f64, f64) = (3.0, 0.05);
/// So thick is what is put below a surface that has nothing there, in mm.
const BASE: f64 = 2.0;
/// A foot with more of the open edges than this is made flat, and one that goes along as much as
/// the thing is wide: its back can be open as well.
const MUCH: f64 = 0.25;
/// Surface further away than this is not there any more, in mm.
const LOST: f64 = 0.5;
/// What a printer with the usual nozzle of 0.4 mm can lay side by side: two lines.
pub const WALL: f64 = 0.8;
/// What looks down and is closer to level than 45 degrees hangs over too far (the cosine).
const STEEP: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// What a way of printing usually can do, in mm. These are guides: every printer, material and
/// shape differs.
pub struct Process {
    pub id: &'static str,
    pub name: &'static str,
    wall: f64,
    /// Gaps and holes narrower than this may close up.
    gap: f64,
    /// A hollow needs openings so wide, or what it was printed from stays in it.
    opening: Option<f64>,
}

pub static PROCESSES: [Process; 3] = [
    // Wall: four layers of 0.2 mm, as Stratasys Direct has it, which is two lines of a 0.4 mm
    // nozzle as well. Gap: a rule of thumb without a maker behind it.
    Process { id: "filament", name: "Filament (FDM)", wall: 0.8, gap: 2.0, opening: None },
    // Wall and opening: Formlabs for the Form 2 and the Form 3. The Form 4 does with 0.2 and 0.75.
    Process { id: "resin", name: "Resin (SLA, DLP)", wall: 0.4, gap: 0.5, opening: Some(2.5) },
    // Wall: Protolabs for SLS (0.76). MJF does with 0.5. Gap and opening: Formlabs for the Fuse.
    Process { id: "powder", name: "Powder (SLS, MJF)", wall: 0.8, gap: 1.0, opening: Some(3.5) },
];

/// What a mesh is held against.
#[derive(Clone, Copy)]
pub struct Limits {
    process: Option<&'static Process>,
    pub wall: f64,
    gap: Option<f64>,
    opening: Option<f64>,
}

impl Limits {
    /// Those of a way of printing, and in place of them what is given.
    pub fn of(p: &Value) -> Self {
        let process = PROCESSES.iter().find(|a| p["for"] == a.id);
        let own = |key: &str| p[key].as_f64();
        Limits {
            process,
            wall: own("wall_mm").or(process.map(|a| a.wall)).unwrap_or(WALL),
            gap: own("gap_mm").or(process.map(|a| a.gap)),
            opening: own("opening_mm").or(process.and_then(|a| a.opening)),
        }
    }
}

/// The ways of printing with their numbers, for the window to offer.
pub fn processes() -> Value {
    PROCESSES.iter().map(|a| json!({ "id": a.id, "name": a.name, "wall_mm": a.wall, "gap_mm": a.gap, "opening_mm": a.opening })).collect()
}
/// Walls of so many times the thinnest there may be are as good as any.
const CLEARLY: f64 = 3.0;
/// Two faces are the sides of a wall when they look away from each other at least so much. At a
/// corner they do so less, and it may be sharp.
const ACROSS: f64 = -0.85;
/// Thin places smaller than this are noise, in square mm.
const SPECK: f64 = 1.0;
/// The foot is level up to this height, in mm.
const LEVEL: f64 = 0.05;
/// A flat foot smaller than this does not hold, in square mm.
const STAND: f64 = 25.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Foot {
    /// Flat when the scan is open below, as of something that stood on a table.
    Auto,
    Flat,
    Open,
}

/// What to know about a mesh besides the mesh.
#[derive(Clone)]
pub struct Want {
    pub foot: Foot,
    /// The height of the table, when that was taken away: 0 unless the scan was moved since.
    pub table: Option<f64>,
    /// What a person cut away of the scan.
    pub cuts: Vec<Cut>,
    /// Its holes were covered with large triangles, and the others are all small.
    pub covered: bool,
    /// How far corners are apart, in mm.
    pub detail: Option<f64>,
}

/// How far corners of a new surface of this area are apart.
pub fn usual_step(area: f64, spacing: f64) -> f64 {
    (STEP * spacing).max((area * EACH / MOST).sqrt())
}

/// What new corners get from the nearest ones there were, and how far away the old surface is.
/// Those `step` or further from it are made up: seen 0 times, which nothing scanned is.
pub fn looks(points: &[Vec3], triangles: &[[u32; 3]], new: &[Vec3], step: f64, look: impl Fn(u32) -> [f32; 4] + Sync) -> Vec<([f32; 4], f64)> {
    let tree = Tree::new(points, triangles);
    new.par_iter().map(|&p| {
        let Some((far, _, t)) = tree.closest(p, f64::MAX.sqrt(), |_| true) else { return ([128.0, 128.0, 128.0, 0.0], f64::MAX) };
        let c = triangles[t as usize].into_iter().min_by(|a, b| length(minus(points[*a as usize], p)).total_cmp(&length(minus(points[*b as usize], p)))).unwrap_or_default();
        let [r, g, b, seen] = look(c);
        ([r, g, b, if far < step { seen.max(1.0) } else { 0.0 }], far)
    }).collect()
}

/// How much of a mesh is open, in mm around, and the height of the flat face it gets to stand on,
/// if any. `cut` tells of a corner whether a person cut away what was below it.
pub fn foot_of(lifted: &[Vec3], triangles: &[[u32; 3]], foot: Foot, table: Option<f64>, cut: impl Fn(u32) -> bool, spacing: f64) -> (f64, Option<f64>) {
    let high = |low: f64, t: &[u32; 3], up: bool| t.iter().map(|&c| lifted[c as usize][2]).fold(low, if up { f64::max } else { f64::min });
    let low = triangles.par_iter().map(|t| high(f64::INFINITY, t, false)).reduce(|| f64::INFINITY, f64::min);
    let top = triangles.par_iter().map(|t| high(f64::NEG_INFINITY, t, true)).reduce(|| f64::NEG_INFINITY, f64::max);
    let near = low + FOOT.0.max(FOOT.1 * (top - low));
    let side = |k: usize| {
        let all = || triangles.par_iter().flatten_iter().map(|&c| lifted[c as usize][k]);
        all().reduce(|| f64::NEG_INFINITY, f64::max) - all().reduce(|| f64::INFINITY, f64::min)
    };
    let wide = side(0).max(side(1));
    let (mut open, mut below, mut off) = (0.0, 0.0, 0.0);
    for (i, j) in open_sides(triangles) {
        let (a, b) = (lifted[i as usize], lifted[j as usize]);
        let long = length(minus(a, b));
        open += long;
        if a[2].max(b[2]) < near {
            below += long;
            if cut(i) {
                off += long;
            }
        }
    }
    let flat = match foot {
        Foot::Auto => below > 10.0 * spacing && (below > MUCH * open || below > wide),
        Foot::Flat => true,
        Foot::Open => false,
    };
    // Where the surface itself is the lowest, as in the middle of a cloth, it needs something
    // below it.
    let (up, near) = triangles.par_iter().map(|t| {
        let p = t.map(|c| lifted[c as usize]);
        if p.iter().any(|p| p[2] > low + 1.0) {
            return (0.0, 0.0);
        }
        let n = cross(minus(p[1], p[0]), minus(p[2], p[0]));
        (n[2] / 2.0, length(n) / 2.0)
    }).reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    // Taking the table away takes the lowest mm of the thing as well. What a person cut off
    // there stays away.
    (open, flat.then_some(match table {
        Some(table) if (0.0..FOOT.0).contains(&(low - table)) && 2.0 * off <= below => table,
        _ if up > 0.5 * near => low - BASE,
        _ => low,
    }))
}

fn round(v: f64, by: f64) -> f64 {
    (v * by).round() / by
}

impl Work {
    /// Puts one closed body in the place of the mesh, as one edit. Tells what was done.
    pub fn make_printable(&mut self, want: Want, go: Go) -> Result<Value, String> {
        let pieces = self.pieces();
        let (sizes, _) = self.loose_bits(&pieces);
        let largest = sizes.values().copied().fold(0.0, f64::max);
        let w = &*self;
        let small = |n: &u32| sizes[&pieces[w.triangles[*n as usize][0] as usize]] >= largest * crate::problems::LOOSE;
        let mut slots: Vec<u32> = w.slots().filter(small).collect();
        let own = |p: &[Vec3; 3]| length(cross(minus(p[1], p[0]), minus(p[2], p[0]))) / 2.0;
        if want.covered {
            let long = |n: &u32| { let p = w.points(*n); (0..3).any(|k| length(minus(p[k], p[(k + 1) % 3])) > COVER * w.spacing) };
            let made_up = |n: &u32| w.triangles[*n as usize].iter().all(|&c| w.corners[c as usize][3] & 0xff == 0);
            let left: Vec<u32> = slots.par_iter().copied().filter(|n| !long(n) && !made_up(n)).collect();
            // Otherwise it was made like that, and there is nothing else.
            if left.len() * 2 > slots.len() {
                slots = left;
            }
        }
        if slots.is_empty() {
            return Err("there is nothing of the mesh left".into());
        }
        let lifted: Vec<Vec3> = w.corners.par_iter().enumerate().map(|(i, _)| w.level.apply(w.point(i as u32))).collect();
        let triangles: Vec<[u32; 3]> = slots.iter().map(|&n| w.triangles[n as usize]).collect();
        let area: f64 = triangles.par_iter().map(|t| own(&t.map(|c| lifted[c as usize]))).sum();

        // Halfway down to the table, which cuts know at height 0.
        let base = w.model().base;
        let cut = |c: u32| { let p = base.apply(w.point(c)); want.cuts.iter().any(|c| c.hides([p[0], p[1], p[2] / 2.0])) };
        let (open, foot) = foot_of(&lifted, &triangles, want.foot, want.table, cut, w.spacing);

        // Finer than the mesh there is nothing to see, and corners have their places in steps of
        // its spacing: the smallest triangles would be no larger than those, and the surface rough.
        let step = want.detail.map_or(0.0, |d| d.max(FINEST * w.spacing)).max(usual_step(area, if want.detail.is_some() { 0.0 } else { w.spacing }));
        let Some(made) = solid(&lifted, &triangles, step, foot, None, &mut |share| go(0.02 + 0.75 * share))? else { return Err(STOPPED.into()) };
        if !go(0.8) {
            return Err(STOPPED.into());
        }

        // Colours from the nearest place there was.
        let looks = looks(&lifted, &triangles, &made.points, step, |c| { let c = w.corners[c as usize]; [c[2] & 0xff, c[2] >> 8 & 0xff, c[2] >> 16 & 0xff, c[3] & 0xff].map(|v| v as f32) });
        if !go(0.88) {
            return Err(STOPPED.into());
        }
        let after = Tree::new(&made.points, &made.triangles);
        let every = triangles.len() / 200_000 + 1;
        let far: Vec<(f64, f64)> = triangles.par_iter().step_by(every).map(|t| { let p = t.map(|c| lifted[c as usize]); (after.distance(std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0), 10.0), own(&p)) }).collect();
        let (mut kept, sum) = (far.iter().filter(|f| f.0 <= LOST).map(|f| f.0).collect::<Vec<_>>(), far.iter().map(|f| f.1).sum::<f64>());
        kept.par_sort_unstable_by(f64::total_cmp);
        let moved = |share: f64| kept.get((kept.len().saturating_sub(1) as f64 * share) as usize).copied().unwrap_or(0.0);
        let lost = far.iter().filter(|f| f.0 > LOST).map(|f| f.1).sum::<f64>() / sum.max(1e-12);
        let of_new = |t: &[u32; 3]| t.iter().all(|&c| looks[c as usize].1 > step);
        let (new, whole) = made.triangles.par_iter().map(|t| { let a = own(&t.map(|c| made.points[c as usize])); (if of_new(t) { a } else { 0.0 }, a) }).reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        let volume = volume(&made.points, &made.triangles);
        if !go(0.94) {
            return Err(STOPPED.into());
        }

        let back = w.level.inverse();
        let fine = w.spacing / PARTS as f64;
        let mut points: Vec<Vec3> = made.points.par_iter().map(|p| back.apply(*p)).collect();
        singled(&mut points, fine);
        let most = (GRID * PARTS - 1) as f64 * fine;
        if points.iter().flatten().any(|v| *v < 0.0 || *v > most) {
            return Err("there is no room for the new surface".into());
        }
        let mesh = mesh_of(Shape { points, looks: looks.iter().map(|l| l.0).collect(), triangles: made.triangles }, w.spacing);
        let first = w.corners.len() as u32;
        let (before, now) = (w.live, mesh.triangles.len());
        let gone = w.slots().collect();
        let change = Change { name: "Make printable".into(), gone, corners: mesh.corners, triangles: mesh.triangles.iter().map(|t| t.map(|c| c + first)).collect(), ..Change::default() };
        self.edit(change)?;
        let round_all = |v: &[f64]| v.iter().take(20).map(|v| round(*v, 1.0)).collect::<Vec<_>>();
        Ok(json!({
            "triangles_before": before, "triangles": now, "detail_mm": round(step, 1000.0),
            "open_mm": round(open, 1.0), "foot": foot.map(|f| round(f, 100.0)),
            "made_up_share": round(new / whole.max(1e-12), 1000.0),
            "moved_mm": [round(moved(0.5), 1000.0), round(moved(0.95), 1000.0)],
            "lost_share": round(lost, 10000.0),
            "others": made.others.len(), "others_mm3": round_all(&made.others),
            "hollows": made.hollows.len(), "hollows_mm3": round_all(&made.hollows),
            "volume_mm3": round(volume, 1.0),
        }))
    }

    /// Everything a print needs, each with whether it is so.
    pub fn check_print(&mut self, limits: &Limits, go: Go) -> Result<Value, String> {
        if !go(0.0) {
            return Err(STOPPED.into());
        }
        let Limits { process, wall, gap, opening } = *limits;
        let found = self.problems();
        let count = |why: &[&str]| found.iter().filter(|p| why.contains(&p.why)).count();
        let (holes, through) = (found.iter().filter(|p| p.what == What::Hole).count(), count(&["crossing", "crowded", "flipped"]));
        let pieces = self.pieces();
        if !go(0.3) {
            return Err(STOPPED.into());
        }
        let w = &*self;
        let slots: Vec<u32> = w.slots().collect();
        let triangles: Vec<[u32; 3]> = slots.iter().map(|&n| w.triangles[n as usize]).collect();
        let lifted: Vec<Vec3> = w.corners.par_iter().enumerate().map(|(i, _)| w.level.apply(w.point(i as u32))).collect();
        let corners = |t: &[u32; 3]| t.map(|c| lifted[c as usize]);
        let used = || triangles.iter().flatten().map(|&c| lifted[c as usize]);
        let (low, high) = used().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(l, h), p| (std::array::from_fn(|k| l[k].min(p[k])), std::array::from_fn(|k| h[k].max(p[k]))));
        let sides = open_sides(&triangles);
        let open: f64 = sides.iter().map(|e| length(minus(lifted[e.0 as usize], lifted[e.1 as usize]))).sum();
        let mut volumes: HashMap<u32, f64> = HashMap::new();
        for t in &triangles {
            let [a, b, c] = corners(t).map(|p| minus(p, low));
            *volumes.entry(pieces[t[0] as usize]).or_default() += dot(a, cross(b, c)) / 6.0;
        }
        // Only what is closed has an inside, so an open piece is never turned inside out.
        let ajar: HashSet<u32> = sides.iter().map(|e| pieces[e.0 as usize]).collect();
        let turned = volumes.iter().filter(|(p, v)| **v <= 0.0 && !ajar.contains(p)).count();
        let parts = volumes.len() - turned;
        let volume: f64 = volumes.values().sum();
        let (foot, steep) = triangles.par_iter().map(|t| {
            let p = corners(t);
            let n = cross(minus(p[1], p[0]), minus(p[2], p[0]));
            let long = length(n);
            match p.iter().all(|p| p[2] < low[2] + LEVEL) {
                true if n[2] < 0.0 => (-n[2] / 2.0, 0.0),
                false if n[2] < -STEEP * long => (0.0, long / 2.0),
                _ => (0.0, 0.0),
            }
        }).reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        if !go(0.4) {
            return Err(STOPPED.into());
        }

        // Without a closed surface there is no other side.
        let closed = open == 0.0;
        let (mut thin, mut thinnest, mut spots) = (0.0, f64::INFINITY, Vec::new());
        let (mut narrow, mut hollows) = (0, Vec::new());
        if closed {
            let body = Body::new(&lifted, &triangles);
            let share = if gap.is_some() { 0.25 } else { 0.5 };
            let thick = walls(&body, &lifted, &triangles, wall, false, &mut |s| go(0.4 + share * s)).ok_or(STOPPED)?;
            if let Some(gap) = gap {
                let wide = walls(&body, &lifted, &triangles, gap, true, &mut |s| go(0.65 + 0.25 * s)).ok_or(STOPPED)?;
                narrow = together(&triangles, &wide, &lifted).iter().filter(|g| g.1 >= SPECK).count();
            }
            // What is turned inside out is a hollow when it lies in the one body there is.
            if let (1, Some((&main, _))) = (parts, volumes.iter().find(|v| *v.1 > 0.0).filter(|_| turned > 0)) {
                let outer: Vec<[u32; 3]> = triangles.iter().filter(|t| pieces[t[0] as usize] == main).copied().collect();
                let outer = Body::new(&lifted, &outer);
                let mut first: HashMap<u32, u32> = HashMap::new();
                triangles.iter().for_each(|t| { first.entry(pieces[t[0] as usize]).or_insert(t[0]); });
                hollows = volumes.iter().filter(|(p, v)| **v <= 0.0 && outer.covered(lifted[first[*p] as usize]) > 0.5).map(|v| -v.1).collect();
            }
            for (some, area) in together(&triangles, &thick, &lifted) {
                if area < SPECK {
                    continue;
                }
                let least = some.iter().copied().min_by(|a, b| thick[*a as usize].total_cmp(&thick[*b as usize])).unwrap_or_default();
                let p = corners(&triangles[least as usize]);
                let at: Vec3 = std::array::from_fn(|k| round((p[0][k] + p[1][k] + p[2][k]) / 3.0, 100.0));
                let mm = f64::from(thick[least as usize]);
                thin += area;
                thinnest = thinnest.min(mm);
                spots.push((area, json!({ "at": at, "mm": round(mm, 100.0), "mm2": round(area, 10.0) })));
            }
            spots.sort_by(|a, b| b.0.total_cmp(&a.0));
        }
        let size: Vec3 = std::array::from_fn(|k| round(high[k] - low[k], 10.0));
        let one = |id: &str, ok: Option<bool>, say: String| json!({ "id": id, "ok": ok, "say": say });
        let many = |n: usize, one: &str, more: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {more}") };
        let turned = turned - hollows.len();
        let mut list = vec![
            one("closed", Some(closed), if closed { "Closed all around".into() } else { format!("Open: {}, {open:.0} mm of open edge", many(holes, "hole", "holes")) }),
            one("one", Some(parts == 1 && turned == 0), match (parts, turned) {
                (1, 0) if !hollows.is_empty() => format!("One piece, with {} inside", many(hollows.len(), "closed hollow", "closed hollows")),
                (1, 0) => "One piece".into(),
                (n, 0) => format!("{n} separate pieces"),
                (n, t) => format!("{}, and {} inside or turned inside out", many(n, "piece", "pieces"), many(t, "surface", "surfaces")),
            }),
            one("through", Some(through == 0), if through == 0 { "Nothing runs through itself".into() } else { format!("The surface runs through itself in {}", many(through, "place", "places")) }),
            one("walls", closed.then_some(spots.is_empty()), match (closed, spots.len()) {
                (false, _) => "Walls can be measured once it is closed".into(),
                (_, 0) => format!("Walls are at least {wall} mm"),
                (_, n) => format!("Thinner than {wall} mm in {}, {thinnest:.2} mm at the thinnest", many(n, "place", "places")),
            }),
        ];
        if closed && !hollows.is_empty() {
            let room = format!("{} of {:.1} cubic cm", many(hollows.len(), "closed hollow", "closed hollows"), hollows.iter().sum::<f64>() / 1000.0);
            let filament = process.is_some_and(|a| a.opening.is_none());
            match opening {
                Some(mm) => list.push(one("hollow", Some(false), format!("{room} would keep in what it is printed from: openings are needed, two of them at least {mm} mm wide"))),
                None if !filament => list.push(one("hollow", None, format!("{room}: with resin or powder it needs openings"))),
                None => {}
            }
        }
        if let Some(gap) = gap.filter(|_| closed) {
            list.push(one("gaps", (narrow == 0).then_some(true), if narrow == 0 { format!("Gaps and holes are at least {gap} mm") } else { format!("Narrower than {gap} mm in {}: a gap may close up there", many(narrow, "place", "places")) }));
        }
        // Powder holds the print from all sides, and in resin it hangs on supports anyway.
        if process.is_none_or(|a| a.id == "filament") {
            // A print can also be held from below while it is made.
            list.push(one("foot", (foot >= STAND).then_some(true), if foot >= STAND { format!("Stands on a flat face of {:.1} square cm", foot / 100.0) } else { "No flat face to stand on: it needs supports".into() }));
        }
        if process.is_some_and(|a| a.id == "filament") {
            list.push(one("overhang", (steep < STAND).then_some(true), if steep < STAND { "Nothing hangs over too far".into() } else { format!("{:.1} square cm hang over further than 45 degrees: as it stands now it needs supports there", steep / 100.0) }));
        }
        let ready = list.iter().all(|v| v["ok"] != false) && closed;
        Ok(json!({
            "ready": ready, "list": list, "for": process.map(|a| a.id), "wall_mm": wall, "gap_mm": gap, "opening_mm": opening, "size_mm": size, "volume_cm3": if closed { json!(round(volume / 1000.0, 100.0)) } else { Value::Null },
            "foot_mm2": round(foot, 1.0), "thin_mm2": round(thin, 1.0), "triangles": triangles.len(),
            "spots": spots.into_iter().take(50).map(|s| s.1).collect::<Vec<_>>(),
        }))
    }
}

/// How thick it is behind each corner of a mesh, in mm, and `most` where it is that or more. None
/// when it was stopped.
fn thickness(points: &[Vec3], triangles: &[[u32; 3]], most: f64, go: Go) -> Option<Vec<f32>> {
    let thick = walls(&Body::new(points, triangles), points, triangles, most, false, go)?;
    let mut sum = vec![(0.0f32, 0.0f32); points.len()];
    for (t, mm) in triangles.iter().zip(&thick) {
        for &c in t {
            let s = &mut sum[c as usize];
            *s = (s.0 + mm.min(most as f32), s.1 + 1.0);
        }
    }
    Some(sum.into_iter().map(|(all, n)| if n > 0.0 { all / n } else { most as f32 }).collect())
}

/// Dark red where there is next to nothing, orange at the thinnest wall there may be, then
/// yellow, and grey from `most` on. Each is lighter than the one before.
fn color(mm: f64, wall: f64, most: f64) -> [u8; 3] {
    const COLORS: [Vec3; 4] = [[130.0, 10.0, 30.0], [232.0, 100.0, 50.0], [248.0, 205.0, 110.0], [206.0, 208.0, 204.0]];
    let half = (wall + most) / 2.0;
    let (k, t) = match mm {
        _ if mm <= wall => (0, mm / wall),
        _ if mm <= half => (1, (mm - wall) / (half - wall)),
        _ => (2, ((mm - half) / (most - half)).min(1.0)),
    };
    std::array::from_fn(|i| (COLORS[k][i] + (COLORS[k + 1][i] - COLORS[k][i]) * t).round() as u8)
}

/// A copy of a mesh with the thickness of its walls as its colours, and up to how many mm those
/// go. None when it was stopped.
pub fn colored(m: &Model, limits: &Limits, go: Go) -> Option<(Model, f64)> {
    let (mesh, most) = (m.mesh(), CLEARLY * limits.wall);
    let thick = thickness(&mesh.positions(m.spacing), &mesh.triangles, most, go)?;
    let corners = mesh.corners.iter().zip(&thick).map(|(c, mm)| {
        let [r, g, b] = color(f64::from(*mm), limits.wall, most).map(u32::from);
        [c[0], c[1], c[2] & 0xff00_0000 | r | g << 8 | b << 16, c[3]]
    }).collect();
    Some((Model::finished(Mesh { corners, triangles: mesh.triangles.clone() }, m.spacing, m.level, ASIDE + next_version()), most))
}

pub fn volume(points: &[Vec3], triangles: &[[u32; 3]]) -> f64 {
    let from = points.first().copied().unwrap_or_default();
    triangles.par_iter().map(|t| { let [a, b, c] = t.map(|c| minus(points[c as usize], from)); dot(a, cross(b, c)) / 6.0 }).sum()
}

/// The sides of triangles that have no other triangle behind them.
fn open_sides(triangles: &[[u32; 3]]) -> Vec<(u32, u32)> {
    let mut all: Vec<(u32, u32, bool)> = triangles.par_iter().flat_map_iter(|t| (0..3).map(|k| (t[k], t[(k + 1) % 3]))).map(|(a, b)| (a.min(b), a.max(b), a > b)).collect();
    all.par_sort_unstable();
    all.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).filter(|s| s.len() % 2 == 1 || s.iter().filter(|s| s.2).count() * 2 != s.len()).map(|s| (s[0].0, s[0].1)).collect()
}

/// How thick it is behind each triangle, in mm, as far as it is less than `most`; with `outside`
/// how far it is to what is across from it. None when it was stopped.
pub fn walls(body: &Body, points: &[Vec3], triangles: &[[u32; 3]], most: f64, outside: bool, go: Go) -> Option<Vec<f32>> {
    const SOME: usize = 1 << 17;
    let side = if outside { 1.0 } else { -1.0 };
    let mut thick: Vec<f32> = Vec::with_capacity(triangles.len());
    for some in triangles.chunks(SOME) {
        if !go(thick.len() as f64 / triangles.len() as f64) {
            return None;
        }
        thick.par_extend(some.par_iter().map(|t| {
            let p = t.map(|c| points[c as usize]);
            let n = cross(minus(p[1], p[0]), minus(p[2], p[0]));
            let long = length(n);
            if long < 1e-12 {
                return f32::INFINITY;
            }
            let way = n.map(|v| side * v / long);
            let middle = std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
            // At an edge of the thing the other side is near as well, but that is no wall.
            match body.met(middle, way, 1e-6, most) {
                Some((far, face)) if side * dot(body.way(face), way) < ACROSS => far as f32,
                _ => f32::INFINITY,
            }
        }));
    }
    Some(thick)
}

/// Thin triangles that touch each other, and their area.
fn together(triangles: &[[u32; 3]], thick: &[f32], points: &[Vec3]) -> Vec<(Vec<u32>, f64)> {
    let thin: Vec<u32> = (0..triangles.len() as u32).filter(|n| thick[*n as usize].is_finite()).collect();
    let mut number: HashMap<u32, u32> = HashMap::new();
    for &n in &thin {
        for c in triangles[n as usize] {
            let next = number.len() as u32;
            number.entry(c).or_insert(next);
        }
    }
    let mut parent: Vec<u32> = (0..number.len() as u32).collect();
    for &n in &thin {
        let [a, b, c] = triangles[n as usize].map(|c| number[&c]);
        for o in [b, c] {
            let (a, o) = (root(&mut parent, a), root(&mut parent, o));
            parent[o as usize] = a;
        }
    }
    let mut groups: HashMap<u32, (Vec<u32>, f64)> = HashMap::new();
    for &n in &thin {
        let t = triangles[n as usize];
        let [a, b, c] = t.map(|c| points[c as usize]);
        let g = groups.entry(root(&mut parent, number[&t[0]])).or_default();
        g.0.push(n);
        g.1 += length(cross(minus(b, a), minus(c, a))) / 2.0;
    }
    groups.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crop::Block;
    use crate::edit::tests::work;
    use crate::problems::tests::{ball, wrong_edges};

    const USUAL: Want = Want { foot: Foot::Auto, table: None, cuts: Vec::new(), covered: false, detail: None };

    fn open_ball(wanted: impl Fn(Vec3) -> bool) -> Work {
        let mut mesh = Mesh::default();
        ball(&mut mesh, [100.0; 3], 20.0, 40);
        let p = mesh.positions(0.5);
        mesh.triangles.retain(|t| wanted(std::array::from_fn(|k| t.iter().map(|&c| p[c as usize][k]).sum::<f64>() / 3.0)));
        work(mesh, None)
    }

    fn ok(v: &Value, id: &str) -> Value {
        v["list"].as_array().unwrap().iter().find(|l| l["id"] == id).unwrap()["ok"].clone()
    }

    #[test]
    fn what_stood_on_a_table_gets_a_flat_foot_and_can_be_printed() {
        let mut w = open_ball(|p| p[2] > 86.0 && !(p[0] > 112.0 && p[2] < 98.0));
        let before = w.check_print(&Limits::of(&Value::Null), &mut |_| true).unwrap();
        assert!(before["ready"] == false && ok(&before, "closed") == false && ok(&before, "walls").is_null(), "{before}");
        let done = w.make_printable(USUAL, &mut |_| true).unwrap();
        assert!(!done["foot"].is_null() && done["moved_mm"][1].as_f64().unwrap() < 0.05 && done["lost_share"].as_f64().unwrap() < 0.001, "{done}");
        assert!(done["made_up_share"].as_f64().unwrap() > 0.1);
        assert_eq!(wrong_edges(w.model().mesh()), 0);
        let v = w.check_print(&Limits::of(&Value::Null), &mut |_| true).unwrap();
        assert!(v["ready"] == true && ["closed", "one", "through", "walls", "foot"].iter().all(|id| ok(&v, id) == true), "{v}");
        // It can be taken back like any edit.
        w.go_to(0).unwrap();
        assert_eq!(w.check_print(&Limits::of(&Value::Null), &mut |_| true).unwrap()["triangles"], before["triangles"]);
        assert_eq!(w.make_printable(USUAL, &mut |share| share < 0.5).unwrap_err(), STOPPED);
        assert_eq!(w.about().done, 0);
        // The foot reaches down to the table that was taken away, wherever the scan was put; not to one far below.
        let low = done["foot"].as_f64().unwrap();
        for (under, foot) in [(2.0, low - 2.0), (50.0, low)] {
            let done = w.make_printable(Want { table: Some(low - under), ..USUAL }, &mut |_| true).unwrap();
            assert!((done["foot"].as_f64().unwrap() - foot).abs() < 0.02, "{done}");
            w.go_to(0).unwrap();
        }
        // Nor to one that a person cut it off from; a cut beside it changes nothing.
        for (block, foot) in [(json!([null, null, low]), low), (json!([38.0, null, null]), low - 2.0)] {
            let cuts = vec![Cut::Box(Block::from_json(&json!({ "low_mm": block, "high_mm": [null, null, null] })).unwrap())];
            let done = w.make_printable(Want { table: Some(low - 2.0), cuts, ..USUAL }, &mut |_| true).unwrap();
            assert!((done["foot"].as_f64().unwrap() - foot).abs() < 0.02, "{done}");
            w.go_to(0).unwrap();
        }
    }

    #[test]
    fn what_was_held_in_the_hand_stays_round_below() {
        let mut w = open_ball(|p| p[0] < 118.0);
        let done = w.make_printable(USUAL, &mut |_| true).unwrap();
        assert!(done["foot"].is_null(), "{done}");
        let v = w.check_print(&Limits::of(&Value::Null), &mut |_| true).unwrap();
        assert!(v["ready"] == true && ok(&v, "foot").is_null(), "{v}");
    }

    #[test]
    fn a_thin_wall_is_found() {
        // A hollow ball whose inside touches the outside almost, on one side.
        let mut mesh = Mesh::default();
        ball(&mut mesh, [100.0; 3], 20.0, 40);
        let first = mesh.triangles.len();
        ball(&mut mesh, [104.5, 100.0, 100.0], 15.0, 30);
        mesh.triangles[first..].iter_mut().for_each(|t| t.swap(1, 2));
        let v = work(mesh, None).check_print(&Limits::of(&Value::Null), &mut |_| true).unwrap();
        assert!(ok(&v, "walls") == false && ok(&v, "one") == true && ok(&v, "closed") == true, "{v}");
        let spot = &v["spots"][0];
        // The space the test mesh is in lies 50 mm further left.
        assert!((spot["mm"].as_f64().unwrap() - 0.5).abs() < 0.1 && spot["at"][0].as_f64().unwrap() > 65.0, "{spot}");
    }

    #[test]
    fn each_way_of_printing_has_its_own_needs() {
        // A hollow ball with an even wall of 5 mm.
        let mut mesh = Mesh::default();
        ball(&mut mesh, [100.0; 3], 20.0, 40);
        let first = mesh.triangles.len();
        ball(&mut mesh, [100.0; 3], 15.0, 30);
        mesh.triangles[first..].iter_mut().for_each(|t| t.swap(1, 2));
        let mut w = work(mesh, None);
        let mut with = |p: Value| w.check_print(&Limits::of(&p), &mut |_| true).unwrap();
        let has = |v: &Value, id: &str| v["list"].as_array().unwrap().iter().any(|l| l["id"] == id);
        let v = with(json!({ "for": "filament" }));
        assert!(v["ready"] == true && !has(&v, "hollow") && ok(&v, "overhang").is_null() && ok(&v, "gaps") == true, "{v}");
        for (id, wall, opening) in [("resin", 0.4, 2.5), ("powder", 0.8, 3.5)] {
            let v = with(json!({ "for": id }));
            assert!(v["ready"] == false && ok(&v, "hollow") == false && !has(&v, "foot") && v["wall_mm"] == wall && v["opening_mm"] == opening, "{v}");
        }
        // Own numbers go before the usual ones.
        let v = with(json!({ "for": "powder", "wall_mm": 6, "opening_mm": 5 }));
        assert!(ok(&v, "walls") == false && v["wall_mm"] == 6.0 && v["opening_mm"] == 5.0 && v["gap_mm"] == 1.0, "{v}");
        let v = with(json!({}));
        assert!(v["ready"] == true && ok(&v, "hollow").is_null() && v["for"].is_null() && !has(&v, "gaps"), "{v}");
    }

    /// The share of the surface of a ball that looks elsewhere than outwards by over 15 degrees.
    fn rough(w: &Work) -> f64 {
        let (mut off, mut all) = (0.0, 0.0);
        for n in w.slots().collect::<Vec<u32>>() {
            let p = w.points(n);
            let way = cross(minus(p[1], p[0]), minus(p[2], p[0]));
            let out = minus(std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0), [100.0; 3]);
            // The cover of the hole is flat, and that is right.
            if out[0] > 17.0 {
                continue;
            }
            all += length(way);
            if dot(way, out) < 15f64.to_radians().cos() * length(way) * length(out) {
                off += length(way);
            }
        }
        off / all
    }

    #[test]
    fn what_was_seen_only_once_is_not_made_up() {
        let mut mesh = Mesh::default();
        ball(&mut mesh, [60.0; 3], 20.0, 60);
        let p = mesh.positions(0.5);
        mesh.corners.iter_mut().zip(&p).filter(|(_, p)| p[2] > 62.0).for_each(|(c, _)| c[3] = c[3] & !0xff | 1);
        let mut w = work(mesh, None);
        let told = w.make_printable(Want { foot: Foot::Open, covered: true, ..USUAL }, &mut |_| true).unwrap();
        assert!(told["open_mm"] == 0.0 && told["made_up_share"] == 0.0, "{told}");
    }

    #[test]
    fn a_watertight_one_gets_its_foot_too() {
        let mut mesh = Mesh::default();
        ball(&mut mesh, [100.0; 3], 20.0, 40);
        let p = mesh.positions(0.5);
        mesh.triangles.retain(|t| t.iter().all(|&c| p[c as usize][2] > 86.0));
        let (shape, _, _, told) = crate::tight::tight(crate::make::shape_of(mesh, 0.5), 0.5, &crate::tight::Stand::default(), &mut |_| Ok(())).unwrap();
        assert!(told.unwrap().ends_with("not scanned."));
        let mut w = work(crate::make::mesh_of(shape, 0.5), None);
        let done = w.make_printable(Want { covered: true, ..USUAL }, &mut |_| true).unwrap();
        let v = w.check_print(&Limits::of(&Value::Null), &mut |_| true).unwrap();
        // 28 mm wide where it was cut.
        assert!(!done["foot"].is_null() && ok(&v, "foot") == true && v["foot_mm2"].as_f64().unwrap() > 500.0, "{done} {v}");
    }

    #[test]
    fn asking_for_more_than_there_is_does_not_make_it_rough() {
        let mut w = open_ball(|p| p[0] < 118.0);
        let spacing = w.spacing;
        let done = w.make_printable(Want { detail: Some(0.1), ..USUAL }, &mut |_| true).unwrap();
        assert!((done["detail_mm"].as_f64().unwrap() - FINEST * spacing).abs() < 0.001, "{done}");
        let fine = rough(&w);
        w.go_to(0).unwrap();
        w.make_printable(USUAL, &mut |_| true).unwrap();
        let usual = rough(&w);
        println!("rough: {fine:.4} at the finest, {usual:.4} as usual");
        assert!(fine < 0.01 && usual < 0.01, "{fine} and {usual}");
    }

    #[test]
    fn walls_get_colours_by_how_thick_they_are() {
        assert_eq!([0.0, 0.8, 1.6, 2.4, 9.0].map(|mm| color(mm, 0.8, 2.4)[0]), [130, 232, 248, 206, 206]);
        let light = |mm: f64| color(mm, 0.8, 2.4).iter().map(|v| u32::from(*v)).sum::<u32>();
        assert!((0..24).all(|i| light(f64::from(i) / 10.0) <= light(f64::from(i + 1) / 10.0) + 1));
        // The wall is 0.5 mm on the right and 9.5 mm on the left.
        let mut mesh = Mesh::default();
        ball(&mut mesh, [100.0; 3], 20.0, 40);
        let first = mesh.triangles.len();
        ball(&mut mesh, [104.5, 100.0, 100.0], 15.0, 30);
        mesh.triangles[first..].iter_mut().for_each(|t| t.swap(1, 2));
        let w = work(mesh, None);
        let m = w.model().clone();
        let (out, most) = colored(&m, &Limits::of(&Value::Null), &mut |_| true).unwrap();
        assert!((most - 2.4).abs() < 1e-9 && out.version > ASIDE && out.mesh().triangles.len() == m.mesh().triangles.len());
        let p = out.mesh().positions(out.spacing);
        let ends = |right: bool| p.iter().zip(&out.mesh().corners).max_by(|a, b| { let v = a.0[0].total_cmp(&b.0[0]); if right { v } else { v.reverse() } }).unwrap().1[2] & 0xff_ffff;
        assert_eq!(ends(false), 0xcc_d0ce);
        let [r, g, b] = [0, 8, 16].map(|s| ends(true) >> s & 0xff);
        assert!(r > 150 && g < 100 && b < 60, "{r} {g} {b}");
        assert!(colored(&m, &Limits::of(&Value::Null), &mut |_| false).is_none());
    }

    #[test]
    fn an_open_surface_is_one_piece_whichever_way_it_faces() {
        for low in [true, false] {
            let mut w = open_ball(|p| (p[0] + p[1] + p[2] < 285.0) == low);
            let v = w.check_print(&Limits::of(&Value::Null), &mut |_| true).unwrap();
            let one = v["list"].as_array().unwrap().iter().find(|l| l["id"] == "one").unwrap();
            assert!(one["ok"] == true && one["say"] == "One piece" && ok(&v, "closed") == false, "{v}");
        }
    }

    #[test]
    fn a_narrow_gap_is_told() {
        // Two balls with half a mm between them. Each side of the gap is a place.
        let mut mesh = Mesh::default();
        ball(&mut mesh, [100.0; 3], 20.0, 40);
        ball(&mut mesh, [140.5, 100.0, 100.0], 20.0, 40);
        let v = work(mesh, None).check_print(&Limits::of(&json!({ "for": "powder" })), &mut |_| true).unwrap();
        assert!(ok(&v, "gaps").is_null() && v["list"].as_array().unwrap().iter().any(|l| l["say"].as_str().unwrap().contains("in 2 places")), "{v}");
    }

    /// DFM_SCAN=folder DFM_OUT=folder: what becomes of a real scan.
    #[test]
    #[ignore = "needs a scan with a mesh"]
    fn a_real_scan_is_made_printable() {
        let [dir, out] = ["DFM_SCAN", "DFM_OUT"].map(|k| std::path::PathBuf::from(std::env::var(k).unwrap()));
        let made = crate::make::Made::load(&dir, Vec::new()).unwrap().unwrap();
        let plain = made.make.triangles.is_none() && made.make.within.is_none();
        let mut w = Work::new(&made, None).unwrap();
        let took = |name: &str, w: &mut Work, what: &mut dyn FnMut(&mut Work) -> Value| { let from = std::time::Instant::now(); let v = what(w); println!("{name}: {:.0} ms\n{v:#}", from.elapsed().as_secs_f64() * 1000.0); v };
        // Tells when each twentieth of it began.
        let clock = || { let (from, mut last) = (std::time::Instant::now(), 0); move |share: f64| { let now = (share * 20.0) as i32 + 1; if now > last { last = now; print!("{share:.2} at {} ms, ", from.elapsed().as_millis()); } true } };
        took("before", &mut w, &mut |w| w.check_print(&Limits::of(&json!({ "for": "filament" })), &mut clock()).unwrap());
        took("make printable", &mut w, &mut |w| w.make_printable(Want { foot: Foot::Auto, table: made.no_table.then_some(0.0), cuts: made.cuts.clone(), covered: made.make.kind == crate::make::Kind::Watertight && plain, detail: None }, &mut clock()).unwrap());
        let v = took("after", &mut w, &mut |w| w.check_print(&Limits::of(&json!({ "for": "filament" })), &mut clock()).unwrap());
        let from = std::time::Instant::now();
        let (colors, _) = colored(w.model(), &Limits::of(&Value::Null), &mut |_| true).unwrap();
        println!("colours of the walls: {} ms", from.elapsed().as_millis());
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("walls.ply"), colors.mesh().ply(colors.spacing, &colors.level)).unwrap();
        println!("wrong edges {}, problems {:?}", wrong_edges(w.model().mesh()), w.problems().iter().fold(HashMap::<&str, usize>::new(), |mut m, p| { *m.entry(p.why).or_default() += 1; m }));
        let kept = made.with(w.model().clone());
        std::fs::create_dir_all(&out).unwrap();
        kept.save(&out).unwrap();
        assert!(ok(&v, "closed") == true && ok(&v, "one") == true);
    }
}
