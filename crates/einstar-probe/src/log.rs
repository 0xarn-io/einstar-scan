//! A few lines about when the program started and why it ended, for finding out afterwards.
//! They are in `program.log` beside the scans, and go to the error output, too.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const FILE: &str = "program.log";
/// More than this many bytes make way for a new file; the last one is kept.
const MOST: u64 = 256 * 1024;

static PLACE: OnceLock<PathBuf> = OnceLock::new();

/// Writes to a file from now on. Without a file the program works as well.
pub fn begin(scans: &Path) {
    let file = scans.join(FILE);
    // Where it is should not depend on where the program was started from.
    let file = std::path::absolute(&file).unwrap_or(file);
    std::fs::create_dir_all(scans).ok();
    make_room(&file, MOST);
    if PLACE.set(file).is_ok() {
        note(&format!("version {} starts", env!("CARGO_PKG_VERSION")));
    }
}

fn make_room(file: &Path, most: u64) {
    if std::fs::metadata(file).is_ok_and(|m| m.len() > most) {
        std::fs::rename(file, file.with_extension("old.log")).ok();
    }
}

/// Whoever started the program may no longer listen, and the disk may be full: neither matters.
pub fn note(what: &str) {
    writeln!(std::io::stderr(), "{what}").ok();
    if let Some(file) = PLACE.get() {
        add(file, what);
    }
}

fn add(file: &Path, what: &str) {
    // In one go, as another program may be writing there.
    let line = format!("{} [{}] {what}\n", crate::frames::time_name(), std::process::id());
    std::fs::OpenOptions::new().create(true).append(true).open(file).and_then(|mut f| f.write_all(line.as_bytes())).ok();
}

/// How many seconds ago someone last touched the keyboard or the mouse, in any program.
#[cfg(windows)]
pub fn untouched() -> Option<u32> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetLastInputInfo(info: *mut [u32; 2]) -> i32;
    }
    unsafe extern "system" {
        fn GetTickCount() -> u32;
    }
    let mut info = [8, 0];
    // SAFETY: LASTINPUTINFO is its own size in bytes and a time, both of 32 bits.
    let known = unsafe { GetLastInputInfo(&mut info) } != 0;
    // SAFETY: only reads a clock.
    known.then(|| unsafe { GetTickCount() }.wrapping_sub(info[1]) / 1000)
}

#[cfg(not(windows))]
pub fn untouched() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_lines() {
        let dir = std::env::temp_dir().join(format!("einstar-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(FILE);
        add(&file, "one");
        make_room(&file, 1000);
        add(&file, "two");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.lines().count() == 2 && text.ends_with("] two\n"), "{text}");
        make_room(&file, 10);
        add(&file, "three");
        assert_eq!(std::fs::read_to_string(dir.join("program.old.log")).unwrap(), text);
        assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
