//! The card that makes a mesh of what was scanned. It shows the settings the program names, so
//! one that cannot be used yet is not there.

use egui::{vec2, Rect, Sense, Ui};
use serde_json::{json, Map, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, Segments, StatusTone};

use crate::status::{count, Mesh};

const HOLES: [&str; 3] = ["keep", "small", "all"];
const SMOOTH: [&str; 3] = ["off", "light", "strong"];
/// Where a limit begins when one is asked for: triangles, and mm.
const SOME: u64 = 200_000;
const NEAR: f64 = 0.05;

pub type Settings = Map<String, Value>;

/// A finer detail, the scan's own and a coarser one, as far as the program makes them.
fn details(own: f64) -> [f64; 3] {
    let neat = |d: f64| (d * 100.0).round() / 100.0;
    match own {
        d if d > 1.5 => [neat(d / 4.0), neat(d / 2.0), d],
        d if d < 0.4 => [d, neat(d * 2.0), neat(d * 4.0)],
        d => [neat(d / 2.0), d, neat(d * 2.0)],
    }
}

/// Which of the two ways to fewer triangles is chosen: none, a number, or a distance.
fn fewer(s: &Settings) -> usize {
    if s.get("triangles").is_some_and(|v| !v.is_null()) {
        1
    } else if s.get("within_mm").is_some_and(|v| !v.is_null()) {
        2
    } else {
        0
    }
}

/// Only one of them may be there.
fn set_fewer(s: &mut Settings, way: usize) {
    for (name, value) in [("triangles", if way == 1 { json!(SOME) } else { Value::Null }), ("within_mm", if way == 2 { json!(NEAR) } else { Value::Null })] {
        if let Some(v) = s.get_mut(name) {
            *v = value;
        }
    }
}

/// A row of choices. True if another one was pressed.
fn choice(ui: &mut Ui, label: &str, at: &mut usize, names: &[&str], tip: &str) -> bool {
    let before = *at;
    ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, label, |ui| ui_kit::segmented(ui, at, names, Segments::default())));
    *at != before && *at < names.len()
}

/// The settings, as far as the program has them.
pub fn choices(ui: &mut Ui, s: &mut Settings, spacing: f64) {
    if let Some(now) = s.get("detail_mm").map(Value::as_f64) {
        let all = details(spacing);
        let names = all.map(|d| d.to_string());
        let own = |d: f64| (d - spacing).abs() < 1e-6;
        let mut at = all.iter().position(|d| now.map_or(own(*d), |n| *d == n)).unwrap_or(usize::MAX);
        let tip = format!("The scan has {spacing} mm. Another detail joins all frames again, which takes longer");
        if choice(ui, "Detail, mm", &mut at, &names.each_ref().map(String::as_str), &tip) {
            s.insert("detail_mm".into(), if own(all[at]) { Value::Null } else { json!(all[at]) });
        }
    }
    let closed = s.get("closed").is_some_and(|v| v == true);
    for (key, label, values, names, tip) in [
        ("holes", "Holes", HOLES, ["Keep", "Small", "All"], "Which holes of the surface are filled. Small ones are up to 40 mm around"),
        ("smooth", "Smoothing", SMOOTH, ["Off", "Light", "More"], "Takes out the roughness of the scan. Fine shapes get softer, too"),
    ] {
        let Some(now) = s.get(key).and_then(Value::as_str) else { continue };
        // What is closed has no holes left.
        let every = key == "holes" && closed;
        let mut at = if every { 2 } else { values.iter().position(|v| *v == now).unwrap_or(usize::MAX) };
        ui.add_enabled_ui(!every, |ui| {
            if choice(ui, label, &mut at, &names, tip) {
                s.insert(key.into(), json!(values[at]));
            }
        });
    }
    if s.contains_key("triangles") && s.contains_key("within_mm") {
        let mut way = fewer(s);
        if choice(ui, "Triangles", &mut way, &["All", "Limit", "Fewer"], "Limit: at most so many. Fewer: as few as keep the shape") {
            set_fewer(s, way);
        }
        if way == 1 {
            let mut thousands = s["triangles"].as_f64().unwrap_or(0.0) / 1000.0;
            if ui_kit::row(ui, "At most", |ui| ui_kit::number_field(ui, &mut thousands, 1.0..=20_000.0, 10.0, " thousand")).changed() {
                s.insert("triangles".into(), json!((thousands * 1000.0).round() as u64));
            }
        } else if way == 2 {
            let mut within = s["within_mm"].as_f64().unwrap_or(NEAR);
            let tip = "No place of the surface moves further than this";
            if ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Within", |ui| ui_kit::number_field(ui, &mut within, 0.01..=2.0, 0.01, " mm"))).changed() {
                s.insert("within_mm".into(), json!((within * 1000.0).round() / 1000.0));
            }
        }
    }
    if s.contains_key("closed") {
        let mut closed = closed;
        if ui_kit::checkbox(ui, "Closed, for 3D printing", &mut closed).backing_on_hover_text("Fills every hole, so that the mesh has an inside and an outside").changed() {
            s.insert("closed".into(), json!(closed));
        }
    }
}

