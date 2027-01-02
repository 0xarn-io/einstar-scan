//! Gaps in the model that the scanner never looked into, so that another pass can close them.
//! Openings the object has itself were looked into often, and so was what is too dark or shiny
//! to be seen: another pass changes nothing there. Looked for only when someone asks.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::calibration::{mul, Vec3};
use crate::cover::{Cell, Cover, CELL, ENOUGH};
use crate::finish::{length, minus, open_edges, rims, Cut, Finish, Holes};
use crate::live::Shared;
use crate::mesh::{direction, position, root, Mesh};
use crate::parts::{aside, Model};
use crate::track::dot;

/// A gap to go back to, in the levelled space.
#[derive(Clone, Debug)]
pub struct Spot {
    pub at: Vec3,
    /// Away from the surface, to where the scanner should be.
    pub facing: Vec3,
    /// About how far it reaches, in mm.
    pub radius: f64,
    /// Its edge on the surface, all the way round.
    pub edge: Vec<Vec3>,
    /// It reaches over much of the object.
    pub large: bool,
    /// Which side of the object it is on, seen from where the scanner was last.
    pub side: &'static str,
}

/// What another pass could do for a model.
#[derive(Default)]
pub struct Thin {
    /// The model it was looked for in.
    pub version: u64,
    /// The largest first, and not more than `MOST`.
    pub spots: Vec<Spot>,
    /// What is to be said instead of something about the spots.
    pub instead: Option<&'static str>,
    /// A side that was not seen at all.
    pub unseen: Option<&'static str>,
    /// The share of what the scanner pointed at that it saw well so often that more looks add little.
    pub well: f64,
}

const MOST: usize = 20;
/// Of what the scanner pointed at most, this share has to be seen often enough before single
/// places are worth a word, and this share well before it is praised. After 15 frames mostly less
/// than half was seen well, in finished scans mostly more than 0.8.
const BEGUN: f64 = 0.6;
const LITTLE: &str = "Not enough was scanned yet to look for gaps. Go over the object once more";
const POOR: &str = "No gaps found, but much of it was scanned too little. Go over it once more";
pub const WELL: &str = "No gaps found";
/// Someone who sees holes in the model has to know why none of them is marked.
const OPEN: &str = "No gaps left to scan. What is still open was looked into often, and nothing was seen there";
const BELOW: &str = "No gaps found. The underside was not scanned";
/// Whatever was seen well from there, a scan has not begun before the scanner was moved this far,
/// in mm.
const MOVED: f64 = 100.0;
const ONCE: &str = "Scanned from one place only so far. Move the scanner around the object";
const FAILED: &str = "Looking for gaps failed. Press Find Gaps again";
const CUT: &str = "No gaps found. The edges of your cuts are not counted";
/// An edge belongs to a cut when this share of it runs along one.
const ALONG: f64 = 0.1;
/// So many cells are worth a word: about 3 cm across.
const PATCH: usize = 14;
/// The table itself is not of interest, nor is what touches it, in mm. Farther away it may seem
/// to lie this much higher.
const TABLE: f64 = 8.0;
const SLOPE: f64 = 25.0;
/// Smaller gaps than this close by themselves or can be filled: the distance around, in mm.
const SMALL: f64 = 40.0;
/// Without a table, the edge of a larger one is mostly where the object or the scan ends.
const ROUND_ALL: f64 = 500.0;
/// Where an edge comes up from the table, or from a cut, and goes back to it, what it goes round
/// is a gap when the edge is this long and goes this far away from there, in mm.
const OPEN_EDGE: [f64; 2] = [60.0, 15.0];
/// A gap that reaches over this much of the object is called large.
const LARGE: f64 = 0.4;
/// A slit this small, in square mm, is where two surfaces touch.
const SLIT: f64 = 50.0;
/// Looked into by so many frames, a gap would be closed if it could be: about two seconds. In
/// the scans this was tried with, every opening of the object itself had more.
const TRIED: usize = 30;
/// An edge is told with no more points than this.
const POINTS: usize = 160;

