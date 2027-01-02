//! A project as one file: where a new one is to go, which one to open, and the question when what
//! is in it is here already.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::{Align2, Color32, Context, FontId, Id, Rect, Stroke, StrokeKind};
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit as ui_kit;

use crate::status::size;
use crate::window::WRITING;
use crate::{Host, NAME};

/// What the name of such a file ends in.
pub const ENDING: &str = "escan";
/// How the program begins when it says that saving or opening was stopped.
const STOPPED: &str = "This was stopped";

/// What is said once it is done; None when no file was chosen.
pub type Said = Result<Option<String>, String>;

/// Whether that is such a file, as far as its name tells.
pub fn is_one(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ENDING))
}

/// A name for a file from what a person calls a scan. Windows refuses some signs.
fn named(title: &str) -> String {
    let plain: String = title.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let plain = plain.trim_matches(['.', ' ']);
    if plain.is_empty() { "Project".into() } else { plain.into() }
}

/// A file with something that is here already.
struct Known {
    file: PathBuf,
    title: String,
    /// It is a scan in no project.
    alone: bool,
}

pub struct Packs {
    host: Arc<dyn Host>,
    known: (Sender<Known>, Receiver<Known>),
    asking: Option<Known>,
    /// The file the program was given and has not opened yet.
    pub given: Option<PathBuf>,
}

impl Packs {
    pub fn new(host: Arc<dyn Host>) -> Self {
        Packs { given: host.given(), host, known: channel(), asking: None }
    }

    /// Whether a question is on the screen.
    pub fn asks(&self) -> bool {
        self.asking.is_some()
    }

    /// Asks where to, then has it saved there. `what` is the project or the scan, as the command
    /// takes it. On a thread, as copying gigabytes takes a while.
    pub fn save(&self, ctx: &Context, out: &Sender<Said>, what: Value, title: &str) {
        let (host, out, ctx, name) = (self.host.clone(), out.clone(), ctx.clone(), format!("{}.{ENDING}", named(title)));
        std::thread::spawn(move || {
            let heading = if what["scan"].is_string() { "Save the scan, with its frames and photos" } else { "Save the project, with all scans and their photos" };
            let ask = rfd::FileDialog::new().set_title(heading).set_file_name(name).add_filter(format!("{NAME} project"), &[ENDING]);
            let said = ask.save_file().map_or(Ok(None), |path| {
                let _writing = WRITING.lock();
                let mut with = what;
                // The dialog has asked already whether a file may be replaced.
                (with["path"], with["overwrite"]) = (json!(path), json!(true));
                let told = host.command("project.save_file", &with)?;
                let (file, bytes) = (told["file"].as_str().unwrap_or_default(), told["bytes"].as_f64().unwrap_or(0.0));
                Ok(Some(format!("Saved {file} ({}). Its photos show what stood around the object, too", size(bytes))))
            });
            _ = out.send(gently(said));
            ctx.request_repaint();
        });
    }

