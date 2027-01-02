//! Projects: a folder in the scans' folder with several scans in it, and a small file with
//! what the project is called and in which order they come. A scan that lies in the scans'
//! folder itself is one on its own, as all of them were once.
//!
//! The folders are the truth: every folder with frames in a project is a scan of it, whether
//! the file names it or not. Scans are only ever moved by giving their folder another place,
//! in one step, and never written to here.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::bin;
use crate::calibration::Vec3;
use crate::frames::{self, Notes, Recording};
use crate::{history, inspect};
use crate::track::Pose;

pub const FILE: &str = "project.json";
/// What a person calls a scan. It lies with the scan, so that it goes along when that moves.
pub const TITLE: &str = "title.json";
/// All that the program itself writes into the folder of a scan. Nothing else is deleted, and what
/// is not in `packed::PARTS` as well is not in a saved project.
pub const OURS: [&str; 16] = ["frames.bin", "frames.part", "frames.bin.part", "scan.json", "scan.json.new", "mesh.bin", "mesh.bin.new", history::FILE, "picture.png", TITLE, "title.json.new", "look.bin", "look.bin.new", inspect::FILES[0], inspect::FILES[1], inspect::FILES[2]];
const PROJECTS_OWN: [&str; 3] = [FILE, "project.json.new", "project.json.bad"];
/// Whether the program itself may call a file so, in the folder of a project or of a scan.
pub fn own(name: &str) -> bool {
    OURS.iter().chain(&PROJECTS_OWN).any(|own| own.eq_ignore_ascii_case(name))
}

/// What is being deleted is called so while it is looked at, and is no scan then.
const GOING: &str = ".deleted ";
/// One that is being copied, or a project that is being unpacked.
pub const COPYING: &str = ".copying ";
/// The scan that was open is let go of within this time.
const PATIENCE: Duration = Duration::from_secs(5);

/// A scan in a project.
pub struct Entry {
    /// What its folder is called.
    pub folder: String,
    pub bytes: u64,
    pub title: Option<String>,
}

/// One after another, so that no two take the same name or write the same file.
pub fn alone() -> MutexGuard<'static, ()> {
    static WORKING: Mutex<()> = Mutex::new(());
    WORKING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The names of the folders in a folder. Links lead elsewhere and do not count.
fn folders(dir: &Path) -> Vec<String> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    all.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).filter_map(|e| e.file_name().into_string().ok()).filter(|n| !n.starts_with('.')).collect()
}

fn is_project(dir: &Path) -> bool {
    !dir.join(frames::FRAMES).exists() && (dir.join(FILE).is_file() || !frames::list(dir).is_empty())
}

/// The folders of all projects.
pub fn list(scans: &Path) -> Vec<String> {
    let mut all: Vec<_> = folders(scans).into_iter().filter(|name| is_project(&scans.join(name))).collect();
    all.sort_by_key(|name| name.to_lowercase());
    all
}

/// The folder of a project called `name`. Names come from outside, so only one that is really
/// there is accepted.
pub fn find(scans: &Path, name: &str) -> Option<PathBuf> {
    folders(scans).iter().any(|n| n == name).then(|| scans.join(name)).filter(|dir| is_project(dir))
}

/// What everything calls the scan in this folder: in a project that comes first.
pub fn name_of(scans: &Path, dir: &Path) -> String {
    let text = |p: Option<&Path>| p.and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
    match dir.parent() {
        Some(parent) if parent != scans && parent.parent() == Some(scans) => format!("{}/{}", text(Some(parent)), text(Some(dir))),
        _ => text(Some(dir)),
    }
}

/// The same for any scan, by where it is, as `scan.list` gives it.
pub fn full_name(dir: &Path) -> String {
    let scans = dir.parent().and_then(|p| if p.join(FILE).is_file() { p.parent() } else { Some(p) });
    name_of(scans.unwrap_or(dir), dir)
}

/// The project in the name of a scan.
pub fn of(name: &str) -> Option<String> {
    name.split_once('/').map(|(project, _)| project.to_string())
}

/// The scans of a project, in its order; those it does not name come last, the oldest first.
pub fn scans_in(dir: &Path) -> Vec<Entry> {
    let about = read(dir).unwrap_or_default();
    let place = |name: &str| about["scans"].as_array().into_iter().flatten().position(|s| s["folder"] == *name).unwrap_or(usize::MAX);
    let mut all = frames::list(dir);
    all.sort_by(|a, b| (place(&a.0), &a.0).cmp(&(place(&b.0), &b.0)));
    all.into_iter().map(|(folder, bytes)| Entry { title: title(&dir.join(&folder)), folder, bytes }).collect()
}

