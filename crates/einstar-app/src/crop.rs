//! The box one lays round the object to keep only what is in it, and the height below which all goes.
//! What would go is red until it is cut. Its faces are dragged in the view.

use egui::Ui;
use serde_json::{json, Value};
use solidcraft_ui_kit::{self as ui_kit, Button, StatusTone};

use crate::camera::{place, undone, M4, V3};
use crate::edit::pair;
use crate::Host;

/// As far as an open side reaches for the graphics card, in mm.
const FAR: f64 = 1e5;
/// No box: nothing is red.
pub const NOTHING: [[f64; 4]; 2] = [[0.0; 4]; 2];

pub struct Crop {
    /// Where it begins and ends along its own sides, in mm; None where it is open.
    sides: [[Option<f64>; 2]; 3],
    /// In degrees about the way up.
    turn: f64,
    /// Only a height, below which all goes.
    pub below: bool,
    /// The box that was last counted, on which model, of how many points, and how many lie outside.
    counted: Option<(Value, u64)>,
    points: u64,
    outside: u64,
    version: u64,
    why: Option<String>,
    /// How the scan stood when it was laid, as the program levelled it and as it was moved then: the
    /// box does not go along when that changes.
    pub stood: Option<M4>,
}

fn sides_of(v: &Value) -> Option<[[Option<f64>; 2]; 3]> {
    let all: Vec<_> = (0..3).map(|k| [v["low_mm"][k].as_f64(), v["high_mm"][k].as_f64()]).collect();
    all.try_into().ok()
}

impl Crop {
    /// Round what was seen best, as the program finds it.
    pub fn begin(host: &dyn Host, below: bool, stood: Option<M4>) -> Result<Self, String> {
        let told = host.ask("model.box", &json!({}))?;
        let mut sides = sides_of(&told["box"]).ok_or("There is no model to lay a box round")?;
        if below {
            sides = [[None; 2], [None; 2], [sides[2][0], None]];
        }
        let turn = if below { 0.0 } else { told["box"]["turn_deg"].as_f64().unwrap_or(0.0) };
        Ok(Crop { sides, turn, below, counted: None, points: 0, outside: 0, version: 0, why: None, stood })
    }

    /// Whether the scan, which lies within these bounds, still stands as it did, or nearly: after
    /// Refine the program may level it a little differently.
    pub fn stays(&self, level: &M4, [a, b]: [V3; 2]) -> bool {
        let Some(stood) = self.stood.filter(|s| s != level) else { return true };
        let back = undone(level);
        (0..8).all(|i| {
            let now: V3 = std::array::from_fn(|k| [a, b][i >> k & 1][k]);
            let then = place(&stood, place(&back, now));
            (0..3).all(|k| (now[k] - then[k]).abs() < 1.0)
        })
    }

    fn body(&self) -> Value {
        let [low, high] = [0, 1].map(|end| self.sides.map(|s| s[end]));
        json!({ "low_mm": low, "high_mm": high, "turn_deg": self.turn })
    }

    /// The cut, for the model it was last counted on.
    pub fn cut(&self) -> Value {
        json!({ "box": self.body(), "version": self.version })
    }

    fn way(&self) -> [f64; 2] {
        let (sin, cos) = self.turn.to_radians().sin_cos();
        [cos, sin]
    }

    /// From along its sides into the model's space.
    fn place(&self, p: V3) -> V3 {
        let [cos, sin] = self.way();
        [cos * p[0] - sin * p[1], sin * p[0] + cos * p[1], p[2]]
    }

    fn own(&self, p: V3) -> V3 {
        let [cos, sin] = self.way();
        [cos * p[0] + sin * p[1], cos * p[1] - sin * p[0], p[2]]
    }

    /// For the graphics card: its middle and half of its size along its sides, with the cosine and the sine.
    pub fn numbers(&self) -> [[f64; 4]; 2] {
        let ends = self.sides.map(|[a, b]| [a.unwrap_or(-FAR), b.unwrap_or(FAR)]);
        let ([x, y, z], [a, b, c], [cos, sin]) = (ends.map(|[a, b]| (a + b) / 2.0), ends.map(|[a, b]| (b - a) / 2.0), self.way());
        [[x, y, z, cos], [a, b, c, sin]]
    }

