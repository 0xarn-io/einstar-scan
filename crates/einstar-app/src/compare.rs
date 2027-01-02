//! The card that compares the scan with a model of how the thing should be: which file, how it
//! lies on the scan where the program cannot tell, and then how far off the scan is.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

use egui::{epaint::{Mesh, Vertex, WHITE_UV}, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Ui};
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, Segments, StatusTone};

use crate::add::{self, Places};
use crate::status::{Comparing, Found};

/// What one unit in a file can be. Without a choice it is what the file says, or else mm.
const UNITS: [&str; 5] = ["Auto", "mm", "cm", "m", "inch"];
/// So many of the places that are off are listed, and marked on the scan.
pub const LISTED: usize = 5;
/// The colours are strongest from so many times the tolerance on, as the program draws them.
const STRONGEST: f64 = 5.0;
/// From far inside to far outside, as the program draws them.
const SCALE: [(f64, [u8; 3]); 8] = [
    (-5.0, [25, 45, 140]),
    (-3.0, [65, 135, 215]),
    (-1.0, [150, 210, 240]),
    (-1.0, [206, 208, 204]),
    (1.0, [206, 208, 204]),
    (1.0, [250, 205, 120]),
    (3.0, [238, 120, 60]),
    (5.0, [165, 20, 35]),
];

pub enum Press {
    Choose,
    /// The same file once more.
    Again,
    Look(Value),
    Way(usize),
    Points,
    Undo,
    Within(f64),
    Report,
    Close,
}

pub struct Compare {
    /// The file chosen last, and where the next one comes from.
    pub file: Option<PathBuf>,
    pub chosen: (Sender<PathBuf>, Receiver<PathBuf>),
    unit: usize,
    within: f64,
    /// The tolerance is being typed.
    typing: bool,
    /// Pressed on the scan and on the model.
    pub places: Places,
}

impl Default for Compare {
    fn default() -> Self {
        Compare { file: None, chosen: channel(), unit: 0, within: 0.2, typing: false, places: Places::default() }
    }
}

fn mm(v: f64) -> String {
    format!("{v:.2} mm")
}

/// With the side it lies on. Nothing is not "-0.00".
fn to_side(v: f64) -> String {
    if v.abs() < 0.005 { mm(0.0) } else { format!("{v:+.2} mm") }
}

fn share(v: f64) -> String {
    format!("{:.1} %", v * 100.0)
}

/// What is still missing, or None if the places can be sent.
fn missing([scan, model]: &Places) -> Option<String> {
    let [scan, model] = [scan.len(), model.len()];
    if scan < add::NEEDED || model < add::NEEDED {
        return Some(format!("At least {} on each. The scan has {scan}, the model {model}.", add::NEEDED));
    }
    (scan != model).then(|| format!("The scan has {scan} and the model {model}. They need the same number."))
}

fn button(ui: &mut Ui, id: &str, label: &str, on: bool, kind: Button) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    ui.add_enabled_ui(on, |ui| ui_kit::button_at(ui, id, rect, label, kind).clicked()).inner
}

fn dim(ui: &mut Ui, text: &str) {
    ui_kit::status_line(ui, text, StatusTone::Dim);
}

/// The colours of the distances, with what they mean.
fn scale(ui: &mut Ui, within: f64) {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let bar = Rect::from_min_size(rect.min + vec2(0.0, 2.0), vec2(rect.width(), 10.0));
    let x = |v: f64| bar.left() + bar.width() * ((v / STRONGEST + 1.0) / 2.0) as f32;
    let mut mesh = Mesh::default();
    for (k, (at, [r, g, b])) in SCALE.into_iter().enumerate() {
        let color = Color32::from_rgb(r, g, b);
        mesh.vertices.extend([bar.top(), bar.bottom()].map(|y| Vertex { pos: Pos2::new(x(at), y), uv: WHITE_UV, color }));
        if k > 0 {
            let n = 2 * k as u32;
            mesh.indices.extend([n - 2, n - 1, n, n - 1, n + 1, n]);
        }
    }
    ui.painter().add(Shape::mesh(mesh));
    for (v, align, text) in [(-STRONGEST, Align2::LEFT_BOTTOM, to_side(-STRONGEST * within)), (0.0, Align2::CENTER_BOTTOM, "0".into()), (STRONGEST, Align2::RIGHT_BOTTOM, to_side(STRONGEST * within))] {
        ui.painter().text(Pos2::new(x(v), rect.bottom()), align, text, FontId::proportional(t.font_caption), t.text_dim);
    }
}

