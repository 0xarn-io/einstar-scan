//! From the scan to a finished mesh in one press: a list of steps to tick, then each of them in
//! its order, through the same commands an agent uses, and then what came out.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::Ui;
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, Segments, StatusTone};

use crate::make::{self, Settings};
use crate::report::{self, Mark};
use crate::status::{count, scan_title, size, Do, Status};
use crate::themes;
use crate::{edit, Host};

/// The steps, in the order they are done in. The skill for agents tells the same order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Refine,
    Table,
    Pieces,
    Mesh,
    Check,
    Save,
}

const STEPS: [(Step, &str, &str); 6] = [
    (Step::Refine, "Refine", "Refining"),
    (Step::Table, "Hide the table", "Hiding the table"),
    (Step::Pieces, "Delete small pieces", "Looking for small pieces"),
    (Step::Mesh, "Make the mesh", "Making the mesh"),
    (Step::Check, "Check the mesh", "Checking the mesh"),
    (Step::Save, "Save a file", "Saving the file"),
];
/// What lies apart and is smaller than this, in mm, is deleted; as usual for Small Pieces.
const SMALL: f64 = 5.0;
/// Refining takes about so long for each frame, in seconds.
const EACH: f64 = 0.04;
const KINDS: [(&str, &str); 3] = [("3mf", "3MF"), ("stl", "STL"), ("ply", "PLY")];
const STOPPED: &str = "Stopped";
const OTHER: &str = "Another scan was opened meanwhile";

/// How a step ended.
#[derive(Clone, Debug, PartialEq)]
struct End {
    mark: Mark,
    say: String,
    /// So many cuts there were after it, when the last of them can be taken back.
    cut: Option<u64>,
}

enum News {
    Begun(Step),
    Done(Step, End),
    Over,
}

/// What is under way, or what came of it.
struct Run {
    steps: Vec<Step>,
    now: Option<Step>,
    ends: Vec<(Step, End)>,
    over: bool,
    stop: Arc<AtomicBool>,
    news: Receiver<News>,
}

#[derive(Default)]
pub struct Finish {
    ticks: [bool; 6],
    kind: usize,
    /// The scan the ticks are for.
    of: Option<(u64, String)>,
    /// Edits of its mesh could not be read when the ticks were set, which the list says.
    unread: bool,
    /// The mesh had edits, read or not, when the ticks were set: then making it anew is not ticked
    /// until someone ticks it beside the words that the edits go.
    edited: bool,
    run: Option<Run>,
}

pub enum Press {
    Go,
    Stop,
    /// The small pieces come back.
    Uncut,
    /// Back to the list.
    Again,
    Leave,
}

/// Whether there is something in it to do for this scan.
fn possible(step: Step, s: &Status) -> bool {
    match step {
        Step::Refine => s.can(Do::Refine),
        Step::Table => s.scan.table && !s.scan.no_table,
        Step::Mesh => s.scan.make.is_some(),
        Step::Pieces | Step::Check | Step::Save => true,
    }
}

/// One line on what it does to this scan.
fn about(step: Step, s: &Status) -> String {
    match step {
        Step::Refine if s.scan.frames < 3 => "There are too few frames to refine.".into(),
        Step::Refine => {
            let minutes = (s.scan.frames as f64 * EACH / 60.0).ceil();
            let time = if minutes <= 1.0 { "less than a minute".into() } else { format!("about {minutes:.0} minutes") };
            let room = s.scan.saved.as_ref().map_or(String::new(), |s| format!(" ({})", size(s.1)));
            format!("Finds better places for all frames, in {time}. The scan as it is now is kept as a copy{room}.")
        }
        Step::Table if s.scan.no_table => "It is hidden already.".into(),
        Step::Table if !s.scan.table => "No table was found under this scan.".into(),
        Step::Table => "Leaves out the flat surface the object stands on.".into(),
        Step::Pieces => format!("What lies apart and is smaller than {SMALL} mm. Undo Cut brings it back."),
        Step::Mesh if s.scan.unread.is_some() => "Your edits of the mesh could not be read. Opening the scan again may help. Making the mesh again loses them.".into(),
        Step::Mesh => match edits(s) {
            0 => "One clean surface of all that was scanned.".into(),
            n => format!("You edited the mesh there is. Making it again loses {n} step{}.", if n == 1 { "" } else { "s" }),
        },
        Step::Check => "Looks for holes and bad spots that are left.".into(),
        Step::Save => "Into the folder exports.".into(),
    }
}

