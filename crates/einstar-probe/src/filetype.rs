//! Tells Windows that project files belong to this program: a double click on one opens it here,
//! and it has a picture of its own. All of it is for the current user alone, needs no rights of
//! an administrator, and can be taken back.

use std::path::{Path, PathBuf};

use crate::packed::ENDING;

/// What Windows calls this kind of file. The same in every version, so that a newer program takes
/// the place of an older one.
const KIND: &str = "Escan.Project";
/// What 0.6.9 and 0.6.10 called it. It goes when this program tells Windows of the files or takes that back.
#[cfg(windows)]
const OLD: &str = "EinstarScan.Project";
/// The picture of such files is the second one in the program's file; see `build.rs`.
const PICTURE: i32 = 2;
/// Beside the kind once the person was told that Windows opens such files with this program.
#[cfg(windows)]
const TOLD: &str = "Told";
/// Why nothing is done where the program will not stay.
pub const PASSING: &str = "Not while the program runs from a temporary folder or a build folder. Put it where it is to stay, and start it there";

/// What Windows runs for a file. The folder of the scans goes along, as the program is not
/// started in its own folder then.
fn command(exe: &str, scans: &str) -> String {
    // A backslash before the last quotation mark would take it for a part of the name. A drive alone
    // must keep its own, or it stands for the folder one is in there.
    let plain = scans.trim_end_matches('\\');
    let scans = if plain.ends_with(':') { format!("{plain}\\.") } else { plain.into() };
    format!("\"{exe}\" --app --scans \"{scans}\" \"%1\"")
}

/// Whether the program is where it will still be tomorrow. Not in a temporary folder, where a ZIP is
/// looked into, nor among what was just built, unless a shortcut was made to that (`shortcut.ps1`).
fn stays(exe: &Path, temporary: &[PathBuf]) -> bool {
    // Short and long names of one folder are to be the same here.
    let whole = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.into()).to_string_lossy().to_lowercase();
    let whole_exe = whole(exe);
    if temporary.iter().any(|t| Path::new(&whole_exe).starts_with(whole(t))) {
        return false;
    }
    let called = |p: &Path, names: &[&str]| p.file_name().is_some_and(|n| names.iter().any(|name| n.eq_ignore_ascii_case(name)));
    let built = exe.ancestors().skip(1).find(|p| called(p, &["release", "debug"])).and_then(|p| p.ancestors().skip(1).find(|p| called(p, &["target"])));
    built.is_none_or(|target| target.with_file_name("Einstar Scan.lnk").is_file())
}

/// Whether it is for this program here to be told to Windows at all.
pub fn may() -> bool {
    let mut temporary = vec![std::env::temp_dir()];
    temporary.extend(std::env::var_os("SystemRoot").map(|w| Path::new(&w).join("Temp")));
    std::env::current_exe().is_ok_and(|exe| stays(&exe, &temporary))
}

/// Makes it so because the person asked for it, or takes it back. Writes only what is not so already.
#[cfg(windows)]
pub fn set(on: bool, scans: &Path) -> Result<(), String> {
    if on && !may() {
        return Err(PASSING.into());
    }
    set_in(CLASSES, on, scans)?;
    // Whoever did it need not be told.
    if on { told() } else { Ok(()) }
}

/// The same when the window starts: the program that was started last is the one that opens such
/// files, and one that is gone opens none. True when the person is still to be told of it.
#[cfg(windows)]
pub fn follow(on: bool, scans: &Path) -> Result<bool, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new = follow_in(CLASSES, on, &exe, may(), scans)?;
    // The person may have chosen another program in Windows itself, which comes before all else.
    let chosen = registry::read(&format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ENDING}\UserChoice"), "ProgId");
    Ok(new && chosen.is_none_or(|k| k == KIND))
}

/// The person was told.
#[cfg(windows)]
pub fn told() -> Result<(), String> {
    registry::write(&format!(r"{CLASSES}\{KIND}"), TOLD, "1").map_err(failed)
}

#[cfg(not(windows))]
pub fn follow(_: bool, _: &Path) -> Result<bool, String> {
    Ok(false)
}

#[cfg(not(windows))]
pub fn told() -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
const CLASSES: &str = r"Software\Classes";

#[cfg(windows)]
fn failed(code: u32) -> String {
    format!("Windows did not take it: {}", std::io::Error::from_raw_os_error(code as i32))
}

