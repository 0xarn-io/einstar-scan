//! Calibration without Shining3D's program: a check that needs nothing but ordinary
//! pictures, a guided calibration with the board, and which calibration is in use.
//!
//! What to do and what to say is decided here and not on the page, so that another
//! interface can show the same. Nothing is ever written to the scanner: calibrations made
//! here are kept in a file on this computer, one per scanner, next to the scans.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::calibration::{Calibration, Camera};
use crate::capture::{self, Frame, Signal};
use crate::check::{self, Found, Shot, Verdict};
use crate::frames::time_name;
use crate::guide::{self, Guide, Hint, Outcome};
use crate::live::{Shared, State};
use crate::said::Said;
use crate::solve;

/// Pictures a check takes, and the time between two, so that they show different things.
const PICTURES: usize = 8;
const EVERY: Duration = Duration::from_millis(700);
/// Fewer are not worth a check when the scanner is stopped early.
const FEWEST: usize = 5;
/// The first pictures after Start are too dark or too bright.
const SETTLE: Duration = Duration::from_secs(2);

fn camera_json(c: &Camera) -> Value {
    json!({ "lens": [c.fx, c.fy, c.cx, c.cy], "distortion": c.dist, "turn": c.r, "shift": c.t })
}

fn camera_from(v: &Value) -> Option<Camera> {
    let list = |v: &Value| v.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<f64>>>();
    let [fx, fy, cx, cy] = list(&v["lens"])?.try_into().ok()?;
    let r: Vec<[f64; 3]> = v["turn"].as_array()?.iter().map(|r| list(r)?.try_into().ok()).collect::<Option<_>>()?;
    Some(Camera { fx, fy, cx, cy, dist: list(&v["distortion"])?.try_into().ok()?, r: r.try_into().ok()?, t: list(&v["shift"])?.try_into().ok()? })
}

pub fn to_json(c: &Calibration) -> Value {
    json!({ "color": camera_json(&c.color), "ir_left": camera_json(&c.ir_left), "ir_right": camera_json(&c.ir_right) })
}

pub fn from_json(v: &Value) -> Option<Calibration> {
    Some(Calibration { color: camera_from(&v["color"])?, ir_left: camera_from(&v["ir_left"])?, ir_right: camera_from(&v["ir_right"])? })
}

/// The same numbers, apart from what writing them down as text may change.
fn alike(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| alike(a, b)),
        (Value::Object(a), Value::Object(b)) => a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|b| alike(v, b))),
        _ => matches!((a.as_f64(), b.as_f64()), (Some(a), Some(b)) if (a - b).abs() <= 1e-9 * a.abs().max(1.0)),
    }
}

/// A calibration made here.
struct Made {
    calib: Calibration,
    /// The scanner's own one that it was made from.
    factory: Value,
    /// When, and what is known about it.
    at: String,
    about: Value,
}

/// The calibrations there are for one scanner.
pub struct Store {
    path: PathBuf,
    factory: Calibration,
    made: Vec<Made>,
    /// The one in use; none for the scanner's own.
    used: Option<usize>,
    /// The file is there but cannot be read; writing it would lose what is in it.
    locked: bool,
}