/// What does the steps, on a thread of its own.
struct Work {
    host: Arc<dyn Host>,
    name: String,
    settings: Settings,
    kind: &'static str,
    stop: Arc<AtomicBool>,
}

fn good(say: String) -> Result<End, String> {
    Ok(End { mark: Mark::Good, say, cut: None })
}

impl Work {
    fn ask(&self, id: &str, with: Value) -> Result<Value, String> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(STOPPED.into());
        }
        self.host.command(id, &with)
    }

    /// Waits until what was begun is done.
    fn ready(&self) -> Result<Status, String> {
        loop {
            let v = self.ask("state.wait", json!({ "for": "ready", "timeout_s": 5 }))?;
            let s = Status::read(&v["state"]);
            if s.scan.saved.as_ref().is_none_or(|s| s.0 != self.name) {
                return Err(OTHER.into());
            }
            if v["done"] == true {
                // It may have been stopped just now, and then is done, too.
                return if self.stop.load(Ordering::SeqCst) { Err(STOPPED.into()) } else { Ok(s) };
            }
        }
    }

    /// Keeps the scan as it is under another name.
    fn copy(&self) -> Result<String, String> {
        let own = self.name.rsplit('/').next().unwrap_or_default();
        let mut tried = 1;
        loop {
            let to = if tried == 1 { format!("{own} as scanned") } else { format!("{own} as scanned {tried}") };
            match self.ask("scan.copy", json!({ "name": self.name, "to": to })) {
                Ok(_) => return Ok(to),
                Err(why) if why.contains("already") && tried < 20 => tried += 1,
                Err(why) => return Err(why),
            }
        }
    }

    fn step(&self, step: Step) -> Result<End, String> {
        // Nor must anything be done to a scan that was opened after the step before.
        let before = self.ready()?;
        match step {
            Step::Refine => {
                let copy = self.copy().map_err(|why| if why == STOPPED { why } else { format!("No copy could be kept, so it was left as it is. {why}") })?;
                let copy = scan_title(&copy).0;
                // It takes room, so nobody should have to find it by chance.
                let stays = |why| format!("{why}. The copy stays: \u{201c}{copy}\u{201d}");
                self.ask("scan.refine", json!({})).map_err(stays)?;
                let s = self.ready().map_err(stays)?;
                let Some(r) = s.scan.refined else { return Err(stays(s.message.unwrap_or("It could not be refined. The scan is as it was".into()))) };
                let found = if r.found > 0 { format!(", and {} lost frames found their place", r.found) } else { String::new() };
                good(format!("What was seen from different places lies {:.2} mm apart, {:.2} mm before{found}. The scan as it was: \u{201c}{}\u{201d}", r.after, r.before, copy))
            }
            Step::Table => {
                // A flat side of the object can be taken for the table. Nothing much is under a real one.
                let all = self.ask("model.check", json!({}))?;
                let over = |k: usize| all["over_table_mm"][k].as_f64().unwrap_or(0.0);
                if -over(0) > over(1) {
                    return Ok(End { mark: Mark::Look, say: "Left as it is. More lies under it than on it, so it may be a side of the object. Hide Table hides it all the same".into(), cut: None });
                }
                self.ask("model.table", json!({ "hide": true }))?;
                self.ready()?;
                good("It is left out".into())
            }
            Step::Pieces => {
                let pieces = self.ask("model.stray", json!({ "mm": SMALL }))?["pieces"].as_u64().unwrap_or(0);
                if pieces == 0 {
                    self.ask("model.stray", json!({ "hide": true }))?;
                    return good("There were none".into());
                }
                let points = self.ask("model.delete_stray", json!({}))?["points"].as_u64().unwrap_or(0);
                let cuts = self.ready()?.scan.cuts;
                let some = |n: u64, one: &str| if n == 1 { format!("1 {one}") } else { format!("{} {one}s", count(n)) };
                Ok(End { mark: Mark::Good, say: format!("{} with {} deleted", some(pieces, "piece"), some(points, "point")), cut: Some(cuts) })
            }
            Step::Mesh => {
                self.ask("model.mesh", Value::Object(self.settings.clone()))?;
                let s = self.ready()?;
                let Some(mesh) = s.scan.mesh.as_ref().filter(|m| m.current) else { return Err(s.message.unwrap_or("No mesh came out of it".into())) };
                let said = format!("{} triangles", count(mesh.triangles));
                let bad = s.meant() == Mark::Bad;
                // What was left out of it, or filled, is for a person to know.
                Ok(match s.message.filter(|m| before.message.as_ref() != Some(m)) {
                    Some(more) => End { mark: if bad { Mark::Bad } else { Mark::Look }, say: format!("{said}. {more}"), cut: None },
                    None => End { mark: Mark::Good, say: said, cut: None },
                })
            }
            Step::Check => {
                let v = self.ask("mesh.problems", json!({ "most": 0 }))?;
                let some = |k: &str, one: &str, more: &str| match v[k].as_u64().unwrap_or(0) {
                    0 => None,
                    1 => Some(format!("1 {one}")),
                    n => Some(format!("{} {more}", count(n))),
                };
                let all: Vec<String> = [some("holes", "hole", "holes"), some("bad", "bad spot", "bad spots"), some("loose", "loose bit", "loose bits")].into_iter().flatten().collect();
                match all.is_empty() {
                    true => good("No holes and no bad spots".into()),
                    false => Ok(End { mark: Mark::Look, say: format!("{} left. To look at it and measure it, that does no harm. To print it, press Make Printable in the tab DFM. The tab Edit shows where they are", all.join(", ")), cut: None }),
                }
            }
            Step::Save => {
                let v = self.ask("model.export", json!({ "format": self.kind }))?;
                good(format!("Saved {}", v["file"].as_str().unwrap_or("the file")))
            }
        }
    }

    /// All of them. Without a mesh there is nothing to check or to save.
    fn all(&self, steps: &[Step], out: &Sender<News>, seen: &dyn Fn()) {
        for &step in steps {
            _ = out.send(News::Begun(step));
            seen();
            let end = self.step(step);
            let ends = matches!(&end, Err(why) if why.starts_with(STOPPED) || why.starts_with(OTHER) || step == Step::Mesh);
            let end = end.unwrap_or_else(|why| End { mark: if why.starts_with(STOPPED) { Mark::Unknown } else { Mark::Bad }, say: why, cut: None });
            _ = out.send(News::Done(step, end));
            if ends {
                break;
            }
        }
        _ = out.send(News::Over);
        seen();
    }
}