#[cfg(windows)]
fn follow_in(classes: &str, on: bool, exe: &Path, stays: bool, scans: &Path) -> Result<bool, String> {
    let kind = format!(r"{classes}\{KIND}");
    if on && stays {
        set_in(classes, true, scans)?;
        // Where another program comes first it would not be true.
        let first = registry::read(&format!(r"{classes}\.{ENDING}"), "").as_deref() == Some(KIND);
        return Ok(first && registry::read(&kind, TOLD).is_none());
    }
    // Another copy of the program keeps it, as long as it is there.
    let mut changed = false;
    for kind in [Some(KIND), old(classes)].into_iter().flatten() {
        let command = registry::read(&format!(r"{classes}\{kind}\shell\open\command"), "");
        if let Some(now) = command.as_deref().and_then(|c| c.strip_prefix('"')?.split('"').next())
            && (now.eq_ignore_ascii_case(&exe.to_string_lossy()) || !Path::new(now).exists())
        {
            changed |= remove(classes, kind)?;
        }
    }
    if changed {
        registry::tell();
    }
    Ok(false)
}

/// The old name, if an earlier version of this program has put it there: what it has Windows run is
/// written the way `command` does. Anybody else's stays.
#[cfg(windows)]
fn old(classes: &str) -> Option<&'static str> {
    let command = registry::read(&format!(r"{classes}\{OLD}\shell\open\command"), "")?;
    let (program, rest) = command.strip_prefix('"')?.split_once('"')?;
    (!program.is_empty() && rest.starts_with(" --app --scans \"") && rest.ends_with(" \"%1\"")).then_some(OLD)
}

/// Takes back all there is of a kind that is ours. Returns whether there was something.
#[cfg(windows)]
fn remove(classes: &str, name: &str) -> Result<bool, String> {
    let (kind, ending) = (format!(r"{classes}\{name}"), format!(r"{classes}\.{ENDING}"));
    let offered = format!(r"{ending}\OpenWithProgids");
    let first = registry::read(&ending, "").is_some_and(|k| k == name);
    let was = first || registry::read(&kind, "").is_some();
    // What points to the kind goes first, so that nothing ever points to one that is gone.
    if first {
        registry::forget(&ending, "").map_err(failed)?;
    }
    registry::forget(&offered, name).map_err(failed)?;
    registry::forget_all(&kind).map_err(failed)?;
    // Only if nobody else keeps something there.
    registry::forget_empty(&offered);
    registry::forget_empty(&ending);
    Ok(was)
}

#[cfg(not(windows))]
pub fn set(_: bool, _: &Path) -> Result<(), String> {
    Err("Only Windows knows kinds of files this way".into())
}