impl Thin {
    /// What to do, in one line.
    pub fn advice(&self) -> String {
        if let Some(text) = self.instead {
            return text.into();
        }
        if let Some(side) = self.unseen {
            return format!("The {side} was not scanned. Go round to it");
        }
        // Where they are is marked on the model. A large one is worth going round for.
        if let Some(Spot { large: true, side, .. }) = self.spots.first() {
            return match self.spots.len() - 1 {
                0 => format!("Large gap on the {side}. Go over that side again"),
                1 => format!("Large gap on the {side}, and 1 smaller. Go over that side first"),
                n => format!("Large gap on the {side}, and {n} smaller. Go over that side first"),
            };
        }
        match self.spots.len() {
            0 => WELL.into(),
            1 => "1 gap found. Point the scanner straight into it".into(),
            n => format!("{n} gaps found. Point the scanner straight into each of them"),
        }
    }

    pub fn json(&self) -> Value {
        let round = |v: Vec3| v.map(|v| (v * 100.0).round() / 100.0);
        json!({
            "version": self.version, "advice": self.advice(), "well_share": (self.well * 1000.0).round() / 1000.0,
            "spots": self.spots.iter().map(|s| json!({ "at": round(s.at), "facing": round(s.facing), "radius_mm": s.radius.round(), "large": s.large, "edge": s.edge.iter().map(|p| round(*p)).collect::<Vec<_>>(), "side": s.side })).collect::<Vec<_>>(),
        })
    }
}

fn unit(v: Vec3) -> Vec3 {
    let l = length(v).max(1e-9);
    v.map(|x| x / l)
}

/// Where ahead is for whoever looks along `look` with `up` at the top of the image. Nearly
/// straight down, the top of the image tells better than how the hand happened to be tilted.
fn ahead(look: Vec3, up: Vec3) -> Vec3 {
    if look[0].hypot(look[1]) < 0.35 { up } else { look }
}

/// Going round, from the one that faces the scanner, as seen from there. People know where they
/// hold it, but not what the program takes for the front.
const ROUND: [&str; 4] = ["near side", "right side", "far side", "left side"];

/// Which side faces that way, when the scanner looks along `ahead`; both levelled.
fn side(facing: Vec3, ahead: Vec3) -> &'static str {
    if facing[2].abs() > 0.75 {
        return if facing[2] > 0.0 { "top" } else { "underside" };
    }
    let flat = unit([ahead[0], ahead[1], 0.0]);
    // To the right of someone who looks that way.
    let right = [flat[1], -flat[0], 0.0];
    let (towards, aside) = (-dot(facing, flat), dot(facing, right));
    match () {
        () if towards.abs() >= aside.abs() => if towards > 0.0 { ROUND[0] } else { ROUND[2] },
        () if aside > 0.0 => ROUND[1],
        () => ROUND[3],
    }
}

/// Which piece of the surface each corner belongs to.
fn pieces(mesh: &Mesh) -> Vec<u32> {
    let mut piece: Vec<u32> = (0..mesh.corners.len() as u32).collect();
    for t in &mesh.triangles {
        let a = root(&mut piece, t[0]);
        for &o in &t[1..] {
            let b = root(&mut piece, o);
            piece[b as usize] = a;
        }
    }
    (0..piece.len() as u32).map(|i| root(&mut piece, i)).collect()
}

/// How long an edge is, in mm; also back to its beginning if it is closed.
fn walk(points: &[Vec3], closed: bool) -> f64 {
    let back = if closed { length(minus(points[0], points[points.len() - 1])) } else { 0.0 };
    points.windows(2).map(|w| length(minus(w[1], w[0]))).sum::<f64>() + back
}

/// How far an open edge goes away from the straight line between its ends, in mm.
fn off(points: &[Vec3]) -> f64 {
    let (first, last) = (points[0], points[points.len() - 1]);
    let way = unit(minus(last, first));
    let far = |p: &Vec3| {
        let v = minus(*p, first);
        length(std::array::from_fn(|k| v[k] - dot(v, way) * way[k]))
    };
    points.iter().map(far).fold(0.0, f64::max)
}

/// The parts of a closed walk between places that are marked. A few marked ones in a row are as
/// good as one.
fn between(marked: &[bool]) -> Vec<Vec<usize>> {
    let n = marked.len();
    let Some(from) = marked.iter().position(|m| *m) else { return vec![(0..n).collect()] };
    let round: Vec<usize> = (1..=n).map(|i| (from + i) % n).collect();
    round.split(|i| marked[*i]).filter(|part| !part.is_empty()).map(<[usize]>::to_vec).collect()
}

