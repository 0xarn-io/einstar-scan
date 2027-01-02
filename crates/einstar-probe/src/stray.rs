//! Finds the small pieces of the points that lie apart from the rest, and the noise: points that
//! stick out of the surface around them and were seen little. Keeps what was deleted of them as
//! the places where they were. For pieces that holds after refining as well.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::Vec3;
use crate::compare::Basis;
use crate::finish::{length, minus};
use crate::mesh::{direction, position};
use crate::track::Pose;
use crate::volume::Corner;

/// Space is divided into cubes this many times as wide as the points are apart. Points in cubes
/// that touch hang together, so a piece lies apart from one to two cubes away.
const WIDE: f64 = 2.0;
/// But never into smaller ones than this, in mm.
const LEAST: f64 = 1.0;
/// So many cubes can be deleted at once. They are kept with the scan, whose notes are written often.
const MOST: usize = 100_000;
/// Noise is looked for among points that were seen less than this, counted as frames taken
/// squarely from 300 mm. What was seen better and still sticks out belongs to the thing.
const LITTLE: u32 = 3;
/// Each is compared with the points this many times as far away as the points are apart.
const NEAR: f64 = 2.5;
/// With fewer of them on its side of the surface, a point hangs on nearly nothing.
const FEW: usize = 3;
/// Noise lies in the middle of what stays. So its cubes are this small, in the same measure, and
/// what lies beside them stays.
const FINE: f64 = 0.25;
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
    /// Only those cubes are hidden, and none beside them.
    only: bool,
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
        Places { wide, cubes, spared, hidden, only: false }
    }

    fn only(wide: u32, cubes: Vec<[i32; 3]>) -> Self {
        let mut hidden: Vec<u64> = cubes.iter().map(|c| number(*c)).collect();
        hidden.sort_unstable();
        Places { wide, cubes, spared: Vec::new(), hidden, only: true }
    }

    pub fn hides(&self, p: Vec3) -> bool {
        cube(p, self.wide).is_some_and(|c| self.hidden.binary_search(&number(c)).is_ok())
    }

    pub fn json(&self) -> Value {
        let mut all = json!({ "wide_um": self.wide, "cubes": self.cubes.as_flattened(), "spared": self.spared.as_flattened() });
        if self.only {
            all["only"] = json!(true);
        }
        all
    }

    /// None when these are not such places.
    pub fn from_json(v: &Value) -> Option<Self> {
        let cubes = |v: &Value| -> Option<Vec<[i32; 3]>> {
            let all: Option<Vec<i32>> = v.as_array()?.iter().map(|v| v.as_i64().filter(|v| v.abs() < i64::from(REACH) - 1).map(|v| v as i32)).collect();
            let all = all?;
            (all.len() % 3 == 0).then(|| all.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
        };
        let wide = u32::try_from(v["wide_um"].as_u64()?).ok().filter(|w| *w > 0)?;
        let (gone, spared) = (cubes(&v["cubes"])?, cubes(&v["spared"])?);
        Some(if v["only"] == true { Self::only(wide, gone) } else { Self::new(wide, gone, spared) })
    }
}

/// One piece that lies apart, or one point of noise.
#[derive(Clone, Debug)]
pub struct Piece {
    /// Its middle, in the levelled space.
    pub at: Vec3,
    /// Across it from corner to corner; for noise, how far it sticks out.
    pub mm: f64,
    pub points: usize,
}

