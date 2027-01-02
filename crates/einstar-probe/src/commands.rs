//! Everything the program can do, as one list. The page, the other interfaces, scripts and
//! AI agents all go through it, so each of them can do the same and gets the same checks.
//!
//! To add something: write a function and add its row to `COMMANDS`. The row says what it
//! takes and gives, and `mark` what it can do to the scanner or to files. Nothing here may
//! write the scanner's flash, calibration or firmware, or restart it.

use std::cell::RefCell;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::both::{self, Place};
use crate::calibration::Vec3;
use crate::crop::Block;
use crate::finish::{self, Cut, Holes, Stroke};
use crate::joiner::Task;
use crate::calibrate;
use crate::compare::{self, Ask, Comparing, Told};
use crate::live::{Joining, Shared, State, Workspace, BRIGHTNESS, VIEWS};
use crate::make::{Make, DETAIL, TRIANGLES, WITHIN};
use crate::parts::Model;
use crate::mesh::{position, Mesh};
use crate::picture::{self, Camera, Show};
use crate::reference::{self, UNITS};
use crate::track::Pose;
use crate::tags::Sheet;
use crate::{export, exstar, frames, markers, marks, placing, project, same, section, server, solidcraft};

mod projects;
pub use projects::lost;

mod cleaning;
mod datums;
#[cfg(test)]
pub use cleaning::tests::littered;
mod position;
mod editing;
mod files;
pub use editing::{keep_mesh, only_here, MESH_UNSAVED, Editing, Edits};

mod inspecting;
pub mod packing;
mod reporting;
mod outside;
mod reworking;
pub use reworking::id as reworked;

/// What a command works on.
#[derive(Clone, Copy)]
pub struct Env<'a> {
    pub shared: &'a Shared,
    /// The folder with the saved scans.
    pub scans: &'a Path,
    /// Whether whoever asked does not want it any more. Only what takes its time looks.
    pub off: &'a (dyn Fn() -> bool + Sync),
}

/// For those who wait for what they asked.
pub fn never() -> bool {
    false
}

fn called_off(env: &Env) -> Result<(), Refusal> {
    if (env.off)() { no(Kind::Conflict, "This was stopped", "") } else { Ok(()) }
}

/// What a command can do to the scanner or to files.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    /// Only looks.
    Reads,
    /// Changes how the program goes on; can be set again.
    Changes,
    /// Writes new files.
    Files,
    /// Switches lights of the scanner on.
    Lights,
    /// Replaces what is saved of a scan, without a way back.
    Overwrites,
}

impl Mark {
    pub fn name(self) -> &'static str {
        match self {
            Mark::Reads => "reads",
            Mark::Changes => "changes",
            Mark::Files => "files",
            Mark::Lights => "lights",
            Mark::Overwrites => "overwrites",
        }
    }
}

/// Why a command was not done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// There is no such command or scan.
    Missing,
    /// The parameters are wrong.
    Bad,
    /// Not possible as things are now.
    Conflict,
    /// Needs a confirmation.
    Unsure,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Missing => "missing",
            Kind::Bad => "bad",
            Kind::Conflict => "conflict",
            Kind::Unsure => "unconfirmed",
        }
    }
}

#[derive(Debug)]
pub struct Refusal {
    pub kind: Kind,
    /// For the person in front of the window, in plain words. No full stop at the end.
    pub why: String,
    /// What scripts and agents need besides: names of commands and parameters.
    pub hint: String,
}

impl Refusal {
    /// All of it, for scripts and agents.
    pub fn told(&self) -> String {
        if self.hint.is_empty() { self.why.clone() } else { format!("{}. {}", self.why, self.hint) }
    }

    pub fn json(&self) -> Value {
        json!({ "error": self.told(), "kind": self.kind.name() })
    }
}

fn no<T>(kind: Kind, why: impl Into<String>, hint: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal { kind, why: why.into(), hint: hint.into() })
}

const WAIT: &str = "state.wait for ready tells when";
const NO_SCAN: &str = "This scan is not there";
const NO_SCAN_HINT: &str = "scan.list gives the names";

type Answer = Result<Value, Refusal>;

enum Run {
    /// Changes the state, all at once: nobody sees it half done, and it can be a step of a
    /// batch. Must not wait for anything.
    Quick(fn(&mut State, &Path, &Value) -> Answer),
    /// May take its time.
    Slow(fn(&Env, &Value) -> Answer),
}

pub struct Command {
    pub id: &'static str,
    pub label: &'static str,
    /// One line.
    pub doc: &'static str,
    pub mark: Mark,
    /// Schemas of the parameters and of the result, as far as `check` knows JSON Schema.
    pub takes: fn() -> Value,
    pub gives: fn() -> Value,
    run: Run,
}

/// An object with these entries and no others.
fn object(entries: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": entries, "required": required, "additionalProperties": false })
}

/// An object with at least these entries.
fn at_least(entries: Value) -> Value {
    let required: Vec<_> = entries.as_object().into_iter().flatten().map(|e| e.0.clone()).collect();
    json!({ "type": "object", "properties": entries, "required": required })
}

fn nothing() -> Value {
    object(json!({}), &[])
}

/// With the name a person knows it by, for refusals.
fn named(title: &str, mut schema: Value) -> Value {
    schema["title"] = json!(title);
    schema
}

fn typed(kind: &str, doc: &str) -> Value {
    json!({ "type": kind, "description": doc })
}

fn number(low: f64, high: f64, doc: &str) -> Value {
    json!({ "type": "number", "minimum": low, "maximum": high, "description": doc })
}

fn whole(low: i64, high: i64, doc: &str) -> Value {
    json!({ "type": "integer", "minimum": low, "maximum": high, "description": doc })
}

fn choice(names: &[&str], doc: &str) -> Value {
    json!({ "type": "string", "enum": names, "description": doc })
}

fn list(of: Value, least: usize, most: usize, doc: &str) -> Value {
    json!({ "type": "array", "items": of, "minItems": least, "maxItems": most, "description": doc })
}

fn numbers(count: usize, doc: &str) -> Value {
    list(json!({ "type": "number" }), count, count, doc)
}

fn image() -> Value {
    list(at_least(json!({ "mime": { "type": "string" }, "data": { "type": "string" } })), 1, 1, "The picture as base64")
}

/// Grid spacing to choose from, in mm.
pub const SPACINGS: [f64; 2] = [0.2, 3.0];
pub const FARTHEST: f64 = 1000.0;
/// Longest time to wait in one go, in seconds.
pub const LONGEST_WAIT: f64 = 600.0;
/// A scan that finds no place for its frames for this long needs help.
const LOST: Duration = Duration::from_secs(4);
/// Longest time a big model may take to be built before it is saved.
const BUILDING: Duration = Duration::from_secs(120);

