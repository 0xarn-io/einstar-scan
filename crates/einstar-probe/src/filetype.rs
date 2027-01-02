//! Tells Windows that project files belong to this program: a double click on one opens it here,
//! and it has a picture of its own. All of it is for the current user alone, needs no rights of
//! an administrator, and can be taken back.

use std::path::Path;

use crate::packed::ENDING;

/// What Windows calls this kind of file. The same in every version, so that a newer program takes
/// the place of an older one.
const KIND: &str = "EinstarScan.Project";
/// The picture of such files is the second one in the program's file; see `build.rs`.
const PICTURE: i32 = 2;

/// What Windows runs for a file. The folder of the scans goes along, as the program is not
/// started in its own folder then.
fn command(exe: &str, scans: &str) -> String {
    // A backslash before the last quotation mark would take it for a part of the name. A drive alone
    // must keep its own, or it stands for the folder one is in there.
    let plain = scans.trim_end_matches('\\');
    let scans = if plain.ends_with(':') { format!("{plain}\\.") } else { plain.into() };
    format!("\"{exe}\" --app --scans \"{scans}\" \"%1\"")
}

/// Makes it so, or takes it back. Writes only what is not so already.
#[cfg(windows)]
pub fn set(on: bool, scans: &Path) -> Result<(), String> {
    set_in(r"Software\Classes", on, scans)
}

#[cfg(not(windows))]
pub fn set(_: bool, _: &Path) -> Result<(), String> {
    Err("Only Windows knows kinds of files this way".into())
}

#[cfg(windows)]
fn set_in(classes: &str, on: bool, scans: &Path) -> Result<(), String> {
    let failed = |code: u32| format!("Windows did not take it: {}", std::io::Error::from_raw_os_error(code as i32));
    let (kind, ending) = (format!(r"{classes}\{KIND}"), format!(r"{classes}\.{ENDING}"));
    let offered = format!(r"{ending}\OpenWithProgids");
    let ours = registry::read(&ending, "").is_some_and(|k| k == KIND);
    let mut changed = false;
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let scans = std::path::absolute(scans).map_err(|e| e.to_string())?;
        let (exe, scans) = (exe.to_string_lossy(), scans.to_string_lossy());
        let mut all = vec![
            (kind.clone(), "", "Einstar Scan project".to_string()),
            (format!(r"{kind}\DefaultIcon"), "", format!("\"{exe}\",-{PICTURE}")),
            (format!(r"{kind}\shell\open\command"), "", command(&exe, &scans)),
            (offered, KIND, String::new()),
        ];
        // Somebody else's may stay the first choice; ours is offered beside it.
        let others = |k: Option<String>| k.is_some_and(|k| !k.is_empty() && k != KIND);
        if ours || !others(registry::read(&ending, "")) && !others(registry::read_for_all(&ending)) {
            all.push((ending, "", KIND.into()));
        }
        for (key, name, value) in all {
            if registry::read(&key, name).as_deref() != Some(&*value) {
                registry::write(&key, name, &value).map_err(failed)?;
                changed = true;
            }
        }
    } else {
        changed = registry::read(&kind, "").is_some() || ours;
        // What points to the kind goes first, so that nothing ever points to one that is gone.
        if ours {
            registry::forget(&ending, "").map_err(failed)?;
        }
        registry::forget(&offered, KIND).map_err(failed)?;
        registry::forget_all(&kind).map_err(failed)?;
        // Only if nobody else keeps something there.
        registry::forget_empty(&offered);
        registry::forget_empty(&ending);
    }
    if changed {
        registry::tell();
    }
    Ok(())
}

/// The little of Windows' registry that is needed, all below the current user.
#[cfg(windows)]
mod registry {
    const USER: isize = -0x7fff_ffff;
    const TEXT: u32 = 1;
    const MISSING: u32 = 2;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(key: isize, below: *const u16, name: *const u16, kinds: u32, kind: *mut u32, data: *mut u16, bytes: *mut u32) -> u32;
        fn RegSetKeyValueW(key: isize, below: *const u16, name: *const u16, kind: u32, data: *const u16, bytes: u32) -> u32;
        fn RegDeleteKeyValueW(key: isize, below: *const u16, name: *const u16) -> u32;
        fn RegDeleteTreeW(key: isize, below: *const u16) -> u32;
        fn RegDeleteKeyW(key: isize, below: *const u16) -> u32;
        fn RegOpenKeyExW(key: isize, below: *const u16, options: u32, rights: u32, opened: *mut isize) -> u32;
        fn RegQueryInfoKeyW(key: isize, class: *mut u16, class_len: *mut u32, reserved: *const u32, keys: *mut u32, key_len: *mut u32, class_max: *mut u32, values: *mut u32, name_len: *mut u32, data_len: *mut u32, security: *mut u32, time: *mut u64) -> u32;
        fn RegCloseKey(key: isize) -> u32;
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHChangeNotify(event: i32, flags: u32, one: *const u8, two: *const u8);
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// What is gone already is as good as deleted.
    fn gone(code: u32) -> Result<(), u32> {
        if code == 0 || code == MISSING { Ok(()) } else { Err(code) }
    }

    /// A text; "" is the nameless one of a key. None when there is none.
    pub fn read(key: &str, name: &str) -> Option<String> {
        read_in(USER, key, name)
    }

