//! A rough place of the scanner from outside: a phone or a tracker that is fixed to the scanner
//! and says where it is, many times a second. It may drift and it may be wrong. So it only ever
//! tells where to look: every place is still decided by what the scanner sees, and without it
//! everything goes as before.
//!
//! What it sends, one JSON object per UDP datagram (or a list of them):
//!
//! ```json
//! {"t": 12.345, "p": [0.1, 1.2, -0.3], "q": [0, 0, 0, 1], "c": 1, "n": 0}
//! ```
//!
//! `t` seconds on the sender's own clock, `p` metres, `q` the rotation as x, y, z, w, both from the
//! device to a space that stands still (right-handed, any axes). `c` from 0 (no idea) to 1, 1 unless
//! given. `n` another number whenever places from before do not go with the new ones any more.

use std::collections::VecDeque;

use serde_json::{json, Value};

use crate::calibration::{matmul, mul, transpose, Vec3};
use crate::depth::rotation;
use crate::frames::numbers;
use crate::planes::cross;
use crate::track::{dot, solve, Pose};

type Six = [f64; 6];

/// Places are kept for so many seconds: depth comes a little later than the place.
const KEPT: f64 = 20.0;
/// However fast they come, no more are kept.
const MOST: usize = 20_000;
/// Between two places further apart in time than this, nobody knows.
const GAP: f64 = 0.25;
/// The newest place still tells where to look for so many seconds: places may come later than the
/// frame. By then a scanner in the hand has moved by so much, in mm and degrees per second.
const AHEAD: f64 = 0.25;
const PACE: [f64; 2] = [300.0, 40.0];
/// Nobody moves a scanner faster than this, in mm per second. A device that does has found itself
/// anew in another place.
const FASTEST: f64 = 6000.0;
/// How far off a place may be: at once in mm, per mm of way, and in degrees at once and per second.
const OFF: f64 = 5.0;
const PER_WAY: f64 = 0.05;
const TURN: f64 = 1.0;
const PER_SECOND: f64 = 0.02;
/// A guess that is no better than this does not help: nobody looks further around it.
pub const USEFUL: f64 = 60.0;

/// Where the device was, in a space of its own, in mm.
#[derive(Clone, Copy, Debug)]
pub struct Fix {
    /// Seconds.
    pub t: f64,
    pub pose: Pose,
    /// 0 to 1.
    pub sure: f64,
    /// Places with different numbers do not go together.
    pub space: u32,
}

/// Where the scanner may be.
#[derive(Clone, Copy, Debug)]
pub struct Guess {
    /// Grid space from the scanner's view.
    pub pose: Pose,
    /// How far off it may be.
    pub mm: f64,
    pub deg: f64,
}

/// How the device is fixed to the scanner.
#[derive(Clone, Copy, Debug)]
pub struct Mount {
    /// The device's space from the scanner's view.
    pub pose: Pose,
    /// The device's places come so many seconds later than the scanner's images of the same moment.
    pub late: f64,
    /// Millimetres for each of the device's own: a phone may be a few percent off.
    pub scale: f64,
}

impl Mount {
    pub fn json(&self) -> Value {
        json!({ "place": crate::frames::pose_json(&self.pose), "late_s": self.late, "scale": self.scale })
    }

    pub fn from_json(v: &Value) -> Option<Mount> {
        let near = |v: f64, most: f64| v.is_finite() && v.abs() <= most;
        let m = Mount { pose: crate::frames::pose_from(&v["place"])?.cleaned(), late: v["late_s"].as_f64()?, scale: v["scale"].as_f64()? };
        (near(m.late, 1.0) && near(m.scale - 1.0, 0.2) && m.pose.t.iter().all(|t| near(*t, 2000.0))).then_some(m)
    }
}

/// One rotation from x, y, z, w.
fn turned(q: [f64; 4]) -> Option<[[f64; 3]; 3]> {
    let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !(0.5..2.0).contains(&n) {
        return None;
    }
    let [x, y, z, w] = q.map(|v| v / n);
    Some([
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ])
}

/// What a device sent: one place or a list of them. Nothing of it is believed without looking.
pub fn read(text: &[u8]) -> Result<Vec<Fix>, String> {
    let v: Value = serde_json::from_slice(text).map_err(|e| format!("this is not JSON: {e}"))?;
    let all = match &v {
        Value::Array(all) => all.iter().collect(),
        one => vec![one],
    };
    all.into_iter().map(read_one).collect()
}

pub fn read_one(v: &Value) -> Result<Fix, String> {
    let t = v["t"].as_f64().filter(|t| t.abs() < 1e12).ok_or("t, the time in seconds, is missing")?;
    let p: Vec3 = numbers(&v["p"]).filter(|p: &Vec3| p.iter().all(|v| v.abs() < 10_000.0)).ok_or("p has to be three numbers in metres")?;
    let r = numbers(&v["q"]).and_then(turned).ok_or("q has to be a rotation as x, y, z, w")?;
    let sure = v["c"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0);
    Ok(Fix { t, pose: Pose { r, t: p.map(|v| v * 1000.0) }, sure, space: v["n"].as_u64().unwrap_or(0) as u32 })
}

