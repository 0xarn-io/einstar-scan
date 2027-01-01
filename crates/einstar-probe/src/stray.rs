//! Finds the small pieces of the points that lie apart from the rest, and keeps what was
//! deleted of them: as the places where they were, so that it holds after refining as well.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::Vec3;
use crate::compare::Basis;
use crate::finish::{length, minus};
use crate::mesh::position;
use crate::track::Pose;
use crate::volume::Corner;

/// Space is divided into cubes this many times as wide as the points are apart. Points in cubes
/// that touch hang together, so a piece lies apart from one to two cubes away.
const WIDE: f64 = 2.0;
/// But never into smaller ones than this, in mm.
const LEAST: f64 = 1.0;
/// So many cubes can be deleted at once. They are kept with the scan, whose notes are written often.
const MOST: usize = 100_000;
/// Cubes lie at most this many from the middle, each way.
const REACH: i32 = 1 << 20;

/// The places of pieces that were deleted, in the levelled space.
#[derive(Debug, PartialEq, Eq)]
pub struct Places {
    /// How wide a cube is, in thousandths of a mm. Whole, to be the same when read again.
    wide: u32,
    /// The cubes with the points that went, and those beside them that lie at something that stayed.
    cubes: Vec<[i32; 3]>,
    spared: Vec<[i32; 3]>,
    /// All that is hidden, in order: those cubes and the ones beside them, as refining moves
    /// the points a little, but not the spared ones.
    hidden: Vec<u64>,
}

fn cube(p: Vec3, wide: u32) -> Option<[i32; 3]> {
    let c = p.map(|v| (v * 1000.0 / f64::from(wide)).floor());
    c.iter().all(|v| v.abs() < f64::from(REACH - 1)).then(|| c.map(|v| v as i32))
}

/// Cubes in a row along x have numbers in a row.
fn number(c: [i32; 3]) -> u64 {
    let [x, y, z] = c.map(|v| (v + REACH) as u64);
    z << 42 | y << 21 | x
}

fn cube_of(number: u64) -> [i32; 3] {
    [number, number >> 21, number >> 42].map(|v| (v & 0x1f_ffff) as i32 - REACH)
}

/// The cubes around one, and itself.
fn around(c: [i32; 3]) -> impl Iterator<Item = [i32; 3]> {
    (0..27).map(move |i| [c[0] + i % 3 - 1, c[1] + i / 3 % 3 - 1, c[2] + i / 9 - 1])
}

impl Places {
    fn new(wide: u32, cubes: Vec<[i32; 3]>, spared: Vec<[i32; 3]>) -> Self {
        let mut not: Vec<u64> = spared.iter().map(|c| number(*c)).collect();
        not.sort_unstable();
        let mut hidden: Vec<u64> = cubes.iter().flat_map(|c| around(*c)).map(number).filter(|n| not.binary_search(n).is_err()).collect();
        hidden.sort_unstable();
        hidden.dedup();
        Places { wide, cubes, spared, hidden }
    }

    pub fn hides(&self, p: Vec3) -> bool {
        cube(p, self.wide).is_some_and(|c| self.hidden.binary_search(&number(c)).is_ok())
    }

    pub fn json(&self) -> Value {
        json!({ "wide_um": self.wide, "cubes": self.cubes.as_flattened(), "spared": self.spared.as_flattened() })
    }

    /// None when these are not such places.
    pub fn from_json(v: &Value) -> Option<Self> {
        let cubes = |v: &Value| -> Option<Vec<[i32; 3]>> {
            let all: Option<Vec<i32>> = v.as_array()?.iter().map(|v| v.as_i64().filter(|v| v.abs() < i64::from(REACH) - 1).map(|v| v as i32)).collect();
            let all = all?;
            (all.len() % 3 == 0).then(|| all.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
        };
        let wide = u32::try_from(v["wide_um"].as_u64()?).ok().filter(|w| *w > 0)?;
        Some(Self::new(wide, cubes(&v["cubes"])?, cubes(&v["spared"])?))
    }
}

/// One piece that lies apart.
#[derive(Clone, Debug)]
pub struct Piece {
    /// Its middle, in the levelled space.
    pub at: Vec3,
    /// Across it from corner to corner.
    pub mm: f64,
    pub points: usize,
}

/// The small pieces there are, to look at before they go.
pub struct Stray {
    /// Counts the searches.
    pub version: u64,
    /// Pieces under this size, in mm.
    pub under: f64,
    /// Those with the most points first.
    pub pieces: Vec<Piece>,
    pub points: usize,
    places: Arc<Places>,
    /// The model they were found in, and what the scan was then.
    pub model: u64,
    pub basis: Basis,
}

impl Stray {
    pub fn places(&self) -> Arc<Places> {
        self.places.clone()
    }

    /// How many, for the state.
    pub fn count(&self) -> Value {
        json!({ "version": self.version, "mm": self.under, "pieces": self.pieces.len(), "points": self.points })
    }

