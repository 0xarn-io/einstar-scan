//! The scanner's own window, in the look of SolidCraft and built with its interface kit. The
//! program it belongs to is behind [`Host`]; this crate knows nothing of scanners.

mod calibrate;
mod camera;
mod compass;
mod follow;
mod look;
mod pictures;
mod scene;
mod status;
mod stickers;
mod view;
mod window;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

pub use pictures::Raw;

/// What the program tells the window.
pub struct Next {
    /// Counts changes.
    pub seq: u64,
    /// The same as the web page gets.
    pub state: Value,
    /// Pictures that are new.
    pub pictures: Vec<Raw>,
}

/// A joined model as the program keeps it.
pub trait Mesh: Send + Sync {
    fn version(&self) -> u64;
    fn spacing(&self) -> f64;
    /// From its own space to the levelled one, column by column.
    fn level(&self) -> [f64; 16];
    /// Packed: x, y and z in 16 bits each, in 32nds of the spacing; the direction in 8 and 8;
    /// red, green and blue; four times how well it was seen.
    fn corners(&self) -> &[[u32; 4]];
    fn triangles(&self) -> &[[u32; 3]];
    /// The stickers and tags the scan knows, in the levelled space, as the page gets them.
    fn marks(&self) -> Value {
        Value::Null
    }
}

/// A kind of stickers or tags the program can look for.
pub struct Marker {
    pub id: String,
    pub name: String,
    pub about: String,
}

/// The program behind the window.
pub trait Host: Send + Sync {
    /// Waits a moment for something newer than `after`. Being asked tells the program that
    /// someone is watching, without which the lights go off.
    fn next(&self, after: u64) -> Next;
    /// Does what the web page asks for with the same words. The error says why not.
    fn send(&self, path: &str, query: &str, body: &[u8]) -> Result<(), String>;
    fn model(&self) -> Option<Arc<dyn Mesh>>;
    /// Where scans are kept, and their names and sizes, newest first.
    fn scans(&self) -> (PathBuf, Vec<(String, u64)>);
    /// What goes into a file of the model. The kind is ply, stl or obj.
    fn file(&self, kind: &str) -> Result<Vec<u8>, String>;
    /// How a check or a calibration goes and what it found, as the web page gets it.
    fn calibration(&self) -> Value;
    /// A sheet with the dots of the calibration board to print, as a PDF.
    fn board_sheet(&self) -> Vec<u8>;
    /// All kinds of stickers and tags there are. Always the same ones.
    fn markers(&self) -> Vec<Marker>;
    /// Saves a sheet of tags for printing; the numbers begin with `first`.
    fn tag_sheet(&self, size_mm: f64, first: u64, path: &Path) -> Result<(), String>;
    /// The window has taken over the graphics card's error messages; take them back.
    fn window_opened(&self);
    /// The window closes: the lights must go off.
    fn closing(&self);
    /// A page or an agent used the program a moment ago.
    fn shared(&self) -> bool;
    /// Nobody looks at the window, so it must not keep the lights on.
    fn away(&self, away: bool);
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
