//! Finds better places for all frames of a scan at once.
//!
//! While scanning, each frame is laid on the model made by the frames before it, so small
//! errors add up along the way. Here every frame is compared with its neighbours in time
//! and with others that saw the same part at another moment, and all places are moved
//! together until the surfaces lie on each other as well as they can.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use serde_json::{json, Value};

use crate::calibration::{mul, Camera, Vec3};
use crate::depth::cores;
use crate::finish::Finish;
use crate::frames::{Notes, Recorder, Recording};
use crate::gpu::Card;
use crate::infrared::chosen;
use crate::markers::Ticked;
use crate::planes::cross;
use crate::rays;
use crate::scan::{half_size, Scan, Step, EARLY, LITTLE, UNSURE};
use crate::stickers::{distance, Board, Pin, Sticker, PATTERN, TAG};
use crate::tags::Seen;
use crate::track::{Pose, Surface};

/// Called with what is going on and how far it is, 0 to 1. Answers false to stop.
pub type Progress<'a> = &'a mut (dyn FnMut(&'static str, f64) -> bool + Send);

pub const STOPPED: &str = "stopped";
const NOTHING: &str = "no frame of this scan shows anything in range";
/// More frames than this are not moved one by one; those between follow their neighbours.
const MOST_VIEWS: usize = 2000;
/// Every so many pixels, both ways, one is compared. Fewer let the noise show.
const SAMPLE: usize = 6;
/// Directions are kept for every so many pixels.
const COARSE: usize = 4;
/// How far apart surfaces may be, in mm, round by round.
const GATES: [f64; 16] = [10.0, 10.0, 8.0, 6.0, 5.0, 4.0, 4.0, 3.0, 3.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0];
/// Turns are measured at this distance, in mm, so that they compare with shifts.
const REACH: f64 = 150.0;

type Six = [f64; 6];
type Block = [Six; 6];

/// Works through `0..n` on all cores; the answers are in order.
pub fn spread<T: Send>(n: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let mut all: Vec<(usize, T)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..cores().min(n))
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= n {
                            return mine;
                        }
                        mine.push((i, work(i)));
                    }
                })
            })
            .collect();
        threads.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    all.sort_unstable_by_key(|a| a.0);
    all.into_iter().map(|a| a.1).collect()
}

type Sample = ([f32; 3], [f32; 3], f32);

/// A frame ready to be compared with others.
struct View {
    frame: usize,
    pose: Pose,
    lens: [f64; 3],
    size: (usize, usize),
    depth: Vec<u16>,
    /// Direction of the surface at every `COARSE`th pixel; all 0 where it is unknown.
    normals: Vec<[i8; 3]>,
    /// Point, direction and trust. What lies far behind comes last, after `near` others.
    samples: Vec<Sample>,
    near: usize,
    /// The middle of the near part, from the scanner, and how far that part reaches.
    middle: Vec3,
    reach: f64,
    stickers: Vec<Sticker>,
    /// Tags its picture shows where there is no depth, and the camera that saw them.
    flat: Option<(Vec<Seen>, Camera)>,
    /// Which of the scans it is from, when two are refined together.
    part: usize,
    /// The pixels that show the object, which is all that two scans have in common, 64 each.
    own: Vec<u64>,
}

impl View {
    fn new(frame: usize, pose: Pose, surface: &Surface, stickers: Vec<Sticker>) -> Self {
        let (w, h) = surface.size;
        let normals = (0..h.div_ceil(COARSE) * w.div_ceil(COARSE)).map(|k| {
            let i = k / w.div_ceil(COARSE) * COARSE * w + k % w.div_ceil(COARSE) * COARSE;
            if surface.facing[i] > 0.15 { surface.normals[i].map(|v| (v * 127.0).round() as i8) } else { [0; 3] }
        });
        let behind = surface.behind();
        let (mut samples, behind): (Vec<_>, Vec<_>) = surface.samples(SAMPLE).into_iter().partition(|s| !behind.as_ref().is_some_and(|b| b.holds(&s.0)));
        let near = samples.len();
        let share = 1.0 / near.max(1) as f64;
        let middle: Vec3 = std::array::from_fn(|k| samples.iter().map(|s| s.0[k]).sum::<f64>() * share);
        let reach = (samples.iter().map(|s| (0..3).map(|k| (s.0[k] - middle[k]).powi(2)).sum::<f64>()).sum::<f64>() * share).sqrt().max(1.0);
        samples.extend(behind);
        let samples = samples.into_iter().map(|(p, n, trust)| (p.map(|v| v as f32), n.map(|v| v as f32), trust as f32));
        View {
            frame,
            pose,
            lens: surface.lens,
            size: surface.size,
            depth: surface.depth.iter().map(|z| (z * 10.0).round() as u16).collect(),
            normals: normals.collect(),
            samples: samples.collect(),
            near,
            middle,
            reach,
            stickers,
            flat: None,
            part: 0,
            own: Vec::new(),
        }
    }

    /// Whether what is seen there belongs to the object.
    fn owns(&self, q: Vec3) -> bool {
        let [f, cx, cy] = self.lens;
        let (x, y) = ((q[0] / q[2] * f + cx).round(), (q[1] / q[2] * f + cy).round());
        let (w, h) = self.size;
        q[2] > 0.0 && x >= 0.0 && y >= 0.0 && x < w as f64 && y < h as f64 && {
            let i = y as usize * w + x as usize;
            self.own[i / 64] >> (i % 64) & 1 == 1
        }
    }

    /// Without what lies behind, unless hardly anything else is there.
    fn main(&self) -> &[Sample] {
        &self.samples[..if self.near >= 300 { self.near } else { self.samples.len() }]
    }