    pub fn list(&self, most: usize) -> Value {
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        self.pieces.iter().take(most).map(|p| json!({ "at": p.at.map(round), "mm": round(p.mm), "points": p.points })).collect()
    }

    /// Pieces of these corners that are less than `under` mm across. The one with the most
    /// points is never one of them. None when they take up too much to be small pieces.
    pub fn find(corners: &[Corner], spacing: f64, level: &Pose, under: f64, model: u64, basis: Basis) -> Option<Self> {
        static VERSION: AtomicU64 = AtomicU64::new(1);
        let wide = ((WIDE * spacing).max(LEAST) * 1000.0).round() as u32;
        let (pieces, cubes, spared) = small(corners, spacing, level, under, wide)?;
        let points = pieces.iter().map(|p| p.points).sum();
        Some(Stray { version: VERSION.fetch_add(1, Ordering::Relaxed), under, pieces, points, places: Arc::new(Places::new(wide, cubes, spared)), model, basis })
    }
}

/// How many points there are, and the box around them.
#[derive(Clone, Copy)]
struct Extent {
    points: usize,
    low: Vec3,
    high: Vec3,
}

impl Extent {
    fn with(self, other: Extent) -> Self {
        Extent { points: self.points + other.points, low: std::array::from_fn(|k| self.low[k].min(other.low[k])), high: std::array::from_fn(|k| self.high[k].max(other.high[k])) }
    }
}

type Cubes = Vec<[i32; 3]>;

fn small(corners: &[Corner], spacing: f64, level: &Pose, under: f64, wide: u32) -> Option<(Vec<Piece>, Cubes, Cubes)> {
    let place = |i: u32| level.apply(position(&corners[i as usize], spacing));
    let mut at: Vec<(u64, u32)> = (0..corners.len() as u32).into_par_iter().filter_map(|i| Some((number(cube(place(i), wide)?), i))).collect();
    at.par_sort_unstable();
    let inside: Vec<(u64, Extent)> = at
        .par_chunk_by(|a, b| a.0 == b.0)
        .map(|same| {
            let one = |a: &(u64, u32)| { let p = place(a.1); Extent { points: 1, low: p, high: p } };
            (same[0].0, same[1..].iter().fold(one(&same[0]), |sum, a| sum.with(one(a))))
        })
        .collect();
    drop(at);
    let find = |n: u64| inside.binary_search_by_key(&n, |c| c.0).ok();
    // Each with those before it; the others find it.
    let beside: Vec<(u32, u32)> = (0..inside.len())
        .into_par_iter()
        .flat_map_iter(|i| {
            let c = cube_of(inside[i].0);
            around(c).take(13).filter_map(move |o| find(number(o)).map(|k| (i as u32, k as u32)))
        })
        .collect();
    let mut first: Vec<u32> = (0..inside.len() as u32).collect();
    fn root(first: &mut [u32], mut i: u32) -> u32 {
        while first[i as usize] != i {
            first[i as usize] = first[first[i as usize] as usize];
            i = first[i as usize];
        }
        i
    }
    for (a, b) in beside {
        let (a, b) = (root(&mut first, a), root(&mut first, b));
        first[a.max(b) as usize] = a.min(b);
    }
    let mut all: HashMap<u32, Extent> = HashMap::new();
    let of: Vec<u32> = (0..inside.len() as u32).map(|i| root(&mut first, i)).collect();
    for (piece, (_, extent)) in of.iter().zip(&inside) {
        all.entry(*piece).and_modify(|e| *e = e.with(*extent)).or_insert(*extent);
    }
    let largest = all.iter().max_by_key(|a| (a.1.points, std::cmp::Reverse(*a.0))).map(|a| *a.0);
    let across = |e: &Extent| length(minus(e.high, e.low));
    all.retain(|piece, e| Some(*piece) != largest && across(e) < under);
    let goes = |i: usize| all.contains_key(&of[i]);
    let cubes: Cubes = (0..inside.len()).filter(|i| goes(*i)).map(|i| cube_of(inside[i].0)).collect();
    if cubes.len() > MOST {
        return None;
    }
    let stays = |c: [i32; 3]| find(number(c)).is_some_and(|i| !goes(i));
    let mut spared: Cubes = cubes.par_iter().flat_map_iter(|c| around(*c)).filter(|c| around(*c).any(stays)).collect();
    spared.par_sort_unstable();
    spared.dedup();
    let mut pieces: Vec<Piece> = all.values().map(|e| Piece { at: std::array::from_fn(|k| (e.low[k] + e.high[k]) / 2.0), mm: across(e), points: e.points }).collect();
    pieces.sort_by(|a, b| b.points.cmp(&a.points).then(a.at[0].total_cmp(&b.at[0])).then(a.at[1].total_cmp(&b.at[1])).then(a.at[2].total_cmp(&b.at[2])));
    Some((pieces, cubes, spared))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::finish::{Cut, Finish};
    use crate::volume::PARTS;

    /// A point at a place in mm, where points are 0.5 mm apart.
    pub fn point(p: [f64; 3]) -> Corner {
        let [x, y, z] = p.map(|v| (v / 0.5 * PARTS as f64).round() as u32);
        let mut c = [0; 4];
        c[0] = x & 0xffff | (y & 0xffff) << 16;
        c[1] = z & 0xffff;
        c[3] = (x >> 16) << 8 | (y >> 16) << 16 | (z >> 16) << 24 | 0xff;
        c
    }

    fn plate(at: [f64; 3], side: usize) -> Vec<Corner> {
        (0..side * side).map(|i| point([at[0] + (i % side) as f64 * 0.5, at[1] + (i / side) as f64 * 0.5, at[2]])).collect()
    }

    fn found(corners: &[Corner], level: &Pose, under: f64) -> Stray {
        Stray::find(corners, 0.5, level, under, 1, Basis::none()).unwrap()
    }

    #[test]
    fn small_pieces_are_found_and_stay_away() {
        // A thing of 50 mm, one of 10 mm, a crumb of 1 mm and a lone point, with one that
        // hangs on the thing.
        let mut all = plate([100.0; 3], 100);
        all.extend(plate([200.0, 100.0, 100.0], 20));
        all.extend(plate([100.0, 100.0, 110.0], 3));
        all.push(point([120.0, 120.0, 104.0]));
        all.push(point([120.0, 120.0, 100.9]));
        let level = Pose { t: [-50.0, 3.0, -99.7], ..Pose::default() };
        let stray = found(&all, &level, 5.0);
        assert_eq!((stray.pieces.iter().map(|p| p.points).collect::<Vec<_>>(), stray.points), (vec![9, 1], 10));
        let wrong = length(minus(stray.pieces[0].at, [50.5, 103.5, 10.3]));
        assert!(wrong < 1e-6 && (stray.pieces[0].mm - 2f64.sqrt()).abs() < 1e-6, "{wrong}");
        // The one with the most points stays whatever is asked for.
        assert_eq!(found(&all, &level, 1e4).points, 410);
        assert!(found(&all, &level, 0.0).pieces.is_empty() && found(&[], &level, 5.0).pieces.is_empty());

        let finish = Finish { points: true, cuts: vec![Cut::Pieces(stray.places())], ..Finish::default() };
        assert_eq!(finish.build(all.clone(), 0.5, &level, false).corners.len(), all.len() - 10);
        // The same once it was written down and read again.
        let read = Finish::from_json(&serde_json::from_str(&finish.json().to_string()).unwrap());
        assert_eq!(read, finish);
        // Refining moves the points a little: they stay away, and nothing of the thing goes.
        for by in [[0.3, -0.3, 0.3], [-0.4, 0.2, -0.4]] {
            let moved = Pose { t: std::array::from_fn(|k| level.t[k] + by[k]), ..Pose::default() };
            assert_eq!(read.build(all.clone(), 0.5, &moved, false).corners.len(), all.len() - 10, "{by:?}");
        }
    }

    #[test]
    fn what_stays_is_never_touched() {
        // Lone points just far enough from a plate to lie apart.
        let mut all = plate([100.0; 3], 100);
        let apart: Vec<Corner> = (0..20).map(|i| point([101.0 + 2.5 * f64::from(i), 120.0, 102.1])).collect();
        all.extend(&apart);
        let stray = found(&all, &Pose::default(), 1.0);
        assert!(!stray.pieces.is_empty());
        let finish = Finish { points: true, cuts: vec![Cut::Pieces(stray.places())], ..Finish::default() };
        for z in [0.0, 0.4, -0.4] {
            let moved = Pose { t: [0.0, 0.0, z], ..Pose::default() };
            let left = finish.build(all.clone(), 0.5, &moved, false).corners.len();
            assert!(left >= 10_000 && (z != 0.0 || left == all.len() - stray.points), "{z}: {left}");
        }
    }

    #[test]
    fn places_that_make_no_sense_are_refused() {
        let good = json!({ "wide_um": 1000, "cubes": [1, 2, 3], "spared": [] });
        assert!(Places::from_json(&good).unwrap().hides([1.5, 2.5, 3.5]));
        for (key, bad) in [("wide_um", json!(0)), ("cubes", json!([1, 2])), ("cubes", json!([1, 2, 3e9])), ("spared", json!("x"))] {
            let mut v = good.clone();
            v[key] = bad;
            assert!(Places::from_json(&v).is_none(), "{v}");
        }
        assert!(!Places::from_json(&good).unwrap().hides([f64::MAX, f64::NAN, 0.0]));
    }

    /// How long it takes for a scan as large as the owner's largest.
    #[test]
    #[ignore = "measures"]
    fn takes_so_long() {
        let all: Vec<Corner> = (0..4).flat_map(|i| plate([20.0, 20.0, 100.0 + 20.0 * f64::from(i)], 900)).collect();
        let begun = std::time::Instant::now();
        let stray = found(&all, &Pose::default(), 5.0);
        println!("{} points, {} pieces, {:?}", all.len(), stray.pieces.len(), begun.elapsed());
    }
}