/// The area a rim goes round, as a direction out of it that is as long as the area is large.
fn area(rim: &[Vec3]) -> Vec3 {
    let cross = |a: Vec3, b: Vec3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    (1..rim.len().saturating_sub(1)).map(|i| cross(minus(rim[i], rim[0]), minus(rim[i + 1], rim[0])).map(|v| v / 2.0)).fold([0.0; 3], add)
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|k| a[k] + b[k])
}

/// Which way one looks out of the hole with this rim, where the surface faces as `normals`
/// tell. None for the outer edge of a loose piece, which goes round the other way.
fn out_of(rim: &[Vec3], normals: &[Vec3]) -> Option<Vec3> {
    let out = unit(area(rim));
    let normal = normals.iter().copied().fold([0.0; 3], add).map(|v| v / normals.len().max(1) as f64);
    (dot(out, normal) > -0.2).then_some(out)
}

/// The side of `ROUND` that was not seen at all, if there is one, by how many cells face each
/// way. One or two can be a mistake.
fn unseen(seen: [usize; 4]) -> Option<usize> {
    [2, 3, 1, 0].into_iter().find(|&k| seen.iter().sum::<usize>() >= 3 * PATCH && seen[k] <= 2)
}

pub fn find(cover: &Cover, model: &Model) -> Thin {
    // Which side is the top or the table does not change when someone moves the scan.
    let level = model.base;
    let little = Thin { version: model.version, instead: Some(LITTLE), ..Thin::default() };
    let Some(last) = cover.last else { return little };
    let ahead = ahead(mul(&level.r, [0, 1, 2].map(|k| last.r[k][2])), mul(&level.r, [0, 1, 2].map(|k| -last.r[k][1])));
    let above = |p: Vec3| !model.table || p[2] > TABLE;
    let mut cells: HashMap<[i32; 3], (Vec3, &Cell)> = cover.cells().map(|(p, c)| (p.map(|v| (v / CELL).floor() as i32), (level.apply(p), c))).filter(|(_, (p, c))| above(*p) && (!model.table || p[2] > SLOPE || mul(&level.r, facing(c))[2] < 0.9)).collect();
    // What was cut away is not of interest, but it was seen.
    let mut gone = Vec::new();
    cells.retain(|_, (p, c)| {
        let stays = !model.finish.cuts.iter().any(|cut| cut.hides(*p));
        if !stays {
            gone.push(side(mul(&level.r, facing(c)), ahead));
        }
        stays
    });
    // The object is what the scanner was pointed at; the room behind it is not of interest.
    let often = cells.values().map(|(_, c)| c.aimed).max().unwrap_or(0) / 4;
    let good: Vec<Vec3> = cells.values().filter(|(_, c)| c.well >= ENOUGH && c.aimed >= often.max(ENOUGH)).map(|(p, _)| *p).collect();
    let aimed: Vec<&(Vec3, &Cell)> = cells.values().filter(|(_, c)| c.aimed >= often.max(1)).collect();
    let share = |is: fn(&Cell) -> bool| aimed.iter().filter(|(_, c)| is(c)).count() as f64 / aimed.len().max(1) as f64;
    if aimed.len() < PATCH || share(|c| c.looks >= ENOUGH) < BEGUN {
        return little;
    }
    let little = Thin { well: share(|c| c.well >= ENOUGH), ..little };
    // Where hardly anything was seen well, that is what to go over again.
    let good = if good.len() < PATCH { aimed.iter().map(|(p, _)| *p).collect() } else { good };
    let [low, high] = [0.03, 0.97].map(|part| {
        std::array::from_fn::<f64, 3, _>(|k| {
            let mut all: Vec<f64> = good.iter().map(|p| p[k]).collect();
            let at = ((all.len() - 1) as f64 * part) as usize;
            *all.select_nth_unstable_by(at, f64::total_cmp).1
        })
    });
    let inside = |p: Vec3| (0..3).all(|k| (low[k] - 2.0 * CELL..=high[k] + 2.0 * CELL).contains(&p[k]));

    // What stands on a table can be walked round. Without one it may be a wall, or a part of
    // something big.
    let seen = ROUND.map(|name| cells.values().filter(|(p, c)| inside(*p) && side(mul(&level.r, facing(c)), ahead) == name).count() + gone.iter().filter(|g| **g == name).count());
    let unseen = unseen(seen).filter(|_| model.table);

    // Without the table, also when the person sees it: with it everything around is one piece, and
    // what stands on it has no edges.
    let mesh = Finish { points: false, holes: Holes::Keep, no_table: true, ..model.finish.clone() }.build(model.mesh().corners.clone(), model.spacing, &level, model.table);
    let (spots, cut, open) = gaps(cover, &mesh, model, ahead);
    if spots.is_empty() && unseen.is_none() {
        if little.well < BEGUN {
            return Thin { instead: Some(POOR), ..little };
        }
        if cover.moved < MOVED {
            return Thin { instead: Some(ONCE), ..little };
        }
        // On a table nobody can see it; the object has to be turned over for that.
        let below = || model.table && !cells.values().any(|(p, c)| inside(*p) && mul(&level.r, facing(c))[2] < -0.75);
        let more = if open { Some(OPEN) } else if cut { Some(CUT) } else { below().then_some(BELOW) };
        if more.is_some() {
            return Thin { instead: more, ..little };
        }
    }
    Thin { spots, instead: None, unseen: unseen.map(|k| ROUND[k]), ..little }
}