#[cfg(windows)]
fn set_in(classes: &str, on: bool, scans: &Path) -> Result<(), String> {
    let (kind, ending) = (format!(r"{classes}\{KIND}"), format!(r"{classes}\.{ENDING}"));
    let offered = format!(r"{ending}\OpenWithProgids");
    let old = old(classes);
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
        let ours = |k: &str| k == KIND || Some(k) == old;
        let others = |k: Option<String>| k.is_some_and(|k| !k.is_empty() && !ours(&k));
        if registry::read(&ending, "").is_some_and(|k| ours(&k)) || !others(registry::read(&ending, "")) && !others(registry::read_for_all(&ending)) {
            all.push((ending, "", KIND.into()));
        }
        for (key, name, value) in all {
            if registry::read(&key, name).as_deref() != Some(&*value) {
                registry::write(&key, name, &value).map_err(failed)?;
                changed = true;
            }
        }
    } else {
        changed = remove(classes, KIND)?;
    }
    // Only now that the new one is there.
    if let Some(old) = old {
        changed |= remove(classes, old)?;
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
    fn only_a_program_that_stays_is_told_to_windows() {
        let dir = std::env::temp_dir().join(format!("einstar-stays-{}", std::process::id()));
        let _old = std::fs::remove_dir_all(&dir);
        let (temporary, home) = (dir.join("Temp"), dir.join("home"));
        let at = |below: &str| {
            let exe = home.join(below).join("einstar-probe.exe");
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(&exe, "").unwrap();
            stays(&exe, &[temporary.clone()])
        };
        assert!(at("Downloads") && at("release") && at("target") && at("Temp"));
        assert!(!at("code/target/release") && !at("code/Target/x86_64-pc-windows-msvc/debug") && !at("code/target/release/deps") && !at("../temp/scan.zip"));
        // Somebody works with what was built there.
        std::fs::write(home.join("code/Einstar Scan.lnk"), "").unwrap();
        assert!(at("code/target/release"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_program_that_was_started_last_opens_the_files() {
        let top = format!(r"Software\EinstarScanTestFollow{}", std::process::id());
        let (kind, ending) = (format!(r"{top}\{KIND}"), format!(r"{top}\.{ENDING}"));
        let command = format!(r"{kind}\shell\open\command");
        let (here, scans) = (std::env::current_exe().unwrap(), Path::new(r"C:\scans"));
        let follow = |on: bool, stays: bool| follow_in(&top, on, &here, stays, scans).unwrap();
        let opens = || registry::read(&command, "");
        registry::write(&top, "mark", "x").unwrap();
        // From where it will not stay nothing is done.
        assert!(!follow(true, false) && opens().is_none() && registry::read(&ending, "").is_none());
        // It is told until somebody saw it.
        assert!(follow(true, true) && follow(true, true));
        registry::write(&kind, TOLD, "1").unwrap();
        assert!(!follow(true, true));
        // The program was moved: the entry follows without a word.
        let mine = opens().unwrap();
        registry::write(&command, "", r#""C:\not there any more\einstar-probe.exe" --app"#).unwrap();
        assert!(!follow(true, true) && opens().as_ref() == Some(&mine));
        // Another copy that is there keeps it when this one is not to have it.
        let other = format!("\"{}\" --app", std::env::var("SystemRoot").unwrap() + r"\explorer.exe");
        registry::write(&command, "", &other).unwrap();
        assert!(!follow(true, false) && !follow(false, true) && opens().as_ref() == Some(&other));
        // One that is gone does not, nor does this one where it will not stay.
        for (now, on, stays) in [(r#""C:\not there any more\einstar-probe.exe" --app"#, true, false), (&*mine, false, true), (&*mine, true, false)] {
            assert!(follow(true, true) || registry::read(&kind, TOLD).is_some());
            registry::write(&command, "", now).unwrap();
            assert!(!follow(on, stays) && registry::read(&kind, TOLD).is_none() && registry::read(&ending, "").is_none(), "{now}");
        }
        // One under the old name goes when its program is gone, and stays while that is another copy.
        let before = format!(r"{top}\{OLD}\shell\open\command");
        for (now, stays) in [(r"C:\not there any more\einstar-probe.exe".to_string(), false), (std::env::var("SystemRoot").unwrap() + r"\explorer.exe", true)] {
            registry::write(&before, "", &super::command(&now, r"C:\scans")).unwrap();
            assert!(!follow(false, true) && registry::read(&before, "").is_some() == stays, "{now}");
        }
        // Another program comes first: there is nothing to tell.
        registry::write(&ending, "", "Other.Kind").unwrap();
        assert!(!follow(true, true) && opens() == Some(mine));
        registry::forget_all(&top).unwrap();
    }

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
        // The name earlier versions gave it goes with all that points to it, whether this one is told
        // to Windows or taken back. What merely has that name is somebody else's.
        registry::forget_all(&ending).unwrap();
        let old_command = format!(r"{top}\{OLD}\shell\open\command");
        for on in [true, false] {
            for (runs, goes) in [(command(r"C:\an older one\einstar-probe.exe", r"C:\my scans"), true), (r#""C:\another\program.exe" "%1""#.to_string(), false)] {
                for (key, name, value) in [(&old_command, "", runs.as_str()), (&ending, "", OLD), (&offered, OLD, "")] {
                    registry::write(key, name, value).unwrap();
                }
                set_in(&top, on, Path::new("scans")).unwrap();
                let (first, new) = (registry::read(&ending, ""), registry::read(&kind, "").is_some());
                assert_eq!((registry::read(&old_command, "").is_none(), registry::read(&offered, OLD).is_none(), new), (goes, goes, on), "{runs}");
                assert_eq!(first.as_deref(), if !goes { Some(OLD) } else if on { Some(KIND) } else { None }, "{runs}");
                [&ending, &kind, &format!(r"{top}\{OLD}")].into_iter().for_each(|key| registry::forget_all(key).unwrap());
            }
        }
        registry::forget_all(&top).unwrap();
        assert!(registry::read(&top, "mark").is_none());
    }
}
