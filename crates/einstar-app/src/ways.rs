//! The way on from what could not be done: the buttons beside the message that says so.

use std::path::PathBuf;

use serde_json::Value;
use solidcraft_ui_kit::toast::Action;

use crate::status::Status;

/// Something that was asked for and can be begun again.
#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    /// One of the window's own commands.
    Act(String),
    /// A word to the program.
    Send(String, String, Vec<u8>),
    /// Commands, one after the other.
    Steps(Vec<(&'static str, Value)>),
    /// What is to be saved as a file, and its title.
    Save(Value, String),
    /// A project file, or one that is yet to be chosen.
    Open(Option<PathBuf>, Option<bool>),
    Pack { cad: bool, photos: bool },
}

/// What a button beside a message does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Again,
    /// The page of Windows that shows what fills the disk.
    Space,
    /// Where the scans are.
    Folder,
    Save,
    Exstar,
    Mesh,
}

impl Way {
    pub fn label(self) -> &'static str {
        match self {
            Way::Again => "Try Again",
            Way::Space => "Free Up Space\u{2026}",
            Way::Folder => "Open Folder",
            Way::Save => "Save Model\u{2026}",
            Way::Exstar => "Save Again\u{2026}",
            Way::Mesh => "Make Mesh",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Way::Again => "Does the same once more; for a file you can choose another place",
            Way::Space => "Opens the page of Windows that shows what takes room on the disk",
            Way::Folder => "Shows the folder with the scans",
            Way::Save => "Saves the model as a file, where you choose, such as on another disk",
            Way::Exstar => "Asks anew where the EXStar project is to go",
            Way::Mesh => "Makes a mesh of the scan as it is now",
        }
    }
}

/// Words that open something else, and with that leave the scan there is.
pub fn leaves(path: &str) -> bool {
    matches!(path, "/open" | "/exstar/open" | "/exstar/show")
}

/// What helps with this message, the best first. `again`: what it is about can be begun again.
pub fn of(text: &str, s: &Status, again: bool) -> Vec<Way> {
    // What is said for the case that it is full says nothing about this one.
    let fact = text.split("If the disk is full").next().unwrap_or_default();
    let part = text.contains("is not whole on the disk");
    let full = fact.to_lowercase().contains("disk is full") || fact.contains("enough room on the disk");
    // What the disk refuses of the open scan; that is tried again by itself.
    let scan = part || s.scan.unwritten.as_deref() == Some(text) || s.scan.mesh_unsaved && text.contains("does not take the mesh") || text.starts_with("This scan cannot be saved");
    let mut all = Vec::new();
    if again {
        all.push(if text.to_lowercase().contains("make the mesh first") { Way::Mesh } else { Way::Again });
    }
    // That was tried beside the other work, long after the press.
    if text.starts_with("Could not save for EXStar") {
        all.push(Way::Exstar);
    }
    if scan && !full {
        all.push(Way::Folder);
    }
    if full {
        all.push(Way::Space);
    }
    if scan && s.scan.model.is_some_and(|m| m.corners > 0) {
        all.push(Way::Save);
    }
    all
}

/// How these are shown: the first one is the main one.
pub fn buttons(all: &[Way]) -> Vec<(&'static str, Action)> {
    all.iter().enumerate().map(|(n, way)| (way.label(), if n == 0 { Action::Primary } else { Action::Secondary })).collect()
}

/// Why a file could not be written, and what to do.
pub fn unwritten(path: &std::path::Path, e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    let why = match e.kind() {
        StorageFull => "the disk is full. Free some space, or choose another place",
        // Sharing violations of Windows have no kind of their own.
        _ if matches!(e.raw_os_error(), Some(32 | 33)) && cfg!(windows) => "another program has this file open. Close it there, or choose another name",
        PermissionDenied | ReadOnlyFilesystem => "this place does not let it be written. Choose another one",
        NotFound => "this folder is not there any more. Choose another one",
        _ => return format!("Could not save {}: {e}", path.display()),
    };
    format!("Could not save {}: {why} ({e})", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_has_the_way_on_beside_it() {
        let full = "The disk is full. Free some space: your last change is then saved by itself. Do not close the program before that";
        let of = |text: &str, scan: Value, again| of(text, &Status::read(&serde_json::json!({ "scan": scan })), again);
        let model = serde_json::json!({ "version": 1, "corners": 9, "triangles": 9 });
        assert_eq!(of(full, serde_json::json!({ "unwritten": full, "model": model }), false), [Way::Space, Way::Save]);
        let locked = "Your last change cannot be saved (another program has the file open). It tries again by itself. Do not close the program";
        assert_eq!(of(locked, serde_json::json!({ "unwritten": locked, "model": model }), false), [Way::Folder, Way::Save]);
        let mesh = "The disk does not take the mesh (the disk is full). It is saved by itself once the disk takes it";
        assert_eq!(of(mesh, serde_json::json!({ "mesh_unsaved": true, "model": model }), false), [Way::Space, Way::Save]);
        assert_eq!(of("Could not save C:/a.stl: the disk is full. Free some space, or choose another place", Value::Null, true), [Way::Again, Way::Space]);
        let whole = "The scan \u{201c}a\u{201d} is not whole on the disk, as its last frames are not on the disk (another program has it open). If the disk is full, free some space. Try again in a moment";
        assert_eq!(of(whole, serde_json::json!({ "model": model }), true), [Way::Again, Way::Folder, Way::Save]);
        assert_eq!(of("There is no surface of the scan as it is now. Make the mesh first", Value::Null, true), [Way::Mesh]);
        assert_eq!(of("Could not save for EXStar: there is a folder with this name already", Value::Null, false), [Way::Exstar]);
        assert!(of("Everything is saved", Value::Null, false).is_empty());
        assert!(unwritten(std::path::Path::new("a"), &std::io::ErrorKind::StorageFull.into()).contains("disk is full"));
    }
}