    /// Opens a file, or asks which. What is here already is opened only after a question, unless
    /// `again` says that a second one is wanted, or not.
    pub fn open(&self, ctx: &Context, out: &Sender<Said>, file: Option<PathBuf>, again: Option<bool>) {
        let (host, out, known, ctx) = (self.host.clone(), out.clone(), self.known.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let pick = || rfd::FileDialog::new().set_title("Open a project file").add_filter(format!("{NAME} project"), &[ENDING]).pick_file();
            let said = file.or_else(pick).map_or(Ok(None), |file| {
                if again.is_none() {
                    let about = host.command("project.file_info", &json!({ "path": file }))?;
                    if about["here"].is_string() {
                        let title = about["title"].as_str().unwrap_or_default().to_string();
                        _ = known.send(Known { file, title, alone: about["kind"] == "scan" });
                        return Ok(None);
                    }
                }
                let told = host.command("project.open_file", &json!({ "path": file, "again": again == Some(true) }))?;
                let title = told["title"].as_str().unwrap_or_default();
                match told["waits"].as_str() {
                    Some(why) => Err(format!("\u{201c}{title}\u{201d} is among the saved projects now, but was not opened. {why}")),
                    None => Ok(Some(format!("Opened \u{201c}{title}\u{201d}"))),
                }
            });
            _ = out.send(gently(said));
            ctx.request_repaint();
        });
    }

    /// Asks what is to be asked. Returns the file to open, and whether as a second one.
    pub fn question(&mut self, ctx: &Context) -> Option<(PathBuf, bool)> {
        if let Ok(known) = self.known.1.try_recv() {
            self.asking = Some(known);
        }
        let known = self.asking.as_ref()?;
        let what = if known.alone { "scan" } else { "project" };
        let heading = format!("This {what} is here already");
        let window = ui_kit::Confirm::new(Id::unique("known project"), "folder", &heading).actions("Open It", "Cancel", Some("Open as a Second One")).secondary_left();
        let (closed, action) = window.show(ctx, true, |ui| {
            let t = Tokens::get();
            for one in [format!("\u{201c}{}\u{201d} opens as it is here now, with everything done since the file was saved.", known.title), "A second one is as it was in the file, and takes its size on the disk again.".into()] {
                ui.add(egui::Label::new(egui::RichText::new(one).size(t.font_label).color(t.form_ink)).wrap());
            }
        });
        match action {
            ui_kit::Action::Ok => self.asking.take().map(|k| (k.file, false)),
            ui_kit::Action::Apply => self.asking.take().map(|k| (k.file, true)),
            ui_kit::Action::None if !closed => None,
            _ => {
                self.asking = None;
                None
            }
        }
    }

    /// The project file that was dropped on the window, if one was. Other files stay for others.
    pub fn dropped(ctx: &Context) -> Option<PathBuf> {
        ctx.input_mut(|i| {
            let files = &mut i.raw.dropped_files;
            let at = files.iter().position(|f| is_one(f.path()))?;
            Some(files.remove(at).path().to_path_buf())
        })
    }

    /// Says that it can be dropped here, while one is held over the window.
    pub fn hint(ctx: &Context, space: Rect) {
        if !ctx.input(|i| i.raw.hovered_files.iter().any(|f| f.path.as_deref().is_some_and(is_one))) {
            return;
        }
        let t = Tokens::get();
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("drop a project")));
        p.rect(space.shrink(4.0), 6.0, Color32::from_black_alpha(90), Stroke::new(2.0, t.form_primary), StrokeKind::Inside);
        let text = p.layout_no_wrap("Drop it to open the project".into(), FontId::proportional(t.font_heading), t.form_ink);
        let over = Align2::CENTER_CENTER.anchor_size(space.center(), text.size());
        p.rect(over.expand2(egui::vec2(18.0, 12.0)), 6.0, t.panel, Stroke::new(1.0, t.border), StrokeKind::Inside);
        p.galley(over.min, text, t.form_ink);
    }
}

/// Whoever stopped it knows, so that is no fault.
fn gently(said: Said) -> Said {
    said.or_else(|why| if why.starts_with(STOPPED) { Ok(Some(why)) } else { Err(why) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_what_windows_takes() {
        for (title, name) in [("Cup: left / right", "Cup left right"), ("  a\tb. ", "a b"), ("???", "Project"), ("Tasse größer", "Tasse größer")] {
            assert_eq!(named(title), name);
        }
        assert!(is_one(Path::new("C:/a b/Bike.ESCAN")) && !is_one(Path::new("C:/escan")) && !is_one(Path::new("a.escan.part")));
        assert_eq!(gently(Err(format!("{STOPPED}, and so on"))), Ok(Some(format!("{STOPPED}, and so on"))));
        assert!(gently(Err("The disk is full".into())).is_err());
    }
}
