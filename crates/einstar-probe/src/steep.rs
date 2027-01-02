//! Notices, while scanning, a side of an object that the scanner only ever sees too flat to measure.
//!
//! Such a side has no depth, so the model knows nothing of it. It shows all the same: from the edge of
//! what was measured one goes straight down, and where the scanner should see the side there is nothing.

use std::collections::{HashMap, HashSet};

use crate::calibration::{mul, transpose, Vec3};
use crate::cover::Cover;
use crate::track::{dot, Pose, Surface};

/// Every so many pixels, across and down, one is looked at.
const STEP: usize = 4;
/// So far apart are the places looked at on the way down, and so far it goes at most, in mm.
const DOWN: f64 = 4.0;
const DEEPEST: f64 = 240.0;
/// Depth may be off by so much, in mm, and still be that of the same place.
const SAME: f64 = 8.0;
/// What is so near the edge above or the table below may have been measured with those, in mm.
const MARGIN: f64 = 10.0;
/// A cell of space, in mm.
const CELL: f64 = 8.0;
/// Seen so far from straight on, in degrees, hardly anything gets depth: in a real scan 94 of 100 places
/// at 40 to 50 degrees, 75 at 60 to 65, 30 at 70 to 75.
const FLAT: f64 = 62.0;
/// Without depth though seen better than this, it is too dark or too shiny, and another view does not help.
const WELL: f64 = 52.0;
/// In so many pictures it has to be seen like that, about a second and a half. What is seen of a side
/// changes a little each time, so that is counted in larger parts of space, in mm.
const LONG: u16 = 15;
const PART: f64 = 24.0;
/// A side has at least so many cells.
const LEAST: usize = 12;
/// So many pictures after a hint there is no other.
const QUIET: u32 = 50;
/// The scanner pointed so often at what the side belongs to. What only lies around does not matter.
const MEANT: u16 = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steep {
    /// How far from straight on the side is seen.
    pub degrees: u8,
    /// Whether to go lower to see it better, or else around.
    pub lower: bool,
    /// It lies near the edge of the picture.
    pub aside: bool,
}

impl Steep {
    pub fn say(&self) -> String {
        let way = if self.lower { "Go lower" } else { "Go round to it" };
        let middle = if self.aside { ", and bring it into the middle of the picture" } else { "" };
        format!("This side is seen {} degrees from straight on, too flat to measure. {way}{middle}", self.degrees)
    }
}

/// A place on a side, as one picture shows it.
struct Spot {
    cell: [i32; 3],
    at: Vec3,
    /// Where the side faces.
    facing: Vec3,
    /// How far from straight on it is seen, and how far from above, in degrees.
    off: f64,
    above: f64,
    pixel: [f64; 2],
}

/// A side that was told: its middle, and where it faces.
#[derive(Clone, Copy)]
struct Side {
    at: Vec3,
    facing: Vec3,
}

impl Side {
    fn holds(&self, s: &Spot) -> bool {
        dist(&self.at, &s.at) < 100.0 && dot(self.facing, s.facing) > 0.4
    }
}

/// What was told last and still holds.
struct Now {
    say: Steep,
    sides: Vec<Side>,
    /// So many pictures in a row it was no longer seen like that.
    gone: u32,
}

/// Places are in the space of the grid, in mm.
#[derive(Default)]
pub struct Sides {
    /// In how many pictures a part was seen too flat, and a cell well, both without depth.
    flat: HashMap<[i32; 3], u16>,
    well: HashMap<[i32; 3], u16>,
    told: Vec<Side>,
    now: Option<Now>,
    quiet: u32,
}

fn cell(p: &Vec3, size: f64) -> [i32; 3] {
    p.map(|v| (v / size).floor() as i32)
}

impl Sides {
    pub fn clear(&mut self) {
        *self = Sides::default();
    }

    pub fn hint(&self) -> Option<Steep> {
        self.now.as_ref().map(|n| n.say)
    }

