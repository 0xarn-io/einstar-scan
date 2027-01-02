//! The loose pieces of the mesh: their list in the card "Pieces", and saving one as a file.

use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::Ui;
use serde_json::{json, Value};
use solidcraft_ui_kit::{self as ui_kit, StatusTone};

use crate::edit::Edit;
use crate::camera::V3;
use crate::Host;

/// So many are listed; the rest is noise, which Remove Loose Bits is for.
const LISTED: usize = 12;
/// What a piece can be saved as, the first unless another one is chosen.
pub const KINDS: [&str; 5] = ["3mf", "stl", "ply", "obj", "glb"];

struct Piece {
    size: V3,
    at: V3,
    triangles: u64,
}

/// What the mesh was like when the pieces were listed.
type Was = (u64, u64, u64, Option<String>);
type Listed = Result<(u64, Vec<Piece>), String>;

/// The buttons for a chosen piece, which the search finds as well: what the window calls them,
/// their names, their icons and their tips.
pub const BUTTONS: [(&str, &str, &str, &str); 2] = [
    ("save part", "Save Chosen", "export", "Saves what is chosen as a file of its own. The mesh stays as it is"),
    ("keep part", "Keep Only This", "inside", "Takes all away that is not chosen, as one step"),
];

pub struct Split {
    host: Arc<dyn Host>,
    ctx: egui::Context,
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
        Split { host, ctx, was: None, waits: false, out, back, count: 0, list: Vec::new(), row: None }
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

    /// The list. Gives a place on the piece that was pressed.
    pub fn list(&mut self, ui: &mut Ui, edit: &Edit) -> Option<V3> {
        self.follow(edit);
        let said = match self.count {
            0 => "Looking for the pieces of the mesh…".into(),
            1 => "The mesh is one piece.".into(),
            n if n as usize > self.list.len() => format!("The mesh has {} loose pieces, the largest {} here. Press one in the list or on the model to choose it.", crate::status::count(n), self.list.len()),
            n => format!("The mesh has {n} loose pieces. Press one in the list or on the model to choose it."),
        };
        ui_kit::status_line(ui, &said, StatusTone::Dim);
        let mut pressed = None;
        if self.count > 1 {
            for (k, piece) in self.list.iter().enumerate() {
                let lit = self.row == Some(k) && edit.chosen == piece.triangles;
                if ui_kit::list_picker(ui, &format!("piece {k}"), &format!("{}.  {}", k + 1, size(piece.size)), lit).clicked() {
                    self.row = Some(k);
                    pressed = Some(piece.at);
                }
            }
        }
        pressed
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