type Format = (&'static str, fn(&Mesh, f64, &Pose) -> Vec<u8>);
/// The files a model can be saved as.
pub const FORMATS: [Format; 4] = [("ply", Mesh::ply), ("stl", Mesh::stl), ("obj", Mesh::obj), ("asc", Mesh::asc)];
/// Those and the ones `export` makes.
const AXES: [&str; 3] = ["x", "y", "z"];
pub const KINDS: [&str; 6] = ["ply", "stl", "obj", "asc", "glb", "3mf"];

const SIDES: [(&str, [f64; 2]); 7] =
    [("front", [0.0, 0.0]), ("right", [90.0, 0.0]), ("back", [180.0, 0.0]), ("left", [270.0, 0.0]), ("top", [0.0, 90.0]), ("bottom", [0.0, -90.0]), ("corner", [30.0, 35.0])];

fn lights() -> Value {
    at_least(json!({ "phase": typed("string", "off, starting, on, stopping, or unknown when the lights may still be on"), "wanted": typed("boolean", "The scanner is meant to run") }))
}

fn frames_and_name() -> Value {
    at_least(json!({ "frames": { "type": "integer" }, "saved": { "type": ["string", "null"] } }))
}

/// A list of scans.
fn listed() -> Value {
    json!({ "type": "array", "items": at_least(json!({ "name": { "type": "string" }, "title": { "type": ["string", "null"] }, "bytes": { "type": "integer" }, "mesh": { "type": ["integer", "null"], "description": "Size of its mesh on the disk; null when none was made yet" } })) })
}

fn queued() -> Value {
    at_least(json!({ "queued": typed("string", "What was begun; state.wait for ready tells when it is done") }))
}

fn discard() -> Value {
    typed("boolean", "Also when the scan there is could not be saved and would be lost")
}

fn exstar_project() -> Value {
    object(json!({ "path": typed("string", "Full path on a drive of this computer: the folder of the project, or its file that ends in .sln_E10_ir"), "discard_unsaved": discard() }), &["path"])
}

fn path_of(p: &Value) -> PathBuf {
    p["path"].as_str().unwrap_or_default().into()
}

pub const COMMANDS: &[Command] = &[
    Command {
        id: "state.read",
        label: "State",
        doc: "What the scanner and the scan are doing now: lights, frames joined, problems, settings, the saved name and the model.",
        mark: Mark::Reads,
        takes: nothing,
        gives: state_schema,
        run: Run::Quick(|s, _, _| Ok(state(s))),
    },
    Command {
        id: "state.wait",
        label: "Wait",
        doc: "Waits, without asking again and again, until the scan is ready, has so many joined frames, or the lights are on or off. Tells early when that cannot happen any more or when the scanner got lost or lies still.",
        mark: Mark::Reads,
        takes: || {
            object(
                json!({
                    "for": choice(&["ready", "frames", "lights_on", "lights_off"], "ready: no work on a saved scan is left and the model shows everything"),
                    "frames": whole(1, 1_000_000, "With for frames: how many joined frames the scan should have in all"),
                    "timeout_s": number(0.0, LONGEST_WAIT, "At most this long; 50 unless given"),
                }),
                &["for"],
            )
        },
        gives: || at_least(json!({ "done": { "type": "boolean" }, "why": typed("string", "Why it ended"), "waited_s": { "type": "number" }, "state": state_schema() })),
        run: Run::Slow(wait),
    },
    Command {
        id: "scanner.start",
        label: "Turn the lights on",
        doc: "Turns the scanner's lights and cameras on to look, without scanning. They go off by themselves when nobody watches.",
        mark: Mark::Lights,
        takes: nothing,
        gives: lights,
        run: Run::Quick(|s, _, _| {
            light(s)?;
            s.look();
            Ok(running(s))
        }),
    },
    Command {
        id: "scanner.stop",
        label: "Turn the lights off",
        doc: "Turns the scanner's lights and cameras off. What was scanned stays.",
        mark: Mark::Changes,
        takes: nothing,
        gives: lights,
        run: Run::Quick(|s, _, _| {
            s.wanted = false;
            Ok(running(s))
        }),
    },
    Command {
        id: "outside.read",
        label: "Place from outside",
        doc: "Whether a phone or a tracker that is fixed to the scanner says where it is, how well that goes with the scan, and how often it helped.",
        mark: Mark::Reads,
        takes: nothing,
        gives: outside::read_gives,
        run: Run::Slow(outside::read),
    },
    Command {
        id: "outside.use",
        label: "Use place from outside",
        doc: "Listens to a phone or a tracker that is fixed to the scanner and says roughly where it is, which helps to find the place again. How it sits is found out by itself while scanning. What the scanner sees still decides. It opens port 8327 for this computer only, and with network for everybody on the same network.",
        mark: Mark::Changes,
        takes: outside::use_takes,
        gives: outside::told,
        run: Run::Quick(outside::use_it),
    },
    Command {
        id: "outside.feed",
        label: "Give places from outside",
        doc: "Tells where the device on the scanner is, for programs that do not send it by UDP. Many times a second, or the places do not help.",
        mark: Mark::Changes,
        takes: outside::feed_takes,
        gives: outside::feed_gives,
        run: Run::Slow(outside::feed),
    },
    Command {
        id: "outside.forget",
        label: "Device sits another way",
        doc: "Forgets how the device is fixed to the scanner, after it was taken off or moved. It is found out anew with the next frames.",
        mark: Mark::Changes,
        takes: nothing,
        gives: outside::told,
        run: Run::Slow(outside::forget),
    },
    Command {
        id: "scanner.brightness",
        label: "Brightness",
        doc: "Makes the infrared images darker or brighter than usual: brighter for dark or shiny-black things, darker for white ones.",
        mark: Mark::Changes,
        takes: || object(json!({ "steps": named("Brightness", whole(i64::from(*BRIGHTNESS.start()), i64::from(*BRIGHTNESS.end()), "0 is usual")) }), &["steps"]),
        gives: || at_least(json!({ "steps": { "type": "integer" } })),
        run: Run::Quick(|s, _, p| {
            s.brightness = p["steps"].as_i64().unwrap_or(0) as i32;
            Ok(json!({ "steps": s.brightness }))
        }),
    },
    Command {
        id: "scanner.color_light",
        label: "Colour light",
        doc: "Switches the white light and the colour camera on or off together. Without them the model has no colours. When the scanner is off, this counts from the next start.",
        mark: Mark::Lights,
        takes: || object(json!({ "on": { "type": "boolean" } }), &["on"]),
        gives: || at_least(json!({ "on": { "type": "boolean" } })),
        run: Run::Quick(|s, _, p| {
            s.color = p["on"] == true;
            Ok(json!({ "on": s.color }))
        }),
    },
    Command {
        id: "scan.start",
        label: "Scan",
        doc: "Joins frames into the model, or goes on after a pause. Switches the lights on if they are off.",
        mark: Mark::Lights,
        takes: || object(json!({ "frames": whole(1, 100_000, "Pauses by itself when the scan has this many, those from before included; the lights stay on") }), &[]),
        gives: lights,
        run: Run::Quick(|s, _, p| {
            let until = p["frames"].as_u64().map(|n| n as usize);
            light(s)?;
            if let Some(why) = &s.joining.unavailable {
                return no(Kind::Conflict, format!("Scanning is not possible on this computer: {why}"), "");
            }
            on_disk(&s.joining)?;
            if s.joining.busy() {
                return no(Kind::Conflict, BUSY, WAIT);
            }
            if !s.joining.shown() && until.is_some_and(|n| n <= s.joining.frames) {
                return no(Kind::Conflict, format!("This scan has {} frames already", s.joining.frames), "Ask for more frames than that, or scan.new");
            }
            s.scan();
            s.joining.until = until;
            Ok(running(s))
        }),
    },
    Command {
        id: "scan.pause",
        label: "Pause",
        doc: "Stops joining frames; the lights stay on. scan.start goes on with the same scan.",
        mark: Mark::Changes,
        takes: nothing,
        gives: frames_and_name,
        run: Run::Quick(|s, _, _| {
            s.pause();
            Ok(scan(&s.joining))
        }),
    },
    Command {
        id: "scan.new",
        label: "New scan",
        doc: "Leaves the scan there is, which stays saved, for an empty one.",
        mark: Mark::Changes,
        takes: || object(json!({ "discard_unsaved": discard() }), &[]),
        gives: || at_least(json!({ "left": { "type": ["string", "null"], "description": "Name of the scan that was left" } })),
        run: Run::Quick(|s, _, p| {
            let left = leave(s, p)?;
            begin(s);
            Ok(json!({ "left": left }))
        }),
    },
    Command {
        id: "scan.detail",
        label: "Detail",
        doc: "Sets how fine the next scan, or the next refining, will be: the distance between points of the model in mm. Finer detail leaves room for a smaller object.",
        mark: Mark::Changes,
        takes: || object(json!({ "mm": named("Detail", number(SPACINGS[0], SPACINGS[1], "Distance between points")) }), &["mm"]),
        gives: || at_least(json!({ "next_mm": { "type": "number" }, "now_mm": typed("number", "Of the model there is") })),
        run: Run::Quick(|s, _, p| {
            settled(s)?;
            let j = &mut s.joining;
            j.next_spacing = p["mm"].as_f64().unwrap_or(j.next_spacing);
            s.usual.spacing = j.next_spacing;
            if j.frames == 0 {
                j.spacing = j.next_spacing;
            }
            Ok(json!({ "next_mm": j.next_spacing, "now_mm": j.spacing }))
        }),
    },
    Command {
        id: "scan.range",
        label: "Range",
        doc: "Uses only what lies between two distances from the scanner, to leave out what is behind the object.",
        mark: Mark::Changes,
        takes: || object(json!({ "near_mm": named("Nearest", number(0.0, FARTHEST, "Nearest")), "far_mm": named("Farthest", number(0.0, FARTHEST, "Farthest")) }), &["near_mm", "far_mm"]),
        gives: || at_least(json!({ "near_mm": { "type": "number" }, "far_mm": { "type": "number" } })),
        run: Run::Quick(|s, _, p| {
            settled(s)?;
            let [near, far] = ["near_mm", "far_mm"].map(|k| p[k].as_f64().unwrap_or(0.0));
            if near >= far {
                return no(Kind::Bad, "Nearest must be less than farthest", "near_mm must be less than far_mm");
            }
            (s.joining.range, s.usual.range) = ([near, far], [near, far]);
            Ok(json!({ "near_mm": near, "far_mm": far }))
        }),
    },
    Command {
        id: "scan.sounds",
        label: "Sounds",
        doc: "Short quiet tones from this computer while scanning, for eyes that are on the object: lost, found again, too near and too far. The light on the scanner shows the same. The choice is kept.",
        mark: Mark::Changes,
        takes: || object(json!({ "on": { "type": "boolean" } }), &["on"]),
        gives: || at_least(json!({ "on": { "type": "boolean" } })),
        run: Run::Quick(|s, _, p| {
            s.sounds = p["on"] == true;
            Ok(json!({ "on": s.sounds }))
        }),
    },
    Command {
        id: "markers.list",
        label: "Stickers and tags to look for",
        doc: "The library of round stickers and numbered tags the program can look for, and which of them are ticked. It looks only for those; with none ticked it does not look for any.",
        mark: Mark::Reads,
        takes: nothing,
        gives: || {
            at_least(json!({ "kinds": { "type": "array", "items": at_least(json!({
                "id": { "type": "string" }, "name": { "type": "string" }, "about": { "type": "string" }, "on": typed("boolean", "Looked for") })) } }))
        },
        run: Run::Quick(|s, _, _| {
            let on = &s.joining.markers;
            let kinds: Vec<_> = markers::LIBRARY.iter().map(|k| json!({ "id": k.id, "name": k.name, "about": k.about, "on": on.has(&k.id) })).collect();
            Ok(json!({ "kinds": kinds }))
        }),
    },
    Command {
        id: "markers.tick",
        label: "Look for these",
        doc: "Ticks or unticks one kind of stickers or tags. Tick only what is really on or around the object: other things that look alike are then left alone. Counts for this scan, for its next refining, and for new scans. Unticking also forgets where the scan has seen them; refining finds them again.",
        mark: Mark::Changes,
        takes: || {
            let ids: Vec<&str> = markers::LIBRARY.iter().map(|k| k.id.as_str()).collect();
            object(json!({ "kind": choice(&ids, "As markers.list gives it"), "on": { "type": "boolean" } }), &["kind", "on"])
        },
        gives: || at_least(json!({ "on": { "type": "array", "items": { "type": "string" }, "description": "All kinds that are looked for now" } })),
        run: Run::Quick(|s, _, p| {
            settled(s)?;
            alone(s)?;
            // The open scan may look for others than new ones do.
            for ticked in [&mut s.joining.markers, &mut s.markers] {
                ticked.set(p["kind"].as_str().unwrap_or_default(), p["on"] == true);
            }
            Ok(json!({ "on": s.joining.markers.json() }))
        }),
    },
    Command {
        id: "scan.list",
        label: "Saved scans",
        doc: "The saved scans, newest first, with their size on disk. Those in a project have that before their name, and as project, which is null for the others. title is what a person called it, if they did.",
        mark: Mark::Reads,
        takes: nothing,
        gives: || at_least(json!({ "folder": { "type": "string" }, "scans": listed() })),
        run: Run::Slow(|env, _| {
            let all = projects::list(env, &json!({}))?;
            let mut list: Vec<Value> = all["projects"].as_array().into_iter().flatten().chain([&all]).flat_map(|p| p["scans"].as_array().cloned().unwrap_or_default()).collect();
            for s in &mut list {
                s["project"] = json!(project::of(s["name"].as_str().unwrap_or_default()));
            }
            // Most are called by when they were begun.
            list.sort_by_cached_key(|s| std::cmp::Reverse(s["name"].as_str().unwrap_or_default().rsplit('/').next().map(String::from)));
            Ok(json!({ "folder": env.scans, "scans": list }))
        }),
    },
    Command {
        id: "scan.rename",
        label: "Rename a scan",
        doc: "Gives a saved scan a title for people. Its name for these commands, which is its folder, stays.",
        mark: Mark::Changes,
        takes: || object(json!({ "name": typed("string", "As scan.list gives it"), "title": named("The name", typed("string", "Up to 100 letters")) }), &["name", "title"]),
        gives: || at_least(json!({ "title": { "type": "string" } })),
        run: Run::Slow(projects::rename_scan),
    },
    Command {
        id: "scan.show",
        label: "Show a scan beside the open one",
        doc: "Shows another scan of the open project together with the one that is open, or hides it. Nothing in the scan changes. state.read tells in scan.others what is shown.",
        mark: Mark::Changes,
        takes: || object(json!({ "name": typed("string", "As scan.list gives it"), "show": typed("boolean", "false hides it") }), &["name", "show"]),
        gives: || at_least(json!({ "shown": { "type": "boolean" } })),
        run: Run::Slow(projects::show),
    },
    Command {
        id: "scan.place",
        label: "Put a scan in place",
        doc: "Finds where a scan lies in its project, by tags, stickers or shape, so that it is shown there together with the others. Nothing in the scans changes. Without to it is tried against all that are in place already, or the open one. Then state.wait for ready. When it is sure, message in state.read and place.say in project.list say by what it was found and how well it fits. When it is not, scan.adding in state.read says why and gives the ways it may lie, and the window asks the person; or give to with place or points, which scan.fit helps to find.",
        mark: Mark::Changes,
        takes: || {
            object(
                json!({
                    "name": typed("string", "As scan.list gives it, in a project"), "to": typed("string", "Another scan of the same project"),
                    "way": choice(&["tags", "stickers", "surfaces"], "Look for it only by the numbered tags, the plain stickers or the surfaces. Without it the surest of them counts"),
                    "place": numbers(16, "One of the ways scan.fit gives with to as its name and this scan as its other"),
                    "points": list(numbers(6, "x, y, z in the model of to as it stands, and x, y, z of the same place in this one"), 3, 20, "Places that are on both, instead of place"),
                }),
                &["name"],
            )
        },
        gives: queued,
        run: Run::Slow(projects::place),
    },
    Command {
        id: "scan.unplace",
        label: "Take a scan out of its place",
        doc: "Forgets where a scan lies in its project; it stands on its own again. Nothing in the scan changes.",
        mark: Mark::Changes,
        takes: || object(json!({ "name": typed("string", "As scan.list gives it") }), &["name"]),
        gives: || at_least(json!({ "name": { "type": "string" } })),
        run: Run::Slow(projects::unplace),
    },
    Command {
        id: "scan.settle",
        label: "Fit all scans of the project together",
        doc: "Lays all scans of the open project that are in place on each other at once, so that small errors do not add up from one scan to the next round something big. Needs at least two in place. The first one stays where it is, and nothing in the scans changes. Then state.wait for ready: message in state.read says how well they fit and which one fits worst, and place.say in project.list the same of each. project.undo takes it back.",
        mark: Mark::Changes,
        takes: nothing,
        gives: queued,
        run: Run::Slow(projects::settle),
    },
    Command {
        id: "scan.join_all",
        label: "Make one scan of the project",
        doc: "Makes one new scan of all scans of the open project that are in place, with the frames of each where it lies and without what was cut away in it, and opens it. It goes into the project, with joined: true in project.list; the others stay as they are. Needs at least two in place, and about their size again on the disk. scan.settle first lays them on each other as well as it can. Then state.wait for ready; scan.refine brings the parts closer together, and model.mesh makes one mesh of it.",
        mark: Mark::Files,
        takes: || object(json!({ "discard_unsaved": discard() }), &[]),
        gives: queued,
        run: Run::Slow(projects::join_all),
    },
    Command {
        id: "scan.import",
        label: "Bring a scan into a project",
        doc: "Copies a saved scan into the open project, or into another one, also twice. The original stays as it is, and each copy is worked on by itself. Takes the size of the scan again on the disk, and some seconds; scan.cancel stops it. exstar.open brings in one of EXStar.",
        mark: Mark::Files,
        takes: || object(json!({ "name": typed("string", "As scan.list gives it"), "project": typed("string", "As project.list gives it; without it the open one") }), &["name"]),
        gives: || at_least(json!({ "name": typed("string", "What it is called there"), "bytes": { "type": "integer" } })),
        run: Run::Slow(projects::import),
    },
    Command {
        id: "scan.delete",
        label: "Delete a scan",
        doc: "Puts a saved scan into the Recycle Bin, with its frames, its notes and its mesh. The person can bring it back from there in the Explorer. It is refused when the bin cannot take it. For a copy in a project, the scan it was copied from stays; copy_of in project.list names that one. A folder that holds anything else is left alone.",
        mark: Mark::Overwrites,
        takes: || object(json!({ "name": typed("string", "As scan.list gives it"), "bytes": typed("integer", "Its size as scan.list gives it. Nothing is deleted when that has changed since"), "copy_of": { "type": ["string", "null"], "description": "As project.list gives it. Nothing is deleted when that has changed since" } }), &["name", "bytes"]),
        gives: || at_least(json!({ "deleted": { "type": "string" } })),
        run: Run::Slow(projects::delete),
    },
    Command {
        id: "project.list",
        label: "Projects",
        doc: "The projects with the scans in them, which project is open, and the scans that are in none. A project holds several scans that belong together, such as the parts of something big.",
        mark: Mark::Reads,
        takes: nothing,
        gives: || {
            at_least(json!({
                "folder": { "type": "string" }, "open": { "type": ["string", "null"], "description": "Name of the project that is open" },
                "projects": { "type": "array", "items": at_least(json!({ "name": { "type": "string" }, "title": { "type": "string" }, "scans": listed(), "undo": { "type": ["string", "null"], "description": "The step project.undo takes back" } })) },
                "scans": listed(), "free": { "type": ["integer", "null"], "description": "Bytes free on the disk" },
            }))
        },
        run: Run::Slow(projects::list),
    },
    Command {
        id: "project.new",
        label: "New project",
        doc: "Makes an empty project and opens it; new scans go into it. scan.import then copies scans into it.",
        mark: Mark::Files,
        takes: || object(json!({ "title": named("The name", typed("string", "What people call it, up to 100 letters")) }), &[]),
        gives: || at_least(json!({ "project": typed("string", "Its name for these commands"), "title": { "type": "string" } })),
        run: Run::Slow(projects::new),
    },
    Command {
        id: "project.open",
        label: "Open a project",
        doc: "Opens a project with the scan that was open in it last; scan.open changes to another one. Switches the lights off if it has one. Then state.wait for ready.",
        mark: Mark::Changes,
        takes: || object(json!({ "project": typed("string", "As project.list gives it") }), &["project"]),
        gives: || at_least(json!({ "project": { "type": "string" }, "scan": { "type": ["string", "null"], "description": "Null when there are none in it yet" } })),
        run: Run::Slow(projects::enter),
    },
    Command {
        id: "project.close",
        label: "Close the project",
        doc: "Leaves the open project and its scan, which stay saved. New scans are on their own then.",
        mark: Mark::Changes,
        takes: nothing,
        gives: || at_least(json!({ "left": { "type": ["string", "null"] } })),
        run: Run::Slow(projects::close),
    },
    Command {
        id: "project.undo",
        label: "Undo the last step with places",
        doc: "Lays the scans of the open project where they were before the last scan.place, scan.settle or scan.unplace. One step only, and only as long as the scans it placed still lie there; undo in project.list names it, or is null. Nothing in the scans changes.",
        mark: Mark::Changes,
        takes: nothing,
        gives: || at_least(json!({ "undone": typed("string", "The step that was taken back") })),
        run: Run::Slow(projects::undo),
    },
    Command {
        id: "project.rename",
        label: "Rename a project",
        doc: "Gives a project another title for people. Its name for these commands, which is its folder, stays.",
        mark: Mark::Changes,
        takes: || object(json!({ "project": typed("string", "As project.list gives it"), "title": named("The name", typed("string", "Up to 100 letters")) }), &["project", "title"]),
        gives: || at_least(json!({ "title": { "type": "string" } })),
        run: Run::Slow(projects::rename),
    },
    Command {
        id: "project.delete",
        label: "Delete a project",
        doc: "Puts a project with all scans in it into the Recycle Bin. The person can bring it back from there in the Explorer. It is refused when the bin cannot take it. Nothing is deleted when its folder holds anything else. Scans that were copied into it stay where they were copied from.",
        mark: Mark::Overwrites,
        takes: || {
            let scans = typed("integer", "How many scans project.list gives for it. Nothing is deleted when that, or the bytes, have changed since");
            object(json!({ "project": typed("string", "As project.list gives it"), "scans": scans, "bytes": typed("integer", "The sizes of all of them together"), "only_here": typed("integer", "How many of them have no copy_of outside this project. Nothing is deleted when that has changed since") }), &["project", "scans", "bytes"])
        },
        gives: || at_least(json!({ "deleted": { "type": "string" } })),
        run: Run::Slow(projects::delete_project),
    },
    Command {
        id: "project.save_file",
        label: "Save project as a file",
        doc: "Saves a whole project, or a scan that is in none, as one file, to keep it, pass it on or open it on another computer: all frames, cuts, meshes and edits, and where each scan lies. It holds the photos taken while scanning, with whatever stood around the object. The project stays as it is, and later work is not in the file. If any part of it cannot be read or was never saved on the disk, no file is made and the answer names the part. As large as the scans, and takes some seconds for each GB; scan.cancel stops it.",
        mark: Mark::Files,
        takes: files::save_takes,
        gives: files::save_gives,
        run: Run::Slow(files::save),
    },
    Command {
        id: "project.open_file",
        label: "Open a project file",
        doc: "Opens a project that was saved as a file: unpacks it beside the other scans and opens the scan that was open in it last. The file stays as it is, and work goes on in what was unpacked. One that was saved or opened here before is not unpacked again: what is here opens, with the work done since. Switches the lights off. Takes some seconds for each GB; scan.cancel stops that. Then state.wait for ready, also before the next file: one is refused while the program still works on the scan.",
        mark: Mark::Files,
        takes: files::open_takes,
        gives: files::open_gives,
        run: Run::Slow(files::open_file),
    },
    Command {
        id: "project.file_info",
        label: "What is in a project file",
        doc: "Tells what a saved project file holds, without unpacking or opening it. Titles in it were written by whoever made it.",
        mark: Mark::Reads,
        takes: files::info_takes,
        gives: files::info_gives,
        run: Run::Slow(files::info),
    },
    Command {
        id: "scan.open",
        label: "Open",
        doc: "Opens a saved scan with its settings, leaving the one there is, which stays saved. Switches the lights off. Then state.wait for ready.",
        mark: Mark::Changes,
        takes: || object(json!({ "name": typed("string", "As scan.list gives it"), "discard_unsaved": discard() }), &["name"]),
        gives: queued,
        // `Command::accept` has made sure that there is such a scan.
        run: Run::Quick(|s, scans, p| {
            leave(s, p)?;
            let name = p["name"].as_str().unwrap_or_default();
            let done = queue(s, Task::Open(scans.join(name)), "opening", false)?;
            s.joining.project = project::of(name);
            Ok(done)
        }),
    },
    Command {
        id: "scan.copy",
        label: "Copy a scan",
        doc: "Copies a saved scan under another name, for example before refining it.",
        mark: Mark::Files,
        takes: || object(json!({ "name": typed("string", "As scan.list gives it"), "to": named("The name", typed("string", "Name of the copy; must not exist yet")) }), &["name", "to"]),
        gives: || at_least(json!({ "name": { "type": "string" }, "bytes": { "type": "integer" } })),
        run: Run::Slow(copy),
    },
    Command {
        id: "scan.match",
        label: "Match two scans",
        doc: "Finds how two saved scans of the same object lie to each other, by the numbered tags that both saw and that were not moved in between.",
        mark: Mark::Reads,
        takes: || object(json!({ "name": typed("string", "As scan.list gives it"), "other": typed("string", "The scan it is to be matched with") }), &["name", "other"]),
        gives: || {
            at_least(json!({
                "place_saved": { "type": ["array", "null"], "description": "16 numbers, column by column: moves files saved of the first scan, as it stands now, to where those of the other are. Null for old scans that were never opened here" },
                "place": numbers(16, "The same between the scans' own spaces, for joining their frames"),
                "tags_together": typed("integer", "Tags that lie within 2 mm of each other then"), "tags_in_common": { "type": "integer" },
                "certain": typed("boolean", "More than one tag says so; a single one may have been moved in between"),
            }))
        },
        run: Run::Slow(match_scans),
    },
    Command {
        id: "scan.fit",
        label: "See how two scans fit",
        doc: "Finds how two saved scans of the same object lie on each other, also when it was turned over in between: by tags and stickers on the object itself, else by its shape, without what it stood on. Changes nothing. Takes some seconds.",
        mark: Mark::Reads,
        takes: || object(json!({ "name": typed("string", "The scan that stays as it is, as scan.list gives it"), "other": typed("string", "The scan that is laid on it") }), &["name", "other"]),
        gives: || {
            at_least(json!({
                "sure": typed("boolean", "There is only one way and nothing speaks against it"),
                "how": choice(&["tags", "stickers", "shape"], "What it was found by"),
                "why": { "type": ["string", "null"], "description": "Why it is not sure" },
                "ways": list(at_least(json!({
                    "place": numbers(16, "Column by column: moves the model of the other scan, as it stands, to where it lies on the first one"),
                    "overlap": typed("number", "The share of both surfaces that lies together then, 0 to 1"),
                    "apart_mm": typed("number", "How far those lie from each other on average"),
                })), 0, 60, "The most likely first. Several when the object looks about the same turned round; none when they do not fit"),
            }))
        },
        run: Run::Slow(fit_scans),
    },
    Command {
        id: "scan.join",
        label: "Make one scan of two",
        doc: "Makes one new scan of two saved ones of the same object, as after turning it over, and opens it: lays them on each other, refines them together and leaves out what the object stood on. Both stay as they are, and so does the scan there is. Finds the place by itself, and makes nothing when that is not sure; then give place or points. Stops the scanner. Then state.wait for ready.",
        mark: Mark::Files,
        takes: || {
            object(
                json!({
                    "name": typed("string", "The scan that stays as it stands, as scan.list gives it"), "other": typed("string", "The scan that is laid on it"),
                    "place": numbers(16, "One of the ways scan.fit gives"),
                    "points": list(numbers(6, "x, y, z in the model of the first scan as it stands, and x, y, z of the same place in the other one"), 3, 20, "Places that are on both, instead of place. About 5 mm off is good enough"),
                    "discard_unsaved": discard(),
                }),
                &["name", "other"],
            )
        },
        gives: queued,
        // `Command::accept` has made sure that there are such scans.
        run: Run::Quick(|s, scans, p| {
            leave(s, p)?;
            let place = told(p)?;
            let [first, other] = ["name", "other"].map(|k| scans.join(p[k].as_str().unwrap_or_default()));
            let done = queue(s, Task::Join(first, other, place), "joining", false)?;
            // The new one goes to where the first one is.
            s.joining.project = project::of(p["name"].as_str().unwrap_or_default());
            Ok(done)
        }),
    },
    Command {
        id: "exstar.open",
        label: "Open an EXStar project",
        doc: "Makes a new scan from the frames of an EXStar project and opens it, to refine it or go on with it. What was cut away in EXStar stays out, and the project stays as it is. One with several scans becomes a project here with as many, which lie together as they do there; the first is opened. They go into the open project if there is one. The scan there is stays saved. Switches the lights off. Then state.wait for ready.",
        mark: Mark::Files,
        takes: || {
            let mut takes = exstar_project();
            takes["properties"]["together"] = typed("boolean", "Makes one scan of all scans in the project instead");
            takes
        },
        gives: queued,
        // `Command::accept` has made sure that there is such a project.
        run: Run::Quick(|s, _, p| {
            leave(s, p)?;
            queue(s, Task::Import(path_of(p), p["together"] == true), "opening", false)
        }),
    },
    Command {
        id: "exstar.show",
        label: "Show EXStar's model",
        doc: "Shows the finished model EXStar made of a project, to look at, measure and save. There are no frames to it, so it cannot be refined, cut or scanned on. The scan there is stays saved. Switches the lights off. Then state.wait for ready.",
        mark: Mark::Changes,
        takes: exstar_project,
        gives: queued,
        run: Run::Quick(|s, _, p| {
            leave(s, p)?;
            queue(s, Task::Show(path_of(p)), "opening", false)
        }),
    },
    Command {
        id: "exstar.save",
        label: "Save for EXStar",
        doc: "Saves the scan with all its frames as a new EXStar project, which EXStar can open and make its own model of. Never replaces anything. Cuts are not taken along. Switches the lights off. Then state.wait for ready; the message in the state names the file, or says what went wrong.",
        mark: Mark::Files,
        takes: || object(json!({ "path": typed("string", "Full path of a new folder on a drive of this computer; the folder it goes into must exist, and must not hold an EXStar scan"), "whole_project": typed("boolean", "Saves all scans of the open project that were put in place, as one EXStar project in which they lie together. The message names those that were left out") }), &["path"]),
        gives: queued,
        run: Run::Quick(|s, _, p| {
            if s.desk.store.is_none() {
                return no(Kind::Conflict, exstar::NO_CALIBRATION, "A replay with --calibration has one, too");
            }
            let all = p["whole_project"] == true;
            if all && s.joining.project.is_none() {
                return no(Kind::Conflict, "No project is open", "project.open");
            }
            queue(s, Task::Export(path_of(p), all), "saving for EXStar", false)
        }),
    },
    Command {
        id: "scan.advice",
        label: "What to scan again",
        doc: "Which places need more scanning: gaps in the object's surface that the scanner hardly ever looked into, so that another pass can close them, the largest first. Not told: openings that were looked into often, which the object has itself or where it is too dark or shiny, edges of cuts, and gaps under 40 mm around. Looked for only when asked, while the scan is paused or the scanner lies still; may take some seconds. The person does not see it; scan.check shows it to them.",
        mark: Mark::Reads,
        takes: nothing,
        gives: || {
            at_least(json!({
                "advice": typed("string", "What to do, for the person who scans; also that too little was scanned so far, or that no gaps were found"),
                "version": typed("integer", "The model it is about"), "well_share": typed("number", "Of what the scanner pointed at, the share it saw well so often that more looks add little, 0 to 1"),
                "spots": { "type": "array", "items": at_least(json!({
                    "at": numbers(3, "x, y, z in mm"), "facing": numbers(3, "Away from the surface, to where the scanner should be"), "radius_mm": typed("number", "About how far it reaches"), "large": typed("boolean", "It reaches over much of the object"),
                    "edge": typed("array", "Points on the surface all round it, x, y, z in mm"), "side": typed("string", "Of the object, as seen from where the scanner was last: near side, far side, left side, right side, top or underside"),
                })) },
            }))
        },
        run: Run::Slow(advice),
    },
    Command {
        id: "scan.check",
        label: "Find gaps",
        doc: "Marks the gaps of scan.advice on the model for the person, each with a line along its edge, and says in one line what to do, or puts that away again. It goes away by itself when scanning goes on or another scan is opened. Nothing is looked for or shown unless someone asks. For the places themselves use scan.advice.",
        mark: Mark::Changes,
        takes: || object(json!({ "on": { "type": "boolean" } }), &["on"]),
        gives: || at_least(json!({ "on": { "type": "boolean" } })),
        run: Run::Quick(|s, _, p| {
            if p["on"] == true {
                checkable(s)?;
                s.joining.checking = true;
            } else {
                s.joining.put_away();
            }
            Ok(json!({ "on": s.joining.checking }))
        }),
    },
    Command {
        id: "scan.back",
        label: "Take back",
        doc: "Takes the last joined frames out of the scan for good, for example after a bump. About ten frames are a second.",
        mark: Mark::Overwrites,
        takes: || object(json!({ "frames": whole(1, 100_000, "How many") }), &["frames"]),
        gives: queued,
        run: Run::Quick(|s, _, p| queue(s, Task::Back(p["frames"].as_u64().unwrap_or(1) as usize), "taking back", true)),
    },
    Command {
        id: "scan.refine",
        label: "Refine",
        doc: "Finds better places for all frames of the scan together and builds the model again with the detail set by scan.detail. Replaces the places saved before. Switches the lights off. Takes from seconds to minutes; then state.wait for ready.",
        mark: Mark::Overwrites,
        takes: nothing,
        gives: queued,
        run: Run::Quick(|s, _, _| {
            if s.joining.saved.is_some() && !s.joining.busy() && s.joining.frames < 3 {
                return no(Kind::Conflict, "There are too few frames to refine. Scan a little more first", "");
            }
            queue(s, Task::Refine(s.joining.next_spacing), "refining", false)
        }),
    },
    Command {
        id: "scan.cancel",
        label: "Cancel",
        doc: "Stops opening, bringing a scan into a project, saving or opening a project file, joining two scans, refining, taking back, making a mesh, repairing or erasing on it, comparing, saving for EXStar or putting photos on a file. What is saved stays as it was before; after opening was stopped, no scan is open, and after joining two was stopped, the one from before is. Also ends adding another scan in the window while that asks how the two fit.",
        mark: Mark::Changes,
        takes: nothing,
        gives: || at_least(json!({ "cancelling": typed("boolean", "There was something to stop") })),
        run: Run::Quick(|s, _, _| {
            s.joining.cancel |= s.joining.busy();
            let baking = s.joining.baking.take().is_some();
            let editing = s.joining.editing.stop();
            let asking = !editing && !s.joining.busy() && s.joining.adding.take().is_some();
            Ok(json!({ "cancelling": baking || editing || asking || s.joining.busy() }))
        }),
    },
    Command {
        id: "window.workspace",
        label: "Workspace",
        doc: "Which of the three workspaces the window and the page show. scanning: everything about the scanner, with the points. processing: from the points to the finished mesh: refining, adding another scan, cutting away, making the mesh, saving. inspection: looking at the result and measuring it, which changes nothing. All commands work in each. Switching the scanner on goes to scanning by itself, and a mesh that is done to processing. The other two switch the lights off.",
        mark: Mark::Changes,
        takes: || object(json!({ "show": choice(&["scanning", "processing", "inspection"], "Only scanning while scanning is on") }), &["show"]),
        gives: || at_least(json!({ "show": { "type": "string" } })),
        run: Run::Quick(|s, _, p| {
            let Some(place) = Workspace::ALL.into_iter().find(|w| p["show"] == w.name()) else { return no(Kind::Bad, "There is no such workspace", "scanning, processing or inspection") };
            go_to(s, place)?;
            Ok(json!({ "show": p["show"] }))
        }),
    },
    Command {
        id: "model.result",
        label: "Result",
        doc: "What is shown, and with it what pictures, measures and checks are of: the scanned points, a quick surface over them, or the mesh that model.mesh made. mesh goes from the workspace scanning to processing, where the lights are off; otherwise the workspace stays. New scans show points.",
        mark: Mark::Changes,
        takes: || object(json!({ "as": choice(&["points", "surface", "mesh"], "mesh: only while there is one of the scan as it is now") }), &["as"]),
        gives: || at_least(json!({ "as": { "type": "string" } })),
        run: Run::Quick(|s, _, p| {
            changeable(s)?;
            let mesh = p["as"] == "mesh";
            if mesh && !s.joining.mesh_current() {
                return no(Kind::Conflict, "There is no mesh of the scan as it is now. Make one first", "model.mesh");
            }
            if mesh && s.workspace() == Workspace::Scanning {
                go_to(s, Workspace::Processing)?;
            }
            s.joining.show_mesh = mesh;
            if let Some(c) = &mut s.joining.comparing {
                c.shown = false;
            }
            if !mesh {
                s.joining.finish.points = p["as"] == "points";
            }
            Ok(json!({ "as": p["as"] }))
        }),
    },
    Command {
        id: "model.mesh",
        label: "Make mesh",
        doc: "Makes the finished mesh of the scan as it is now, without what is cut away or hidden, and shows it: open or watertight, with all triangles or fewer. Takes the place of the mesh made before; the scan stays as it is. Switches the lights off. Then state.wait for ready; mesh under scan in the state tells what came out. Scanning on, refining or cutting leaves it out of date: then make it again.",
        mark: Mark::Changes,
        takes: || {
            object(
                json!({
                    "detail_mm": { "type": ["number", "null"], "title": "Detail", "minimum": DETAIL[0], "maximum": DETAIL[1], "description": "Distance between its points. That of the scan unless given; another one joins all frames again and takes longer" },
                    "type": { "type": ["string", "null"], "title": "Type", "enum": ["open", "clean", "watertight", null], "description": "open: holes and loose bits stay as they were scanned. clean: loose bits go, open edges are tidied, and holes up to 40 mm around are filled. watertight: one closed surface, every hole filled, without loose pieces much smaller than the largest. clean unless given. What is filled was not scanned" },
                    "holes": choice(&["keep", "small", "all"], "Older way to say the type: keep is open, small is clean. all fills every hole and leaves loose bits. Not with another type"),
                    "smooth": choice(&["off", "light", "strong"], "Takes out the roughness of the scan and keeps edges. light moves nothing further than 0.1 mm, strong 0.3 mm. light unless given"),
                    "triangles": { "type": ["integer", "null"], "title": "Triangles", "minimum": TRIANGLES[0], "maximum": TRIANGLES[1], "description": "At most about so many, more of them where the surface curves. All unless given; not together with within_mm" },
                    "within_mm": { "type": ["number", "null"], "title": "Within", "minimum": WITHIN[0], "maximum": WITHIN[1], "description": "As few triangles as keep the shape within this distance" },
                    "closed": typed("boolean", "Older way to say the type watertight"),
                    "lose_edits": typed("boolean", "Also when the mesh there is was edited, and the edits go with it"),
                }),
                &[],
            )
        },
        gives: queued,
        run: Run::Quick(|s, _, p| {
            changeable(s)?;
            let mut settings = p.clone();
            settings.as_object_mut().map(|o| o.remove("lose_edits"));
            let make = Make::from_json(&settings).or_else(|e| no(Kind::Bad, "A mesh cannot be made this way", e))?;
            if s.joining.saved.is_some() && !s.joining.busy() && s.joining.frames == 0 {
                return no(Kind::Conflict, "There is nothing to make a mesh of yet. Scan something first", "");
            }
            if !s.joining.busy() {
                editing::losing(s, p)?;
            }
            queue(s, Task::Mesh(make), "making the mesh", false)
        }),
    },
    Command {
        id: "mesh.select",
        label: "Choose on the mesh",
        doc: "Chooses a place on the mesh that model.mesh made, to work on: with a brush, an outline, a box, or whole pieces and areas. It is tinted in the window. Everything the mesh commands do can be taken back with mesh.undo, and the scan stays as it is.",
        mark: Mark::Changes,
        takes: editing::select_takes,
        gives: editing::gives,
        run: Run::Slow(editing::select),
    },
    Command {
        id: "mesh.change_selection",
        label: "Change what is chosen",
        doc: "Makes what is chosen on the mesh larger or smaller, turns it round, or chooses nothing.",
        mark: Mark::Changes,
        takes: editing::change_takes,
        gives: editing::gives,
        run: Run::Slow(editing::change_selection),
    },
    Command {
        id: "mesh.delete",
        label: "Delete",
        doc: "Takes away what is chosen on the mesh. That leaves a hole.",
        mark: Mark::Changes,
        takes: nothing,
        gives: editing::gives,
        run: Run::Slow(editing::delete),
    },
    Command {
        id: "mesh.problems",
        label: "Find problems",
        doc: "Finds what is wrong with the mesh: holes, bad spots and loose bits, each with its place and a number for mesh.repair.",
        mark: Mark::Reads,
        takes: editing::problems_takes,
        gives: editing::problems_gives,
        run: Run::Slow(editing::problems),
    },
    Command {
        id: "mesh.repair",
        label: "Repair",
        doc: "Repairs what mesh.problems found, one or all in one step: closes holes, makes bad spots anew and takes loose bits away.",
        mark: Mark::Changes,
        takes: editing::repair_takes,
        gives: editing::repair_gives,
        run: Run::Slow(editing::repair),
    },
    Command {
        id: "mesh.stray",
        label: "Choose stray bits",
        doc: "Chooses all pieces of the mesh smaller than a size, to see what mesh.delete would then take away. Never the largest piece.",
        mark: Mark::Changes,
        takes: editing::stray_takes,
        gives: editing::stray_gives,
        run: Run::Slow(editing::stray),
    },
    Command {
        id: "mesh.erase",
        label: "Erase and fill",
        doc: "Takes away what is chosen on the mesh, such as a bump, a sticker or a scar, and lets the surface around it go on there.",
        mark: Mark::Changes,
        takes: editing::erase_takes,
        gives: editing::erase_gives,
        run: Run::Slow(editing::erase),
    },
    Command {
        id: "mesh.fill",
        label: "Fill hole",
        doc: "Closes one hole of the mesh: flat, on with the slope of the surface at its edge, or on with its curve.",
        mark: Mark::Changes,
        takes: editing::fill_takes,
        gives: editing::gives,
        run: Run::Slow(editing::fill),
    },
    Command {
        id: "mesh.bridge",
        label: "Bridge",
        doc: "Lays a strip of surface across a long hole of the mesh, which leaves two smaller ones that are easier to fill well.",
        mark: Mark::Changes,
        takes: editing::bridge_takes,
        gives: editing::gives,
        run: Run::Slow(editing::bridge),
    },
    Command {
        id: "mesh.cut_flat",
        label: "Cut flat",
        doc: "Cuts the mesh along a plane, takes one side away and closes the cut with a flat end, as for a level foot. Needs a mesh without holes where it is cut, unless it stays open there. The scan itself stays as it is.",
        mark: Mark::Changes,
        takes: || editing::plane_takes(true),
        gives: editing::gives,
        run: Run::Slow(editing::cut_flat),
    },
    Command {
        id: "mesh.mirror",
        label: "Mirror",
        doc: "Takes one side of a plane through the mesh away and puts the other side there, mirrored and joined: for something with two like halves of which one was scanned better.",
        mark: Mark::Changes,
        takes: || editing::plane_takes(false),
        gives: editing::gives,
        run: Run::Slow(editing::mirror),
    },
    Command {
        id: "mesh.make_printable",
        label: "Make printable",
        doc: "Makes one closed body of the mesh, for 3D printing: a new surface lies on the scanned one, goes smoothly across every hole, never runs through itself, and stands on a flat foot when the scan is open below. Loose parts and hollows inside go. Tells what was made up, moved or lost. The scan itself stays as it is.",
        mark: Mark::Changes,
        takes: editing::printable_takes,
        gives: editing::printable_gives,
        run: Run::Slow(editing::make_printable),
    },
    Command {
        id: "mesh.check_print",
        label: "Check for printing",
        doc: "Tells whether the mesh can be 3D printed: closed, one piece, nothing through itself, walls at least wall_mm thick, and a flat face to stand on; with `for` also what filament, resin or powder needs; with its size, its volume and the places where it is too thin.",
        mark: Mark::Reads,
        takes: editing::check_takes,
        gives: editing::check_gives,
        run: Run::Slow(editing::check_print),
    },
    Command {
        id: "mesh.show_walls",
        label: "Show wall thickness",
        doc: "Shows how thick the walls of the mesh are as colours on it: dark red to orange where they are too thin, then yellow, and grey where they are thick enough. It changes nothing of the mesh and goes away when that is edited. What is chosen does not show meanwhile.",
        mark: Mark::Changes,
        takes: editing::walls_takes,
        gives: editing::walls_gives,
        run: Run::Slow(editing::show_walls),
    },
    Command {
        id: "mesh.undo",
        label: "Undo",
        doc: "Takes back the last edits of the mesh, also after the scan was closed and opened again. With all, the mesh is as it was made.",
        mark: Mark::Changes,
        takes: editing::steps_takes,
        gives: editing::gives,
        run: Run::Slow(editing::undo),
    },
    Command {
        id: "mesh.redo",
        label: "Redo",
        doc: "Does edits again that mesh.undo took back. A new edit in between leaves nothing to do again.",
        mark: Mark::Changes,
        takes: editing::steps_takes,
        gives: editing::gives,
        run: Run::Slow(editing::redo),
    },
    Command {
        id: "mesh.smooth",
        label: "Smooth",
        doc: "Evens out ripples and noise on what is chosen on the mesh, or on all of it when nothing is. Larger shapes stay as they are.",
        mark: Mark::Changes,
        takes: reworking::smooth_takes,
        gives: reworking::reworked,
        run: Run::Slow(reworking::smooth),
    },
    Command {
        id: "mesh.fewer",
        label: "Fewer triangles",
        doc: "Makes do with fewer triangles on what is chosen on the mesh, or on all of it when nothing is: few on flat places, more where it is curved.",
        mark: Mark::Changes,
        takes: reworking::fewer_takes,
        gives: reworking::reworked,
        run: Run::Slow(reworking::fewer),
    },
    Command {
        id: "mesh.more",
        label: "More triangles",
        doc: "Divides the triangles of what is chosen on the mesh, or of all of it when nothing is, into smaller ones. The surface stays where it is.",
        mark: Mark::Changes,
        takes: reworking::more_takes,
        gives: reworking::more_gives,
        run: Run::Slow(reworking::more),
    },
    Command {
        id: "mesh.flatten",
        label: "Flatten",
        doc: "Makes what is chosen on the mesh flat: all of it goes into the plane that fits it best.",
        mark: Mark::Changes,
        takes: nothing,
        gives: reworking::reworked,
        run: Run::Slow(reworking::flatten),
    },
    Command {
        id: "mesh.spikes",
        label: "Remove spikes",
        doc: "Takes back single points that stick out of the surface like needles, on what is chosen or on all of the mesh. Edges and corners of the object stay.",
        mark: Mark::Changes,
        takes: reworking::spikes_takes,
        gives: reworking::spikes_gives,
        run: Run::Slow(reworking::spikes),
    },
    Command {
        id: "mesh.even",
        label: "Even triangles",
        doc: "Makes all triangles about the same size on what is chosen on the mesh, or on all of it when nothing is. The shape and its sharp edges stay.",
        mark: Mark::Changes,
        takes: reworking::even_takes,
        gives: reworking::even_gives,
        run: Run::Slow(reworking::even),
    },
    Command {
        id: "mesh.thicken",
        label: "Thicken",
        doc: "Makes a wall of an open surface, so that it becomes a solid body: of whole pieces that are chosen, or of all of the mesh when nothing is.",
        mark: Mark::Changes,
        takes: reworking::thicken_takes,
        gives: reworking::thicken_gives,
        run: Run::Slow(reworking::thicken),
    },
    Command {
        id: "mesh.hollow",
        label: "Hollow",
        doc: "Leaves only a wall of a closed mesh. Everything further in goes, to save material in a print.",
        mark: Mark::Changes,
        takes: reworking::hollow_takes,
        gives: reworking::reworked,
        run: Run::Slow(reworking::hollow),
    },
    Command {
        id: "mesh.turn_over",
        label: "Turn over",
        doc: "Lets the surface face the other way, where it came out inside out: what is chosen, or all of it when nothing is.",
        mark: Mark::Changes,
        takes: nothing,
        gives: reworking::reworked,
        run: Run::Slow(reworking::turn_over),
    },
    Command {
        id: "mesh.brush",
        label: "Brush",
        doc: "Smooths, flattens or pushes the surface along a line, as a brush does. What is chosen has nothing to do with it and stays chosen.",
        mark: Mark::Changes,
        takes: reworking::brush_takes,
        gives: reworking::reworked,
        run: Run::Slow(reworking::brush),
    },
    Command {
        id: "mesh.push",
        label: "Push out or in",
        doc: "Moves the surface out or in, everywhere by as much: what is chosen, with a slope to the rest around it, or all of the mesh when nothing is.",
        mark: Mark::Changes,
        takes: reworking::push_takes,
        gives: reworking::thicken_gives,
        run: Run::Slow(reworking::push),
    },
    Command {
        id: "mesh.repair_all",
        label: "Repair all",
        doc: "Looks for everything wrong with the mesh and mends what can be mended without guessing, as one edit: bad spots, tiny holes, and loose bits under a size. Says how much was mended and what is left.",
        mark: Mark::Changes,
        takes: reworking::repair_all_takes,
        gives: reworking::repair_all_gives,
        run: Run::Slow(reworking::repair_all),
    },
    Command {
        id: "mesh.remove_loose",
        label: "Remove loose bits",
        doc: "Takes away all small pieces that float beside the largest one, as one edit. Says how many went and how many larger ones are left. To see them first: mesh.stray chooses them.",
        mark: Mark::Changes,
        takes: reworking::remove_loose_takes,
        gives: reworking::remove_loose_gives,
        run: Run::Slow(reworking::remove_loose),
    },
    Command {
        id: "mesh.pieces",
        label: "List the loose pieces",
        doc: "Lists the pieces of the mesh that do not hang together, with their size. To save one as a file or keep only that one: mesh.select by piece with its at, then mesh.save_chosen or mesh.keep.",
        mark: Mark::Reads,
        takes: reworking::pieces_takes,
        gives: reworking::pieces_gives,
        run: Run::Slow(reworking::pieces),
    },
    Command {
        id: "mesh.save_chosen",
        label: "Save what is chosen",
        doc: "Saves what is chosen of the mesh as a file of its own, in mm except for GLB, and leaves the mesh as it is. Without a path it goes into the folder exports beside the scans, under a new name.",
        mark: Mark::Files,
        takes: reworking::save_chosen_takes,
        gives: reworking::save_chosen_gives,
        run: Run::Slow(reworking::save_chosen),
    },
    Command {
        id: "mesh.keep",
        label: "Keep only this",
        doc: "Takes all of the mesh away that is not chosen, as one edit.",
        mark: Mark::Changes,
        takes: || object(json!({}), &[]),
        gives: editing::gives,
        run: Run::Slow(reworking::keep),
    },
    Command {
        id: "mesh.scale",
        label: "Scale",
        doc: "Makes the whole mesh larger or smaller, for example for a material that shrinks, or until one side has the length it should. The middle of its foot stays where it is. The scanned points keep their size, so the mesh no longer lies on them.",
        mark: Mark::Changes,
        takes: reworking::scale_takes,
        gives: reworking::scale_gives,
        run: Run::Slow(reworking::scale),
    },
    Command {
        id: "mesh.sharpen",
        label: "Sharpen edges",
        doc: "Makes a rounded edge sharp again: over the chosen strip the surfaces on both sides go on until they meet. Choose the rounding along the edge, all of it and little more.",
        mark: Mark::Changes,
        takes: nothing,
        gives: reworking::reworked,
        run: Run::Slow(reworking::sharpen),
    },
    Command {
        id: "model.table",
        label: "Hide table",
        doc: "Leaves out the table the object stands on, and all below it, or shows it again.",
        mark: Mark::Changes,
        takes: || object(json!({ "hide": { "type": "boolean" } }), &["hide"]),
        gives: || at_least(json!({ "hide": { "type": "boolean" }, "table_found": typed("boolean", "Without a table, hiding does nothing") })),
        run: Run::Quick(|s, _, p| {
            changeable(s)?;
            s.joining.finish.no_table = p["hide"] == true;
            Ok(json!({ "hide": s.joining.finish.no_table, "table_found": s.joining.table }))
        }),
    },
    Command {
        id: "model.holes",
        label: "Holes",
        doc: "Fills holes in the quick surface of model.result; a mesh has its own setting. None, those up to 40 mm around, or all. What is filled was not scanned. Points alone have no holes to fill.",
        mark: Mark::Changes,
        takes: || object(json!({ "fill": choice(&["keep", "small", "all"], "Which") }), &["fill"]),
        gives: || at_least(json!({ "fill": { "type": "string" } })),
        run: Run::Quick(|s, _, p| {
            changeable(s)?;
            s.joining.finish.holes = p["fill"].as_str().and_then(Holes::named).unwrap_or_default();
            Ok(json!({ "fill": s.joining.finish.holes.name() }))
        }),
    },
    Command {
        id: "model.cut",
        label: "Cut",
        doc: "Cuts away everything inside an outline, through the whole depth of the model or, with only_seen, only what is in front. Give the outline in pixels of a picture from model.picture, or from -1 to 1 with a view matrix. Or give strokes, to cut away only what is near a line, as a brush does, or a box, to keep only what is in it. model.uncut takes it back.",
        mark: Mark::Changes,
        takes: || {
            object(
                json!({
                    "outline": list(numbers(2, "x, y"), 3, Cut::MOST_POINTS, "Corners of the outline in turn"),
                    "keep": typed("boolean", "Cuts away everything outside of the outline instead, to keep one thing"),
                    "only_seen": typed("boolean", "Cuts away only what can be seen in that view, and leaves what lies behind it. Not with keep"),
                    "open": numbers(4, "With only_seen: what lies farther along the first three, a direction of length 1, than the last in mm is not looked at and stays"),
                    "picture": whole(1, i64::MAX, "Number of the picture the outline is drawn in"),
                    "view": numbers(16, "Instead of a picture: 4x4 matrix from the scan as it is shown, in mm, to the view, column by column"),
                    "strokes": list(json!({
                        "type": "object",
                        "properties": { "radius_mm": number(0.05, 500.0, "How far from the line things go"), "line": list(numbers(3, "x, y, z in mm, as the scan is shown"), 1, Cut::MOST_STROKED, "Points of the line in turn") },
                        "required": ["radius_mm", "line"], "additionalProperties": false,
                    }), 1, Cut::MOST_STROKED, "Instead of an outline: all strokes of a brush that make one cut"),
                    "box": block("Instead of an outline: all outside of this box goes. model.box says how much that is, and gives one to begin with"),
                    "version": whole(0, i64::MAX, "With view, strokes or box: version of the model it was drawn on"),
                }),
                &[],
            )
        },
        gives: || at_least(json!({ "cuts": { "type": "integer" } })),
        run: Run::Quick(cut),
    },
    Command {
        id: "model.box",
        label: "Box",
        doc: "Says how much of the model lies outside of a box, before model.cut takes that away. Without a box it gives one to begin with, round all that hangs together with what was seen best. It is rather too large than too small. Changes nothing.",
        mark: Mark::Reads,
        takes: || object(json!({ "box": block("The box; its numbers stand along its own sides") }), &[]),
        gives: || at_least(json!({ "box": { "type": "object" }, "points": { "type": "integer" }, "outside": typed("integer", "How many of the points would go"), "version": { "type": "integer" } })),
        run: Run::Slow(boxed),
    },
    Command {
        id: "model.uncut",
        label: "Undo cut",
        doc: "Takes back the last cut, or all of them. There is no way to redo them but to draw them again.",
        mark: Mark::Changes,
        takes: || object(json!({ "all": { "type": "boolean" } }), &[]),
        gives: || at_least(json!({ "cuts": typed("integer", "How many are left") })),
        run: Run::Quick(|s, _, p| {
            settled(s)?;
            alone(s)?;
            let cuts = &mut s.joining.finish.cuts;
            cuts.truncate(if p["all"] == true { 0 } else { cuts.len().saturating_sub(1) });
            Ok(json!({ "cuts": cuts.len() }))
        }),
    },
    Command {
        id: "scan.position",
        label: "Position",
        doc: "Where the scan stands: the box around it, its middle, and how it was moved and turned from where the program put it. Unless it was moved, x and y lie on the table, z is up, and zero is where the scan began. This is the scan by itself, not how it lies to other scans of its project.",
        mark: Mark::Reads,
        takes: nothing,
        gives: position::read_gives,
        run: Run::Slow(position::read),
    },
    Command {
        id: "scan.centre",
        label: "Centre",
        doc: "Centers the scan: its middle comes over the zero point and it stands at height 0. Counts what is left of it after cuts, without the table. Like all moves it keeps the scan as it is, is quick, and can be undone.",
        mark: Mark::Changes,
        takes: position::centre_takes,
        gives: position::gives,
        run: Run::Slow(position::centred),
    },
    Command {
        id: "scan.move",
        label: "Move",
        doc: "Moves the scan by so many mm along the axes, so that zero lies elsewhere on it. This is the scan by itself, not how it lies to other scans of its project. Ask for places again after any move: those of scan.advice, mesh.problems or compare.result from before are of where it was.",
        mark: Mark::Changes,
        takes: position::shift_takes,
        gives: position::gives,
        run: Run::Quick(position::shifted),
    },
    Command {
        id: "scan.turn",
        label: "Turn",
        doc: "Turns (rotates) the scan about one axis by any angle, also in quarters. scan.centre puts it back on height 0 after that.",
        mark: Mark::Changes,
        takes: position::turn_takes,
        gives: position::gives,
        run: Run::Slow(position::turned),
    },
    Command {
        id: "scan.square",
        label: "Square it",
        doc: "Turns the scan about z so that its sides lie along x and y, the longer ones along x. It stays upright.",
        mark: Mark::Changes,
        takes: nothing,
        gives: position::gives,
        run: Run::Slow(position::squared),
    },
    Command {
        id: "scan.axes",
        label: "Axes",
        doc: "Lays the axes by something on the scan: the flat face at a place becomes its bottom, top, front, back, left or right, or the cylinder there, or an edge from one place to another, lies along x, y or z. What is upright stays so for front, back, left, right, x and y, unless the face or cylinder itself points up or down. First the bottom, then the front or an axis.",
        mark: Mark::Changes,
        takes: position::axes_takes,
        gives: position::axes_gives,
        run: Run::Slow(position::axes),
    },
    Command {
        id: "scan.align",
        label: "Line up by shapes",
        doc: "Lines the scan up by one to three fitted shapes, the datums A, B and C of a drawing. A is met exactly; B turns it about that as far as it can, and C what is still open. Faces come to lie through the zero point, holes, posts and balls on it, or beside it along an axis. What none of them sets stays as it was. Undone with scan.position_undo.",
        mark: Mark::Changes,
        takes: datums::align_takes,
        gives: datums::align_gives,
        run: Run::Slow(datums::align),
    },
    Command {
        id: "scan.zero",
        label: "Zero point",
        doc: "Puts the zero point (origin) on a place of the scan. The axes keep their directions.",
        mark: Mark::Changes,
        takes: position::zero_takes,
        gives: position::gives,
        run: Run::Quick(position::zeroed),
    },
    Command {
        id: "scan.position_undo",
        label: "Undo move",
        doc: "Takes back the last move, turn, centring or zero point. Kept with the scan, so this works after opening it again too.",
        mark: Mark::Changes,
        takes: nothing,
        gives: position::gives,
        run: Run::Quick(position::undone),
    },
    Command {
        id: "scan.position_redo",
        label: "Redo move",
        doc: "Does again what scan.position_undo took back.",
        mark: Mark::Changes,
        takes: nothing,
        gives: position::gives,
        run: Run::Quick(position::redone),
    },
    Command {
        id: "scan.position_reset",
        label: "Reset position",
        doc: "Puts the scan back to where the program put it: levelled, with the table at height 0 if there is one. Can be undone.",
        mark: Mark::Changes,
        takes: nothing,
        gives: position::gives,
        run: Run::Quick(position::reset),
    },
    Command {
        id: "model.stray",
        label: "Small pieces and noise",
        doc: "Finds all pieces of the points smaller than a size that lie apart from the rest, lone points among them, and marks them in the window, to see what model.delete_stray would then take away. Never the piece with the most points. Or finds the noise instead: points that stick out of the surface around them and were seen little. Look at the list: a small thing that was meant to be scanned can be one of them.",
        mark: Mark::Changes,
        takes: cleaning::find_takes,
        gives: cleaning::find_gives,
        run: Run::Slow(cleaning::find),
    },
    Command {
        id: "model.delete_stray",
        label: "Delete small pieces or noise",
        doc: "Deletes the small pieces or the noise found by model.stray from the points, and from what is made of them. It is one more cut: model.uncut takes it back.",
        mark: Mark::Changes,
        takes: nothing,
        gives: cleaning::delete_gives,
        run: Run::Quick(cleaning::delete),
    },
    Command {
        id: "model.check",
        label: "Check the model",
        doc: "Measures the model to judge the scan: its size, how well it was seen, and its open edges.",
        mark: Mark::Reads,
        takes: nothing,
        gives: || {
            at_least(json!({
                "version": { "type": "integer" }, "ready": typed("boolean", "The model shows all that was scanned and chosen"),
                "points": { "type": "integer" }, "triangles": { "type": "integer" }, "spacing_mm": { "type": "number" },
                "low_mm": numbers(3, "Corner of the box around it; unless it was moved, the table is at height 0"), "size_mm": numbers(3, "Along x, y and up"),
                "over_table_mm": { "type": ["array", "null"], "items": { "type": "number" }, "description": "Heights of its lowest and highest point over the table, which stay the same when the scan is moved. If more lies under it than on it, a side of the object was taken for a table. Null when no table was found" },
                "seen": {
                    "type": ["object", "null"], "description": "Null for a finished model of EXStar, which does not tell", "required": ["middle", "little_share"],
                    "properties": { "middle": typed("number", "How often half of the points were seen at least, counted as frames taken squarely from 300 mm"), "little_share": typed("number", "Share seen less than 3 times, which is rough") },
                },
                "open_edges": at_least(json!({ "count": typed("integer", "Holes and outer edges; 0 for a closed surface and for points"), "longest_mm": typed("array", "Length around the five longest") })),
                "surface_mm2": typed("number", "0 for points"), "volume_mm3": { "type": ["number", "null"], "description": "Null unless the surface is closed; model.mesh with closed makes one that is" },
            }))
        },
        run: Run::Slow(check_model),
    },
    Command {
        id: "model.report",
        label: "Report card",
        doc: "How good the scan is, in a few lines for the person, each with a mark and the command that helps: what was covered, detail, frames without a place, colours, the mesh, size. Changes nothing. The numbers behind it: model.check and scan.advice. Can take seconds. Pause first.",
        mark: Mark::Reads,
        takes: nothing,
        gives: reporting::gives,
        run: Run::Slow(reporting::report),
    },
    Command {
        id: "model.measure",
        label: "Measure",
        doc: "Distance between two points of the model in mm. Give them as x, y, z, or as pixels of a picture from model.picture. Each is moved to the nearest scanned point.",
        mark: Mark::Reads,
        takes: || {
            object(
                json!({
                    "points": list(numbers(3, "x, y, z in mm"), 2, 2, "As the scan is shown"),
                    "pixels": list(numbers(2, "x, y"), 2, 2, "Instead of points, with picture"),
                    "picture": whole(1, i64::MAX, "Number of the picture"),
                }),
                &[],
            )
        },
        gives: || at_least(json!({ "distance_mm": { "type": "number" }, "along_mm": numbers(3, "Along x, y and up"), "points": list(numbers(3, ""), 2, 2, "The scanned points"), "moved_mm": numbers(2, "How far each was from the point asked for"), "ready": typed("boolean", "The model shows all that was scanned and chosen") })),
        run: Run::Slow(measure),
    },
    Command {
        id: "model.section",
        label: "Cross-section",
        doc: "Cuts the surface that is shown, or the mesh while only points are, with a flat plane and gives the size of the outline there. The model itself stays whole. model.save_section makes a drawing of it.",
        mark: Mark::Reads,
        takes: || {
            object(
                json!({
                    "axis": choice(&AXES, "Direction the plane is square to: x and y lie on the table, z is up"),
                    "at_mm": typed("number", "Where on that axis; model.check tells how far the model reaches"),
                    "outline": typed("boolean", "Gives the points of the lines, too; there can be thousands"),
                }),
                &["axis", "at_mm"],
            )
        },
        gives: || {
            let mut all = at_least(json!({
                "lines": typed("integer", "Separate lines; 0 when the plane misses the model"), "open_lines": typed("integer", "Those that do not close, where the surface has a hole"),
                "length_mm": typed("number", "Of all lines"), "size_mm": { "type": ["array", "null"], "description": "Width and height of the outline" },
                "area_mm2": { "type": ["number", "null"], "description": "What it encloses, without holes; null unless all lines close" },
                "version": typed("integer", "Of the model that was cut"),
                "ready": typed("boolean", "The model shows all that was scanned and chosen"),
            }));
            // Only when it was asked for.
            all["properties"]["outline"] = typed("array", "For each line its points in space, as x, y, z in mm; the first is there again at the end of one that closes");
            all
        },
        run: Run::Slow(cut_through),
    },
    Command {
        id: "model.save_section",
        label: "Save a cross-section",
        doc: "Saves the outline where a flat plane cuts the surface as a DXF drawing in mm, for CAD programs. Without a path it goes into the folder exports beside the scans, under a new name.",
        mark: Mark::Files,
        takes: || {
            object(
                json!({
                    "axis": choice(&AXES, "As for model.section"), "at_mm": typed("number", "As for model.section"),
                    "version": whole(0, i64::MAX, "From model.section: then only that same model is cut"),
                    "path": typed("string", "Full path on a drive of this computer, ending in dxf; the folder must exist"),
                    "overwrite": typed("boolean", "Replace the file if there is one"),
                }),
                &["axis", "at_mm"],
            )
        },
        gives: || at_least(json!({ "file": { "type": "string" }, "lines": { "type": "integer" }, "open_lines": typed("integer", "Those that do not close, where the surface has a hole"), "ready": typed("boolean", "The model shows all that was scanned and chosen") })),
        run: Run::Slow(save_section),
    },
    Command {
        id: "shape.fit",
        label: "Fit a shape",
        doc: "Lays a plane, cylinder, sphere or cone through the scanned points at a place on the model, as far as the surface follows it, and gives its size, such as the diameter of a hole, its place and direction, and how well it fits. It is kept with the scan, which itself stays as it is. A hole is a cylinder seen from inside.",
        mark: Mark::Changes,
        takes: inspecting::fit_takes,
        gives: inspecting::fit_gives,
        run: Run::Slow(inspecting::fit),
    },
    Command {
        id: "shape.list",
        label: "Fitted shapes",
        doc: "All shapes that were fitted to this scan, measured again if the scan has changed since.",
        mark: Mark::Reads,
        takes: nothing,
        gives: inspecting::kept_schema,
        run: Run::Slow(inspecting::list_shapes),
    },
    Command {
        id: "shape.find",
        label: "Find shapes",
        doc: "Finds the largest flat faces, holes and round posts of the scan by itself and fits a shape to each, as shape.fit does where you say. Leaves out what is not sure, and what is there already. Takes up to a minute on a large scan.",
        mark: Mark::Changes,
        takes: || object(json!({ "most": whole(1, 50, "So many at most. 12 unless given") }), &[]),
        gives: inspecting::list_schema,
        run: Run::Slow(inspecting::find),
    },
    Command {
        id: "shape.to_design",
        label: "Check shapes with the design",
        doc: "Finds for each fitted shape the face of the design it was made from, while the scan is compared with a STEP file or a SolidCraft design, and tells the size it should have and how far it is off. This stays with the scan. New shapes are checked by themselves meanwhile.",
        mark: Mark::Changes,
        takes: nothing,
        gives: inspecting::design_gives,
        run: Run::Slow(inspecting::to_design),
    },
    Command {
        id: "shape.datums",
        label: "Name the datums",
        doc: "Says which fitted shapes are the datums A, B and C of the drawing. This moves nothing: scan.align and compare.datums then take them. Kept with the scan, and shown in the window.",
        mark: Mark::Changes,
        takes: datums::name_takes,
        gives: datums::name_gives,
        run: Run::Slow(datums::name),
    },
    Command {
        id: "shape.rename",
        label: "Rename a shape",
        doc: "Gives a fitted shape another name, such as the one it has on a drawing.",
        mark: Mark::Changes,
        takes: || object(json!({ "id": whole(1, i64::MAX, "As shape.list gives it"), "name": typed("string", "Up to 60 letters") }), &["id", "name"]),
        gives: inspecting::fit_gives,
        run: Run::Slow(inspecting::rename),
    },
    Command {
        id: "shape.delete",
        label: "Delete shapes",
        doc: "Forgets fitted shapes. The scan stays as it is, so they can be fitted again.",
        mark: Mark::Changes,
        takes: || object(json!({ "ids": list(whole(1, i64::MAX, ""), 1, crate::inspect::MOST, "As shape.list gives them") }), &["ids"]),
        gives: || at_least(json!({ "left": typed("integer", "How many shapes there are still") })),
        run: Run::Slow(inspecting::delete),
    },
    Command {
        id: "dimension.add",
        label: "Dimension",
        doc: "Measures between fitted shapes as a drawing does: a distance or an angle between two, a diameter, or how flat, round or cylindrical one is. With a size it should have and a tolerance it says right or wrong. Kept with the scan.",
        mark: Mark::Changes,
        takes: inspecting::dimension_takes,
        gives: inspecting::dimension_gives,
        run: Run::Slow(inspecting::add_dimension),
    },
    Command {
        id: "dimension.list",
        label: "Dimensions",
        doc: "All dimensions of this scan with what they measure now, and the shapes they belong to.",
        mark: Mark::Reads,
        takes: nothing,
        gives: inspecting::dimensions_schema,
        run: Run::Slow(inspecting::list_shapes),
    },
    Command {
        id: "dimension.change",
        label: "Change a dimension",
        doc: "Gives a dimension another name, or another size it should have and tolerance.",
        mark: Mark::Changes,
        takes: inspecting::change_takes,
        gives: inspecting::dimension_gives,
        run: Run::Slow(inspecting::change_dimension),
    },
    Command {
        id: "dimension.delete",
        label: "Delete dimensions",
        doc: "Forgets dimensions. The shapes they were measured from stay.",
        mark: Mark::Changes,
        takes: || object(json!({ "ids": list(whole(1, i64::MAX, ""), 1, crate::inspect::MOST, "As dimension.list gives them") }), &["ids"]),
        gives: || at_least(json!({ "left": typed("integer", "How many there are still") })),
        run: Run::Slow(inspecting::delete_dimensions),
    },
    Command {
        id: "dimension.export",
        label: "Table of dimensions",
        doc: "Writes all dimensions and shapes of this scan into a table: CSV, which spreadsheets open, or pages to print (PDF). Without a path it goes into the folder exports beside the scans, under a new name.",
        mark: Mark::Files,
        takes: || object(json!({ "format": choice(&["csv", "pdf"], "csv unless given"), "path": typed("string", "Full path on a drive of this computer, ending in the format; the folder must exist"), "overwrite": typed("boolean", "Replace the file if there is one") }), &[]),
        gives: || at_least(json!({ "file": { "type": "string" }, "dimensions": typed("integer", "How many are in it") })),
        run: Run::Slow(inspecting::save_table),
    },
    Command {
        id: "model.stickers",
        label: "Stickers and tags",
        doc: "The stickers and numbered tags the scan knows, and where they are on the model. What is in view now is under seen in the state.",
        mark: Mark::Reads,
        takes: nothing,
        gives: || {
            at_least(json!({
                "stickers": { "type": "array", "items": at_least(json!({ "at": numbers(3, "x, y, z in mm"), "facing": numbers(3, "Direction it looks to"), "radius_mm": typed("number", "Of the white dot"), "edge_mm": typed("number", "From the middle to the edge of the black ring") })) },
                "tags": { "type": "array", "items": at_least(json!({ "id": typed("integer", "Its number"), "corners": list(numbers(3, "x, y, z in mm"), 4, 4, "Around, from the top left as printed") })) },
                "ready": typed("boolean", "The model shows all that was scanned and chosen"),
            }))
        },
        run: Run::Slow(|env, _| {
            let (m, _, ready) = the_model(env, None)?;
            let mut v = marks::known(&m.stickers);
            v["ready"] = json!(ready);
            Ok(v)
        }),
    },
    Command {
        id: "model.picture",
        label: "Picture of the model",
        doc: "Draws the model from any side, to scale. Its number can be used to cut and measure in it.",
        mark: Mark::Reads,
        takes: || {
            object(
                json!({
                    "from": choice(&SIDES.map(|s| s.0), "Side to look from; corner is from the front right and above, and is used unless given"),
                    "yaw": number(-360.0, 360.0, "Instead of from: degrees around, 0 front, 90 right"),
                    "pitch": number(-90.0, 90.0, "Instead of from: degrees up"),
                    "show": choice(&["color", "shape", "seen", "distance"], "Camera colours, plain shape (used unless given), or how well each spot was seen: red a little, green well. distance needs compare.open: grey where the scan is right, red outside the reference, blue inside, dark where nothing of it is near; or what compare.look chose"),
                    "centre": numbers(3, "Point in the middle of the picture; the whole model fits unless given"),
                    "width_mm": number(1.0, 100_000.0, "How much fits across; smaller is closer"),
                    "size": list(whole(64, 1600, "Pixels"), 2, 2, "Width and height; 900 x 700 unless given"),
                }),
                &[],
            )
        },
        gives: || {
            at_least(json!({
                "picture": typed("integer", "Its number"), "mm_per_pixel": { "type": "number" }, "centre": numbers(3, ""), "width_mm": { "type": "number" }, "size": numbers(2, ""),
                "version": { "type": "integer" }, "ready": typed("boolean", "The model shows all that was scanned and chosen"), "images": image(),
            }))
        },
        run: Run::Slow(draw),
    },
    Command {
        id: "window.view",
        label: "Turn the view",
        doc: "Turns what the person sees in the window or on the page, so that you can show them a spot. Takes from, yaw, pitch, centre and width_mm as model.picture does. It changes nothing in the model, and is refused while scanning is on.",
        mark: Mark::Changes,
        takes: || {
            object(
                json!({
                    "from": choice(&SIDES.map(|s| s.0), "Side to look from; corner is from the front right and above, and is used unless given"),
                    "yaw": number(-360.0, 360.0, "Instead of from: degrees around, 0 front, 90 right"),
                    "pitch": number(-90.0, 90.0, "Instead of from: degrees up"),
                    "centre": numbers(3, "Point in the middle of the view; the whole model fits unless given"),
                    "width_mm": number(1.0, 100_000.0, "How much fits across, with centre; 100 unless given"),
                }),
                &[],
            )
        },
        gives: || at_least(json!({ "watched": typed("boolean", "A window or page is open that can show it") })),
        run: Run::Quick(turn_view),
    },
    Command {
        id: "camera.picture",
        label: "Picture of a camera",
        doc: "The latest image of a camera, or the depth image, to see what the scanner sees.",
        mark: Mark::Reads,
        takes: || object(json!({ "camera": choice(&VIEWS, "left and right are infrared, red where overexposed; depth is red near and blue far") }), &["camera"]),
        gives: || at_least(json!({ "camera": { "type": "string" }, "frame": { "type": "integer" }, "live": typed("boolean", "Images are coming in now"), "images": image() })),
        run: Run::Slow(look),
    },
    Command {
        id: "model.export",
        label: "Save the model",
        doc: "Saves the model as a file, in mm except for GLB, which is always in metres: the mesh of model.mesh if it is up to date, whatever is shown, and otherwise the points or the surface. ASC always has the points. STL and 3MF need a mesh or a surface. Photos take some seconds; an OBJ with them is three files that have to stay together. Without a path it goes into the folder exports beside the scans, under a new name.",
        mark: Mark::Files,
        takes: || {
            object(
                json!({
                    "format": choice(&KINDS, "PLY has colours and normals, OBJ colours, STL only the shape, ASC only the points as text, GLB all in one file for viewers and Blender, 3MF the shape for slicers, with a colour for each point"),
                    "photos": typed("boolean", "GLB and OBJ: puts the scan's colour photos on the surface, sharper than a colour for each point. Left out, GLB has them if the scan does and OBJ does not"),
                    "path": typed("string", "Full path on a drive of this computer, ending in the format; the folder must exist"),
                    "overwrite": typed("boolean", "Replace the file if there is one"),
                }),
                &["format"],
            )
        },
        gives: || {
            let mut all = at_least(json!({ "file": { "type": "string" }, "bytes": { "type": "integer" }, "points": { "type": "integer" }, "triangles": typed("integer", "0 when only points were saved"), "ready": { "type": "boolean" } }));
            // These only when there is something to say.
            for (name, entry) in [("files", typed("array", "All that belong together, when there are several")), ("picture", typed("object", "Made of the photos: its size, how many photos, and how many triangles none of them shows")), ("without_photos", typed("string", "Why a GLB has none")), ("open_edges", typed("integer", "3MF: where the surface is not closed; slicers want none"))] {
                all["properties"][name] = entry;
            }
            all
        },
        run: Run::Slow(export),
    },
    Command {
        id: "model.to_solidcraft",
        label: "Open in SolidCraft",
        doc: "Saves the model into the folder exports under a new name and opens it in SolidCraft, the CAD program, on the screen of whoever sits at this computer: a mesh or surface as STL, which becomes a mesh body, otherwise the points as PLY, which become a point cloud. Both in mm and lying as they do here. SolidCraft makes a new design of it, in the window that is open or else in a new one. Refused when it is not installed. That SolidCraft has read the file is not checked.",
        mark: Mark::Files,
        takes: || object(json!({}), &[]),
        gives: || at_least(json!({ "file": { "type": "string" }, "format": choice(&["stl", "ply"], "What was saved"), "bytes": { "type": "integer" }, "points": { "type": "integer" }, "triangles": { "type": "integer" }, "ready": { "type": "boolean" } })),
        run: Run::Slow(|env, _| to_solidcraft(env, solidcraft::find(), &solidcraft::start)),
    },
    Command {
        id: "model.pack",
        label: "Pack for an Agent",
        doc: "Makes a folder that another agent, without this program, understands by itself, or a CAD agent for reverse engineering: README, mesh (3MF), measured shapes and sections as numbers, DXF, views, a few colour photos with the place of the camera and what in each was scanned, and where no size can be taken as nothing was scanned. With for: cad the README also says how to rebuild the part as a CAD model. It goes into exports beside the scans, under a new name, with the same as one zip file; the scan stays as it is. Tell the person that the photos can show what stood behind the object; photos: none leaves them out. Make a mesh first, and fit shapes to the main faces and bores: that makes it much better. Up to a minute; scan.cancel stops it.",
        mark: Mark::Files,
        takes: packing::takes,
        gives: packing::gives,
        run: Run::Slow(packing::pack),
    },
    Command {
        id: "compare.open",
        label: "Compare with a model",
        doc: "Lays a model of how the thing should be, from a file, on the scan by its shape, and measures how far the scanned part is from that design. Clean up first: cut away what is not the thing. Nothing of the scan is changed. Switches the lights off. Then state.wait for ready; compare under scan in the state says whether it is sure how the reference lies. Takes some seconds.",
        mark: Mark::Changes,
        takes: || {
            object(
                json!({
                    "file": typed("string", "Full path on a drive of this computer, ending in stl, obj, ply or 3mf. With SolidCraft installed also step, stp, or a design of it: sc, solidcraft. These are always in mm, whatever unit says"),
                    "unit": choice(&UNITS.map(|u| u.0), "What one unit in the file is. Left out it is mm, or what a 3MF says itself; it is never guessed"),
                    "within_mm": tolerance(),
                }),
                &["file"],
            )
        },
        gives: queued,
        run: Run::Quick(|s, _, p| {
            changeable(s)?;
            let file = path_of(&json!({ "path": p["file"] }));
            if s.joining.saved.is_some() && !s.joining.busy() && s.joining.frames == 0 {
                return no(Kind::Conflict, "There is nothing to compare yet. Scan something first", "");
            }
            let unit = p["unit"].as_str().and_then(|name| UNITS.iter().find(|u| u.0 == name)).map(|u| u.1);
            queue(s, Task::Compare(Ask::Open { file, unit, within: p["within_mm"].as_f64().unwrap_or(compare::WITHIN) }), "comparing", false)
        }),
    },
    Command {
        id: "compare.place",
        label: "Say how the reference lies",
        doc: "Says how the reference lies on the scan when that is not sure: one of the ways found, or places that are on both. The exact place is then found from there. Then state.wait for ready.",
        mark: Mark::Changes,
        takes: || {
            object(
                json!({
                    "way": whole(0, 99, "One of the ways in the state, counted from 0"),
                    "points": list(numbers(6, "x, y, z on the scan as it stands, and x, y, z in mm of the same place on the reference as it is in its file"), 3, 20, "Places that are on both, instead of way, far from each other and not in a line. About 5 mm off is good enough"),
                }),
                &[],
            )
        },
        gives: queued,
        run: Run::Quick(|s, _, p| {
            changeable(s)?;
            let told = match (p["way"].as_u64(), points::<6>(&p["points"])) {
                (Some(k), points) if points.is_empty() => Told::Way(k as usize),
                (None, points) if points.len() >= 3 => Told::Points(points.into_iter().map(|[a, b, c, x, y, z]| ([a, b, c], [x, y, z])).collect()),
                _ => return no(Kind::Bad, "Choose one of the ways, or three places on both", "Give either way or points"),
            };
            let now = current(s)?;
            if matches!(told, Told::Way(k) if now.sure() || k >= now.ways().len()) {
                return no(Kind::Bad, "There is no such way", "compare under scan in the state lists them while it is not sure");
            }
            queue(s, Task::Compare(Ask::Place(told)), "laying the reference on the scan", false)
        }),
    },
    Command {
        id: "compare.datums",
        label: "Lay the design on datums",
        doc: "Lays the design on the scan by one to three fitted shapes, the datums A, B and C of its drawing, instead of fitting all of it: A lies exactly on its face of the design, then B and C as far as the ones before leave it open. So what is off shows where it is off, seen from the datums. Needs a comparison with a STEP file or a SolidCraft design that lies about right already. Then state.wait for ready.",
        mark: Mark::Changes,
        takes: datums::lay_takes,
        gives: datums::lay_gives,
        run: Run::Slow(datums::lay_design),
    },
    Command {
        id: "compare.look",
        label: "Show the comparison",
        doc: "What the window shows of a comparison: the distances as colours, one of the ways while it is not sure how the reference lies, the scan or the reference alone, or nothing of it but the model as usual.",
        mark: Mark::Changes,
        takes: || object(json!({ "at": choice(&["distance", "way", "scan", "reference", "nothing"], "distance only once it is sure, way only before"), "way": whole(0, 99, "Which way, counted from 0") }), &["at"]),
        gives: || at_least(json!({ "look": {} })),
        run: Run::Quick(|s, _, p| {
            let way = p["way"].as_u64().unwrap_or(0).to_string();
            let at = p["at"].as_str().unwrap_or_default();
            let Some(c) = &mut s.joining.comparing else { return no(Kind::Conflict, NOT_COMPARED, NOT_COMPARED_HINT) };
            if !c.show(if at == "way" { &way } else { at }) {
                return no(Kind::Conflict, if at == "way" { "There is no such way" } else { "It is not sure yet how the reference lies" }, "compare under scan in the state tells what there is");
            }
            let look = c.json(true)["look"].clone();
            if at != "nothing" {
                go_to(s, Workspace::Inspection)?;
            }
            Ok(json!({ "look": look }))
        }),
    },
    Command {
        id: "compare.result",
        label: "How far the scan is off",
        doc: "How far the scanned points, without smoothing or filling, are from the nearest place of the reference: plus is outside of it, where there is too much, minus inside. Only when it is sure how the reference lies. What was not scanned was not checked: seen_share says how much of the reference was. Of something scanned mostly from one side an even error can stay hidden, as fitting takes it for a shift. A handheld scanner is no certified measurement.",
        mark: Mark::Reads,
        takes: || object(json!({ "within_mm": tolerance() }), &[]),
        gives: || {
            let at = |doc: &str| json!({ "type": ["array", "null"], "description": doc });
            at_least(json!({
                "seen_share": typed("number", "The share of the reference that was scanned, 0 to 1. Say this with the other numbers"),
                "within_mm": typed("number", "The tolerance, to either side"), "within_share": typed("number", "The share of the points that is within it"),
                "half_mm": typed("number", "Half of the points are this close or closer"), "most_mm": typed("number", "95 % are"), "worst_mm": typed("number", "The furthest. A single point that those around it do not confirm is noise and does not count. Nothing is cut off up to reach_mm"),
                "mean_mm": typed("number", "The mean with its sign: how much too large or small it is all over"),
                "outside_mm": typed("number", "The furthest outside"), "outside_at": at("Where that is on the scan"),
                "inside_mm": typed("number", "The furthest inside, as a negative number"), "inside_at": at("Where that is on the scan"),
                "places": json!({ "type": "array", "description": "The places beyond the tolerance, the furthest off first, 10 at most. Of a few points alone nothing is said", "items": {
                    "type": "object", "properties": {
                        "off_mm": typed("number", "How far off it is at most: plus outside, minus inside"), "at": { "type": "array", "items": { "type": "number" }, "description": "Where that is on the scan" },
                        "facing": { "type": "array", "items": { "type": "number" }, "description": "The way the surface looks there; view it from that side" },
                        "across_mm": typed("number", "From one end of the place to the other"), "area_mm2": { "type": "number" },
                    } } }),
                "places_count": typed("integer", "How many such places there are, also those that are not listed"),
                "points": typed("integer", "How many were compared"),
                "beyond_share": typed("number", "The share of the scan that has nothing of the reference within reach_mm or lies past its border. It is in none of the numbers"), "reach_mm": { "type": "number" },
                "how": typed("string", "How the reference was laid on the scan: shape, chosen from several ways, or points"),
                "note": json!({ "type": ["string", "null"], "description": "What to bear in mind with the numbers; tell the person" }),
            }))
        },
        run: Run::Slow(compared),
    },
    Command {
        id: "compare.report",
        label: "Save a report",
        doc: "Saves pages as PDF: the numbers of compare.result, how many points are how far off, the distances as colours from two sides, the places that are too far off, and the dimensions and shapes measured on the scan, if there are any. Without a path it goes into the folder exports beside the scans, under a new name.",
        mark: Mark::Files,
        takes: || {
            object(
                json!({
                    "within_mm": tolerance(),
                    "path": typed("string", "Full path on a drive of this computer, ending in pdf; the folder must exist"),
                    "overwrite": typed("boolean", "Replace the file if there is one"),
                }),
                &[],
            )
        },
        gives: || at_least(json!({ "file": { "type": "string" }, "bytes": { "type": "integer" } })),
        run: Run::Slow(report),
    },
    Command {
        id: "compare.close",
        label: "Stop comparing",
        doc: "Forgets the reference and shows the model again. Files stay, and so does the scan.",
        mark: Mark::Changes,
        takes: nothing,
        gives: || at_least(json!({ "closed": typed("boolean", "There was a comparison") })),
        run: Run::Quick(|s, _, _| {
            s.joining.cancel |= s.joining.comparison();
            Ok(json!({ "closed": s.joining.comparing.take().is_some() || s.joining.cancel }))
        }),
    },
    Command {
        id: "calibration.read",
        label: "Calibration",
        doc: "How a check or a calibration with the board goes, what it found, and which calibration is in use. `used` is null for the scanner's own, otherwise a number in `made`.",
        mark: Mark::Reads,
        takes: || object(json!({ "wait_s": number(0.0, LONGEST_WAIT, "Waits at most this long until nothing is going on any more; 0 unless given") }), &[]),
        gives: calibration_schema,
        run: Run::Slow(calibration),
    },
    Command {
        id: "calibration.check",
        label: "Check the calibration",
        doc: "Takes a few pictures of whatever is in view, 30 to 50 cm away and best with edges and patterns, and says how good the calibration is. Then calibration.read with wait_s gives the verdict, and calibration.use takes a correction if there is one.",
        mark: Mark::Lights,
        takes: nothing,
        gives: calibration_schema,
        run: Run::Slow(|env, _| calibrating(env, "check", "")),
    },
    Command {
        id: "calibration.guide",
        label: "Calibrate with the board",
        doc: "Leads the person round the scanner's calibration board, or the printed sheet with the same dots, and takes a picture by itself wherever the scanner is held right. calibration.read tells where to go next; the page /calibrate shows it in 3D.",
        mark: Mark::Lights,
        takes: || object(json!({ "with": choice(&["board", "sheet"], "board: the one that came with the scanner; sheet: printed from /calibrate/board.svg") }), &["with"]),
        gives: calibration_schema,
        run: Run::Slow(|env, p| calibrating(env, "board", if p["with"] == "sheet" { "printed" } else { "" })),
    },
    Command {
        id: "calibration.finish",
        label: "Finish with these",
        doc: "Works out the calibration from the pictures there are, before the guide has all of them.",
        mark: Mark::Changes,
        takes: nothing,
        gives: calibration_schema,
        run: Run::Slow(|env, _| calibrating(env, "finish", "")),
    },
    Command {
        id: "calibration.stop",
        label: "Stop calibrating",
        doc: "Ends a check or a calibration, and switches the lights off if they are on for it. Forgets what was found.",
        mark: Mark::Changes,
        takes: nothing,
        gives: calibration_schema,
        run: Run::Slow(|env, _| calibrating(env, "stop", "")),
    },
    Command {
        id: "calibration.use",
        label: "Use a calibration",
        doc: "Chooses the calibration that counts from the next start of the scanner: its own, the one just found, or one made earlier. It is kept on this computer; nothing in the scanner changes.",
        mark: Mark::Changes,
        takes: || object(json!({ "which": choice(&["factory", "new", "made"], "factory: the scanner's own"), "number": whole(0, 100_000, "With made: its place in the list, from 0") }), &["which"]),
        gives: calibration_schema,
        run: Run::Slow(|env, p| match (p["which"].as_str().unwrap_or_default(), p["number"].as_u64()) {
            ("made", Some(n)) => calibrating(env, "use", &n.to_string()),
            ("made", None) | (_, Some(_)) => no(Kind::Bad, "Say which saved calibration by its number", "number goes with which: made, and with nothing else"),
            (which, None) => calibrating(env, "use", which),
        }),
    },
    Command {
        id: "calibration.sheet",
        label: "Print the calibration sheet",
        doc: "Saves the A4 sheet with the dots of the calibration board, for when the board that came with the scanner is not at hand. Print it at 100 % and lay it flat. Without a path it goes into the folder exports beside the scans, under a new name. Then calibration.check with sheet.",
        mark: Mark::Files,
        takes: || {
            object(
                json!({
                    "path": typed("string", "Full path on a drive of this computer, ending in pdf; the folder must exist"),
                    "overwrite": typed("boolean", "Replace the file if there is one"),
                }),
                &[],
            )
        },
        gives: || at_least(json!({ "file": { "type": "string" } })),
        run: Run::Slow(|env, p| {
            let given = asked_file(p, "pdf")?;
            Ok(json!({ "file": store(env, given, "calibration sheet", &[("pdf", crate::sheet::pdf())], p["overwrite"] == true)?[0] }))
        }),
    },
    Command {
        id: "tags.sheet",
        label: "Print tags",
        doc: "Saves an A4 sheet of numbered tags to print and stick on or around the object, where shape alone does not hold the scan. Print it at 100 %. Without a path it goes into the folder exports beside the scans, under a new name.",
        mark: Mark::Files,
        takes: || {
            object(
                json!({
                    "size_mm": named("Size", number(8.0, 150.0, "Side of the black square, one of the sizes in markers.list; 20 unless given")),
                    "first": named("First number", whole(0, 586, "Number of the first tag, 0 unless given. No number may be used twice around an object")),
                    "format": choice(&["pdf", "svg"], "pdf unless given"),
                    "path": typed("string", "Full path on a drive of this computer, ending in the format; the folder must exist"),
                    "overwrite": typed("boolean", "Replace the file if there is one"),
                }),
                &[],
            )
        },
        gives: || at_least(json!({ "file": { "type": "string" }, "tags": numbers(2, "First and last number"), "size_mm": { "type": "number" }, "pitch_mm": typed("number", "From one tag to the next"), "columns": { "type": "integer" }, "rows": { "type": "integer" }, "kind": typed("string", "As markers.list calls it"), "ticked": typed("boolean", "Tags of this size are looked for; if not, use markers.tick") })),
        run: Run::Slow(tag_sheet),
    },
];

fn calibration_schema() -> Value {
    at_least(json!({
        "scanner": typed("boolean", "There is a calibration to work on"),
        "step": typed("string", "idle, look (taking pictures for a check), guide, work, or done"),
        "share": typed("number", "Of the step"),
        "problem": { "type": ["string", "null"], "description": "Why it ended without a result" },
        "found": { "type": ["object", "null"], "description": "Result of a check" },
        "guide": { "type": ["object", "null"], "description": "Where to hold the scanner next: hint is what to tell the person" },
        "outcome": { "type": ["object", "null"], "description": "Result of calibrating with the board" },
        "used": { "type": ["integer", "null"] },
        "made": { "type": "array" },
    }))
}

fn calibration(env: &Env, p: &Value) -> Answer {
    let deadline = Instant::now() + Duration::from_secs_f64(p["wait_s"].as_f64().unwrap_or(0.0));
    let mut s = env.shared.lock();
    loop {
        let now = s.desk.json();
        let left = deadline.saturating_duration_since(Instant::now());
        if s.quit || (env.off)() || left.is_zero() || now["step"] == "idle" || now["step"] == "done" {
            return Ok(now);
        }
        s = env.shared.wait(s, left.min(Duration::from_millis(500)));
    }
}

fn calibrating(env: &Env, what: &str, with: &str) -> Answer {
    if matches!(what, "check" | "board") {
        light(&env.shared.lock())?;
    }
    match calibrate::act(env.shared, what, with) {
        // The page ends its sentences with a full stop; refusals here do not.
        Some(Err(why)) => no(Kind::Conflict, why.trim_end_matches('.'), ""),
        _ => Ok(env.shared.lock().desk.json()),
    }
}

fn state_schema() -> Value {
    at_least(json!({
        "version": typed("string", "Of the program"),
        "sounds": typed("boolean", "Tones tell how the scan goes"),
        "process": typed("integer", "Number Windows knows the program by"),
        "phase": typed("string", "off, starting, on, stopping, or unknown when the lights may still be on"),
        "workspace": typed("string", "scanning, processing or inspection: what the window is for now; see window.workspace"),
        "scanner": typed("boolean", "There is something to scan with"),
        "watched": typed("boolean", "Someone watches, without which the lights cannot be on"),
        "ready": typed("boolean", "No work on a saved scan is left and the model shows all that was scanned and chosen"),
        "message": { "type": ["string", "null"], "description": "What was said last: news, or what went wrong" },
        "message_mark": { "type": ["string", "null"], "description": "Of the message: good, look when there is something to know about what was done, or bad when it was not done or something is wrong" },
        "seen": { "type": ["object", "null"], "description": "How many stickers and tags are in view, and how many of them the scan knows. Null when they are not looked for, as with no kind ticked in markers.list. While the scanner is lost, a tag that is half in view may count as stickers" },
        "outside": outside::told(),
        "scan": at_least(json!({
            "on": typed("boolean", "Frames are being joined"), "frames": typed("integer", "Joined so far"),
            "problem": { "type": ["string", "null"], "description": "Why the last frame was not joined" },
            "resting": typed("boolean", "The scanner lies still, so the scan waits by itself with less light, and goes on when the scanner is picked up"),
            "hint": { "type": ["object", "null"], "description": "What the person who scans should know now, also told with sounds and the light on the scanner: its name is lost, near, far or steep (a side is seen too flat to measure; degrees says how far from straight on), and say has the words for it" },
            "object": { "type": ["object", "null"], "description": "About where the object is, as the scan is shown: at_mm is the middle of what the scanner was pointed at, and reach_mm how far it goes from there. Null while that is not known" },
            "checking": typed("boolean", "Someone asked to see where another pass would help; see scan.check"),
            "thin": { "type": ["object", "null"], "description": "Where another pass would help, as scan.advice gives it. Null when nobody asked to see it, and while it is still being looked for" },
            "job": { "type": ["object", "null"], "description": "Work on the saved scan, and the share done" },
            "saved": { "type": ["object", "null"], "description": "Name and size on disk" },
            "make": { "type": ["object", "null"], "description": "What the window offers for the next mesh: the settings of the last one, or the usual ones. Null where none can be made" },
            "adding": { "type": ["object", "null"], "description": "The window asks how two scans fit. putting: about a place in the project, otherwise about adding a scan to the open one. Null when nothing is asked" },
            "mesh": { "type": ["object", "null"], "description": "The mesh last made: whether it is current and shown, and how far the scanned points are from it" },
            "edit": { "type": ["object", "null"], "description": "What is chosen on the mesh, and how many edits of it hold and were taken back; long: an edit that takes a while, and the share done. Null while there is no current mesh" },
            "inspect": { "type": ["object", "null"], "description": "The shapes fitted to the scan and the dimensions between them, as shape.list gives them; current: false when the scan has changed since, until shape.list measures them again. Null while there are none" },
            "compare": { "type": ["object", "null"], "description": "The reference the scan is compared with: whether that is of the scan as it is now, whether it is sure how it lies and if not why, the ways there are, and the result. Null while nothing is compared" },
        })),
    }))
}

fn state(s: &State) -> Value {
    let mut v = server::state_json(s);
    v["watched"] = json!(!s.unwatched());
    v["ready"] = json!(s.joining.ready());
    v
}

fn running(s: &State) -> Value {
    json!({ "phase": s.phase, "wanted": s.wanted })
}

fn name_of(j: &Joining) -> Option<&String> {
    j.saved.as_ref().map(|s| &s.0)
}

fn scan(j: &Joining) -> Value {
    json!({ "frames": j.frames, "saved": name_of(j) })
}

/// Whether the lights may go on now.
fn light(s: &State) -> Result<(), Refusal> {
    alone(s)?;
    if !s.scanner {
        return no(Kind::Conflict, "No scanner is connected", "");
    }
    if s.desk.looking() {
        return no(Kind::Conflict, "The scanner is taking pictures for its calibration. Stop that first", "calibration.stop ends that");
    }
    if s.desk.working() {
        return no(Kind::Conflict, "The calibration is being worked out. Try again when it is done", "calibration.read with wait_s tells when");
    }
    if s.unwatched() {
        return no(Kind::Conflict, "The lights are only on while someone watches. Open the live view first", "An agent connected with --mcp or --shell counts as watching, too");
    }
    Ok(())
}

/// Settings made while a scan is being opened would be lost to its own.
fn settled(s: &State) -> Result<(), Refusal> {
    if s.joining.opening { no(Kind::Conflict, "A scan is being opened and brings its own settings. Try again when it is open", WAIT) } else { Ok(()) }
}

/// What is done to the model would not show while another scan is drawn with it, and would
/// come too late for the one that is made of both.
fn alone(s: &State) -> Result<(), Refusal> {
    if s.joining.pairing() { no(Kind::Conflict, "Two scans are being fitted to each other. Finish or stop that first", "scan.cancel leaves this scan as it is") } else { Ok(()) }
}

/// Opens a workspace. The lights are on in the one for scanning only.
fn go_to(s: &mut State, place: Workspace) -> Result<(), Refusal> {
    if place != Workspace::Scanning {
        if s.joining.on {
            return no(Kind::Conflict, "Pause scanning first", "scan.pause");
        }
        if s.desk.looking() || s.desk.working() {
            return no(Kind::Conflict, "Finish or stop the calibration first", "calibration.stop");
        }
    }
    if place != Workspace::Processing {
        alone(s)?;
    }
    s.place = place;
    match place {
        Workspace::Scanning => s.joining.show_mesh = false,
        // Points or the mesh, whichever is shown.
        Workspace::Processing => s.wanted = false,
        // The result, which is the mesh as soon as there is one.
        Workspace::Inspection => (s.wanted, s.joining.show_mesh) = (false, true),
    }
    Ok(())
}

/// Whether the model can be made another way.
fn changeable(s: &State) -> Result<(), Refusal> {
    settled(s)?;
    alone(s)?;
    if s.joining.shown() {
        return no(Kind::Conflict, "This is the finished model of an EXStar project, which stays as it is. Open the frames of the project to work on them", "exstar.open");
    }
    Ok(())
}

/// An empty scan, without what was said about the size of the last one; see `Scan::room`.
fn begin(s: &mut State) {
    s.begin();
    s.message.take_if(|m| m.starts_with("This scan ") || m.starts_with("What is more than ") || m.starts_with(MESH_UNSAVED));
}

/// The open scan stays as it is as long as the disk does not take all of it.
fn on_disk(j: &Joining) -> Result<(), Refusal> {
    j.unwritten.clone().map_or(Ok(()), |why| Err(Refusal { kind: Kind::Conflict, why, hint: "It is written by itself within seconds once the disk takes it. discard_unsaved: true leaves the scan without it".into() }))
}

/// Whether the scan there is may be left. Returns its name.
fn leave(s: &State, p: &Value) -> Result<Option<String>, Refusal> {
    let j = &s.joining;
    if p["discard_unsaved"] != true {
        on_disk(j).map_err(|e| Refusal { why: format!("{}. New Scan leaves it without that", e.why), ..e })?;
    }
    if j.frames > 0 && j.saved.is_none() && p["discard_unsaved"] != true {
        return no(Kind::Conflict, "This scan could not be saved and would be lost. Save its model first", "model.export saves it; discard_unsaved: true leaves it all the same");
    }
    if only_here(j) && p["discard_unsaved"] != true {
        return no(Kind::Conflict, "The disk does not take the mesh of this scan, so it would be lost. Save its model first", "It is saved by itself within seconds once the disk takes it. model.export saves it elsewhere; discard_unsaved: true leaves it all the same");
    }
    Ok(name_of(j).cloned())
}

/// Work on a saved scan; joining rests meanwhile. `lights` when they may stay on.
fn queue(s: &mut State, task: Task, what: &str, lights: bool) -> Answer {
    let j = &mut s.joining;
    if j.busy() {
        return no(Kind::Conflict, BUSY, WAIT);
    }
    // It still writes to the folder of its scan.
    if j.editing.busy() {
        return no(Kind::Conflict, "The mesh is still being edited", "Try again in a moment");
    }
    let opening = task.opens();
    if !opening {
        on_disk(j)?;
    }
    // One scan of both comes in its place.
    if matches!(task, Task::Add(..)) && only_here(j) {
        return no(Kind::Conflict, format!("{MESH_UNSAVED} of this scan, so it would be lost. Save its model, or try again once the disk takes it"), "It is saved by itself within seconds then");
    }
    if !opening && j.saved.is_none() && !matches!(task, Task::Put(..) | Task::Settle(_)) {
        return no(Kind::Conflict, "There is no saved scan to work on. Scan something or open a saved scan", "");
    }
    // Someone is looking at where the scan lies now.
    if !opening && !matches!(task, Task::Add(..) | Task::Put(..)) {
        alone(s)?;
    }
    let j = &mut s.joining;
    (j.on, j.still, j.hint, j.problem, j.cancel) = (false, false, None, None, false);
    if opening {
        s.leave_look();
        let j = &mut s.joining;
        j.forget();
        j.opening = true;
        // Until it is open, and if it cannot be opened.
        s.fresh();
    }
    let j = &mut s.joining;
    (j.putting, j.matching) = (matches!(task, Task::Add(..) | Task::Put(..)), matches!(task, Task::Compare(_)));
    if j.putting {
        s.place = Workspace::Processing;
    } else if j.matching {
        s.place = Workspace::Inspection;
    }
    let j = &mut s.joining;
    // What refining did stays true.
    if !matches!(task, Task::Mesh(_) | Task::Export(..) | Task::Add(..) | Task::Put(..) | Task::Settle(_) | Task::Compare(_)) {
        j.report = None;
    }
    j.tasks.push_back(task);
    s.wanted &= lights;
    s.message = None;
    Ok(json!({ "queued": what }))
}

fn point<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let list: Vec<f64> = v.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
    list.try_into().ok()
}

