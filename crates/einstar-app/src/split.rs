//! The loose pieces of the mesh: their list in the card "Edit mesh", and saving one as a file.

use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::Ui;
use serde_json::{json, Value};
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, StatusTone};

use crate::edit::{pair, Edit};
use crate::camera::V3;
use crate::Host;

/// So many are listed; the rest is noise, which Small Pieces is for.
const LISTED: usize = 12;
/// What a piece can be saved as, the first unless another one is chosen.
pub const KINDS: [&str; 5] = ["3mf", "stl", "ply", "obj", "glb"];

/// The buttons of this part of the card that the search finds as well: what the window calls them,
/// their names, their icons and their tips.
pub const BUTTONS: [(&str, &str, &str, &str); 3] = [
    ("split", "Split into Pieces", "piece", "Lists the pieces that do not hang together, with their size, to save each as a file or to keep only one"),
    ("save part", "Save Chosen Part", "export", "Saves what is chosen as a file of its own. The mesh stays as it is"),
    ("keep part", "Keep Only the Chosen Part", "inside", "Takes all away that is not chosen, as one step"),
];

struct Piece {
    size: V3,
    at: V3,
    triangles: u64,
}

/// What the mesh was like when the pieces were listed.
type Was = (u64, u64, u64, Option<String>);
type Listed = Result<(u64, Vec<Piece>), String>;

pub enum Press {
    /// Chooses the piece at this place.
    Choose(V3),
    Save,
    Keep,
}

pub struct Split {
    host: Arc<dyn Host>,
    ctx: egui::Context,
    open: bool,
    /// Opened from elsewhere, so the card has to scroll to it.
    seek: bool,
    /// What was asked for last, and whether the answer is there.
    was: Option<Was>,
    waits: bool,
    out: Sender<Listed>,
    back: Receiver<Listed>,
    count: u64,
    list: Vec<Piece>,
    /// The row that was pressed last.
    row: Option<usize>,
}

fn read(v: &Value) -> (u64, Vec<Piece>) {
    let three = |v: &Value| Some([v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?]);
    let one = |v: &Value| Some(Piece { size: three(&v["size_mm"])?, at: three(&v["at"])?, triangles: v["triangles"].as_u64()? });
    (v["pieces"].as_u64().unwrap_or(0), v["list"].as_array().into_iter().flatten().filter_map(one).collect())
}

fn size(s: V3) -> String {
    let places = if s.iter().any(|v| *v >= 100.0) { 0 } else { 1 };
    format!("{:.places$} × {:.places$} × {:.places$} mm", s[0], s[1], s[2])
}

impl Split {
    pub fn new(host: Arc<dyn Host>, ctx: egui::Context) -> Self {
        let (out, back) = channel();
        Split { host, ctx, open: false, seek: false, was: None, waits: false, out, back, count: 0, list: Vec::new(), row: None }
    }

    /// Has them listed anew when the mesh or the choice is another one than then.
    fn follow(&mut self, edit: &Edit) {
        while let Ok(listed) = self.back.try_recv() {
            self.waits = false;
            match listed {
                Ok((count, list)) => {
                    if list.len() != self.list.len() {
                        self.row = None;
                    }
                    (self.count, self.list) = (count, list);
                }
                Err(_) => (self.count, self.list, self.row) = (0, Vec::new(), None),
            }
        }
        let now = (edit.version, edit.done, edit.undone, edit.undo.clone());
        if self.waits || edit.busy || self.was.as_ref() == Some(&now) {
            return;
        }
        (self.was, self.waits) = (Some(now), true);
        let (host, ctx, out) = (self.host.clone(), self.ctx.clone(), self.out.clone());
        std::thread::spawn(move || {
            let _unused = out.send(host.ask("mesh.pieces", &json!({ "most": LISTED })).map(|v| read(&v)));
            ctx.request_repaint();
        });
    }

    pub fn panel(&mut self, ui: &mut Ui, edit: &Edit) -> Option<Press> {
        let mut press = None;
        let top = ui.cursor().top();
        ui_kit::section_heading(ui, "Pieces");
        if self.open {
            self.follow(edit);
            let said = match self.count {
                0 => "Looking for the pieces…".into(),
                1 => "The mesh is one piece.".into(),
                n if n as usize > self.list.len() => format!("{} loose pieces, the largest {} here. Press one to choose it.", crate::status::count(n), self.list.len()),
                n => format!("{n} loose pieces. Press one to choose it."),
            };
            ui_kit::status_line(ui, &said, StatusTone::Dim);
            if self.count > 1 {
                for (k, piece) in self.list.iter().enumerate() {
                    let lit = self.row == Some(k) && edit.chosen == piece.triangles;
                    if ui_kit::list_picker(ui, &format!("piece {k}"), &format!("{}.  {}", k + 1, size(piece.size)), lit).clicked() {
                        self.row = Some(k);
                        press = Some(Press::Choose(piece.at));
                    }
                }
            }
        }
        let some = edit.chosen > 0;
        let save = ("save part", "Save chosen…", some, Button::Normal, BUTTONS[1].3);
        let keep = ("keep part", "Keep only this", some, Button::Normal, BUTTONS[2].3);
        match pair(ui, [save, keep]) {
            Some(0) => press = Some(Press::Save),
            Some(_) => press = Some(Press::Keep),
            None => {}
        }
        let (label, tip) = if self.open { ("Hide the pieces", "") } else { ("Split into pieces", BUTTONS[0].3) };
        if ui_kit::button(ui, label, Button::Normal).backing_on_hover_text(tip).clicked() {
            self.show(!self.open);
            self.seek = false;
        }
        // Until the list is there, as it makes the card longer.
        if self.seek {
            ui.scroll_to_rect(ui.min_rect().with_min_y(top), Some(egui::Align::Min));
            self.seek = self.waits || self.was.is_none();
        }
        press
    }

    #[cfg(test)]
    pub fn open(&self) -> bool {
        self.open
    }

    /// Lists the pieces, or hides the list.
    pub fn show(&mut self, open: bool) {
        (self.open, self.seek, self.was, self.row) = (open, open, None, None);
        (self.count, self.list) = (0, Vec::new());
    }
}

/// Saves what is chosen as the kind of file the name ends in.
pub fn save(host: &dyn Host, path: &Path) -> Result<(), String> {
    let kind = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !KINDS.contains(&kind.as_str()) {
        return Err(format!("The name has to end in one of these: {}", KINDS.map(|k| format!(".{k}")).join(", ")));
    }
    // The dialog has asked about a file that is there already.
    host.ask("mesh.save_chosen", &json!({ "format": kind, "path": path, "overwrite": true })).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_are_read_and_told() {
        let (count, list) = read(&json!({ "pieces": 40, "list": [{ "size_mm": [43.89, 80.7, 123.4], "at": [1, 2, 3], "triangles": 7 }, { "size_mm": [1, 2] }] }));
        assert_eq!((count, list.len(), list[0].at, list[0].triangles), (40, 1, [1.0, 2.0, 3.0], 7));
        assert_eq!((size(list[0].size), size([1.0, 2.25, 9.96])), ("44 × 81 × 123 mm".into(), "1.0 × 2.2 × 10.0 mm".into()));
    }
}