    /// Takes in a depth image that was joined. `level` puts the grid upright, and with a `table` that is
    /// at height 0.
    pub fn add(&mut self, surface: &Surface, pose: &Pose, level: &Pose, table: bool, cover: &Cover) {
        self.quiet = self.quiet.saturating_sub(1);
        let spots = spots(surface, pose, level, table, cover);
        for s in spots.iter().filter(|s| s.off < WELL) {
            *self.well.entry(s.cell).or_default() += 1;
        }
        let parts: HashSet<_> = spots.iter().filter(|s| s.off >= FLAT).map(|s| cell(&s.at, PART)).collect();
        for p in parts {
            *self.flat.entry(p).or_default() += 1;
        }
        let flat = || spots.iter().filter(|s| s.off >= FLAT);
        if let Some(now) = &mut self.now {
            let still = flat().filter(|s| now.sides.iter().any(|side| side.holds(s))).count();
            now.gone = if 2 * still >= LEAST { 0 } else { now.gone + 1 };
            if now.gone > 5 {
                self.now = None;
                self.quiet = QUIET;
            }
        } else if self.quiet > 0 {
            return;
        }
        let mut long: Vec<&Spot> = flat()
            .filter(|s| self.flat.get(&cell(&s.at, PART)).is_some_and(|n| *n >= LONG) && self.well.get(&s.cell).is_none_or(|n| *n < 5))
            .filter(|s| !self.told.iter().any(|side| side.holds(s)))
            .collect();
        // All that can be told now is told at once, the largest side first: for all of them the scanner has
        // to go the same way.
        while let Some((side, of)) = largest(&long) {
            long.retain(|s| !side.holds(s));
            self.told.push(side);
            let say = say(&of, surface.size);
            let now = self.now.get_or_insert_with(|| Now { say, sides: Vec::new(), gone: 0 });
            // Another number alone is no news, another way to go is.
            if now.say.lower != say.lower {
                now.say = say;
            }
            now.sides.push(side);
        }
    }
}

/// The side most of these belong to, if it is large enough, and what belongs to it.
fn largest<'a>(long: &[&'a Spot]) -> Option<(Side, Vec<&'a Spot>)> {
    let of = |first: &Spot| -> Vec<&'a Spot> { long.iter().copied().filter(|s| dot(s.facing, first.facing) > 0.6 && dist(&s.at, &first.at) < 80.0).collect() };
    let best = long.iter().step_by(1 + long.len() / 40).map(|s| of(s)).max_by_key(Vec::len).filter(|s| s.len() >= LEAST)?;
    let at = std::array::from_fn(|k| middle(&best, |s| s.at[k]));
    // One of them, so that it always takes some away.
    let facing = best.iter().min_by(|a, b| dist(&a.at, &at).total_cmp(&dist(&b.at, &at)))?.facing;
    Some((Side { at, facing }, best))
}

fn middle(of: &[&Spot], what: impl Fn(&Spot) -> f64) -> f64 {
    let mut all: Vec<f64> = of.iter().map(|s| what(s)).collect();
    all.sort_by(f64::total_cmp);
    all[all.len() / 2]
}

fn say(of: &[&Spot], (w, h): (usize, usize)) -> Steep {
    let at = |k: usize, size: usize| middle(of, |s| s.pixel[k]) / size as f64;
    Steep {
        degrees: (middle(of, |s| s.off) / 5.0).round() as u8 * 5,
        lower: middle(of, |s| s.above) > 45.0,
        // The right camera does not see what is far left in the left one's picture.
        aside: !(0.32..0.82).contains(&at(0, w)) || !(0.2..0.8).contains(&at(1, h)),
    }
}

fn dist(a: &Vec3, b: &Vec3) -> f64 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt()
}