    /// The surface this frame saw in the direction of `q`, and which way it faces.
    fn hit(&self, q: Vec3) -> Option<(Vec3, Vec3)> {
        if q[2] < 50.0 {
            return None;
        }
        let [f, cx, cy] = self.lens;
        let (x, y) = (q[0] / q[2] * f + cx, q[1] / q[2] * f + cy);
        let (w, h) = self.size;
        if x < 0.0 || y < 0.0 || x >= (w - 1) as f64 || y >= (h - 1) as f64 {
            return None;
        }
        let (px, py) = (x as usize, y as usize);
        let i = py * w + px;
        let four = [self.depth[i], self.depth[i + 1], self.depth[i + w], self.depth[i + w + 1]];
        let (low, high) = (*four.iter().min()?, *four.iter().max()?);
        // Not over unknown depth or an edge.
        if low == 0 || u32::from(high - low) * 100 > u32::from(low) * 2 {
            return None;
        }
        let n = self.normals[(py + COARSE / 2).min(h - 1) / COARSE * w.div_ceil(COARSE) + (px + COARSE / 2).min(w - 1) / COARSE];
        if n == [0; 3] {
            return None;
        }
        let (fx, fy) = (x - px as f64, y - py as f64);
        let [a, b, c, d] = four.map(|z| f64::from(z) / 10.0);
        let z = (a * (1.0 - fx) + b * fx) * (1.0 - fy) + (c * (1.0 - fx) + d * fx) * fy;
        Some(([(x - cx) * z / f, (y - cy) * z / f, z], n.map(|v| f64::from(v) / 127.0)))
    }
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// How one frame lies on another.
#[derive(Clone, Copy, Default)]
struct Meeting {
    a: Block,
    b: Six,
    weight: f64,
    /// Samples that met a surface at about their distance, and those lying on it.
    covered: f64,
    matched: f64,
    /// Distances added up, none counting for more than the gate.
    apart: f64,
}

/// Compares two frames both ways, so that what one way pulls aside at edges the other way
/// pulls back.
fn meet_both(a: &View, b: &View, pivot: Vec3, gate: f64) -> Meeting {
    let near = meet_parts(a, b, pivot, gate, (&a.samples[..a.near], &b.samples[..b.near]));
    if firm(&near, a, pivot) > 0.005 {
        return near;
    }
    // Too little to go by, so what lies behind has to help, even if it may have moved.
    meet_parts(a, b, pivot, gate, (&a.samples, &b.samples))
}

/// How firmly the shape holds the near part of `a`, 0 to 1, as `hold` in `Fit`: turns are
/// about the middle of that part and measured at its own size.
fn firm(m: &Meeting, a: &View, pivot: Vec3) -> f64 {
    let middle = a.pose.apply(a.middle);
    let aside: Vec3 = std::array::from_fn(|k| (pivot[k] - middle[k]) / a.reach);
    let mut by = [[0.0; 6]; 6];
    for k in 0..3 {
        (by[k][k], by[k + 3][k + 3]) = (REACH / a.reach, 1.0);
        let unit = std::array::from_fn(|i| f64::from(u8::from(i == k)));
        let turn = cross(aside, unit);
        (0..3).for_each(|i| by[i][k + 3] = turn[i]);
    }
    let weight = m.weight.max(1e-9);
    let half: Block = std::array::from_fn(|i| std::array::from_fn(|j| (0..6).map(|k| by[i][k] * m.a[k][j]).sum::<f64>() / weight));
    let moved: Block = std::array::from_fn(|i| std::array::from_fn(|j| (0..6).map(|k| half[i][k] * by[j][k]).sum()));
    inverted(&moved).map_or(0.0, |a| 1.0 / (0..6).map(|k| a[k][k]).fold(1e-9, f64::max))
}

fn meet_parts(a: &View, b: &View, pivot: Vec3, gate: f64, of: (&[Sample], &[Sample])) -> Meeting {
    let (mut m, back) = (meet(a, b, pivot, gate, of.0.iter()), meet(b, a, pivot, gate, of.1.iter()));
    for r in 0..6 {
        (0..6).for_each(|c| m.a[r][c] += back.a[r][c]);
        m.b[r] -= back.b[r];
    }
    m.weight += back.weight;
    m.covered += back.covered;
    m.matched += back.matched;
    m.apart += back.apart;
    m
}

/// Compares samples of `a` with what `b` saw. Moves are about `pivot`.
fn meet<'a>(a: &View, b: &View, pivot: Vec3, gate: f64, samples: impl Iterator<Item = &'a Sample>) -> Meeting {
    let mut m = Meeting::default();
    let into = b.pose.inverse().after(&a.pose);
    let across = a.part != b.part;
    for (p, normal, trust) in samples {
        let p = p.map(f64::from);
        let q = into.apply(p);
        let Some((hit, facing)) = b.hit(q) else { continue };
        if across && !(a.owns(p) && b.owns(q)) {
            continue;
        }
        let d: Vec3 = std::array::from_fn(|k| hit[k] - q[k]);
        // Further apart one hides the other, which says nothing about the places.
        if dot(d, d) > 40.0 * 40.0 {
            continue;
        }
        let trust = f64::from(*trust);
        m.covered += trust;
        let error = dot(d, facing);
        if error.abs() >= gate || dot(mul(&into.r, normal.map(f64::from)), facing) < 0.8 {
            m.apart += trust * gate;
            continue;
        }
        m.apart += trust * error.abs();
        m.matched += trust;
        let soft = 1.0 - (error / gate).powi(2);
        let weight = trust * soft * soft;
        let world = b.pose.apply(q);
        let n = mul(&b.pose.r, facing);
        let turn = cross(std::array::from_fn(|k| (world[k] - pivot[k]) / REACH), n);
        let row = [turn[0], turn[1], turn[2], n[0], n[1], n[2]];
        for i in 0..6 {
            for j in 0..6 {
                m.a[i][j] += weight * row[i] * row[j];
            }
            m.b[i] += weight * row[i] * error;
        }
        m.weight += weight;
    }
    m
}

/// Adds the stickers that both frames saw. Each counts for a share of all of the surface, as
/// when tracking.
fn meet_stickers(m: &mut Meeting, a: &View, b: &View, pivot: Vec3, gate: f64) {
    let into = b.pose.inverse().after(&a.pose);
    let whole = m.weight.max(1.0);
    let mut pins: Vec<(Pin, Option<u16>)> = Vec::new();
    let across = a.part != b.part;
    for s in a.stickers.iter().filter(|s| !across || a.owns(s.at)) {
        let at = into.apply(s.at);
        let far = |o: &Sticker| (0..3).map(|k| (o.at[k] - at[k]).powi(2)).sum::<f64>();
        let Some(o) = b.stickers.iter().filter(|o| o.code == s.code && (!across || b.owns(o.at))).min_by(|x, y| far(x).total_cmp(&far(y))) else { continue };
        if dot(mul(&into.r, s.facing), o.facing) < 0.7 {
            continue;
        }
        pins.push((Pin { here: s.at, there: b.pose.apply(o.at), facing: mul(&b.pose.r, o.facing), sure: s.code.is_some() }, s.code.map(|c| c / 4)));
    }
    for (pin, tag) in &pins {
        // Two tags that lie to each other as before were not moved: they are the same ones
        // however far the places have drifted apart.
        let same = |o: &Pin| (distance(pin.here, o.here) - distance(pin.there, o.there)).abs() < 2.0;
        let fixed = tag.is_some() && pins.iter().filter(|(o, other)| other.is_some() && other != tag && same(o)).count() >= TAG;
        let gate = if fixed { (4.0 * gate).clamp(3.0, 60.0) } else { gate.clamp(3.0, 8.0) };
        for (row, error, weight) in pin.rows(&a.pose, pivot, REACH, gate).into_iter().flatten() {
            for i in 0..6 {
                (0..6).for_each(|j| m.a[i][j] += weight * whole * row[i] * row[j]);
                m.b[i] += weight * whole * row[i] * error;
            }
        }
    }
}

/// Which frames to compare: neighbours in time, and for each frame the best one from
/// every part of the scan that saw the same thing.
fn pairs(views: &[View], gate: f64) -> Vec<(usize, usize)> {
    const PARTS: usize = 8;
    const LATER: usize = 12;
    /// Samples skipped while only looking for what belongs together.
    const ROUGH: usize = 96;
    let n = views.len();
    let near = (0..n).flat_map(|i| [1, 2, 4, 8].map(|d| (i, i + d))).filter(|&(i, j)| j < n && views[i].part == views[j].part);
    // Each of two scans gets half of the choices, however many frames it has.
    let first = views.iter().filter(|v| v.part == 0).count();
    let slot = |j: usize| match j.checked_sub(first) {
        None if first == n => j * PARTS / n,
        None => j * (PARTS / 2) / first,
        Some(k) => PARTS / 2 + k * (PARTS / 2) / (n - first),
    };
    let far = spread(n, |i| {
        let mut best = [(0.25, usize::MAX); PARTS];
        for j in (0..n).filter(|j| j.abs_diff(i) >= LATER) {
            let (a, b) = (&views[i], &views[j]);
            let facing = |v: &View| [v.pose.r[0][2], v.pose.r[1][2], v.pose.r[2][2]];
            if dot(facing(a), facing(b)) < 0.3 {
                continue;
            }
            let m = meet(a, b, [0.0; 3], gate, a.main().iter().step_by(ROUGH));
            // Few samples make for a lucky score.
            let all = a.main().iter().step_by(ROUGH).filter(|s| a.part == b.part || a.owns(s.0.map(f64::from)));
            let share = m.matched / all.map(|s| f64::from(s.2)).sum::<f64>().max(if a.part == b.part { 1e-9 } else { 8.0 });
            let best = &mut best[slot(j)];
            if m.matched > 0.4 * m.covered && share > best.0 {
                *best = (share, j);
            }
        }
        best.map(|(_, j)| (i, j))
    });
    near.chain(far.into_iter().flatten().filter(|&(_, j)| j != usize::MAX)).collect()
}

fn inverted(a: &Block) -> Option<Block> {
    let mut out = [[0.0; 6]; 6];
    for k in 0..6 {
        let x = crate::track::solve(a, &std::array::from_fn(|i| f64::from(u8::from(i == k))))?;
        (0..6).for_each(|i| out[i][k] = x[i]);
    }
    Some(out)
}

fn times(a: &Block, x: &Six) -> Six {
    std::array::from_fn(|i| (0..6).map(|j| a[i][j] * x[j]).sum())
}