/// Shows the card. `ready`: a mesh can be made now; `job`: the share done of one that is being
/// made. True if it is to be made with these settings.
pub fn panel(ui: &mut Ui, s: &mut Settings, mesh: Option<&Mesh>, spacing: f64, ready: bool, job: Option<f64>) -> bool {
    let t = Tokens::get();
    if mesh.is_none() {
        ui_kit::status_line(ui, "No mesh yet. You see the scan. Make one clean surface of it, to save or print.", StatusTone::Dim);
        ui.add_space(t.space_6);
    }
    ui.add_enabled_ui(job.is_none(), |ui| {
        choices(ui, s, spacing);
    });
    ui.add_space(t.space_6);
    // Made with these settings already, it need not be made again.
    let done = mesh.is_some_and(|m| m.current && s.iter().all(|(name, v)| m.settings.get(name) == Some(v)));
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let label = match job {
        Some(share) => format!("Making it · {:.0} %", share * 100.0),
        None if mesh.is_some() => "Make it again".into(),
        None => "Make mesh".into(),
    };
    let pressed = ui.add_enabled_ui(ready && job.is_none(), |ui| ui_kit::button_at(ui, "make mesh", rect, &label, if done { Button::Normal } else { Button::Primary }).clicked()).inner;
    if let Some(share) = job {
        let bar = Rect::from_min_max(rect.left_bottom() - vec2(0.0, 3.0), rect.max);
        // The button is off meanwhile, and half as strong.
        let button = solidcraft_theme::composite(if done { t.control_fill } else { t.form_primary_fill }.gamma_multiply(0.5), t.panel);
        ui.painter().rect_filled(bar.with_max_x(bar.left() + bar.width() * share.clamp(0.0, 1.0) as f32), 1.5, crate::themes::readable(t.form_primary, button, 2.5));
    }
    if let Some(m) = mesh {
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "The mesh");
        if !m.current {
            ui_kit::status_line(ui, "The scan has changed since this mesh was made. Make it again to take that in.", StatusTone::Warning);
        }
        ui_kit::value_row(ui, "Triangles", &count(m.triangles));
        ui_kit::value_row(ui, "Detail", &format!("{} mm", m.detail));
        // Nothing to tell when it goes through the very points of the scan.
        if let Some([half, most]) = m.apart.filter(|a| a[1] >= 0.005) {
            let tip = format!("How far the mesh is from the scanned points: half of them are nearer than {half:.2} mm, and 95 of 100 nearer than {most:.2} mm");
            ui_kit::value_row(ui, "Off points", &format!("{half:.2} mm, most {most:.2}")).backing_on_hover_text(tip);
        }
    }
    pressed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_a_finer_and_a_coarser_detail() {
        for (own, all) in [(1.0, [0.5, 1.0, 2.0]), (0.5, [0.25, 0.5, 1.0]), (2.0, [0.5, 1.0, 2.0]), (0.94, [0.47, 0.94, 1.88]), (0.25, [0.25, 0.5, 1.0])] {
            assert_eq!(details(own), all);
        }
    }

    #[test]
    fn one_way_to_fewer_triangles() {
        let Value::Object(mut s) = json!({ "triangles": null, "within_mm": null }) else { unreachable!() };
        assert_eq!(fewer(&s), 0);
        for (way, triangles, within) in [(1, json!(SOME), Value::Null), (2, Value::Null, json!(NEAR)), (0, Value::Null, Value::Null)] {
            set_fewer(&mut s, way);
            assert_eq!((fewer(&s), &s["triangles"], &s["within_mm"]), (way, &triangles, &within));
        }
        // What the program does not know is not added.
        let mut none = Settings::new();
        set_fewer(&mut none, 1);
        assert!(none.is_empty());
    }
}
