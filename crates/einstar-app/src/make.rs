//! The card that makes a mesh of what was scanned. It shows the settings the program names, so
//! one that cannot be used yet is not there.

use egui::{pos2, vec2, FontId, Rect, Sense, Stroke, StrokeKind, Ui};
use serde_json::{json, Map, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, icons, type_face, BackingTooltipExt as _, Button, Segments, StatusTone};

use crate::status::{count, Mesh};
use crate::themes::readable;

/// What kind of mesh comes out: the program's name for it, its picture, its name and what it gives.
const TYPES: [(&str, &str, &str, &str); 3] = [
    ("open", "type_open", "Open", "Holes stay as they were scanned"),
    ("clean", "type_cleaned", "Open, cleaned", "Small holes filled, loose bits gone, edges tidied"),
    ("watertight", "type_watertight", "Watertight", "One closed surface, every hole filled"),
];
/// What the second gives where the program knows no types yet, only which holes to fill.
const FILLED: &str = "Small holes are filled, larger ones stay open";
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

/// Which of `TYPES` these settings make; None if it is none of them.
pub fn kind(s: &Settings) -> Option<usize> {
    if let Some(name) = s.get("type").and_then(Value::as_str) {
        return TYPES.iter().position(|t| t.0 == name);
    }
    match (s.get("closed")?.as_bool()?, s.get("holes")?.as_str()?) {
        (true, _) => Some(2),
        (_, "keep") => Some(0),
        (_, "small") => Some(1),
        _ => None,
    }
}

pub fn set_kind(s: &mut Settings, kind: usize) {
    if s.contains_key("type") {
        s.insert("type".into(), json!(TYPES[kind].0));
        // They said the same before there were types, and may not say something else now.
        s.retain(|key, _| key != "holes" && key != "closed");
        return;
    }
    s.insert("holes".into(), json!(if kind == 0 { "keep" } else { "small" }));
    s.insert("closed".into(), json!(kind == 2));
}

/// The three kinds below each other. One that was pressed.
fn kinds(ui: &mut Ui, now: Option<usize>, named: bool) -> Option<usize> {
    let t = Tokens::get();
    let mut pressed = None;
    for (k, (_, icon, name, about)) in TYPES.iter().enumerate() {
        let about = if k == 1 && !named { FILLED } else { about };
        let on = now == Some(k);
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width().min(360.0), 56.0), Sense::click());
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), on, name));
        let fill = if on || response.hovered() { t.hover } else { t.dialog_body };
        let p = ui.painter();
        let line = if on { Stroke::new(2.0, readable(t.form_primary, t.panel, 2.5)) } else { Stroke::new(1.0, t.dialog_border) };
        p.rect(rect, t.control_radius, fill, line, StrokeKind::Inside);
        if response.has_focus() {
            p.rect_stroke(rect.shrink(3.0), t.control_radius, Stroke::new(1.0, t.text), StrokeKind::Inside);
        }
        let picture = Rect::from_center_size(pos2(rect.left() + 28.0, rect.center().y), vec2(34.0, 34.0));
        icons::paint_icon(p, picture, icon, if ui.is_enabled() { 1.0 } else { 0.5 });
        let left = picture.right() + 10.0;
        let room = rect.right() - 8.0 - left;
        let name = p.layout(name.to_string(), type_face::semibold(t.font_label), t.text, room);
        let about = p.layout(about.to_string(), FontId::proportional(t.font_small), readable(t.text_dim, fill, 4.5), room);
        let top = rect.center().y - (name.size().y + about.size().y) / 2.0;
        let below = top + name.size().y;
        p.galley(pos2(left, top), name, t.text);
        p.galley(pos2(left, below), about, t.text_dim);
        if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !on {
            pressed = Some(k);
        }
        ui.add_space(2.0);
    }
    pressed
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
    let named = s.contains_key("type");
    if named || s.contains_key("holes") && s.contains_key("closed") {
        ui_kit::section_heading(ui, "Type of mesh");
        if let Some(k) = kinds(ui, kind(s), named) {
            set_kind(s, k);
        }
        ui.add_space(4.0);
    }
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
    if let Some(now) = s.get("smooth").and_then(Value::as_str) {
        let mut at = SMOOTH.iter().position(|v| *v == now).unwrap_or(usize::MAX);
        if choice(ui, "Smoothing", &mut at, &["Off", "Light", "More"], "Takes out the roughness of the scan. Fine shapes get softer, too") {
            s.insert("smooth".into(), json!(SMOOTH[at]));
        }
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
}

/// Shows the card. `ready`: a mesh can be made now; `job`: the share done of one that is being
/// made. True if it is to be made with these settings.
pub fn panel(ui: &mut Ui, s: &mut Settings, mesh: Option<&Mesh>, spacing: f64, ready: bool, job: Option<f64>) -> bool {
    let t = Tokens::get();
    if mesh.is_none() {
        ui_kit::status_line(ui, "No mesh yet. You see the scan. Make one clean surface of it.", StatusTone::Dim);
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
        ui.painter().rect_filled(bar.with_max_x(bar.left() + bar.width() * share.clamp(0.0, 1.0) as f32), 1.5, readable(t.form_primary, button, 2.5));
    }
    if let Some(m) = mesh {
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "The mesh");
        if !m.current {
            crate::themes::status_line(ui, "The scan has changed since this mesh was made. Make it again to take that in.", StatusTone::Warning);
        }
        if let Some(k) = kind(&m.settings) {
            ui_kit::value_row(ui, "Type", TYPES[k].2);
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
    fn three_kinds_of_mesh() {
        let Value::Object(mut s) = json!({ "holes": "small", "closed": false, "smooth": "light" }) else { unreachable!() };
        assert_eq!(kind(&s), Some(1));
        for (k, holes, closed) in [(0, "keep", false), (2, "small", true), (1, "small", false)] {
            set_kind(&mut s, k);
            assert_eq!((kind(&s), &s["holes"], &s["closed"], &s["smooth"]), (Some(k), &json!(holes), &json!(closed), &json!("light")));
        }
        // An agent can fill all holes without closing it.
        s.insert("holes".into(), json!("all"));
        assert_eq!((kind(&s), kind(&Settings::new())), (None, None));
        // Such a mesh has no type, where the program names them.
        s.insert("type".into(), Value::Null);
        assert_eq!(kind(&s), None);
        for (k, name) in [(1, "clean"), (0, "open"), (2, "watertight")] {
            set_kind(&mut s, k);
            assert_eq!((kind(&s), Value::Object(s.clone())), (Some(k), json!({ "type": name, "smooth": "light" })));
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