fn points<const N: usize>(v: &Value) -> Vec<[f64; N]> {
    v.as_array().into_iter().flatten().filter_map(point).collect()
}

/// A box as `Block` reads it.
fn block(doc: &str) -> Value {
    let side = |doc: &str| list(json!({ "type": ["number", "null"] }), 3, 3, doc);
    let mut v = object(
        json!({
            "low_mm": side("Where it begins along its own x and y and upwards, as the scan is shown; null where it is open. Only the last one: keeps what is above that height"),
            "high_mm": side("Where it ends, the same way"),
            "turn_deg": number(-360.0, 360.0, "How far it is turned about the way up through the origin, from x towards y; 0 unless given"),
        }),
        &["low_mm", "high_mm"],
    );
    v["description"] = json!(doc);
    v
}

const NO_BOX: &str = "This is not a box. Each side has to begin before it ends, and one at least has to be closed";

fn boxed(env: &Env, p: &Value) -> Answer {
    let given = if p["box"].is_null() { None } else { Some(Block::from_json(&p["box"]).map_or_else(|| no(Kind::Bad, NO_BOX, ""), Ok)?) };
    let model = {
        let s = env.shared.lock();
        changeable(&s)?;
        s.joining.model.clone()
    };
    let Some(model) = model.filter(|m| !m.mesh().corners.is_empty()) else { return no(Kind::Conflict, EMPTY, EMPTY_HINT) };
    let points: Vec<(Vec3, u32)> = model.mesh().corners.par_iter().map(|c| (model.level.apply(position(c, model.spacing)), c[3] & 0xff)).collect();
    let Some(block) = given.or_else(|| Block::round(&points, model.spacing)) else { return no(Kind::Conflict, "There is too little of the scan for a box", "") };
    let outside = points.par_iter().filter(|p| block.hides(p.0)).count();
    Ok(json!({ "box": block.json(), "points": points.len(), "outside": outside, "version": model.version }))
}

