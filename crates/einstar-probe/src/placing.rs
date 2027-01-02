//! Where a person put the scan and how they laid its axes. It is one more step on top of how the
//! program levelled the scan: cuts, the table and the places of the frames stay in the levelled
//! space, so nothing is built anew when the scan is moved.

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::{mul, Mat3, Vec3};
use crate::frames::{pose_from, pose_json};
use crate::mesh::{direction, position};
use crate::parts::Model;
use crate::planes::{cross, normalize};
use crate::stickers::Sticker;
use crate::track::{dot, Pose};
use crate::volume::Corner;

/// So many steps can be taken back.
const MOST: usize = 100;
/// What lies lower than this may still be the table, when that is not hidden.
const TABLE: f64 = 3.0;
/// What is left of a scan stands on its table when its lowest point is no higher.
const STANDS: f64 = 5.0;
/// Fewer points tell nothing.
const LEAST: usize = 100;

#[derive(Clone, Debug, PartialEq)]
struct Step {
    /// For the person, as "Centred".
    what: String,
    /// From the levelled space to the one shown from then on.
    place: Pose,
}

/// The steps taken, and how many of them hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placing {
    /// Before the first step there is.
    from: Pose,
    steps: Vec<Step>,
    holds: usize,
}

impl Placing {
    /// From the levelled space to the one that is shown, measured and saved.
    pub fn now(&self) -> Pose {
        self.holds.checked_sub(1).map_or(self.from, |n| self.steps[n].place)
    }

    /// The scan stands as the program levelled it.
    pub fn none(&self) -> bool {
        self.now() == Pose::default()
    }

    pub fn put(&mut self, what: &str, place: Pose) {
        self.steps.truncate(self.holds);
        self.steps.push(Step { what: what.into(), place });
        if self.steps.len() > MOST {
            self.from = self.steps.remove(0).place;
        }
        self.holds = self.steps.len();
    }

    /// False when there is nothing to take back.
    pub fn undo(&mut self) -> bool {
        let any = self.holds > 0;
        self.holds -= usize::from(any);
        any
    }

    /// False when there is nothing to do again.
    pub fn redo(&mut self) -> bool {
        let any = self.holds < self.steps.len();
        self.holds += usize::from(any);
        any
    }

    /// For the window and for agents.
    pub fn told(&self) -> Value {
        let what = |n: Option<usize>| n.and_then(|n| self.steps.get(n)).map(|s| &s.what);
        json!({ "placed": !self.none(), "place": columns(&self.now()), "undo": what(self.holds.checked_sub(1)), "redo": what(Some(self.holds)) })
    }

    /// Null when nothing was ever moved.
    pub fn json(&self) -> Value {
        if *self == Placing::default() {
            return Value::Null;
        }
        json!({ "from": pose_json(&self.from), "holds": self.holds, "steps": self.steps.iter().map(|s| json!({ "what": s.what, "place": pose_json(&s.place) })).collect::<Vec<_>>() })
    }

    /// What makes no sense counts as not moved.
    pub fn from_json(v: &Value) -> Self {
        let read = || {
            let from = sound(&v["from"])?;
            let steps = v["steps"].as_array()?.iter().map(|s| Some(Step { what: s["what"].as_str()?.into(), place: sound(&s["place"])? })).collect::<Option<Vec<_>>>()?;
            let holds = (v["holds"].as_u64()? as usize).min(steps.len());
            Some(Placing { from, steps, holds })
        };
        read().unwrap_or_default()
    }
}

/// A place that turns and shifts, and does nothing else.
fn sound(v: &Value) -> Option<Pose> {
    let p = pose_from(v)?;
    let square = (0..3).all(|i| (0..3).all(|k| (dot(p.r[i], p.r[k]) - f64::from(u8::from(i == k))).abs() < 1e-6));
    let right = dot(crate::planes::cross(p.r[0], p.r[1]), p.r[2]) > 0.0;
    (square && right && p.t.iter().all(|v| v.is_finite())).then_some(p)
}

/// As a 4x4 matrix, column by column, with all digits.
pub fn columns(p: &Pose) -> [f64; 16] {
    std::array::from_fn(|i| match (i / 4, i % 4) {
        (3, 3) => 1.0,
        (_, 3) => 0.0,
        (3, row) => p.t[row],
        (column, row) => p.r[row][column],
    })
}

/// A view of what is shown, as one of the levelled space.
pub fn view_before(view: &[f64; 16], place: &Pose) -> [f64; 16] {
    let p = columns(place);
    std::array::from_fn(|i| (0..4).map(|k| view[k * 4 + i % 4] * p[i / 4 * 4 + k]).sum())
}

