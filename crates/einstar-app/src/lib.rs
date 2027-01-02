//! The scanner's own window, in the look of SolidCraft and built with its interface kit. The
//! program it belongs to is behind [`Host`]; this crate knows nothing of scanners.

mod add;
mod body;
mod brief;
mod calibrate;
mod camera;
mod cards;
mod chat;
mod compare;
mod compass;
mod crop;
mod dfm;
mod edit;
mod follow;
#[cfg(windows)]
mod hid;
mod hidden;
mod keys;
mod look;
mod make;
mod markdown;
mod features;
mod finish;
mod gizmo;
mod measure;
mod navigator;
mod opened;
mod outside;
mod packs;
mod pages;
mod panels;
mod pictures;
mod place;
mod prefs;
mod report;
mod rework;
mod scene;
mod sign;
mod sketch;
mod spacemouse;
mod split;
mod status;
mod start;
mod stickers;
mod tabs;
mod themes;
mod tree;
mod versions;
mod view;
mod ways;
mod window;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

pub use camera::looking_along;
pub use egui::ColorImage;
pub use packs::{is_one, ENDING};
pub use pictures::Raw;
pub use window::{known, NAME};

/// What the program tells the window.
pub struct Next {
    /// Counts changes.
    pub seq: u64,
    /// The same as the web page gets.
    pub state: Value,
    /// Pictures that are new.
    pub pictures: Vec<Raw>,
}

/// A joined model as the program keeps it: many small parts, of which few change at a time.
pub trait Mesh: Send + Sync {
    fn version(&self) -> u64;
    /// Parts belong together only while this stays the same.
    fn epoch(&self) -> u64;
    fn spacing(&self) -> f64;
    /// From its own space to the levelled one, column by column.
    fn level(&self) -> [f64; 16];
    /// Where most of it is, in the levelled space.
    fn bounds(&self) -> Option<[[f64; 3]; 2]>;
    /// Whether it is points without a surface.
    fn cloud(&self) -> bool;
    /// The parts that changed after a stamp, the latest last.
    fn since(&self, stamp: u64) -> Vec<Piece<'_>>;
    /// The stickers and tags the scan knows, in the levelled space, as the page gets them.
    fn marks(&self) -> Value {
        Value::Null
    }
}

/// Where a scan is shown beside the one that is worked on, column by column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lay {
    /// As it stands by itself.
    Alone,
    /// From its own space to that of the one that is worked on.
    On([f64; 16]),
    /// From its own space to the one all are shown in.
    In([f64; 16]),
}

/// A part of a model.
pub struct Piece<'a> {
    /// Which part it is. A new one with the same key takes its place.
    pub key: u32,
    /// Counts the changes; every part has another one.
    pub stamp: u64,
    /// The lowest and the highest step of the grid in it.
    pub span: [[u32; 3]; 2],
    /// Packed: the low 16 bits of x, y and z, in 32nds of the spacing; the direction in 8 and 8;
    /// red, green and blue; four times how well it was seen in 8 bits, then the high 8 bits of
    /// x, y and z. None when there is nothing left of this part.
    pub corners: &'a [[u32; 4]],
    /// All of its triangles, a quarter and a sixteenth of them.
    pub triangles: [&'a [[u16; 3]]; 3],
    /// Of a cloud, how many corners from the first on do for the same purpose.
    pub points: [usize; 3],
}

/// What is chosen of a model, to be drawn over it.
pub trait Chosen: Send + Sync {
    fn version(&self) -> u64;
    /// That of the model it was chosen on.
    fn epoch(&self) -> u64;
    fn patches(&self) -> Vec<Patch<'_>>;
}

/// What is chosen in one part of a model.
pub struct Patch<'a> {
    pub key: u32,
    /// The stamp of the part it was chosen on.
    pub of: u64,
    /// Counts the changes; every patch has another one.
    pub stamp: u64,
    /// Between the corners of the part.
    pub triangles: &'a [[u16; 3]],
}

/// A kind of stickers or tags the program can look for.
pub struct Marker {
    pub id: String,
    pub name: String,
    pub about: String,
    /// Looked for until someone chooses otherwise.
    pub usual: bool,
}

/// The program behind the window.
pub trait Host: Send + Sync {
    /// Waits a moment for something newer than `after`. Being asked tells the program that
    /// someone is watching, without which the lights go off.
    fn next(&self, after: u64) -> Next;
    /// Does what the web page asks for with the same words. The error says why not.
    fn send(&self, path: &str, query: &str, body: &[u8]) -> Result<(), String>;
    fn model(&self) -> Option<Arc<dyn Mesh>>;
    /// What is chosen of the mesh; None when there is no mesh that can be edited.
    fn chosen(&self) -> Option<Arc<dyn Chosen>>;
    /// What is wrong with the mesh, while `scan.edit.problems` tells that it was looked for.
    fn problems(&self) -> Value;
    /// Whether `model` may soon give that one again, so that it is worth its room on the card.
    fn keeps(&self, _epoch: u64) -> bool {
        false
    }