fn cut(s: &mut State, _: &Path, p: &Value) -> Answer {
    settled(s)?;
    alone(s)?;
    if !p["box"].is_null() {
        if ["outline", "keep", "only_seen", "open", "picture", "view", "strokes"].iter().any(|k| !p[*k].is_null()) {
            return no(Kind::Bad, "This cut is a box and something else at once", "Give only one of outline, strokes and box");
        }
        if p["version"].as_u64().is_some_and(|v| !s.joining.stands(v)) {
            return no(Kind::Conflict, STALE, "It was put upright or is of another scan now; ask model.box for a new one");
        }
        changeable(s)?;
        let Some(block) = Block::from_json(&p["box"]) else { return no(Kind::Bad, NO_BOX, "") };
        s.joining.finish.cuts.push(Cut::Box(block.before(&s.joining.finish.placing.now())));
        return Ok(json!({ "cuts": s.joining.finish.cuts.len() }));
    }
    if let Some(strokes) = p["strokes"].as_array() {
        if ["outline", "keep", "only_seen", "open", "picture", "view"].iter().any(|k| !p[*k].is_null()) {
            return no(Kind::Bad, "This cut is an outline and strokes at once", "Give either outline or strokes; keep, only_seen, picture and view go with outline");
        }
        if p["version"].as_u64().is_some_and(|v| !s.joining.stands(v)) {
            return no(Kind::Conflict, STALE, "It was put upright or is of another scan now; paint it again");
        }
        changeable(s)?;
        // Cuts stay where they are on the scan when it is moved.
        let back = s.joining.finish.placing.now().inverse();
        let one = |v: &Value| Stroke::new(v["radius_mm"].as_f64()?, points(&v["line"]).into_iter().map(|p| back.apply(p)).collect());
        let all = strokes.iter().map(|v| v["line"].as_array().map_or(0, Vec::len)).sum::<usize>();
        let Some(strokes) = strokes.iter().map(one).collect::<Option<Vec<_>>>().filter(|s| !s.is_empty() && all <= Cut::MOST_STROKED) else {
            return no(Kind::Bad, "These strokes have too many points, or none", "1000 points together at most");
        };
        s.joining.finish.cuts.push(Cut::Strokes(strokes));
        return Ok(json!({ "cuts": s.joining.finish.cuts.len() }));
    }
    let outline = points(&p["outline"]);
    if outline.is_empty() {
        return no(Kind::Bad, "This does not say what to cut", "Give either outline, strokes or box");
    }
    let (view, outline, version) = match (p["picture"].as_u64(), point::<16>(&p["view"])) {
        (Some(number), None) => picture::outline(number, &outline).map(|(view, outline, version)| (view, outline, Some(version))).or_else(|e| no(Kind::Missing, STALE, e))?,
        (None, Some(view)) => (view, outline, p["version"].as_u64()),
        _ => return no(Kind::Bad, "This cut does not say from which side it was drawn", "Give either picture or view"),
    };
    if version.is_some_and(|v| !s.joining.stands(v)) {
        return no(Kind::Conflict, STALE, "It was put upright or is of another scan now; draw the cut on a new picture");
    }
    changeable(s)?;
    // Cuts stay where they are on the scan when it is moved.
    let view = placing::view_before(&view, &s.joining.finish.placing.now());
    let Some(cut) = Cut::new(&view, &outline.concat()) else { return no(Kind::Bad, "This is not an outline. Draw around what is to go", "") };
    if p["only_seen"] == true {
        if p["keep"] == true {
            return no(Kind::Bad, "What is to stay cannot be only what is seen", "Give either keep or only_seen");
        }
        let Some(model) = s.joining.model.clone() else { return no(Kind::Conflict, "There is no model to look at yet", "") };
        let model = &*model;
        let all = || model.parts.par_iter().flat_map_iter(move |part| part.corners.iter().map(move |c| model.base.apply(position(c, model.spacing))));
        // All as it was before the scan was moved, as the view.
        let open = point::<4>(&p["open"]).map(|open| placing::side_before(open, &s.joining.finish.placing.now()));
        let Some(cut) = cut.seen(all, model.spacing, open) else { return no(Kind::Bad, "There is nothing of the model in this outline", "") };
        s.joining.finish.cuts.push(cut);
        return Ok(json!({ "cuts": s.joining.finish.cuts.len() }));
    }
    let cut = if p["keep"] == true { cut.around() } else { Some(cut) };
    let Some(cut) = cut else { return no(Kind::Bad, "This outline has too many corners. Draw it with fewer", "") };
    s.joining.finish.cuts.push(cut);
    Ok(json!({ "cuts": s.joining.finish.cuts.len() }))
}

