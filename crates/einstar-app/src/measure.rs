//! The card that measures: between two points, the whole model, and where a flat plane cuts it.

use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, FontId, Pos2, Sense, Shape, Stroke, StrokeKind, Ui};
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, Segments, Slider, StatusTone};

use crate::camera::{length, V3};
use crate::status::Scan;
use crate::view::View;
use crate::Host;

const AXES: [&str; 3] = ["x", "y", "z"];
/// More points than this cannot be told apart on a screen.
const DRAWN: usize = 6000;

/// Which model, and for a cut across which axis and where.
type Asked = (u64, Option<(usize, f64)>);

struct Facts {
    low: V3,
    size: V3,
    surface: f64,
    volume: Option<f64>,
}

struct Section {
    axis: usize,
    at: f64,
    /// Width and height; None where the plane misses the model.
    size: Option<[f64; 2]>,
    length: f64,
    area: Option<f64>,
    /// The model that was shown, and the one that was cut: the mesh, where that shows only points.
    of: [u64; 2],
    lines: Vec<Vec<V3>>,
}

#[derive(Default)]
pub struct Measure {
    /// 0 is none, then x, y and z.
    axis: usize,
    at: [Option<f64>; 3],
    facts: Option<Facts>,
    section: Option<Section>,
    /// What was asked for last, for the facts and for the cut, and whether the answer is still to come.
    asked: [Option<Asked>; 2],
    waits: [bool; 2],
    /// Why there is no answer.
    why: [Option<String>; 2],
    /// When it is asked again after that.
    again: f64,
    answers: Option<(Sender<(Asked, Result<Value, String>)>, Receiver<(Asked, Result<Value, String>)>)>,
}

fn numbers<const N: usize>(v: &Value) -> Option<[f64; N]> {
    v.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?.try_into().ok()
}

fn facts(v: &Value) -> Option<Facts> {
    Some(Facts { low: numbers(&v["low_mm"])?, size: numbers(&v["size_mm"])?, surface: v["surface_mm2"].as_f64()?, volume: v["volume_mm3"].as_f64() })
}

fn section(v: &Value, shown: u64, (axis, at): (usize, f64)) -> Option<Section> {
    let lines = v["outline"].as_array()?.iter().map(|l| l.as_array().into_iter().flatten().filter_map(numbers).collect()).collect();
    Some(Section { axis, at, size: numbers(&v["size_mm"]), length: v["length_mm"].as_f64()?, area: v["area_mm2"].as_f64(), of: [shown, v["version"].as_u64()?], lines })
}

/// An area in words, in cm² unless it is small.
fn flat(mm2: f64) -> String {
    if mm2 < 100.0 { format!("{mm2:.1} mm²") } else { format!("{:.1} cm²", mm2 / 100.0) }
}

fn inside(mm3: f64) -> String {
    if mm3 < 1000.0 { format!("{mm3:.0} mm³") } else { format!("{:.1} cm³", mm3 / 1000.0) }
}

/// Every so many points of a line, and its last one, so that all lines have few enough together.
fn fewer<T: Copy>(line: &[T], all: usize) -> impl Iterator<Item = T> + '_ {
    let every = all.div_ceil(DRAWN).max(1);
    line.iter().step_by(every).chain(line.last().filter(|_| (line.len() - 1) % every != 0)).copied()
}

impl Measure {
    /// Another scan: nothing that was found holds for it.
    pub fn forget(&mut self) {
        *self = Measure { answers: self.answers.take(), waits: self.waits, axis: self.axis, ..Default::default() };
    }