/// The places on upright sides that the scanner should see in this picture but has no depth of, and
/// never had. One for each cell.
fn spots(surface: &Surface, pose: &Pose, level: &Pose, table: bool, cover: &Cover) -> Vec<Spot> {
    let ((w, h), [f, cx, cy]) = (surface.size, surface.lens);
    let up = level.r[2];
    let back = transpose(&pose.r);
    // The same as the scanner sees it.
    let rise = mul(&back, up);
    let height = |p: &Vec3| dot(up, *p) + level.t[2];
    let depth = |p: &Vec3| {
        let (x, y) = (f * p[0] / p[2] + cx, f * p[1] / p[2] + cy);
        let inside = p[2] > 0.0 && (4.0..w as f64 - 4.0).contains(&x) && (4.0..h as f64 - 4.0).contains(&y);
        inside.then(|| f64::from(surface.depth[y as usize * w + x as usize]))
    };
    let at = |x: usize, y: usize| {
        let z = f64::from(surface.depth[y * w + x]);
        (z > 0.0).then(|| [(x as f64 - cx) / f * z, (y as f64 - cy) / f * z, z])
    };
    let mut found: HashMap<[i32; 3], Spot> = HashMap::new();
    for y in (12..h - 12).step_by(STEP) {
        for x in (12..w - 12).step_by(STEP) {
            let Some(p) = at(x, y) else { continue };
            let below = |d: f64| -> Vec3 { std::array::from_fn(|k| p[k] - rise[k] * d) };
            // Most are in the middle of something: the quick way out.
            if depth(&below(3.0 * DOWN)).is_none_or(|z| z > 0.0) {
                continue;
            }
            let top = pose.apply(p);
            let high = height(&top);
            if table && high < 2.5 * MARGIN {
                continue;
            }
            let Some(low) = foot(&depth, &below, if table { high } else { f64::INFINITY }) else { continue };
            if low < 2.5 * MARGIN || cover.at(&top).is_none_or(|c| c.aimed < MEANT) {
                continue;
            }
            let Some(facing) = outward(surface, &at, (x, y), &p, &rise) else { continue };
            let side = mul(&pose.r, facing);
            let mut d = MARGIN;
            while d <= low - MARGIN {
                let q = below(d);
                let far = dot(q, q).sqrt();
                let [square, above] = [facing, rise].map(|n| -dot(q, n) / far);
                let place = pose.apply(q);
                let id = cell(&place, CELL);
                // Hardly seen at all is not seen.
                if square > 0.07 && !found.contains_key(&id) {
                    let measured = [-SAME, 0.0, SAME].iter().any(|o| cover.at(&std::array::from_fn(|k| place[k] + side[k] * o)).is_some_and(|c| c.looks >= 3));
                    if !measured {
                        let pixel = [f * q[0] / q[2] + cx, f * q[1] / q[2] + cy];
                        found.insert(id, Spot { cell: id, at: place, facing: side, off: square.acos().to_degrees(), above: above.asin().to_degrees(), pixel });
                    }
                }
                d += DOWN;
            }
        }
    }
    found.into_values().collect()
}

/// How far down it is to where there is something again, if there is no depth all the way and nothing
/// that stands before it or is seen behind it.
fn foot(depth: &impl Fn(&Vec3) -> Option<f64>, below: &impl Fn(f64) -> Vec3, high: f64) -> Option<f64> {
    let mut d = DOWN;
    while d < DEEPEST {
        if d >= high - DOWN {
            return Some(high);
        }
        let p = below(d);
        let z = depth(&p)?;
        if z > 0.0 && d > 2.0 * DOWN {
            return ((z - p[2]).abs() <= SAME).then_some(d);
        }
        d += DOWN;
    }
    None
}