impl Store {
    /// `scanner` tells this scanner from others. Also returns something to tell the user.
    pub fn open(folder: &Path, scanner: &str, factory: Calibration) -> (Self, Option<Said>) {
        let name: String = scanner.chars().filter(char::is_ascii_alphanumeric).collect();
        let path = folder.join(format!("calibration-{name}.json"));
        let mut store = Store { path, factory, made: Vec::new(), used: None, locked: false };
        let news = match std::fs::read(&store.path) {
            _ if name.is_empty() => {
                store.locked = true;
                Some(Said::bad("The scanner did not tell its serial number, so corrections made here cannot be found or kept. Unplug it and start again."))
            }
            Ok(data) => store.fill(&data),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                store.locked = true;
                Some(Said::bad(format!("{}: {e}. The scanner's own calibration is used.", store.path.display())))
            }
        };
        (store, news)
    }

    fn fill(&mut self, data: &[u8]) -> Option<Said> {
        let read = || {
            let v: Value = serde_json::from_slice(data).ok()?;
            let made = v["made"].as_array()?.iter().map(|m| Some(Made { calib: from_json(&m["calibration"])?, factory: m["factory"].clone(), at: m["at"].as_str()?.into(), about: m["about"].clone() }));
            Some((made.collect::<Option<Vec<_>>>()?, v))
        };
        let Some((made, v)) = read() else {
            // Kept, in case someone can still make sense of it.
            let _unused = std::fs::rename(&self.path, self.path.with_extension("damaged"));
            return Some(Said::bad("The file with your calibrations is damaged. The scanner's own calibration is used."));
        };
        self.made = made;
        let used = v["used"].as_u64().map(|n| n as usize).filter(|&n| n < self.made.len());
        if used.is_some_and(|n| !self.fits(n)) {
            return Some(Said::look("The scanner itself has been calibrated anew since, so its own calibration is used again. See Calibration."));
        }
        self.used = used;
        None
    }

    /// Whether one was made from the calibration the scanner has now.
    fn fits(&self, n: usize) -> bool {
        self.made.get(n).is_some_and(|m| alike(&m.factory, &to_json(&self.factory)))
    }

    fn save(&self) -> Result<(), String> {
        if self.locked {
            return Err(format!("{} could not be read, so it is not written either. Start the program again.", self.path.display()));
        }
        let made: Vec<_> = self.made.iter().map(|m| json!({ "at": m.at, "about": m.about, "calibration": to_json(&m.calib), "factory": m.factory })).collect();
        let text = format!("{:#}", json!({ "used": self.used, "made": made }));
        // Never leaves half a file.
        let new = self.path.with_extension("new");
        let folder = self.path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&new, text)).and_then(|()| std::fs::rename(&new, &self.path)).map_err(|e| format!("{}: {e}", self.path.display()))
    }

    pub fn current(&self) -> &Calibration {
        self.used.map_or(&self.factory, |k| &self.made[k].calib)
    }

    /// Changes which one is used, or adds one and uses that; not at all if it cannot be saved.
    fn change(&mut self, used: Option<usize>, new: Option<Made>) -> Result<(), String> {
        let (before, count) = (self.used, self.made.len());
        self.made.extend(new);
        self.used = used;
        self.save().inspect_err(|_| {
            self.used = before;
            self.made.truncate(count);
        })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Idle,
    /// Taking pictures.
    Look,
    /// Leading round the board, taking pictures of it.
    Guide,
    /// Working out what they say; the share that is done.
    Work(f64),
    Done,
}

/// The three pictures of one moment, as they come in.
type Parts = (u32, [Option<Vec<u8>>; 3]);

/// Everything about calibration that the live view keeps.
pub struct Desk {
    /// None without a scanner.
    pub store: Option<Store>,
    /// Another calibration is in use now, and depth does not know yet.
    changed: bool,
    step: Step,
    /// When pictures began to come.
    since: Option<Instant>,
    last: Option<Instant>,
    parts: Option<Parts>,
    shots: Vec<Shot>,
    found: Option<Found>,
    guide: Option<Guide>,
    /// The latest pictures for the guide, and when they were complete.
    fresh: Option<([Option<Vec<u8>>; 3], Instant)>,
    /// The scanner is on with the wrong light and has to go off first.
    waiting: bool,
    outcome: Option<Outcome>,
    /// What was found is in use already.
    taken: bool,
    problem: Option<String>,
    /// Counts the starts, so that nothing of an old one comes back.
    run: u64,
    /// Whether the colour light was on before.
    color: Option<bool>,
}

impl Default for Desk {
    fn default() -> Self {
        Desk { store: None, changed: false, step: Step::Idle, since: None, last: None, parts: None, shots: Vec::new(), found: None, guide: None, fresh: None, waiting: false, outcome: None, taken: false, problem: None, run: 0, color: None }
    }
}

impl Desk {
    fn begin(&mut self, step: Step) {
        *self = Desk { store: self.store.take(), changed: self.changed, step, run: self.run + 1, color: self.color, ..Desk::default() };
    }

    /// Leaves whatever was going on.
    pub fn stop(&mut self) {
        self.begin(Step::Idle);
    }

    /// The scanner has just been switched on, with the light it needs now.
    pub fn started(&mut self) {
        self.waiting = false;
    }

    /// Pictures are being taken for this and not for a scan.
    pub fn looking(&self) -> bool {
        matches!(self.step, Step::Look | Step::Guide)
    }

    /// How many pictures were taken so far.
    pub fn pictures(&self) -> usize {
        self.shots.len()
    }