    /// The small pieces of the points, while `scan.stray` tells that there are some.
    fn stray(&self) -> Value {
        Value::Null
    }
    /// Where scans are kept, and their names and sizes, newest first.
    fn scans(&self) -> (PathBuf, Vec<(String, u64)>);
    /// The scans that are shown beside the one that is worked on, and where.
    fn others(&self) -> Vec<(Arc<dyn Mesh>, Lay)> {
        Vec::new()
    }
    /// Runs one of the program's commands by its name, as a person who is sure of it. Can take long.
    fn command(&self, _id: &str, _params: &Value) -> Result<Value, String> {
        Err("This program cannot do that".into())
    }
    /// What goes into a file of the model. The kind is ply, stl, obj or asc, or another of `scan.saves`;
    /// "points" is a PLY of the scanned points alone.
    fn file(&self, kind: &str) -> Result<Vec<u8>, String>;
    /// Saves the model as an OBJ with the colour photos on it, which is three files.
    fn save_photos(&self, path: &Path) -> Result<(), String>;
    /// How a check or a calibration goes and what it found, as the web page gets it.
    fn calibration(&self) -> Value;
    /// A sheet with the dots of the calibration board to print, as a PDF.
    fn board_sheet(&self) -> Vec<u8>;
    /// All kinds of stickers and tags there are. Always the same ones.
    fn markers(&self) -> Vec<Marker>;
    /// Saves a sheet of tags for printing; the numbers begin with `first`.
    fn tag_sheet(&self, size_mm: f64, first: u64, path: &Path) -> Result<(), String>;
    /// Sets what new scans begin with: the same as `scan.usual` in the state. The one that is open
    /// keeps its own.
    fn usual(&self, _what: &Value) {}
    /// What was set for good, as `keep` was last given it; Null if nothing was.
    fn kept(&self) -> Value {
        Value::Null
    }
    /// Keeps it for the next start. The error says why not.
    fn keep(&self, _settings: &Value) -> Result<(), String> {
        Ok(())
    }
    /// Whether Windows opens project files with this program since now. True only once, for the
    /// person to be told.
    fn opens_files(&self) -> bool {
        false
    }
    /// Why Windows is not told to open project files with this program, if it is not.
    fn no_files(&self) -> Option<&'static str> {
        None
    }
    /// The small picture of a saved scan, if it has one.
    fn picture(&self, _scan: &str) -> Option<ColorImage> {
        None
    }
    /// Keeps a small picture with a saved scan.
    fn keep_picture(&self, _scan: &str, _picture: &ColorImage) {}
    /// The window has taken over the graphics card's error messages; take them back.
    fn window_opened(&self);
    /// The window closes: the lights must go off. `asked` says how it was told
    /// to; None if it ends with the program.
    fn closing(&self, asked: Option<&str>);
    /// A page or an agent used the program a moment ago.
    fn shared(&self) -> bool;
    /// Nobody looks at the window, so it must not keep the lights on.
    fn away(&self, away: bool);
    /// Runs one of the program's commands that leave the scan as it is, which can take a second. The error says why not.
    fn ask(&self, _command: &str, _with: &Value) -> Result<Value, String> {
        Err("This program does not know that".into())
    }
    /// The assistant: its state, and the parts of the conversation that changed after `after`.
    /// Null when there is none.
    fn chat(&self, _after: u64) -> Value {
        Value::Null
    }
    /// What was pressed in the assistant's panel. The error says why not.
    fn chat_do(&self, _what: &str, _with: Value) -> Result<(), String> {
        Err("There is no assistant here".into())
    }
    /// A project file the program was given since this was last asked, as by a double click on it.
    fn given(&self) -> Option<PathBuf> {
        None
    }
    /// All commands the program can run, each with its `id`, `label`, `doc` and `params`.
    fn commands(&self) -> Vec<Value> {
        Vec::new()
    }
    /// The ids in a list like that which fit the words, the best first.
    fn found(&self, _all: &[Value], _words: &str) -> Vec<String> {
        Vec::new()
    }
    /// Ends the program and starts it again, to look for the scanner once more.
    fn again(&self);
}

/// The graphics card the program already uses. The window draws with the same one, so that what
/// is computed can be shown without a copy.
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

/// Opens the window and stays until it is closed. Must be called on the program's first thread.
pub fn run(host: Arc<dyn Host>, gpu: Option<Gpu>) -> Result<(), String> {
    window::run(host, gpu)
}

/// Waits until a file that is being saved is whole. No other is begun while this is held.
pub fn settle() -> impl Sized {
    window::WRITING.lock()
}

/// Says in a small window why the program cannot go on.
pub fn complain(what: &str) {
    rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title(window::NAME).set_description(what).show();
}