/// The small pieces there are, to look at before they go.
pub struct Stray {
    /// Counts the searches.
    pub version: u64,
    /// Noise, and not pieces that lie apart.
    pub noise: bool,
    /// Pieces under this size, or noise that sticks out by more, in mm.
    pub under: f64,
    /// Those with the most points first, or the noise that sticks out furthest.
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
        json!({ "version": self.version, "what": if self.noise { "noise" } else { "pieces" }, "mm": self.under, "pieces": self.pieces.len(), "points": self.points })
    }

    pub fn list(&self, most: usize) -> Value {
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        self.pieces.iter().take(most).map(|p| json!({ "at": p.at.map(round), "mm": round(p.mm), "points": p.points })).collect()
    }

    /// Pieces of these corners that are less than `under` mm across. The one with the most
    /// points is never one of them. None when they take up too much to be small pieces.
    pub fn find(corners: &[Corner], spacing: f64, level: &Pose, under: f64, model: u64, basis: Basis) -> Option<Self> {
        let wide = ((WIDE * spacing).max(LEAST) * 1000.0).round() as u32;
        let (pieces, cubes, spared) = small(corners, spacing, level, under, wide)?;
        let points = pieces.iter().map(|p| p.points).sum();
        Some(Stray { version: VERSION.fetch_add(1, Ordering::Relaxed), noise: false, under, pieces, points, places: Arc::new(Places::new(wide, cubes, spared)), model, basis })
    }

    /// Points that lie more than `out` mm off the surface around them and were seen little.
    /// None when they are too many to be noise.
    pub fn noise(corners: &[Corner], spacing: f64, level: &Pose, out: f64, model: u64, basis: Basis) -> Option<Self> {
        let mut pieces: Vec<Piece> = off(corners, spacing, out).into_iter().map(|(i, mm)| Piece { at: level.apply(position(&corners[i as usize], spacing)), mm, points: 1 }).collect();
        pieces.sort_by(|a, b| b.mm.total_cmp(&a.mm));
        let wide = (FINE * spacing * 1000.0).round().max(1.0) as u32;
        let mut cubes: Cubes = pieces.iter().filter_map(|p| cube(p.at, wide)).collect();
        cubes.sort_unstable();
        cubes.dedup();
        if cubes.len() > MOST {
            return None;
        }
        Some(Stray { version: VERSION.fetch_add(1, Ordering::Relaxed), noise: true, under: out, points: pieces.len(), pieces, places: Arc::new(Places::only(wide, cubes)), model, basis })
    }
}

static VERSION: AtomicU64 = AtomicU64::new(1);

/// How well a point was seen: 4 for every frame taken squarely from 300 mm.
fn seen(c: &Corner) -> u32 {
    c[3] & 0xff
}