    /// The pictures are there, and what they say is being worked out.
    pub fn working(&self) -> bool {
        matches!(self.step, Step::Work(_))
    }

    /// The scanner has to go off and on again, for the light the guide needs.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// The scanner should have its light for the board.
    pub fn guiding(&self) -> bool {
        self.step == Step::Guide
    }

    /// Green on the scanner itself is for holding still, red for not seeing the board.
    pub fn signal(&self) -> Signal {
        match self.guide.as_ref().map(|g| g.hint) {
            Some(Hint::Hold | Hint::Finished) => Signal::Green,
            Some(Hint::Find | Hint::Hidden) => Signal::Red,
            _ => Signal::Blue,
        }
    }

    /// The calibration to use from now on, if it is another one.
    pub fn news(&mut self) -> Option<Calibration> {
        std::mem::take(&mut self.changed).then(|| self.store.as_ref().map(|s| s.current().clone()))?
    }

    fn offer(&mut self, frame: &Frame) {
        if !self.looking() || self.waiting {
            return;
        }
        // The guide wants to see everything.
        let guiding = self.guiding();
        if !guiding && self.since.get_or_insert_with(Instant::now).elapsed() < SETTLE || !guiding && self.last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        // The colour picture may not come: its light can be off.
        if self.parts.as_ref().is_some_and(|p| p.0 != frame.id) {
            self.complete();
        }
        if !guiding && self.last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        let parts = self.parts.get_or_insert_with(|| (frame.id, Default::default()));
        parts.1[usize::from(frame.camera).min(2)] = Some(frame.data.clone());
        if parts.1.iter().all(Option::is_some) {
            self.complete();
        }
    }

    fn complete(&mut self) {
        let parts = self.parts.take();
        if self.guiding() {
            self.fresh = parts.map(|p| (p.1, Instant::now()));
            return;
        }
        let Some((_, [Some(right), Some(left), color])) = parts else { return };
        self.shots.push(Shot { ir: [right, left], color: color.map(|c| capture::upright_color(&c)) });
        self.last = Some(Instant::now());
        if self.shots.len() >= PICTURES {
            self.step = Step::Work(0.0);
        }
    }

    pub fn json(&self) -> Value {
        let (step, share) = match self.step {
            Step::Idle => ("idle", 0.0),
            Step::Look => ("look", self.shots.len() as f64 / PICTURES as f64),
            Step::Guide => ("guide", 0.0),
            Step::Work(share) => ("work", share),
            Step::Done => ("done", 1.0),
        };
        json!({
            "scanner": self.store.is_some(),
            "step": step,
            "share": (share * 100.0).round() / 100.0,
            "problem": self.problem,
            "guide": self.guide.as_ref().filter(|_| self.guiding()).map(Guide::json),
            "outcome": self.outcome.as_ref().map(|o| outcome_json(o, self.taken)),
            "found": self.found.as_ref().map(|f| found_json(f, self.taken)),
            "used": self.store.as_ref().and_then(|s| s.used),
            "made": self.store.iter().flat_map(|s| s.made.iter().enumerate().map(|(n, m)| json!({ "at": m.at, "about": m.about, "fits": s.fits(n) }))).collect::<Vec<_>>(),
        })
    }
}

fn round(v: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    (v * k).round() / k
}

/// The distance numbers on the page are for, in mm.
const NEAR: f64 = 300.0;
/// Focal length of the colour camera, in its pixels; close enough to tell mm.
const COLOR_F: f64 = 1150.0;