/// The folders of its scans that are not to be shown beside the open one.
pub fn hidden(dir: &Path) -> Vec<String> {
    read(dir).unwrap_or_default()["hidden"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect()
}

pub fn hide(dir: &Path, folder: &str, hide: bool) -> Result<(), String> {
    change(dir, |v| {
        let mut all: Vec<Value> = v["hidden"].as_array().cloned().unwrap_or_default();
        all.retain(|n| *n != *folder);
        if hide {
            all.push(folder.into());
        }
        v["hidden"] = all.into();
    })
}

/// Where a scan lies in its project. That space is the one of the first scan others were put
/// against, as it stood then.
#[derive(Clone, Debug)]
pub struct Lies {
    /// From the scan's own space, which its frames are in, to the project's.
    pub pose: Pose,
    /// By `tags`, `stickers` or `shape`, `chosen` by someone, as in the project of `exstar` it
    /// came from, or the `first` one.
    pub how: String,
    /// The folder of the scan it was put against, the share that lies together, and how far
    /// apart that is, in mm.
    pub to: Option<String>,
    pub overlap: f64,
    pub apart: f64,
    /// By what it was found and how well it fits, in plain words.
    pub say: Option<String>,
}

impl Lies {
    pub fn json(&self) -> Value {
        json!({ "how": self.how, "to": self.to, "overlap": self.overlap, "apart_mm": self.apart, "say": self.say })
    }
}

/// The scans of a project that were put in place, by folder.
pub fn places(dir: &Path) -> Vec<(String, Lies)> {
    let about = read(dir).unwrap_or_default();
    let place = |s: &Value| {
        let (folder, p) = (s["folder"].as_str()?, &s["place"]);
        let seen: Vec<(usize, Pose)> = p["seen"].as_array()?.iter().filter_map(|c| Some((c[0].as_u64()? as usize, frames::pose_from(&c[1])?))).collect();
        let pose = frames::pose_from(&p["pose"])?.after(&moved(&dir.join(folder), &seen).inverse());
        let number = |key: &str| p[key].as_f64().unwrap_or_default();
        Some((folder.to_string(), Lies { pose, how: p["how"].as_str()?.into(), to: p["to"].as_str().map(String::from), overlap: number("overlap"), apart: number("apart_mm"), say: p["say"].as_str().map(String::from) }))
    };
    about["scans"].as_array().into_iter().flatten().filter_map(place).filter(|(folder, _)| dir.join(folder).is_dir()).collect()
}

/// The folders of the scans that were made of others in the project. They are not parts of it
/// like those, and have no place.
pub fn joined(dir: &Path) -> Vec<String> {
    read(dir).unwrap_or_default()["scans"].as_array().into_iter().flatten().filter(|s| s["joined"].is_array()).filter_map(|s| s["folder"].as_str().map(String::from)).collect()
}

/// Names a new scan that was made of these in the file of its project.
pub fn enter_joined(dir: &Path, scan: &Path, of: &[String]) -> Result<(), String> {
    enter(dir, scan);
    let name = scan.file_name().unwrap_or_default().to_string_lossy().into_owned();
    change(dir, |v| {
        if let Some(s) = v["scans"].as_array_mut().into_iter().flatten().find(|s| s["folder"] == *name) {
            s["joined"] = of.into();
        }
    })
}

/// Takes the second scan's own space to the first one's, if both were put in place in the
/// same project.
pub fn between(first: &Path, second: &Path) -> Option<Pose> {
    let dir = first.parent().filter(|d| second.parent() == Some(*d))?;
    let all = places(dir);
    let [a, b] = [first, second].map(|scan| all.iter().find(|p| scan.file_name().is_some_and(|n| *n == *p.0)).map(|p| p.1.pose));
    Some(a?.inverse().after(&b?))
}

/// How the scan's own space has moved since its cameras were where `seen` says. Refining moves
/// that as a whole, and each camera a little by itself: the one in the middle of all tells.
fn moved(scan: &Path, seen: &[(usize, Pose)]) -> Pose {
    let notes = Notes::load(scan).unwrap_or_default();
    let moves: Vec<Pose> = seen.iter().filter_map(|(k, old)| Some(notes.poses.get(*k).copied()??.after(&old.inverse()))).collect();
    // Compared where the cameras are, as the space may begin far away from there.
    let middle: Vec3 = std::array::from_fn(|i| seen.iter().map(|c| c.1.t[i]).sum::<f64>() / seen.len().max(1) as f64);
    let at = |m: &Pose| Pose { r: m.r, t: m.apply(middle) };
    let off = |a: &Pose| moves.iter().map(|b| { let (mm, degrees) = at(a).distance(&at(b)); mm + 5.0 * degrees }).sum::<f64>();
    moves.iter().min_by(|a, b| off(a).total_cmp(&off(b))).copied().unwrap_or_default()
}

/// Writes down where a scan lies, or that it is not put in place any more.
pub fn lay(dir: &Path, folder: &str, lies: Option<&Lies>) -> Result<(), String> {
    lay_all(dir, &[(folder, lies)], None)
}

/// The same for several scans: all of it is written down, or nothing. With the name of a `step`
/// it can be taken back as one.
pub fn lay_all(dir: &Path, scans: &[(&str, Option<&Lies>)], step: Option<&str>) -> Result<(), String> {
    let place = |(folder, lies): &(&str, Option<&Lies>)| -> Result<Value, String> {
        let Some(l) = lies else { return Ok(Value::Null) };
        let scan = dir.join(folder);
        // The place is told by where its frames are.
        frames::whole(&scan)?;
        let poses = Recording::open(&scan)?.poses(&Notes::load(&scan)?);
        let all: Vec<(usize, Pose)> = poses.iter().enumerate().filter_map(|(k, p)| Some((k, (*p)?))).collect();
        let seen: Vec<Value> = all.iter().step_by(all.len().div_ceil(16).max(1)).map(|(k, p)| json!([k, frames::pose_json(p)])).collect();
        let mut v = l.json();
        (v["pose"], v["seen"]) = (frames::pose_json(&l.pose), seen.into());
        Ok(v)
    };
    let places = scans.iter().map(place).collect::<Result<Vec<_>, _>>()?;
    change(dir, |v| {
        if !v["scans"].is_array() {
            v["scans"] = json!([]);
        }
        let list = v["scans"].as_array_mut().expect("just made");
        let mut steps = Vec::new();
        for ((folder, _), place) in scans.iter().zip(places) {
            let at = list.iter().position(|s| s["folder"] == **folder).unwrap_or_else(|| {
                list.push(json!({ "folder": folder }));
                list.len() - 1
            });
            steps.push(json!([folder, list[at]["place"], place]));
            list[at]["place"] = place;
        }
        v["undo"] = step.map_or(Value::Null, |step| json!({ "step": step, "places": steps }));
    })
}

/// The last step and the places from before it, as long as what it placed still lies there.
fn before(about: &Value) -> Option<(String, Vec<(String, Value)>)> {
    let step = about["undo"]["step"].as_str()?;
    let places = about["undo"]["places"].as_array()?.iter().map(|c| {
        let scan = about["scans"].as_array()?.iter().find(|s| s["folder"] == c[0])?;
        (scan["place"] == c[2]).then(|| Some((c[0].as_str()?.to_string(), c[1].clone())))?
    });
    Some((step.into(), places.collect::<Option<_>>()?))
}

/// What `undo` would take back, by its name.
pub fn undoes(dir: &Path) -> Option<String> {
    before(&read(dir).ok()?).map(|b| b.0)
}

/// Lays the scans where they were before the last step, and returns its name.
pub fn undo(dir: &Path) -> Result<Option<String>, String> {
    let Some((step, places)) = before(&read(dir)?) else { return Ok(None) };
    change(dir, |v| {
        for s in v["scans"].as_array_mut().into_iter().flatten() {
            if let Some((_, place)) = places.iter().find(|p| s["folder"] == *p.0) {
                s["place"] = place.clone();
            }
        }
        v["undo"] = Value::Null;
    })?;
    Ok(Some(step))
}

/// The scan of a project that was open last.
pub fn latest(dir: &Path) -> Option<PathBuf> {
    // Opening one writes its notes.
    let when = |scan: &PathBuf| scan.join(frames::NOTES).metadata().and_then(|m| m.modified()).ok();
    scans_in(dir).iter().map(|e| dir.join(&e.folder)).max_by_key(when)
}

/// What the file says. Without one there is nothing to say; one that is damaged is an error.
pub fn read(dir: &Path) -> Result<Value, String> {
    let file = dir.join(FILE);
    match std::fs::read(&file) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(format!("{}: {e}", file.display())),
        Ok(text) => serde_json::from_slice(&text).ok().filter(Value::is_object).ok_or_else(|| format!("{} is damaged", file.display())),
    }
}