/// The way from `a` to `b`, `k` of it: 0 is `a`, 1 is `b`.
fn between(a: &Pose, b: &Pose, k: f64) -> Pose {
    let turn = Pose { r: matmul(&transpose(&a.r), &b.r), t: [0.0; 3] }.times(k);
    Pose { r: matmul(&a.r, &turn.r), t: std::array::from_fn(|i| a.t[i] + k * (b.t[i] - a.t[i])) }
}

/// Places in the order of their time.
#[derive(Clone, Default)]
pub struct Way {
    fixes: VecDeque<Fix>,
    /// Counts the times the device itself jumped.
    jumps: u32,
    /// The number the device gave last.
    told: u32,
}

impl Way {
    pub fn push(&mut self, fix: Fix) {
        let Some(last) = self.fixes.back().copied() else {
            // While it has no idea, neither its place nor its number means anything.
            if fix.sure > 0.0 {
                // It had no idea for so long that none of its places is left, but the last frame
                // that was placed may still be held to one of them.
                self.jumps += u32::from(fix.space != self.told);
                self.told = fix.space;
                self.fixes.push_back(Fix { space: self.jumps, ..fix });
            }
            return;
        };
        // Older ones come late or twice. Much older: the device started again.
        if fix.t <= last.t {
            if last.t - fix.t < 5.0 {
                return;
            }
            self.fixes.clear();
            self.jumps += 1;
        } else if fix.sure > 0.0 {
            let (mm, _) = fix.pose.distance(&last.pose);
            if fix.space != self.told || mm > 30.0 + FASTEST * (fix.t - last.t) {
                self.jumps += 1;
            }
        }
        // While it has no idea, its place means nothing, nor does the number it gives: a new space is
        // noticed with the first place it is sure of.
        if fix.sure > 0.0 {
            self.told = fix.space;
            self.fixes.push_back(Fix { space: self.jumps, ..fix });
        }
        while self.fixes.len() > MOST || self.fixes.front().is_some_and(|f| fix.t - f.t > KEPT) {
            self.fixes.pop_front();
        }
    }

    /// Takes one as it is, whatever came before: a whole recording at once.
    pub fn keep(&mut self, fix: Fix) {
        self.fixes.push_back(fix);
    }

    pub fn last(&self) -> Option<&Fix> {
        self.fixes.back()
    }

    /// Places per second lately.
    pub fn rate(&self) -> f64 {
        let Some(last) = self.fixes.back() else { return 0.0 };
        self.fixes.iter().rev().take_while(|f| last.t - f.t < 2.0).count() as f64 / 2.0
    }

    /// Where the device was at that time. None while its places from after that are still missing.
    pub fn at(&self, t: f64) -> Option<Fix> {
        let after = self.fixes.partition_point(|f| f.t < t);
        let b = self.fixes.get(after)?;
        let Some(a) = after.checked_sub(1).map(|i| &self.fixes[i]) else { return (b.t == t).then_some(*b) };
        if a.space != b.space || b.t - a.t > GAP {
            return None;
        }
        Some(Fix { t, pose: between(&a.pose, &b.pose, (t - a.t) / (b.t - a.t)), sure: a.sure.min(b.sure), space: a.space })
    }
}

/// Tells our clock from the sender's. The quickest of the last messages took hardly any time; the
/// others were held up on the way. What even the quickest took is part of `Mount::late`.
#[derive(Clone, Default)]
pub struct Clock {
    quickest: VecDeque<(f64, f64)>,
}

impl Clock {
    /// The sender's time `t` in ours, for what arrived at `now`.
    pub fn ours(&mut self, t: f64, now: f64) -> f64 {
        let late = now - t;
        // The sender started again, or its clock was set.
        if self.quickest.back().is_some_and(|q| (q.1 - late).abs() > 5.0) {
            self.quickest.clear();
        }
        while self.quickest.back().is_some_and(|q| q.1 >= late) {
            self.quickest.pop_back();
        }
        // Slower than one that came just before tells nothing, and a flood must not fill the memory.
        if self.quickest.back().is_none_or(|q| now - q.0 > 0.01) {
            self.quickest.push_back((now, late));
        }
        while self.quickest.front().is_some_and(|q| now - q.0 > 30.0) {
            self.quickest.pop_front();
        }
        t + self.quickest[0].1
    }
}

/// A frame that was placed, and where the device was then.
#[derive(Clone, Copy)]
struct Anchor {
    grid: Pose,
    device: Pose,
    space: u32,
    t: f64,
}

/// Leads on from the last frame that was placed, so that only what the device drifted since then
/// counts, and not all since it was switched on.
#[derive(Clone, Default)]
pub struct Lead {
    pub way: Way,
    pub mount: Option<Mount>,
    anchor: Option<Anchor>,
    /// Frames that were placed, until the device's place of the same time is here.
    waiting: VecDeque<(f64, Pose)>,
    /// How far the scanner went since then, and where it was last.
    gone: f64,
    last: Option<Vec3>,
}