/// The moves that bring all pairs together best, by conjugate gradients. The first frame
/// stays where it is.
fn moves(n: usize, meetings: &[(usize, usize, Meeting)]) -> Vec<Six> {
    let mut diagonal = vec![[[0.0; 6]; 6]; n];
    let mut rest = vec![[0.0; 6]; n];
    for (i, j, m) in meetings {
        for r in 0..6 {
            for c in 0..6 {
                diagonal[*i][r][c] += m.a[r][c];
                diagonal[*j][r][c] += m.a[r][c];
            }
            rest[*i][r] += m.b[r];
            rest[*j][r] -= m.b[r];
        }
    }
    let ready: Vec<Block> = diagonal.iter().map(|d| inverted(d).unwrap_or([[0.0; 6]; 6])).collect();
    let apply = |x: &[Six]| {
        let mut out = vec![[0.0; 6]; n];
        for (i, j, m) in meetings {
            let force = times(&m.a, &std::array::from_fn(|k| x[*i][k] - x[*j][k]));
            for k in 0..6 {
                out[*i][k] += force[k];
                out[*j][k] -= force[k];
            }
        }
        out[0] = [0.0; 6];
        out
    };
    let inner = |a: &[Six], b: &[Six]| a.iter().flatten().zip(b.iter().flatten()).map(|(x, y)| x * y).sum::<f64>();
    let prepared = |r: &[Six]| {
        let mut z: Vec<Six> = r.iter().zip(&ready).map(|(r, a)| times(a, r)).collect();
        z[0] = [0.0; 6];
        z
    };
    rest[0] = [0.0; 6];
    let mut x = vec![[0.0; 6]; n];
    let mut z = prepared(&rest);
    let mut way = z.clone();
    let mut size = inner(&rest, &z);
    let goal = size * 1e-10;
    for _ in 0..400 {
        if size <= goal || size <= 0.0 {
            break;
        }
        let bent = apply(&way);
        let along = inner(&way, &bent);
        if along <= 0.0 {
            break;
        }
        let step = size / along;
        for i in 0..n {
            for k in 0..6 {
                x[i][k] += step * way[i][k];
                rest[i][k] -= step * bent[i][k];
            }
        }
        z = prepared(&rest);
        let now = inner(&rest, &z);
        let keep = now / size;
        size = now;
        for (w, z) in way.iter_mut().zip(&z) {
            (0..6).for_each(|k| w[k] = z[k] + keep * w[k]);
        }
    }
    x
}

/// How far surfaces lie apart on average, in mm, and how much of them lies together.
fn judge(views: &[View], pairs: &[(usize, usize)]) -> (f64, f64) {
    let all = spread(pairs.len(), |k| meet(&views[pairs[k].0], &views[pairs[k].1], [0.0; 3], APART, views[pairs[k].0].main().iter()));
    let sum = |f: fn(&Meeting) -> f64| all.iter().map(f).sum::<f64>();
    let covered = sum(|m| m.covered).max(1e-9);
    (sum(|m| m.apart) / covered, sum(|m| m.matched) / covered)
}

/// How far the stickers that two frames share lie apart on average, in mm. One without its
/// like counts as `APART`.
fn stickers_apart(views: &[View], pairs: &[(usize, usize)]) -> f64 {
    let (mut sum, mut n) = (0.0, 0);
    for (a, b) in pairs.iter().map(|&(i, j)| (&views[i], &views[j])) {
        let theirs: Vec<Vec3> = b.stickers.iter().map(|s| b.pose.apply(s.at)).collect();
        for at in a.stickers.iter().map(|s| a.pose.apply(s.at)) {
            sum += theirs.iter().map(|o| (0..3).map(|k| (o[k] - at[k]).powi(2)).sum::<f64>().sqrt()).fold(APART, f64::min);
            n += 1;
        }
    }
    sum / f64::from(n.max(1))
}

/// What refining did: mean distance between surfaces seen from different places, in mm,
/// where none counts for more than `APART`, and the share that lies together, before and
/// after.
#[derive(Clone, Copy, Debug)]
pub struct Report {
    pub frames: usize,
    /// Frames that were lost while scanning and could be placed now. They are not part of
    /// the comparison below.
    pub found: usize,
    pub before: (f64, f64),
    pub after: (f64, f64),
}

/// What lies further apart than this counts as not lying together, in mm.
const APART: f64 = 3.0;

/// Mean distance of what does lie together, from what `judge` found.
pub fn between((apart, together): (f64, f64)) -> f64 {
    ((apart - APART * (1.0 - together)) / together.max(1e-9)).max(0.0)
}

fn improve(views: &mut [View], from: f64, progress: &mut dyn FnMut(f64) -> bool) -> Result<((f64, f64), (f64, f64)), String> {
    let old: Vec<Pose> = views.iter().map(|v| v.pose).collect();
    let centre: Vec3 = {
        let middle = |v: &View| {
            let n = v.samples.len().max(1) as f64;
            v.pose.apply(std::array::from_fn(|k| v.samples.iter().map(|s| f64::from(s.0[k])).sum::<f64>() / n))
        };
        std::array::from_fn(|k| views.iter().map(|v| middle(v)[k]).sum::<f64>() / views.len() as f64)
    };
    let gates: Vec<f64> = GATES.into_iter().filter(|&g| g <= from).collect();
    let mut chosen = Vec::new();
    for (round, &gate) in gates.iter().enumerate() {
        if !progress(round as f64 / gates.len() as f64) {
            return Err(STOPPED.into());
        }
        // Better places show more of what belongs together.
        if round % 4 == 0 {
            chosen = pairs(views, gate.max(4.0));
        }
        let met = spread(chosen.len(), |k| {
            let (i, j) = chosen[k];
            let mut m = meet_both(&views[i], &views[j], centre, gate);
            // Holds a pair together where its shape does not, as on a bare table.
            // Two scans may have only walls in common, along which nothing stops them.
            let firm = if views[i].part == views[j].part { 1e-5 } else { 1e-2 };
            (0..6).for_each(|k| m.a[k][k] += firm * m.weight.max(1.0));
            // A comparison that fits badly is more likely wrong than useful.
            let trust = if m.matched < 0.3 * m.covered { 0.0 } else { 1.0 };
            m.b.iter_mut().for_each(|v| *v *= trust);
            if trust == 0.0 {
                m.a = std::array::from_fn(|r| std::array::from_fn(|c| if r == c { 1e-3 } else { 0.0 }));
            }
            meet_stickers(&mut m, &views[i], &views[j], centre, gate);
            (i, j, m)
        });
        let mut most = 0.0f64;
        for (view, step) in views.iter_mut().zip(moves(old.len(), &met)) {
            view.pose = view.pose.moved(&step, centre, REACH);
            most = step.iter().fold(most, |m, v| m.max(v.abs()));
        }
        if gate <= 2.0 && most < 0.005 {
            break;
        }
    }
    let after = judge(views, &chosen);
    let stickers_after = stickers_apart(views, &chosen);
    let new: Vec<Pose> = views.iter().map(|v| v.pose).collect();
    views.iter_mut().zip(&old).for_each(|(v, p)| v.pose = *p);
    let before = judge(views, &chosen);
    // Never make it worse. On a flat thing only the stickers tell.
    let same = after.0 < before.0 + 0.01 && stickers_after < 0.95 * stickers_apart(views, &chosen);
    if after.0 < before.0 || same {
        views.iter_mut().zip(new).for_each(|(v, p)| v.pose = p);
        Ok((before, after))
    } else {
        Ok((before, before))
    }
}

/// Improves the places in `poses`.
fn settle(scan: &Scan, recording: &Recording, poses: &mut [Option<Pose>], from: f64, progress: Progress) -> Result<((f64, f64), (f64, f64)), String> {
    let read = |i: usize, pose: Pose| {
        let frame = recording.read(i)?;
        let surface = scan.surface(&frame.depth, frame.size, frame.lens, 1)?;
        let (stickers, flat) = Scan::stickers_and_tags(frame.color.as_deref(), &frame.camera, &surface, &scan.markers);
        let stickers = [stickers, chosen(&frame.stickers, &scan.markers)].concat();
        Ok(View { flat: Some((flat, half_size(&frame.camera))), ..View::new(i, pose, &surface, stickers) })
    };
    let placed: Vec<usize> = (0..poses.len()).filter(|&i| poses[i].is_some()).collect();
    let mut views = look(&[&placed], poses, &read, progress)?;
    // Tags that other frames saw well tell where a frame was even if its depth image does
    // not show them.
    let mut board = Board::default();
    views.iter().for_each(|v| board.learn(&v.pose, &v.stickers));
    let known = board.known();
    let all = views.len();
    for (n, part) in views.chunks_mut(2 * cores()).enumerate() {
        if !progress("Matching the tags", (n * 2 * cores()) as f64 / all as f64) {
            return Err(STOPPED.into());
        }
        let more = spread(part.len(), |k| part[k].flat.as_ref().map_or_else(Vec::new, |(flat, camera)| rays::stickers(&known, flat, camera)));
        for (v, stickers) in part.iter_mut().zip(more) {
            v.stickers.extend(stickers);
            v.flat = None;
        }
    }
    let result = improve(&mut views, from, &mut |share| progress("Refining", share))?;
    follow(&views, &placed, poses);
    Ok(result)
}