/// Changes what the file says. What is not known here stays in it.
pub fn change(dir: &Path, work: impl FnOnce(&mut Value)) -> Result<(), String> {
    let file = dir.join(FILE);
    let mut about = match read(dir) {
        Ok(about) => about,
        // It may still be of use to someone.
        Err(_) if file.metadata().is_ok_and(|m| m.is_file()) && std::fs::read(&file).is_ok() => {
            std::fs::rename(&file, dir.join("project.json.bad")).map_err(|e| format!("{}: {e}", file.display()))?;
            json!({})
        }
        Err(e) => return Err(e),
    };
    work(&mut about);
    put(&file, &about)
}

/// The old file stays whole until the new one is.
pub fn put(file: &Path, v: &Value) -> Result<(), String> {
    let new = file.with_extension("json.new");
    let write = || {
        let mut out = File::create(&new)?;
        out.write_all(v.to_string().as_bytes())?;
        out.sync_all()?;
        drop(out);
        std::fs::rename(&new, file)
    };
    write().map_err(|e: std::io::Error| format!("{}: {e}", file.display()))
}

/// What the project in this folder is called.
pub fn called(dir: &Path) -> String {
    let own = read(dir).ok().and_then(|v| v["title"].as_str().map(String::from));
    own.unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

pub fn call(dir: &Path, title: &str) -> Result<(), String> {
    change(dir, |v| v["title"] = json!(title))
}

/// What a person calls the scan in this folder, if they gave it a name.
pub fn title(dir: &Path) -> Option<String> {
    about(dir)?["title"].as_str().map(String::from)
}

/// What is written beside a scan about it: its title, and what it was copied from.
pub fn about(dir: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(dir.join(TITLE)).ok()?).ok().filter(Value::is_object)
}

pub fn entitle(dir: &Path, title: &str) -> Result<(), String> {
    real(dir)?;
    let mut v = about(dir).unwrap_or_else(|| json!({}));
    v["title"] = json!(title);
    put(&dir.join(TITLE), &v)
}

/// A name for a folder that is not taken yet.
pub fn free(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let mut all = (1..1000).map(|n| parent.join(if n == 1 { name.to_string() } else { format!("{name} ({n})") }));
    // Also what leads nowhere takes a name.
    all.find(|d| d.symlink_metadata().is_err_and(|e| e.kind() == ErrorKind::NotFound)).ok_or_else(|| "There are too many with this name. Choose another".into())
}

/// What the folder of a project with this title may be called.
pub fn plain(title: &str) -> String {
    let plain: String = title.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).take(60).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let plain = plain.trim_matches(['.', ' ']);
    if plain.is_empty() || crate::commands::device(plain) { "Project".into() } else { plain.into() }
}

/// A new project with nothing in it. Returns its folder, which is called about as it is.
pub fn create(scans: &Path, title: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(scans).map_err(|e| format!("{}: {e}", scans.display()))?;
    let dir = free(scans, &plain(title))?;
    std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if let Err(e) = put(&dir.join(FILE), &json!({ "title": title, "scans": [] })) {
        abandon(&dir);
        return Err(e);
    }
    Ok(dir)
}

/// Takes a project away again that has nothing in it. One with anything else stays.
pub fn abandon(dir: &Path) {
    if std::fs::read_dir(dir).is_ok_and(|all| all.flatten().all(|e| PROJECTS_OWN.iter().any(|own| e.file_name() == *own))) {
        PROJECTS_OWN.iter().for_each(|own| _ = std::fs::remove_file(dir.join(own)));
        _ = std::fs::remove_dir(dir);
    }
}

/// Unlike `std::fs::rename` this never takes the place of a folder that is there, be it empty:
/// somebody may have made it just now for something else.
#[cfg(windows)]
pub fn only_move(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    /// Only done once it is on the disk.
    const THROUGH: u32 = 8;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both end with a zero and live as long as the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), THROUGH) } != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(not(windows))]
