//! Projects and the scans in them. What copies or deletes folders is in `project`; here is when
//! that may be done, and what becomes of the scan that is open.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{leave, name_of, no, queue, Answer, Env, Kind, Refusal, BUSY, NO_SCAN, NO_SCAN_HINT};
use crate::both::Place;
use crate::export::Baking;
use crate::joiner::Task;
use crate::live::Joining;
use crate::{frames, make, project};

const NO_PROJECT: &str = "This project is not there";
const NO_PROJECT_HINT: &str = "project.list gives the names";

/// The folder of the scan asked for.
pub(super) fn scan(env: &Env, p: &Value) -> Result<PathBuf, Refusal> {
    frames::find(env.scans, p["name"].as_str().unwrap_or_default()).ok_or_else(|| Refusal { kind: Kind::Missing, why: NO_SCAN.into(), hint: NO_SCAN_HINT.into() })
}

/// The folder of a project.
pub(super) fn folder(scans: &Path, name: &str) -> Result<PathBuf, Refusal> {
    project::find(scans, name).ok_or_else(|| Refusal { kind: Kind::Missing, why: NO_PROJECT.into(), hint: NO_PROJECT_HINT.into() })
}

pub(super) fn last(dir: &Path) -> String {
    dir.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// A name as a person writes it.
fn title(p: &Value) -> Result<Option<String>, Refusal> {
    let Some(text) = p["title"].as_str() else { return Ok(None) };
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 100 || text.chars().any(char::is_control) {
        return no(Kind::Bad, "This name cannot be used. Take one of up to 100 letters", "");
    }
    Ok(Some(text.into()))
}

/// Folders only go while nobody works on any scan: two can be in use at once, and the work
/// would find nothing where its scan was.
pub(super) fn resting(env: &Env) -> Result<(), Refusal> {
    let j = &env.shared.lock().joining;
    if j.on {
        return no(Kind::Conflict, "Scanning is on. Pause first", "scan.pause");
    }
    if j.busy() || j.editing.busy() || j.baking.is_some() { no(Kind::Conflict, BUSY, super::WAIT) } else { Ok(()) }
}

/// Leaves the scan that is open for an empty one in this project, or in none. The thread that
/// has its files open lets go of them then. Returns which start that is, to see later whether
/// something else was begun. With a scan that `goes`, nothing of it has to be kept.
pub(super) fn clear(env: &Env, project: Option<String>, goes: bool) -> Result<u64, Refusal> {
    kept(env)?;
    let mut done = Ok(0);
    env.shared.update(|s| {
        // Things may have changed since `resting`.
        done = if s.joining.on || s.joining.busy() || s.joining.editing.busy() { no(Kind::Conflict, BUSY, super::WAIT) } else { leave(s, &json!({ "discard_unsaved": goes })).map(|_| 0) };
        if done.is_ok() {
            super::begin(s);
            s.joining.project = project;
            done = Ok(s.joining.start);
        }
    });
    done
}

/// Waits until the thread that owns the scan has written down what was cut last, also in one that was just left.
pub(super) fn kept(env: &Env) -> Result<(), Refusal> {
    // Who cannot do without it asks for it.
    _ = super::keep_mesh(env.shared, env.scans);
    let begun = Instant::now();
    let mut s = env.shared.lock();
    while s.joining.left.is_some() || s.joining.saved.is_some() && s.joining.kept != s.joining.finish {
        if begun.elapsed() > Duration::from_secs(5) {
            return no(Kind::Conflict, super::BUILDS, super::WAIT);
        }
        s = env.shared.wait(s, Duration::from_millis(100));
    }
    Ok(())
}

/// Opens a scan after another one was deleted. Someone may have begun another one meanwhile, as
/// with the button on the scanner; then that stays.
fn reopen(env: &Env, dir: PathBuf, start: u64) {
    if let Err(e) = open(env, dir, |j| j.start == start && !j.on && j.frames == 0) {
        eprintln!("{}", e.why);
    }
}

/// Opens a scan, if it is still as it has to be for that.
pub(super) fn open(env: &Env, dir: PathBuf, still: impl Fn(&Joining) -> bool) -> Result<(), Refusal> {
    // One that the disk takes now is not left behind.
    _ = super::keep_mesh(env.shared, env.scans);
    let project = project::of(&project::name_of(env.scans, &dir));
    let mut done = Ok(());
    env.shared.update(|s| {
        if !still(&s.joining) {
            return;
        }
        done = leave(s, &Value::Null).and_then(|_| queue(s, Task::Open(dir), "opening", false)).map(|_| ());
        if done.is_ok() {
            s.joining.project = project;
        }
    });
    done
}

pub(super) fn changed(env: &Env) {
    env.shared.update(|s| s.listed += 1);
}

pub fn list(env: &Env, _: &Value) -> Answer {
    let open = env.shared.lock().joining.project.clone();
    let mesh = |dir: &Path| dir.join(make::FILE).metadata().ok().map(|m| m.len());
    let projects: Vec<_> = project::list(env.scans)
        .into_iter()
        .map(|name| {
            let dir = env.scans.join(&name);
            let (hidden, places, joined) = (project::hidden(&dir), project::places(&dir), project::joined(&dir));
            let place = |folder: &str| places.iter().find(|p| p.0 == folder).map(|p| p.1.json());
            let scans: Vec<_> = project::scans_in(&dir).into_iter().map(|e| json!({ "name": format!("{name}/{}", e.folder), "title": e.title, "bytes": e.bytes, "hidden": hidden.contains(&e.folder), "place": place(&e.folder), "joined": joined.contains(&e.folder), "mesh": mesh(&dir.join(&e.folder)), "copy_of": project::original(env.scans, &dir.join(&e.folder)) })).collect();
            json!({ "name": name, "title": project::called(&dir), "scans": scans, "undo": project::undoes(&dir) })
        })
        .collect();
    let alone: Vec<_> = frames::list(env.scans).into_iter().map(|(name, bytes)| json!({ "title": project::title(&env.scans.join(&name)), "mesh": mesh(&env.scans.join(&name)), "name": name, "bytes": bytes })).collect();
    Ok(json!({ "folder": env.scans, "open": open, "projects": projects, "scans": alone, "free": project::room(env.scans) }))
}

/// A new project with nothing in it.
pub fn new(env: &Env, p: &Value) -> Answer {
    let asked = title(p)?;
    resting(env)?;
    leave(&env.shared.lock(), &Value::Null)?;
    let title = asked.unwrap_or_else(|| {
        let taken: Vec<String> = project::list(env.scans).iter().map(|n| project::called(&env.scans.join(n))).collect();
        (1..).map(|n| format!("Project {n}")).find(|t| !taken.contains(t)).expect("one is free")
    });
    let dir = project::create(env.scans, &title).or_else(|e| no(Kind::Conflict, format!("The project could not be made: {e}"), ""))?;
    changed(env);
    clear(env, Some(last(&dir)), false)?;
    Ok(json!({ "project": last(&dir), "title": title }))
}

/// Opens a project with the scan that was open in it last.
pub fn enter(env: &Env, p: &Value) -> Answer {
    let name = p["project"].as_str().unwrap_or_default();
    let dir = folder(env.scans, name)?;
    let scan = project::latest(&dir);
    match &scan {
        Some(scan) => open(env, scan.clone(), |_| true)?,
        None => _ = clear(env, Some(name.into()), false)?,
    }
    Ok(json!({ "project": name, "scan": scan.map(|d| project::name_of(env.scans, &d)) }))
}

pub fn close(env: &Env, _: &Value) -> Answer {
    let was = env.shared.lock().joining.project.clone();
    clear(env, None, false)?;
    Ok(json!({ "left": was }))
}

pub fn rename(env: &Env, p: &Value) -> Answer {
    let dir = folder(env.scans, p["project"].as_str().unwrap_or_default())?;
    let Some(title) = title(p)? else { return no(Kind::Bad, "A name is needed", "") };
    let _one = project::alone();
    project::call(&dir, &title).or_else(|e| no(Kind::Conflict, format!("The name could not be saved: {e}"), ""))?;
    changed(env);
    Ok(json!({ "title": title }))
}

pub fn rename_scan(env: &Env, p: &Value) -> Answer {
    let dir = scan(env, p)?;
    let Some(title) = title(p)? else { return no(Kind::Bad, "A name is needed", "") };
    let _one = project::alone();
    project::entitle(&dir, &title).or_else(|e| no(Kind::Conflict, format!("The name could not be saved: {e}"), ""))?;
    changed(env);
    Ok(json!({ "title": title }))
}

/// Shows a scan of a project beside the open one, or hides it.
pub fn show(env: &Env, p: &Value) -> Answer {
    let (project, dir) = inside(env, p)?;
    let show = p["show"] == true;
    {
        let _one = project::alone();
        project::hide(&project, &last(&dir), !show).or_else(|e| no(Kind::Conflict, format!("This could not be saved: {e}"), ""))?;
    }
    changed(env);
    Ok(json!({ "shown": show }))
}

/// The scan asked for and the project it is in.
fn inside(env: &Env, p: &Value) -> Result<(PathBuf, PathBuf), Refusal> {
    let dir = scan(env, p)?;
    let Some(project) = dir.parent().filter(|d| *d != env.scans).map(Path::to_path_buf) else {
        return no(Kind::Conflict, "This scan is in no project", "scan.import brings it into one");
    };
    Ok((project, dir))
}

/// Has it looked for where a scan lies in its project.
pub fn place(env: &Env, p: &Value) -> Answer {
    let (project, dir) = inside(env, p)?;
    let joined = project::joined(&project);
    if joined.contains(&last(&dir)) {
        return no(Kind::Conflict, "This scan was made of the others and lies where they do", "");
    }
    let others: Vec<PathBuf> = project::scans_in(&project).into_iter().filter(|e| !joined.contains(&e.folder)).map(|e| project.join(e.folder)).filter(|d| *d != dir).collect();
    let told = match (p["way"].as_str(), super::told(p)?) {
        (None, told) => told,
        (Some("tags"), Place::Found) => Place::Tags,
        (Some("stickers"), Place::Found) => Place::Stickers,
        (Some(_), Place::Found) => Place::Shape,
        _ => return no(Kind::Bad, "Give either a way to look for it, or a place or points", ""),
    };
    let against = if let Some(to) = p["to"].as_str() {
        let Some(to) = frames::find(env.scans, to).filter(|d| others.contains(d)) else {
            return no(Kind::Missing, "There is no such other scan in this project", "project.list gives the names");
        };
        vec![to]
    } else {
        let mut placed: Vec<PathBuf> = project::places(&project).into_iter().map(|(folder, _)| project.join(folder)).filter(|d| others.contains(d)).collect();
        if placed.is_empty() {
            let open = name_of(&env.shared.lock().joining).cloned().map(|n| env.scans.join(n));
            placed.extend(others.iter().find(|d| open.as_ref() == Some(d)).or(others.first()).cloned());
        }
        placed
    };
    if against.is_empty() {
        return no(Kind::Conflict, "There is no other scan in this project to put it against", "");
    }
    let told = match (told, &against[..]) {
        (Place::Found, _) => None,
        (way @ (Place::Tags | Place::Stickers | Place::Shape), _) => Some((way, Default::default())),
        (told, [to]) => {
            // As both stand now, which is what was told goes by.
            let stands = |d: &Path| frames::Notes::load(d).map(|n| n.stands()).or_else(|e| no(Kind::Conflict, e, ""));
            Some((told, [stands(to)?, stands(&dir)?]))
        }
        _ => return no(Kind::Bad, "Say against which scan", "Give to, too"),
    };
    let mut done = no(Kind::Conflict, BUSY, super::WAIT);
    env.shared.update(|s| {
        if s.joining.on || s.joining.baking.is_some() {
            return;
        }
        done = queue(s, Task::Put(against, dir, told), "placing", false);
        if done.is_ok() {
            s.joining.adding = None;
        }
    });
    done
}

/// Has it lay all scans of the open project on each other at once.
pub fn settle(env: &Env, _: &Value) -> Answer {
    let Some(name) = env.shared.lock().joining.project.clone() else {
        return no(Kind::Conflict, "No project is open", "project.open opens one");
    };
    let project = env.scans.join(name);
    if project::places(&project).len() < 2 {
        return no(Kind::Conflict, "Put at least two scans of this project in place first", "scan.place does that");
    }
    let mut done = no(Kind::Conflict, BUSY, super::WAIT);
    env.shared.update(|s| {
        if !s.joining.on && s.joining.baking.is_none() {
            done = queue(s, Task::Settle(project), "fitting the scans together", false);
        }
    });
    done
}

pub fn unplace(env: &Env, p: &Value) -> Answer {
    let (project, dir) = inside(env, p)?;
    {
        let _one = project::alone();
        project::lay_all(&project, &[(&last(&dir), None)], Some("Take out of its place")).or_else(|e| no(Kind::Conflict, format!("This could not be saved: {e}"), ""))?;
    }
    changed(env);
    Ok(json!({ "name": project::name_of(env.scans, &dir) }))
}

/// Has it make one scan of all in the open project that are in place.
pub fn join_all(env: &Env, p: &Value) -> Answer {
    /// Has to stay free, so that scanning can go on.
    const SPARE: u64 = 1 << 30;
    let Some(name) = env.shared.lock().joining.project.clone() else {
        return no(Kind::Conflict, "No project is open", "project.open opens one");
    };
    let project = env.scans.join(&name);
    let places = project::places(&project);
    if places.len() < 2 {
        return no(Kind::Conflict, "Put at least two scans of this project in place first", "scan.place does that");
    }
    resting(env)?;
    // What was cut last is to stay away.
    kept(env)?;
    let need = places.iter().map(|(folder, _)| project::weight(&project.join(folder))).sum::<u64>();
    if let Some(free) = project::room(&project).filter(|free| *free < need + SPARE) {
        return no(Kind::Conflict, format!("There is not enough room on the disk. The new scan takes {}, and {} are free", size(need), size(free)), "");
    }
    let mut done = no(Kind::Conflict, BUSY, super::WAIT);
    env.shared.update(|s| {
        if !s.joining.on && s.joining.baking.is_none() && s.joining.project.as_ref() == Some(&name) {
            done = leave(s, p).and_then(|_| queue(s, Task::Whole(project), "making one scan of all", false));
            if done.is_ok() {
                s.joining.project = Some(name);
            }
        }
    });
    done
}

/// Lays the scans of the open project where they were before the last step.
pub fn undo(env: &Env, _: &Value) -> Answer {
    let Some(name) = env.shared.lock().joining.project.clone() else {
        return no(Kind::Conflict, "No project is open", "project.open opens one");
    };
    let undone = {
        let _one = project::alone();
        project::undo(&env.scans.join(name)).or_else(|e| no(Kind::Conflict, format!("This could not be saved: {e}"), ""))?
    };
    let Some(step) = undone else { return no(Kind::Conflict, "There is no step to take back", "") };
    changed(env);
    Ok(json!({ "undone": step }))
}

/// Has to stay free, so that scanning can go on.
pub const SPARE: u64 = 1 << 30;

/// Copies another scan into a project. That one stays as it is.
pub fn import(env: &Env, p: &Value) -> Answer {
    let from = scan(env, p)?;
    let open_project = env.shared.lock().joining.project.clone();
    let Some(name) = p["project"].as_str().map(String::from).or(open_project) else {
        return no(Kind::Conflict, "No project is open. Make or open one first", "project.new or project.open, or give project");
    };
    let into = folder(env.scans, &name)?;
    resting(env)?;
    // What was cut last is to be in the copy.
    kept(env)?;
    let need = project::weight(&from);
    if let Some(free) = project::room(&into).filter(|free| *free < need + SPARE) {
        return no(Kind::Conflict, format!("There is not enough room on the disk. The copy takes {}, and {} are free", size(need), size(free)), "");
    }
    let (to, bytes) = {
        let work = Baking::start(env.shared, env.off).or_else(|e| no(Kind::Conflict, e, super::WAIT))?;
        project::copy(&from, &into, &mut |share| work.goes_on("Bringing a scan in", share)).or_else(|e| no(Kind::Conflict, e, ""))?
    };
    changed(env);
    // The first one of a project is what someone wants to see next.
    if project::scans_in(&into).len() == 1
        && let Err(e) = open(env, to.clone(), |j| j.project.as_ref() == Some(&name) && j.saved.is_none() && j.frames == 0 && !j.on && !j.busy())
    {
        eprintln!("{}", e.why);
    }
    Ok(json!({ "name": project::name_of(env.scans, &to), "bytes": bytes }))
}

pub fn delete(env: &Env, p: &Value) -> Answer {
    let dir = scan(env, p)?;
    resting(env)?;
    let _one = project::alone();
    // Somebody else may have deleted it while this waited.
    scan(env, p)?;
    let name = project::name_of(env.scans, &dir);
    // The question may have promised that there is another one.
    if p.get("copy_of").is_some_and(|told| told.as_str() != project::original(env.scans, &dir).as_deref()) {
        return no(Kind::Conflict, project::CHANGED, "");
    }
    let was_open = { let s = env.shared.lock(); name_of(&s.joining) == Some(&name) };
    let cleared = if was_open { Some(clear(env, project::of(&name), true)?) } else { None };
    let done = project::delete(&dir, p["bytes"].as_u64().unwrap_or_default());
    changed(env);
    let next = match &done {
        Ok(()) => dir.parent().filter(|d| *d != env.scans).and_then(project::latest),
        Err(_) => Some(dir.clone()).filter(|d| d.is_dir()),
    };
    if let (Some(next), Some(start)) = (next, cleared) {
        reopen(env, next, start);
    }
    done.or_else(|e| no(Kind::Conflict, e, dir.display().to_string()))?;
    Ok(json!({ "deleted": name }))
}

pub fn delete_project(env: &Env, p: &Value) -> Answer {
    let name = p["project"].as_str().unwrap_or_default();
    let dir = folder(env.scans, name)?;
    resting(env)?;
    let _one = project::alone();
    folder(env.scans, name)?;
    if p["only_here"].as_u64().is_some_and(|told| told as usize != only_here(env.scans, &dir)) {
        return no(Kind::Conflict, project::CHANGED, "");
    }
    let was_open = env.shared.lock().joining.project.as_deref() == Some(name);
    let cleared = if was_open { Some(clear(env, None, true)?) } else { None };
    let count = |key: &str| p[key].as_u64().unwrap_or_default();
    let done = project::delete_all(&dir, count("scans") as usize, count("bytes"));
    changed(env);
    if let Err(e) = done {
        if let (Some(start), Some(scan)) = (cleared, project::latest(&dir)) {
            reopen(env, scan, start);
        }
        return no(Kind::Conflict, e, dir.display().to_string());
    }
    Ok(json!({ "deleted": name }))
}

/// How many scans of a project nothing is left of when it goes.
fn only_here(scans: &Path, dir: &Path) -> usize {
    project::scans_in(dir).iter().filter(|e| project::outside(scans, &dir.join(&e.folder)).is_none()).count()
}

pub(super) fn size(bytes: u64) -> String {
    match bytes.div_ceil(1_000_000) {
        mb if mb < 1000 => format!("{mb} MB"),
        mb => format!("{:.1} GB", mb as f64 / 1000.0),
    }
}

const BIN: &str = "It goes to the Recycle Bin and can be brought back from there";

/// What goes by deleting this, for the question before it. None for other commands.
pub fn lost(id: &str, scans: &Path, p: &Value) -> Result<Option<String>, Refusal> {
    Ok(match id {
        "scan.delete" => {
            let env_name = p["name"].as_str().unwrap_or_default();
            let Some(dir) = frames::find(scans, env_name) else { return no(Kind::Missing, NO_SCAN, NO_SCAN_HINT) };
            let bytes = dir.join(frames::FRAMES).metadata().map_or(0, |m| m.len());
            let called = project::title(&dir).unwrap_or_else(|| last(&dir));
            Some(match project::original(scans, &dir) {
                Some(from) => format!("This deletes the project's copy of the scan \u{201c}{called}\u{201d} ({}), with what was cut, refined and meshed in it. The scan it was copied from, \u{201c}{from}\u{201d}, stays as it is. {BIN}", size(bytes)),
                None => format!("This deletes the scan \u{201c}{called}\u{201d}, with its frames and mesh ({}). No other scan has all of its frames. {BIN}", size(bytes)),
            })
        }
        "project.delete" => {
            let dir = folder(scans, p["project"].as_str().unwrap_or_default())?;
            let all = project::scans_in(&dir);
            let (n, bytes) = (all.len(), all.iter().map(|e| e.bytes).sum());
            let only_here = only_here(scans, &dir);
            let what = match n {
                0 => "which is empty".into(),
                1 => format!("with the scan in it ({})", size(bytes)),
                n => format!("with all {n} scans in it ({})", size(bytes)),
            };
            Some(format!("This deletes the project \u{201c}{}\u{201d}, {what}{}. {BIN}", project::called(&dir), match only_here {
                0 => ". What was copied from other scans stays there as it is".into(),
                k if k < n => format!(". {k} of them are only here, and what the others were copied from stays as it is"),
                _ => String::new(),
            }))
        }
        _ => None,
    })
}