/// How many edits the mesh there is has. The state tells them also when the mesh is out of date, as after a
/// cut: the engine counts them then, too, and would refuse to make the mesh anew.
fn edits(s: &Status) -> u64 {
    s.scan.edits.max(s.scan.edit.as_ref().map_or(0, |e| e.done))
}

impl Finish {
    pub fn runs(&self) -> bool {
        self.run.as_ref().is_some_and(|r| !r.over)
    }

    /// What is heard from the steps. True when the last one has just ended.
    pub fn follow(&mut self, status: &Status) -> bool {
        let mut ended = false;
        if let Some(run) = &mut self.run {
            while let Ok(news) = run.news.try_recv() {
                match news {
                    News::Begun(step) => run.now = Some(step),
                    News::Done(step, end) => run.ends.push((step, end)),
                    News::Over => (run.now, run.over, ended) = (None, true, true),
                }
            }
        }
        // Another scan has other needs.
        let of = status.scan.saved.as_ref().map(|s| (status.scan.start, s.0.clone()));
        if !self.runs() && !ended && self.of.as_ref().map(|o| &o.1) != of.as_ref().map(|o| &o.1) {
            (self.of, self.run) = (of, None);
            self.tick(status);
        } else if self.run.is_none() && (self.unread != status.scan.unread.is_some() || self.edited != Self::edited(status)) {
            // Edits made since the card was last looked at: the ticks of before would give them up.
            self.tick(status);
        }
        ended
    }