/// Which way the side below this edge faces, level and as the scanner sees it: as what there is of it
/// does, else away from what lies at the same height.
fn outward(surface: &Surface, at: &impl Fn(usize, usize) -> Option<Vec3>, (x, y): (usize, usize), p: &Vec3, rise: &Vec3) -> Option<Vec3> {
    let w = surface.size.0;
    let (mut n, mut away, mut count) = ([0.0; 3], [0.0; 3], 0.0);
    for v in (y - 12..=y + 12).step_by(3) {
        for u in (x - 12..=x + 12).step_by(3) {
            let Some(q) = at(u, v) else { continue };
            let to: Vec3 = std::array::from_fn(|k| p[k] - q[k]);
            if dot(to, to) > 400.0 || dot(to, *rise).abs() > 8.0 {
                continue;
            }
            count += 1.0;
            let normal = surface.normals[v * w + u];
            (0..3).for_each(|k| {
                away[k] += to[k];
                n[k] += f64::from(normal[k]);
            });
        }
    }
    let flat = |v: Vec3| -> Vec3 { let up = dot(v, *rise); std::array::from_fn(|k| (v[k] - rise[k] * up) / count) };
    let (n, away) = (flat(n), flat(away));
    let long = |v: &Vec3| dot(*v, *v).sqrt();
    let (v, l) = if count < 6.0 { return None } else if long(&n) > 0.6 { (n, long(&n)) } else { (away, long(&away)) };
    (l > 0.5).then(|| v.map(|c| c / l))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::{cores, rotation, Live};
    use crate::frames::{Notes, Recording};
    use crate::scan::tests::{look, LENS};
    use crate::scan::RANGE;

    /// What a scanner standing so many degrees above the table sees of a box 60 mm high. What it sees
    /// too flat has no depth.
    fn seen(above: f64, i: u32) -> (Surface, Pose) {
        let r = rotation([(-above).to_radians(), 0.0, 0.0]);
        let at = Pose { r, t: std::array::from_fn(|k| [0.0, -30.0, 0.0][k] - 300.0 * r[k][2]) };
        let mut depth = look(&at, 100.0, i, |p| {
            let d = [p[0].abs() - 40.0, (p[1] + 30.0).abs() - 30.0, p[2].abs() - 25.0];
            let outside = d.iter().map(|v| v.max(0.0).powi(2)).sum::<f64>().sqrt();
            (-p[1]).min(outside + d[0].max(d[1]).max(d[2]).min(0.0))
        });
        let w = Live::SIZE.0;
        for (k, z) in depth.iter_mut().enumerate() {
            let far = f64::from(*z) / 10.0;
            let p = at.apply([((k % w) as f64 - LENS[1]) / LENS[0] * far, ((k / w) as f64 - LENS[2]) / LENS[0] * far, far]);
            if above > 60.0 && (-58.0..-2.0).contains(&p[1]) {
                *z = 0;
            }
        }
        (Surface::new(&depth, Live::SIZE, LENS, RANGE, cores()), at)
    }

    #[test]
    fn says_once_to_go_lower_until_that_is_done() {
        // The table is at y = 0, and y points down.
        let level = Pose { r: [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]], t: [0.0; 3] };
        let (mut sides, mut cover) = (Sides::default(), Cover::default());
        let mut go = |above: f64, n: u32| -> Vec<Option<Steep>> {
            (0..n).map(|i| {
                let (surface, at) = seen(above, i);
                cover.add(&surface, &at);
                sides.add(&surface, &at, &level, true, &cover);
                sides.hint()
            }).collect()
        };
        let first = go(70.0, 30);
        let hint = first[29].expect("nothing said");
        assert!(first[..LONG as usize - 1].iter().all(Option::is_none), "said at once");
        assert!(hint.lower && !hint.aside && (65..=75).contains(&hint.degrees), "{hint:?}");
        let low = go(30.0, 60);
        assert!(low[10..].iter().all(Option::is_none), "{:?}", &low[..20]);
        // From above again: that side is known now.
        assert!(go(70.0, 70).iter().all(Option::is_none));
    }

    /// Seen from a usual height from the start there is nothing to say.
    #[test]
    fn is_quiet_when_all_is_measured() {
        let level = Pose { r: [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]], t: [0.0; 3] };
        let (mut sides, mut cover) = (Sides::default(), Cover::default());
        for i in 0..40 {
            let (surface, at) = seen(40.0, i);
            cover.add(&surface, &at);
            sides.add(&surface, &at, &level, true, &cover);
            assert_eq!(sides.hint(), None);
        }
    }

    /// What it says of saved scans, which are only read: `STEEP` holds their folders, one in each line.
    #[test]
    fn says_of_saved_scans() {
        let Ok(list) = std::env::var("STEEP") else { return };
        for dir in list.lines().map(|l| std::path::Path::new(l.trim())) {
            let (Ok(recording), Ok(notes)) = (Recording::open(dir), Notes::load(dir)) else { println!("{}: not read", dir.display()); continue };
            let (mut sides, mut cover, mut was, mut joined, mut told) = (Sides::default(), Cover::default(), None, 0, Vec::new());
            let (poses, mut level) = (recording.poses(&notes), notes.level);
            println!("== {} ({} frames)", dir.file_name().unwrap().to_string_lossy(), recording.len());
            for (i, pose) in poses.iter().enumerate() {
                let (Some(pose), Ok(frame)) = (pose, recording.read(i)) else { continue };
                let surface = Surface::new(&frame.depth, frame.size, frame.lens, RANGE, cores());
                if level.is_none() {
                    level = surface.middle().map(|m| surface.level(m)).map(|(up, table)| (up.after(&pose.inverse()), table));
                }
                let Some((level, table)) = level else { continue };
                joined += 1;
                cover.add(&surface, pose);
                sides.add(&surface, pose, &level, table, &cover);
                if sides.hint() != was {
                    was = sides.hint();
                    println!("  {i}: {}", was.map_or("over".into(), |s| s.say()));
                }
                for side in &sides.told[told.len()..] {
                    let cells: Vec<_> = spots(&surface, pose, &level, table, &cover).into_iter().filter(|s| s.off >= FLAT && side.holds(s)).map(|s| s.at).collect();
                    println!("    {i}: {} places at {:.0?}", cells.len(), level.apply(side.at));
                    told.push((i, cells));
                }
            }
            for (i, cells) in told {
                let now = cells.iter().filter(|c| cover.at(c).is_some_and(|c| c.looks >= 3)).count();
                println!("  told at {i}: {now} of {} places measured in the end", cells.len());
            }
            println!("  {joined} joined");
        }
    }
}