pub fn only_move(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.symlink_metadata().is_ok() { Err(ErrorKind::AlreadyExists.into()) } else { std::fs::rename(from, to) }
}

/// Gives a folder another name, in one step or not at all. Waits for the program to
/// let go of it.
pub fn rename(from: &Path, to: &Path) -> Result<(), String> {
    let begun = Instant::now();
    loop {
        match only_move(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => return Err("There is a folder with this name by now. Try again".into()),
            Err(_) if begun.elapsed() < PATIENCE && from.is_dir() => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("It is in use by this or another program, and stays as it was: {e}")),
        }
    }
}

/// A link could lead to a folder somewhere else, whose things are not ours to delete.
fn real(dir: &Path) -> Result<(), String> {
    let kind = dir.symlink_metadata().map_err(|e| format!("{}: {e}", dir.display()))?.file_type();
    if kind.is_dir() { Ok(()) } else { Err("This is a link to another folder. Delete it in the Explorer".into()) }
}

/// Copies a scan into a project, with a name of its own there. The one it is made from is only
/// read. It is a scan only when it is whole; before that and when `go` says no, nothing is left
/// of it. `go` is told the share that is done. Returns where the copy is, and its size.
pub fn copy(from: &Path, into: &Path, go: &mut dyn FnMut(f64) -> bool) -> Result<(PathBuf, u64), String> {
    let name = from.file_name().unwrap_or_default().to_string_lossy();
    let part = free(into, &format!("{COPYING}{name}"))?;
    let failed = |e: std::io::Error| match e.kind() {
        ErrorKind::Interrupted => "Bringing in the scan was stopped, and nothing of it was kept".into(),
        _ => format!("The scan could not be copied: {}", frames::reason(&e)),
    };
    std::fs::create_dir(&part).map_err(failed)?;
    let mut work = || {
        let bytes = frames::copy(from, &part, go).map_err(failed)?;
        put(&part.join(TITLE), &json!({ "title": title(from), "from": name_of(into.parent().unwrap_or(into), from), "from_bytes": bytes }))?;
        let _one = alone();
        let to = free(into, &name)?;
        rename(&part, &to)?;
        enter(into, &to);
        if size(&to) != bytes {
            return Err("The scan was not copied whole. Delete the copy and try again".into());
        }
        Ok((to, bytes))
    };
    // Made just now, and only by this.
    work().inspect_err(|_| _ = std::fs::remove_dir_all(&part))
}

/// The scan that this one was copied from, by its name, as long as it is still there with all
/// that was copied. None as soon as frames were added here, which that one does not have.
pub fn original(scans: &Path, dir: &Path) -> Option<String> {
    let v = about(dir)?;
    let (name, bytes) = (v["from"].as_str()?, v["from_bytes"].as_u64()?);
    let from = frames::find(scans, name).filter(|d| d != dir)?;
    // Scanning only adds to the frames, so the beginnings are the same.
    let some = bytes.min(1 << 16);
    let begins = |dir: &Path| {
        let mut first = Vec::new();
        File::open(dir.join(frames::FRAMES)).and_then(|f| f.take(some).read_to_end(&mut first)).ok().map(|_| first)
    };
    (size(dir) == bytes && size(&from) >= bytes && begins(&from)? == begins(dir)?).then(|| name.into())
}

/// The same when the whole project goes: a scan in it then does not keep its copies.
pub fn outside(scans: &Path, dir: &Path) -> Option<String> {
    original(scans, dir).filter(|from| of(from) != of(&name_of(scans, dir)))
}

/// How much room a copy of this scan takes.
pub fn weight(dir: &Path) -> u64 {
    [frames::FRAMES, frames::NOTES, crate::make::FILE, history::FILE, inspect::FILE].iter().filter_map(|f| dir.join(f).metadata().ok()).map(|m| m.len()).sum()
}

/// How many bytes are free on the disk of this folder, if that can be told.
#[cfg(windows)]
pub fn room(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, free: *mut u64, all: *mut u64, all_free: *mut u64) -> i32;
    }
    let dir: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: the name ends with a zero, and nothing is written where there is no number.
    (unsafe { GetDiskFreeSpaceExW(dir.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0).then_some(free)
}

#[cfg(not(windows))]
pub fn room(_: &Path) -> Option<u64> {
    None
}

fn strike(v: &mut Value, folder: &str) {
    if let Some(list) = v["scans"].as_array_mut() {
        list.retain(|s| s["folder"] != *folder);
    }
}

/// Names a new scan last in the file of its project. Without that it is a scan of it, too.
pub fn enter(project: &Path, scan: &Path) {
    if !project.join(FILE).is_file() {
        return;
    }
    let name = scan.file_name().unwrap_or_default().to_string_lossy().into_owned();
    // So that those nobody has named so far stay before it.
    let all: Vec<String> = scans_in(project).into_iter().map(|e| e.folder).filter(|n| *n != name).collect();
    let done = change(project, |v| {
        strike(v, &name);
        if !v["scans"].is_array() {
            v["scans"] = json!([]);
        }
        let list = v["scans"].as_array_mut().expect("just made");
        for folder in all.into_iter().chain([name]) {
            if !list.iter().any(|s| s["folder"] == *folder) {
                list.push(json!({ "folder": folder }));
            }
        }
    });
    if let Err(e) = done {
        eprintln!("{e}");
    }
}

/// Whether the folder of a scan holds nothing but what the program wrote there.
fn only_ours(dir: &Path) -> Result<(), String> {
    real(dir)?;
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        if !e.file_type().is_ok_and(|t| t.is_file()) || !OURS.iter().any(|own| e.file_name() == *own) {
            return Err(format!("There is something else in its folder, \u{201c}{}\u{201d}. Take that out first", e.file_name().to_string_lossy()));
        }
    }
    Ok(())
}