    /// Where it is drawn: an open side goes as far as the model does.
    fn ends(&self, [a, b]: [V3; 2]) -> [[f64; 2]; 3] {
        let all: Vec<V3> = (0..8).map(|i| self.own(std::array::from_fn(|k| [a, b][i >> k & 1][k]))).collect();
        std::array::from_fn(|k| {
            let (low, high) = all.iter().fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(p[k]), h.max(p[k])));
            [self.sides[k][0].unwrap_or(low), self.sides[k][1].unwrap_or(high)]
        })
    }

    /// The lines to draw.
    pub fn edges(&self, bounds: [V3; 2]) -> Vec<[V3; 2]> {
        let ends = self.ends(bounds);
        let at = |i: usize| self.place(std::array::from_fn(|k| ends[k][i >> k & 1]));
        // Of a height only its own square.
        (0..8).flat_map(|i| (0..3).map(move |k| (i, i | 1 << k))).filter(|(i, j)| i != j && !(self.below && j & 4 != 0)).map(|(i, j)| [at(i), at(j)]).collect()
    }

    /// Its faces that can be dragged: which, the middle, the way it goes, and what to say of it.
    pub fn faces(&self, bounds: [V3; 2]) -> Vec<((usize, usize), V3, V3, String)> {
        let ends = self.ends(bounds);
        let mut all = Vec::new();
        for k in 0..3 {
            for end in 0..2 {
                let Some(at) = self.sides[k][end] else { continue };
                let middle = self.place(std::array::from_fn(|i| if i == k { at } else { (ends[i][0] + ends[i][1]) / 2.0 }));
                let along = self.place(std::array::from_fn(|i| if i == k { 1.0 } else { 0.0 }));
                let says = if self.below { format!("Height {at:.1} mm") } else { format!("{:.1} mm", ends[k][1] - ends[k][0]) };
                all.push(((k, end), middle, along, says));
            }
        }
        all
    }

    /// Moves a face, but not past the other one.
    pub fn slide(&mut self, (k, end): (usize, usize), mm: f64) {
        let Some(at) = self.sides[k][end].map(|v| v + mm) else { return };
        self.sides[k][end] = Some(match (end, self.sides[k][1 - end]) {
            (0, Some(high)) => at.min(high - 1.0),
            (1, Some(low)) => at.max(low + 1.0),
            _ => at,
        });
    }

    /// Turns it about its own middle.
    fn turn_to(&mut self, degrees: f64) {
        let middle = self.sides.map(|[a, b]| a.zip(b).map_or(0.0, |(a, b)| (a + b) / 2.0));
        let there = self.place(middle);
        self.turn = degrees;
        let now = self.own(there);
        for k in 0..2 {
            self.sides[k] = self.sides[k].map(|v| v.map(|v| v + now[k] - middle[k]));
        }
    }
}

/// What it is and what goes. `model` is the version of the model that is shown. Gives true to cut,
/// and false to leave it.
pub fn panel(ui: &mut Ui, crop: &mut Crop, model: Option<u64>, host: &dyn Host) -> Option<bool> {
    if crop.below {
        let mut height = crop.sides[2][0].unwrap_or(0.0);
        ui_kit::with_row_label_tooltip(ui, "All that is lower goes. Drag the round handle in the view, or type it", |ui| ui_kit::row(ui, "Height", |ui| ui_kit::number_field(ui, &mut height, -FAR..=FAR, 1.0, " mm")));
        crop.sides[2][0] = Some(height);
    } else {
        let mut turn = crop.turn;
        ui_kit::with_row_label_tooltip(ui, "Turns the box. Drag the round handles in the view to move its sides", |ui| ui_kit::row(ui, "Turned", |ui| ui_kit::number_field(ui, &mut turn, -180.0..=180.0, 1.0, "°")));
        if turn != crop.turn {
            crop.turn_to(turn);
        }
    }
    let now = (crop.body(), model.unwrap_or(0));
    // Not while something is being dragged: a large scan takes a moment to count.
    if crop.counted.as_ref() != Some(&now) && !ui.input(|i| i.pointer.any_down()) {
        match host.ask("model.box", &json!({ "box": now.0 })) {
            Ok(told) => {
                let number = |name: &str| told[name].as_u64().unwrap_or(0);
                (crop.points, crop.outside, crop.version, crop.why) = (number("points"), number("outside"), number("version"), None);
            }
            Err(why) => (crop.outside, crop.why) = (0, Some(why)),
        }
        crop.counted = Some(now);
    }
    let share = 100.0 * crop.outside as f64 / crop.points.max(1) as f64;
    let said = crop.why.clone().unwrap_or_else(|| if crop.outside == 0 { "Nothing would go.".into() } else { format!("What is red goes: {share:.1} % of the points.") });
    ui_kit::status_line(ui, &said, if crop.why.is_some() { StatusTone::Error } else { StatusTone::Dim });
    let go = if crop.below { "Cut below" } else { "Cut outside" };
    pair(ui, [("uncrop", "Cancel", true, Button::Normal, "Esc"), ("crop", go, crop.outside > 0, Button::Primary, "Cuts away what is red. Undo Cut brings it back")]).map(|k| k == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: V3, b: V3) -> bool {
        (0..3).all(|k| (a[k] - b[k]).abs() < 1e-9)
    }

    #[test]
    fn a_box_is_turned_about_its_middle_and_keeps_its_size() {
        let sides = [[Some(90.0), Some(110.0)], [Some(-5.0), Some(5.0)], [Some(0.0), Some(8.0)]];
        let mut c = Crop { sides, turn: 0.0, below: false, counted: None, points: 0, outside: 0, version: 0, why: None, stood: None };
        c.turn_to(90.0);
        let faces = c.faces([[0.0; 3]; 2]);
        // Its first side goes along y now, and its middle is where it was.
        assert!(faces.len() == 6 && near(faces[1].1, [100.0, 10.0, 4.0]) && near(faces[1].2, [0.0, 1.0, 0.0]) && faces[1].3 == "20.0 mm");
        c.slide((0, 1), 5.0);
        assert!(near(c.faces([[0.0; 3]; 2])[1].1, [100.0, 15.0, 4.0]));
        // A face stops before the one across from it.
        c.slide((0, 1), -500.0);
        assert!(c.faces([[0.0; 3]; 2])[1].3 == "1.0 mm" && c.edges([[0.0; 3]; 2]).len() == 12);
        let c = Crop { sides: [[None; 2], [None; 2], [Some(3.0), None]], below: true, ..c };
        assert!(c.faces([[0.0; 3], [10.0; 3]]).len() == 1 && c.edges([[0.0; 3], [10.0; 3]]).len() == 4);
        assert_eq!(c.cut()["box"]["low_mm"], json!([null, null, 3.0]));
    }
}