/// The points that lie off the surface around them and were seen little, and how far.
fn off(corners: &[Corner], spacing: f64, out: f64) -> Vec<(u32, f64)> {
    let (reach, wide) = (NEAR * spacing, (NEAR * spacing * 1000.0).ceil() as u32);
    let mut at: Vec<(u64, u32)> = (0..corners.len() as u32).into_par_iter().filter_map(|i| Some((number(cube(position(&corners[i as usize], spacing), wide)?), i))).collect();
    at.par_sort_unstable();
    let dot = |a: Vec3, b: Vec3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let sticks_out = |(n, i): &(u64, u32)| -> Option<(u32, f64)> {
        let c = &corners[*i as usize];
        if seen(c) >= LITTLE * 4 {
            return None;
        }
        let (p, way, [x, y, z]) = (position(c, spacing), direction(c).map(f64::from), cube_of(*n));
        // How far it lies from the plane through each of the others, which count as well as they
        // were seen. On an edge that is nothing for the ones of both sides.
        let (mut sum, mut all, mut count) = (0.0, 0.0, 0);
        for k in 0..9 {
            let from = number([x - 1, y + k % 3 - 1, z + k / 3 - 1]);
            let first = at.partition_point(|a| a.0 < from);
            for (_, j) in at[first..].iter().take_while(|a| a.0 <= from + 2) {
                let other = &corners[*j as usize];
                let (d, facing) = (minus(p, position(other, spacing)), direction(other).map(f64::from));
                // The far side of something thin is another surface.
                if j != i && dot(d, d) < reach * reach && dot(way, facing) > 0.0 {
                    let well = f64::from(seen(other).max(1));
                    (sum, all, count) = (sum + well * dot(d, facing), all + well, count + 1);
                }
            }
        }
        let far = if count < FEW { reach } else { (sum / all).abs() };
        (count < FEW || far > out).then_some((*i, far))
    };
    at.par_iter().filter_map(sticks_out).collect()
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

/// For each of these cubes, which are in order, the first one of the piece that it is of.
fn together(inside: &[u64]) -> Vec<u32> {
    // Each with those before it; the others find it.
    let beside: Vec<(u32, u32)> = (0..inside.len())
        .into_par_iter()
        .flat_map_iter(|i| {
            let c = cube_of(inside[i]);
            around(c).take(13).filter_map(move |o| inside.binary_search(&number(o)).ok().map(|k| (i as u32, k as u32)))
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
    (0..inside.len() as u32).map(|i| root(&mut first, i)).collect()
}

/// For each point the number of its piece, when what is nearer than this, in mm, hangs together.
/// None for one that is too far away to be of anything.
pub fn pieces(points: &[Vec3], near: f64) -> Vec<Option<u32>> {
    let wide = (near * 1000.0) as u32;
    let of: Vec<Option<u64>> = points.par_iter().map(|p| cube(*p, wide).map(number)).collect();
    let mut inside: Vec<u64> = of.iter().flatten().copied().collect();
    inside.par_sort_unstable();
    inside.dedup();
    let first = together(&inside);
    of.par_iter().map(|n| n.and_then(|n| inside.binary_search(&n).ok()).map(|i| first[i])).collect()
}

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
    let mut all: HashMap<u32, Extent> = HashMap::new();
    let of = together(&inside.iter().map(|c| c.0).collect::<Vec<_>>());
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

    /// The same point, facing this way along x or up, and seen so well.
    fn faced(p: [f64; 3], up: bool, well: u32) -> Corner {
        let mut c = point(p);
        c[1] = c[1] & 0xffff | crate::mesh::folded(if up { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] }) << 16;
        c[3] = c[3] & !0xff | well * 4;
        c
    }

    #[test]
    fn noise_is_found_and_edges_stay() {
        // The top and a side of a box that meet in a sharp edge, all seen little.
        let mut all = Vec::new();
        for i in 0..40 {
            for j in 0..40 {
                let (u, v) = (f64::from(i) * 0.5, f64::from(j) * 0.5);
                all.push(faced([100.0 + u, 100.0 + v, 120.0], true, 2));
                all.push(faced([120.0, 100.0 + v, 100.0 + u], false, 2));
            }
        }
        let noise = |all: &[Corner], out| Stray::noise(all, 0.5, &Pose::default(), out, 1, Basis::none()).unwrap();
        assert_eq!(noise(&all, 0.25).points, 0);
        // Two that stick out beside each other and one that lies too deep; one sticks out, but was
        // seen well, and one only a little.
        let clean = all.len();
        all.extend([faced([106.1, 106.1, 120.5], true, 1), faced([106.6, 106.1, 120.5], true, 1), faced([112.1, 112.1, 119.4], true, 2)]);
        all.extend([faced([103.1, 115.1, 120.5], true, 9), faced([115.1, 103.1, 120.1], true, 1)]);
        let found = noise(&all, 0.25);
        // The deep one is the furthest off: what sticks out beside another counts for that one, too.
        assert!(found.points == 3 && found.pieces.len() == 3 && found.noise && found.pieces[0].at[0] > 110.0);
        assert!(found.pieces.iter().all(|p| (0.4..0.61).contains(&p.mm)), "{:?}", found.pieces);
        let finish = Finish { points: true, cuts: vec![Cut::Pieces(found.places())], ..Finish::default() };
        let read = Finish::from_json(&serde_json::from_str(&finish.json().to_string()).unwrap());
        assert_eq!(read, finish);
        let left = read.build(all.clone(), 0.5, &Pose::default(), false).corners;
        assert_eq!((left.len(), left.iter().filter(|c| all[clean..clean + 3].contains(c)).count()), (all.len() - 3, 0));
        assert_eq!((noise(&[], 0.25).points, noise(&all[..1], 0.25).points), (0, 1));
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