impl Lead {
    /// Where the scanner was, in the device's space, by one of the device's places.
    fn scanner(&self, fix: Fix) -> Option<Pose> {
        let mount = self.mount?;
        Some(Pose { r: fix.pose.r, t: fix.pose.t.map(|v| v * mount.scale) }.after(&mount.pose))
    }

    /// Where the scanner may be at that time, as far as the last frame that was placed tells.
    pub fn guess(&mut self, t: f64) -> Option<Guess> {
        let late = self.mount?.late;
        // The newest counts whose place of the device is here by now; those after it still wait.
        let known = self.waiting.iter().enumerate().rev().find_map(|(i, (when, grid))| Some((i, *when, *grid, self.way.at(when + late)?)));
        if let Some((i, when, grid, fix)) = known {
            let device = self.scanner(fix)?;
            self.anchor = Some(Anchor { grid, device, space: fix.space, t: when });
            (self.gone, self.last) = (0.0, Some(device.t));
            self.waiting.drain(..=i);
        }
        let fix = self.way.at(t + late).or_else(|| self.way.last().filter(|l| (0.0..=AHEAD).contains(&(t + late - l.t))).copied())?;
        let now = self.scanner(fix)?;
        let a = self.anchor.filter(|a| a.space == fix.space)?;
        self.gone += self.last.map_or(0.0, |l| { let d: Vec3 = std::array::from_fn(|k| now.t[k] - l[k]); dot(d, d).sqrt() });
        self.last = Some(now.t);
        let old = (t + late - fix.t).max(0.0);
        let guess = Guess {
            pose: a.grid.after(&a.device.inverse().after(&now)).cleaned(),
            mm: OFF + PER_WAY * self.gone + PACE[0] * old,
            deg: TURN + PER_SECOND * (t - a.t).abs() + PACE[1] * old,
        };
        (guess.mm <= USEFUL).then_some(guess)
    }

    /// The frame taken at that time was placed there.
    pub fn placed(&mut self, t: f64, grid: &Pose) {
        self.waiting.push_back((t, *grid));
        if self.waiting.len() > 20 {
            self.waiting.pop_front();
        }
    }

    /// Another scan: its places have nothing to do with those before.
    pub fn forget(&mut self) {
        (self.anchor, self.gone, self.last) = (None, 0.0, None);
        self.waiting.clear();
    }
}

/// How well `mount` is known.
#[derive(Clone, Copy, Debug)]
pub struct Found {
    pub mount: Mount,
    /// What is typically left between the two, over about half a second.
    pub mm: f64,
    pub deg: f64,
    /// Pairs of frames that were compared.
    pub pairs: usize,
}

/// Turns of at least this many degrees tell how the device sits.
const TURNED: f64 = 8.0;
/// Times between two frames that are compared, in seconds. Longer ones would measure the drift.
const APART: [f64; 3] = [0.3, 0.7, 1.5];
const LATEST: f64 = 0.4;
/// How much it counts that the scale has to be about 1.
const LEAN: f64 = 10.0;

fn vector(p: &Pose) -> Vec3 {
    let (_, deg) = p.distance(&Pose::default());
    let r = &p.r;
    let axis = [r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]];
    let n = dot(axis, axis).sqrt();
    if n < 1e-12 { [0.0; 3] } else { axis.map(|v| v / n * deg.to_radians()) }
}

fn middle(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return f64::INFINITY;
    }
    let half = v.len() / 2;
    *v.select_nth_unstable_by(half, f64::total_cmp).1
}

/// Pairs of movements of the same time: the scanner's and the device's.
fn movements(placed: &[(f64, Pose)], way: &Way, late: f64) -> Vec<(Pose, Pose)> {
    let device: Vec<Option<Fix>> = placed.iter().map(|(t, _)| way.at(t + late)).collect();
    let mut out = Vec::new();
    for i in 0..placed.len() {
        for apart in APART {
            let j = i + placed[i..].partition_point(|(t, _)| *t < placed[i].0 + apart);
            let (Some(a), Some(b)) = (device[i], device.get(j).copied().flatten()) else { continue };
            // A gap in the frames is not that time.
            if a.space == b.space && placed[j].0 - placed[i].0 < apart + 0.3 {
                out.push((placed[i].1.inverse().after(&placed[j].1), a.pose.inverse().after(&b.pose)));
            }
        }
    }
    out
}