/// Gets frames ready to be compared: all of them, or some spread evenly over each list.
fn look(lists: &[&[usize]], poses: &[Option<Pose>], read: &(impl Fn(usize, Pose) -> Result<View, String> + Sync), progress: Progress) -> Result<Vec<View>, String> {
    let all: usize = lists.iter().map(|l| l.len()).sum();
    if all < 3 {
        return Err("there are too few frames to refine".into());
    }
    let picked: Vec<usize> = lists.iter().flat_map(|l| l.iter().copied().step_by(all.div_ceil(MOST_VIEWS))).collect();
    let mut views = Vec::with_capacity(picked.len());
    for part in picked.chunks(2 * cores()) {
        if !progress("Reading frames", views.len() as f64 / picked.len() as f64) {
            return Err(STOPPED.into());
        }
        for view in spread(part.len(), |k| read(part[k], poses[part[k]].unwrap())) {
            views.push(view?);
        }
    }
    Ok(views)
}

/// Those between the picked ones move along with the one before them.
fn follow(views: &[View], placed: &[usize], poses: &mut [Option<Pose>]) {
    let mut at = 0;
    for &i in placed {
        while at + 1 < views.len() && views[at + 1].frame <= i {
            at += 1;
        }
        let v = &views[at];
        let moved = v.pose.after(&poses[v.frame].unwrap().inverse());
        if i != v.frame {
            poses[i] = Some(moved.after(&poses[i].unwrap()).cleaned());
        }
    }
    views.iter().for_each(|v| poses[v.frame] = Some(v.pose));
}

/// One of two scans of the same object.
pub struct Half<'a> {
    pub recording: &'a Recording,
    /// Its places in the space of both.
    pub poses: Vec<Option<Pose>>,
    pub range: [f64; 2],
    pub markers: Ticked,
    /// Tells which pixels of a frame show the object.
    pub own: &'a (dyn Fn(usize, &Surface) -> Vec<bool> + Sync),
}

/// How far the object as one scan saw it lies from how the other one did, in mm, and the
/// share that lies together, before and after.
pub type Seam = ((f64, f64), (f64, f64));

/// Improves the places of two scans together. Within each everything counts, also what the
/// object stood on, which keeps it in shape; between them only the object does.
pub fn together(halves: &mut [Half; 2], progress: Progress) -> Result<Option<Seam>, String> {
    let first = halves[0].poses.len();
    let mut poses: Vec<Option<Pose>> = halves.iter().flat_map(|h| h.poses.iter().copied()).collect();
    let read = |i: usize, pose: Pose| {
        let (part, k) = if i < first { (0, i) } else { (1, i - first) };
        let half = &halves[part];
        let frame = half.recording.read(k)?;
        let surface = Surface::new(&frame.depth, frame.size, frame.lens, half.range, 1);
        let stickers = Scan::stickers(frame.color.as_deref(), &frame.camera, &surface, &half.markers);
        let stickers = [stickers, chosen(&frame.stickers, &half.markers)].concat();
        Ok(View { part, own: (half.own)(k, &surface).chunks(64).map(|c| c.iter().rev().fold(0, |all, own| all << 1 | u64::from(*own))).collect(), ..View::new(i, pose, &surface, stickers) })
    };
    let placed: Vec<usize> = (0..poses.len()).filter(|&i| poses[i].is_some()).collect();
    let (one, other) = placed.split_at(placed.partition_point(|&i| i < first));
    let mut views = look(&[one, other], &poses, &read, progress)?;
    improve(&mut views, 3.0, &mut |share| progress("Refining", share))?;
    let seam: Vec<(usize, usize)> = pairs(&views, 4.0).into_iter().filter(|&(i, j)| views[i].part != views[j].part).collect();
    let after = judge(&views, &seam);
    let better: Vec<Pose> = views.iter().map(|v| v.pose).collect();
    views.iter_mut().for_each(|v| v.pose = poses[v.frame].unwrap());
    let before = judge(&views, &seam);
    views.iter_mut().zip(better).for_each(|(v, p)| v.pose = p);
    follow(&views, &placed, &mut poses);
    halves[1].poses = poses.split_off(first);
    halves[0].poses = poses;
    Ok((!seam.is_empty()).then_some((before, after)))
}

/// Builds the model again from the frames and what `notes` says about them.
pub fn rebuild(scan: &mut Scan, recording: &Recording, notes: &mut Notes, spacing: f64, progress: Progress) -> Result<(), String> {
    build(scan, recording, recording.poses(notes), notes, spacing, None, progress)
}

/// The same without what lies lower than `low` in the levelled space, which then takes no memory.
pub fn rebuild_above(scan: &mut Scan, recording: &Recording, notes: &mut Notes, spacing: f64, low: Option<f64>, progress: Progress) -> Result<(), String> {
    build(scan, recording, recording.poses(notes), notes, spacing, low, progress)
}

/// Builds the model again with the detail that was wanted for it. A scan that went on after it got
/// coarser may reach further out than the grid with that detail; then it stays coarser. One that did
/// not go on loses nothing: what lies outside did so from the start.
pub fn restore(scan: &mut Scan, recording: &Recording, notes: &mut Notes, progress: Progress) -> Result<(), String> {
    let (before, wanted) = (notes.clone(), notes.detail());
    rebuild(scan, recording, notes, wanted, progress)?;
    if let Some(held) = before.spacing.filter(|held| *held > wanted && before.further && scan.outside()) {
        *notes = Notes { wanted: None, further: false, ..before };
        rebuild(scan, recording, notes, held, progress)?;
    }
    Ok(())
}

/// Builds the model from the frames that have a place, and puts those places in `notes`.
fn build(scan: &mut Scan, recording: &Recording, mut poses: Vec<Option<Pose>>, notes: &mut Notes, spacing: f64, low: Option<f64>, progress: Progress) -> Result<(), String> {
    scan.clear(spacing);
    scan.run = recording.last_run();
    let placed: Vec<usize> = (0..poses.len()).filter(|&i| poses[i].is_some()).collect();
    // The grid's middle depends on the spacing, so everything moves along with it. A scan from
    // when the grid was smaller, or that got coarser on the way, is not near the middle either.
    let settled = notes.level.is_some() && notes.spacing == Some(spacing);
    let mut shift = None;
    for &i in &placed {
        let frame = recording.read(i)?;
        if let Some(middle) = scan.surface(&frame.depth, frame.size, frame.lens, cores())?.middle_of(LITTLE) {
            let pose = poses[i].unwrap();
            let there = scan.centred(&pose, middle);
            let near = there.t.iter().zip(pose.t).all(|(a, b)| (a - b).abs() < scan.side() / 8.0);
            // By whole steps, so that a model stays the same.
            let steps = std::array::from_fn(|k| ((there.t[k] - pose.t[k]) / spacing).round() * spacing);
            shift = Some(if settled && near { Pose::default() } else { Pose { t: steps, ..Pose::default() } });
            break;
        }
    }
    let Some(shift) = shift else { return Err(NOTHING.into()) };
    poses.iter_mut().flatten().for_each(|p| *p = shift.after(p));
    if let (Some(low), Some((level, _))) = (low, &notes.level) {
        scan.only_above(level.after(&shift.inverse()), low);
    }
    for (n, part) in placed.chunks(cores()).enumerate() {
        if !progress("Building the model", (n * cores()) as f64 / placed.len() as f64) {
            return Err(STOPPED.into());
        }
        let read = spread(part.len(), |k| {
            let frame = recording.read(part[k])?;
            let surface = scan.surface(&frame.depth, frame.size, frame.lens, 1)?;
            Ok::<_, String>((frame, surface))
        });
        for (&i, frame) in part.iter().zip(read) {
            let (frame, mut surface) = frame?;
            scan.aim(frame.lens, &frame.camera);
            scan.leave_out_moved(&mut surface, &poses[i].unwrap())?;
            scan.place(&surface, poses[i].unwrap(), frame.color.as_deref())?;
            scan.learn(&poses[i].unwrap(), &frame.stickers);
        }
        scan.wait()?;
    }
    if scan.frames == 0 {
        return Err(NOTHING.into());
    }
    scan.look_away();
    if let Some((level, table)) = notes.level {
        (scan.level, scan.table) = (level.after(&shift.inverse()), table);
    }
    notes.level = Some((scan.level, scan.table));
    notes.poses = poses;
    notes.spacing = Some(scan.spacing());
    // What is too big for the card itself would be built twice at every opening.
    if scan.short() {
        notes.wanted.get_or_insert(spacing);
    } else {
        notes.wanted.take_if(|w| *w >= spacing);
    }
    notes.further &= notes.wanted.is_some();
    notes.range = Some(scan.range);
    notes.markers = Some(scan.markers.clone());
    Ok(())
}