/// Takes away what is left of a copy that was cut short, and then its folder.
fn empty(dir: &Path) -> std::io::Result<()> {
    for own in OURS {
        match std::fs::remove_file(dir.join(own)) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    std::fs::remove_dir(dir)
}

/// The same with a project that was not unpacked to its end.
fn empty_project(dir: &Path) {
    let inside = || std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let own = |p: &Path| PROJECTS_OWN.iter().any(|own| p.file_name().is_some_and(|n| *n == **own));
    if real(dir).is_ok() && inside().all(|p| own(&p) || only_ours(&p).is_ok()) {
        inside().filter(|p| !own(p)).for_each(|p| _ = empty(&p));
        abandon(dir);
    }
}

/// Out of sight in one step, which fails as a whole when any of it is in use.
fn aside(dir: &Path) -> Result<PathBuf, String> {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let to = free(dir.parent().ok_or("This is no folder of a scan")?, &format!("{GOING}{name}"))?;
    rename(dir, &to).map(|()| to)
}

pub const CHANGED: &str = "It is not as it was any more when you were asked. Look at it again";

fn size(scan: &Path) -> u64 {
    scan.join(frames::FRAMES).metadata().map_or(0, |m| m.len())
}

/// Back to where it was, when not all of it is to go. Says where it is when that fails, too.
fn back(going: &Path, dir: &Path, why: &str) -> String {
    match rename(going, dir) {
        Ok(()) => why.to_string(),
        Err(_) => format!("{why}. It is in {} now and gets its name back when the program starts again", going.display()),
    }
}

/// Puts what was looked at aside into the Recycle Bin. It gets its name back first, as the bin
/// brings it back to where it was last.
fn throw(going: &Path, dir: &Path) -> Result<(), String> {
    rename(going, dir).map_err(|e| back(going, dir, &e))?;
    let place = bin::put(dir)?;
    // What tests leave there is nobody's.
    #[cfg(all(test, windows))]
    bin::forget(&place);
    _ = place;
    Ok(())
}

/// Puts a scan into the Recycle Bin, if it still has as many `bytes` as whoever wants that was told.
pub fn delete(dir: &Path, bytes: u64) -> Result<(), String> {
    only_ours(dir)?;
    let going = aside(dir)?;
    // Nobody can reach it any more, so this stays true.
    if size(&going) != bytes {
        return Err(back(&going, dir, CHANGED));
    }
    if let Err(e) = only_ours(&going) {
        return Err(back(&going, dir, &e));
    }
    throw(&going, dir)?;
    frames::forget(dir);
    if let Some(project) = dir.parent().filter(|p| p.join(FILE).is_file()) {
        let gone = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if let Err(e) = change(project, |v| strike(v, &gone)) {
            eprintln!("{e}");
        }
    }
    Ok(())
}

/// The folders of the scans in a project that holds nothing else but what is ours.
fn only_scans(dir: &Path) -> Result<Vec<PathBuf>, String> {
    real(dir)?;
    let mut scans = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        if e.path().join(frames::FRAMES).is_file() {
            only_ours(&e.path())?;
            scans.push(e.path());
        } else if !PROJECTS_OWN.iter().any(|own| e.file_name() == *own) {
            return Err(format!("There is something else in its folder, \u{201c}{}\u{201d}. Take that out first", e.file_name().to_string_lossy()));
        }
    }
    Ok(scans)
}

/// Puts a project with all its scans into the Recycle Bin, if they are still as many, with as many
/// `bytes` in all, as whoever wants that was told.
pub fn delete_all(dir: &Path, scans: usize, bytes: u64) -> Result<(), String> {
    only_scans(dir)?;
    let going = aside(dir)?;
    // Another one may have come in until it was out of reach.
    match only_scans(&going) {
        Ok(all) if all.len() == scans && all.iter().map(|s| size(s)).sum::<u64>() == bytes => throw(&going, dir).map(|()| frames::forget(dir)),
        Ok(_) => Err(back(&going, dir, CHANGED)),
        Err(e) => Err(back(&going, dir, &e)),
    }
}

/// Held by the first program that uses this folder, as long as it runs.
#[cfg(windows)]
fn first(scans: &Path) -> Option<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // To write and delete, shared with nobody, and gone when it is closed.
    File::options().write(true).create(true).truncate(false).access_mode(0x4001_0000).share_mode(0).custom_flags(0x0400_0000).open(scans.join(".in-use")).ok()
}

#[cfg(not(windows))]
fn first(scans: &Path) -> Option<File> {
    File::open(scans).ok()
}