fn found_json(f: &Found, taken: bool) -> Value {
    /// Rows up to this far apart are put right at every start of the scanner anyway, as six
    /// recordings show (1.1 to 1.25 before, 0.1 after): keeping a correction adds nothing.
    const ANYWAY: f64 = 1.3;
    let anyway = !f.distance && f.rows.is_some_and(|r| r <= ANYWAY) && f.color.is_none_or(|c| c[0].hypot(c[1]) <= check::COLOR);
    let color = f.color.map(|c| c[0].hypot(c[1]) * NEAR / COLOR_F);
    let (title, text) = match f.verdict {
        Verdict::Unclear => ("Cannot tell", "The pictures show too little. Point the scanner at a few things with edges and patterns, from 30 to 50 cm away, and check again."),
        Verdict::Good => ("Good", "Nothing to do. The cameras stand as the calibration says."),
        Verdict::Shifted if taken => ("Corrected", "The correction is in use from the next Start on. Check again to see the difference."),
        Verdict::Shifted if anyway => ("Fine for scanning", "A camera has turned a tiny bit since the scanner was calibrated. Every start measures that and takes it out, so scans are fine as they are, and keeping the correction changes next to nothing. Only the board can make the scanner more exact."),
        Verdict::Shifted => ("A little off, and can be corrected", "A camera has turned a tiny bit, as from a knock or from warmth. The correction takes that out again. You can go back at any time."),
        Verdict::Board => ("Off, and needs the board", "The error is not of a kind that can be corrected from pictures like these. Check once more with other things in view; if it says the same, calibrate with the board."),
    };
    json!({
        "verdict": match f.verdict { Verdict::Unclear => "unclear", Verdict::Good => "good", Verdict::Shifted => "shifted", Verdict::Board => "board" },
        "title": title,
        "text": text,
        // Nothing has to be done about it.
        "fine": anyway || f.verdict == Verdict::Good,
        "correction": f.better.is_some() && !taken,
        "taken": taken,
        "rows_px": f.rows.map(|v| round(v, 2)),
        "rows_after_px": f.rows_after.map(|v| round(v, 2)),
        "color_mm": color.map(|v| round(v, 1)),
        "flat_mm": f.flat.map(|v| round(v, 2)),
        "turn_deg": f.tilt.map(|v| round(v, 3)),
        "distance_corrected": f.distance && f.better.is_some(),
        "patches": f.matches,
    })
}

fn outcome_json(o: &Outcome, taken: bool) -> Value {
    let color = |c: f64| if c.is_nan() { Value::Null } else { json!(round(c * NEAR / COLOR_F, 2)) };
    // Clearly another one, or as good as the same?
    let same = o.better && !o.clearly;
    let (kind, title, text) = match () {
        () if taken => ("taken", "The new calibration is in use", "It counts from the next Start on. You can go back at any time."),
        () if same => ("same", "Nothing has changed", "The calibration in use was right already. You can keep it."),
        () if o.better => ("better", "Better than before", "On the board, the new calibration is more exact than the one in use."),
        () => ("worse", "Not good enough", "The new calibration does not measure the board better, so the one in use stays. Check that the board is clean and lies flat, and try again."),
    };
    json!({
        "kind": kind,
        "title": title,
        "text": text,
        "correction": o.better && !taken,
        "taken": taken,
        "before": { "rows_px": round(o.before.rows, 2), "distance_mm": round(o.before.distance, 3), "color_mm": color(o.before.color) },
        "after": { "rows_px": round(o.after.rows, 2), "distance_mm": round(o.after.distance, 3), "color_mm": color(o.after.color) },
        "change_mm": [round(o.change[0], 2), round(o.change[1].abs(), 2)],
        "sure_mm": round(o.answer.depth_sure, 3),
        "dots_px": o.answer.rms.map(|v| round(v, 3)),
        "left_out": o.answer.left_out,
        "rows_after_px": round(o.after.rows, 2),
        "board": true,
    })
}

/// Gives a picture from the scanner to whoever collects them.
pub fn keep(shared: &Shared, frame: &Frame) {
    let mut s = shared.lock();
    s.desk.offer(frame);
    if matches!(s.desk.step, Step::Work(_)) {
        // The lights are not needed any more.
        s.wanted = false;
    }
    rest(&mut s);
}

/// Puts the colour light back as it was, once no pictures are taken any more.
fn rest(s: &mut State) {
    if !s.desk.looking() {
        if let Some(color) = s.desk.color.take() {
            s.color = color;
        }
    }
}