    /// Whether the mesh of this scan has edits, also ones that could not be read.
    fn edited(s: &Status) -> bool {
        s.scan.unread.is_some() || edits(s) > 0
    }

    /// What is safe and makes sense for this scan.
    fn tick(&mut self, s: &Status) {
        // Whatever changes the scan makes the mesh old, and the edits of it with it.
        self.unread = s.scan.unread.is_some();
        let edited = Self::edited(s);
        self.edited = edited;
        for (k, (step, ..)) in STEPS.iter().enumerate() {
            self.ticks[k] = possible(*step, s)
                && match step {
                    Step::Refine => s.scan.refined.is_none() && !edited,
                    Step::Table | Step::Pieces | Step::Mesh => !edited,
                    Step::Check => true,
                    Step::Save => false,
                };
        }
    }

    /// Those that are ticked and can be done. What needs a mesh goes with making one, or with the one there is.
    fn chosen(&self, s: &Status) -> Vec<Step> {
        let ticked = |step: Step| STEPS.iter().position(|x| x.0 == step).is_some_and(|k| self.ticks[k]) && possible(step, s);
        let changes = [Step::Refine, Step::Table, Step::Pieces].into_iter().any(ticked);
        let mesh = ticked(Step::Mesh) || !changes && s.scan.mesh.as_ref().is_some_and(|m| m.current);
        STEPS.iter().map(|x| x.0).filter(|&x| ticked(x) && (mesh || !matches!(x, Step::Check | Step::Save))).collect()
    }

    pub fn start(&mut self, host: &Arc<dyn Host>, ctx: &egui::Context, status: &Status, make: &Settings) {
        let steps = self.chosen(status);
        let Some((name, _)) = status.scan.saved.clone().filter(|_| !steps.is_empty() && !self.runs()) else { return };
        let mut settings = make.clone();
        // Making the mesh is not ticked then until someone does so, beside the words that the edits go.
        // Only when the ticks were set knowing of the edits: otherwise the engine refuses, which loses nothing.
        let told = self.edited && if status.scan.unread.is_some() { self.unread } else { edits(status) > 0 };
        if told {
            settings.insert("lose_edits".into(), Value::Bool(true));
        }
        let (out, news) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.run = Some(Run { steps: steps.clone(), now: None, ends: Vec::new(), over: false, stop: stop.clone(), news });
        let work = Work { host: host.clone(), name, settings, kind: KINDS[self.kind].0, stop };
        let ctx = ctx.clone();
        std::thread::spawn(move || work.all(&steps, &out, &|| ctx.request_repaint()));
    }

    /// No further step begins. What is in work has to be cancelled besides.
    pub fn stop(&self) {
        if let Some(run) = &self.run {
            run.stop.store(true, Ordering::SeqCst);
        }
    }

    pub fn again(&mut self, status: &Status) {
        if !self.runs() {
            self.run = None;
            self.tick(status);
        }
    }

