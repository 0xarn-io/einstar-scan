//! Where another pass would make the model better: places that were seen only from far away,
//! at a slant or briefly, and holes. Looked for only when someone asks.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::calibration::{mul, Vec3};
use crate::cover::{Cell, Cover, CELL, ENOUGH};
use crate::finish::{length, minus, open_edges, rims, Finish, Holes};
use crate::live::Shared;
use crate::mesh::{direction, position};
use crate::parts::{aside, Model};
use crate::track::dot;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Nothing was seen there, but all around.
    Hole,
    /// Only from far away.
    Far,
    /// Only at a slant.
    Slant,
    /// Well, but too seldom.
    Brief,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Hole => "hole",
            Kind::Far => "far",
            Kind::Slant => "slant",
            Kind::Brief => "brief",
        }
    }
}

/// A place to go back to, in the levelled space.
#[derive(Clone, Debug)]
pub struct Spot {
    pub at: Vec3,
    /// Away from the surface, to where the scanner should be.
    pub facing: Vec3,
    /// About how far it reaches, in mm.
    pub radius: f64,
    pub kind: Kind,
    /// Which side of the object it is on, seen from where the scanner was last.
    pub side: &'static str,
}

/// What another pass could do for a model.
#[derive(Default)]
pub struct Thin {
    /// The model it was looked for in.
    pub version: u64,
    /// The one most worth it first, and not more than `MOST`.
    pub spots: Vec<Spot>,
    /// What is to be said instead of something about the spots.
    pub instead: Option<&'static str>,
    /// A side that was not seen at all.
    pub unseen: Option<&'static str>,
}

const MOST: usize = 12;
/// Of what the scanner pointed at most, this share has to be seen often enough before single
/// places are worth a word, and this share well before it is praised. After 15 frames mostly less
/// than half was seen well, in finished scans mostly more than 0.8.
const BEGUN: f64 = 0.6;
const LITTLE: &str = "Too little was seen well so far: go over all of it once more";
/// Around that there is often a room, of which nobody knows whether it matters.
const WELL: &str = "What you pointed at most was seen well";
/// Whatever was seen well from there, a scan has not begun before the scanner was moved this far,
/// in mm.
const MOVED: f64 = 100.0;
const ONCE: &str = "It was seen from one place only so far: move the scanner around it";
const FAILED: &str = "Which places need another pass could not be found out";
/// So many cells that belong together are worth a word: about 3 cm across.
const PATCH: usize = 14;
/// The table itself is not of interest, nor is what touches it, in mm. Farther away it may seem
/// to lie this much higher.
const TABLE: f64 = 8.0;
const SLOPE: f64 = 25.0;
/// Distance around a hole, in mm. Smaller ones close by themselves or can be filled, and what
/// is larger is the edge of what was scanned.
const HOLE: [f64; 2] = [25.0, 500.0];

impl Thin {
    /// What to do, in one line.
    pub fn advice(&self) -> String {
        if let Some(text) = self.instead {
            return text.into();
        }
        if let Some(side) = self.unseen {
            return format!("The {side} was not seen at all: go round to it");
        }
        let Some(worst) = self.spots.first() else { return WELL.into() };
        let side = worst.side;
        match worst.kind {
            Kind::Hole => format!("There is a hole on the {side}: look at it from other sides"),
            Kind::Far => format!("The {side} was seen only from far away: go over it from 30 to 45 cm"),
            Kind::Slant => format!("The {side} was seen only at a slant: point the scanner straight at it"),
            Kind::Brief => format!("The {side} was seen only briefly: go over it once more"),
        }
    }