/// Does what a page asks for. None for unknown paths, otherwise why not.
pub fn act(shared: &Shared, what: &str, query: &str) -> Option<Result<(), String>> {
    let mut result = Ok(());
    match what {
        "check" | "board" => shared.update(|s| {
            result = match () {
                () if !s.scanner => Err("There is no scanner."),
                () if s.desk.store.is_none() => Err("This scanner makes its depth itself, so there is no calibration to check here."),
                () if s.joining.on => Err("Pause the scan first."),
                () if s.joining.pairing() => Err("Another scan is being added. Finish or stop that first."),
                () if !matches!(s.phase, "off" | "on") => Err("The scanner is just starting or stopping. Try again in a moment."),
                () if matches!(s.desk.step, Step::Look | Step::Guide | Step::Work(_)) => Err("Already at it."),
                () => Ok(()),
            }.map_err(String::from);
            if result.is_ok() {
                s.desk.begin(if what == "check" { Step::Look } else { Step::Guide });
                s.desk.color.get_or_insert(s.color);
                s.look();
                (s.color, s.message) = (true, None);
                s.viewer_seen = Some(Instant::now());
                if what == "board" {
                    let target = if query == "printed" { solve::printed() } else { solve::dotted() };
                    s.desk.guide = s.desk.store.as_ref().map(|store| Guide::new(store.current(), target));
                    s.desk.waiting = s.phase == "on";
                }
            }
        }),
        "finish" => shared.update(|s| {
            if s.desk.guiding() && s.desk.guide.as_ref().is_some_and(|g| g.shots.len() >= guide::ENOUGH) {
                s.desk.step = Step::Work(0.0);
                s.wanted = false;
                rest(s);
            } else {
                result = Err("There are not enough pictures yet.".into());
            }
        }),
        "stop" => shared.update(|s| {
            s.wanted &= !s.desk.looking();
            s.desk.begin(Step::Idle);
            rest(s);
        }),
        "use" => shared.update(|s| {
            let desk = &mut s.desk;
            if matches!(desk.step, Step::Look | Step::Guide | Step::Work(_)) {
                result = Err("Press Stop first.".into());
                return;
            }
            let Some(store) = &mut desk.store else {
                result = Err("There is no scanner.".into());
                return;
            };
            let better = match &desk.outcome {
                _ if desk.taken => None,
                Some(o) => o.better.then(|| (o.answer.calib.clone(), outcome_json(o, false))),
                None => desk.found.as_ref().and_then(|f| Some((f.better.clone()?, found_json(f, false)))),
            };
            result = match (query, query.parse::<usize>(), better) {
                ("factory", ..) => store.change(None, None),
                ("new", _, Some((calib, about))) => store.change(Some(store.made.len()), Some(Made { calib, factory: to_json(&store.factory), at: time_name(), about })).inspect(|()| desk.taken = true),
                (_, Ok(n), _) if store.fits(n) => store.change(Some(n), None),
                (_, Ok(n), _) if n < store.made.len() => Err("The scanner itself has been calibrated anew since that one was made.".into()),
                _ => Err("There is no such calibration.".into()),
            };
            if result.is_ok() {
                desk.changed = true;
                // What was found was about the one before.
                if query != "new" {
                    desk.begin(Step::Idle);
                }
            }
        }),
        _ => return None,
    }
    Some(result)
}

/// What there is to work out.
enum Work {
    Check(Calibration, Vec<Shot>),
    /// Where the scanner is now: the pictures, and when they were taken.
    See([Option<Vec<u8>>; 3], Instant),
    Solve(Calibration, Box<Guide>),
}

/// Waits for the next thing to do. None when the program ends.
fn next(shared: &Shared) -> Option<(Work, u64)> {
    let mut s = shared.lock();
    loop {
        if s.quit {
            return None;
        }
        // The scanner was stopped before there were enough pictures.
        if s.desk.looking() && !s.wanted && s.phase == "off" {
            let enough = s.desk.guide.as_ref().map_or(s.desk.shots.len() >= FEWEST, |g| g.shots.len() >= guide::ENOUGH);
            if enough {
                s.desk.step = Step::Work(0.0);
            } else {
                s.desk.begin(Step::Idle);
                s.desk.problem = Some("The scanner stopped before there were enough pictures.".into());
            }
        }
        rest(&mut s);
        let run = s.desk.run;
        if s.desk.guiding() {
            if let Some((parts, at)) = s.desk.fresh.take() {
                return Some((Work::See(parts, at), run));
            }
        }
        if matches!(s.desk.step, Step::Work(_)) {
            if let Some(calib) = s.desk.store.as_ref().map(|s| s.current().clone()) {
                s.wanted = false;
                return Some((match s.desk.guide.take() {
                    Some(guide) => Work::Solve(calib, Box::new(guide)),
                    None => Work::Check(calib, std::mem::take(&mut s.desk.shots)),
                }, run));
            }
        }
        s = shared.wait(s, Duration::from_millis(300));
    }
}