/// A view as model.picture takes it, of a scan that was moved by this since.
pub fn view_along(view: &Value, by: &Pose) -> Value {
    let mut view = view.clone();
    if *by == Pose::default() {
        return view;
    }
    if let Some(at) = crate::frames::numbers::<3>(&view["centre"]) {
        view["centre"] = json!(by.apply(at));
    }
    if let (Some(yaw), Some(pitch)) = (view["yaw"].as_f64(), view["pitch"].as_f64()) {
        let [yaw, pitch] = einstar_app::looking_along(&columns(by), [yaw, pitch]);
        (view["yaw"], view["pitch"]) = (json!(yaw), json!(pitch));
    }
    view
}

/// A side of a plane that is shown, as one of the levelled space: what lies farther along the first
/// three than the last.
pub fn side_before([x, y, z, most]: [f64; 4], place: &Pose) -> [f64; 4] {
    let way: Vec3 = std::array::from_fn(|k| x * place.r[0][k] + y * place.r[1][k] + z * place.r[2][k]);
    [way[0], way[1], way[2], most - dot([x, y, z], place.t)]
}

pub fn sticker(s: Sticker, by: &Pose) -> Sticker {
    Sticker { at: by.apply(s.at), facing: mul(&by.r, s.facing), ..s }
}

pub fn shift(by: Vec3) -> Pose {
    Pose { t: by, ..Pose::default() }
}

/// Turns about the x, y or z axis (0, 1, 2) through a point, counter-clockwise when looking
/// against the axis. Quarter turns are exact.
pub fn turn(axis: usize, degrees: f64, around: Vec3) -> Pose {
    let (s, c) = match degrees.rem_euclid(360.0) {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        d => d.to_radians().sin_cos(),
    };
    let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
    let mut r: Mat3 = Pose::default().r;
    (r[a][a], r[a][b], r[b][a], r[b][b]) = (c, -s, s, c);
    let moved = mul(&r, around);
    Pose { r, t: std::array::from_fn(|k| around[k] - moved[k]) }
}

/// Where the corners that count are, as the scan is shown, and the way each faces: all but a
/// table that was not hidden.
fn spots(m: &Model, table: bool) -> Vec<(Vec3, Vec3)> {
    let spot = |c: &Corner| (m.level.apply(position(c, m.spacing)), mul(&m.level.r, direction(c).map(f64::from)));
    let corners = &m.mesh().corners;
    if table {
        let above: Vec<_> = corners.par_iter().filter(|c| m.base.apply(position(c, m.spacing))[2] > TABLE).map(spot).collect();
        if above.len() >= LEAST {
            return above;
        }
    }
    corners.par_iter().map(spot).collect()
}

/// From where the scan surely is outwards, for as long as it goes on.
fn ends(mut v: Vec<f64>, gap: f64) -> [f64; 2] {
    v.par_sort_unstable_by(f64::total_cmp);
    let most = v.len() / 200;
    let mut ends = [most, v.len() - 1 - most];
    while ends[0] > 0 && v[ends[0]] - v[ends[0] - 1] <= gap {
        ends[0] -= 1;
    }
    while ends[1] + 1 < v.len() && v[ends[1] + 1] - v[ends[1]] <= gap {
        ends[1] += 1;
    }
    ends.map(|i| v[i])
}

/// How far to turn the scan about z, in degrees, for its sides to lie along x and y and the
/// longer ones along x. None when it is about as wide in every direction.
pub fn square(m: &Model, table: bool) -> Option<f64> {
    let all = spots(m, table);
    let some: Vec<&(Vec3, Vec3)> = all.iter().step_by(all.len() / 10_000 + 1).collect();
    if some.len() < LEAST {
        return None;
    }
    let wide = |degrees: f64| {
        let (s, c) = degrees.to_radians().sin_cos();
        let side = |f: &dyn Fn(Vec3) -> f64| {
            let mut v: Vec<f64> = some.iter().map(|p| f(p.0)).collect();
            let most = v.len() / 200;
            let last = v.len() - 1 - most;
            let low = *v.select_nth_unstable_by(most, f64::total_cmp).1;
            *v.select_nth_unstable_by(last, f64::total_cmp).1 - low
        };
        [side(&|p| p[0] * c - p[1] * s), side(&|p| p[0] * s + p[1] * c)]
    };
    let sizes: Vec<[f64; 2]> = (0..180).into_par_iter().map(|k| wide(f64::from(k) / 2.0)).collect();
    let area = |k: &usize| sizes[*k][0] * sizes[*k][1];
    let best = (0..180).min_by(|a, b| area(a).total_cmp(&area(b)))?;
    let most = (0..180).map(|k| area(&k)).fold(0.0, f64::max);
    if area(&best) > 0.95 * most {
        return None;
    }
    let mut turn = best as f64 / 2.0;
    // Its upright walls tell that better than how wide it is, if it has any.
    let walls: Vec<f64> = some.iter().filter(|s| s.1[2].abs() < 0.3).map(|s| s.1[1].atan2(s.1[0]).to_degrees()).collect();
    for gate in [6.0, 3.0, 1.5, 1.5] {
        let off: Vec<f64> = walls.iter().map(|w| (w + turn + 45.0).rem_euclid(90.0) - 45.0).filter(|o| o.abs() < gate).collect();
        if off.len() < LEAST.max(walls.len() / 10) {
            break;
        }
        turn -= off.iter().sum::<f64>() / off.len() as f64;
    }
    if sizes[best][1] > sizes[best][0] {
        turn += 90.0;
    }
    // The shorter way round; what looks the same both ways is not turned over.
    Some((turn + 90.0).rem_euclid(180.0) - 90.0)
}