    pub fn json(&self) -> Value {
        let round = |v: Vec3| v.map(|v| (v * 100.0).round() / 100.0);
        json!({
            "version": self.version, "advice": self.advice(),
            "spots": self.spots.iter().map(|s| json!({ "at": round(s.at), "facing": round(s.facing), "radius_mm": s.radius.round(), "kind": s.kind.name(), "side": s.side })).collect::<Vec<_>>(),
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

/// Going round, from the one that faces the scanner. People know where they hold it, but not
/// what the program takes for the front.
const ROUND: [&str; 4] = ["side facing the scanner", "side to the scanner's right", "side away from the scanner", "side to the scanner's left"];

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

fn kind(c: &Cell) -> Option<Kind> {
    match () {
        () if c.well >= ENOUGH / 3 => None,
        () if c.away > 550.0 => Some(Kind::Far),
        () if c.square < 0.5 => Some(Kind::Slant),
        () => Some(Kind::Brief),
    }
}

/// Which way one looks out of the hole with this rim, where the surface faces as `normals`
/// tell. None for the outer edge of a loose piece, which goes round the other way.
fn out_of(rim: &[Vec3], normals: &[Vec3]) -> Option<Vec3> {
    let cross = |a: Vec3, b: Vec3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let add = |a: Vec3, b: Vec3| std::array::from_fn(|k| a[k] + b[k]);
    let out = unit((1..rim.len().saturating_sub(1)).map(|i| cross(minus(rim[i], rim[0]), minus(rim[i + 1], rim[0]))).fold([0.0; 3], add));
    let normal = normals.iter().copied().fold([0.0; 3], add).map(|v| v / normals.len().max(1) as f64);
    (dot(out, normal) > -0.2).then_some(out)
}

/// The side of `ROUND` that was not seen at all, if there is one, by how many cells face each
/// way. One or two can be a mistake.
fn unseen(seen: [usize; 4]) -> Option<usize> {
    [2, 3, 1, 0].into_iter().find(|&k| seen.iter().sum::<usize>() >= 3 * PATCH && seen[k] <= 2)
}

pub fn find(cover: &Cover, model: &Model) -> Thin {
    let level = model.level;
    let little = Thin { version: model.version, instead: Some(LITTLE), ..Thin::default() };
    let Some(last) = cover.last else { return little };
    let ahead = ahead(mul(&level.r, [0, 1, 2].map(|k| last.r[k][2])), mul(&level.r, [0, 1, 2].map(|k| -last.r[k][1])));
    let above = |p: Vec3| !model.table || p[2] > TABLE;
    let cells: HashMap<[i32; 3], (Vec3, &Cell)> = cover.cells().map(|(p, c)| (p.map(|v| (v / CELL).floor() as i32), (level.apply(p), c))).filter(|(_, (p, c))| above(*p) && (!model.table || p[2] > SLOPE || mul(&level.r, facing(c))[2] < 0.9)).collect();
    // The object is what the scanner was pointed at; the room behind it is not of interest.
    let often = cells.values().map(|(_, c)| c.aimed).max().unwrap_or(0) / 4;
    let good: Vec<Vec3> = cells.values().filter(|(_, c)| c.well >= ENOUGH && c.aimed >= often.max(ENOUGH)).map(|(p, _)| *p).collect();
    let aimed: Vec<&(Vec3, &Cell)> = cells.values().filter(|(_, c)| c.aimed >= often.max(1)).collect();
    let share = |is: fn(&Cell) -> bool| aimed.iter().filter(|(_, c)| is(c)).count() as f64 / aimed.len().max(1) as f64;
    if aimed.len() < PATCH || share(|c| c.looks >= ENOUGH) < BEGUN {
        return little;
    }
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
    let seen = ROUND.map(|name| cells.values().filter(|(p, c)| inside(*p) && side(mul(&level.r, facing(c)), ahead) == name).count());
    let unseen = unseen(seen).filter(|_| model.table);

    let mut spots: Vec<(f64, Spot)> = Vec::new();
    let mut left: HashSet<[i32; 3]> = cells.iter().filter(|(_, (p, c))| inside(*p) && kind(c).is_some()).map(|(n, _)| *n).collect();
    // The same cells give the same spots, in whatever order they come.
    let mut order: Vec<[i32; 3]> = left.iter().copied().collect();
    order.sort_unstable();
    for start in order {
        if !left.remove(&start) {
            continue;
        }
        // What lies together and faces about the same way.
        let towards = facing(cells[&start].1);
        let (mut patch, mut next) = (Vec::new(), vec![start]);
        while let Some(n) = next.pop() {
            patch.push(n);
            for by in (0..27).map(|i| [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1]) {
                let to = std::array::from_fn(|k| n[k] + by[k]);
                if left.contains(&to) && dot(facing(cells[&to].1), towards) > 0.5 {
                    left.remove(&to);
                    next.push(to);
                }
            }
        }
        if patch.len() < PATCH {
            continue;
        }
        let of = |k: Kind| patch.iter().filter(|n| kind(cells[*n].1) == Some(k)).count();
        let kind = [Kind::Far, Kind::Slant, Kind::Brief].into_iter().max_by_key(|k| of(*k)).expect("there are three");
        let sum = |f: &dyn Fn(&(Vec3, &Cell)) -> Vec3| patch.iter().map(|n| f(&cells[n])).fold([0.0; 3], |a, b| std::array::from_fn(|k| a[k] + b[k]));
        let at = sum(&|c| c.0).map(|v| v / patch.len() as f64);
        let facing = mul(&level.r, unit(sum(&|c| facing(c.1))));
        let radius = (patch.iter().map(|n| length(minus(cells[n].0, at)).powi(2)).sum::<f64>() * 2.0 / patch.len() as f64).sqrt();
        spots.push((patch.len() as f64 * CELL * CELL, Spot { at, facing, radius, kind, side: side(facing, ahead) }));
    }

    // Where something was cut away, edges tell nothing.
    if model.finish.cuts.is_empty() {
        let mesh = &Finish { points: false, holes: Holes::Keep, ..model.finish.clone() }.build(model.mesh().corners.clone(), model.spacing, &level, model.table);
        let point = |i: u32| level.apply(position(&mesh.corners[i as usize], model.spacing));
        for rim in rims(&open_edges(mesh)) {
            let points: Vec<Vec3> = rim.iter().map(|&i| point(i)).collect();
            let around: f64 = (0..points.len()).map(|i| length(minus(points[i], points[(i + 1) % points.len()]))).sum();
            let at = points.iter().fold([0.0; 3], |a, p| std::array::from_fn(|k| a[k] + p[k] / points.len() as f64));
            if !(HOLE[0]..=HOLE[1]).contains(&around) || !above(at) || !inside(at) {
                continue;
            }
            let radius = points.iter().map(|p| length(minus(*p, at))).sum::<f64>() / points.len() as f64;
            // A slit, or the edge of a loose piece that lies flat, is no hole to look into.
            if around > 9.0 * radius || radius < HOLE[0] / 8.0 {
                continue;
            }
            let around: Vec<Vec3> = rim.iter().map(|&i| mul(&level.r, direction(&mesh.corners[i as usize]).map(f64::from))).collect();
            let Some(facing) = out_of(&points, &around) else { continue };
            if model.table && at[2] < SLOPE && facing[2] > 0.9 {
                continue;
            }
            // Nothing at all is worse than something thin.
            spots.push((3.0 * std::f64::consts::PI * radius * radius, Spot { at, facing, radius, kind: Kind::Hole, side: side(facing, ahead) }));
        }
    }
    if spots.is_empty() && unseen.is_none() {
        if share(|c| c.well >= ENOUGH) < BEGUN {
            return little;
        }
        if cover.moved < MOVED {
            return Thin { instead: Some(ONCE), ..little };
        }
    }
    spots.sort_by(|a, b| b.0.total_cmp(&a.0));
    Thin { version: model.version, spots: spots.into_iter().take(MOST).map(|s| s.1).collect(), instead: None, unseen: unseen.map(|k| ROUND[k]) }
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
        Thin { version: 1, spots: vec![Spot { at: [1.0, 2.0, 30.0], facing: [0.0, 0.0, 1.0], radius: 20.0, kind: Kind::Hole, side: "top" }], ..Thin::default() }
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
    fn advice_is_about_the_worst_place() {
        let spot = |kind| Spot { at: [0.0; 3], facing: [0.0, 0.0, 1.0], radius: 20.0, kind, side: ROUND[3] };
        let thin = Thin { version: 1, spots: vec![spot(Kind::Far), spot(Kind::Hole)], ..Thin::default() };
        assert_eq!(thin.advice(), "The side to the scanner's left was seen only from far away: go over it from 30 to 45 cm");
        assert_eq!(Thin { unseen: Some(ROUND[2]), ..thin }.advice(), "The side away from the scanner was not seen at all: go round to it");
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
            said.push(find(&cover, &model).advice() == LITTLE);
        }
        // Once it was seen often enough there is more to say: here most is at a slant.
        assert!(said[..usize::from(ENOUGH) - 1].iter().all(|l| *l) && !said.last().unwrap(), "{said:?}");
        assert_eq!(find(&cover, &model).spots[0].kind, Kind::Slant);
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