    /// Takes what was found, and asks for what is to be known now of this model.
    pub fn follow(&mut self, host: &Arc<dyn Host>, ctx: &egui::Context, version: u64) {
        while let Some((asked, answer)) = self.answers.as_ref().and_then(|a| a.1.try_recv().ok()) {
            let k = usize::from(asked.1.is_some());
            self.waits[k] = false;
            // Of a scan before this one.
            if self.asked[k] != Some(asked) {
                continue;
            }
            self.why[k] = answer.as_ref().err().cloned();
            if answer.is_err() {
                // It may only be busy.
                self.asked[k] = None;
                self.again = ctx.input(|i| i.time) + 2.0;
                ctx.request_repaint_after(std::time::Duration::from_secs(2));
            }
            let v = answer.unwrap_or_default();
            match asked.1 {
                None => self.facts = facts(&v),
                Some(cut) => self.section = section(&v, asked.0, cut),
            }
        }
        let cut = self.axis.checked_sub(1).and_then(|axis| Some((axis, self.place(axis)?)));
        for (k, wanted) in [Some((version, None)), cut.map(|c| (version, Some(c)))].into_iter().enumerate() {
            let Some(wanted) = wanted else { continue };
            if self.waits[k] || self.asked[k] == Some(wanted) || self.why[k].is_some() && ctx.input(|i| i.time) < self.again {
                continue;
            }
            (self.asked[k], self.waits[k]) = (Some(wanted), true);
            let out = self.answers.get_or_insert_with(channel).0.clone();
            let (host, ctx) = (host.clone(), ctx.clone());
            std::thread::spawn(move || {
                let answer = match wanted.1 {
                    None => host.ask("model.check", &json!({})),
                    Some((axis, at)) => host.ask("model.section", &json!({ "axis": AXES[axis], "at_mm": at, "outline": true })),
                };
                let _unused = out.send((wanted, answer));
                ctx.request_repaint();
            });
        }
    }

    /// Which axis it is cut across, from 0.
    pub fn axis(&self) -> Option<usize> {
        self.axis.checked_sub(1)
    }

    /// Cuts across "across x" or another; the same once more ends it.
    pub fn across(&mut self, which: &str) {
        let axis = AXES.iter().position(|a| which.ends_with(a)).map_or(0, |k| k + 1);
        self.axis = if self.axis == axis { 0 } else { axis };
    }

    /// There is an outline to save.
    pub fn ready(&self) -> bool {
        self.section.as_ref().is_some_and(|s| s.axis + 1 == self.axis && s.size.is_some())
    }

    /// Where it is cut across this axis: in the middle until another place is chosen.
    fn place(&self, axis: usize) -> Option<f64> {
        let f = self.facts.as_ref()?;
        let (low, high) = (f.low[axis], f.low[axis] + f.size[axis]);
        // Short of the very ends, where there is nothing to cut.
        let least = (f.size[axis] * 0.001).min(0.01);
        Some((self.at[axis].unwrap_or((low + high) / 2.0).clamp(low + least, high - least) * 100.0).round() / 100.0)
    }

    /// Writes the cut that is shown as a drawing.
    pub fn save(&self) -> Option<(String, impl FnOnce(&dyn Host, &Path) -> Result<(), String> + Send + use<>)> {
        // What is drawn, though the slider may be somewhere else by now.
        let s = self.section.as_ref().filter(|s| s.axis + 1 == self.axis)?;
        let (name, at, version) = (AXES[s.axis], s.at, s.of[1]);
        Some((format!("{name} {at}"), move |host: &dyn Host, path: &Path| {
            // The file dialog has asked already whether a file may be replaced.
            host.ask("model.save_section", &json!({ "axis": name, "at_mm": at, "version": version, "path": path, "overwrite": true })).map(|_| ())
        }))
    }