/// Works out what the pictures say, apart from the threads that must go on.
pub fn work_loop(shared: &Shared) {
    let mut before = Instant::now();
    while let Some((work, run)) = next(shared) {
        let done: Result<(Option<Found>, Option<Outcome>), String> = match work {
            Work::See([right, left, color], at) => {
                let (Some(right), Some(left)) = (right, left) else { continue };
                let shot = guide::see(&right, &left, color.as_deref());
                shared.update(|s| {
                    if s.desk.run != run || !s.desk.guiding() {
                        return;
                    }
                    let Some(guide) = &mut s.desk.guide else { return };
                    guide.look(shot, at.duration_since(before).as_secs_f64());
                    if guide.hint == Hint::Finished {
                        s.desk.step = Step::Work(0.0);
                        s.wanted = false;
                        rest(s);
                    }
                });
                before = at;
                continue;
            }
            Work::Solve(calib, guide) => guide::outcome(&calib, &guide.shots, &guide.target).map(|o| (None, Some(o))),
            Work::Check(calib, shots) => check::check(&calib, &shots, &mut |share| {
                let mut going = false;
                shared.update(|s| {
                    going = s.desk.run == run && !s.quit;
                    if going {
                        s.desk.step = Step::Work(share);
                    }
                });
                going
            }).map(|f| (Some(f), None)),
        };
        shared.update(|s| {
            // Stopped meanwhile, and perhaps begun anew.
            if s.desk.run != run {
                return;
            }
            match done {
                Ok(done) => (s.desk.step, (s.desk.found, s.desk.outcome)) = (Step::Done, done),
                Err(e) => (s.desk.step, s.desk.problem) = (Step::Idle, Some(e)),
            }
        });
    }
}