    /// The list to tick, or how far it is, or what came out. That ends with the report card, which
    /// is not drawn here: `told` says that it comes next.
    pub fn panel(&mut self, ui: &mut Ui, status: &Status, make: &mut Settings) -> Option<Press> {
        let t = Tokens::get();
        if let Some(run) = &mut self.run {
            return under_way(ui, run, status);
        }
        let ready = status.some() && status.scan.frames > 0 && !status.shown();
        if !ready {
            ui_kit::status_line(ui, "Scan something first, or open a saved scan.", StatusTone::Dim);
            return None;
        }
        ui_kit::status_line(ui, "All the way to a finished mesh. Untick what you would rather do yourself.", StatusTone::Dim);
        if status.running() {
            ui_kit::status_line(ui, "The scanner's lights go off for this.", StatusTone::Dim);
        }
        // Above the list: under it nobody would see it in a low window.
        let why = match () {
            () if status.scan.on => Some("Pause the scan first"),
            () if status.scan.job.is_some() => Some("Wait until the work on the scan is done"),
            () if self.chosen(status).is_empty() => Some("Tick something first"),
            () => None,
        };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::hover());
        let go = ui.add_enabled_ui(why.is_none(), |ui| ui_kit::button_at(ui, "finish it", rect, "Do it", Button::Primary)).inner;
        let pressed = go.clicked();
        if let Some(why) = why {
            go.on_disabled_hover_text(why);
        } else {
            go.backing_on_hover_text("Does what is ticked, one after the other. You can stop it at any time");
        }
        ui.add_space(t.space_6);
        for (k, (step, name, _)) in STEPS.into_iter().enumerate() {
            let can = possible(step, status);
            let mut on = self.ticks[k] && can;
            if ui.add_enabled_ui(can, |ui| ui_kit::checkbox(ui, name, &mut on)).inner.changed() {
                self.ticks[k] = on;
            }
            ui.indent(name, |ui| {
                let careful = step == Step::Mesh && (status.scan.unread.is_some() || status.scan.edit.as_ref().is_some_and(|e| e.done > 0));
                themes::status_line(ui, &about(step, status), if careful { StatusTone::Warning } else { StatusTone::Dim });
                if step == Step::Mesh && on && let Some(mut kind) = make::kind(make).or(Some(3)) {
                    if ui_kit::segmented(ui, &mut kind, &["Open", "Cleaned", "Watertight"], Segments::default()) && kind < 3 {
                        make::set_kind(make, kind);
                    }
                }
                if step == Step::Save && on {
                    ui_kit::segmented(ui, &mut self.kind, &KINDS.map(|k| k.1), Segments::default());
                }
            });
            ui.add_space(t.space_4);
        }
        pressed.then_some(Press::Go)
    }

    /// The steps are done, and it is time to say how good the scan is.
    pub fn told(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.over)
    }
}

fn under_way(ui: &mut Ui, run: &mut Run, status: &Status) -> Option<Press> {
    let t = Tokens::get();
    let mut back = false;
    for step in &run.steps {
        let Some((_, name, doing)) = STEPS.iter().find(|s| s.0 == *step) else { continue };
        match run.ends.iter_mut().find(|e| e.0 == *step) {
            Some((_, end)) => {
                // Not after another cut, which would come back instead.
                let can = run.over && end.cut == Some(status.scan.cuts) && status.scan.job.is_none();
                let say = if can { format!("{}. Press to bring back", end.say) } else { end.say.clone() };
                if report::entry(ui, end.mark, name, &say, can.then_some("Brings the pieces back, if one of them belongs to the object. A mesh has to be made again then")) {
                    (*end, back) = (End { mark: Mark::Unknown, say: "The pieces were brought back".into(), cut: None }, true);
                }
            }
            None if run.now == Some(*step) => _ = report::entry(ui, Mark::Now, doing, "How far it is stands at the bottom of the window", None),
            None => _ = report::entry(ui, Mark::Unknown, name, if run.over { "Not done" } else { "Comes next" }, None),
        }
    }
    if back {
        return Some(Press::Uncut);
    }
    ui.add_space(t.space_6);
    if run.over {
        return edit::pair(ui, [("finish again", "Back to the list", true, Button::Normal, ""), ("finish close", "Close", true, Button::Primary, "")]).map(|k| if k == 0 { Press::Again } else { Press::Leave });
    }
    let stopping = run.stop.load(Ordering::SeqCst);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::hover());
    let stop = ui.add_enabled_ui(!stopping, |ui| ui_kit::button_at(ui, "finish stop", rect, if stopping { "Stopping\u{2026}" } else { "Stop" }, Button::Normal)).inner;
    stop.backing_on_hover_text("What is done already stays").clicked().then_some(Press::Stop)
}