fn wait(env: &Env, p: &Value) -> Answer {
    let what = p["for"].as_str().unwrap_or_default();
    let wanted = p["frames"].as_u64().unwrap_or(0) as usize;
    if (what == "frames") != (wanted > 0) {
        return no(Kind::Bad, "This does not say how many frames to wait for", "frames goes with for: frames, and only with that");
    }
    let begun = Instant::now();
    let deadline = begun + Duration::from_secs_f64(p["timeout_s"].as_f64().unwrap_or(50.0));
    let mut s = env.shared.lock();
    if what == "ready" && s.joining.on {
        return no(Kind::Conflict, "The model is not finished while scanning goes on. Pause first", "scan.pause");
    }
    let first = s.joining.start;
    let mut was_on = s.joining.on;
    let (mut lost, mut still): (Option<Instant>, Option<Instant>) = (None, None);
    let (done, why) = loop {
        let j = &s.joining;
        lost = if j.on && j.problem.is_some() { lost.or_else(|| Some(Instant::now())) } else { None };
        still = if j.resting() { still.or_else(|| Some(Instant::now())) } else { None };
        let over = match what {
            "ready" if j.ready() => Some((true, "ready".to_string())),
            "lights_on" if s.phase == "on" => Some((true, "the lights are on".into())),
            "lights_on" if !s.wanted => Some((false, "the scanner is not meant to run; scanner.start switches it on".into())),
            // For another light they go off and on again.
            "lights_off" if s.phase == "off" && !s.wanted => Some((true, "the lights are off".into())),
            "frames" if j.frames >= wanted => Some((true, format!("{} frames are joined", j.frames))),
            "frames" if j.start != first => Some((false, "another scan was begun".into())),
            "frames" if was_on && !j.on => Some((false, "scanning stopped".into())),
            "frames" if lost.is_some_and(|t| t.elapsed() > LOST) => Some((false, format!("the scanner does not find its place: {}", j.problem.as_deref().unwrap_or_default()))),
            "frames" if still.is_some_and(|t| t.elapsed() > LOST) => Some((false, "the scanner lies still, so scanning waits until someone picks it up".into())),
            _ => None,
        };
        if let Some(over) = over {
            break over;
        }
        if s.quit || (env.off)() {
            break (false, if s.quit { "the program ends" } else { "this was stopped" }.into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break (false, if what == "frames" && !s.joining.on { "the time is up, and scanning is not on" } else { "the time is up" }.into());
        }
        was_on |= j.on;
        s = env.shared.wait(s, left.min(Duration::from_millis(500)));
    };
    Ok(json!({ "done": done, "why": why, "waited_s": (begun.elapsed().as_secs_f64() * 10.0).round() / 10.0, "state": state(&s) }))
}

/// Whether there is something in which to look for places that need another pass.
fn checkable(s: &State) -> Result<(), Refusal> {
    alone(s)?;
    if s.joining.on && !s.joining.still {
        return no(Kind::Conflict, "Pause the scan first, then look for gaps", "scan.pause first");
    }
    if s.joining.frames == 0 {
        return no(Kind::Conflict, "Nothing was scanned yet", "scan.start, or scan.open for a saved scan");
    }
    Ok(())
}

fn advice(env: &Env, _: &Value) -> Answer {
    advice_within(env, Duration::from_secs(10))
}

fn advice_within(env: &Env, most: Duration) -> Answer {
    let deadline = Instant::now() + most;
    let mut s = env.shared.lock();
    loop {
        checkable(&s)?;
        let j = &mut s.joining;
        // Not that of the model before.
        if let Some(thin) = j.thin.as_ref().filter(|t| j.model.as_ref().is_some_and(|m| m.version == t.version)) {
            let told = thin.json();
            j.advising = false;
            return Ok(told);
        }
        if !j.advising {
            drop(s);
            env.shared.update(|s| s.joining.advising = true);
            s = env.shared.lock();
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || s.quit {
            return no(Kind::Conflict, "It is still being looked for. Try again in a moment", "state.wait for ready first");
        }
        s = env.shared.wait(s, left.min(Duration::from_millis(500)));
    }
}

const NOT_COMPARED: &str = "The scan is not being compared with anything";
const NOT_COMPARED_HINT: &str = "compare.open begins that";

fn tolerance() -> Value {
    number(0.01, 10.0, "How far off is still right, to either side; 0.2 unless given. The scanner itself is not better than about 0.1")
}

/// The comparison must be of the scan as it is now.
fn current(s: &State) -> Result<&Comparing, Refusal> {
    let Some(c) = &s.joining.comparing else { return no(Kind::Conflict, NOT_COMPARED, NOT_COMPARED_HINT) };
    if !c.current(&s.joining) {
        return no(Kind::Conflict, "The scan has changed since it was compared. Compare it again", "compare.open");
    }
    Ok(c)
}

/// The comparison, if it is sure how the reference lies, with the tolerance asked for. That
/// one counts from then on for the colours, too.
fn settled_comparison(env: &Env, p: &Value) -> Result<(Comparing, Option<String>), Refusal> {
    let (now, name) = {
        let s = env.shared.lock();
        if s.joining.busy() {
            return no(Kind::Conflict, BUSY, WAIT);
        }
        (current(&s)?.clone(), name_of(&s.joining).cloned())
    };
    if !now.sure() {
        return no(Kind::Conflict, format!("There are no numbers as it is not sure how the reference lies. {}", now.why.as_deref().unwrap_or_default()), "compare.place with a way or points");
    }
    let Some(within) = p["within_mm"].as_f64().filter(|w| *w != now.within) else { return Ok((now, name)) };
    let new = now.with(within);
    env.shared.update(|s| {
        if let Some(c) = s.joining.comparing.as_mut().filter(|c| c.same(&now)) {
            *c = c.taking(&new);
        }
    });
    Ok((new, name))
}

fn compared(env: &Env, p: &Value) -> Answer {
    let c = settled_comparison(env, p)?.0.json(true);
    let mut told = c["result"].clone();
    (told["how"], told["note"]) = (c["how"].clone(), c["note"].clone());
    Ok(told)
}

fn report(env: &Env, p: &Value) -> Answer {
    let given = asked_file(p, "pdf")?;
    let (c, name) = settled_comparison(env, p)?;
    let name = name.unwrap_or_else(|| "scan".into());
    let page = c.pages(&name, &inspecting::tables(env)?).unwrap_or_else(|| Err(NOT_COMPARED.into())).or_else(|e| no(Kind::Conflict, e, ""))?;
    let (bytes, files) = (page.len(), [("pdf", page)]);
    Ok(json!({ "file": store(env, given, &format!("{name} compared"), &files, p["overwrite"] == true)?[0], "bytes": bytes }))
}

/// The model for a file of this kind, or the one that is shown; the name of its scan, and
/// whether it is up to date.
fn the_model(env: &Env, file: Option<&str>) -> Result<(std::sync::Arc<Model>, Option<String>, bool), Refusal> {
    let mesh = || env.shared.lock().joining.the_mesh().cloned();
    let model = match file {
        Some(kind) => env.shared.filed(kind),
        None => mesh().or_else(|| env.shared.model()),
    };
    let s = env.shared.lock();
    let j = &s.joining;
    match model.filter(|_| j.model.is_some()) {
        Some(m) if j.made.as_ref().is_some_and(|made| std::sync::Arc::ptr_eq(&made.model, &m)) => Ok((m, name_of(j).cloned(), !j.busy() && j.mesh_current())),
        // While scanning, a newer one can be there by now.
        Some(m) => Ok((m.clone(), name_of(j).cloned(), j.ready() && j.model.as_ref().is_some_and(|now| now.version == m.version))),
        None if j.busy() || j.frames > 0 => no(Kind::Conflict, BUILDS, WAIT),
        None => no(Kind::Conflict, "There is no model yet. Scan something or open a saved scan", ""),
    }
}

/// Waits for the model to catch up with what was chosen last, unless it keeps growing.
fn catch_up(env: &Env) -> Result<(), Refusal> {
    let begun = Instant::now();
    let mut s = env.shared.lock();
    loop {
        called_off(env)?;
        if s.joining.busy() {
            return no(Kind::Conflict, BUSY, WAIT);
        }
        if s.joining.on || s.joining.ready() {
            return Ok(());
        }
        if begun.elapsed() > BUILDING || s.quit {
            return no(Kind::Conflict, BUILDS, WAIT);
        }
        s = env.shared.wait(s, Duration::from_millis(500));
    }
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn check_model(env: &Env, _: &Value) -> Answer {
    let (m, _, ready) = the_model(env, None)?;
    let corners = &m.mesh().corners;
    if corners.is_empty() {
        return no(Kind::Conflict, EMPTY, EMPTY_HINT);
    }
    // A mesh does not know how often its places were seen; the points it was made of do.
    // EXStar does not keep this with its models.
    let scanned = if m.frames > 0 { Some(m.clone()) } else { env.shared.lock().joining.model.clone().filter(|m| m.frames > 0) };
    let box_in = |level: &Pose| {
        corners
            .par_iter()
            .map(|c| level.apply(position(c, m.spacing)))
            .fold(|| ([f64::MAX; 3], [f64::MIN; 3]), |(low, high), p| (std::array::from_fn(|k| f64::min(low[k], p[k])), std::array::from_fn(|k| f64::max(high[k], p[k]))))
            .reduce(|| ([f64::MAX; 3], [f64::MIN; 3]), |a, b| (std::array::from_fn(|k| f64::min(a.0[k], b.0[k])), std::array::from_fn(|k| f64::max(a.1[k], b.1[k]))))
    };
    let (low, high): (Vec3, Vec3) = box_in(&m.level);
    // The table is at height 0 only as the program levelled it.
    let table = env.shared.lock().joining.table;
    let over = table.then(|| if m.base == m.level { (low, high) } else { box_in(&m.base) }).map(|(low, high)| [round(low[2]), round(high[2])]);
    let mut seen: Vec<u32> = scanned.iter().flat_map(|m| &m.mesh().corners).map(|c| c[3] & 0xff).collect();
    let seen = (!seen.is_empty()).then(|| {
        let little = seen.iter().filter(|&&v| v < 3 * 4).count() as f64 / seen.len() as f64;
        let half = seen.len() / 2;
        json!({ "middle": f64::from(*seen.select_nth_unstable(half).1) / 4.0, "little_share": round(little) })
    });
    let place = |i: u32| position(&corners[i as usize], m.spacing);
    let mut around: Vec<f64> = finish::rims(&finish::open_edges(m.mesh()))
        .par_iter()
        .map(|rim| (0..rim.len()).map(|i| finish::length(finish::minus(place(rim[i]), place(rim[(i + 1) % rim.len()])))).sum())
        .collect();
    around.sort_unstable_by(|a, b| b.total_cmp(a));
    let longest: Vec<f64> = around.iter().take(5).map(|v| v.round()).collect();
    let (surface, volume) = section::surface_and_volume(&m.mesh().positions(m.spacing), &m.mesh().triangles, around.is_empty());
    Ok(json!({
        "version": m.version, "ready": ready, "points": corners.len(), "triangles": m.mesh().triangles.len(), "spacing_mm": m.spacing,
        "low_mm": low.map(round), "size_mm": std::array::from_fn::<f64, 3, _>(|k| round(high[k] - low[k])), "over_table_mm": over,
        "seen": seen,
        "open_edges": { "count": around.len(), "longest_mm": longest },
        "surface_mm2": round(surface), "volume_mm3": volume.map(round),
    }))
}

fn measure(env: &Env, p: &Value) -> Answer {
    let (m, _, ready) = the_model(env, None)?;
    let asked: Vec<Vec3> = match (p["points"].is_null(), p["picture"].as_u64(), points::<2>(&p["pixels"])) {
        (false, None, pixels) if pixels.is_empty() => points(&p["points"]),
        (true, Some(number), pixels) if !pixels.is_empty() => {
            let found: Result<Vec<_>, String> = pixels.into_iter().map(|at| picture::point(number, at)).collect();
            let found = found.or_else(|e| no(Kind::Missing, "There is nothing to measure at this place", e))?;
            if found.iter().any(|f| !env.shared.lock().joining.stands(f.1)) {
                return no(Kind::Conflict, STALE, "It was put upright or is of another scan now; take a new picture");
            }
            found.into_iter().map(|f| f.0).collect()
        }
        _ => return no(Kind::Bad, "Choose two points on the model", "Give either points, or picture and pixels"),
    };
    let square = |a: Vec3, b: Vec3| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>();
    let mut nearest = Vec::new();
    for &at in &asked {
        let found = m.mesh().corners.par_iter().map(|c| m.level.apply(position(c, m.spacing))).map(|q| (square(q, at), q)).min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((away, q)) = found else { return no(Kind::Conflict, EMPTY, EMPTY_HINT) };
        nearest.push((away.sqrt(), q));
    }
    let [(first_moved, a), (second_moved, b)] = nearest[..] else { return no(Kind::Bad, "Choose two points on the model", "") };
    Ok(json!({
        "distance_mm": round(square(a, b).sqrt()), "along_mm": std::array::from_fn::<f64, 3, _>(|k| round(b[k] - a[k])),
        "points": [a.map(round), b.map(round)], "moved_mm": [round(first_moved), round(second_moved)], "ready": ready,
    }))
}

/// The cut that is asked for: its axis, where it is and its lines; then the name of the scan,
/// whether the model is up to date, and its version.
#[allow(clippy::type_complexity)]
fn lines_at(env: &Env, p: &Value) -> Result<(usize, f64, Vec<section::Line>, Option<String>, bool, u64), Refusal> {
    let (Some(axis), Some(at)) = (AXES.iter().position(|a| p["axis"] == *a), p["at_mm"].as_f64()) else { return no(Kind::Bad, "This does not say where to cut", "") };
    // What is shown, or the mesh of it while that is only points.
    let (mut m, mut name, mut ready) = the_model(env, None)?;
    if m.mesh().triangles.is_empty() {
        (m, name, ready) = the_model(env, Some("stl"))?;
    }
    if m.mesh().triangles.is_empty() {
        return no(Kind::Conflict, "A cross-section needs a surface, and this model is only points. Make a mesh first", "model.mesh, then state.wait for ready");
    }
    if p["version"].as_u64().is_some_and(|v| v != m.version) {
        return no(Kind::Conflict, "The model has changed since this was cut. Look at the cut again, then save it", "model.section");
    }
    let corners: Vec<Vec3> = m.mesh().corners.par_iter().map(|c| m.level.apply(position(c, m.spacing))).collect();
    Ok((axis, at, section::cut(&corners, &m.mesh().triangles, axis, at), name, ready, m.version))
}

fn cut_through(env: &Env, p: &Value) -> Answer {
    let (axis, at, lines, _, ready, version) = lines_at(env, p)?;
    let mut answer = json!({
        "lines": lines.len(), "open_lines": lines.iter().filter(|l| !l.closed).count(), "length_mm": round(lines.iter().map(section::Line::length).sum()),
        "size_mm": section::bounds(&lines).map(|[low, high]| [round(high[0] - low[0]), round(high[1] - low[1])]),
        "area_mm2": section::area(&lines).map(round), "version": version, "ready": ready,
    });
    if p["outline"] == true {
        let around = |l: &section::Line| -> Vec<Vec3> { l.points.iter().chain(l.points.first().filter(|_| l.closed)).map(|q| section::in_space(*q, axis, at).map(round)).collect() };
        answer["outline"] = json!(lines.iter().map(around).collect::<Vec<_>>());
    }
    Ok(answer)
}

fn save_section(env: &Env, p: &Value) -> Answer {
    let given = asked_file(p, "dxf")?;
    let (axis, at, lines, name, ready, _) = lines_at(env, p)?;
    if lines.is_empty() {
        return no(Kind::Conflict, "The plane does not touch the model here", "model.check tells how far the model reaches");
    }
    let name = format!("{} {} {}", name.as_deref().unwrap_or("scan"), AXES[axis], round(at));
    let files = store(env, given, &name, &[("dxf", section::dxf(&lines))], p["overwrite"] == true)?;
    Ok(json!({ "file": files[0], "lines": lines.len(), "open_lines": lines.iter().filter(|l| !l.closed).count(), "ready": ready }))
}

/// Yaw and pitch in degrees, from the side that was asked for.
fn asked_side(p: &Value) -> Result<[f64; 2], Refusal> {
    let turned = p["yaw"].is_number() || p["pitch"].is_number();
    if turned && p["from"].is_string() {
        return no(Kind::Bad, "This does not say from which side to look", "Give either from, or yaw and pitch");
    }
    let side = p["from"].as_str().unwrap_or("corner");
    Ok(if turned { ["yaw", "pitch"].map(|k| p[k].as_f64().unwrap_or(0.0)) } else { SIDES.iter().find(|s| s.0 == side).map_or([0.0; 2], |s| s.1) })
}

fn turn_view(s: &mut State, _: &Path, p: &Value) -> Answer {
    let [yaw, pitch] = asked_side(p)?;
    if p["width_mm"].is_number() && !p["centre"].is_array() {
        return no(Kind::Bad, "This does not say what to look at", "width_mm needs centre");
    }
    if s.joining.on {
        return no(Kind::Conflict, "The view follows the scan now. Pause it first", "scan.pause");
    }
    if s.drawn().is_none_or(|m| m.corners == 0) {
        return no(Kind::Conflict, "There is no model to look at yet", "scan.open, or scan something first");
    }
    let count = s.view["count"].as_u64().unwrap_or(0) + 1;
    s.view = json!({ "count": count, "yaw": yaw, "pitch": pitch, "centre": p["centre"], "width_mm": p["width_mm"] });
    Ok(json!({ "watched": !s.unwatched() }))
}

fn draw(env: &Env, p: &Value) -> Answer {
    let compared = if p["show"] == "distance" { Some(current(&env.shared.lock())?.clone()) } else { None };
    let (m, _, ready) = match &compared {
        Some(c) => (c.model().clone(), None, true),
        None => the_model(env, None)?,
    };
    let [yaw, pitch] = asked_side(p)?;
    let size = point::<2>(&p["size"]).map_or([900, 700], |s| s.map(|v| v as usize));
    let show = match p["show"].as_str() {
        Some("color") => Show::Color,
        Some("seen") => Show::Seen,
        Some("distance") => Show::Scale,
        _ => Show::Shape,
    };
    let drawn = picture::model(&m, Camera::new(yaw, pitch, size), point(&p["centre"]), p["width_mm"].as_f64(), show).or_else(|e| no(Kind::Conflict, "This picture could not be made", e))?;
    let mut told = json!({
        "picture": drawn.number, "mm_per_pixel": drawn.mm_per_pixel, "centre": drawn.camera.centre.map(round), "width_mm": round(drawn.camera.width_mm), "size": size,
        "version": m.version, "ready": ready, "images": [{ "mime": "image/png", "data": picture::base64(&drawn.png) }],
    });
    if let Some(c) = compared {
        let now = c.json(true);
        told["look"] = now["look"].clone();
        if now["look"] == "distance" {
            // Grey up to the tolerance, and the strongest colours from here on.
            told["within_mm"] = json!(c.within);
            told["scale_mm"] = json!(round(c.within * compare::STRONGEST));
        }
    }
    Ok(told)
}

fn look(env: &Env, p: &Value) -> Answer {
    let camera = VIEWS.iter().position(|v| p["camera"] == *v).unwrap_or(0);
    let (frame, size, data, live) = {
        let s = env.shared.lock();
        let v = &s.views[camera];
        (v.frame, [v.width, v.height], v.data.clone(), s.phase == "on" && v.fps() > 0.0)
    };
    if data.is_empty() {
        return no(Kind::Conflict, "This camera has not sent a picture yet. Start the scanner first", "scanner.start");
    }
    let mut answer = json!({ "camera": VIEWS[camera], "frame": frame, "live": live, "size": size });
    let rgb = match VIEWS[camera] {
        "color" => {
            let mut rgb = data.to_vec();
            crate::capture::balance(&mut rgb);
            rgb
        }
        "depth" => {
            let z: Vec<u16> = data.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            let (rgb, distances, known) = picture::depth(&z);
            answer["known_share"] = json!(round(known));
            if let Some([near, middle, far]) = distances {
                answer["near_mm"] = json!(near);
                answer["middle_mm"] = json!(middle);
                answer["far_mm"] = json!(far);
            }
            rgb
        }
        _ => {
            let (rgb, over) = picture::infrared(&data);
            answer["overexposed_share"] = json!(round(over));
            rgb
        }
    };
    let png = picture::png(size, png::ColorType::Rgb, &rgb).or_else(|e| no(Kind::Conflict, "This picture could not be made", e))?;
    answer["images"] = json!([{ "mime": "image/png", "data": picture::base64(&png) }]);
    Ok(answer)
}

/// Windows keeps these names for devices, whatever follows the first dot.
pub fn device(name: &str) -> bool {
    let name = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |port: &str| name.strip_prefix(port).is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']));
    matches!(name.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
}

/// Whether it is a full path on a drive of this computer.
fn on_drive(file: &Path) -> Result<(), Refusal> {
    let local = match file.components().next() {
        Some(Component::Prefix(prefix)) => matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
        _ => cfg!(not(windows)),
    };
    if file.is_absolute() && local { Ok(()) } else { no(Kind::Bad, "Choose a folder on a drive of this computer", "path must be a full path") }
}

/// Whether a project of EXStar can be saved to this folder.
fn new_project(folder: &Path) -> Result<(), Refusal> {
    on_drive(folder)?;
    let name = folder.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if name.is_empty() || name.contains(':') || device(name) {
        return no(Kind::Bad, "This folder name cannot be used. Choose another", "");
    }
    if !folder.parent().is_some_and(Path::is_dir) {
        return no(Kind::Missing, "The folder it is to go into does not exist", "");
    }
    exstar::free(folder).or_else(|e| no(Kind::Conflict, e, folder.display().to_string()))
}

/// A file may go anywhere on this computer's drives, but only as a model: nothing with
/// another ending can be made or replaced.
pub fn target(path: &str, format: &str) -> Result<PathBuf, Refusal> {
    let file = PathBuf::from(path);
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    on_drive(&file)?;
    if name.contains(':') || device(name) {
        return no(Kind::Bad, "This file name cannot be used. Choose another", "");
    }
    if !file.extension().is_some_and(|e| e.eq_ignore_ascii_case(format)) {
        return no(Kind::Bad, format!("The file name must end in .{format}"), "");
    }
    if !file.parent().is_some_and(Path::is_dir) {
        return no(Kind::Missing, "This folder does not exist", "");
    }
    if file.is_dir() {
        return no(Kind::Bad, "This is a folder. Give a file name, too", "");
    }
    Ok(file)
}

const TAKEN: &str = "There is a file with this name already";
const TAKEN_HINT: &str = "overwrite: true replaces it";
const BUSY: &str = "The program is still working on this scan. Try again when it is done";
const BUILDS: &str = "The model is still being built. Try again in a moment";
const STALE: &str = "The model has changed since. Look at it again and choose anew";
const EMPTY: &str = "Nothing is left of the model. Undo a cut or show the table again";
const EMPTY_HINT: &str = "model.uncut, or model.table with hide: false";
const ASKED: &str = "The program was asked in a way it does not understand";

/// The file asked for with `path`, if it may be written.
fn asked_file(p: &Value, format: &str) -> Result<Option<PathBuf>, Refusal> {
    let given = p["path"].as_str().map(|path| target(path, format)).transpose()?;
    if given.as_ref().is_some_and(|f| f.exists()) && p["overwrite"] != true {
        return no(Kind::Conflict, TAKEN, TAKEN_HINT);
    }
    Ok(given)
}

/// A new file with about this name in the folder exports; its ending is the first of these,
/// and there are none yet with the others.
fn fresh(env: &Env, name: &str, endings: &[&str]) -> Result<PathBuf, Refusal> {
    let folder = env.scans.parent().unwrap_or(env.scans).join("exports");
    if let Err(e) = std::fs::create_dir_all(&folder) {
        return no(Kind::Conflict, format!("The file could not be saved: {e}"), folder.display().to_string());
    }
    let mut named = (1..1000).map(|n| folder.join(if n == 1 { format!("{name}.{}", endings[0]) } else { format!("{name} ({n}).{}", endings[0]) }));
    let free = named.find(|f| !f.exists() && endings[1..].iter().all(|e| !export::beside(f, e).exists()));
    free.ok_or(Refusal { kind: Kind::Conflict, why: "There are too many files with this name. Choose another".into(), hint: String::new() })
}

/// Writes a file: the one given, or a new one with about this name in the folder exports, and
/// those that belong to it beside it.
fn store(env: &Env, given: Option<PathBuf>, name: &str, files: &[(&'static str, Vec<u8>)], overwrite: bool) -> Result<Vec<PathBuf>, Refusal> {
    // One at a time, so that no two take the same name.
    static SAVING: Mutex<()> = Mutex::new(());
    let _one = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
    let file = match given {
        Some(file) => file,
        None => fresh(env, name, &files.iter().map(|f| f.0).collect::<Vec<_>>())?,
    };
    called_off(env)?;
    // What was there stays whole until the new files are.
    let all: Vec<(PathBuf, &[u8])> = files.iter().map(|(kind, data)| (export::beside(&file, kind), data.as_slice())).collect();
    match export::put(&all, overwrite) {
        Ok(()) => Ok(all.into_iter().map(|f| f.0).collect()),
        Err((_, None)) => no(Kind::Conflict, TAKEN, TAKEN_HINT),
        Err((file, Some(e))) => no(Kind::Conflict, format!("The file could not be saved: {e}"), file.display().to_string()),
    }
}

fn tag_sheet(env: &Env, p: &Value) -> Answer {
    let format = p["format"].as_str().unwrap_or("pdf");
    let given = asked_file(p, format)?;
    let size = p["size_mm"].as_f64().unwrap_or(20.0);
    let kind = markers::tags_of(size).or_else(|e| no(Kind::Bad, e, ""))?;
    let sheet = Sheet::new(size, p["first"].as_u64().unwrap_or(0) as usize).or_else(|e| no(Kind::Bad, e, ""))?;
    let data = if format == "svg" { sheet.svg().into_bytes() } else { sheet.pdf() };
    let mut told = sheet.told();
    let name = format!("tags {} mm from {}", sheet.size, sheet.first);
    told["file"] = json!(store(env, given, &name, &[(if format == "svg" { "svg" } else { "pdf" }, data)], p["overwrite"] == true)?[0]);
    told["kind"] = json!(kind.id);
    told["ticked"] = json!(env.shared.lock().joining.markers.has(&kind.id));
    Ok(told)
}

fn match_scans(env: &Env, p: &Value) -> Answer {
    let [first, other] = ["name", "other"].map(|k| p[k].as_str().unwrap_or_default());
    let mut folders = Vec::new();
    for name in [first, other] {
        let Some(folder) = frames::find(env.scans, name) else { return no(Kind::Missing, NO_SCAN, NO_SCAN_HINT) };
        resting(env, name)?;
        folders.push(folder);
    }
    if folders[0] == folders[1] {
        return no(Kind::Bad, "Choose two different scans", "");
    }
    same::run(&folders[0], &folders[1]).or_else(|e| no(Kind::Conflict, e, "Only the sizes ticked in each scan count: scan.open, then markers.tick"))
}

fn fit_scans(env: &Env, p: &Value) -> Answer {
    let [first, other] = two(env.scans, p)?;
    for k in ["name", "other"] {
        resting(env, p[k].as_str().unwrap_or_default())?;
    }
    both::fit(&first, &other, &mut |_, _| !(env.off)()).or_else(|e| no(Kind::Conflict, e, ""))
}

/// The folders of the two scans asked for.
fn two(scans: &Path, p: &Value) -> Result<[PathBuf; 2], Refusal> {
    let [first, other] = ["name", "other"].map(|k| frames::find(scans, p[k].as_str().unwrap_or_default()));
    let Some((first, other)) = first.zip(other) else { return no(Kind::Missing, NO_SCAN, NO_SCAN_HINT) };
    if first == other {
        return no(Kind::Bad, "Choose two different scans", "");
    }
    Ok([first, other])
}

/// How a person adds another scan to the one that is open, step by step, as the window asks
/// for it. Agents have scan.fit and scan.join for that.
pub fn add(env: &Env, path: &str, query: &str, body: &[u8]) -> Result<(), Refusal> {
    const NONE: &str = "No other scan is being added now";
    let mut done = Ok(());
    // One scan of both may come in the place of this one.
    _ = keep_mesh(env.shared, env.scans);
    if path == "/add" {
        let (start, name, frames) = { let s = env.shared.lock(); (s.joining.start, name_of(&s.joining).cloned(), s.joining.frames) };
        let Some(name) = name else {
            return no(Kind::Conflict, if frames > 0 { "This scan could not be saved, so no other one can be added to it" } else { "Open a saved scan first" }, "");
        };
        // Not while everyone waits, as the disk may be asleep.
        let [first, other] = two(env.scans, &json!({ "name": name, "other": query }))?;
        env.shared.update(|s| {
            if s.joining.comparing.as_ref().is_some_and(|c| !c.sure() && c.current(&s.joining)) || s.joining.comparison() {
                done = no(Kind::Conflict, "The scan is being compared with a model, which is not done yet. Finish or close that first", "compare.close");
                return;
            }
            done = if s.joining.start == start { queue(s, Task::Add(first, other, None), "adding", false).map(|_| ()) } else { no(Kind::Conflict, "Another scan has been opened meanwhile", "") };
            if done.is_ok() {
                s.joining.adding = None;
            }
        });
        return done;
    }
    env.shared.update(|s| done = (|| {
        if path == "/add/stop" {
            s.joining.adding = None;
            s.joining.cancel |= s.joining.putting && s.joining.busy();
            return Ok(());
        }
        let Some(adding) = &mut s.joining.adding else { return no(Kind::Conflict, NONE, "") };
        let place = match path {
            "/add/look" => return if adding.show(query) { Ok(()) } else { no(Kind::Bad, "There is no such way", "") },
            "/add/way" => {
                let Some(way) = query.parse().ok().and_then(|i: usize| adding.ways.get(i)) else { return no(Kind::Bad, "There is no such way", "") };
                Place::At(way.0)
            }
            "/add/points" => {
                let sent: Value = serde_json::from_slice(body).unwrap_or_default();
                let points = points::<6>(&sent["points"]);
                if points.len() < 3 {
                    return no(Kind::Bad, "Three places on both are needed", "");
                }
                Place::Points(points.into_iter().map(|[a, b, c, x, y, z]| ([a, b, c], [x, y, z])).collect())
            }
            _ => return no(Kind::Missing, "This is not known here", ""),
        };
        let (first, second, told) = (adding.first.clone(), adding.second.clone(), Some((place, adding.levels)));
        let task = if adding.putting { Task::Put(vec![first], second, told) } else { Task::Add(first, second, told) };
        queue(s, task, "adding", false).map(|_| ())
    })());
    done
}

/// How one scan lies on the other, as far as it was said.
fn told(p: &Value) -> Result<Place, Refusal> {
    Ok(match (point::<16>(&p["place"]), points::<6>(&p["points"])) {
        (None, list) if list.is_empty() => Place::Found,
        (None, list) => Place::Points(list.into_iter().map(|[a, b, c, x, y, z]| ([a, b, c], [x, y, z])).collect()),
        (Some(m), list) if list.is_empty() => Place::At(placed(&m)?),
        _ => return no(Kind::Bad, "Give either a place or points", ""),
    })
}

/// A place from 16 numbers, column by column.
fn placed(m: &[f64; 16]) -> Result<Pose, Refusal> {
    let pose = Pose { r: std::array::from_fn(|i| std::array::from_fn(|j| m[j * 4 + i])), t: [m[12], m[13], m[14]] };
    // Nothing but a turn, which a mirrored or stretched one is not.
    let turn = pose.cleaned();
    let turns = (0..3).all(|i| (0..3).all(|j| (pose.r[i][j] - turn.r[i][j]).abs() < 0.01));
    if turns { Ok(turn) } else { no(Kind::Bad, "This is no place of a scan", "scan.fit gives some") }
}

/// What is on disk of a scan is whole only while nobody works on it.
fn resting(env: &Env, name: &str) -> Result<(), Refusal> {
    let s = env.shared.lock();
    if name_of(&s.joining).is_some_and(|n| n == name) && (s.joining.on || s.joining.busy()) {
        return no(Kind::Conflict, "This scan is being worked on. Pause first, or wait until it is done", "");
    }
    Ok(())
}

fn export(env: &Env, p: &Value) -> Answer {
    let format = p["format"].as_str().unwrap_or_default();
    if !KINDS.contains(&format) {
        return no(Kind::Bad, "This kind of file is not known", "");
    }
    let photos = p["photos"].as_bool();
    if photos == Some(true) && !matches!(format, "glb" | "obj") {
        return no(Kind::Bad, "Only GLB and OBJ can take the photos", "format as glb");
    }
    let given = asked_file(p, format)?;
    catch_up(env)?;
    let (m, name, ready) = the_model(env, Some(format))?;
    if m.mesh().corners.is_empty() {
        return no(Kind::Conflict, EMPTY, EMPTY_HINT);
    }
    if matches!(format, "stl" | "3mf") && m.mesh().triangles.is_empty() {
        return no(Kind::Conflict, format!("{} needs a mesh, and this model is only points. Make a mesh first, or save it as PLY", format.to_uppercase()), "model.mesh, then state.wait for ready");
    }
    // The files of an OBJ name each other.
    let several = photos == Some(true) && format == "obj";
    let name = &name.map_or("scan".to_string(), |n| n.replace('/', " - "));
    let file = match given {
        Some(file) => Some(file),
        None if several => Some(fresh(env, name, &["obj", "mtl", "jpg"])?),
        None => None,
    };
    let others = |file: &Path| ["mtl", "jpg"].map(|e| export::beside(file, e));
    if several && p["overwrite"] != true && file.as_ref().is_some_and(|f| others(f).iter().any(|o| o.exists())) {
        return no(Kind::Conflict, "There is a picture or material with this name already", TAKEN_HINT);
    }
    if several && file.as_ref().is_some_and(|f| !export::replaceable(f)) {
        return no(Kind::Conflict, "The picture or material with this name is not from an earlier export. Choose another name", "");
    }
    let stem = file.as_ref().and_then(|f| f.file_stem()).map_or(name.to_string(), |s| s.to_string_lossy().into_owned());
    let (files, mut told) = export::filed(env.shared, env.scans, &m, format, photos, &stem, env.off).or_else(|e| no(Kind::Conflict, e, ""))?;
    let written = store(env, file, name, &files, p["overwrite"] == true)?;
    if written.len() > 1 {
        told["files"] = json!(written);
    }
    for (key, value) in [("file", json!(written[0])), ("bytes", json!(files.iter().map(|f| f.1.len()).sum::<usize>())), ("points", json!(m.mesh().corners.len())), ("triangles", json!(if format == "asc" { 0 } else { m.mesh().triangles.len() })), ("ready", json!(ready))] {
        told[key] = value;
    }
    Ok(told)
}

/// Saves the model and hands the file to SolidCraft at `program`, which `start` starts.
fn to_solidcraft(env: &Env, program: Option<PathBuf>, start: &dyn Fn(std::process::Command) -> std::io::Result<()>) -> Answer {
    // Looked for first, so that no file is left behind for nothing.
    let Some(program) = program else {
        return no(Kind::Conflict, "SolidCraft was not found on this computer. Save the model as a file instead", "model.export");
    };
    catch_up(env)?;
    // 3MF would tell the unit, but ours moves the thing into the corner of a printer's plate.
    let format = if the_model(env, Some("stl"))?.0.mesh().triangles.is_empty() { "ply" } else { "stl" };
    let mut told = export(env, &json!({ "format": format }))?;
    let file = std::path::absolute(told["file"].as_str().unwrap_or_default()).unwrap_or_default();
    if let Err(e) = start(solidcraft::opening(&program, &file)) {
        return no(Kind::Conflict, format!("The model is saved, but SolidCraft could not be started: {e}"), file.display().to_string());
    }
    (told["file"], told["format"]) = (json!(file), json!(format));
    Ok(told)
}

fn copy(env: &Env, p: &Value) -> Answer {
    let (name, to) = (p["name"].as_str().unwrap_or_default(), p["to"].as_str().unwrap_or_default());
    let Some(from) = frames::find(env.scans, name) else { return no(Kind::Missing, NO_SCAN, NO_SCAN_HINT) };
    let plain = !to.is_empty() && to.len() <= 100 && !device(to) && to.trim() == to && !to.starts_with('.') && !to.ends_with('.') && !to.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c));
    if !plain {
        return no(Kind::Bad, "This name cannot be used. Take a short one without signs such as : / ? * and without a dot at either end", "");
    }
    resting(env, name)?;
    projects::kept(env)?;
    called_off(env)?;
    let _one = project::alone();
    let need = project::weight(&from);
    if let Some(free) = project::room(env.scans).filter(|free| *free < need + projects::SPARE) {
        return no(Kind::Conflict, format!("There is not enough room on the disk. The copy takes {}, and {} are free", projects::size(need), projects::size(free)), "");
    }
    // Beside it, in the same project.
    let target = from.parent().unwrap_or(env.scans).join(to);
    let failed = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::Interrupted => no(Kind::Conflict, "Copying was stopped, and nothing of it was kept", ""),
        _ => no(Kind::Conflict, format!("The scan could not be copied: {}", frames::reason(&e)), target.display().to_string()),
    };
    match std::fs::create_dir(&target) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return no(Kind::Conflict, "There is a scan or folder with this name already. Choose another", ""),
        Err(e) => return failed(e),
        Ok(()) => {}
    }
    match frames::copy(&from, &target, &mut |_| !(env.off)()) {
        Ok(bytes) => {
            env.shared.update(|s| s.listed += 1);
            Ok(json!({ "name": project::name_of(env.scans, &target), "bytes": bytes }))
        }
        Err(e) => {
            std::fs::remove_dir_all(&target).ok();
            failed(e)
        }
    }
}

/// Checks a value against a schema: types, choices, limits, and names nobody knows.
pub fn check(schema: &Value, value: &Value, at: &str) -> Result<(), String> {
    let place = if at.is_empty() { "the parameters" } else { at };
    let fits = |kind: &str| match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "null" => value.is_null(),
        _ => false,
    };
    let kinds: Vec<&str> = match &schema["type"] {
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
        kind => kind.as_str().into_iter().collect(),
    };
    if !kinds.is_empty() && !kinds.iter().any(|k| fits(k)) {
        let shown: String = if value.is_null() { String::new() } else { format!(", not {}", value.to_string().chars().take(60).collect::<String>()) };
        let kinds: Vec<_> = kinds.iter().map(|k| match *k { "integer" => "a whole number", "number" => "a number", "boolean" => "true or false", "string" => "text", "array" => "a list", "object" => "an object", _ => "null" }).collect();
        return Err(format!("{place} must be {}{shown}", kinds.join(" or ")));
    }
    if let Some(choices) = schema["enum"].as_array().filter(|c| !c.contains(value)) {
        return Err(format!("{place} must be one of {}", choices.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")));
    }
    if let Some(v) = value.as_f64() {
        let [low, high] = ["minimum", "maximum"].map(|k| schema[k].as_f64());
        if low.is_some_and(|l| v < l) || high.is_some_and(|h| v > h) {
            return Err(match (low, high) {
                (Some(l), Some(h)) if h < 1e15 => format!("{place} must be from {l} to {h}"),
                (Some(l), _) => format!("{place} must be at least {l}"),
                (None, h) => format!("{place} must be at most {}", h.unwrap_or_default()),
            });
        }
    }
    if let Some(items) = value.as_array() {
        let [least, most] = ["minItems", "maxItems"].map(|k| schema[k].as_u64());
        if least.is_some_and(|l| (items.len() as u64) < l) || most.is_some_and(|m| items.len() as u64 > m) {
            return Err(format!("{place} must have {} entries, not {}", if least == most { least.unwrap_or(0).to_string() } else { format!("{} to {}", least.unwrap_or(0), most.unwrap_or(u64::MAX)) }, items.len()));
        }
        if !schema["items"].is_null() {
            items.iter().enumerate().try_for_each(|(i, v)| check(&schema["items"], v, &format!("{at}[{i}]")))?;
        }
    }
    if let Some(entries) = value.as_object() {
        let known = schema["properties"].as_object();
        let inside = |name: &str| if at.is_empty() { name.to_string() } else { format!("{at}.{name}") };
        for (name, v) in entries {
            match known.and_then(|k| k.get(name)) {
                Some(schema) => check(schema, v, &inside(name))?,
                None if schema["additionalProperties"] == false => {
                    let names: Vec<_> = known.into_iter().flatten().map(|k| k.0.as_str()).collect();
                    return Err(format!("{} is not known here; {}", inside(name), if names.is_empty() { "this takes no parameters".into() } else { format!("it takes {}", names.join(", ")) }));
                }
                None => {}
            }
        }
        if let Some(missing) = schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).find(|r| !entries.contains_key(*r)) {
            return Err(format!("{} is missing", inside(missing)));
        }
    }
    Ok(())
}

impl Command {
    /// When it has to be confirmed, in words. Whoever presses a button has done so; scripts
    /// and agents have to say it.
    pub fn confirm(&self) -> Option<&'static str> {
        match (self.mark, self.id) {
            // Switching something off never waits for anybody.
            (_, "scanner.color_light") => Some("when on is true"),
            (Mark::Lights | Mark::Overwrites, _) => Some("always"),
            (_, "model.export" | "model.save_section" | "dimension.export" | "tags.sheet" | "calibration.sheet" | "project.save_file" | "mesh.save_chosen" | "compare.report") => Some("when overwrite is true"),
            (_, "outside.use") => Some("when network is true"),
            (_, "model.uncut") => Some("when all is true"),
            (_, "calibration.use") => Some("unless which is factory"),
            (_, "model.mesh") => Some("when lose_edits is true"),
            (_, "scan.new" | "scan.open" | "scan.join" | "scan.join_all" | "exstar.open" | "exstar.show") => Some("when discard_unsaved is true"),
            _ => None,
        }
    }

    /// Works on something or waits, before it answers; the others only set or begin something.
    pub fn lasts(&self) -> bool {
        matches!(self.run, Run::Slow(_)) && matches!(self.mark, Mark::Reads | Mark::Files)
    }

    pub fn unsure(&self, p: &Value) -> bool {
        match self.id {
            "scanner.color_light" => p["on"] == true,
            "model.uncut" => p["all"] == true,
            "calibration.use" => p["which"] != "factory",
            "outside.use" => p["on"] == true && p["network"] == true,
            _ => matches!(self.mark, Mark::Lights | Mark::Overwrites) || p["overwrite"] == true || p["discard_unsaved"] == true || p["lose_edits"] == true,
        }
    }

    pub fn describe(&self) -> Value {
        json!({
            "id": self.id, "label": self.label, "doc": self.doc, "mark": self.mark.name(), "confirm": self.confirm(),
            "batch": matches!(self.run, Run::Quick(_)), "params": (self.takes)(), "result": (self.gives)(),
        })
    }

    /// Whether it may run with these parameters.
    pub fn accept(&self, scans: &Path, p: &Value, sure: bool) -> Result<(), Refusal> {
        let takes = (self.takes)();
        check(&takes, p, "").or_else(|e| {
            // What a person can get wrong has a title.
            let (name, rest) = e.split_once(' ').unwrap_or_default();
            let why = takes["properties"][name]["title"].as_str().map_or("This is not possible with these values".into(), |title| format!("{title} {rest}"));
            no(Kind::Bad, why, format!("{}: {e}", self.id))
        })?;
        // Here the question is what exactly goes.
        if let Some(lost) = projects::lost(self.id, scans, p)? && !sure {
            return no(Kind::Unsure, lost, format!("Ask the person first. Then give {} with confirm: true to do it", self.id));
        }
        if self.unsure(p) && !sure {
            let what = match self.mark {
                Mark::Lights => ("This switches lights of the scanner on", "Tell the person at the scanner first"),
                _ if self.id == "outside.use" => ("This lets anybody on the same network send places to the program, without a password", "Ask the person first, and only for a network they trust"),
                _ if self.id == "calibration.use" => ("This changes how everything is measured from now on", "The person at the scanner has to choose it"),
                Mark::Overwrites => ("This replaces what is saved of the scan, and there is no way back", "scan.copy keeps a copy"),
                _ => ("This replaces or loses something, and there is no way back", "Ask the person first"),
            };
            return no(Kind::Unsure, what.0, format!("{}. Then give {} with confirm: true to do it", what.1, self.id));
        }
        // Here and not where it runs, as the disk may be asleep.
        if self.id == "scan.open" && p["name"].as_str().and_then(|name| frames::find(scans, name)).is_none() {
            return no(Kind::Missing, NO_SCAN, NO_SCAN_HINT);
        }
        match self.id {
            "scan.join" => two(scans, p).map(|_| ()),
            "exstar.open" | "exstar.show" => {
                let path = path_of(p);
                on_drive(&path)?;
                exstar::locate(&path).map(|_| ()).or_else(|e| no(Kind::Missing, e, path.display().to_string()))
            }
            "exstar.save" => new_project(&path_of(p)),
            "compare.open" => {
                let file = path_of(&json!({ "path": p["file"] }));
                on_drive(&file)?;
                reference::readable(&file).map(|_| ()).or_else(|e| no(if file.exists() { Kind::Bad } else { Kind::Missing }, e, ""))
            }
            _ => Ok(()),
        }
    }
}

pub fn find(id: &str) -> Result<&'static Command, Refusal> {
    COMMANDS.iter().find(|c| c.id == id).ok_or_else(|| {
        // Words in common tell better than letters what was meant.
        let near: Vec<_> = COMMANDS.iter().filter(|c| id.split(['.', '_', ' ']).any(|w| w.len() > 2 && c.id.split(['.', '_']).any(|part| part == w))).map(|c| c.id).take(8).collect();
        let hint = if near.is_empty() { "the list of commands gives them all".into() } else { format!("near it are {}", near.join(", ")) };
        Refusal { kind: Kind::Missing, why: "The program does not know how to do this".into(), hint: format!("There is no command {}; {hint}", id.chars().take(60).collect::<String>()) }
    })
}