/// Finds how the device sits on the scanner and how late it speaks, from frames that were placed
/// while the scanner was turned about in front of something. `Err` says what was missing.
pub fn mount(placed: &[(f64, Pose)], way: &Way) -> Result<Found, String> {
    if placed.len() < 30 {
        return Err("Too few frames were placed. Scan something with a clear shape for about ten seconds, or a sheet of tags".into());
    }
    // How fast something turns is the same wherever it is fixed, so the delay comes first.
    let unlike = |late: f64| -> f64 {
        let m = movements(placed, way, late);
        if m.len() < 30 {
            return f64::INFINITY;
        }
        middle(m.iter().map(|(a, b)| { let [a, b] = [a, b].map(|p| p.distance(&Pose::default()).1); (a - b).abs() }).collect())
    };
    let steps = (LATEST / 0.02) as i32;
    let best = |from: f64, step: f64, n: i32| (-n..=n).map(|k| from + step * f64::from(k)).map(|l| (l, unlike(l))).min_by(|a, b| a.1.total_cmp(&b.1)).expect("some");
    let (late, least) = best(0.0, 0.02, steps);
    if !least.is_finite() {
        return Err("The places from outside do not cover the time of the frames".into());
    }
    let (late, _) = best(late, 0.004, 5);
    let solved = |late: f64| solve_mount(&movements(placed, way, late)).map(|(pose, scale, mm, deg, pairs)| Found { mount: Mount { pose, late, scale }, mm, deg, pairs });
    let first = solved(late)?;
    // Now that all of the movement can be compared, the delay comes out finer.
    let found = (-6..=6).filter_map(|k| solved(late + 0.003 * f64::from(k)).ok()).min_by(|a, b| (a.mm + 3.0 * a.deg).total_cmp(&(b.mm + 3.0 * b.deg))).unwrap_or(first);
    if late.abs() > LATEST - 0.02 {
        return Err("The places from outside come too late or are of another movement".into());
    }
    if found.deg > 1.5 || found.mm > 8.0 {
        return Err(format!("The two do not move together: {:.0} mm and {:.1} degrees are left. Is the device fixed firmly, and does it send a right-handed space?", found.mm, found.deg));
    }
    if (found.mount.scale - 1.0).abs() > 0.15 {
        return Err("The sizes do not go together: does the device send metres?".into());
    }
    Ok(found)
}

/// What is typically left between the two when the device sits like that: mm and degrees. None when
/// they did not move enough to tell.
pub fn left(placed: &[(f64, Pose)], way: &Way, mount: &Mount) -> Option<(f64, f64)> {
    let all = movements(placed, way, mount.late);
    let turned = all.iter().filter(|(a, _)| a.distance(&Pose::default()).1 > TURNED).count();
    if turned < 20 {
        return None;
    }
    let back = mount.pose.inverse();
    let (mm, deg) = all.iter().map(|(a, b)| {
        let b = Pose { t: b.t.map(|v| v * mount.scale), ..*b };
        back.after(&b).after(&mount.pose).distance(a)
    }).unzip();
    Some((middle(mm), middle(deg)))
}

/// The place of the device's space from the scanner's view, the scale, and what is left: with A the
/// scanner's movement, B the device's and X the place looked for, X A = B X.
fn solve_mount(all: &[(Pose, Pose)]) -> Result<(Pose, f64, f64, f64, usize), String> {
    const STILL: &str = "Turn the scanner more: to and fro, to the sides, and roll it";
    let turns: Vec<(Vec3, Vec3)> = all.iter().map(|(a, b)| (vector(a), vector(b))).filter(|(a, _)| dot(*a, *a).sqrt().to_degrees() > TURNED).collect();
    if turns.len() < 20 {
        return Err(STILL.into());
    }
    // The axes of the turns have to point in different directions, or the rest stays open.
    let mut spread = [[0.0; 3]; 3];
    for (a, _) in &turns {
        let n = dot(*a, *a);
        (0..3).for_each(|i| (0..3).for_each(|j| spread[i][j] += a[i] * a[j] / n / turns.len() as f64));
    }
    // The second largest share tells whether there is a second axis: with one only it is 0.
    let minors: f64 = (0..3).map(|i| { let (j, k) = ((i + 1) % 3, (i + 2) % 3); spread[j][j] * spread[k][k] - spread[j][k] * spread[k][j] }).sum();
    if minors < 0.05 {
        return Err(STILL.into());
    }
    let pairs_of = |weights: &[f64]| -> Option<Pose> {
        // Turns as arrows from one point: the rotation that lays one set on the other.
        let mut pose = first_turn(&turns, weights)?;
        for _ in 0..20 {
            let (mut a, mut b): ([Six; 6], Six) = ([[0.0; 6]; 6], [0.0; 6]);
            for ((from, to), w) in turns.iter().zip(weights) {
                let now = mul(&pose.r, *from);
                for k in 0..3 {
                    let mut e = [0.0; 3];
                    e[k] = 1.0;
                    let row = cross(now, e);
                    (0..3).for_each(|i| { (0..3).for_each(|j| a[i][j] += w * row[i] * row[j]); b[i] += w * row[i] * (to[k] - now[k]) });
                }
            }
            (3..6).for_each(|i| a[i][i] = 1.0);
            let step = solve(&a, &b)?;
            pose = Pose { r: matmul(&rotation([step[0], step[1], step[2]]), &pose.r), t: [0.0; 3] }.cleaned();
            if step.iter().map(|v| v * v).sum::<f64>() < 1e-18 {
                break;
            }
        }
        Some(pose)
    };
    let mut weights = vec![1.0; turns.len()];
    let mut turn = Pose::default();
    for _ in 0..8 {
        turn = pairs_of(&weights).ok_or(STILL)?;
        let off: Vec<f64> = turns.iter().map(|(a, b)| { let now = mul(&turn.r, *a); let d: Vec3 = std::array::from_fn(|k| now[k] - b[k]); dot(d, d).sqrt() }).collect();
        let usual = middle(off.clone()).max(1e-5);
        weights = off.iter().map(|o| 1.0 / (1.0 + (o / (2.0 * usual)).powi(2)).powi(2)).collect();
    }
    let off_turn = middle(all.iter().map(|(a, b)| { let [x, y] = [matmul(&turn.r, &a.r), matmul(&b.r, &turn.r)]; Pose { r: x, t: [0.0; 3] }.distance(&Pose { r: y, t: [0.0; 3] }).1 }).collect());
    // Then the place x and the scale s: (R_B - 1) x + s t_B = R_X t_A.
    let mut weights = vec![1.0; all.len()];
    let (mut place, mut scale, mut left) = ([0.0; 3], 1.0, 1.0_f64);
    for _ in 0..8 {
        let (mut m, mut v): ([Six; 6], Six) = ([[0.0; 6]; 6], [0.0; 6]);
        for ((a, b), w) in all.iter().zip(&weights) {
            let want = mul(&turn.r, a.t);
            for k in 0..3 {
                let row = [b.r[k][0] - f64::from(k == 0), b.r[k][1] - f64::from(k == 1), b.r[k][2] - f64::from(k == 2), b.t[k] / 100.0];
                (0..4).for_each(|i| { (0..4).for_each(|j| m[i][j] += w * row[i] * row[j]); v[i] += w * row[i] * want[k] });
            }
        }
        // Who only circles one point always at the same distance cannot tell a larger scale from
        // another place. A device that sends metres is close to 1, so that counts for a little:
        // nothing against movements that do tell, all where only the trembling would decide.
        let pull = LEAN * 3.0 * weights.iter().sum::<f64>() * (left.max(0.05) / 100.0).powi(2);
        m[3][3] += pull;
        v[3] += pull * 100.0;
        (4..6).for_each(|i| m[i][i] = 1.0);
        let x = solve(&m, &v).ok_or(STILL)?;
        (place, scale) = ([x[0], x[1], x[2]], x[3] / 100.0);
        let off: Vec<f64> = all.iter().map(|(a, b)| {
            let (want, now) = (mul(&turn.r, a.t), mul(&b.r, place));
            let d: Vec3 = std::array::from_fn(|k| now[k] - place[k] + scale * b.t[k] - want[k]);
            dot(d, d).sqrt()
        }).collect();
        left = middle(off.clone());
        weights = off.iter().map(|o| 1.0 / (1.0 + (o / (2.0 * left.max(0.05))).powi(2)).powi(2)).collect();
    }
    Ok((Pose { r: turn.r, t: place }, scale, left, off_turn, all.len()))
}