/// The lowest and the highest place of what is left of the scan, as it is shown. Single points
/// far from the rest do not count, nor does a table that was not hidden.
pub fn around(m: &Model, table: bool) -> Option<[Vec3; 2]> {
    let all = spots(m, table);
    if all.is_empty() {
        return None;
    }
    let gap = (3.0 * m.spacing).max(2.0);
    let sides: [[f64; 2]; 3] = std::array::from_fn(|k| ends(all.par_iter().map(|s| s.0[k]).collect(), gap));
    Some([0, 1].map(|i| sides.map(|s| s[i])))
}

/// What becomes of the height when a scan is centred.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Height {
    Stand,
    Middle,
    Keep,
}

/// How far to shift for the scan's middle to come over the zero point. `table` tells whether one
/// was found, which is at height 0 in the levelled space.
pub fn centre([low, high]: [Vec3; 2], now: &Pose, table: bool, height: Height) -> Vec3 {
    let middle = |k: usize| (low[k] + high[k]) / 2.0;
    let up = match height {
        Height::Keep => 0.0,
        Height::Middle => -middle(2),
        Height::Stand => -stands_at(low[2], now, table),
    };
    [-middle(0), -middle(1), up]
}

/// The height of what the scan stands on: its table, if it still stands on that, which is exact,
/// or else its lowest point.
pub fn stands_at(low: f64, now: &Pose, table: bool) -> f64 {
    let level = now.r[2][2] > 1.0 - 1e-9;
    if table && level && low - now.t[2] < STANDS { now.t[2] } else { low }
}

/// The smallest turn that brings one direction to another, both of length 1, around a place.
pub fn bring(from: Vec3, to: Vec3, around: Vec3) -> Pose {
    let axis = cross(from, to);
    let (s, c) = (dot(axis, axis).sqrt(), dot(from, to));
    let axis = if s > 1e-9 {
        axis.map(|v| v / s)
    } else if c > 0.0 {
        return Pose::default();
    } else {
        // Right over, about whatever lies square to it.
        let k = (0..3).min_by(|a, b| from[*a].abs().total_cmp(&from[*b].abs())).unwrap_or(0);
        normalize(cross(from, std::array::from_fn(|i| f64::from(u8::from(i == k)))))
    };
    let r = crate::depth::rotation(axis.map(|v| v * s.atan2(c)));
    let moved = mul(&r, around);
    Pose { r, t: std::array::from_fn(|k| around[k] - moved[k]) }
}