    /// Shows the card. `in_hand`: a press on the model is a point; `mesh`: that is what is shown.
    /// True if the cut is to be saved.
    pub fn panel(&mut self, ui: &mut Ui, between: Option<V3>, scan: &Scan, in_hand: bool, mesh: bool, can_save: bool) -> bool {
        let t = Tokens::get();
        match between {
            None => {
                ui_kit::status_line(ui, if in_hand { "Press two points of the model for the distance between them." } else { "For the distance between two points, press Two Points first." }, StatusTone::Dim);
            }
            Some(d) => {
                ui_kit::value_row(ui, "Distance", &format!("{:.2} mm", length(d)));
            }
        }
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "The model");
        if scan.on {
            ui_kit::status_line(ui, "Pause the scan to measure all of it.", StatusTone::Dim);
            return false;
        }
        match &self.facts {
            Some(f) => {
                ui_kit::value_row(ui, "Size, mm", &format!("{:.1} × {:.1} × {:.1}", f.size[0], f.size[1], f.size[2])).backing_on_hover_text("Along x, y and up");
                if f.surface > 0.0 {
                    ui_kit::value_row(ui, "Surface", &flat(f.surface));
                    let volume = f.volume.map_or("not closed".to_string(), inside);
                    ui_kit::value_row(ui, "Volume", &volume).backing_on_hover_text(if f.volume.is_some() { "The space inside" } else { "The surface has holes, so it has no inside. Make Mesh in Processing makes one that has, with \"Closed\" on" });
                }
                if scan.table && !scan.no_table {
                    ui_kit::status_line(ui, if mesh { "The table counts, too. To measure only the object, hide it in Processing and make the mesh again." } else { "The table counts, too. To measure only the object, hide it in Processing." }, StatusTone::Dim);
                }
            }
            None => {
                let (text, tone) = self.why[0].as_ref().map_or(("Measuring…", StatusTone::Dim), |why| (why, StatusTone::Warning));
                crate::themes::status_line(ui, text, tone);
                return false;
            }
        }
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "Cross-section");
        ui_kit::with_row_label_tooltip(ui, "Cuts the model with a flat plane and shows the outline there. The model stays whole", |ui| {
            ui_kit::row(ui, "Across", |ui| ui_kit::segmented(ui, &mut self.axis, &["Off", "X", "Y", "Z"], Segments::default()))
        });
        let Some((axis, mut at)) = self.axis.checked_sub(1).and_then(|axis| Some((axis, self.place(axis)?))) else { return false };
        let Some(range) = self.facts.as_ref().map(|f| f.low[axis]..=f.low[axis] + f.size[axis]) else { return false };
        let moved = ui_kit::row(ui, "At", |ui| ui_kit::slider(ui, &mut at, range, Slider { format: |v| format!("{v:.1}"), ..Default::default() })).changed();
        if moved {
            self.at[axis] = Some(at);
        }
        let Some(s) = self.section.as_ref().filter(|s| s.axis == axis) else {
            let (text, tone) = self.why[1].as_ref().map_or(("Cutting…", StatusTone::Dim), |why| (why, StatusTone::Warning));
            crate::themes::status_line(ui, text, tone);
            return false;
        };
        let Some(size) = s.size else {
            ui_kit::status_line(ui, "There is nothing to cut here.", StatusTone::Dim);
            return false;
        };
        ui.add_space(t.space_6);
        s.drawing(ui);
        ui.add_space(t.space_6);
        ui_kit::value_row(ui, "Size, mm", &format!("{:.2} × {:.2}", size[0], size[1]));
        ui_kit::value_row(ui, "Around", &format!("{:.1} mm", s.length)).backing_on_hover_text("The length of all its lines");
        ui_kit::value_row(ui, "Area", &s.area.map_or("not closed".to_string(), flat)).backing_on_hover_text("What the outline encloses, without the holes in it");
        ui.add_space(t.space_6);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        let pressed = ui.add_enabled_ui(can_save, |ui| ui_kit::button_at(ui, "save section", rect, "Save as DXF…", Button::Normal).backing_on_hover_text("A drawing in mm, for CAD programs").clicked());
        pressed.inner
    }

    /// The outline where it is on the model, and how the plane lies.
    pub fn marks(&self, p: &egui::Painter, view: &View, shown: Option<u64>) {
        let (Some(s), Some(f)) = (self.section.as_ref().filter(|s| s.axis + 1 == self.axis && Some(s.of[0]) == shown), &self.facts) else { return };
        let blue = Tokens::get().form_primary;
        let [a, b] = [(s.axis + 1) % 3, (s.axis + 2) % 3];
        let corner = |u: f64, v: f64| {
            let mut c = [s.at; 3];
            (c[a], c[b]) = (f.low[a] + f.size[a] * u, f.low[b] + f.size[b] * v);
            view.on_screen(c)
        };
        let plane: Vec<Pos2> = [(-0.05, -0.05), (1.05, -0.05), (1.05, 1.05), (-0.05, 1.05)].iter().filter_map(|c| corner(c.0, c.1)).collect();
        if plane.len() == 4 {
            p.add(Shape::convex_polygon(plane, blue.gamma_multiply(0.07), Stroke::new(1.0, blue.gamma_multiply(0.45))));
        }
        let all = s.lines.iter().map(Vec::len).sum();
        for line in &s.lines {
            let at: Vec<Pos2> = fewer(line, all).filter_map(|c| view.on_screen(c)).collect();
            p.add(Shape::line(at.clone(), Stroke::new(4.0, Color32::from_black_alpha(70))));
            p.add(Shape::line(at, Stroke::new(2.0, blue)));
        }
    }
}