/// The cell of `Cover` a place is in.
fn place(p: Vec3) -> [i32; 3] {
    p.map(|v| (v / CELL).floor() as i32)
}

/// Whether this place on an edge is where something was cut away: a step further on, a cut hides
/// what is there.
fn cut_here(cuts: &[Cut], p: Vec3, spacing: f64) -> bool {
    let ways = (0..27).map(|i| [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1].map(f64::from)).filter(|w| length(*w) > 0.0);
    ways.into_iter().any(|w| {
        let next = add(p, unit(w).map(|v| v * 2.5 * spacing));
        cuts.iter().any(|cut| cut.hides(next))
    })
}

/// The gaps in the object's surface that were hardly looked into, the largest first. Also tells
/// whether there would be more, were they not the edges of cuts, and whether there are openings
/// that were looked into often.
fn gaps(cover: &Cover, mesh: &Mesh, model: &Model, ahead: Vec3) -> (Vec<Spot>, bool, bool) {
    let (spacing, level, table) = (model.spacing, model.base, model.table);
    let above = |p: Vec3| !table || p[2] > TABLE;
    let point = |i: u32| level.apply(position(&mesh.corners[i as usize], spacing));
    // The object is the piece the scanner was pointed at; the others are the room, or scraps.
    let stays = |p: Vec3| above(p) && !model.finish.cuts.iter().any(|cut| cut.hides(p));
    let aimed: HashMap<[i32; 3], u16> = cover.cells().filter(|(p, _)| stays(level.apply(*p))).map(|(p, c)| (place(p), c.aimed)).collect();
    let often = aimed.values().max().unwrap_or(&0) / 4;
    let piece = pieces(mesh);
    let mut sizes: HashMap<u32, (usize, usize)> = HashMap::new();
    for (corner, p) in mesh.corners.iter().zip(&piece) {
        let at = position(corner, spacing);
        if above(level.apply(at)) {
            let size = sizes.entry(*p).or_default();
            size.0 += usize::from(aimed.get(&place(at)).is_some_and(|a| *a >= often.max(1)));
            size.1 += 1;
        }
    }
    let object = sizes.into_iter().max_by_key(|(p, n)| (*n, *p)).map(|(p, _)| p);
    let back = level.inverse();
    let (mut spots, mut cut, mut open): (Vec<(f64, Spot)>, bool, bool) = (Vec::new(), false, false);
    let mut extent = [[f64::MAX; 3], [f64::MIN; 3]];
    for p in (0..).zip(&piece).filter(|(_, p)| Some(**p) == object).map(|(i, _)| point(i)) {
        (0..3).for_each(|k| (extent[0][k], extent[1][k]) = (extent[0][k].min(p[k]), extent[1][k].max(p[k])));
    }
    let across = length(minus(extent[1], extent[0]));
    for rim in rims(&open_edges(mesh)).into_iter().filter(|r| Some(piece[r[0] as usize]) == object) {
        let all: Vec<Vec3> = rim.iter().map(|&i| point(i)).collect();
        if walk(&all, true) < SMALL {
            continue;
        }
        // Where it stands on the table, and where something was cut away, nothing is missing.
        let along: Vec<bool> = all.iter().map(|p| cut_here(&model.finish.cuts, *p, spacing)).collect();
        let ends: Vec<bool> = all.iter().zip(&along).map(|(p, a)| *a || !above(*p)).collect();
        let whole = ends.iter().filter(|e| **e).count() as f64 <= ALONG * all.len() as f64;
        let parts = if whole { vec![(0..all.len()).collect()] } else { between(&ends) };
        for part in parts {
            let points: Vec<Vec3> = part.iter().map(|&i| all[i]).collect();
            let around = walk(&points, whole);
            let size = length(area(&points));
            if around < SMALL || size < SLIT || !table && around > ROUND_ALL || !whole && (around < OPEN_EDGE[0] || off(&points) < OPEN_EDGE[1]) {
                continue;
            }
            let at = points.iter().copied().fold([0.0; 3], add).map(|v| v / points.len() as f64);
            let normals: Vec<Vec3> = part.iter().map(|&i| mul(&level.r, direction(&mesh.corners[rim[i] as usize]).map(f64::from))).collect();
            // What stands on a table has no outer edge. A sheet has, such as a wall or a relief:
            // there the edge goes round the surface and not round something that is missing.
            let facing = match out_of(&points, &normals) {
                Some(facing) => facing,
                None if table => unit(area(&points)),
                None => continue,
            };
            // The table itself, which seems to lie higher farther away.
            if table && at[2] < SLOPE && facing[2].abs() > 0.9 {
                continue;
            }
            // Its middle, and places half way to the edge all round.
            let half = (0..12).map(|i| points[i * points.len() / 12]).map(|p| std::array::from_fn(|k| at[k] + 0.45 * (p[k] - at[k])));
            let places: Vec<Vec3> = std::iter::once(at).chain(half).map(|p| back.apply(p)).collect();
            if cover.looked_into(&places, mul(&back.r, facing), TRIED) >= TRIED {
                open = true;
                continue;
            }
            let radius = points.iter().map(|p| length(minus(*p, at))).sum::<f64>() / points.len() as f64;
            let reach = length(std::array::from_fn(|k| {
                let of = || points.iter().map(|p| p[k]);
                of().fold(f64::MIN, f64::max) - of().fold(f64::MAX, f64::min)
            }));
            let edge = points.iter().step_by(points.len().div_ceil(POINTS)).copied().collect();
            spots.push((size, Spot { at, facing, radius, edge, large: reach > LARGE * across, side: side(facing, ahead) }));
        }
        cut |= !whole && along.contains(&true);
    }
    spots.sort_by(|a, b| b.0.total_cmp(&a.0));
    let placed = |s: Spot| Spot { at: model.place.apply(s.at), facing: mul(&model.place.r, s.facing), edge: s.edge.iter().map(|p| model.place.apply(*p)).collect(), ..s };
    (spots.into_iter().take(MOST).map(|s| placed(s.1)).collect(), cut, open)
}