/// What a change that can be taken back was made to.
#[derive(Clone, PartialEq)]
pub enum Of {
    /// The cuts of a scan, which each new start makes another one.
    Cuts(u64),
    Mesh(Edits),
}

thread_local! {
    /// What the commands on this thread added, for `noting`.
    static ADDED: RefCell<Vec<(Of, usize, usize)>> = const { RefCell::new(Vec::new()) };
}

/// Tells how many changes there were before one was added, and after it. Called while nobody
/// else can change anything, so that what others do meanwhile never counts.
fn note_added(of: Of, before: usize, now: usize) {
    if now > before {
        ADDED.with_borrow_mut(|a| a.push((of, before, now)));
    }
}

/// Which scan it is, and how many cuts it has.
fn cuts(s: &State) -> (u64, usize) {
    (s.joining.start, s.joining.finish.cuts.len())
}

fn note_cuts(before: (u64, usize), now: (u64, usize)) {
    if before.0 == now.0 {
        note_added(Of::Cuts(now.0), before.1, now.1);
    }
}

/// Does something, and also tells what the commands in it added that can be taken back.
pub fn noting<R>(work: impl FnOnce() -> R) -> (R, Vec<(Of, usize, usize)>) {
    ADDED.take();
    (work(), ADDED.take())
}

/// Runs one command. `sure` when a person pressed for it, or it was confirmed.
pub fn run(env: &Env, id: &str, params: &Value, sure: bool) -> Answer {
    let command = find(id)?;
    let empty = json!({});
    let params = if params.is_null() { &empty } else { params };
    command.accept(env.scans, params, sure)?;
    match command.run {
        Run::Quick(work) => {
            let mut answer = Ok(Value::Null);
            env.shared.update(|s| {
                let before = cuts(s);
                answer = work(s, env.scans, params);
                note_cuts(before, cuts(s));
            });
            answer
        }
        Run::Slow(work) => work(env, params),
    }
}

/// Runs several commands, given as `{"id", "params"}`, all or none: when one is refused,
/// everything is as if none had run, and nobody has seen anything of it. Fails with the
/// number of the step, from 0.
pub fn batch(env: &Env, steps: &[Value], sure: bool) -> Result<Vec<Value>, (usize, Refusal)> {
    let empty = json!({});
    let mut ready = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        let step_schema = object(json!({ "id": { "type": "string" }, "params": { "type": "object" } }), &["id"]);
        let accept = || {
            check(&step_schema, step, "").or_else(|e| no(Kind::Bad, ASKED, e))?;
            let command = find(step["id"].as_str().unwrap_or_default())?;
            let params = step.get("params").unwrap_or(&empty);
            command.accept(env.scans, params, sure)?;
            match command.run {
                Run::Quick(work) => Ok((work, params)),
                Run::Slow(_) => no(Kind::Bad, "This cannot be done together with other things", format!("{} takes its time and cannot be a step; call it on its own", command.id)),
            }
        };
        ready.push(accept().map_err(|e| (i, e))?);
    }
    let mut answer = Ok(Vec::new());
    env.shared.update(|s| {
        let had = cuts(s);
        // Commands change nothing else. The threads that act on it see it only afterwards.
        let before = (s.wanted, s.color, s.brightness, s.message.clone(), s.joining.clone(), s.markers.clone(), s.place, s.usual);
        let done: Result<Vec<_>, _> = ready.iter().enumerate().map(|(i, (work, params))| work(s, env.scans, params).map_err(|e| (i, e))).collect();
        if done.is_err() {
            (s.wanted, s.color, s.brightness, s.message, s.joining, s.markers, s.place, s.usual) = before;
        }
        note_cuts(had, cuts(s));
        answer = done;
    });
    answer
}

