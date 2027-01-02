//! A whole project, or a scan that is in none, as one file: saving it, opening it, and looking
//! into it. What packs and unpacks is in `packed`; here is when that may be done.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::projects::{changed, clear, folder, kept, last, open, resting, scan, size};
use super::{asked_file, at_least, fresh, leave, name_of, no, object, on_drive, path_of, typed, Answer, Env, Kind, Refusal};
use crate::export::Baking;
use crate::packed::{self, Packed, ENDING};
use crate::{frames, project};

pub fn save_takes() -> Value {
    object(
        json!({
            "project": typed("string", "As project.list gives it; without it and scan, what is open"),
            "scan": typed("string", "Only this scan, as scan.list gives it"),
            "path": typed("string", &format!("Full path of the file, ending in .{ENDING}; without it a new one in the folder exports")),
            "overwrite": typed("boolean", "Replaces a file with this name"),
        }),
        &[],
    )
}

pub fn save_gives() -> Value {
    at_least(json!({ "file": { "type": "string" }, "bytes": { "type": "integer" }, "title": { "type": "string" }, "scans": typed("integer", "How many are in it") }))
}

/// The folder of what is to be saved.
fn wanted(env: &Env, p: &Value) -> Result<PathBuf, Refusal> {
    match (p["project"].as_str(), p["scan"].as_str()) {
        (Some(_), Some(_)) => no(Kind::Bad, "Save either a project or a scan", "Give project or scan, not both"),
        (Some(name), None) => folder(env.scans, name),
        (None, Some(name)) => scan(env, &json!({ "name": name })),
        (None, None) => {
            let (project, scan) = { let s = env.shared.lock(); (s.joining.project.clone(), name_of(&s.joining).cloned()) };
            let dir = project.and_then(|n| project::find(env.scans, &n)).or_else(|| frames::find(env.scans, &scan?));
            dir.ok_or_else(|| Refusal { kind: Kind::Conflict, why: "There is nothing open that could be saved. Scan something or open a project first".into(), hint: "Or give project or scan".into() })
        }
    }
}

pub fn save(env: &Env, p: &Value) -> Answer {
    let dir = wanted(env, p)?;
    let given = asked_file(p, ENDING)?;
    resting(env)?;
    // What was cut last is to be in it.
    kept(env)?;
    let title = packed::called(&dir);
    let file = match given {
        Some(file) => file,
        None => fresh(env, &project::plain(&title), &[ENDING])?,
    };
    let saved = {
        let work = Baking::start(env.shared, env.off).or_else(|e| no(Kind::Conflict, e, super::WAIT))?;
        packed::save(&dir, &file, p["overwrite"] == true, &mut |share| work.goes_on("Saving the project", share)).or_else(|e| no(Kind::Conflict, e, ""))?
    };
    Ok(json!({ "file": file, "bytes": saved.bytes, "title": title, "scans": saved.scans }))
}

fn the_file() -> Value {
    typed("string", &format!("Full path of a file ending in .{ENDING}"))
}

pub fn open_takes() -> Value {
    object(json!({ "path": the_file(), "again": typed("boolean", "Makes a second project of a file that was opened or saved here before") }), &["path"])
}

pub fn open_gives() -> Value {
    at_least(json!({
        "name": typed("string", "What it is called for these commands now"), "kind": typed("string", "project, or scan for one in none"), "title": { "type": "string" },
        "new": typed("boolean", "False when it was here already; that is opened as it is now, with what was done since"),
        "scan": { "type": ["string", "null"], "description": "The scan that is being opened" },
        "waits": { "type": ["string", "null"], "description": "Why it is here now but was not opened; open it with project.open or scan.open" },
    }))
}

/// A file someone named, looked into.
fn look(p: &Value) -> Result<Packed, Refusal> {
    let file = path_of(p);
    on_drive(&file)?;
    if !file.is_file() {
        return no(Kind::Missing, "This file is not there", file.display().to_string());
    }
    Packed::read(&file).or_else(|e| no(Kind::Bad, e, file.display().to_string()))
}

/// What this file was saved from or unpacked to here.
fn here(env: &Env, packed: &Packed) -> Option<PathBuf> {
    packed::known(env.scans, &packed.id)
}

pub fn open_file(env: &Env, p: &Value) -> Answer {
    /// Has to stay free, so that scanning can go on.
    const SPARE: u64 = 1 << 30;
    let mut packed = look(p)?;
    resting(env)?;
    // Before the long work, and once more after it.
    leave(&env.shared.lock(), &Value::Null)?;
    let was = here(env, &packed).filter(|_| p["again"] != true);
    let new = was.is_none();
    let dir = match was {
        Some(dir) => dir,
        None => {
            let need = packed.bytes();
            if let Some(free) = project::room(env.scans).filter(|free| *free < need.saturating_add(SPARE)) {
                return no(Kind::Conflict, format!("There is not enough room on the disk. The project takes {}, and {} are free", size(need), size(free)), "");
            }
            let work = Baking::start(env.shared, env.off).or_else(|e| no(Kind::Conflict, e, super::WAIT))?;
            packed.unpack(env.scans, &mut |share| work.goes_on("Opening the project", share)).or_else(|e| no(Kind::Conflict, e, ""))?
        }
    };
    changed(env);
    let alone = dir.join(frames::FRAMES).is_file();
    let scan = if alone { Some(dir.clone()) } else { project::latest(&dir) };
    let opened = match &scan {
        Some(scan) => open(env, scan.clone(), |_| true),
        None => clear(env, Some(last(&dir))).map(|_| ()),
    };
    // Something else may have begun meanwhile. It is here all the same, and once is enough.
    let waits = match opened {
        Err(e) if !new => return Err(e),
        opened => opened.err().map(|e| e.why),
    };
    let name = |d: &Path| project::name_of(env.scans, d);
    Ok(json!({ "name": name(&dir), "kind": if alone { "scan" } else { "project" }, "title": packed::called(&dir), "new": new, "scan": scan.as_deref().map(name), "waits": waits }))
}