/// A rotation to start from: that which fits most of the turns among those that two of them give.
fn first_turn(turns: &[(Vec3, Vec3)], weights: &[f64]) -> Option<Pose> {
    let frame = |a: Vec3, b: Vec3| -> Option<[Vec3; 3]> {
        let unit = |v: Vec3| { let n = dot(v, v).sqrt(); (n > 1e-6).then(|| v.map(|k| k / n)) };
        let x = unit(a)?;
        let c = cross(x, unit(b)?);
        let z = (dot(c, c).sqrt() > 0.3).then(|| unit(c)).flatten()?;
        Some([x, cross(z, x), z])
    };
    let n = turns.len();
    let tries = (0..n * 4).filter_map(|k| {
        let (i, j) = (k * 7 % n, (k * 13 + k / n * 31 + n / 3) % n);
        let (from, to) = (frame(turns[i].0, turns[j].0)?, frame(turns[i].1, turns[j].1)?);
        // The rows are the axes, so this takes the one set to the other.
        let r = matmul(&transpose(&to), &from);
        let cost = turns.iter().zip(weights).map(|((a, b), w)| { let now = mul(&r, *a); let d: Vec3 = std::array::from_fn(|k| now[k] - b[k]); w * dot(d, d).sqrt().min(0.1) }).sum::<f64>();
        Some((cost, r))
    });
    tries.take(200).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, r)| Pose { r, t: [0.0; 3] })
}

/// A device that is not there: known places with the errors a real one makes. For trying out how
/// much one would help, on scans that were recorded without.
#[derive(Clone, Copy, Debug)]
pub struct Pretend {
    /// How far it drifts, in mm per metre of way.
    pub drift: f64,
    /// And in degrees per minute.
    pub turn: f64,
    /// Trembles by so much, in mm and degrees.
    pub shake: [f64; 2],
    pub seed: u32,
    /// Every second it is suddenly elsewhere by up to so many mm, and by a degree for each 15 of
    /// them, without saying so.
    pub jump: f64,
}

/// Even numbers from 0 to 1, always the same ones.
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// About a bell curve with a width of 1.
    fn bell(&mut self) -> f64 {
        (0..12).map(|_| self.roll()).sum::<f64>() - 6.0
    }

    fn way(&mut self) -> Vec3 {
        let v: Vec3 = std::array::from_fn(|_| self.bell());
        let n = dot(v, v).sqrt().max(1e-9);
        v.map(|k| k / n)
    }
}