/// Answers what other programs ask: `/commands`, `/command` with `{"id", "params",
/// "confirm"}` and `/batch` with `{"steps", "confirm"}`. None for anything else.
pub fn ask(env: &Env, path: &str, body: &Value) -> Option<Answer> {
    let sure = body["confirm"] == true;
    let flag = json!({ "type": "boolean" });
    let fits = |schema: Value| check(&schema, body, "").or_else(|e| no(Kind::Bad, ASKED, e));
    Some(match path {
        "/commands" => Ok(COMMANDS.iter().map(Command::describe).collect()),
        "/command" => fits(object(json!({ "id": { "type": "string" }, "params": { "type": ["object", "null"] }, "confirm": flag }), &["id"]))
            .and_then(|()| run(env, body["id"].as_str().unwrap_or_default(), &body["params"], sure)),
        "/batch" => fits(object(json!({ "steps": list(json!({ "type": "object" }), 1, 100, ""), "confirm": flag }), &["steps"])).and_then(|()| {
            let steps = body["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
            batch(env, steps, sure).map(|done| json!({ "results": done })).map_err(|(i, e)| {
                let id = steps[i]["id"].as_str().unwrap_or("?");
                Refusal { hint: format!("{}{}Step {} was {id}. Nothing of the batch was done", e.hint, if e.hint.is_empty() { "" } else { ". " }, i + 1), ..e }
            })
        }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::smooth::Smooth;

    /// A state with someone watching, a model of a plate and a saved scan in a folder.
    pub(super) struct Rig {
        pub shared: Shared,
        pub folder: PathBuf,
    }

    impl Rig {
        pub fn new(name: &str) -> Self {
            // Two tests may use the same name, and each takes its folder away when it ends.
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let folder = std::env::temp_dir().join(format!("einstar-commands-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            std::fs::create_dir_all(folder.join("scans/one")).unwrap();
            std::fs::write(folder.join("scans/one/frames.bin"), b"EINFRM01").unwrap();
            let shared = Shared::new();
            {
                let mut s = shared.lock();
                s.viewer_seen = Some(Instant::now() + Duration::from_secs(3600));
                // The plate is a surface.
                s.joining.finish.points = false;
                s.joining.kept = s.joining.finish.clone();
                s.joining.model = Some(Arc::new(crate::picture::tests::plate()));
                (s.joining.frames, s.joining.saved) = (1, Some(("one".into(), 8)));
                s.desk.store = Some(calibrate::Store::open(&folder, "T1", calibrate::tests::factory()).0);
            }
            for view in 0..VIEWS.len() {
                shared.show(view, 5, (2, 1), vec![100; [2, 2, 6, 4][view]], Value::Null);
            }
            Rig { shared, folder }
        }

        pub fn run(&self, id: &str, params: Value, sure: bool) -> Answer {
            let done = run(&Env { shared: &self.shared, scans: &self.folder.join("scans"), off: &never }, id, &params, sure).inspect_err(plain);
            // No thread is here that writes down a scan that was left.
            self.shared.lock().joining.left = None;
            done
        }

        fn batch(&self, steps: Value, sure: bool) -> Result<Value, (usize, Refusal)> {
            batch(&Env { shared: &self.shared, scans: &self.folder.join("scans"), off: &never }, steps.as_array().unwrap(), sure).inspect_err(|e| plain(&e.1)).map(Value::from)
        }

        pub fn seen(&self) -> Value {
            let mut v = state(&self.shared.lock());
            v["seq"] = json!(0);
            v
        }
    }

    impl Rig {
        /// What the thread that owns the files does with a scan that is to be opened.
        pub fn opened(&self) -> Option<String> {
            opened(self)
        }
    }

    /// Whatever these tests make the program refuse has to be said in words for a person.
    fn plain(e: &Refusal) {
        let names = COMMANDS.iter().any(|c| e.why.contains(c.id) || (c.takes)()["properties"].as_object().unwrap().keys().any(|k| k.contains('_') && e.why.contains(k)));
        assert!(!names && e.why.starts_with(char::is_uppercase) && !e.why.ends_with('.') && !e.why.contains(['_', '`', ';']), "{}", e.why);
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.folder).ok();
        }
    }

    /// Good parameters for every command, in an order in which all of them work, and bad
    /// ones. A command that is not here fails the test.
    /// `folder` holds a project of EXStar and has room for a new one.
    fn examples(folder: &Path) -> Vec<(&'static str, Value, Vec<Value>)> {
        let theirs = folder.join("theirs");
        let square = json!([[10, 10], [20, 10], [20, 20]]);
        vec![
            ("state.read", json!({}), vec![json!({ "x": 1 })]),
            ("scan.list", json!({}), vec![json!([])]),
            ("scan.copy", json!({ "name": "one", "to": "two" }), vec![json!({ "name": "one" }), json!({ "name": 1, "to": "x" })]),
            ("model.check", json!({}), vec![json!({ "x": 1 })]),
            ("model.report", json!({}), vec![json!({ "x": 1 })]),
            ("model.measure", json!({ "points": [[100, 100, 10], [130, 140, 10]] }), vec![json!({ "points": [[0, 0, 0]] }), json!({ "points": [[0, 0], [1, 1]] })]),
            ("scan.centre", json!({ "height": "middle" }), vec![json!({ "height": "up" })]),
            ("scan.move", json!({ "x": 10, "z": -2.5 }), vec![json!({}), json!({ "x": "1" }), json!({ "x": 1e6 })]),
            ("scan.turn", json!({ "about": "z", "degrees": 90 }), vec![json!({ "about": "z" }), json!({ "about": "up", "degrees": 90 })]),
            ("scan.square", json!({}), vec![json!({ "x": 1 })]),
            ("scan.axes", json!({ "at": [0, 0, 0], "to": [0, 10, 0], "along": "x" }), vec![json!({}), json!({ "at": [0, 0, 0] }), json!({ "at": [0, 0, 0], "face": "side" })]),
            ("scan.zero", json!({ "at": [1, 2, 3] }), vec![json!({}), json!({ "at": [1, 2] })]),
            ("scan.position", json!({}), vec![json!({ "x": 1 })]),
            ("scan.position_undo", json!({}), vec![json!({ "x": 1 })]),
            ("scan.position_redo", json!({}), vec![json!({ "x": 1 })]),
            ("scan.position_reset", json!({}), vec![json!({ "x": 1 })]),
            ("model.section", json!({ "axis": "z", "at_mm": 10, "outline": true }), vec![json!({ "axis": "z" }), json!({ "axis": "up", "at_mm": 1 }), json!({ "axis": "x", "at_mm": "1" })]),
            ("model.save_section", json!({ "axis": "x", "at_mm": 110 }), vec![json!({ "axis": "x" }), json!({ "axis": "x", "at_mm": 110, "path": "a.dxf" })]),
            ("shape.fit", json!({ "kind": "plane", "points": [[120, 120, 10]] }), vec![json!({}), json!({ "kind": "cube", "points": [[0, 0, 0]] }), json!({ "kind": "plane" }), json!({ "kind": "plane", "points": [[120, 120, 10]], "grow": false }), json!({ "kind": "plane", "points": [[120, 120, 10]], "name": " " })]),
            ("shape.list", json!({}), vec![json!({ "x": 1 })]),
            ("shape.find", json!({ "most": 5 }), vec![json!({ "most": 0 }), json!({ "most": 51 })]),
            ("shape.to_design", json!({}), vec![json!({ "x": 1 })]),
            ("shape.rename", json!({ "id": 1, "name": "Top" }), vec![json!({ "id": 1 }), json!({ "id": 1, "name": "" })]),
            ("dimension.add", json!({ "what": "flatness", "of": [1], "plus": 0.1 }), vec![json!({ "what": "flatness" }), json!({ "what": "weight", "of": [1] }), json!({ "what": "flatness", "of": [] }), json!({ "what": "flatness", "of": [1], "plus": -1 })]),
            ("dimension.list", json!({}), vec![json!({ "x": 1 })]),
            ("dimension.change", json!({ "id": 2, "name": "Top" }), vec![json!({}), json!({ "id": 2, "name": " " })]),
            ("dimension.export", json!({}), vec![json!({ "path": "a.csv" }), json!({ "path": folder.join("a.txt") }), json!({ "format": "xls" })]),
            ("dimension.delete", json!({ "ids": [2] }), vec![json!({}), json!({ "ids": [] })]),
            ("shape.datums", json!({ "datums": [{ "shape": 1, "face": "top" }] }), vec![json!({}), json!({ "datums": [{ "shape": 1, "face": "side" }] }), json!({ "datums": [{ "shape": 1, "along": "x" }] })]),
            ("scan.align", json!({ "datums": [{ "shape": 1, "face": "top" }] }), vec![json!({ "datums": [] }), json!({ "datums": [{ "shape": 1, "face": "side" }] }), json!({ "datums": [{ "shape": 1, "along": "x" }] }), json!({ "datums": [{ "shape": 1 }, { "shape": 1 }] })]),
            ("compare.datums", json!({ "shapes": [1] }), vec![json!({ "shapes": [] }), json!({ "shapes": [1, 1] }), json!({ "shapes": [1, 2, 3, 4] })]),
            ("shape.delete", json!({ "ids": [1] }), vec![json!({}), json!({ "ids": [] })]),
            ("model.picture", json!({ "from": "top", "show": "seen", "size": [200, 200] }), vec![json!({ "from": "inside" }), json!({ "size": [1, 1] }), json!({ "width_mm": 0 })]),
            ("camera.picture", json!({ "camera": "depth" }), vec![json!({}), json!({ "camera": "front" })]),
            ("model.export", json!({ "format": "stl" }), vec![json!({}), json!({ "format": "exe" }), json!({ "format": "ply", "photos": true })]),
            ("model.to_solidcraft", json!({}), vec![json!({ "x": 1 })]),
            ("model.pack", json!({}), vec![json!({ "within_mm": 0 }), json!({ "for": "me" }), json!({ "photos": true })]),
            ("markers.list", json!({}), vec![json!({ "x": 1 })]),
            ("markers.tick", json!({ "kind": "tags-30", "on": true }), vec![json!({}), json!({ "kind": "tags-30" }), json!({ "kind": "tags-31", "on": true })]),
            ("model.stickers", json!({}), vec![json!({ "x": 1 })]),
            ("window.view", json!({ "yaw": 30, "pitch": 20, "centre": [1, 2, 3], "width_mm": 50 }), vec![json!({ "from": "inside" }), json!({ "centre": [1, 2] }), json!({ "width_mm": 0 })]),
            ("calibration.sheet", json!({}), vec![json!({ "path": 3 }), json!({ "format": "svg" })]),
            ("tags.sheet", json!({ "size_mm": 30, "first": 40 }), vec![json!({ "size_mm": 5 }), json!({ "size_mm": 21 }), json!({ "first": 587 }), json!({ "first": 580 }), json!({ "format": "png" }), json!({ "path": "a.pdf" })]),
            ("scan.match", json!({ "name": "tags a", "other": "tags b" }), vec![json!({ "name": "one" }), json!({ "name": "one", "other": "one" })]),
            ("scan.fit", json!({ "name": "side a", "other": "side b" }), vec![json!({ "name": "one" }), json!({ "name": "one", "other": "one" })]),
            ("state.wait", json!({ "for": "ready", "timeout_s": 1 }), vec![json!({}), json!({ "for": "rain" }), json!({ "for": "ready", "timeout_s": 1e9 })]),
            ("scanner.brightness", json!({ "steps": -2 }), vec![json!({}), json!({ "steps": 4 }), json!({ "steps": 1.5 }), json!({ "steps": "1" })]),
            ("scan.sounds", json!({ "on": false }), vec![json!({}), json!({ "on": 1 })]),
            ("scanner.color_light", json!({ "on": true }), vec![json!({}), json!({ "on": "yes" })]),
            ("scan.detail", json!({ "mm": 0.5 }), vec![json!({}), json!({ "mm": 0.1 }), json!({ "mm": null })]),
            ("scan.range", json!({ "near_mm": 200, "far_mm": 600 }), vec![json!({ "near_mm": 200 }), json!({ "near_mm": 0, "far_mm": 5000 }), json!({ "near_mm": 600, "far_mm": 200 })]),
            ("window.workspace", json!({ "show": "processing" }), vec![json!({}), json!({ "show": "points" })]),
            ("model.result", json!({ "as": "points" }), vec![json!({}), json!({ "as": "solid" })]),
            ("model.table", json!({ "hide": true }), vec![json!({}), json!({ "hide": 1 })]),
            ("model.holes", json!({ "fill": "small" }), vec![json!({}), json!({ "fill": "some" })]),
            ("model.cut", json!({ "outline": square, "view": vec![1.0; 16] }), vec![json!({}), json!({ "strokes": [] }), json!({ "outline": square, "view": vec![1.0; 16], "keep": true, "only_seen": true }), json!({ "strokes": [{ "radius_mm": 0, "line": [[0, 0, 0]] }] }), json!({ "strokes": [{ "radius_mm": 2, "line": [[0, 0, 0]] }], "outline": square }), json!({ "strokes": [{ "radius_mm": 2, "line": [[0, 0]] }] }), json!({ "box": { "low_mm": [0, 0, 0] } }), json!({ "box": { "low_mm": [1, 0, 0], "high_mm": [0, 1, 1] } }), json!({ "box": { "low_mm": [0, 0, 0], "high_mm": [1, 1, 1] }, "outline": square }), json!({ "outline": square }), json!({ "outline": [[0, 0], [1, 1]], "view": vec![1.0; 16] }), json!({ "outline": square, "view": [1] })]),
            ("model.box", json!({ "box": { "low_mm": [null, null, -500], "high_mm": [null, null, null] } }), vec![json!({ "box": { "low_mm": [1, 0, 0], "high_mm": [0, 1, 1] } }), json!({ "box": 1 })]),
            ("model.stray", json!({ "what": "pieces", "mm": 5 }), vec![json!({ "what": "all" }), json!({ "mm": 0 }), json!({ "hide": 1 })]),
            ("model.delete_stray", json!({}), vec![json!({ "x": 1 })]),
            ("model.uncut", json!({ "all": true }), vec![json!({ "all": "x" })]),
            ("scanner.start", json!({}), vec![json!({ "x": 1 })]),
            ("scan.start", json!({ "frames": 1000 }), vec![json!({ "x": 1 }), json!({ "frames": 0 })]),
            ("scan.pause", json!({}), vec![json!({ "x": 1 })]),
            ("scanner.stop", json!({}), vec![json!({ "x": 1 })]),
            ("model.mesh", json!({ "detail_mm": 0.5, "type": "watertight", "smooth": "off", "triangles": null, "within_mm": 0.05 }), vec![json!({ "type": "shut" }), json!({ "type": "open", "closed": true }), json!({ "detail_mm": 9 }), json!({ "holes": "some" }), json!({ "smooth": "more" }), json!({ "triangles": 5 }), json!({ "within_mm": 0 }), json!({ "closed": 1 }), json!({ "shine": 1 })]),
            ("mesh.hollow", json!({ "mm": 1 }), vec![json!({}), json!({ "mm": 0 })]),
            ("mesh.select", json!({ "by": "near", "points": [[0, 50, 55]], "radius_mm": 8 }), vec![json!({}), json!({ "by": "colour" })]),
            ("mesh.change_selection", json!({ "to": "grow", "mm": 2 }), vec![json!({}), json!({ "to": "turn" }), json!({ "to": "clear", "mm": 2 })]),
            ("mesh.delete", json!({}), vec![json!({ "x": 1 })]),
            ("mesh.problems", json!({ "what": "hole" }), vec![json!({ "what": "spots" }), json!({ "most": -1 })]),
            ("mesh.bridge", json!({ "from": [-10, 50, 55], "to": [10, 50, 55] }), vec![json!({ "from": [0, 0, 0] })]),
            ("mesh.cut_flat", json!({ "at": [20, 50, 55], "keep": [-1, 0, 0], "close": false }), vec![json!({ "at": [0, 50, 55] }), json!({ "at": [0, 50, 55], "keep": [0, 0, 0] }), json!({ "at": [0, 50, 55], "keep": [1, 0, 0], "close": 1 })]),
            ("mesh.mirror", json!({ "at": [0, 50, 55], "keep": [-1, 0, 0] }), vec![json!({ "keep": [1, 0, 0] }), json!({ "at": [0, 50, 55], "keep": [1, 0, 0], "close": true })]),
            ("mesh.fill", json!({ "at": [0, 60, 55] }), vec![json!({}), json!({ "id": 3, "at": [0, 0, 0] })]),
            ("mesh.repair", json!({ "what": "all", "most_mm": 90 }), vec![json!({}), json!({ "ids": [] }), json!({ "ids": [1], "what": "all" })]),
            ("mesh.erase", json!({ "follow": "slope" }), vec![json!({ "follow": "me" })]),
            ("mesh.stray", json!({ "triangles": 100 }), vec![json!({}), json!({ "mm": 0 })]),
            ("mesh.smooth", json!({ "mm": 2, "keep_edges": false }), vec![json!({ "mm": 0 }), json!({ "keep_edges": 1 })]),
            ("mesh.fewer", json!({ "keep_percent": 80 }), vec![json!({ "keep_percent": 100 }), json!({ "triangles": 50, "within_mm": 1 })]),
            ("mesh.more", json!({}), vec![json!({ "mm": 0 })]),
            ("mesh.flatten", json!({}), vec![json!({ "mm": 1 })]),
            ("mesh.spikes", json!({}), vec![json!({ "mm": 0 })]),
            ("mesh.even", json!({ "mm": 1 }), vec![json!({ "mm": 0 })]),
            ("mesh.brush", json!({ "does": "smooth", "points": [[0, 45, 55]], "radius_mm": 8 }), vec![json!({ "does": "smooth", "radius_mm": 8 }), json!({ "does": "push", "points": [[0, 45, 55]], "radius_mm": 8 }), json!({ "does": "paint", "points": [[0, 45, 55]], "radius_mm": 8 })]),
            ("mesh.push", json!({ "mm": 0.2 }), vec![json!({}), json!({ "mm": 1000 })]),
            ("mesh.scale", json!({ "percent": 102 }), vec![json!({}), json!({ "percent": 0 }), json!({ "xyz_percent": [100, 100] })]),
            ("mesh.repair_all", json!({ "holes_mm": 5 }), vec![json!({ "holes_mm": -1 })]),
            ("mesh.remove_loose", json!({ "mm": 3 }), vec![json!({ "mm": 0 })]),
            ("mesh.pieces", json!({}), vec![json!({ "most": 0 })]),
            ("mesh.save_chosen", json!({ "format": "3mf" }), vec![json!({}), json!({ "format": "asc" }), json!({ "format": "stl", "photos": true })]),
            ("mesh.sharpen", json!({}), vec![json!({ "mm": 1 })]),
            ("mesh.turn_over", json!({}), vec![json!({ "mm": 1 })]),
            ("mesh.thicken", json!({ "mm": 1 }), vec![json!({}), json!({ "mm": 0 })]),
            ("mesh.keep", json!({}), vec![json!({ "x": 1 })]),
            ("mesh.make_printable", json!({ "foot": "none" }), vec![json!({ "foot": "round" }), json!({ "detail_mm": 0 })]),
            ("mesh.check_print", json!({ "for": "resin", "wall_mm": 1.2 }), vec![json!({ "wall_mm": 0 }), json!({ "for": "wood" })]),
            ("mesh.show_walls", json!({ "for": "resin" }), vec![json!({ "on": 1 }), json!({ "wall_mm": 0 })]),
            ("mesh.undo", json!({ "steps": 2 }), vec![json!({ "steps": 0 })]),
            ("mesh.redo", json!({ "all": true }), vec![json!({ "all": 1 })]),
            ("compare.result", json!({ "within_mm": 0.3 }), vec![json!({ "within_mm": 0 }), json!({ "within_mm": 11 })]),
            ("compare.look", json!({ "at": "nothing" }), vec![json!({}), json!({ "at": "moon" })]),
            ("compare.report", json!({}), vec![json!({ "path": "a.pdf" }), json!({ "path": folder.join("a.ply") }), json!({ "within_mm": "x" })]),
            ("compare.close", json!({}), vec![json!({ "x": 1 })]),
            ("compare.place", json!({ "points": [[0, 0, 0, 0, 0, 0], [50, 0, 0, 50, 0, 0], [0, 50, 0, 0, 50, 0]] }), vec![json!({}), json!({ "way": -1 }), json!({ "points": [[0, 0, 0, 0, 0, 0]] }), json!({ "way": 0, "points": [[0, 0, 0, 0, 0, 0], [50, 0, 0, 50, 0, 0], [0, 50, 0, 0, 50, 0]] })]),
            ("compare.open", json!({ "file": folder.join("part.stl"), "unit": "mm" }), vec![json!({}), json!({ "file": "part.stl" }), json!({ "file": "//server/share/part.stl" }), json!({ "file": folder.join("part.step") }), json!({ "file": folder.join("part.stl"), "unit": "mile" })]),
            ("scan.refine", json!({}), vec![json!({ "x": 1 })]),
            ("scan.cancel", json!({}), vec![json!({ "x": 1 })]),
            ("scan.advice", json!({}), vec![json!({ "x": 1 })]),
            ("scan.check", json!({ "on": true }), vec![json!({}), json!({ "on": 1 })]),
            ("scan.back", json!({ "frames": 1 }), vec![json!({}), json!({ "frames": 0 }), json!({ "frames": -1 })]),
            ("exstar.save", json!({ "path": folder.join("new") }), vec![json!({}), json!({ "path": "new" }), json!({ "path": "//server/share/new" }), json!({ "path": folder.join("nul") })]),
            ("exstar.show", json!({ "path": theirs }), vec![json!({}), json!({ "path": "theirs" })]),
            ("exstar.open", json!({ "path": theirs.join("a.sln_E10_ir") }), vec![json!({}), json!({ "path": "//server/share/a.sln_E10_ir" })]),
            ("scan.join", json!({ "name": "side a", "other": "side b" }), vec![json!({ "name": "side a" }), json!({ "name": "side a", "other": "side a" }), json!({ "name": "side a", "other": "side b", "place": [1] }), json!({ "name": "side a", "other": "side b", "place": vec![1.0; 16] }), json!({ "name": "side a", "other": "side b", "points": [[0, 0, 0, 0, 0, 0]] })]),
            ("scan.open", json!({ "name": "one" }), vec![json!({}), json!({ "name": 3 })]),
            ("scan.new", json!({}), vec![json!({ "discard_unsaved": 1 })]),
            ("project.new", json!({ "title": "Bike" }), vec![json!({ "title": " " }), json!({ "title": 1 }), json!({ "title": "a\nb" })]),
            ("project.rename", json!({ "project": "Bike", "title": "My bike" }), vec![json!({ "project": "Bike" }), json!({ "project": "Bike", "title": "" })]),
            ("scan.import", json!({ "name": "two" }), vec![json!({}), json!({ "name": "two", "project": 1 })]),
            ("scan.rename", json!({ "name": "Bike/two", "title": "Left side" }), vec![json!({ "name": "two" }), json!({ "name": "two", "title": "x".repeat(101) })]),
            ("scan.show", json!({ "name": "Bike/two", "show": false }), vec![json!({ "name": "Bike/two" }), json!({ "name": "Bike/two", "show": 1 })]),
            ("scan.unplace", json!({ "name": "Bike/two" }), vec![json!({}), json!({ "name": 1 })]),
            ("scan.place", json!({ "name": "Bike/two" }), vec![json!({}), json!({ "name": 1 }), json!({ "name": "Bike/two", "place": [1] }), json!({ "name": "Bike/two", "way": "shape" })]),
            ("scan.settle", json!({}), vec![json!({ "x": 1 })]),
            ("scan.join_all", json!({}), vec![json!({ "x": 1 })]),
            ("project.undo", json!({}), vec![json!({ "x": 1 })]),
            ("project.list", json!({}), vec![json!({ "x": 1 })]),
            ("scan.delete", json!({ "name": "Bike/two", "bytes": 8 }), vec![json!({}), json!({ "name": "two" }), json!({ "name": "two", "bytes": 8, "x": 1 })]),
            ("project.open", json!({ "project": "Bike" }), vec![json!({}), json!({ "project": 1 })]),
            ("project.save_file", json!({ "project": "Bike", "path": folder.join(format!("bike.{}", crate::packed::ENDING)) }), vec![json!({ "project": "Bike", "scan": "one" }), json!({ "path": "bike.escan" }), json!({ "path": folder.join("bike.zip") })]),
            ("project.file_info", json!({ "path": folder.join(format!("bike.{}", crate::packed::ENDING)) }), vec![json!({}), json!({ "path": "bike.escan" })]),
            ("project.open_file", json!({ "path": folder.join(format!("bike.{}", crate::packed::ENDING)) }), vec![json!({}), json!({ "path": "//server/share/bike.escan" })]),
            ("project.close", json!({}), vec![json!({ "x": 1 })]),
            ("project.delete", json!({ "project": "Bike", "scans": 1, "bytes": 8 }), vec![json!({}), json!({ "project": "Bike" })]),
            ("outside.read", json!({}), vec![json!({ "x": 1 })]),
            ("outside.use", json!({ "on": true }), vec![json!({}), json!({ "on": 1 }), json!({ "on": true, "network": "yes" })]),
            ("outside.feed", json!({ "places": [{ "t": 1, "p": [0, 0, 0], "q": [0, 0, 0, 1] }] }), vec![json!({}), json!({ "places": [] }), json!({ "places": [{ "t": 1, "p": [0, 0], "q": [0, 0, 0, 1] }] })]),
            ("outside.forget", json!({}), vec![json!({ "x": 1 })]),
            ("calibration.read", json!({ "wait_s": 0 }), vec![json!({ "wait_s": -1 })]),
            ("calibration.use", json!({ "which": "factory" }), vec![json!({}), json!({ "which": "best" }), json!({ "which": "made" }), json!({ "which": "new", "number": 1 })]),
            ("calibration.check", json!({}), vec![json!({ "x": 1 })]),
            ("calibration.stop", json!({}), vec![json!({ "x": 1 })]),
            ("calibration.guide", json!({ "with": "sheet" }), vec![json!({}), json!({ "with": "tags" })]),
            ("calibration.finish", json!({}), vec![json!({ "x": 1 })]),
        ]
    }

    #[test]
    fn the_lights_are_on_in_scanning_only() {
        let rig = Rig::new("workspaces");
        rig.shared.lock().scanner = true;
        let is = |place: &str, lights: bool| {
            let s = rig.shared.lock();
            assert_eq!((s.workspace().name(), s.wanted), (place, lights));
        };
        let go = |place: &str| rig.run("window.workspace", json!({ "show": place }), true);
        is("scanning", false);
        for place in ["processing", "inspection"] {
            rig.run("scanner.start", json!({}), true).unwrap();
            is("scanning", true);
            // Also without a mesh.
            go(place).unwrap();
            is(place, false);
            rig.shared.lock().joining.on = true;
            assert_eq!(go(place).unwrap_err().hint, "scan.pause");
            is("scanning", false);
            rig.shared.lock().joining.on = false;
            // A calibration goes on in the one for scanning, and is not ended by looking elsewhere.
            rig.run("calibration.check", json!({}), true).unwrap();
            is("scanning", true);
            assert_eq!(go(place).unwrap_err().hint, "calibration.stop");
            rig.run("calibration.stop", json!({}), true).unwrap();
            is("scanning", false);
            go(place).unwrap();
            rig.run("scan.new", json!({ "discard_unsaved": true }), true).unwrap();
            is("scanning", false);
        }
    }

    #[test]
    fn nothing_switches_the_lights_on_while_two_scans_are_put_together() {
        let rig = Rig::new("pairing");
        {
            let mut s = rig.shared.lock();
            s.scanner = true;
            s.joining.putting = true;
            s.joining.tasks.push_back(Task::Refine(1.0));
        }
        let at = || { let s = rig.shared.lock(); (s.workspace().name(), s.wanted) };
        assert_eq!(at(), ("processing", false));
        for id in ["scanner.start", "scan.start", "calibration.check"] {
            assert!(rig.run(id, json!({}), true).is_err(), "{id}");
            assert_eq!(at(), ("processing", false), "{id}");
        }
        for place in ["scanning", "inspection"] {
            assert!(rig.run("window.workspace", json!({ "show": place }), true).is_err());
        }
        rig.shared.lock().joining.tasks.clear();
        rig.run("scanner.start", json!({}), true).unwrap();
        assert_eq!(at(), ("scanning", true));
    }

    #[test]
    fn a_batch_that_fails_leaves_the_workspace() {
        let rig = Rig::new("batchplace");
        let step = |show: &str| json!({ "id": "window.workspace", "params": { "show": show } });
        let bad = json!({ "id": "scanner.start", "params": {} });
        rig.shared.lock().scanner = false;
        assert_eq!(rig.batch(json!([step("inspection"), bad]), true).unwrap_err().0, 1);
        assert_eq!(rig.shared.lock().workspace().name(), "scanning");
        rig.batch(json!([step("inspection")]), true).unwrap();
        assert_eq!(rig.shared.lock().workspace().name(), "inspection");
    }

    #[test]
    fn what_is_shown_is_a_choice_of_its_own() {
        let rig = Rig::new("shown");
        let at = || { let s = rig.shared.lock(); (s.workspace().name(), s.joining.the_mesh().is_some()) };
        let run = |id: &str, p: Value| rig.run(id, p, true);
        assert!(run("model.result", json!({ "as": "mesh" })).is_err());
        {
            let mut s = rig.shared.lock();
            let mesh = crate::picture::tests::plate();
            (s.joining.made, s.joining.fits) = (Some(Arc::new(crate::make::Made::test(mesh))), true);
        }
        assert_eq!(at(), ("scanning", false));
        run("model.result", json!({ "as": "mesh" })).unwrap();
        assert_eq!(at(), ("processing", true));
        run("model.result", json!({ "as": "points" })).unwrap();
        assert_eq!(at(), ("processing", false));
        run("window.workspace", json!({ "show": "inspection" })).unwrap();
        assert_eq!(at(), ("inspection", true));
        run("window.workspace", json!({ "show": "scanning" })).unwrap();
        assert_eq!(at(), ("scanning", false));
    }

    #[test]
    fn a_drawing_is_only_of_the_cut_one_has_seen() {
        let rig = Rig::new("seen-cut");
        let cut = rig.run("model.section", json!({ "axis": "x", "at_mm": 110 }), false).unwrap();
        let version = cut["version"].as_u64().unwrap();
        let save = |version: u64| rig.run("model.save_section", json!({ "axis": "x", "at_mm": 110, "version": version }), false);
        assert_eq!(save(version + 1).unwrap_err().kind, Kind::Conflict);
        save(version).unwrap();
    }

    #[test]
    fn points_are_saved_without_a_surface() {
        let rig = Rig::new("points-alone");
        let file = |kind: &str| crate::server::file(&rig.shared, &rig.folder.join("scans"), kind).unwrap();
        let has = |data: Vec<u8>, what: &str| data.windows(what.len()).any(|w| w == what.as_bytes());
        // The plate is a surface.
        assert!(has(file("ply"), "element face") && !has(file("points"), "element face") && has(file("points"), "element vertex"));
        // Without a surface, nothing else is saved in its place.
        let mut points = Model::of(Mesh { corners: crate::picture::tests::plate().mesh().corners.clone(), triangles: Vec::new() }, 1.0);
        points.version = 7;
        rig.shared.lock().joining.model = Some(Arc::new(points));
        for kind in ["ply", "obj", "glb", "stl", "3mf"] {
            assert!(crate::server::file(&rig.shared, &rig.folder.join("scans"), kind).is_err(), "{kind}");
        }
        assert!(has(file("points"), "element vertex"));
    }

    #[test]
    fn every_command_takes_and_gives_what_it_says() {
        // A word `check` does not know would promise what nobody checks.
        fn known(schema: &Value, at: &str) {
            for (word, v) in schema.as_object().unwrap_or_else(|| panic!("{at}: {schema}")) {
                match word.as_str() {
                    "title" | "type" | "enum" | "minimum" | "maximum" | "minItems" | "maxItems" | "required" | "additionalProperties" | "description" => {}
                    "items" => known(v, at),
                    "properties" => v.as_object().unwrap().values().for_each(|v| known(v, at)),
                    _ => panic!("{at}: {word}"),
                }
            }
        }
        let rig = Rig::new("all");
        for (dir, name) in crate::same::tests::two_scans(&rig.folder.join("scans")).iter().zip(["tags a", "tags b"]) {
            std::fs::rename(dir, rig.folder.join("scans").join(name)).unwrap();
        }
        for (dir, name) in crate::both::tests::two(&rig.folder.join("scans"), "thing").iter().zip(["side a", "side b"]) {
            std::fs::rename(dir, rig.folder.join("scans").join(name)).unwrap();
        }
        let mut tried = Vec::new();
        std::fs::create_dir_all(rig.folder.join("theirs")).unwrap();
        std::fs::write(rig.folder.join("theirs/a.sln_E10_ir"), "").unwrap();
        for part in ["part.stl", "part.step"] {
            std::fs::write(rig.folder.join(part), "").unwrap();
        }
        for (id, good, bad) in examples(&rig.folder) {
            let c = find(id).unwrap();
            assert!(!c.label.is_empty() && c.doc.ends_with('.') && !c.doc.contains('\n'), "{id}");
            let (takes, gives) = ((c.takes)(), (c.gives)());
            known(&takes, id);
            known(&gives, id);
            assert!(takes["type"] == "object" && takes["additionalProperties"] == false, "{id}");
            for bad in bad {
                let before = rig.seen();
                assert_eq!(rig.run(id, bad.clone(), true).unwrap_err().kind, Kind::Bad, "{id} {bad}");
                assert_eq!(rig.seen(), before, "{id} {bad}");
            }
            if matches!(id, "scan.refine" | "scan.back" | "exstar.save") {
                let mut s = rig.shared.lock();
                s.joining.tasks.clear();
                s.joining.frames = 50;
            }
            if id == "shape.find" {
                rig.shared.lock().joining.inspect = Default::default();
            }
            // Nobody here lays the design on the datums.
            if id == "shape.delete" {
                rig.shared.lock().joining.tasks.clear();
            }
            // What comes after says places on the plate where it was.
            if id == "compare.datums" {
                rig.run("scan.position_reset", json!({}), true).unwrap();
            }
            if matches!(id, "shape.to_design" | "compare.datums") {
                let mut s = rig.shared.lock();
                let basis = compare::Basis::of(&s.joining);
                s.joining.comparing = Some(compare::tests::exchanged(crate::designed::tests::table(10.0), Pose::default(), basis));
            }
            if matches!(id, "compare.result" | "compare.place" | "compare.open") {
                let mut s = rig.shared.lock();
                s.joining.tasks.clear();
                let basis = compare::Basis::of(&s.joining);
                s.joining.comparing = Some(compare::tests::compared(32, basis));
            }
            if matches!(id, "scan.open" | "scan.join" | "scan.join_all" | "scan.place" | "scan.delete" | "exstar.open" | "exstar.show" | "project.save_file" | "project.open_file") {
                rig.shared.lock().joining.tasks.clear();
            }
            if id == "mesh.hollow" {
                editing::tests::with_ball(&rig);
            }
            if id == "mesh.keep" {
                rig.run("mesh.select", json!({ "by": "box", "low_mm": [-1000, -1000, -1000], "high_mm": [0, 1000, 1000] }), false).unwrap();
            }
            if id == "model.stray" {
                // Nobody here builds the model anew after the cuts before.
                let mut s = rig.shared.lock();
                let mut model = cleaning::tests::littered(crate::parts::next_version());
                (model.finish, model.markers) = (s.joining.finish.clone(), s.joining.markers.clone());
                (model.frames, model.asked) = (s.joining.frames, s.joining.asked);
                s.joining.model = Some(Arc::new(model));
            }
            if id == "mesh.select" {
                editing::tests::with_mesh(&rig);
            }
            // These work on a place that was chosen, and the next on all of it.
            if matches!(id, "mesh.flatten" | "mesh.sharpen" | "mesh.save_chosen") {
                rig.run("mesh.select", json!({ "by": "box", "low_mm": [-8, 45, 0], "high_mm": [-2, 55, 100] }), false).unwrap();
            }
            if matches!(id, "mesh.spikes" | "mesh.turn_over") {
                rig.run("mesh.change_selection", json!({ "to": "clear" }), false).unwrap();
            }
            if id == "scan.advice" {
                let mut s = rig.shared.lock();
                let version = s.joining.model.as_ref().expect("there is one").version;
                s.joining.thin = Some(Arc::new(crate::thin::Thin { version, ..crate::thin::tests::example() }));
            }
            if id == "project.close" {
                assert_eq!(opened(&rig).as_deref(), Some("Bike/one"), "the project was opened with its scan");
            }
            if id == "scan.place" {
                project::copy(&rig.folder.join("scans/one"), &rig.folder.join("scans/Bike"), &mut |_| true).unwrap();
            }
            if id == "scan.settle" {
                let file = rig.folder.join("scans/Bike/project.json");
                let mut about: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
                about["scans"] = ["one", "two"].map(|f| json!({ "folder": f, "place": { "how": "chosen", "pose": frames::pose_json(&Pose::default()), "seen": [] } })).to_vec().into();
                std::fs::write(&file, about.to_string()).unwrap();
                rig.shared.lock().joining.tasks.clear();
            }
            if id == "project.undo" {
                project::lay_all(&rig.folder.join("scans/Bike"), &[("two", None)], Some("Fit All Together")).unwrap();
            }
            if id == "calibration.finish" {
                calibrate::tests::enough(&mut rig.shared.lock());
            }
            let result = rig.run(id, good, true).unwrap_or_else(|e| panic!("{id}: {}", e.why));
            check(&gives, &result, id).unwrap();
            tried.push(id);
        }
        let mut all: Vec<_> = COMMANDS.iter().map(|c| c.id).collect();
        all.sort_unstable();
        tried.sort_unstable();
        assert_eq!(tried, all);
        assert!(rig.folder.join("scans/two/frames.bin").is_file() && rig.folder.join("exports/one.stl").is_file());
        assert!(std::fs::read(rig.folder.join("exports/tags 30 mm from 40.pdf")).unwrap().starts_with(b"%PDF"));
        assert!(std::fs::read(rig.folder.join("exports/one x 110.dxf")).unwrap().ends_with(b"EOF\r\n"));
    }

    /// What the thread that owns the files does with a scan that is to be opened.
    fn opened(rig: &Rig) -> Option<String> {
        let mut s = rig.shared.lock();
        let Some(Task::Open(dir)) = s.joining.tasks.pop_front() else { return None };
        let name = project::name_of(&rig.folder.join("scans"), &dir);
        (s.joining.frames, s.joining.opening, s.joining.saved) = (1, false, Some((name.clone(), 8)));
        Some(name)
    }

    #[test]
    fn scans_are_copied_into_projects_and_deleted() {
        let rig = Rig::new("projects");
        let scans = rig.folder.join("scans");
        let run = |id: &str, p: Value| rig.run(id, p, false);
        run("scan.copy", json!({ "name": "one", "to": "other" })).unwrap();
        assert_eq!(run("scan.import", json!({ "name": "one" })).unwrap_err().kind, Kind::Conflict, "no project is open");
        assert_eq!(run("project.new", json!({ "title": "Bike" })).unwrap()["project"], "Bike");
        // The first one is opened; the next ones change nothing about what is open.
        assert_eq!(run("scan.import", json!({ "name": "one" })).unwrap()["name"], "Bike/one");
        assert!(opened(&rig).as_deref() == Some("Bike/one") && rig.shared.lock().joining.project.as_deref() == Some("Bike"));
        for name in ["Bike/other", "Bike/other (2)"] {
            assert_eq!(run("scan.import", json!({ "name": "other" })).unwrap()["name"], name);
        }
        assert!(opened(&rig).is_none() && rig.shared.lock().joining.baking.is_none());
        assert!(["one", "other"].iter().all(|n| std::fs::read_dir(scans.join(n)).unwrap().count() == 1), "the originals stay as they were");
        let both = json!({ "name": "Bike/one", "to": "Bike/other", "way": "tags", "points": [[0, 0, 0, 0, 0, 0], [9, 0, 0, 9, 0, 0], [0, 9, 0, 0, 9, 0]] });
        assert_eq!(run("scan.place", both).unwrap_err().kind, Kind::Bad, "either a way or places");
        for id in ["scan.place", "scan.unplace"] {
            assert_eq!(run(id, json!({ "name": "one" })).unwrap_err().kind, Kind::Conflict, "{id} for one in no project");
        }
        run("scan.rename", json!({ "name": "Bike/other", "title": " Left side " })).unwrap();
        let meshes = |v: &Value| v.as_array().unwrap().iter().map(|s| s["mesh"].as_u64()).collect::<Vec<_>>();
        let mesh = scans.join("Bike/other").join(crate::make::FILE);
        std::fs::write(&mesh, b"mesh").unwrap();
        assert_eq!(meshes(&run("project.list", json!({})).unwrap()["projects"][0]["scans"]), [None, Some(4), None]);
        std::fs::remove_file(mesh).unwrap();
        let all = run("project.list", json!({})).unwrap();
        let of = |v: &Value, key: &str| v.as_array().unwrap().iter().map(|s| s[key].as_str().unwrap_or("-").to_string()).collect::<Vec<_>>();
        let inside = &all["projects"][0]["scans"];
        assert_eq!((of(inside, "name"), of(&all["scans"], "name")), (vec!["Bike/one".into(), "Bike/other".into(), "Bike/other (2)".into()], vec!["other".into(), "one".into()]));
        assert!(of(inside, "title") == ["-", "Left side", "-"] && of(inside, "copy_of") == ["one", "other", "other"] && all["open"] == "Bike", "{all}");
        let listed = run("scan.list", json!({})).unwrap();
        let mut of_each = of(&listed["scans"], "project");
        of_each.sort();
        assert!(of_each == ["-", "-", "Bike", "Bike", "Bike"] && of(&listed["scans"], "name").iter().all(|n| frames::find(&scans, n).is_some()));

        // Nothing comes or goes while anything is worked on or scanned.
        let (one, all) = (json!({ "name": "Bike/other", "bytes": 8 }), json!({ "project": "Bike", "scans": 3, "bytes": 24 }));
        let works: [fn(&mut State, bool); 2] = [|s, on| s.joining.on = on, |s, on| s.joining.baking = on.then_some((7, crate::live::Job { what: "x", share: 0.0 }))];
        for busy in works {
            busy(&mut rig.shared.lock(), true);
            let before = rig.seen();
            for (id, p) in [("project.new", json!({})), ("scan.import", json!({ "name": "one" })), ("scan.delete", one.clone()), ("project.delete", all.clone())] {
                assert_eq!(rig.run(id, p, true).unwrap_err().kind, Kind::Conflict, "{id}");
            }
            assert_eq!(rig.seen(), before);
            busy(&mut rig.shared.lock(), false);
        }

        // Deleting says what goes and what stays, and waits for a yes.
        let asked = run("scan.delete", one.clone()).unwrap_err();
        assert!(asked.kind == Kind::Unsure && asked.why.contains("Left side") && asked.why.contains("stays") && scans.join("Bike/other/frames.bin").is_file(), "{}", asked.why);
        assert!(!run("scan.delete", json!({ "name": "one", "bytes": 8 })).unwrap_err().why.contains("stays"), "there is no other one");
        // The other one is gone since the person was told that it stays.
        assert!(rig.run("scan.delete", json!({ "name": "Bike/one", "bytes": 8, "copy_of": "two" }), true).unwrap_err().why.contains("Look at it again"));
        assert!(rig.run("project.delete", json!({ "project": "Bike", "scans": 3, "bytes": 24, "only_here": 1 }), true).unwrap_err().why.contains("Look at it again"));
        // It has grown since the person was asked.
        assert!(rig.run("scan.delete", json!({ "name": "Bike/one", "bytes": 7 }), true).unwrap_err().why.contains("Look at it again"));
        assert!(scans.join("Bike/one/frames.bin").is_file() && opened(&rig).as_deref() == Some("Bike/one"));
        rig.run("scan.delete", json!({ "name": "Bike/one", "bytes": 8, "copy_of": "one" }), true).unwrap();
        assert!(!scans.join("Bike/one").exists() && scans.join("one/frames.bin").is_file());
        assert!(opened(&rig).unwrap().starts_with("Bike/other"), "another one of the project is open then");
        rig.run("scan.delete", json!({ "name": "Bike/other (2)", "bytes": 8 }), true).unwrap();
        opened(&rig);
        let all = json!({ "project": "Bike", "scans": 1, "bytes": 8 });
        let asked = run("project.delete", all.clone()).unwrap_err();
        assert!(asked.kind == Kind::Unsure && asked.why.contains("the scan in it") && asked.why.contains("stays there"), "{}", asked.why);
        std::fs::write(scans.join("Bike/plan.txt"), "mine").unwrap();
        assert!(rig.run("project.delete", all.clone(), true).unwrap_err().why.contains("plan.txt"));
        assert!(scans.join("Bike/other/frames.bin").is_file() && opened(&rig).as_deref() == Some("Bike/other"));
        std::fs::remove_file(scans.join("Bike/plan.txt")).unwrap();
        assert!(rig.run("project.delete", json!({ "project": "Bike", "scans": 2, "bytes": 16 }), true).unwrap_err().why.contains("Look at it again"));
        assert!(scans.join("Bike/other/frames.bin").is_file());
        opened(&rig);
        rig.run("project.delete", all.clone(), true).unwrap();
        assert!(!scans.join("Bike").exists() && scans.join("one/frames.bin").is_file() && scans.join("other/frames.bin").is_file() && rig.shared.lock().joining.project.is_none());
        for (id, p) in [("scan.delete", json!({ "name": "../scans/one", "bytes": 8 })), ("project.delete", json!({ "project": "one", "scans": 1, "bytes": 8 })), ("project.delete", json!({ "project": "..", "scans": 1, "bytes": 8 })), ("scan.open", json!({ "name": "Bike/one" }))] {
            assert_eq!(rig.run(id, p, true).unwrap_err().kind, Kind::Missing, "{id}");
        }
    }

    #[test]
    fn a_comparison_is_told_only_when_sure_and_current() {
        let rig = Rig::new("compare");
        let run = |id: &str, p: Value| rig.run(id, p, true);
        let compare = |top: i32| {
            let mut s = rig.shared.lock();
            let basis = compare::Basis::of(&s.joining);
            s.joining.comparing = Some(compare::tests::compared(top, basis));
        };
        for id in ["compare.result", "compare.report"] {
            assert_eq!(run(id, json!({})).unwrap_err().hint, NOT_COMPARED_HINT);
        }
        assert_eq!(run("model.picture", json!({ "show": "distance" })).unwrap_err().kind, Kind::Conflict);
        assert_eq!(run("compare.open", json!({ "file": rig.folder.join("none.stl") })).unwrap_err().kind, Kind::Missing);

        // Not sure: no number leaves, but a picture of each way does.
        compare(20);
        let refused = run("compare.result", json!({})).unwrap_err();
        assert!(refused.why.contains("more than one way") && refused.hint.contains("compare.place") && run("compare.report", json!({})).is_err());
        assert!(run("compare.look", json!({ "at": "distance" })).is_err() && run("compare.look", json!({ "at": "way", "way": 9 })).is_err());
        assert_eq!(run("compare.look", json!({ "at": "way", "way": 1 })).unwrap()["look"], 1);
        let picture = run("model.picture", json!({ "show": "distance" })).unwrap();
        assert!(picture["look"] == 1 && picture["scale_mm"].is_null());
        assert_eq!(run("compare.place", json!({ "way": 9 })).unwrap_err().kind, Kind::Bad);
        run("compare.place", json!({ "way": 1 })).unwrap();
        assert!(matches!(rig.shared.lock().joining.tasks.pop_front(), Some(Task::Compare(Ask::Place(Told::Way(1))))));

        compare(32);
        let result = run("compare.result", json!({ "within_mm": 0.4 })).unwrap();
        assert!(result["within_mm"] == 0.4 && result["how"] == "shape" && (result["inside_mm"].as_f64().unwrap() + 1.0).abs() < 0.05);
        let picture = run("model.picture", json!({ "show": "distance", "from": "right" })).unwrap();
        assert!(picture["scale_mm"] == 2.0 && picture["look"] == "distance");
        assert_eq!(run("compare.place", json!({ "way": 0 })).unwrap_err().kind, Kind::Bad);
        // What was measured on the scan comes with it.
        run("shape.fit", json!({ "kind": "plane", "points": [[120, 121, 12]] })).unwrap();
        let saved = run("compare.report", json!({})).unwrap();
        assert!(String::from_utf8_lossy(&std::fs::read(saved["file"].as_str().unwrap()).unwrap()).contains("(Shapes)"));
        assert!(saved["file"].as_str().unwrap().ends_with("one compared.pdf") && std::fs::read(saved["file"].as_str().unwrap()).unwrap().starts_with(b"%PDF"));
        assert_eq!(run("compare.report", json!({ "path": saved["file"] })).unwrap_err().kind, Kind::Conflict);
        run("compare.report", json!({ "path": saved["file"], "overwrite": true })).unwrap();

        // It is drawn until something else is asked for, and not once the scan has changed.
        let drawn = || rig.shared.lock().drawn().unwrap().version;
        let colored = drawn();
        run("compare.look", json!({ "at": "nothing" })).unwrap();
        assert_ne!(drawn(), colored);
        run("compare.look", json!({ "at": "distance" })).unwrap();
        assert_eq!(drawn(), colored);
        rig.shared.lock().joining.finish.no_table ^= true;
        assert!(drawn() != colored && rig.seen()["scan"]["compare"]["current"] == false);
        for (id, p) in [("compare.result", json!({})), ("compare.report", json!({})), ("model.picture", json!({ "show": "distance" })), ("compare.place", json!({ "way": 0 }))] {
            assert_eq!(run(id, p).unwrap_err().hint, "compare.open", "{id}");
        }
        rig.shared.lock().joining.finish.no_table ^= true;
        assert_eq!(drawn(), colored);
        run("compare.close", json!({})).unwrap();
        assert!(rig.seen()["scan"]["compare"].is_null());
        compare(32);
        run("scan.new", json!({ "discard_unsaved": true })).unwrap();
        assert!(rig.shared.lock().joining.comparing.is_none());
    }

    #[test]
    fn a_model_goes_to_solidcraft_as_a_file_of_its_own() {
        let rig = Rig::new("cad");
        let scans = rig.folder.join("scans");
        let env = Env { shared: &rig.shared, scans: &scans, off: &never };
        let begun = Mutex::new(Vec::new());
        let start = |c: std::process::Command| {
            begun.lock().unwrap().push((c.get_program().to_owned(), c.get_args().map(PathBuf::from).collect::<Vec<_>>()));
            Ok(())
        };
        let program = || Some(PathBuf::from("C:/CAD/solidcraft.exe"));
        // Without the program nothing is written.
        let refused = to_solidcraft(&env, None, &start).unwrap_err();
        plain(&refused);
        assert!(refused.why.contains("not found") && !rig.folder.join("exports").exists());
        let first = to_solidcraft(&env, program(), &start).unwrap();
        let again = to_solidcraft(&env, program(), &start).unwrap();
        assert!(first["format"] == "stl" && first["file"] != again["file"], "{first} {again}");
        {
            let begun = begun.lock().unwrap();
            assert!(begun.len() == 2 && begun[0].0 == "C:/CAD/solidcraft.exe");
            assert_eq!(begun[0].1, [PathBuf::from(first["file"].as_str().unwrap())]);
            assert!(begun[0].1[0].is_absolute() && begun[0].1[0].parent() == Some(&*rig.folder.join("exports")));
        }
        // In mm and where it lies here: the same places as in the model.
        let stl = std::fs::read(first["file"].as_str().unwrap()).unwrap();
        let count = u32::from_le_bytes(stl[80..84].try_into().unwrap()) as usize;
        assert!(count == first["triangles"].as_u64().unwrap() as usize && stl.len() == 84 + 50 * count);
        let corner = |at: usize| -> [f32; 3] { std::array::from_fn(|k| f32::from_le_bytes(stl[at + 4 * k..][..4].try_into().unwrap())) };
        let in_file = (0..count).flat_map(|t| (0..3).map(move |c| 84 + 50 * t + 12 + 12 * c)).map(corner).fold([f32::MAX; 3], |l, p| std::array::from_fn(|k| l[k].min(p[k])));
        let m = rig.shared.filed("stl").unwrap();
        let used: std::collections::BTreeSet<u32> = m.mesh().triangles.iter().flatten().copied().collect();
        let here = used.iter().map(|i| m.level.apply(position(&m.mesh().corners[*i as usize], m.spacing))).fold([f64::MAX; 3], |l, p| std::array::from_fn(|k| l[k].min(p[k])));
        assert!((0..3).all(|k| (f64::from(in_file[k]) - here[k]).abs() < 0.01), "{in_file:?} {here:?}");
        // It cannot be started: that is said, and the file is there.
        let failed = to_solidcraft(&env, program(), &|_| Err(std::io::Error::other("no right to"))).unwrap_err();
        assert!(failed.why.contains("could not be started") && Path::new(&failed.hint).is_file());
    }

    #[test]
    fn photos_are_left_out_with_a_word_while_the_disk_lacks_some() {
        let rig = Rig::new("lacking");
        let dir = rig.folder.join("scans/one");
        frames::failed(&dir, frames::FRAMES, Some("the disk is full".into()));
        let glb = rig.run("model.export", json!({ "format": "glb" }), true).unwrap();
        let why = glb["without_photos"].as_str().unwrap();
        assert!(why.contains("not whole") && Path::new(glb["file"].as_str().unwrap()).is_file(), "{why}");
        let model = rig.shared.lock().joining.model.clone().unwrap();
        assert!(export::taken(&rig.shared, &dir, &model).err().is_some_and(|why| why.contains("not whole")));
        // Nor is a place told by frames that may have moved since.
        assert!(project::lay(&rig.folder.join("scans"), "one", Some(&project::Lies { pose: Pose::default(), how: "chosen".into(), to: None, overlap: 0.0, apart: 0.0, say: None })).is_err_and(|why| why.contains("not whole")));
        let told = rig.run("model.pack", json!({}), false).unwrap();
        assert!(told["photos"] == 0 && told["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("not whole")), "{told}");
        frames::forget(&dir);
    }

    #[test]
    fn a_mesh_the_disk_refused_is_not_left_unasked() {
        let rig = Rig::new("only-here");
        editing::tests::with_mesh(&rig);
        // A folder where the new file should be.
        std::fs::create_dir(rig.folder.join("scans/one/mesh.bin.new")).unwrap();
        rig.shared.lock().joining.editing = Editing::of_new(false);
        for (id, p) in [("scan.new", json!({})), ("project.new", json!({})), ("scan.open", json!({ "name": "one" }))] {
            let e = rig.run(id, p, false).unwrap_err();
            assert!(e.why.contains("does not take the mesh"), "{id}: {}", e.why);
        }
        rig.run("scan.new", json!({ "discard_unsaved": true }), true).unwrap();
    }

    #[test]
    fn a_model_without_photos_still_leaves_as_glb_and_3mf() {
        let rig = Rig::new("kinds");
        let glb = rig.run("model.export", json!({ "format": "glb" }), true).unwrap();
        assert!(glb["without_photos"].is_string() && glb["picture"].is_null() && glb["file"].as_str().unwrap().ends_with(".glb"), "{glb}");
        assert!(std::fs::read(glb["file"].as_str().unwrap()).unwrap().starts_with(b"glTF"));
        let print = rig.run("model.export", json!({ "format": "3mf" }), true).unwrap();
        assert!(print["open_edges"].is_u64() && std::fs::read(print["file"].as_str().unwrap()).unwrap().starts_with(b"PK"), "{print}");
        // Asked for by name they have to be there, and then nothing is written.
        for format in ["glb", "obj"] {
            let file = rig.folder.join(format!("asked.{format}"));
            let refused = rig.run("model.export", json!({ "format": format, "photos": true, "path": file }), true).unwrap_err();
            assert!(refused.kind == Kind::Conflict && !file.exists(), "{}", refused.why);
        }
        // A picture that is already there is not replaced unasked.
        let file = rig.folder.join("vase.obj");
        std::fs::write(rig.folder.join("vase.jpg"), "a photo of mine").unwrap();
        let refused = rig.run("model.export", json!({ "format": "obj", "photos": true, "path": file }), true).unwrap_err();
        let over = rig.run("model.export", json!({ "format": "obj", "photos": true, "path": file, "overwrite": true }), true).unwrap_err();
        assert!(over.why.contains("another name"), "{}", over.why);
        assert!(refused.why.contains("picture") && std::fs::read(rig.folder.join("vase.jpg")).unwrap() == b"a photo of mine");
    }

    /// Whoever adds a command that switches lights on or replaces something has to add it
    /// here, too.
    #[test]
    fn marked_commands_need_a_confirmation() {
        let of = |mark: Mark| COMMANDS.iter().filter(|c| c.mark == mark).map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(of(Mark::Lights), ["scanner.start", "scanner.color_light", "scan.start", "calibration.check", "calibration.guide"]);
        assert_eq!(of(Mark::Overwrites), ["scan.delete", "project.delete", "scan.back", "scan.refine"]);
        assert_eq!(of(Mark::Files), ["scan.join_all", "scan.import", "project.new", "project.save_file", "project.open_file", "scan.copy", "scan.join", "exstar.open", "exstar.save", "mesh.save_chosen", "model.save_section", "dimension.export", "model.export", "model.to_solidcraft", "model.pack", "compare.report", "calibration.sheet", "tags.sheet"]);
        let rig = Rig::new("marks");
        rig.shared.lock().joining.frames = 50;
        let file = rig.folder.join("a.ply");
        let sheet = rig.folder.join("a.pdf");
        let drawing = rig.folder.join("a.dxf");
        for f in [&file, &sheet, &drawing] {
            std::fs::write(f, "old").unwrap();
        }
        for (id, params) in [
            ("scanner.start", json!({})),
            ("scan.start", json!({})),
            ("scanner.color_light", json!({ "on": true })),
            ("scan.refine", json!({})),
            ("scan.back", json!({ "frames": 1 })),
            ("model.uncut", json!({ "all": true })),
            ("model.mesh", json!({ "lose_edits": true })),
            ("calibration.check", json!({})),
            ("calibration.guide", json!({ "with": "board" })),
            ("calibration.use", json!({ "which": "new" })),
            ("scan.new", json!({ "discard_unsaved": true })),
            ("scan.open", json!({ "name": "one", "discard_unsaved": true })),
            ("scan.join", json!({ "name": "one", "other": "two", "discard_unsaved": true })),
            ("exstar.open", json!({ "path": rig.folder, "discard_unsaved": true })),
            ("exstar.show", json!({ "path": rig.folder, "discard_unsaved": true })),
            ("model.export", json!({ "format": "ply", "path": file, "overwrite": true })),
            ("tags.sheet", json!({ "path": sheet, "overwrite": true })),
            ("project.save_file", json!({ "path": rig.folder.join(format!("a.{}", crate::packed::ENDING)), "overwrite": true })),
            ("model.save_section", json!({ "axis": "x", "at_mm": 110, "path": drawing, "overwrite": true })),
            ("mesh.save_chosen", json!({ "format": "ply", "path": file, "overwrite": true })),
            ("compare.report", json!({ "path": sheet, "overwrite": true })),
            ("outside.use", json!({ "on": true, "network": true })),
        ] {
            let before = rig.seen();
            assert!(find(id).unwrap().confirm().is_some(), "{id}");
            assert_eq!(rig.run(id, params.clone(), false).unwrap_err().kind, Kind::Unsure, "{id}");
            assert_eq!(rig.batch(json!([{ "id": "scan.pause" }, { "id": id, "params": params }]), false).unwrap_err().0, 1, "{id}");
            assert_eq!(rig.seen(), before, "{id}");
        }
        for f in [&file, &sheet, &drawing] {
            assert_eq!(std::fs::read(f).unwrap(), b"old");
        }
        // Off is always possible.
        rig.run("scanner.color_light", json!({ "on": false }), false).unwrap();
        rig.run("scanner.stop", json!({}), false).unwrap();
        for c in COMMANDS {
            let text = format!("{} {}", c.id, c.doc).to_lowercase();
            assert!(!["flash", "firmware", "reboot"].iter().any(|w| text.contains(w)), "{}", c.id);
            // The scanner's own calibration is not to be touched. These keep another one in a
            // file on this computer.
            assert!(!text.contains("calibration") || c.id.starts_with("calibration."), "{}", c.id);
        }
    }

    /// A value that fits, and with `full` all that can be given.
    fn sample(schema: &Value, full: bool) -> Value {
        if let Some(first) = schema["enum"].as_array().and_then(|all| all.iter().find(|v| !v.is_null())) {
            return first.clone();
        }
        let kinds: Vec<&str> = schema["type"].as_str().into_iter().chain(schema["type"].as_array().into_iter().flatten().filter_map(Value::as_str)).collect();
        let bound = |k: &str| schema[k].as_f64();
        let number = bound("minimum").unwrap_or(1.0f64.min(bound("maximum").unwrap_or(1.0)));
        match kinds.iter().find(|k| **k != "null") {
            Some(&"boolean") => json!(full),
            Some(&"integer") => json!(number.ceil() as i64),
            Some(&"number") => json!(number),
            Some(&"array") => json!(vec![sample(&schema["items"], full); schema["minItems"].as_u64().unwrap_or(1).max(1) as usize]),
            Some(&"object") => {
                let needed = |name: &String| schema["required"].as_array().is_some_and(|r| r.iter().any(|n| n == name));
                Value::Object(schema["properties"].as_object().into_iter().flatten().filter(|(name, _)| full || needed(name)).map(|(name, v)| (name.clone(), sample(v, full))).collect())
            }
            _ => json!("one"),
        }
    }

    /// What a command says of when it has to be confirmed is what it does, for every command there
    /// is: each is tried with what it needs, and with each of the things it can be given besides.
    #[test]
    fn every_command_says_when_it_has_to_be_confirmed() {
        let rig = Rig::new("confirmed");
        let scans = rig.folder.join("scans");
        for c in COMMANDS {
            let takes = (c.takes)();
            let refused = |p: &Value| {
                check(&takes, p, "").unwrap_or_else(|e| panic!("{}: {e}, with {p}", c.id));
                let asked = |sure: bool| c.accept(&scans, p, sure).is_err_and(|e| e.kind == Kind::Unsure);
                assert!(!asked(true), "{} is refused though it was confirmed, with {p}", c.id);
                // Without the scan that is meant it can be refused for that.
                asked(false) || c.unsure(p)
            };
            let (said, least) = (c.confirm().unwrap_or("never"), sample(&takes, false));
            let always = refused(&least);
            assert!(said != "never" || !always, "{} has to be confirmed and does not say so", c.id);
            assert_eq!(said == "always", always && c.id != "calibration.use", "{}: {said}", c.id);
            let mut found = always;
            for (name, schema) in takes["properties"].as_object().into_iter().flatten().filter(|_| !always) {
                let values = match schema["enum"].as_array() {
                    Some(all) => all.clone(),
                    None if schema["type"] == "boolean" => vec![json!(true), json!(false)],
                    None => vec![sample(schema, false), sample(schema, true)],
                };
                for value in values {
                    let mut p = least.clone();
                    p[name] = value;
                    if refused(&p) {
                        assert!(said.split(' ').any(|w| w == name), "{} says \"{said}\", and is refused with {p}", c.id);
                        found = true;
                    }
                }
            }
            // Some things only count together.
            let all = refused(&sample(&takes, true));
            assert!(said != "never" || !all, "{} has to be confirmed with everything it takes, and does not say so", c.id);
            assert_eq!(said != "never", found || all, "{} says \"{said}\", and is never refused", c.id);
        }
        assert_eq!(find("calibration.use").unwrap().confirm(), Some("unless which is factory"));
        assert!(!find("calibration.use").unwrap().unsure(&json!({ "which": "factory" })));
    }

    /// All that choosing a calibration does is to write a file beside the scans, and the one
    /// read from the scanner stays there to go back to.
    #[test]
    fn a_calibration_is_only_kept_on_this_computer() {
        let rig = Rig::new("calibration");
        let own = calibrate::to_json(&calibrate::tests::factory());
        for sent in [json!({ "which": "new" }), json!({ "which": "made", "number": 0 })] {
            assert_eq!(rig.run("calibration.use", sent, true).unwrap_err().kind, Kind::Conflict);
        }
        // Going back never needs a confirmation.
        assert_eq!(rig.run("calibration.use", json!({ "which": "factory" }), false).unwrap()["used"], Value::Null);
        assert!(rig.folder.join("calibration-T1.json").is_file());
        let s = rig.shared.lock();
        assert!(!s.wanted && calibrate::to_json(s.desk.store.as_ref().unwrap().current()) == own);
    }

    #[test]
    fn refusals_are_for_people_and_for_agents() {
        let rig = Rig::new("words");
        let said = |id: &str, params: Value| {
            let e = rig.run(id, params, true).unwrap_err();
            (e.why.clone(), e.told())
        };
        let (why, told) = said("scan.range", json!({ "near_mm": 600, "far_mm": 200 }));
        assert_eq!((why.as_str(), told.as_str()), ("Nearest must be less than farthest", "Nearest must be less than farthest. near_mm must be less than far_mm"));
        let (why, told) = said("scan.range", json!({ "near_mm": 0, "far_mm": 5000 }));
        assert_eq!((why.as_str(), told.as_str()), ("Farthest must be from 0 to 1000", "Farthest must be from 0 to 1000. scan.range: far_mm must be from 0 to 1000"));
        assert_eq!(said("scan.range", json!({ "near_mm": null, "far_mm": 5 })).0, "Nearest must be a number");
        assert_eq!(said("scan.copy", json!({ "name": "one", "to": "one" })).0, "There is a scan or folder with this name already. Choose another");
        let (why, told) = said("scan.fly", json!({}));
        assert!(!why.contains("fly") && told.contains("scan.fly"), "{told}");
        let (_, e) = rig.batch(json!([{ "id": "scan.pause" }, { "id": "scan.open", "params": { "name": "no" } }]), true).unwrap_err();
        assert_eq!(e.told(), "This scan is not there. scan.list gives the names");
    }

    #[test]
    fn lights_need_someone_who_watches() {
        let rig = Rig::new("watch");
        rig.shared.lock().viewer_seen = None;
        for id in ["scanner.start", "scan.start"] {
            assert!(rig.run(id, json!({}), true).unwrap_err().why.contains("someone watches"));
        }
        assert!(!rig.shared.lock().wanted);
        rig.shared.lock().viewer_seen = Some(Instant::now() + Duration::from_secs(3600));
        rig.shared.lock().scanner = false;
        assert_eq!(rig.run("scan.start", json!({}), true).unwrap_err().why, "No scanner is connected");
    }

    /// The pictures are taken, and the lights would only be in the way.
    #[test]
    fn lights_stay_off_while_a_calibration_is_worked_out() {
        let rig = Rig::new("working");
        rig.run("calibration.guide", json!({ "with": "board" }), true).unwrap();
        calibrate::tests::enough(&mut rig.shared.lock());
        rig.run("calibration.finish", json!({}), false).unwrap();
        for id in ["scanner.start", "scan.start"] {
            assert!(rig.run(id, json!({}), true).unwrap_err().why.contains("worked out"), "{id}");
        }
        let mut s = rig.shared.lock();
        s.scan();
        assert!(s.desk.working() && !s.wanted && !s.joining.on);
        drop(s);
        rig.run("calibration.stop", json!({}), false).unwrap();
        rig.run("scanner.start", json!({}), true).unwrap();
    }

    #[test]
    fn a_tick_counts_for_this_scan_and_new_ones() {
        let rig = Rig::new("ticks");
        // The open scan came with others than new ones look for.
        rig.shared.lock().joining.markers = crate::markers::Ticked::from_json(&json!(["tags-50"])).unwrap();
        assert_eq!(rig.run("markers.tick", json!({ "kind": "dots-3", "on": true }), false).unwrap(), json!({ "on": ["dots-3", "tags-50"] }));
        assert_eq!(rig.shared.lock().markers.json(), json!(["dots-3", "dots-6", "tags-20"]));
        rig.run("scan.new", json!({ "discard_unsaved": true }), true).unwrap();
        assert_eq!(rig.seen()["scan"]["markers"], json!(["dots-3", "dots-6", "tags-20"]));
    }

    #[test]
    fn a_batch_is_done_as_a_whole_or_not_at_all() {
        let rig = Rig::new("batch");
        let before = rig.seen();
        // Good parameters, but the last step is refused while it runs.
        let steps = json!([
            { "id": "scanner.brightness", "params": { "steps": 2 } },
            { "id": "model.holes", "params": { "fill": "all" } },
            { "id": "markers.tick", "params": { "kind": "tags-30", "on": true } },
            { "id": "scan.new" },
            { "id": "scanner.start" },
            { "id": "scan.refine" },
        ]);
        let (step, e) = rig.batch(steps, true).unwrap_err();
        assert_eq!((step, e.kind), (5, Kind::Conflict));
        assert_eq!(rig.seen(), before);
        assert_eq!(rig.shared.lock().markers, Default::default());
        assert!(rig.shared.lock().joining.model.is_some() && !rig.shared.lock().wanted);
        // Wrong parameters anywhere, unknown commands, and what takes its time.
        for (last, kind) in [(json!({ "id": "scan.detail", "params": { "mm": 99 } }), Kind::Bad), (json!({ "id": "scan.fly" }), Kind::Missing), (json!({ "id": "model.export", "params": { "format": "ply" } }), Kind::Bad), (json!({ "command": "scan.new" }), Kind::Bad)] {
            let (step, e) = rig.batch(json!([{ "id": "scan.new" }, last]), true).unwrap_err();
            assert_eq!((step, e.kind), (1, kind));
            assert_eq!(rig.seen(), before);
        }
        let done = rig.batch(json!([{ "id": "scan.detail", "params": { "mm": 2.0 } }, { "id": "model.holes", "params": { "fill": "all" } }]), false).unwrap();
        assert_eq!(done, json!([{ "next_mm": 2.0, "now_mm": 0.5 }, { "fill": "all" }]));
    }

    #[test]
    fn what_would_be_lost_is_refused() {
        let rig = Rig::new("lost");
        rig.shared.lock().joining.saved = None;
        assert!(rig.run("scan.new", json!({}), true).unwrap_err().why.contains("would be lost"));
        assert!(rig.run("scan.open", json!({ "name": "one" }), true).is_err());
        assert_eq!(rig.shared.lock().joining.frames, 1);
        rig.run("scan.open", json!({ "name": "one", "discard_unsaved": true }), true).unwrap();
        // Its own settings will come with it.
        assert!(rig.run("model.holes", json!({ "fill": "all" }), true).unwrap_err().why.contains("being opened"));
        assert!(rig.run("model.export", json!({ "format": "ply" }), true).unwrap_err().why.contains("still working"));
        rig.run("scan.copy", json!({ "name": "one", "to": "comb" }), true).unwrap();
        for to in ["../out", "a/b", "", " ", "x:y", "..", "nul?", "NUL", "com1.x"] {
            assert_eq!(rig.run("scan.copy", json!({ "name": "one", "to": to }), true).unwrap_err().kind, Kind::Bad, "{to}");
        }
        assert_eq!(rig.run("scan.copy", json!({ "name": "one", "to": "one" }), true).unwrap_err().kind, Kind::Conflict);
    }

    #[test]
    fn projects_of_exstar_are_only_read_and_never_replaced() {
        let rig = Rig::new("exstar");
        let theirs = rig.folder.join("EXStar/Mine");
        std::fs::create_dir_all(&theirs).unwrap();
        let ask = |id: &str, path: &Path| rig.run(id, json!({ "path": path }), true).unwrap_err();
        assert_eq!(ask("exstar.open", &rig.folder.join("nothing")).kind, Kind::Missing);
        assert!(ask("exstar.show", &theirs).why.contains("no EXStar project"));
        assert!(ask("exstar.open", &rig.folder.join("scans/one/frames.bin")).why.contains("not an EXStar project"));
        assert_eq!(ask("exstar.save", &rig.folder.join("scans")).kind, Kind::Conflict);
        // Beside EXStar's own projects is fine.
        find("exstar.save").unwrap().accept(&rig.folder.join("scans"), &json!({ "path": theirs.join("new") }), false).unwrap();
        assert_eq!(ask("exstar.save", &rig.folder.join("no/new")).kind, Kind::Missing);
        let new = rig.folder.join("new");
        let store = rig.shared.lock().desk.store.take();
        assert_eq!(ask("exstar.save", &new).why, exstar::NO_CALIBRATION);
        rig.shared.lock().desk.store = store;
        assert!(!rig.shared.lock().joining.busy() && !new.exists());
        // It cannot be lost by opening one either.
        std::fs::write(theirs.join("a.sln_E10_ir"), "").unwrap();
        rig.shared.lock().joining.saved = None;
        assert!(ask("exstar.show", &theirs).why.contains("would be lost"));
        // A finished model of theirs stays as it is, and new settings would do nothing.
        let mut model = crate::picture::tests::plate();
        model.frames = 0;
        (rig.shared.lock().joining.frames, rig.shared.lock().joining.model) = (0, Some(Arc::new(model)));
        for (id, params) in [("model.holes", json!({ "fill": "all" })), ("model.table", json!({ "hide": true })), ("model.result", json!({ "as": "points" })), ("model.cut", json!({ "outline": [[0, 0], [1, 0], [1, 1]], "view": vec![1.0; 16] }))] {
            assert_eq!(rig.run(id, params, true).unwrap_err().hint, "exstar.open", "{id}");
        }
        let judged = rig.run("model.check", json!({}), true).unwrap();
        check(&(find("model.check").unwrap().gives)(), &judged, "").unwrap();
        assert!(judged["seen"].is_null());
        rig.run("model.export", json!({ "format": "ply" }), true).unwrap();
        // The person's view turns to a side or a spot, each time anew.
        assert!(rig.seen()["view"].is_null());
        let seen = rig.shared.lock().viewer_seen.take();
        assert_eq!(rig.run("window.view", json!({}), true).unwrap()["watched"], false);
        rig.shared.lock().viewer_seen = seen;
        assert_eq!(rig.run("window.view", json!({ "from": "right", "centre": [1, 2, 3], "width_mm": 20 }), true).unwrap()["watched"], true);
        assert_eq!(rig.seen()["view"], json!({ "count": 2, "yaw": 90.0, "pitch": 0.0, "centre": [1, 2, 3], "width_mm": 20 }));
        for wrong in [json!({ "width_mm": 20 }), json!({ "from": "top", "yaw": 3 })] {
            assert_eq!(rig.run("window.view", wrong, true).unwrap_err().kind, Kind::Bad);
        }
        // Scanning begins a new scan, and nothing drawn on that model gets into it.
        let picture = rig.run("model.picture", json!({ "from": "top" }), true).unwrap()["picture"].clone();
        rig.run("scan.start", json!({}), true).unwrap();
        assert_eq!(rig.run("window.view", json!({}), true).unwrap_err().hint, "scan.pause");
        let mut model = crate::picture::tests::plate();
        model.version = 8;
        {
            let mut s = rig.shared.lock();
            (s.joining.frames, s.joining.model) = (1, Some(Arc::new(model)));
        }
        assert!(rig.run("model.cut", json!({ "picture": picture, "outline": [[10, 10], [20, 10], [20, 20]] }), true).unwrap_err().hint.contains("another scan"));
    }

    #[test]
    fn a_mesh_is_made_shown_and_saved_while_it_is_current() {
        let rig = Rig::new("mesh");
        let plate = crate::picture::tests::plate;
        let count = plate().mesh().triangles.len();
        // The scan is points, as new ones are.
        let mut points = Model::of(Mesh { corners: plate().mesh().corners.clone(), triangles: Vec::new() }, 1.0);
        (points.version, points.frames) = (7, 1);
        {
            let mut s = rig.shared.lock();
            s.joining.finish.points = true;
            points.finish = s.joining.finish.clone();
            s.joining.model = Some(Arc::new(points));
        }
        let export = |format: &str| rig.run("model.export", json!({ "format": format }), true);
        assert_eq!(rig.run("model.result", json!({ "as": "mesh" }), true).unwrap_err().hint, "model.mesh");
        assert!(!rig.seen()["scan"]["saves"].as_array().unwrap().contains(&json!("stl")));
        assert!(export("stl").unwrap_err().hint.starts_with("model.mesh"));
        assert_eq!(export("ply").unwrap()["triangles"], 0);

        // Asked for: the lights go off and it waits for its turn, one at a time.
        rig.shared.lock().wanted = true;
        rig.shared.lock().joining.report = Some(crate::refine::Report { frames: 1, found: 0, before: (0.5, 0.9), after: (0.4, 0.9) });
        rig.run("model.mesh", json!({ "detail_mm": null, "holes": "all" }), false).unwrap();
        assert!(matches!(rig.shared.lock().joining.tasks.pop_front(), Some(Task::Mesh(Make { detail: None, kind: crate::make::Kind::Filled, .. }))));
        // Every setting arrives, and the two that say how many triangles there are exclude each other.
        rig.run("model.mesh", json!({ "smooth": "strong", "within_mm": 0.05, "closed": true }), false).unwrap();
        assert!(matches!(rig.shared.lock().joining.tasks.pop_front(), Some(Task::Mesh(Make { smooth: Smooth::Strong, within: Some(0.05), triangles: None, kind: crate::make::Kind::Watertight, .. }))));
        let both = rig.run("model.mesh", json!({ "triangles": 5000, "within_mm": 0.05 }), false).unwrap_err();
        assert!(both.kind == Kind::Bad && both.hint.contains("not both") && rig.shared.lock().joining.tasks.is_empty());
        assert!(!rig.shared.lock().wanted && rig.shared.lock().joining.report.is_some());

        let mut mesh = plate();
        mesh.version = 9;
        {
            let mut s = rig.shared.lock();
            (s.joining.made, s.joining.fits, s.joining.show_mesh) = (Some(Arc::new(crate::make::Made::test(mesh))), true, true);
        }
        let looked = |id: &str| {
            let v = rig.run(id, json!({}), true).unwrap();
            (v["version"].as_u64().unwrap(), v["ready"] == true)
        };
        assert_eq!((looked("model.picture"), looked("model.check")), ((9, true), (9, true)));
        rig.run("model.result", json!({ "as": "points" }), true).unwrap();
        assert_eq!(looked("model.picture").0, 7);
        // Files have the mesh all the same, and points alone are always those scanned.
        for (format, triangles) in [("stl", count), ("ply", count), ("obj", count), ("asc", 0)] {
            let saved = export(format).unwrap();
            assert!(saved["triangles"] == triangles && saved["ready"] == true, "{format}: {saved}");
        }
        rig.run("model.result", json!({ "as": "mesh" }), true).unwrap();
        let seen = rig.seen();
        assert!(["stl", "3mf"].iter().all(|k| seen["scan"]["saves"].as_array().unwrap().contains(&json!(k))));
        assert_eq!((&seen["scan"]["mesh"]["shown"], &seen["scan"]["mesh"]["settings"]), (&json!(true), &seen["scan"]["make"]));

        // Something was cut away since.
        let picture = rig.run("model.picture", json!({ "from": "top" }), true).unwrap()["picture"].clone();
        rig.run("model.cut", json!({ "picture": picture, "outline": [[10, 10], [20, 10], [20, 20]] }), true).unwrap();
        assert!(rig.seen()["scan"]["mesh"]["current"] == false && looked("model.picture").0 == 7);
        assert_eq!(rig.run("model.result", json!({ "as": "mesh" }), true).unwrap_err().hint, "model.mesh");
        rig.run("model.uncut", json!({}), true).unwrap();
        assert_eq!(looked("model.picture"), (9, true));
        // Pictures of it do not go with the next scan, although it is newer than the points.
        let picture = rig.run("model.picture", json!({ "from": "top" }), true).unwrap()["picture"].clone();
        rig.run("scan.new", json!({ "discard_unsaved": true }), true).unwrap();
        assert!(!rig.shared.lock().joining.stands(9));
        rig.run("model.cut", json!({ "picture": picture, "outline": [[10, 10], [20, 10], [20, 20]] }), true).unwrap_err();
    }

    #[test]
    fn pictures_of_another_scan_are_refused() {
        let rig = Rig::new("another");
        let picture = rig.run("model.picture", json!({ "from": "top" }), true).unwrap()["picture"].clone();
        let cut = json!({ "picture": picture, "outline": [[10, 10], [20, 10], [20, 20]] });
        let measure = json!({ "picture": picture, "pixels": [[440, 350], [460, 350]] });
        assert_eq!(rig.run("model.measure", measure.clone(), true).unwrap()["ready"], true);
        rig.run("model.cut", cut.clone(), true).unwrap();
        rig.run("scan.new", json!({}), true).unwrap();
        // The next scan has a model by now, too.
        let mut model = crate::picture::tests::plate();
        model.version = 8;
        rig.shared.lock().joining.model = Some(Arc::new(model));
        rig.shared.lock().joining.finish.points = false;
        assert!(rig.run("model.cut", cut, true).unwrap_err().hint.contains("another scan"));
        assert!(rig.run("model.measure", measure, true).unwrap_err().hint.contains("another scan"));
        assert!(rig.shared.lock().joining.finish.cuts.len() < 2);
    }

    #[test]
    fn saving_twice_at_once_makes_two_files() {
        let rig = Rig::new("twice");
        let save = || rig.run("model.export", json!({ "format": "ply" }), true).unwrap()["file"].clone();
        let files: Vec<_> = std::thread::scope(|scope| (0..4).map(|_| scope.spawn(save)).collect::<Vec<_>>().into_iter().map(|t| t.join().unwrap()).collect());
        assert_eq!(files.iter().map(Value::to_string).collect::<std::collections::HashSet<_>>().len(), 4);
        assert_eq!(std::fs::read_dir(rig.folder.join("exports")).unwrap().count(), 4);
    }

    #[test]
    fn models_are_saved_only_as_models() {
        let rig = Rig::new("export");
        let path = |name: &str| rig.folder.join(name).to_string_lossy().into_owned();
        let save = |path: &str, over: bool| rig.run("model.export", json!({ "format": "ply", "path": path, "overwrite": over }), true);
        save(&path("a.PLY"), false).unwrap();
        assert_eq!(save(&path("a.ply"), false).unwrap_err().kind, Kind::Conflict);
        save(&path("a.ply"), true).unwrap();
        for bad in ["a.ply", "//server/share/a.ply", "\\\\server\\share\\a.ply", "\\\\?\\UNC\\server\\share\\a.ply", &path("scans/one/frames.bin"), &path("b.stl"), &path("no/a.ply"), &path("frames.bin:a.ply"), &path("nul.ply")] {
            assert!(save(bad, true).is_err(), "{bad}");
        }
        assert_eq!(std::fs::read(rig.folder.join("scans/one/frames.bin")).unwrap(), b"EINFRM01");
        // An old model is not saved in place of the one that was asked for.
        rig.shared.lock().joining.finish.points = true;
        rig.shared.lock().quit = true;
        assert!(save(&path("c.ply"), false).unwrap_err().why.contains("being built"));
    }

    #[test]
    fn waiting_ends_early_when_there_is_nothing_to_wait_for() {
        let rig = Rig::new("wait");
        let wait = |p: Value| rig.run("state.wait", p, true).unwrap();
        assert_eq!(wait(json!({ "for": "frames", "frames": 1 }))["done"], true);
        assert_eq!(wait(json!({ "for": "lights_on" }))["done"], false);
        assert_eq!(wait(json!({ "for": "frames", "frames": 9, "timeout_s": 0.1 }))["why"], "the time is up, and scanning is not on");
        assert_eq!(rig.run("state.wait", json!({ "for": "frames" }), true).unwrap_err().kind, Kind::Bad);
        rig.shared.lock().joining.on = true;
        assert_eq!(rig.run("state.wait", json!({ "for": "ready" }), true).unwrap_err().kind, Kind::Conflict);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| wait(json!({ "for": "frames", "frames": 9 })));
            // On a busy computer the other thread is there late, and has not seen that scanning was on.
            while !waiting.is_finished() {
                rig.shared.update(|s| s.joining.on = true);
                std::thread::sleep(Duration::from_millis(200));
                rig.run("scan.pause", json!({}), true).unwrap();
                std::thread::sleep(Duration::from_millis(200));
            }
            assert_eq!(waiting.join().unwrap()["why"], "scanning stopped");
        });
        rig.shared.lock().joining.on = true;
        rig.shared.lock().joining.still = true;
        let lies = wait(json!({ "for": "frames", "frames": 9 }));
        assert!(lies["why"].as_str().unwrap().contains("picks it up") && lies["waited_s"].as_f64().unwrap() < 40.0, "{lies}");
        rig.shared.lock().joining.still = false;
        rig.shared.lock().joining.problem = Some("Lost".into());
        let lost = wait(json!({ "for": "frames", "frames": 9 }));
        assert!(lost["why"].as_str().unwrap().contains("Lost") && lost["waited_s"].as_f64().unwrap() < 40.0, "{lost}");
    }
}
