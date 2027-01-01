//! Hands a file to SolidCraft, the CAD program, if it is installed.
//!
//! It takes a path on its command line. When a window of it is open already, the second start
//! passes the file on to that one and ends by itself, so there is nothing to look for here.
//! STL opens as a mesh body in a new design and PLY as a cloud of points, both in mm.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where Windows says it is installed.
#[cfg(windows)]
pub fn find() -> Option<PathBuf> {
    // Tests are the same with and without it.
    if cfg!(test) {
        return Some("C:/CAD/solidcraft.exe".into());
    }
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|root| registered(root, "solidcraft.exe")).filter(|p| p.is_file())
}

#[cfg(not(windows))]
pub fn find() -> Option<PathBuf> {
    None
}

/// The full path of a program that told Windows its place.
#[cfg(windows)]
fn registered(root: windows::Win32::System::Registry::HKEY, name: &str) -> Option<PathBuf> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    let key = HSTRING::from(format!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{name}"));
    let mut text = [0u16; 1024];
    let mut bytes = std::mem::size_of_val(&text) as u32;
    // SAFETY: `bytes` is the size of `text`, which outlives the call; Windows ends it with a zero.
    let done = unsafe { RegGetValueW(root, &key, PCWSTR::null(), RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut bytes)) };
    done.ok().ok()?;
    let end = text.iter().position(|c| *c == 0)?;
    let path = String::from_utf16(&text[..end]).ok()?;
    Some(PathBuf::from(path.trim_matches('"'))).filter(|p| p.is_absolute())
}

/// The command that opens a file there.
pub fn opening(program: &Path, file: &Path) -> Command {
    let mut c = Command::new(program);
    // It lives on after us, and must not write into what an agent reads from us.
    c.arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(folder) = program.parent() {
        c.current_dir(folder);
    }
    c
}

/// Starts it. Never from a test: it is a program of whoever sits at this computer.
pub fn start(mut c: Command) -> std::io::Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    c.spawn().map(|_| ())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;

    #[test]
    fn a_program_is_found_by_what_windows_knows() {
        // One that every Windows has, and one that none has.
        assert!(registered(HKEY_LOCAL_MACHINE, "wordpad.exe").or_else(|| registered(HKEY_LOCAL_MACHINE, "IEXPLORE.EXE")).is_some());
        assert_eq!(registered(HKEY_LOCAL_MACHINE, "no such program.exe"), None);
    }

    #[test]
    fn the_file_is_one_argument() {
        let c = opening(Path::new("C:/Program Files/CAD/cad.exe"), Path::new("D:/my scans/exports/a b (2).stl"));
        assert_eq!(c.get_program(), "C:/Program Files/CAD/cad.exe");
        assert_eq!(c.get_args().collect::<Vec<_>>(), ["D:/my scans/exports/a b (2).stl"]);
    }
}