impl Section {
    /// The outline alone, flat, with its width and height.
    fn drawing(&self, ui: &mut Ui) {
        let t = Tokens::get();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 130.0), Sense::hover());
        let p = ui.painter().with_clip_rect(rect);
        p.rect(rect, t.radius_md, t.text.gamma_multiply(0.04), Stroke::new(1.0, t.border), StrokeKind::Inside);
        // Seen from the right, from the front and from above.
        let [a, b] = [[1, 2], [0, 2], [0, 1]][self.axis];
        let points = || self.lines.iter().flatten();
        let side = |k: usize| points().fold([f64::MAX, f64::MIN], |[low, high], c| [low.min(c[k]), high.max(c[k])]);
        let ([left, right], [low, high]) = (side(a), side(b));
        let room = rect.shrink(12.0);
        let scale = (f64::from(room.width()) / (right - left).max(1e-6)).min(f64::from(room.height()) / (high - low).max(1e-6));
        let middle = [(left + right) / 2.0, (low + high) / 2.0];
        let place = |c: V3| pos2(room.center().x + ((c[a] - middle[0]) * scale) as f32, room.center().y - ((c[b] - middle[1]) * scale) as f32);
        let all = self.lines.iter().map(Vec::len).sum();
        for line in &self.lines {
            p.add(Shape::line(fewer(line, all).map(place).collect(), Stroke::new(1.5, t.form_primary)));
        }
        let axis = |text: &str, at: Pos2, align| p.text(at, align, text, FontId::proportional(t.font_caption), t.text_dim);
        axis(AXES[a], rect.right_bottom() - vec2(7.0, 4.0), Align2::RIGHT_BOTTOM);
        axis(AXES[b], rect.left_top() + vec2(7.0, 4.0), Align2::LEFT_TOP);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_sizes_in_fitting_units() {
        assert_eq!((flat(52.04), flat(1234.0), inside(900.4), inside(23_000.0)), ("52.0 mm²".into(), "12.3 cm²".into(), "900 mm³".into(), "23.0 cm³".into()));
    }

    #[test]
    fn thins_out_long_lines_and_keeps_their_ends() {
        let line: Vec<usize> = (0..20_001).collect();
        let few: Vec<usize> = fewer(&line, line.len()).collect();
        assert!(few.len() <= DRAWN && few[0] == 0 && few[few.len() - 1] == 20_000);
        assert_eq!(fewer(&[1, 2, 3], 3).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(fewer::<usize>(&[], 3).count(), 0);
    }

    #[test]
    fn cuts_in_the_middle_and_never_beside_it() {
        let mut m = Measure { facts: facts(&json!({ "low_mm": [-10, 0, 0], "size_mm": [40, 20, 8], "surface_mm2": 5, "volume_mm3": null })), ..Default::default() };
        assert_eq!((m.place(0), m.place(2)), (Some(10.0), Some(4.0)));
        m.at[0] = Some(99.0);
        assert_eq!(m.place(0), Some(29.99));
        m.axis = 1;
        m.forget();
        assert_eq!((m.place(0), m.axis), (None, 1));
    }

    #[test]
    fn reads_what_was_cut() {
        let v = json!({ "version": 7, "lines": 1, "open_lines": 0, "length_mm": 12, "size_mm": [4, 2], "area_mm2": 8, "outline": [[[0, 0, 3], [4, 0, 3], [4, 2, 3], [0, 0, 3]]] });
        let s = section(&v, 6, (2, 3.0)).unwrap();
        assert_eq!(s.of, [6, 7]);
        assert_eq!((s.size, s.area, s.lines[0].len(), s.lines[0][1]), (Some([4.0, 2.0]), Some(8.0), 4, [4.0, 0.0, 3.0]));
        let none = section(&json!({ "version": 7, "lines": 0, "length_mm": 0, "size_mm": null, "area_mm2": null, "outline": [] }), 7, (2, 3.0)).unwrap();
        assert!(none.size.is_none() && none.lines.is_empty());
    }
}