#[cfg(test)]
pub mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use super::*;

    /// Remembers what it was told to do.
    struct Fake {
        asked: Mutex<Vec<String>>,
        refuses: &'static str,
        name: Mutex<String>,
        low: f64,
        over: [f64; 2],
    }

    impl Host for Fake {
        fn next(&self, _: u64) -> crate::Next {
            unreachable!()
        }
        fn command(&self, id: &str, with: &Value) -> Result<Value, String> {
            if id == "state.wait" {
                return Ok(json!({ "done": true, "state": state(&self.name.lock().unwrap(), true) }));
            }
            if id == "model.check" {
                return Ok(json!({ "low_mm": [0, 0, self.low], "size_mm": [50, 50, 20], "over_table_mm": self.over }));
            }
            self.asked.lock().unwrap().push(if id == "scan.copy" { format!("{id} {}", with["to"].as_str().unwrap()) } else { id.into() });
            if id == self.refuses {
                return Err("No".into());
            }
            // The first name is taken.
            if with["to"] == "two as scanned" {
                return Err("There is a scan or folder with this name already. Choose another".into());
            }
            Ok(json!({ "pieces": 2, "points": 5, "holes": 1, "file": "x.3mf" }))
        }
        fn send(&self, _: &str, _: &str, _: &[u8]) -> Result<(), String> { Ok(()) }
        fn model(&self) -> Option<Arc<dyn crate::Mesh>> { None }
        fn chosen(&self) -> Option<Arc<dyn crate::Chosen>> { None }
        fn problems(&self) -> Value { Value::Null }
        fn scans(&self) -> (PathBuf, Vec<(String, u64)>) { Default::default() }
        fn file(&self, _: &str) -> Result<Vec<u8>, String> { Err(String::new()) }
        fn save_photos(&self, _: &Path) -> Result<(), String> { Err(String::new()) }
        fn calibration(&self) -> Value { Value::Null }
        fn board_sheet(&self) -> Vec<u8> { Vec::new() }
        fn markers(&self) -> Vec<crate::Marker> { Vec::new() }
        fn tag_sheet(&self, _: f64, _: u64, _: &Path) -> Result<(), String> { Err(String::new()) }
        fn window_opened(&self) {}
        fn closing(&self, _: Option<&str>) {}
        fn shared(&self) -> bool { false }
        fn away(&self, _: bool) {}
        fn again(&self) {}
    }

    /// A scan on a table; `done`: with a mesh, refined and without the table.
    pub fn state(name: &str, done: bool) -> Value {
        let mesh = json!({ "settings": {}, "detail_mm": 1, "triangles": 9000, "current": true, "shown": true });
        let mut scan = json!({ "frames": 900, "model": { "version": 1, "corners": 7, "triangles": 9 }, "make": { "type": "clean" }, "table": true, "no_table": done, "saved": { "name": name, "bytes": 4e8 } });
        if done {
            (scan["mesh"], scan["refined"]) = (mesh, json!({ "found": 3, "apart_before_mm": 0.6, "apart_mm": 0.4 }));
        }
        json!({ "phase": "off", "workspace": "processing", "scan": scan })
    }

    /// Does all of them, saving too, and gives what was asked for and how the steps ended.
    fn done(refuses: &'static str, name: &str, stop: bool) -> (Vec<String>, Vec<(Step, Mark)>) {
        on(-0.2, [-0.2, 19.8], refuses, name, stop)
    }

    /// The same for a scan of 20 mm that begins at the height `low` now, and which was so far `over` the table.
    fn on(low: f64, over: [f64; 2], refuses: &'static str, name: &str, stop: bool) -> (Vec<String>, Vec<(Step, Mark)>) {
        let host = Arc::new(Fake { asked: Mutex::default(), refuses, name: Mutex::new(name.into()), low, over });
        let work = Work { host: host.clone(), name: "job/two".into(), settings: Settings::new(), kind: "3mf", stop: Arc::new(AtomicBool::new(stop)) };
        let (out, news) = channel();
        work.all(&STEPS.map(|s| s.0), &out, &|| {});
        let ends = news.try_iter().filter_map(|n| if let News::Done(step, end) = n { Some((step, end.mark)) } else { None }).collect();
        let asked = host.asked.lock().unwrap().clone();
        (asked, ends)
    }

    #[test]
    fn the_steps_are_done_in_their_order() {
        let (asked, ends) = done("", "job/two", false);
        let order = ["scan.copy two as scanned", "scan.copy two as scanned 2", "scan.refine", "model.table", "model.stray", "model.delete_stray", "model.mesh", "mesh.problems", "model.export"];
        assert_eq!(asked, order);
        assert_eq!(ends.iter().map(|e| e.1).collect::<Vec<_>>(), [Mark::Good, Mark::Good, Mark::Good, Mark::Good, Mark::Look, Mark::Good]);
    }

    #[test]
    fn nothing_is_refined_without_a_copy_and_nothing_checked_without_a_mesh() {
        let (asked, ends) = done("scan.copy", "job/two", false);
        assert!(!asked.iter().any(|a| a == "scan.refine") && ends[0].1 == Mark::Bad && ends.len() == 6, "{asked:?}");
        let (asked, ends) = done("model.mesh", "job/two", false);
        assert!(asked.last().unwrap() == "model.mesh" && ends.last().unwrap() == &(Step::Mesh, Mark::Bad));
        // Stopped, or with another scan open, it leaves that alone.
        assert_eq!(done("", "job/two", true), (vec![], vec![(Step::Refine, Mark::Unknown)]));
        assert_eq!(done("", "other", false), (vec![], vec![(Step::Refine, Mark::Bad)]));
    }

    #[test]
    fn a_side_of_the_object_is_not_hidden_as_a_table() {
        // Where a person has put it since says nothing about that.
        for low in [-18.0, 0.0] {
            let (asked, ends) = on(low, [-18.0, 2.0], "", "job/two", false);
            assert!(!asked.iter().any(|a| a == "model.table") && ends[1] == (Step::Table, Mark::Look), "{asked:?}");
        }
        let (asked, ends) = on(-18.0, [-0.2, 19.8], "", "job/two", false);
        assert!(asked.iter().any(|a| a == "model.table") && ends[1] == (Step::Table, Mark::Good), "{asked:?}");
    }

    #[test]
    fn what_is_safe_is_ticked() {
        let mut f = Finish::default();
        let fresh = Status::read(&state("two", false));
        f.follow(&fresh);
        assert_eq!(f.chosen(&fresh), [Step::Refine, Step::Table, Step::Pieces, Step::Mesh, Step::Check]);
        // Edits are not thrown away without being asked to.
        let mut v = state("three", true);
        v["scan"]["edit"] = json!({ "version": 1, "done": 2 });
        let edited = Status::read(&v);
        f.follow(&edited);
        assert_eq!(f.chosen(&edited), [Step::Check]);
        assert!(about(Step::Mesh, &edited).contains("loses 2 steps"));
        // The mesh there is no longer fits after that, so there is nothing to check.
        f.ticks[2] = true;
        assert_eq!(f.chosen(&edited), [Step::Pieces]);
    }

    #[test]
    fn edits_that_cannot_be_read_go_only_when_someone_ticks_it() {
        let mut f = Finish::default();
        let mut v = state("two", false);
        f.follow(&Status::read(&v));
        // It can be known a moment after the scan is there.
        v["scan"]["unread"] = json!("Its edits are damaged");
        let unread = Status::read(&v);
        f.follow(&unread);
        assert!(!f.chosen(&unread).contains(&Step::Mesh) && !f.chosen(&unread).contains(&Step::Refine));
        assert!(about(Step::Mesh, &unread).contains("could not be read"));
        // A tick stays as it is.
        f.ticks[3] = true;
        f.follow(&unread);
        assert!(f.chosen(&unread).contains(&Step::Mesh));
    }
}