impl Compare {
    /// The state has changed: what was typed and pressed for another reference is gone.
    pub fn follow(&mut self, was: Option<&Comparing>, now: Option<&Comparing>) {
        if was.map(|c| c.id) != now.map(|c| c.id) || now.is_some_and(|c| c.found.is_some()) {
            self.places = Places::default();
        }
        if let Some(c) = now.filter(|_| !self.typing) {
            self.within = c.within;
        }
    }

    /// Another scan is open: the file stays, as the next one may be of the same thing.
    pub fn open(&self, file: &std::path::Path) -> Value {
        let mut with = json!({ "file": file, "within_mm": self.within });
        if self.unit > 0 {
            with["unit"] = json!(UNITS[self.unit]);
        }
        with
    }

    fn unit(&mut self, ui: &mut Ui) {
        ui_kit::with_row_label_tooltip(ui, "STL and OBJ files do not say their unit, and count as mm", |ui| ui_kit::row(ui, "File in", |ui| ui_kit::segmented(ui, &mut self.unit, &UNITS, Segments::default())));
    }

    /// The tolerance. Half a number is not what is meant, so it counts once it is finished.
    fn tolerance(&mut self, ui: &mut Ui) -> bool {
        let field = ui_kit::with_row_label_tooltip(ui, "So far off to either side still counts as right", |ui| ui_kit::row(ui, "Right within", |ui| ui_kit::number_field(ui, &mut self.within, 0.01..=10.0, 0.05, " mm")));
        let typing = field.has_focus() || field.dragged();
        std::mem::replace(&mut self.typing, typing) && !typing || field.changed() && !typing
    }

    /// `ready`: nothing else is being done to the scan; `shown`: what is asked about is on the screen.
    pub fn panel(&mut self, ui: &mut Ui, now: Option<&Comparing>, ready: bool, shown: bool) -> Option<Press> {
        let t = Tokens::get();
        let mut press = None;
        let Some(c) = now else {
            dim(ui, "Lays a model of how the thing should be on the scan, and shows how far off the scan is. Cut away first what is not the thing.");
            ui.add_space(t.space_6);
            self.unit(ui);
            self.tolerance(ui);
            ui.add_space(t.space_6);
            if button(ui, "choose model", "Choose the Model…", ready, Button::Primary) {
                press = Some(Press::Choose);
            }
            dim(ui, "STL, OBJ, PLY or 3MF. STEP files and SolidCraft designs need SolidCraft on this computer; without it, save them as STL or 3MF.");
            return press;
        };
        ui_kit::value_row(ui, "Model", &c.file);
        if !c.current {
            dim(ui, "The scan has changed since. Compare it again.");
            ui.add_space(t.space_6);
            if self.file.is_some() && button(ui, "again", "Compare Again", ready, Button::Primary) {
                press = Some(Press::Again);
            }
        } else if let Some(f) = &c.found {
            press = self.numbers(ui, c, f, ready);
        } else if let Some(k) = c.way() {
            dim(ui, &format!("{}Grey is the scan, blue the model. Which way is right?", c.reason()));
            let names: Vec<String> = (1..=c.ways).map(|k| k.to_string()).collect();
            let mut look = k;
            if names.len() > 1 {
                ui_kit::row(ui, "Show way", |ui| ui_kit::segmented(ui, &mut look, &names.iter().map(String::as_str).collect::<Vec<_>>(), Segments::default()));
                if look != k {
                    press = Some(Press::Look(json!({ "at": "way", "way": look })));
                }
            }
            ui.add_space(t.space_6);
            if button(ui, "right way", "This one is right", ready && shown, Button::Primary) {
                press = Some(Press::Way(k));
            }
            if button(ui, "by hand", "Not right: mark places by hand", ready, Button::Normal) {
                press = Some(Press::Look(json!({ "at": "scan" })));
            }
        } else {
            let (was, missing) = (c.side(), missing(&self.places));
            let mut side = was;
            // Why the ways did not do is known by now.
            if c.ways == 0 && !c.reason().is_empty() {
                dim(ui, c.reason().trim_end());
            }
            ui_kit::row(ui, "Show", |ui| ui_kit::segmented(ui, &mut side, &["Scan", "Model"], Segments::default()));
            if side != was {
                press = Some(Press::Look(json!({ "at": if side == 0 { "scan" } else { "reference" } })));
            }
            dim(ui, "Press the same places on both, in the same order. Corners and holes far from each other are best.");
            dim(ui, missing.as_deref().unwrap_or("Ready. More places make it surer."));
            ui.add_space(t.space_6);
            if button(ui, "fit places", "Lay it there", ready && missing.is_none(), Button::Primary) {
                press = Some(Press::Points);
            }
            if button(ui, "undo place", "Take the last place back", shown && !self.places[was].is_empty(), Button::Normal) {
                press = Some(Press::Undo);
            }
            if c.ways > 0 && button(ui, "to ways", "Back to the ways it fits", ready, Button::Normal) {
                press = Some(Press::Look(json!({ "at": "way", "way": 0 })));
            }
        }
        // The toolbar has these too, and the numbers need the room.
        if c.found.is_some() && c.current {
            return press;
        }
        ui.add_space(t.space_6);
        // A wrong unit is the first thing to set right when it does not fit.
        self.unit(ui);
        if button(ui, "choose model", "Another Model…", ready, Button::Normal) {
            press = Some(Press::Choose);
        }
        if button(ui, "close compare", "Close", true, Button::Normal) {
            press = Some(Press::Close);
        }
        press
    }

