//! A box whose inside stays, when much of what is round the object was scanned, too. It stands upright
//! in the levelled space and can be turned about the way up. A side can be open: with only a bottom
//! it takes away what is below a height.

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::Vec3;
use crate::frames::{pose_from, pose_json};
use crate::track::Pose;

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// Along its own sides; infinite where it is open.
    low: Vec3,
    high: Vec3,
    /// In degrees about the way up through the origin, and the way its first side goes then.
    turn: f64,
    way: [f64; 2],
    /// Where a person had put the scan when the box was laid round it, from the levelled space: the
    /// box stands upright there. None when the scan had not been moved.
    put: Option<Pose>,
}

/// So many points are enough to find out how the object lies.
const ENOUGH: usize = 20_000;

impl Block {
    /// None when the numbers do not describe one.
    pub fn new(low: [Option<f64>; 3], high: [Option<f64>; 3], turn: f64) -> Option<Self> {
        let good = low.iter().chain(&high).flatten().all(|v| v.is_finite()) && (-360.0..=360.0).contains(&turn) && low.iter().chain(&high).any(Option::is_some);
        let (low, high) = (low.map(|v| v.unwrap_or(f64::NEG_INFINITY)), high.map(|v| v.unwrap_or(f64::INFINITY)));
        let (sin, cos) = turn.to_radians().sin_cos();
        (good && (0..3).all(|k| low[k] < high[k])).then_some(Block { low, high, turn, way: [cos, sin], put: None })
    }

    /// Where a point is along its sides.
    fn along(way: [f64; 2], p: Vec3) -> Vec3 {
        [way[0] * p[0] + way[1] * p[1], way[0] * p[1] - way[1] * p[0], p[2]]
    }

    /// The same box for the scan as it was before it was put there. Cuts stay where they are on the
    /// scan when it is moved.
    pub fn before(self, place: &Pose) -> Self {
        Block { put: Some(*place).filter(|p| *p != Pose::default()), ..self }
    }

    /// It is outside.
    pub fn hides(&self, p: Vec3) -> bool {
        let p = Self::along(self.way, self.put.map_or(p, |put| put.apply(p)));
        (0..3).any(|k| p[k] < self.low[k] || p[k] > self.high[k])
    }

    pub fn json(&self) -> Value {
        let some = |v: f64| v.is_finite().then_some(v);
        let mut v = json!({ "low_mm": self.low.map(some), "high_mm": self.high.map(some), "turn_deg": self.turn });
        if let Some(put) = &self.put {
            v["put"] = pose_json(put);
        }
        v
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        let side = |v: &Value| -> Option<[Option<f64>; 3]> {
            let all: Vec<Option<f64>> = v.as_array()?.iter().map(|v| if v.is_null() { Some(None) } else { v.as_f64().map(Some) }).collect::<Option<_>>()?;
            all.try_into().ok()
        };
        let turn = if v["turn_deg"].is_null() { 0.0 } else { v["turn_deg"].as_f64()? };
        let block = Block::new(side(&v["low_mm"])?, side(&v["high_mm"])?, turn)?;
        // Without it, something else would go than was meant.
        Some(if v["put"].is_null() { block } else { block.before(&pose_from(&v["put"])?) })
    }

    /// A box to begin with: round what was seen best, which is mostly the object, and turned as that
    /// lies. Every point comes with how well it was seen. A table is not left out: a flat object can
    /// be taken for one.
    pub fn round(points: &[(Vec3, u32)]) -> Option<Self> {
        let mut seen: Vec<u32> = points.iter().map(|p| p.1).collect();
        let well = *seen.select_nth_unstable(points.len().checked_sub(1)? * 9 / 10).1 / 2;
        let mut some: Vec<Vec3> = points.iter().filter(|p| p.1 >= well).map(|p| p.0).collect();
        let step = some.len().div_ceil(ENOUGH).max(1);
        some = some.into_iter().step_by(step).collect();
        if some.len() < 4 {
            return None;
        }
        // Without the last few, or a single crumb would make it far too large.
        let ends = |way: [f64; 2], k: usize| {
            let mut all: Vec<f64> = some.iter().map(|p| Self::along(way, *p)[k]).collect();
            all.sort_unstable_by(f64::total_cmp);
            let few = all.len() / 100;
            [all[few], all[all.len() - 1 - few]]
        };
        let way = |turn: i32| { let (sin, cos) = f64::from(turn).to_radians().sin_cos(); [cos, sin] };
        let area = |turn: i32| (0..2).map(|k| ends(way(turn), k)).map(|[a, b]| b - a).product::<f64>();
        let least = (-44..=45).into_par_iter().map(|turn| (area(turn), turn)).min_by(|a, b| a.0.total_cmp(&b.0))?;
        // Something round lies any way; then it stays straight.
        let turn = if least.0 < 0.97 * area(0) { least.1 } else { 0 };
        let sides: [[f64; 2]; 3] = std::array::from_fn(|k| ends(way(turn), k));
        let more = sides.iter().map(|[a, b]| b - a).fold(0.0, f64::max) * 0.03;
        let round = |v: f64| (v * 10.0).round() / 10.0;
        Block::new(sides.map(|[a, _]| Some(round(a - more))), sides.map(|[_, b]| Some(round(b + more))), f64::from(turn))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_is_inside() {
        let b = Block::new([Some(-10.0), Some(-5.0), None], [Some(10.0), Some(5.0), Some(20.0)], 90.0).unwrap();
        // Turned by a quarter, its long side goes along y. Downwards it is open.
        let out = |p: Vec3| b.hides(p);
        assert!(!out([0.0, 9.0, 0.0]) && out([9.0, 0.0, 0.0]) && !out([4.0, -9.0, -1e6]) && out([0.0, 0.0, 21.0]));
        assert_eq!(Block::from_json(&b.json()), Some(b.clone()));
        let below = Block::from_json(&json!({ "low_mm": [null, null, 3], "high_mm": [null, null, null] })).unwrap();
        assert!(below.hides([0.0, 0.0, 2.9]) && !below.hides([1e7, -1e7, 3.1]));
        // Less than was meant must never stay or go by mistake.
        for bad in [json!({}), json!({ "low_mm": [0, 0], "high_mm": [1, 1, 1] }), json!({ "low_mm": [0, 0, "x"], "high_mm": [1, 1, 1] }), json!({ "low_mm": [2, 0, 0], "high_mm": [1, 1, 1] }),
            json!({ "low_mm": [null, null, null], "high_mm": [null, null, null] }), json!({ "low_mm": [0, 0, 0], "high_mm": [1, 1, 1], "turn_deg": "x" })] {
            assert!(Block::from_json(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn begins_round_what_was_seen_best() {
        // A plate of 200 by 60 mm, turned by 30 degrees, with a wide sheet under it that was seen little.
        let (sin, cos) = 30f64.to_radians().sin_cos();
        let grid = |x: i32, y: i32| (-x..=x).flat_map(move |i| (-y..=y).map(move |j| (f64::from(i), f64::from(j))));
        let plate = grid(100, 30).map(|(u, v)| ([cos * u - sin * v, sin * u + cos * v, 50.0], 200));
        let sheet = grid(150, 150).map(|(x, y)| ([x, y, 0.0], 12));
        let points: Vec<_> = plate.chain(sheet).collect();
        let b = Block::round(&points).unwrap();
        assert!((b.turn - 30.0).abs() <= 1.0 && points.iter().all(|(p, seen)| b.hides(*p) == (*seen == 12)), "{b:?}");
        assert!(Block::round(&[]).is_none());
    }
}