/// The places in a scan's notes, by frame.
pub fn places(file: &std::path::Path) -> Result<Vec<Option<Pose>>, String> {
    let bad = |e: String| format!("{}: {e}", file.display());
    let v: Value = serde_json::from_slice(&std::fs::read(file).map_err(|e| bad(e.to_string()))?).map_err(|e| bad(e.to_string()))?;
    Ok(v["poses"].as_array().ok_or_else(|| bad("there are no places in it".into()))?.iter().map(crate::frames::pose_from).collect())
}

/// How often the device that is not there speaks.
const RATE: f64 = 60.0;

impl Pretend {
    /// What the device would have said, its clock `late` behind, fixed to the scanner as `mount`
    /// says. `known` are times and true places, the scanner's own.
    pub fn speaks(&self, known: &[(f64, Pose)], mount: &Mount) -> Vec<Fix> {
        let mut dice = Dice(u64::from(self.seed).wrapping_mul(0xA24B_AED4_963E_E407) ^ 0x1234_5678);
        let truth = Way { fixes: known.iter().map(|(t, pose)| Fix { t: *t, pose: *pose, sure: 1.0, space: 0 }).collect(), ..Way::default() };
        let (Some(first), Some(last)) = (known.first(), known.last()) else { return Vec::new() };
        let (mut off, mut turn): (Vec3, _) = ([0.0; 3], Pose::default());
        let (mut heading, mut about) = (dice.way(), dice.way());
        let mut before: Option<Pose> = None;
        let back = mount.pose.inverse();
        let mut out = Vec::new();
        for k in 0..((last.0 - first.0) * RATE) as usize {
            let t = first.0 + k as f64 / RATE;
            // Where nothing is known for a while the way between is taken as straight.
            let Some(scanner) = truth.at(t).map(|f| f.pose).or_else(|| truth.across(t)) else { continue };
            let device = scanner.after(&back);
            let mm = before.map_or(0.0, |b| device.distance(&b).0);
            before = Some(device);
            // The direction of the drift changes slowly, so it adds up over a metre or so.
            let lean = |from: Vec3, dice: &mut Dice| { let to = dice.way(); let v: Vec3 = std::array::from_fn(|k| from[k] + 0.05 * to[k]); let n = dot(v, v).sqrt(); v.map(|k| k / n) };
            (heading, about) = (lean(heading, &mut dice), lean(about, &mut dice));
            (0..3).for_each(|i| off[i] += heading[i] * mm * self.drift / 1000.0);
            turn = Pose { r: rotation(about.map(|v| v * (self.turn / 60.0 / RATE).to_radians())), t: [0.0; 3] }.after(&turn);
            if self.jump > 0.0 && k % RATE as usize == 0 {
                let by = self.jump * dice.roll();
                let (to, about) = (dice.way(), dice.way());
                (0..3).for_each(|i| off[i] += to[i] * by);
                turn = Pose { r: rotation(about.map(|v| v * (by / 15.0).to_radians())), t: [0.0; 3] }.after(&turn);
            }
            let shake = rotation(std::array::from_fn(|_| dice.bell() * self.shake[1].to_radians() / 1.7));
            let pose = Pose { r: matmul(&matmul(&turn.r, &device.r), &shake), t: std::array::from_fn(|i| (device.t[i] + off[i] + dice.bell() * self.shake[0] / 1.7) / mount.scale) }.cleaned();
            out.push(Fix { t: t + mount.late, pose, sure: 1.0, space: 0 });
        }
        out
    }
}