    fn numbers(&mut self, ui: &mut Ui, c: &Comparing, f: &Found, ready: bool) -> Option<Press> {
        let t = Tokens::get();
        let mut press = None;
        if self.tolerance(ui) && self.within != c.within {
            press = Some(Press::Within(self.within));
        }
        for (label, value, tip) in [
            ("Within that", share(f.within), "Of the scanned points that were compared"),
            ("Half closer than", mm(f.half), "Half of the scanned points are closer to the model than this"),
            ("95 % closer than", mm(f.most), "All but the worst twentieth are closer to the model than this"),
            ("Furthest outside", to_side(f.outside), "Where there is most too much"),
            ("Furthest inside", to_side(f.inside), "Where most is missing"),
            ("Model scanned", share(f.seen), "What was not scanned was not checked"),
        ] {
            ui_kit::value_row(ui, label, &value).backing_on_hover_text(tip);
        }
        if f.beyond >= 0.0005 {
            ui_kit::value_row(ui, "Not compared", &share(f.beyond)).backing_on_hover_text("This much of the scan has nothing of the model near it. It is dark on the scan, and in none of the numbers");
        }
        ui.add_space(t.space_6);
        scale(ui, c.within);
        if f.count > 0 {
            ui.add_space(t.space_6);
            ui_kit::section_heading(ui, &if f.count > LISTED { format!("Places beyond that, {LISTED} of {}", f.count) } else { "Places beyond that".into() });
            for (k, (off, across, ..)) in f.places.iter().take(LISTED).enumerate() {
                ui_kit::value_row(ui, &format!("{}   {}", k + 1, to_side(*off)), &format!("{across:.0} mm across")).backing_on_hover_text("The number is on the scan, where it is furthest off");
            }
        }
        if let Some(note) = &c.note {
            dim(ui, &format!("{note}."));
        }
        dim(ui, "The model lies where most of it fits best. Of something scanned mostly from one side, an even error can stay hidden.");
        ui.add_space(t.space_6);
        if button(ui, "save report", "Save Report…", ready, Button::Primary) {
            press = Some(Press::Report);
        }
        press
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_numbers_with_their_side() {
        assert_eq!((to_side(0.987), to_side(-0.5), to_side(-0.001), share(0.9684)), ("+0.99 mm".into(), "-0.50 mm".into(), "0.00 mm".into(), "96.8 %".into()));
    }

    #[test]
    fn places_are_kept_for_one_reference_only() {
        let at = |id: u64, done: bool| Comparing { id, found: done.then(Found::default), within: 0.3, ..Default::default() };
        let mut c = Compare { places: [vec![[1.0; 3]], vec![]], ..Default::default() };
        c.follow(Some(&at(1, false)), Some(&at(1, false)));
        assert!(c.places[0].len() == 1 && c.within == 0.3);
        c.follow(Some(&at(1, false)), Some(&at(2, false)));
        assert!(c.places[0].is_empty());
        assert!(missing(&[vec![[0.0; 3]; 3], vec![[0.0; 3]; 2]]).is_some_and(|m| m.contains("the model 2")));
        assert!(missing(&[vec![[0.0; 3]; 3], vec![[0.0; 3]; 3]]).is_none());
    }

    #[test]
    fn a_file_goes_with_its_unit_only_when_one_was_chosen() {
        let mut c = Compare::default();
        assert!(c.open("a.stl".as_ref()).get("unit").is_none());
        c.unit = 4;
        assert_eq!(c.open("a.stl".as_ref()), json!({ "file": "a.stl", "within_mm": 0.2, "unit": "inch" }));
    }
}