fn facing(c: &Cell) -> Vec3 {
    unit(c.facing.map(f64::from))
}

/// Looks when someone asks while scanning waits, and again when the model is another one.
pub fn work_loop(shared: &Shared) {
    let mut done: Option<(u64, Arc<Cover>)> = None;
    loop {
        let (cover, model) = {
            let mut state = shared.lock();
            loop {
                if state.quit {
                    return;
                }
                let j = &mut state.joining;
                let waits = (!j.on || j.still) && j.adding.is_none();
                if !waits || !(j.checking || j.advising) {
                    j.put_away();
                }
                let due = match (&j.cover, &j.model) {
                    (Some(cover), Some(model)) if model.frames > 0 && !model.behind => Some((cover.clone(), model.clone())),
                    _ => None,
                };
                if due.is_none() {
                    (done, j.thin) = (None, None);
                }
                match due {
                    Some((c, m)) if !done.as_ref().is_some_and(|d| d.0 == m.version && Arc::ptr_eq(&d.1, &c)) => break (c, m),
                    _ => state = shared.wait(state, Duration::from_secs(1)),
                }
            }
        };
        // Scanning goes on without advice, should this ever fail.
        let thin = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| aside(|| find(&cover, &model))));
        let thin = Arc::new(thin.unwrap_or_else(|_| Thin { version: model.version, instead: Some(FAILED), ..Thin::default() }));
        shared.update(|s| {
            // Not when it is of another scan by now.
            if s.joining.cover.as_ref().is_some_and(|c| Arc::ptr_eq(c, &cover)) {
                s.joining.thin = Some(thin);
            }
        });
        done = Some((model.version, cover));
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::depth::Live;
    use crate::scan::tests::LENS;
    use crate::track::{Pose, Surface};

    pub fn example() -> Thin {
        Thin { version: 1, spots: vec![Spot { at: [1.0, 2.0, 30.0], facing: [0.0, 0.0, 1.0], radius: 20.0, edge: vec![[21.0, 2.0, 30.0], [1.0, 22.0, 30.0], [-19.0, 2.0, 30.0]], large: false, side: "top" }], ..Thin::default() }
    }

    /// The gaps of a model at which nobody looked again.
    pub fn of(model: &Model) -> Thin {
        Thin { version: model.version, spots: gaps(&Cover::default(), model.mesh(), model, [0.0, 1.0, 0.0]).0, ..Thin::default() }
    }

    /// A wall that stands up, with a slit from the top down to the floor in it or not.
    #[test]
    fn a_gap_may_reach_down_to_the_table() {
        let step = 4.0;
        let mut mesh = Mesh { corners: Vec::new(), triangles: Vec::new() };
        let (wide, high) = (200u32, 50u32);
        let n = crate::mesh::folded([0.0, -1.0, 0.0]) << 16;
        (0..high).flat_map(|b| (0..wide).map(move |a| (a, b))).for_each(|(a, b)| mesh.corners.push([(a + 10) * 32 | (75 * 32) << 16, b * 32 | n, 0x808080, 40]));
        for (a, b) in (0..high - 1).flat_map(|b| (0..wide - 1).map(move |a| (a, b))).filter(|(a, b)| !((90..100).contains(a) && *b < 40)) {
            let c = |a: u32, b: u32| b * wide + a;
            mesh.triangles.extend([[c(a, b), c(a + 1, b), c(a, b + 1)], [c(a + 1, b), c(a + 1, b + 1), c(a, b + 1)]]);
        }
        let mut model = Model::finished(Mesh { corners: Vec::new(), triangles: Vec::new() }, step, Pose::default(), 1);
        let look = |model: &Model| gaps(&Cover::default(), &mesh, model, [0.0, 1.0, 0.0]).0;
        // A sheet that hangs somewhere ends where it ends.
        assert!(look(&model).is_empty());
        model.table = true;
        let found = look(&model);
        // On a table the way behind it is missing, and then the slit, seen from the front.
        assert_eq!(found.iter().map(|s| (s.side, s.large)).collect::<Vec<_>>(), [(ROUND[2], true), (ROUND[0], false)]);
        let slit = &found[1];
        assert!(slit.edge.iter().all(|p| (399.0..441.0).contains(&p[0]) && p[2] > TABLE && p[2] < 161.0), "{slit:?}");
        // Cut off just above the floor, nothing changes but where it ends.
        let (view, y) = ([0.001, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.001, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0], 0.0205);
        model.finish.cuts = vec![Cut::new(&view, &[-1.0, -1.0, 1.0, -1.0, 1.0, y, -1.0, y]).unwrap()];
        assert!(look(&model).iter().all(|s| s.edge.iter().all(|p| p[2] > 20.0)) && look(&model).len() == 2);
    }

    #[test]
    fn an_edge_falls_into_parts_between_marks() {
        let t = true;
        let f = false;
        assert_eq!(between(&[f, f, t, f, f, f, t, t, f]), [vec![3, 4, 5], vec![8, 0, 1]]);
        assert_eq!(between(&[f, f, f]), [vec![0, 1, 2]]);
        assert!(between(&[t, t]).is_empty());
    }

    #[test]
    fn sides_are_as_seen_from_the_scanner() {
        // Looking along y, and a little down.
        let ahead = [0.0, 0.8, -0.6];
        let all = [([0.0, -1.0, 0.0], ROUND[0]), ([0.0, 1.0, 0.1], ROUND[2]), ([1.0, 0.2, 0.0], ROUND[1]), ([-0.9, 0.0, 0.3], ROUND[3]), ([0.1, 0.0, 0.99], "top"), ([0.0, 0.0, -1.0], "underside")];
        for (facing, name) in all {
            assert_eq!(side(facing, ahead), name);
        }
    }

    #[test]
    fn a_side_that_was_never_seen_is_missed() {
        // One scan after 40, 80, 160 and 252 frames, then what was seen little but was seen, and
        // something flat.
        for (seen, side) in [([58, 0, 0, 12], Some(2)), ([0, 0, 45, 23], Some(1)), ([47, 10, 40, 5], None), ([42, 25, 43, 26], None), ([885, 15, 44, 167], None), ([21, 7, 0, 0], None)] {
            assert_eq!(unseen(seen), side, "{seen:?}");
        }
    }

    #[test]
    fn from_above_the_top_of_the_image_is_ahead() {
        assert_eq!(ahead([0.1, 0.0, -0.99], [0.0, 1.0, 0.1]), [0.0, 1.0, 0.1]);
        assert_eq!(ahead([0.0, 0.8, -0.6], [0.0, 0.6, 0.8]), [0.0, 0.8, -0.6]);
    }

    #[test]
    fn the_edge_of_a_loose_piece_is_no_hole() {
        let look = |leave_out: fn(Vec3) -> bool| {
            let mesh = crate::finish::tests::ball(leave_out);
            let rim = rims(&open_edges(&mesh)).into_iter().max_by_key(Vec::len).unwrap();
            let (points, normals): (Vec<_>, Vec<_>) = rim.iter().map(|&i| &mesh.corners[i as usize]).map(|c| (position(c, 1.0), direction(c).map(f64::from))).unzip();
            out_of(&points, &normals)
        };
        // Open below, and only a piece of the top.
        assert!(look(|p| p[2] < -0.8).is_some_and(|v| v[2] < -0.9));
        assert_eq!(look(|p| p[2] < 0.8), None);
        // Of half a ball the other half is missing.
        assert!(look(|p| p[2] < 0.0).is_some_and(|v| v[2] < -0.9));
    }

    #[test]
    fn advice_says_what_to_do() {
        let thin = |n| Thin { spots: vec![Spot { side: ROUND[3], ..example().spots.remove(0) }; n], ..Thin::default() };
        assert_eq!(thin(1).advice(), "1 gap found. Point the scanner straight into it");
        assert_eq!(thin(3).advice(), "3 gaps found. Point the scanner straight into each of them");
        assert_eq!(Thin { unseen: Some(ROUND[2]), ..thin(2) }.advice(), "The far side was not scanned. Go round to it");
        assert_eq!(Thin::default().advice(), WELL);
    }

    #[test]
    fn a_scan_just_begun_is_not_praised() {
        let depth = crate::scan::tests::photograph(&crate::scan::tests::place(0.0), true, 1);
        let surface = Surface::new(&depth, Live::SIZE, LENS, crate::scan::RANGE, 2);
        let model = Model::finished(crate::mesh::Mesh { corners: Vec::new(), triangles: Vec::new() }, 1.0, Pose::default(), 1);
        let mut cover = Cover::default();
        assert_eq!(find(&cover, &model).advice(), LITTLE);
        let mut said = Vec::new();
        for _ in 0..2 * ENOUGH {
            cover.add(&surface, &crate::scan::tests::place(0.0));
            said.push(find(&cover, &model).advice());
        }
        // Most of it was seen at a slant only.
        assert!(said[0] == LITTLE && said.iter().all(|s| s == LITTLE || s == POOR) && said.last().unwrap() == POOR, "{said:?}");
    }

    /// A wall with two holes, and beside it a scrap with one.
    #[test]
    fn only_gaps_nobody_looked_into_are_told() {
        let (step, mut mesh) = (4.0, Mesh { corners: Vec::new(), triangles: Vec::new() });
        let mut wall = |x: std::ops::Range<u32>, holes: &[u32]| {
            let first = mesh.corners.len() as u32;
            let (wide, high) = (x.len() as u32, 50);
            let n = crate::mesh::folded([0.0, 0.0, -1.0]) << 16;
            (0..high).flat_map(|b| x.clone().map(move |a| (a, b))).for_each(|(a, b)| mesh.corners.push([a * 32 | b * 32 << 16, 75 * 32 | n, 0x808080, 40]));
            for (a, b) in (0..high - 1).flat_map(|b| (0..wide - 1).map(move |a| (a, b))) {
                if holes.iter().any(|h| (*h..h + 6).contains(&(a + x.start)) && (22..28).contains(&b)) {
                    continue;
                }
                let c = |a: u32, b: u32| first + b * wide + a;
                mesh.triangles.extend([[c(a, b), c(a, b + 1), c(a + 1, b)], [c(a + 1, b), c(a, b + 1), c(a + 1, b + 1)]]);
            }
        };
        wall(10..240, &[47, 197]);
        wall(300..340, &[317]);
        // In front of the first hole, which shows nothing, and never near the others.
        let surface = Surface::new(&vec![3000; Live::SIZE.0 * Live::SIZE.1], Live::SIZE, LENS, crate::scan::RANGE, 2);
        let mut cover = Cover::default();
        (0..TRIED).for_each(|_| cover.add(&surface, &Pose { t: [200.0, 100.0, 0.0], ..Pose::default() }));
        let mut model = Model::finished(Mesh { corners: Vec::new(), triangles: Vec::new() }, step, Pose::default(), 1);
        let look = |cover: &Cover, model: &Model| gaps(cover, &mesh, model, [0.0, 0.0, 1.0]);
        let (found, cut, open) = look(&cover, &model);
        assert!(!cut && open);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!((found[0].at[0] - 800.0).abs() < 2.0 && found[0].facing[2] < -0.99, "{found:?}");
        assert!(found[0].edge.len() > 20 && found[0].edge.iter().all(|p| (p[0] - 800.0).abs() < 13.0 && (p[2] - 300.0).abs() < 0.1));
        // Moved and turned by a person, all that is told of it goes along.
        let place = crate::placing::shift([-500.0, 70.0, 20.0]).after(&crate::placing::turn(2, 90.0, [0.0; 3]));
        model.place = place;
        let (gone, _, _) = look(&cover, &model);
        model.place = Pose::default();
        let same = |a: Vec3, b: Vec3| length(minus(a, place.apply(b))) < 1e-9;
        assert!(same(gone[0].at, found[0].at) && gone[0].edge.len() == found[0].edge.len() && gone[0].edge.iter().zip(&found[0].edge).all(|(a, b)| same(*a, *b)));
        // Before anyone looked, both holes of the wall are gaps.
        assert!(matches!(look(&Cover::default(), &model), (found, false, false) if found.len() == 2));
        // Cut out as a square along x and y, the second hole is none. A cut elsewhere changes nothing.
        let square = |x: f64| {
            let (view, [x, y]) = ([0.001, 0.0, 0.0, 0.0, 0.0, 0.001, 0.0, 0.0, 0.0, 0.0, 0.001, 0.0, 0.0, 0.0, 0.0, 1.0], [x / 1000.0, 0.1]);
            Cut::new(&view, &[x - 0.0115, y - 0.0115, x + 0.0115, y - 0.0115, x + 0.0115, y + 0.0115, x - 0.0115, y + 0.0115]).unwrap()
        };
        model.finish.cuts = vec![square(400.0)];
        assert!(matches!(look(&cover, &model), (found, false, true) if found.len() == 1));
        model.finish.cuts.push(square(800.0));
        assert!(matches!(look(&cover, &model), (found, true, true) if found.is_empty()));
    }

    #[test]
    fn one_view_is_no_scan_however_well_it_was_seen() {
        // Something flat, 300 mm away, looked at squarely.
        let surface = Surface::new(&vec![3000; Live::SIZE.0 * Live::SIZE.1], Live::SIZE, LENS, crate::scan::RANGE, 2);
        let model = Model::finished(crate::mesh::Mesh { corners: Vec::new(), triangles: Vec::new() }, 1.0, Pose::default(), 1);
        let mut cover = Cover::default();
        let mut looks = |x: f64| {
            (0..3 * ENOUGH).for_each(|_| cover.add(&surface, &Pose { t: [x, 0.0, 0.0], ..Pose::default() }));
            find(&cover, &model).advice()
        };
        // A hand that holds it still trembles.
        assert_eq!([looks(0.0), looks(8.0)], [ONCE, ONCE]);
        assert_eq!(looks(150.0), WELL);
    }
}