impl Way {
    /// Like `at`, however long the gap is.
    fn across(&self, t: f64) -> Option<Pose> {
        let after = self.fixes.partition_point(|f| f.t < t);
        let (a, b) = (self.fixes.get(after.checked_sub(1)?)?, self.fixes.get(after)?);
        Some(between(&a.pose, &b.pose, (t - a.t) / (b.t - a.t)))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A scanner that is waved about for some seconds, eleven times a second.
    pub fn waved(seconds: f64) -> Vec<(f64, Pose)> {
        (0..(seconds * 11.0) as usize).map(|i| {
            let t = i as f64 / 11.0;
            let turn = [0.5 * (1.3 * t).sin(), 0.6 * (0.9 * t + 1.0).sin(), 0.4 * (1.7 * t).sin()];
            (t, Pose { r: rotation(turn), t: [150.0 * (0.8 * t).sin(), 100.0 * (1.1 * t).cos(), 300.0 + 60.0 * (0.7 * t).sin()] })
        }).collect()
    }

    pub fn held() -> Mount {
        Mount { pose: Pose { r: rotation([0.4, -1.9, 0.7]), t: [30.0, -120.0, 55.0] }, late: 0.073, scale: 0.98 }
    }

    fn way(fixes: Vec<Fix>) -> Way {
        Way { fixes: fixes.into(), ..Way::default() }
    }

    #[test]
    fn finds_how_a_phone_sits_and_how_late_it_speaks() {
        let (truth, known) = (held(), waved(15.0));
        let phone = Pretend { drift: 20.0, turn: 0.5, shake: [1.0, 0.1], seed: 3, jump: 0.0 };
        let found = mount(&known, &way(phone.speaks(&known, &truth))).unwrap();
        let (mm, deg) = found.mount.pose.distance(&truth.pose);
        println!("{mm:.1} mm, {deg:.2} degrees, {:.1} ms, scale {:.3}: {found:?}", (found.mount.late - truth.late) * 1000.0, found.mount.scale);
        assert!(mm < 8.0 && deg < 0.5 && (found.mount.late - truth.late).abs() < 0.012 && (found.mount.scale - truth.scale).abs() < 0.03);
    }

    #[test]
    fn finds_how_it_sits_also_when_the_scanner_only_circles_one_point() {
        // Always 350 mm in front of it: a larger scale would do as well as another place.
        let known: Vec<(f64, Pose)> = waved(15.0).into_iter().map(|(t, p)| (t, Pose { t: mul(&p.r, [0.0, 0.0, -350.0]), ..p })).collect();
        for seed in 0..5 {
            let phone = Pretend { drift: 10.0, turn: 0.5, shake: [1.0, 0.1], seed, jump: 0.0 };
            let found = mount(&known, &way(phone.speaks(&known, &held()))).unwrap();
            let (mm, deg) = found.mount.pose.distance(&held().pose);
            println!("{mm:.1} mm, {deg:.2} degrees, scale {:.3}", found.mount.scale);
            assert!(mm < 45.0 && deg < 0.5 && (found.mount.scale - 1.0).abs() < 0.06, "{found:?}");
        }
    }

    #[test]
    fn says_when_the_scanner_was_not_turned_enough_or_the_space_is_mirrored() {
        let known: Vec<(f64, Pose)> = waved(15.0).into_iter().map(|(t, p)| (t, Pose { r: rotation([0.0, 0.5 * (1.3 * t).sin(), 0.0]), ..p })).collect();
        let phone = Pretend { drift: 0.0, turn: 0.0, shake: [0.5, 0.05], seed: 1, jump: 0.0 };
        assert!(mount(&known, &way(phone.speaks(&known, &held()))).unwrap_err().contains("Turn the scanner more"));
        let known = waved(15.0);
        let mut said = phone.speaks(&known, &held());
        // Left-handed: one axis the other way about.
        for f in &mut said {
            f.pose.t[2] = -f.pose.t[2];
            (0..3).for_each(|k| { f.pose.r[2][k] = -f.pose.r[2][k]; f.pose.r[k][2] = -f.pose.r[k][2] });
        }
        assert!(mount(&known, &way(said)).is_err());
    }

    #[test]
    fn leads_on_from_the_last_frame_that_was_placed() {
        let (truth, known) = (held(), waved(10.0));
        let mut lead = Lead { mount: Some(truth), ..Lead::default() };
        // Long switched on and far off by now: only what is new may count.
        for f in (Pretend { drift: 100.0, turn: 5.0, shake: [0.0, 0.0], seed: 5, jump: 0.0 }).speaks(&known, &truth) {
            lead.way.push(f);
        }
        assert!(lead.guess(known[50].0).is_none(), "nothing was placed yet");
        lead.placed(known[50].0, &known[50].1);
        let near = lead.guess(known[52].0).unwrap();
        let (mm, deg) = near.pose.distance(&known[52].1);
        assert!(mm < near.mm && deg < near.deg, "{mm} mm {deg} degrees of {near:?}");
        let later = lead.guess(known[70].0).unwrap();
        assert!(later.mm > near.mm && later.deg > near.deg);
        lead.forget();
        assert!(lead.guess(known[52].0).is_none());
    }

    #[test]
    fn leads_also_when_its_places_come_late() {
        let (truth, known) = (held(), waved(10.0));
        let mut lead = Lead { mount: Some(truth), ..Lead::default() };
        let mut said = Pretend { drift: 10.0, turn: 1.0, shake: [0.5, 0.05], seed: 4, jump: 0.0 }.speaks(&known, &truth).into_iter().peekable();
        let (mut helped, mut worst) = (0, 0.0_f64);
        for (i, (t, p)) in known.iter().enumerate() {
            // What it said of a moment is here a tenth of a second after it.
            while let Some(f) = said.next_if(|f| f.t - truth.late + 0.1 < *t) {
                lead.way.push(f);
            }
            if let Some(g) = lead.guess(*t) {
                let (mm, deg) = g.pose.distance(p);
                assert!(mm < 1.5 * g.mm && deg < 2.0 * g.deg, "frame {i}: {mm:.0} mm {deg:.1} degrees of {g:?}");
                (helped, worst) = (helped + 1, worst.max(mm));
            }
            // Lost for a second every other second.
            if i / 11 % 2 == 0 {
                lead.placed(*t, p);
            }
        }
        println!("{helped} of {}, {worst:.0} mm at worst", known.len());
        assert!(helped > known.len() * 9 / 10);
    }

    #[test]
    fn a_device_that_found_itself_anew_does_not_lead_on() {
        let (truth, known) = (held(), waved(6.0));
        let mut lead = Lead { mount: Some(truth), ..Lead::default() };
        let said = Pretend { drift: 0.0, turn: 0.0, shake: [0.0, 0.0], seed: 5, jump: 0.0 }.speaks(&known, &truth);
        for f in &said {
            let jumped = f.t > 3.0;
            lead.way.push(Fix { pose: Pose { t: std::array::from_fn(|k| f.pose.t[k] + if jumped { 400.0 } else { 0.0 }), ..f.pose }, ..*f });
        }
        lead.placed(known[20].0, &known[20].1);
        assert!(lead.guess(known[25].0).is_some());
        assert!(lead.guess(known[50].0).is_none());
        lead.placed(known[50].0, &known[50].1);
        assert!(lead.guess(known[52].0).unwrap().pose.distance(&known[52].1).0 < 1.0);
    }

    #[test]
    fn a_new_space_is_noticed_also_when_its_first_places_are_unsure() {
        let (truth, known) = (held(), waved(40.0));
        let said = Pretend { drift: 0.0, turn: 0.0, shake: [0.0, 0.0], seed: 5, jump: 0.0 }.speaks(&known, &truth);
        // Good places, then a new number with places it is not sure of, then good ones 40 cm off.
        // After 25 s without a good one none of the first are left.
        for unsure in [1.0, 25.0] {
            let mut lead = Lead { mount: Some(truth), ..Lead::default() };
            let (from, until) = (3.0, 3.0 + unsure);
            let mut said = said.iter().peekable();
            let mut hear = |lead: &mut Lead, t: f64| {
                while let Some(f) = said.next_if(|f| f.t < t) {
                    let new = f.t > from;
                    let pose = Pose { t: [f.pose.t[0] + if new { 400.0 } else { 0.0 }, f.pose.t[1], f.pose.t[2]], ..f.pose };
                    lead.way.push(Fix { pose, space: u32::from(new), sure: if new && f.t < until { 0.0 } else { 1.0 }, ..*f });
                }
            };
            hear(&mut lead, 2.9);
            lead.placed(known[20].0, &known[20].1);
            assert!(lead.guess(known[25].0).is_some());
            let back = known.iter().position(|k| k.0 > until + 1.0).unwrap();
            hear(&mut lead, known[back + 10].0);
            assert!(lead.guess(known[back].0).is_none(), "unsure for {unsure} s");
            lead.placed(known[back].0, &known[back].1);
            assert!(lead.guess(known[back + 2].0).unwrap().pose.distance(&known[back + 2].1).0 < 1.0);
        }
        // Unsure from the start: nothing is kept of it.
        let mut way = Way::default();
        way.push(Fix { t: 0.0, pose: Pose::default(), sure: 0.0, space: 0 });
        assert!(way.last().is_none());
    }

    #[test]
    fn reads_what_a_device_sends_and_refuses_what_makes_no_sense() {
        let f = read(br#"{"t": 1.5, "p": [0.1, 0, -2], "q": [0, 0.7071, 0, 0.7071], "n": 4}"#).unwrap()[0];
        assert!((f.pose.t[0] - 100.0).abs() < 1e-9 && (f.pose.t[2] + 2000.0).abs() < 1e-9 && f.sure == 1.0 && f.space == 4);
        // A quarter turn about y takes z to x.
        let x = f.pose.apply([0.0, 0.0, 1.0]);
        assert!((x[0] - 101.0).abs() < 1e-3, "{x:?}");
        assert_eq!(read(br#"[{"t":1,"p":[0,0,0],"q":[0,0,0,1]},{"t":2,"p":[0,0,0],"q":[0,0,0,1],"c":0}]"#).unwrap().len(), 2);
        for bad in [&b"hello"[..], br#"{"t":1,"p":[0,0],"q":[0,0,0,1]}"#, br#"{"t":1,"p":[0,0,0],"q":[0,0,0,0]}"#, br#"{"p":[0,0,0],"q":[0,0,0,1]}"#, br#"{"t":1,"p":[1e9,0,0],"q":[0,0,0,1]}"#, b"[1]"] {
            assert!(read(bad).is_err());
        }
    }

    #[test]
    fn the_quickest_message_sets_the_clock() {
        let mut clock = Clock::default();
        // Sent every 20 ms, 100 s ahead of us, on the way for 5 to 45 ms.
        let mut dice = Dice(7);
        let mut worst = 0.0f64;
        for i in 0..500 {
            let sent = f64::from(i) * 0.02;
            let ours = clock.ours(sent + 100.0, sent + 0.005 + 0.04 * dice.roll());
            if i > 100 {
                worst = worst.max((ours - sent - 0.005).abs());
            }
        }
        assert!(worst < 0.003, "{worst}");
        // The same message again and again, each later than the one before.
        for i in 0..10_000 {
            clock.ours(200.0, 20.0 + f64::from(i) * 1e-4);
        }
        assert!(clock.quickest.len() < 200);
    }

    #[test]
    fn nothing_is_said_about_times_without_places() {
        let mut way = Way::default();
        for (t, sure) in [(0.0, 1.0), (0.1, 1.0), (0.2, 0.0), (1.0, 1.0)] {
            way.push(Fix { t, pose: Pose::default(), sure, space: 0 });
        }
        assert!(way.at(0.05).is_some() && way.at(0.5).is_none() && way.at(1.03).is_none() && way.at(1.2).is_none() && way.at(-1.0).is_none());
    }
}