/// The same for a direction that is to lie level. About z only, so that the bottom stays the
/// bottom, unless it points so far up or down that this cannot be.
pub fn bring_level(from: Vec3, to: Vec3, around: Vec3) -> Pose {
    if from[2].abs() > 0.5 {
        return bring(from, to, around);
    }
    turn(2, (to[1].atan2(to[0]) - from[1].atan2(from[0])).to_degrees(), around)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn near(a: Vec3, b: Vec3) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
    }

    #[test]
    fn steps_are_taken_back_and_kept() {
        let mut p = Placing::default();
        assert!(p.none() && !p.undo() && !p.redo() && p.json().is_null() && Placing::from_json(&Value::Null) == p);
        for n in 1..=MOST + 5 {
            p.put(&format!("Step {n}"), shift([n as f64, 0.1, 0.3]));
        }
        assert!(p.undo() && p.undo() && p.redo());
        let told = p.told();
        assert_eq!((told["undo"].as_str(), told["redo"].as_str()), (Some("Step 104"), Some("Step 105")));
        // Written down and read again it is the same to the last digit.
        let text = p.json().to_string();
        assert_eq!(Placing::from_json(&serde_json::from_str(&text).unwrap()), p);
        while p.undo() {}
        assert_eq!(p.now().t[0], 5.0, "the oldest steps were let go of");
        p.put("Reset", Pose::default());
        assert!(p.none() && p.undo() && !p.none());
        // A mirror is no place.
        let mut wrong = p.json();
        wrong["from"] = json!([-1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
        assert!(Placing::from_json(&wrong).none());
    }

    #[test]
    fn a_direction_is_brought_to_an_axis() {
        let (from, around) = (normalize([1.0, -2.0, 0.4]), [5.0, 6.0, 7.0]);
        for to in [[0.0, 0.0, -1.0], [1.0, 0.0, 0.0], from, from.map(|v| -v)] {
            let p = bring(from, to, around);
            assert!(near(mul(&p.r, from), to) && near(p.apply(around), around), "{to:?}");
        }
        // What points sideways is turned about z alone and keeps its height; what stands is laid down.
        let p = bring_level(from, [0.0, 1.0, 0.0], around);
        let now = mul(&p.r, from);
        assert!(now[0].abs() < 1e-9 && now[1] > 0.0 && (now[2] - from[2]).abs() < 1e-9 && near(mul(&p.r, [0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]));
        assert!(near(mul(&bring_level([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], around).r, [0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]));
    }

    #[test]
    fn turns_about_each_axis() {
        assert!(near(turn(2, 90.0, [0.0; 3]).apply([1.0, 0.0, 5.0]), [0.0, 1.0, 5.0]));
        assert!(near(turn(0, 90.0, [0.0; 3]).apply([5.0, 1.0, 0.0]), [5.0, 0.0, 1.0]));
        assert!(near(turn(1, -270.0, [0.0; 3]).apply([0.0, 5.0, 1.0]), [1.0, 5.0, 0.0]));
        let about = [10.0, 20.0, 30.0];
        let odd = turn(1, 33.0, about);
        assert!(near(odd.apply(about), about) && near(odd.after(&turn(1, -33.0, about)).apply([1.0, 2.0, 3.0]), [1.0, 2.0, 3.0]));
    }

    #[test]
    fn views_go_back_to_the_levelled_space() {
        let place = turn(0, 20.0, [1.0, 2.0, 3.0]).after(&turn(2, 50.0, [-4.0, 9.0, 0.0]));
        let (side, p) = ([0.6, 0.0, 0.8, 30.0], [3.0, -7.0, 50.0]);
        let far = |s: [f64; 4], p: Vec3| dot([s[0], s[1], s[2]], p) - s[3];
        assert!((far(side, place.apply(p)) - far(side_before(side, &place), p)).abs() < 1e-9);
        let view: [f64; 16] = std::array::from_fn(|i| (i as f64 * 1.7).sin());
        let seen = |m: &[f64; 16], p: Vec3| -> [f64; 4] { std::array::from_fn(|row| m[row] * p[0] + m[4 + row] * p[1] + m[8 + row] * p[2] + m[12 + row]) };
        let p = [7.0, -3.0, 11.0];
        assert!(seen(&view, place.apply(p)).iter().zip(seen(&view_before(&view, &place), p)).all(|(a, b)| (a - b).abs() < 1e-9));
    }

    #[test]
    fn a_picture_shows_the_same_after_a_move() {
        let view = json!({ "yaw": 30.0, "pitch": 20.0, "centre": [1.0, 2.0, 3.0], "width_mm": 50.0 });
        let about_z = turn(2, 90.0, [0.0; 3]);
        let moved = view_along(&view, &about_z);
        assert!((moved["yaw"].as_f64().unwrap() - 120.0).abs() < 1e-6 && (moved["pitch"].as_f64().unwrap() - 20.0).abs() < 1e-6, "{moved}");
        assert!(near(crate::frames::numbers::<3>(&moved["centre"]).unwrap(), [-2.0, 1.0, 3.0]) && moved["width_mm"] == 50.0);
        assert!(view_along(&view, &Pose::default()) == view && view_along(&json!({}), &about_z) == json!({}));
    }

    #[test]
    fn it_stands_on_its_table_or_on_its_lowest_point() {
        let bounds = [[10.0, 20.0, 1.0], [30.0, 60.0, 41.0]];
        assert_eq!(centre(bounds, &Pose::default(), true, Height::Stand), [-20.0, -40.0, 0.0]);
        assert_eq!(centre(bounds, &Pose::default(), false, Height::Stand), [-20.0, -40.0, -1.0]);
        assert_eq!(centre(bounds, &Pose::default(), true, Height::Middle), [-20.0, -40.0, -21.0]);
        // Lying on its side, its table is somewhere else.
        assert_eq!(centre(bounds, &turn(0, 90.0, [0.0; 3]), true, Height::Stand)[2], -1.0);
        // Cut off well above the table.
        assert_eq!(stands_at(25.0, &Pose::default(), true), 25.0);
    }
}