pub fn info_takes() -> Value {
    object(json!({ "path": the_file() }), &["path"])
}

pub fn info_gives() -> Value {
    at_least(json!({
        "title": { "type": "string" }, "kind": typed("string", "project, or scan for one in none"),
        "scans": { "type": "array", "items": at_least(json!({ "name": { "type": "string" }, "title": { "type": ["string", "null"] }, "bytes": typed("integer", "Of its frames"), "mesh": { "type": ["integer", "null"], "description": "Bytes of its mesh" } })) },
        "bytes": typed("integer", "The room it takes when it is opened"), "program": typed("string", "What it was saved with"), "made": typed("string", "When, in UTC"), "version": typed("integer", "Of the format"),
        "here": { "type": ["string", "null"], "description": "The project or scan here that it was saved from or opened as before" },
        "unknown": typed("integer", "How many things in it only a newer version knows; they are left out when it is opened"),
    }))
}

pub fn info(env: &Env, p: &Value) -> Answer {
    let mut packed = look(p)?;
    let scans = packed.scans().or_else(|e| no(Kind::Bad, e, ""))?;
    let here = here(env, &packed).map(|d| project::name_of(env.scans, &d));
    Ok(json!({
        "title": packed.title, "kind": if packed.project { "project" } else { "scan" }, "scans": scans, "bytes": packed.bytes(),
        "program": packed.program, "made": packed.made, "version": packed.version, "here": here, "unknown": packed.unknown,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::tests::Rig;

    #[test]
    fn a_project_goes_into_a_file_and_comes_back() {
        let rig = Rig::new("files");
        let scans = rig.folder.join("scans");
        let open = |name: &str| rig.opened().as_deref() == Some(name);
        let run = |id: &str, p: Value| rig.run(id, p, false);
        // The open scan is in no project, and has a title with a sign no file can have.
        run("scan.rename", json!({ "name": "one", "title": "Cup: left" })).unwrap();
        let saved = run("project.save_file", json!({})).unwrap();
        let file = PathBuf::from(saved["file"].as_str().unwrap());
        assert_eq!((&saved["title"], &saved["scans"], &file), (&json!("Cup: left"), &json!(1), &rig.folder.join("exports").join(format!("Cup left.{ENDING}"))));
        let about = run("project.file_info", json!({ "path": file })).unwrap();
        assert_eq!((&about["kind"], &about["here"], &about["scans"][0]["title"], &about["scans"][0]["bytes"]), (&json!("scan"), &json!("one"), &json!("Cup: left"), &json!(8)));
        // What is here is opened, not a second one; that only when it is asked for.
        let v = run("project.open_file", json!({ "path": file })).unwrap();
        assert!(v["new"] == false && v["name"] == "one" && open("one"), "{v}");
        let v = run("project.open_file", json!({ "path": file, "again": true })).unwrap();
        assert!(v["new"] == true && v["name"] == "one (2)" && v["title"] == "Cup: left" && open("one (2)"), "{v}");

        run("project.new", json!({ "title": "Bike" })).unwrap();
        let path = rig.folder.join(format!("bike.{ENDING}"));
        assert!(run("project.save_file", json!({ "path": path })).unwrap_err().why.contains("no scan"));
        run("scan.import", json!({ "name": "one" })).unwrap();
        assert!(open("Bike/one"));
        run("project.save_file", json!({ "path": path })).unwrap();
        // Never in place of another file without a yes.
        assert_eq!(run("project.save_file", json!({ "path": path })).unwrap_err().kind, Kind::Conflict);
        assert_eq!(run("project.save_file", json!({ "path": path, "overwrite": true })).unwrap_err().kind, Kind::Unsure);
        rig.run("project.save_file", json!({ "path": path, "overwrite": true }), true).unwrap();
        let all = json!({ "project": "Bike", "scans": 1, "bytes": 8 });
        rig.run("project.delete", all, true).unwrap();
        let v = run("project.open_file", json!({ "path": path })).unwrap();
        assert!(v["new"] == true && v["kind"] == "project" && v["name"] == "Bike" && open("Bike/one"), "{v}");

        // Not while anything else goes on, and only what is such a file.
        rig.shared.lock().joining.on = true;
        for (id, p) in [("project.save_file", json!({})), ("project.open_file", json!({ "path": path }))] {
            assert_eq!(run(id, p).unwrap_err().kind, Kind::Conflict, "{id}");
        }
        rig.shared.lock().joining.on = false;
        std::fs::write(&path, "a letter").unwrap();
        assert!(run("project.open_file", json!({ "path": path })).unwrap_err().why.contains("not a project"));
        assert_eq!(run("project.file_info", json!({ "path": rig.folder.join("none") })).unwrap_err().kind, Kind::Missing);
        // Whoever asked does not want it any more.
        let (off, before) = (|| true, std::fs::read_dir(&scans).unwrap().count());
        let env = Env { shared: &rig.shared, scans: &scans, off: &off };
        assert!(open_file(&env, &json!({ "path": file, "again": true })).unwrap_err().why.contains("stopped"));
        assert!(std::fs::read_dir(&scans).unwrap().count() == before && rig.shared.lock().joining.baking.is_none());
    }
}