/// Takes away what is left of copies that were cut short. Gives back their names to scans and
/// projects whose deleting was cut short, as by a power cut, as long as there are frames in them.
/// Only when nothing else goes on yet; what it returns keeps other programs from doing so, for
/// which the work of this one would look cut short.
pub fn recover(scans: &Path) -> Option<File> {
    let first = first(scans)?;
    let inside = list(scans).into_iter().map(|p| scans.join(p));
    for parent in std::iter::once(scans.to_path_buf()).chain(inside) {
        for e in std::fs::read_dir(&parent).into_iter().flatten().flatten() {
            let (name, dir) = (e.file_name().to_string_lossy().into_owned(), e.path());
            // Never more than a part of what is whole elsewhere.
            if name.starts_with(COPYING) {
                if only_ours(&dir).is_ok() {
                    _ = empty(&dir);
                } else {
                    empty_project(&dir);
                }
            }
            let Some(before) = name.strip_prefix(GOING) else { continue };
            let whole = real(&dir).is_ok() && (dir.join(frames::FRAMES).is_file() || !frames::list(&dir).is_empty());
            if whole && let Err(e) = free(&parent, before).and_then(|to| rename(&dir, &to)) {
                eprintln!("{}: {e}", dir.display());
            }
        }
    }
    Some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("einstar-project-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A scan with known bytes in all its files.
    fn scan(parent: &Path, name: &str) -> PathBuf {
        let dir = parent.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for file in ["frames.bin", "scan.json", "mesh.bin"] {
            std::fs::write(dir.join(file), format!("{name} {file}")).unwrap();
        }
        dir
    }

    /// The same in a project.
    fn inside(project: &Path, name: &str) -> PathBuf {
        let dir = scan(project, name);
        enter(project, &dir);
        dir
    }

    fn whole(dir: &Path, name: &str) -> bool {
        ["frames.bin", "scan.json", "mesh.bin"].iter().all(|file| std::fs::read(dir.join(file)).is_ok_and(|b| b == format!("{name} {file}").as_bytes()))
    }

    fn names(dir: &Path) -> Vec<String> {
        scans_in(dir).into_iter().map(|e| e.folder).collect()
    }

    #[test]
    fn a_scan_is_copied_and_stays() {
        let scans = folder("copies");
        let (a, b) = (scan(&scans, "a"), scan(&scans, "b"));
        entitle(&b, "Left side").unwrap();
        let before = std::fs::read_dir(&scans).unwrap().count();
        assert!(list(&scans).is_empty());
        let bike = create(&scans, "Bike: frame?").unwrap();
        assert_eq!((bike.file_name().unwrap().to_str().unwrap(), called(&bike).as_str()), ("Bike frame", "Bike: frame?"));
        let mut share = 0.0;
        let copied = |from: &Path, share: &mut f64| copy(from, &bike, &mut |s| { *share = s; true }).unwrap().0;
        // Twice into the same project: each is a scan of its own.
        let all = [copied(&a, &mut share), copied(&b, &mut share), copied(&a, &mut share)];
        assert!(whole(&all[0], "a") && whole(&all[1], "b") && whole(&all[2], "a") && share == 1.0);
        assert_eq!((names(&bike), list(&scans)), (vec!["a".to_string(), "b".into(), "a (2)".into()], vec!["Bike frame".to_string()]));
        assert_eq!((name_of(&scans, &all[0]), frames::find(&scans, "Bike frame/a")), ("Bike frame/a".into(), Some(all[0].clone())));
        assert!(whole(&a, "a") && whole(&b, "b") && !a.join(TITLE).exists() && std::fs::read_dir(&scans).unwrap().count() == before + 1);
        // Its title goes along, and what it was copied from, also when it is called otherwise.
        entitle(&all[1], "Right side").unwrap();
        assert_eq!((title(&all[1]).as_deref(), title(&b).as_deref(), original(&scans, &all[1]).as_deref()), (Some("Right side"), Some("Left side"), Some("b")));
        // More was scanned into the copy, which is nowhere else.
        let copied = std::fs::read(all[1].join("frames.bin")).unwrap();
        std::fs::write(all[1].join("frames.bin"), [&copied[..], b" and more"].concat()).unwrap();
        assert!(original(&scans, &all[1]).is_none());
        // A copy of it in the same project goes with it.
        let again = copy(&all[1], &bike, &mut |_| true).unwrap().0;
        assert!(original(&scans, &again).as_deref() == Some("Bike frame/b") && outside(&scans, &again).is_none() && outside(&scans, &all[0]).as_deref() == Some("a"));
        std::fs::write(all[1].join("frames.bin"), copied).unwrap();
        // Scanned on since; then another one of that name; then none.
        std::fs::write(b.join("frames.bin"), "b frames.bin and more").unwrap();
        assert_eq!(original(&scans, &all[1]).as_deref(), Some("b"));
        std::fs::write(b.join("frames.bin"), "another one and more").unwrap();
        assert!(original(&scans, &all[1]).is_none() && original(&scans, &b).is_none());
        std::fs::remove_dir_all(&a).unwrap();
        assert!(original(&scans, &all[0]).is_none());
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn a_copy_that_is_stopped_leaves_nothing() {
        let scans = folder("stopped");
        let a = scan(&scans, "a");
        std::fs::write(a.join("frames.bin"), vec![7; 9 << 20]).unwrap();
        let p = create(&scans, "P").unwrap();
        let mut asked = 0;
        let stopped = copy(&a, &p, &mut |_| { asked += 1; asked < 2 }).unwrap_err();
        assert!(stopped.contains("stopped") && asked == 2 && names(&p).is_empty() && std::fs::read_dir(&p).unwrap().count() == 1);
        assert!(room(&scans).is_none_or(|free| free > 1 << 20) && weight(&a) > 9 << 20);
        // Cut short by the program's end.
        std::fs::create_dir(p.join(".copying a")).unwrap();
        std::fs::write(p.join(".copying a/frames.bin.part"), "half").unwrap();
        // Another program could still be at it.
        #[cfg(windows)]
        {
            let other = first(&scans).unwrap();
            assert!(recover(&scans).is_none() && p.join(".copying a/frames.bin.part").is_file());
            drop(other);
        }
        drop(recover(&scans).unwrap());
        assert!(!scans.join(".in-use").exists());
        assert!(std::fs::read_dir(&p).unwrap().count() == 1 && a.join("frames.bin").metadata().unwrap().len() == 9 << 20);
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn a_place_stays_when_the_scan_is_refined() {
        let scans = folder("lies");
        let p = create(&scans, "P").unwrap();
        let [a, _] = crate::both::tests::two(&p, "thing");
        let poses = Recording::open(&a).unwrap().poses(&Notes::load(&a).unwrap());
        let turn = |degrees: f64, t| { let (s, c) = degrees.to_radians().sin_cos(); Pose { r: [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], t } };
        let lies = Lies { pose: turn(40.0, [100.0, 20.0, -5.0]), how: "tags".into(), to: Some("second".into()), overlap: 0.4, apart: 0.1, say: Some("It fits well".into()) };
        lay(&p, "first", Some(&lies)).unwrap();
        let now = || { let all = places(&p); assert_eq!(all.len(), 1); all[0].1.pose };
        let middle = poses[3].unwrap().t;
        // How far off a place is where the scan is.
        let off = |a: &Pose, b: &Pose| { let at = |m: &Pose| Pose { r: m.r, t: m.apply(middle) }; at(a).distance(&at(b)) };
        assert!(off(&now(), &lies.pose).0 < 1e-6);
        // The space moves as a whole, each camera a little by itself, and one goes far off.
        let by = turn(0.0, [8.0, -16.0, 24.0]);
        let mut notes = Notes::load(&a).unwrap();
        let little = |k: usize, p: Pose| { let t = by.apply(p.t); Pose { r: turn(0.01 * (k % 3) as f64, [0.0; 3]).after(&p).r, t: [t[0] + 0.02 * (k % 5) as f64, t[1], t[2] + if k == 0 { 90.0 } else { 0.0 }] } };
        notes.poses = poses.iter().enumerate().map(|(k, p)| p.map(|p| little(k, p))).collect();
        notes.save(&a).unwrap();
        let (now_there, right) = (now(), lies.pose.after(&by.inverse()));
        let there = |m: &Pose| Pose { r: m.r, t: m.apply(by.apply(middle)) };
        let (mm, degrees) = there(&now_there).distance(&there(&right));
        assert!(mm < 0.3 && degrees < 0.05, "{mm} {degrees}");
        // Its entry goes along with everything else that is known of it.
        lay(&p, "first", None).unwrap();
        assert!(places(&p).is_empty() && names(&p).contains(&"first".to_string()));
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn the_last_step_is_taken_back_as_long_as_its_scans_lie_there() {
        let scans = folder("undo");
        let p = create(&scans, "P").unwrap();
        crate::both::tests::two(&p, "thing");
        let at = |x: f64| Lies { pose: Pose { r: Pose::default().r, t: [x, 0.1, -0.3] }, how: "shape".into(), to: None, overlap: 0.4, apart: 0.1, say: None };
        let lie = || places(&p).into_iter().map(|(folder, l)| (folder, l.pose.t[0].round())).collect::<Vec<_>>();
        let both = |a: &Lies, b: &Lies, step| lay_all(&p, &[("first", Some(a)), ("second", Some(b))], step).unwrap();
        // The first time there was no place at all.
        both(&at(0.0), &at(7.0), Some("Put in Place"));
        assert_eq!((undo(&p).unwrap().as_deref(), lie(), undo(&p).unwrap()), (Some("Put in Place"), vec![], None));
        both(&at(0.0), &at(7.0), Some("Put in Place"));
        let was = places(&p).into_iter().map(|l| l.1.pose).collect::<Vec<_>>();
        both(&at(1.0), &at(9.0), Some("Fit All Together"));
        // Names and what is shown have nothing to do with it.
        call(&p, "Other").unwrap();
        hide(&p, "first", true).unwrap();
        assert_eq!(undoes(&p).as_deref(), Some("Fit All Together"));
        undo(&p).unwrap();
        assert!(places(&p).iter().zip(&was).all(|(l, w)| l.1.pose.distance(w).0 == 0.0) && called(&p) == "Other" && hidden(&p) == ["first"]);
        // One of them was laid elsewhere since, or is gone.
        both(&at(1.0), &at(9.0), Some("Fit All Together"));
        lay(&p, "second", Some(&at(3.0))).unwrap();
        assert_eq!((undoes(&p), undo(&p).unwrap(), lie()[1].1), (None, None, 3.0));
        both(&at(1.0), &at(9.0), Some("Fit All Together"));
        change(&p, |v| strike(v, "second")).unwrap();
        assert_eq!((undoes(&p), undo(&p).unwrap()), (None, None));
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn nothing_but_a_scan_that_is_there_is_found() {
        let scans = folder("names");
        scan(&scans, "a");
        scan(&scans.join("P"), "b");
        scan(&scans, ".deleted c");
        for wrong in ["", "/", "P", "P/", "/b", "P/a", "a/b", "../names/a", "P/../a", "./a", "P/.", "P\\b", "P/b/", ".deleted c", "p/b", "C:", "C:/", "P/C:", "//server/share", "P/../../names/a"] {
            assert_eq!(frames::find(&scans, wrong), None, "{wrong}");
        }
        // Without its file it is a project, too.
        assert!(frames::find(&scans, "P/b").is_some() && find(&scans, "P").is_some() && find(&scans, "a").is_none() && find(&scans, "..").is_none());
        assert_eq!(frames::list(&scans).len(), 1);
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn a_damaged_file_loses_no_scan() {
        let scans = folder("damaged");
        let p = create(&scans, "P").unwrap();
        inside(&p, "a");
        std::fs::write(p.join(FILE), "{\"title\": \"My").unwrap();
        assert_eq!((names(&p), called(&p)), (vec!["a".to_string()], "P".to_string()));
        call(&p, "Mine").unwrap();
        assert_eq!((names(&p), called(&p)), (vec!["a".to_string()], "Mine".to_string()));
        assert_eq!(std::fs::read(p.join("project.json.bad")).unwrap(), b"{\"title\": \"My");
        // What a later program writes there stays.
        put(&p.join(FILE), &json!({ "title": "x", "later": 3, "scans": [{ "folder": "gone" }, { "folder": "a", "place": [1] }] })).unwrap();
        inside(&p, "b");
        let v = read(&p).unwrap();
        assert!(v["later"] == 3 && v["scans"][1]["place"] == json!([1]) && names(&p) == ["a", "b"], "{v}");
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn only_what_is_ours_is_deleted() {
        let scans = folder("deletes");
        let (a, b) = (scan(&scans, "a"), scan(&scans, "b"));
        std::fs::write(a.join("photo.jpg"), "mine").unwrap();
        assert!(delete(&a, 12).unwrap_err().contains("photo.jpg") && whole(&a, "a") && a.join("photo.jpg").exists());
        std::fs::remove_file(a.join("photo.jpg")).unwrap();
        std::fs::create_dir(a.join("more")).unwrap();
        assert!(delete(&a, 12).is_err() && whole(&a, "a"));
        // Grown since the person was told what goes.
        assert!(delete(&b, 3).unwrap_err().contains("not as it was") && whole(&b, "b"));
        delete(&b, 12).unwrap();
        assert!(!b.exists() && std::fs::read_dir(&scans).unwrap().count() == 1);

        let p = create(&scans, "P").unwrap();
        let c = inside(&p, "c");
        std::fs::write(p.join("list.txt"), "mine").unwrap();
        assert!(delete_all(&p, 1, 12).is_err() && whole(&c, "c"));
        std::fs::remove_file(p.join("list.txt")).unwrap();
        std::fs::write(c.join("list.txt"), "mine").unwrap();
        assert!(delete_all(&p, 1, 12).is_err() && whole(&c, "c") && called(&p) == "P");
        std::fs::remove_file(c.join("list.txt")).unwrap();
        // One that was started and has anything in it is not taken back.
        abandon(&p);
        assert!(whole(&c, "c"));
        let d = inside(&p, "d");
        assert!(delete_all(&p, 1, 12).unwrap_err().contains("not as it was") && whole(&c, "c") && whole(&d, "d"));
        delete_all(&p, 2, 24).unwrap();
        assert!(!p.exists() && whole(&a, "a") && std::fs::read_dir(&scans).unwrap().count() == 1);
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn what_was_cut_short_comes_back() {
        let scans = folder("recover");
        let p = scans.join("P");
        scan(&scans, "a");
        scan(&scans, ".deleted a");
        scan(&p, ".deleted b");
        scan(&p, "c");
        scan(&scans.join(".deleted Q"), "d");
        // The frames were gone already.
        std::fs::create_dir(scans.join(".deleted e")).unwrap();
        recover(&scans);
        assert!(whole(&scans.join("a"), "a") && whole(&scans.join("a (2)"), ".deleted a") && whole(&p.join("b"), ".deleted b") && whole(&scans.join("Q/d"), "d"));
        assert!(names(&p) == ["b", "c"] && list(&scans) == ["P", "Q"] && frames::list(&scans).len() == 2);
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn a_folder_never_takes_the_place_of_another() {
        let scans = folder("places");
        let a = scan(&scans, "a");
        std::fs::create_dir(scans.join("empty")).unwrap();
        assert!(rename(&a, &scans.join("empty")).is_err() && whole(&a, "a"));
        std::fs::remove_dir_all(&scans).unwrap();
    }

    /// A file as long as 5 TB that takes nothing on the disk.
    #[cfg(windows)]
    fn endless(file: &Path) -> u64 {
        use std::os::windows::io::AsRawHandle;
        unsafe extern "system" {
            fn DeviceIoControl(file: *mut std::ffi::c_void, what: u32, give: *const u8, n: u32, get: *mut u8, m: u32, got: *mut u32, later: *mut std::ffi::c_void) -> i32;
        }
        let out = File::create(file).unwrap();
        let mut got = 0;
        // SAFETY: the file is open, and nothing is given or taken but the number of bytes.
        assert!(unsafe { DeviceIoControl(out.as_raw_handle(), 0x0009_00c4, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut got, std::ptr::null_mut()) } != 0);
        out.set_len(5 << 40).unwrap();
        5 << 40
    }

    #[cfg(windows)]
    #[test]
    fn what_the_bin_does_not_take_stays() {
        let scans = folder("large");
        let p = create(&scans, "P").unwrap();
        let (a, b) = (inside(&p, "a"), inside(&p, "b"));
        let bytes = endless(&b.join("frames.bin"));
        let stays = || whole(&a, "a") && size(&b) == bytes && std::fs::read(b.join("scan.json")).unwrap() == b"b scan.json" && names(&p) == ["a", "b"];
        for done in [delete(&b, bytes), delete_all(&p, 2, 12 + bytes)] {
            assert!(done.as_ref().is_err_and(|e| e.contains("too large")) && stays(), "{done:?}");
        }
        assert!(std::fs::read_dir(&scans).unwrap().count() == 1);
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn what_is_in_use_stays_as_it_was() {
        let scans = folder("used");
        let a = scan(&scans, "a");
        let open = File::open(a.join("frames.bin")).unwrap();
        assert!(delete(&a, 12).unwrap_err().contains("in use"));
        assert!(whole(&a, "a") && std::fs::read_dir(&scans).unwrap().count() == 1);
        // Let go of a moment later, as the program does with the scan that was open.
        let later = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(open);
        });
        delete(&a, 12).unwrap();
        assert!(!a.exists());
        later.join().unwrap();
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn links_are_left_alone() {
        let (scans, far) = (folder("links"), folder("links-far"));
        let there = scan(&far, "theirs");
        let link = scans.join("link");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&there).output().unwrap();
        assert!(made.status.success());
        let p = create(&scans, "P").unwrap();
        assert!(delete(&link, 17).is_err() && entitle(&link, "x").is_err() && !there.join(TITLE).exists() && whole(&there, "theirs"));
        // One inside a project keeps that from being deleted.
        std::fs::rename(&link, p.join("link")).unwrap();
        assert!(delete_all(&p, 1, 12).is_err() && whole(&there, "theirs"));
        std::fs::remove_dir(p.join("link")).unwrap();
        assert!(whole(&there, "theirs"));
        for dir in [scans, far] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