/// Offline: checks a calibration with the pictures in a capture directory.
pub fn run(calib: &Calibration, dir: &Path) -> Result<Value, String> {
    let stems = crate::depth::list(dir)?;
    let shots = stems.iter().step_by(stems.len().div_ceil(PICTURES)).map(|stem| {
        let (right, left) = crate::depth::read_pair(dir, stem)?;
        let color = crate::depth::read_gray(&dir.join(format!("{stem}_color.png"))).ok();
        Ok(Shot { ir: [right, left], color: color.map(|c| capture::upright_color(&c)) })
    }).collect::<Result<Vec<_>, String>>()?;
    let found = check::check(calib, &shots, &mut |_| true)?;
    let mut v = found_json(&found, false);
    v["better"] = found.better.as_ref().map_or(Value::Null, to_json);
    Ok(v)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::live::AtEnd;

    /// As if the person had been led round far enough.
    pub fn enough(s: &mut State) {
        let shot = solve::Shot { seen: Default::default() };
        s.desk.guide.as_mut().unwrap().shots = vec![shot; guide::ENOUGH];
    }

    pub fn factory() -> Calibration {
        let camera = |x: f64| Camera { fx: 1200.1, fy: 1199.7, cx: 640.3, cy: 1.0 / 3.0, dist: [-0.1, 0.2, 1e-4, 0.0, 0.05], r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [x, 0.1, 0.0] };
        Calibration { color: camera(20.0), ir_left: camera(0.0), ir_right: camera(-160.0) }
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("einstar-calibrate-{name}-{}", std::process::id()));
        let _unused = std::fs::remove_dir_all(&dir);
        dir
    }

    fn better() -> Calibration {
        check::turned(&factory(), [1e-3, 0.0, 0.0])
    }

    /// Nobody should be led to correct what every start corrects by itself.
    #[test]
    fn says_when_a_correction_is_not_needed() {
        let title = |rows: f64, distance: bool, color: f64| {
            let f = Found { verdict: Verdict::Shifted, rows: Some(rows), rows_after: Some(0.1), color: Some([color, 0.0]), flat: None, tilt: [-0.055, 0.0, 0.0], distance, better: Some(factory()), matches: 20_000 };
            found_json(&f, false)["title"].as_str().unwrap().to_string()
        };
        assert_eq!(title(1.2, false, 1.0), "Fine for scanning");
        for (rows, distance, color) in [(2.0, false, 1.0), (1.2, true, 1.0), (1.2, false, 6.0)] {
            assert_eq!(title(rows, distance, color), "A little off, and can be corrected");
        }
    }

    #[test]
    fn keeps_calibrations_and_goes_back_to_the_factory_s() {
        let dir = folder("store");
        let same = |a: &Calibration, b: &Calibration| alike(&to_json(a), &to_json(b));
        let (mut store, news) = Store::open(&dir, "01 02/..\\ab", factory());
        assert!(news.is_none() && same(store.current(), &factory()) && !dir.exists());
        store.change(Some(0), Some(Made { calib: better(), factory: to_json(&factory()), at: "now".into(), about: json!({ "rows_px": 1.2 }) })).unwrap();
        assert!(dir.join("calibration-0102ab.json").is_file());

        let (mut store, news) = Store::open(&dir, "01 02 ab", factory());
        assert!(news.is_none() && same(store.current(), &better()) && !same(store.current(), &factory()));
        store.change(None, None).unwrap();
        let (mut store, _) = Store::open(&dir, "01 02 ab", factory());
        assert!(same(store.current(), &factory()) && store.made.len() == 1);
        // Another scanner has its own.
        assert!(Store::open(&dir, "03", factory()).0.made.is_empty());

        // EXStar has calibrated the scanner anew: what was made from the old one is not used.
        store.change(Some(0), None).unwrap();
        let mut anew = factory();
        anew.ir_right.t[1] += 0.05;
        let (store, news) = Store::open(&dir, "01 02 ab", anew.clone());
        assert!(news.is_some() && same(store.current(), &anew) && !store.fits(0));
        // Nor is anything kept when the scanner does not say which one it is.
        let (mut store, news) = Store::open(&dir, "", factory());
        assert!(news.is_some() && store.change(None, None).is_err());

        std::fs::write(dir.join("calibration-0102ab.json"), "{ \"used\": 0, \"made\": [{}]").unwrap();
        let (store, news) = Store::open(&dir, "01 02 ab", factory());
        assert!(news.is_some() && same(store.current(), &factory()) && dir.join("calibration-0102ab.damaged").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_calibration_that_cannot_be_saved_is_not_used() {
        let dir = folder("blocked");
        // A file where the folder should be.
        std::fs::write(&dir, "").unwrap();
        let mut store = Store { path: dir.join("calibration-1.json"), factory: factory(), made: Vec::new(), used: None, locked: false };
        assert!(store.change(Some(0), Some(Made { calib: better(), factory: Value::Null, at: String::new(), about: Value::Null })).is_err());
        assert!(store.used.is_none() && store.made.is_empty());
        std::fs::remove_file(&dir).unwrap();
    }

    #[test]
    fn a_page_can_lead_round_the_board() {
        let dir = folder("board");
        let shared = Shared::new();
        shared.lock().desk.store = Some(Store::open(&dir, "7", factory()).0);
        assert!(act(&shared, "finish", "").unwrap().is_err());
        // Threads of its own to calculate with: those all tests share can be taken for minutes.
        let threads = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        std::thread::scope(|scope| {
            let _end = AtEnd(|| shared.update(|s| s.quit = true));
            scope.spawn(|| threads.install(|| work_loop(&shared)));
            // It is on, with the light for scanning: that goes off first.
            {
                let mut s = shared.lock();
                (s.phase, s.wanted, s.color) = ("on", true, false);
            }
            act(&shared, "board", "").unwrap().unwrap();
            let is = |what: &dyn Fn(&State) -> bool| {
                let begun = Instant::now();
                while !what(&shared.lock()) {
                    assert!(begun.elapsed() < Duration::from_secs(60), "{}", shared.lock().desk.json());
                    std::thread::sleep(Duration::from_millis(10));
                }
            };
            assert!(shared.lock().desk.waiting() && shared.lock().desk.guiding());
            assert!(act(&shared, "use", "factory").unwrap().is_err());
            assert!(act(&shared, "check", "").unwrap().is_err() && act(&shared, "finish", "").unwrap().is_err());
            // Stopped in that moment: it does not come on again.
            shared.update(|s| (s.phase, s.wanted) = ("off", false));
            is(&|s| s.desk.step == Step::Idle && !s.wanted && !s.desk.waiting());
            act(&shared, "board", "").unwrap().unwrap();
            assert!(!shared.lock().desk.waiting());
            is(&|s| s.wanted && s.color && s.desk.guiding());
            shared.update(|s| s.phase = "on");

            // Dark pictures show no board, and the light on the scanner says so once they were looked at.
            shared.update(|s| s.desk.guide.as_mut().unwrap().hint = Hint::Hold);
            for camera in 0..3 {
                shared.update(|s| s.desk.offer(&Frame::new(camera, 5, vec![14; capture::WIDTH * capture::HEIGHT])));
            }
            is(&|s| s.desk.signal() == Signal::Red);
            {
                let s = shared.lock();
                let guide = &s.desk.json()["guide"];
                assert!(guide["sees"] == false && guide["taken"] == 0);
            }
            // Stopped too early.
            shared.update(|s| (s.phase, s.wanted) = ("off", false));
            is(&|s| s.desk.step == Step::Idle && s.desk.problem.is_some() && !s.color);

            // Enough pictures, but nothing in them.
            shared.update(|s| {
                let mut guide = Guide::new(&factory(), solve::dotted());
                guide.shots = vec![solve::Shot::default(); guide::ENOUGH];
                (s.desk.step, s.desk.guide, s.desk.problem) = (Step::Guide, Some(guide), None);
                (s.phase, s.wanted) = ("on", true);
            });
            act(&shared, "finish", "").unwrap().unwrap();
            assert!(!shared.lock().wanted);
            is(&|s| s.desk.step == Step::Idle && s.desk.problem.is_some());
        });
        assert!(!dir.exists(), "nothing was kept");
    }

    #[test]
    fn a_page_can_check_use_and_go_back() {
        let dir = folder("page");
        let shared = Shared::new();
        let step = || shared.lock().desk.json()["step"].as_str().unwrap().to_string();
        assert!(act(&shared, "check", "").unwrap().is_err());
        shared.lock().desk.store = Some(Store::open(&dir, "7", factory()).0);
        assert!(act(&shared, "use", "new").unwrap().is_err() && act(&shared, "use", "0").unwrap().is_err());
        assert!(act(&shared, "nothing", "").is_none());

        shared.lock().joining.on = true;
        assert!(act(&shared, "check", "").unwrap().is_err());
        shared.lock().joining.on = false;
        shared.lock().phase = "stopping";
        assert!(act(&shared, "check", "").unwrap().is_err());
        shared.lock().phase = "off";
        shared.lock().color = false;
        act(&shared, "check", "").unwrap().unwrap();
        act(&shared, "stop", "").unwrap().unwrap();
        assert!(!shared.lock().wanted && !shared.lock().color, "the light is as it was");
        act(&shared, "check", "").unwrap().unwrap();
        // The scanner's button does not begin a scan now.
        shared.lock().scan();
        assert!(!shared.lock().joining.on && shared.lock().color);
        assert!(shared.lock().wanted && step() == "look" && act(&shared, "check", "").unwrap().is_err());

        // Pictures count once the exposure has settled, and only whole pairs.
        let send = |id: u32, camera: u8| shared.lock().desk.offer(&Frame::new(camera, id, vec![0; capture::WIDTH * capture::HEIGHT]));
        send(1, 0);
        assert!(shared.lock().desk.parts.is_none());
        shared.lock().desk.since = Instant::now().checked_sub(SETTLE);
        for (id, camera) in [(2, 0), (3, 0), (3, 1), (3, 2), (4, 0)] {
            send(id, camera);
        }
        assert_eq!(shared.lock().desk.shots.len(), 1);
        // The colour picture did not come.
        for (id, camera) in [(5, 0), (5, 1), (6, 0)] {
            shared.lock().desk.last = Instant::now().checked_sub(EVERY);
            send(id, camera);
        }
        {
            let desk = &shared.lock().desk;
            assert!(desk.shots.len() == 2 && desk.shots[1].color.is_none());
        }

        let found = Found { verdict: Verdict::Shifted, rows: Some(1.2), rows_after: Some(0.1), color: None, flat: None, tilt: [0.05, 0.0, 0.0], distance: false, better: Some(better()), matches: 9999 };
        {
            let desk = &mut shared.lock().desk;
            (desk.step, desk.found) = (Step::Done, Some(found));
        }
        act(&shared, "use", "new").unwrap().unwrap();
        assert!(alike(&to_json(&shared.lock().desk.news().unwrap()), &to_json(&better())));
        assert!(shared.lock().desk.news().is_none(), "only once");
        assert!(act(&shared, "use", "new").unwrap().is_err(), "not twice");
        act(&shared, "use", "factory").unwrap().unwrap();
        assert!(alike(&to_json(&shared.lock().desk.news().unwrap()), &to_json(&factory())));
        act(&shared, "use", "0").unwrap().unwrap();
        assert_eq!(shared.lock().desk.json()["used"], 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