/// Frames without a place that may lie between a lost one and where its search starts.
const GAP: usize = 30;

/// Tries to place frames that were lost while scanning, now that there is a whole model.
fn find_lost(scan: &mut Scan, recording: &Recording, poses: &mut [Option<Pose>], notes: &Notes, progress: Progress) -> Result<usize, String> {
    let lost: Vec<usize> = (0..poses.len()).filter(|&i| poses[i].is_none() && recording.usable(i, notes)).collect();
    let mut found = 0;
    // From both ends of every gap, so that each frame starts from the last one that has a
    // place, and from where that one was going.
    let forward = lost.iter().map(|&i| (i, true));
    let backward = lost.iter().rev().map(|&i| (i, false));
    for (n, (i, forward)) in forward.chain(backward).enumerate() {
        if n % 8 == 0 && !progress("Placing lost frames", n as f64 / (2 * lost.len()) as f64) {
            return Err(STOPPED.into());
        }
        if poses[i].is_some() {
            continue;
        }
        let step = |i: usize| if forward { i.checked_sub(1) } else { Some(i + 1).filter(|&i| i < poses.len()) };
        let mut before = std::iter::successors(step(i), |&i| step(i)).take(GAP);
        let mut near = Vec::new();
        if let Some(j) = before.find(|&j| poses[j].is_some()) {
            near.push(poses[j].unwrap());
            if let Some(earlier) = step(j).and_then(|k| poses[k]) {
                near.push(near[0].after(&earlier.inverse().after(&near[0])));
            }
        } else if !forward || scan.board.count() < PATTERN {
            // Only stickers can tell, and they say the same from both sides.
            continue;
        }
        let frame = recording.read(i)?;
        let surface = scan.surface(&frame.depth, frame.size, frame.lens, cores())?;
        scan.aim(frame.lens, &frame.camera);
        if let Some(pose) = scan.find(&surface, frame.color.as_deref(), &frame.stickers, &near)? {
            poses[i] = Some(pose);
            found += 1;
        }
    }
    Ok(found)
}

/// Goes from the frames that have a place into the gaps next to them, as if scanning there: what
/// is found comes into the model at once, so that the next frame finds ground that was not in it
/// before. First backwards: a gap often begins with a jump, but ends where the scanner had found
/// its way again. What was found elsewhere than it gets to is forgotten: one of the two is wrong.
fn follow_gaps(scan: &mut Scan, recording: &Recording, poses: &mut [Option<Pose>], notes: &Notes, progress: Progress) -> Result<(), String> {
    let usable: Vec<usize> = (0..poses.len()).filter(|&i| recording.usable(i, notes)).collect();
    // Only what was placed while scanning is firm enough to start from. What was found since has to
    // agree with the way that leads there.
    let firm = |i: usize| notes.poses[i].is_some();
    let lost = usable.iter().filter(|&&i| !firm(i)).count();
    let mut done = 0;
    for backward in [true, false] {
        let order: Vec<usize> = if backward { usable.iter().rev().copied().collect() } else { usable.clone() };
        let mut at = 1;
        while at < order.len() {
            if firm(order[at]) || !firm(order[at - 1]) {
                at += 1;
                continue;
            }
            let end = (at..order.len()).find(|&k| firm(order[k])).unwrap_or(order.len());
            if order[at..end].iter().all(|&i| poses[i].is_some()) {
                (done, at) = (done + end - at, end);
                continue;
            }
            // Frame numbers go up in the way it walks.
            let from = recording.read(order[at - 1])?;
            let number = |id: u32| from.id.wrapping_add(id.abs_diff(from.id));
            let pose = poses[order[at - 1]].unwrap();
            let motion = match at.checked_sub(2).map(|k| order[k]) {
                Some(k) if firm(k) => {
                    let apart = recording.read(k)?.id.abs_diff(from.id).max(1);
                    if apart <= 3 { poses[k].unwrap().inverse().after(&pose).times(1.0 / f64::from(apart)) } else { Pose::default() }
                }
                _ => Pose::default(),
            };
            scan.aim(from.lens, &from.camera);
            let surface = scan.surface(&from.depth, from.size, from.lens, cores())?;
            scan.go_on_from(from.id, &surface, from.color.as_deref(), &from.stickers, pose, motion)?;
            let mut missed = 0;
            while at < end {
                if done % 8 == 0 && !progress("Following lost frames", (done as f64 / (2 * lost.max(1)) as f64).min(1.0)) {
                    return Err(STOPPED.into());
                }
                done += 1;
                if missed < MISSED {
                    let frame = recording.read(order[at])?;
                    scan.aim(frame.lens, &frame.camera);
                    scan.saved = frame.stickers;
                    let known = poses[order[at]];
                    // What is a little off takes all that follow along with it.
                    let sure = |step: &Step| match known {
                        Some(known) => {
                            let (shift, turn) = known.distance(&step.pose);
                            shift <= 3.0 && turn <= 1.0
                        }
                        None => step.fit.is_some_and(|f| f.agree > 0.95 || f.hold > 0.04 || f.whole.is_some_and(|a| a > 0.7)),
                    };
                    let step = scan.add_if(number(frame.id), &frame.depth, frame.color.as_deref(), &sure)?;
                    if step.problem.is_none() {
                        missed = 0;
                        poses[order[at]] = known.or(Some(step.pose));
                    } else if step.problem == Some(UNSURE) {
                        (poses[order[at]], missed) = (None, MISSED);
                    } else {
                        missed += 1;
                    }
                }
                at += 1;
            }
            scan.look_away();
        }
    }
    Ok(())
}

/// Frames in a row that may find no place before a gap is left alone from that side.
const MISSED: usize = 10;

/// Whether a scan may reach further out than a grid with that spacing, as it was built coarser before
/// and not only because there was no room for just that spacing.
fn may_reach_further(notes: &Notes, spacing: f64) -> bool {
    notes.further || notes.spacing.is_some_and(|held| held > spacing) && notes.wanted.is_none_or(|w| w > spacing)
}

/// Set to anything, `refine` also follows lost frames over ground that is not in the model yet.
const FOLLOW: &str = "EINSTAR_FOLLOW_GAPS";

/// Refines a whole scan: better places for all frames, lost ones included where possible,
/// and a new model with the given spacing.
pub fn refine(scan: &mut Scan, recording: &Recording, notes: &mut Notes, spacing: f64, progress: Progress) -> Result<Report, String> {
    let mut poses = recording.poses(notes);
    let (before, after) = settle(scan, recording, &mut poses, f64::INFINITY, progress)?;
    let further = may_reach_further(notes, spacing);
    // Counts only if there is no room for that spacing.
    (notes.wanted, notes.further) = (None, further);
    build(scan, recording, poses, notes, spacing, None, progress)?;
    let mut poses = notes.poses.clone();
    let mut found = find_lost(scan, recording, &mut poses, notes, progress)?;
    let built = scan.frames;
    if std::env::var_os(FOLLOW).is_some() && scan.frames >= EARLY {
        follow_gaps(scan, recording, &mut poses, notes, progress)?;
        found = poses.iter().zip(&notes.poses).filter(|(now, before)| now.is_some() && before.is_none()).count();
    }
    if found > 0 || scan.frames > built {
        settle(scan, recording, &mut poses, 4.0, progress)?;
        notes.further = further;
        build(scan, recording, poses, notes, spacing, None, progress)?;
    }
    Ok(Report { frames: notes.poses.iter().flatten().count(), found, before, after })
}