    /// The nameless text of a key that holds for all users of this computer.
    pub fn read_for_all(key: &str) -> Option<String> {
        const MACHINE: isize = -0x7fff_fffe;
        read_in(MACHINE, key, "")
    }

    fn read_in(top: isize, key: &str, name: &str) -> Option<String> {
        const ONLY_TEXT: u32 = 2;
        let (key, name) = (wide(key), wide(name));
        let mut data = vec![0u16; 4096];
        let mut bytes = (data.len() * 2) as u32;
        // SAFETY: both names end with a zero, and `bytes` is the room there is in `data`.
        let code = unsafe { RegGetValueW(top, key.as_ptr(), name.as_ptr(), ONLY_TEXT, std::ptr::null_mut(), data.as_mut_ptr(), &mut bytes) };
        (code == 0).then(|| String::from_utf16_lossy(&data[..(bytes as usize / 2).saturating_sub(1)]))
    }

    /// Makes the key, too.
    pub fn write(key: &str, name: &str, value: &str) -> Result<(), u32> {
        let (key, name, value) = (wide(key), wide(name), wide(value));
        // SAFETY: all three end with a zero, and the length is that of `value`.
        gone(unsafe { RegSetKeyValueW(USER, key.as_ptr(), name.as_ptr(), TEXT, value.as_ptr(), (value.len() * 2) as u32) })
    }

    pub fn forget(key: &str, name: &str) -> Result<(), u32> {
        let (key, name) = (wide(key), wide(name));
        // SAFETY: both end with a zero.
        gone(unsafe { RegDeleteKeyValueW(USER, key.as_ptr(), name.as_ptr()) })
    }

    /// A key with all that is below it.
    pub fn forget_all(key: &str) -> Result<(), u32> {
        let key = wide(key);
        // SAFETY: it ends with a zero, and is never empty.
        gone(unsafe { RegDeleteTreeW(USER, key.as_ptr()) })
    }

    /// A key with nothing in it. Any other stays.
    pub fn forget_empty(key: &str) {
        const LOOK: u32 = 1;
        let key = wide(key);
        let (mut opened, mut keys, mut values) = (0, 1, 1);
        // SAFETY: the key is opened before it is looked at and closed once, and what is not asked for is null.
        unsafe {
            if RegOpenKeyExW(USER, key.as_ptr(), 0, LOOK, &mut opened) != 0 {
                return;
            }
            use std::ptr::{null, null_mut};
            let code = RegQueryInfoKeyW(opened, null_mut(), null_mut(), null(), &mut keys, null_mut(), null_mut(), &mut values, null_mut(), null_mut(), null_mut(), null_mut());
            RegCloseKey(opened);
            if code == 0 && keys == 0 && values == 0 {
                RegDeleteKeyW(USER, key.as_ptr());
            }
        }
    }

    /// Has Windows look again, so that the pictures of the files change at once.
    pub fn tell() {
        const KINDS_CHANGED: i32 = 0x0800_0000;
        // SAFETY: this event takes nothing else.
        unsafe { SHChangeNotify(KINDS_CHANGED, 0, std::ptr::null(), std::ptr::null()) }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn what_windows_is_told_is_taken_back_whole() {
        // Somewhere Windows does not look for kinds of files.
        let top = format!(r"Software\EinstarScanTest{}", std::process::id());
        let (kind, ending) = (format!(r"{top}\{KIND}"), format!(r"{top}\.{ENDING}"));
        let offered = format!(r"{ending}\OpenWithProgids");
        // The key above it, which the last step wants to find empty.
        registry::write(&top, "mark", "x").unwrap();
        for _ in 0..2 {
            set_in(&top, true, Path::new(r"C:\my scans\")).unwrap();
        }
        let exe = std::env::current_exe().unwrap().display().to_string();
        assert_eq!(registry::read(&format!(r"{kind}\shell\open\command"), ""), Some(format!("\"{exe}\" --app --scans \"C:\\my scans\" \"%1\"")));
        assert_eq!(registry::read(&format!(r"{kind}\DefaultIcon"), ""), Some(format!("\"{exe}\",-2")));
        assert_eq!((registry::read(&ending, "").as_deref(), registry::read(&offered, KIND).as_deref()), (Some(KIND), Some("")));
        assert!(command("e", "D:\\").contains("--scans \"D:\\.\" "));
        // Something every Windows has for all users.
        assert_eq!(registry::read_for_all(r"Software\Classes\exefile").is_some(), true);
        set_in(&top, false, Path::new("")).unwrap();
        assert!(registry::read(&ending, "").is_none() && registry::read(&kind, "").is_none());
        // What another program has there stays, with ours beside it while it is on.
        registry::write(&ending, "", "Other.Kind").unwrap();
        registry::write(&offered, "Other.Kind", "").unwrap();
        set_in(&top, true, Path::new("scans")).unwrap();
        assert_eq!((registry::read(&ending, "").as_deref(), registry::read(&offered, KIND).as_deref()), (Some("Other.Kind"), Some("")));
        set_in(&top, false, Path::new("")).unwrap();
        assert_eq!((registry::read(&ending, "").as_deref(), registry::read(&offered, "Other.Kind").as_deref(), registry::read(&offered, KIND)), (Some("Other.Kind"), Some(""), None));
        registry::forget_all(&top).unwrap();
        assert!(registry::read(&top, "mark").is_none());
    }
}