/// Offline: refines a saved scan and writes its model as `model.ply` next to the frames.
pub fn run(dir: &Path, spacing: Option<f64>, points: bool, asc: bool) -> Result<Value, String> {
    let recording = Recording::open(dir)?;
    // Keeps other programs, such as the live view, from changing the scan meanwhile.
    let _held = Recorder::resume(&recording)?;
    let mut notes = Notes::load(dir)?;
    // Without a choice, what reaches further than the finer grid must not get lost.
    let held = notes.spacing.filter(|held| spacing.is_none() && notes.further && *held > notes.detail());
    let spacing = spacing.unwrap_or(notes.detail());
    let card = Card::open().map_err(|e| format!("refining needs a graphics card: {e}"))?;
    let mut scan = Scan::new(&card, spacing)?;
    scan.range = notes.range.unwrap_or(scan.range);
    scan.markers = notes.markers.clone().unwrap_or_else(Ticked::all);
    let started = Instant::now();
    let mut last = "";
    let mut progress = |what, _: f64| {
        if what != last {
            eprintln!("{:6.1} s  {what}", started.elapsed().as_secs_f64());
            last = what;
        }
        true
    };
    let report = refine(&mut scan, &recording, &mut notes, spacing, &mut progress)?;
    if let Some(held) = held.filter(|_| scan.outside()) {
        rebuild(&mut scan, &recording, &mut notes, held, &mut progress)?;
    }
    let finish = Finish { points, ..Finish::from_json(&notes.finish) };
    let corners = scan.corners()?;
    if let Some(better) = scan.upright(&corners, finish.stays()) {
        (scan.level, scan.table) = better;
        notes.level = Some(better);
    }
    notes.save(dir)?;
    // It may have had to be coarser.
    let spacing = scan.spacing();
    let mesh = finish.build(corners, spacing, &scan.level, scan.table);
    let stands = finish.placing.now().after(&scan.level);
    let file = dir.join("model.ply");
    std::fs::write(&file, mesh.ply(spacing, &stands)).map_err(|e| format!("{}: {e}", file.display()))?;
    if asc {
        let file = dir.join("model.asc");
        std::fs::write(&file, mesh.asc(spacing, &stands)).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(json!({
        "frames": recording.len(), "used": report.frames, "found_again": report.found,
        "apart_mm": { "before": between(report.before), "after": between(report.after) },
        "together": { "before": report.before.1, "after": report.after.1 },
        "seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0, "full": scan.full(),
        "spacing_mm": spacing, "corners": mesh.corners.len(), "triangles": mesh.triangles.len(), "file": file,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::rotation;
    use crate::frames::Frame;
    use crate::mesh::Mesh;
    use crate::scan::tests::{photograph, place, scene, start, with_someone_behind, LENS};

    /// Someone stands behind the thing at first and then goes away, and what is there is a wall.
    #[test]
    fn who_went_away_does_not_stay_in_the_model() {
        let Some(mut scan) = start() else { return };
        let scans = std::env::temp_dir().join(format!("einstar-gone-{}", std::process::id()));
        let recorder = Recorder::create(&scans).unwrap();
        let camera = crate::calibration::Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let w = crate::depth::Live::SIZE.0;
        let mut live = start().unwrap();
        let lumpy = |p: Vec3| 15.0 * (p[0] / 25.0).sin() * (p[1] / 25.0).sin() * (p[2] / 25.0).cos();
        // To and fro, so that all of it is seen again later.
        let truth: Vec<Pose> = (0..40).map(|i| place(f64::from((i % 12i32 - 6).abs()) * 0.5)).collect();
        let mut first = Pose::default();
        for (i, at) in truth.iter().enumerate() {
            let far = if i < 6 { 400.0 } else { 520.0 };
            let mut depth = photograph(at, true, i as u32);
            let behind = crate::scan::tests::look(at, 330.0, 100 + i as u32, |p| 0.6 * (far - dot(p, p).sqrt() + lumpy(p)));
            for (k, z) in depth.iter_mut().enumerate().filter(|(k, _)| k % w > w * 11 / 20) {
                *z = if k % w > w * 11 / 20 + 16 { behind[k] } else { 0 };
            }
            let step = live.add(i as u32, &depth, None).unwrap();
            if i == 0 {
                first = step.pose.after(&at.inverse());
            }
            recorder.keep(Frame { id: i as u32, run: 0, pose: Some(first.after(at)), lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth, color: None, stickers: Vec::new() }).unwrap();
        }
        let dir = recorder.dir.clone();
        drop(recorder);
        let recording = Recording::open(&dir).unwrap();
        let mut notes = Notes::default();
        rebuild(&mut scan, &recording, &mut notes, 1.0, &mut |_, _| true).unwrap();
        drop(recording);
        std::fs::remove_dir_all(&scans).unwrap();
        let back = first.inverse();
        let left = |scan: &mut Scan| {
            let points: Vec<Vec3> = Mesh::new(scan.corners().unwrap(), 1.0).positions(1.0).into_iter().map(|p| back.apply(p)).collect();
            let far = |p: &Vec3| dot(*p, *p).sqrt() - lumpy(*p);
            // The table reaches out there, too.
            let all: Vec<&Vec3> = points.iter().filter(|p| p[1] < -15.0).collect();
            (all.iter().filter(|p| (far(p) - 400.0).abs() < 10.0).count(), all.iter().filter(|p| (far(p) - 520.0).abs() < 10.0).count())
        };
        let (rebuilt, scanned) = (left(&mut scan), left(&mut live));
        println!("points of who went away and of the wall: {rebuilt:?} rebuilt, {scanned:?} while scanning");
        assert!(rebuilt.0 < 2000 && scanned.0 < 2000, "{rebuilt:?} {scanned:?}");
    }

    #[test]
    fn only_a_scan_that_went_on_further_out_when_coarser_stays_so() {
        let Some(mut scan) = start() else { return };
        let scans = std::env::temp_dir().join(format!("einstar-restore-{}", std::process::id()));
        let camera = crate::calibration::Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        // Small enough for the first part of the grid, or what other programs leave would decide.
        for (far, further, spacing) in [(0.0, true, 0.5), (3400.0, true, 1.0), (3400.0, false, 0.5)] {
            let recorder = Recorder::create(&scans).unwrap();
            for i in 0..4 {
                let pose = Pose { t: [if i < 2 { 0.0 } else { far }, 0.0, 0.0], ..Pose::default() }.after(&place(0.0));
                recorder.keep(Frame { id: i, run: 0, pose: Some(pose), lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth: photograph(&place(0.0), true, i), color: None, stickers: Vec::new() }).unwrap();
            }
            let dir = recorder.dir.clone();
            drop(recorder);
            let recording = Recording::open(&dir).unwrap();
            let mut notes = Notes { spacing: Some(1.0), wanted: Some(0.5), further, ..Notes::default() };
            restore(&mut scan, &recording, &mut notes, &mut |_, _| true).unwrap();
            // One that did not go on was like this when it was made, too.
            let outside = far > 0.0 && !further;
            assert_eq!((scan.spacing(), notes.spacing, notes.wanted, notes.further, scan.frames, scan.outside()), (spacing, Some(spacing), None, false, 4, outside));
            assert_eq!(scan.less_than(0.5).is_some_and(|m| m.contains("0.5 mm") && m.contains("reach as far")), spacing > 0.5);
        }
        let _ = std::fs::remove_dir_all(&scans);
    }

    #[test]
    fn finer_than_before_may_not_reach_as_far() {
        let reach = |held, wanted, further, spacing| may_reach_further(&Notes { spacing: Some(held), wanted, further, ..Notes::default() }, spacing);
        // Made with 0.5 mm, now finer: its far parts may not fit.
        assert!(reach(0.5, None, false, 0.25) && reach(1.0, Some(0.5), false, 0.25));
        // Held coarser only for want of room, or not finer at all.
        assert!(!reach(1.0, Some(0.5), false, 0.5) && !reach(0.5, None, false, 0.5) && !reach(0.5, None, false, 1.0));
        assert!(reach(1.0, Some(0.5), true, 0.5) && !may_reach_further(&Notes::default(), 0.5));
    }

    #[test]
    fn refining_without_a_choice_keeps_what_reaches_far() {
        let scans = std::env::temp_dir().join(format!("einstar-far-{}", std::process::id()));
        let camera = crate::calibration::Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let recorder = Recorder::create(&scans).unwrap();
        for i in 0..8 {
            let at = place(f64::from(i % 4) * 2.0);
            let pose = Pose { t: [if i < 4 { 0.0 } else { 3400.0 }, 0.0, 0.0], ..Pose::default() }.after(&at);
            recorder.keep(Frame { id: i, run: 0, pose: Some(pose), lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth: photograph(&at, true, i), color: None, stickers: Vec::new() }).unwrap();
        }
        let dir = recorder.dir.clone();
        drop(recorder);
        for (chosen, further, spacing) in [(None, true, 1.0), (Some(0.5), true, 0.5), (None, false, 0.5)] {
            Notes { spacing: Some(1.0), wanted: Some(0.5), further, ..Notes::default() }.save(&dir).unwrap();
            let report = run(&dir, chosen, false, false).unwrap();
            let notes = Notes::load(&dir).unwrap();
            assert_eq!((report["spacing_mm"].as_f64(), notes.spacing, notes.wanted), (Some(spacing), Some(spacing), None), "{chosen:?} {further}");
        }
    }

    #[test]
    fn a_table_that_is_left_out_takes_no_memory() {
        let Some(mut scan) = start() else { return };
        let scans = std::env::temp_dir().join(format!("einstar-above-{}", std::process::id()));
        let recorder = Recorder::create(&scans).unwrap();
        let camera = crate::calibration::Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        for i in 0..24 {
            let at = place(f64::from(i) * 15.0);
            recorder.keep(Frame { id: i, run: 0, pose: Some(at), lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth: photograph(&at, true, i), color: None, stickers: Vec::new() }).unwrap();
        }
        let dir = recorder.dir.clone();
        drop(recorder);
        let recording = Recording::open(&dir).unwrap();
        // In the simulation y points down and the table is at 0.
        let level = Pose { r: [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]], t: [0.0; 3] };
        let finish = crate::finish::Finish { no_table: true, ..Default::default() };
        let low = finish.floor(0.5, true).map(|f| f / 2.0);
        let mut made = [None, low].map(|low| {
            let mut notes = Notes { level: Some((level.clone(), true)), ..Notes::default() };
            rebuild_above(&mut scan, &recording, &mut notes, 0.5, low, &mut |_, _| true).unwrap();
            let corners = scan.corners().unwrap();
            let stays: std::collections::HashSet<_> = {
                let keeps = finish.keeps(0.5, &scan.level, true).unwrap();
                corners.iter().filter(|c| keeps(c)).map(crate::volume::steps).collect()
            };
            let off = corners.iter().filter(|c| stays.contains(&crate::volume::steps(c))).map(|c| {
                let p = scan.level.apply(crate::mesh::position(c, 0.5));
                scene([p[0], -p[2], p[1]], true).abs()
            }).fold(0.0, f64::max);
            (scan.bricks(), stays, off)
        });
        let (all, above) = (std::mem::take(&mut made[0]), std::mem::take(&mut made[1]));
        let other = all.1.symmetric_difference(&above.1).count();
        println!("{} bricks with the table, {} without; of {} corners {other} differ; off by at most {:.2} and {:.2} mm", all.0, above.0, all.1.len(), all.2, above.2);
        assert!(above.0 * 2 < all.0 && all.1.len() > 10_000 && other * 200 < all.1.len() && above.2 < all.2 + 0.1);
        // The next one has it again.
        rebuild(&mut scan, &recording, &mut Notes::default(), 0.5, &mut |_, _| true).unwrap();
        assert_eq!(scan.bricks(), all.0);
        std::fs::remove_dir_all(&scans).unwrap();
    }

    /// A gap so wide that the model shows nothing of what was seen in its middle.
    #[test]
    fn follows_lost_frames_over_new_ground() {
        let Some(mut scan) = start() else { return };
        let scans = std::env::temp_dir().join(format!("einstar-gaps-{}", std::process::id()));
        let recorder = Recorder::create(&scans).unwrap();
        let camera = crate::calibration::Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let truth: Vec<Pose> = (0..64).map(|i| place(f64::from(i) * 2.0)).collect();
        for (i, at) in truth.iter().enumerate() {
            let pose = (!(12..52).contains(&i)).then_some(*at);
            let depth = photograph(at, true, i as u32);
            recorder.keep(Frame { id: i as u32, run: 0, pose, lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth, color: None, stickers: Vec::new() }).unwrap();
        }
        let dir = recorder.dir.clone();
        drop(recorder);
        let recording = Recording::open(&dir).unwrap();
        let mut notes = Notes::default();
        let poses = recording.poses(&notes);
        build(&mut scan, &recording, poses, &mut notes, 1.0, None, &mut |_, _| true).unwrap();
        let mut poses = notes.poses.clone();
        let first = poses[0].unwrap().after(&truth[0].inverse());
        // As if found in the wrong place.
        poses[40] = Some(first.after(&truth[40]).after(&Pose { t: [20.0, 0.0, 0.0], ..Pose::default() }));
        follow_gaps(&mut scan, &recording, &mut poses, &notes, &mut |_, _| true).unwrap();
        let off: Vec<(usize, f64, f64)> = (12..52).filter_map(|i| poses[i].map(|p| { let (mm, deg) = first.after(&truth[i]).distance(&p); (i, mm, deg) })).collect();
        println!("{} of 40 found, off by at most {:.2} mm", off.len(), off.iter().map(|o| o.1).fold(0.0, f64::max));
        assert!(off.len() >= 38 && off.iter().all(|o| o.1 < 1.5 && o.2 < 0.4), "{off:.2?}");
        std::fs::remove_dir_all(&scans).unwrap();
    }

    /// Nothing but stickers on a bare table tells where its frames were taken, and no colour picture
    /// shows them.
    #[test]
    fn follows_lost_frames_by_saved_stickers() {
        let Some(mut scan) = start() else { return };
        let scans = std::env::temp_dir().join(format!("einstar-saved-{}", std::process::id()));
        let recorder = Recorder::create(&scans).unwrap();
        let camera = crate::calibration::Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let truth: Vec<Pose> = (0..40).map(|i| place(f64::from(i) * 2.0)).collect();
        for (i, at) in truth.iter().enumerate() {
            let pose = (!(10..30).contains(&i)).then_some(*at);
            let depth = photograph(at, false, i as u32);
            let surface = scan.surface(&depth, crate::depth::Live::SIZE, LENS, cores()).unwrap();
            let picture = crate::scan::tests::picture_of(at, &crate::scan::tests::STICKERS);
            let stickers = crate::stickers::find(&picture, crate::scan::PICTURE, &half_size(&camera), &surface, &scan.markers);
            assert!(stickers.len() >= 3, "{} stickers seen from place {i}", stickers.len());
            recorder.keep(Frame { id: i as u32, run: 0, pose, lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth, color: None, stickers }).unwrap();
        }
        let dir = recorder.dir.clone();
        drop(recorder);
        let recording = Recording::open(&dir).unwrap();
        let mut notes = Notes::default();
        let poses = recording.poses(&notes);
        build(&mut scan, &recording, poses, &mut notes, 1.0, None, &mut |_, _| true).unwrap();
        let mut poses = notes.poses.clone();
        let first = poses[0].unwrap().after(&truth[0].inverse());
        // What is not sure enough leaves nothing behind, no stickers either.
        let (before, lost) = (recording.read(9).unwrap(), recording.read(10).unwrap());
        let surface = scan.surface(&before.depth, before.size, before.lens, cores()).unwrap();
        scan.go_on_from(before.id, &surface, None, &before.stickers, poses[9].unwrap(), Pose::default()).unwrap();
        let held = (scan.frames, scan.board.count());
        scan.saved = lost.stickers;
        assert_eq!(scan.add_if(lost.id, &lost.depth, None, &|_| false).unwrap().problem, Some(UNSURE));
        assert_eq!((scan.frames, scan.board.count()), held);
        scan.look_away();
        follow_gaps(&mut scan, &recording, &mut poses, &notes, &mut |_, _| true).unwrap();
        let off: Vec<(usize, f64, f64)> = (10..30).filter_map(|i| poses[i].map(|p| { let (mm, deg) = first.after(&truth[i]).distance(&p); (i, mm, deg) })).collect();
        println!("{} of 20 found, off by at most {:.2} mm", off.len(), off.iter().map(|o| o.1).fold(0.0, f64::max));
        assert!(off.len() >= 18 && off.iter().all(|o| o.1 < 1.5 && o.2 < 0.4), "{off:.2?}");
        std::fs::remove_dir_all(&scans).unwrap();
    }

    /// Once around the simulated table, with places that drift away as they do in a long
    /// scan, and a stretch in the middle where the way was lost.
    #[test]
    fn undoes_drift_and_finds_lost_frames() {
        let Some(mut scan) = start() else { return };
        let scans = std::env::temp_dir().join(format!("einstar-refine-{}", std::process::id()));
        let recorder = Recorder::create(&scans).unwrap();
        let camera = crate::calibration::Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let n = 90;
        let truth: Vec<Pose> = (0..n).map(|i| place(f64::from(i) * 4.0)).collect();
        let drifted = |i: usize| {
            let share = i as f64 / f64::from(n);
            Pose { r: rotation([0.012 * share, -0.01 * share, 0.02 * share]), t: [5.0 * share, -3.0 * share, 4.0 * share] }.after(&truth[i])
        };
        for i in 0..n as usize {
            let pose = (!(40..46).contains(&i)).then(|| drifted(i));
            let depth = photograph(&truth[i], true, i as u32);
            recorder.keep(Frame { id: i as u32, run: 0, pose, lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth, color: None, stickers: Vec::new() }).unwrap();
        }
        let dir = recorder.dir.clone();
        drop(recorder);
        let recording = Recording::open(&dir).unwrap();
        let mut notes = Notes::default();
        let report = refine(&mut scan, &recording, &mut notes, 1.0, &mut |_, _| true).unwrap();
        println!("{report:?}");
        assert_eq!((report.frames, report.found), (n as usize, 6));

        // Against the first frame, whose place is what everything else is relative to.
        let first = notes.poses[0].unwrap().after(&truth[0].inverse());
        let off = |poses: &[Option<Pose>], first: &Pose| {
            poses.iter().zip(&truth).filter_map(|(p, t)| Some(first.after(t).distance(&(*p)?))).fold((0.0f64, 0.0f64), |m, d| (m.0.max(d.0), m.1.max(d.1)))
        };
        let (before, after) = (off(&recording.poses(&Notes::default()), &Pose::default()), off(&notes.poses, &first));
        println!("places off by at most {before:.2?} (mm, deg) before, {after:.3?} after");
        assert!(before.0 > 5.0 && after.0 < 0.6 && after.1 < 0.15);
        let back = first.inverse();
        let mut errors: Vec<f64> = scan.corners().unwrap().iter().map(|c| scene(back.apply(crate::mesh::position(c, 1.0)), true).abs()).collect();
        errors.sort_by(f64::total_cmp);
        println!("surface off by {:.3} mm (median), {:.3} mm (95%)", errors[errors.len() / 2], errors[errors.len() * 95 / 100]);
        assert!(errors[errors.len() * 95 / 100] < 0.5);

        // With finer detail the same scan lies in another part of the grid.
        rebuild(&mut scan, &recording, &mut notes, 0.5, &mut |_, _| true).unwrap();
        let level = |c| scan.level.after(&notes.poses[0].unwrap().after(&truth[0].inverse())).apply(c)[2];
        assert!(level([-90.0, 0.0, 0.0]).abs() < 0.4 && (level([-30.0, -50.0, 0.0]) - 50.0).abs() < 0.4);
        // Stopping leaves what was known as it was.
        let kept = notes.clone();
        assert_eq!(refine(&mut scan, &recording, &mut notes, 1.0, &mut |_, _| false).unwrap_err(), STOPPED);
        assert!(notes.spacing == kept.spacing && notes.poses[5].unwrap().t == kept.poses[5].unwrap().t);
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn someone_moving_behind_the_object_does_not_bend_the_scan() {
        let Some(mut scan) = start() else { return };
        let scans = std::env::temp_dir().join(format!("einstar-behind-{}", std::process::id()));
        let recorder = Recorder::create(&scans).unwrap();
        let camera = crate::calibration::Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let truth: Vec<Pose> = (0..40).map(|i| place(f64::from(i) * 1.5)).collect();
        for (i, at) in truth.iter().enumerate() {
            let share = i as f64 / 40.0;
            let drifted = Pose { r: rotation([0.006 * share, -0.005 * share, 0.01 * share]), t: [2.5 * share, -1.5 * share, 2.0 * share] }.after(at);
            let depth = with_someone_behind(at, i as u32);
            recorder.keep(Frame { id: i as u32, run: 0, pose: Some(drifted), lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth, color: None, stickers: Vec::new() }).unwrap();
        }
        let dir = recorder.dir.clone();
        drop(recorder);
        let recording = Recording::open(&dir).unwrap();
        let mut notes = Notes::default();
        refine(&mut scan, &recording, &mut notes, 1.0, &mut |_, _| true).unwrap();
        let first = notes.poses[0].unwrap().after(&truth[0].inverse());
        let off = notes.poses.iter().zip(&truth).map(|(p, t)| p.map_or(99.0, |p| first.after(t).distance(&p).0)).fold(0.0f64, f64::max);
        drop(recording);
        std::fs::remove_dir_all(&scans).unwrap();
        println!("places off by at most {off:.2} mm");
        assert!(off < 0.5, "{off} mm off");
        // The model shows where they stood when it began, as it has to, and no more of them.
        let (mut live, mut live_first) = (start().unwrap(), Pose::default());
        for (i, at) in truth.iter().enumerate() {
            let step = live.add(i as u32, &with_someone_behind(at, i as u32), None).unwrap();
            if i == 0 {
                live_first = step.pose;
            }
        }
        let extra = |scan: &mut Scan, from: &Pose| {
            let back = from.after(&truth[0].inverse()).inverse();
            let points: Vec<Vec3> = Mesh::new(scan.corners().unwrap(), 1.0).positions(1.0).into_iter().map(|p| back.apply(p)).collect();
            points.iter().filter(|p| scene(**p, true) > 15.0).count()
        };
        let (rebuilt, scanned) = (extra(&mut scan, &notes.poses[0].unwrap()), extra(&mut live, &live_first));
        println!("points of someone behind: {rebuilt} rebuilt, {scanned} while scanning");
        assert!(rebuilt < scanned * 5 / 4, "{rebuilt} against {scanned}");
    }

    /// Frames of a bare table that slid along it, which only its stickers can tell.
    #[test]
    fn stickers_straighten_a_bare_table() {
        for seed in [0, 100, 200] {
            let Some(mut scan) = start() else { return };
            let scans = std::env::temp_dir().join(format!("einstar-stickers-{}-{seed}", std::process::id()));
            let recorder = Recorder::create(&scans).unwrap();
            let camera = crate::calibration::Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
            let truth: Vec<Pose> = (0..16).map(|i| place(f64::from(i) * 3.0)).collect();
            for (i, at) in truth.iter().enumerate() {
                let share = i as f64 / 16.0;
                let pose = Pose { r: Pose::default().r, t: [3.0 * share, 0.0, -3.0 * share] }.after(at);
                let color = Some(crate::scan::tests::picture_of(at, &crate::scan::tests::STICKERS));
                recorder.keep(Frame { id: i as u32, run: 0, pose: Some(pose), lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth: photograph(at, false, seed + i as u32), color, stickers: Vec::new() }).unwrap();
            }
            let dir = recorder.dir.clone();
            drop(recorder);
            let recording = Recording::open(&dir).unwrap();
            let mut notes = Notes::default();
            refine(&mut scan, &recording, &mut notes, 1.0, &mut |_, _| true).unwrap();
            let first = notes.poses[0].unwrap().after(&truth[0].inverse());
            let off = notes.poses.iter().zip(&truth).map(|(p, t)| first.after(t).distance(&p.unwrap()).0).fold(0.0f64, f64::max);
            drop(recording);
            std::fs::remove_dir_all(&scans).unwrap();
            assert!(off < 0.4, "{off} mm off");
        }
    }
}
