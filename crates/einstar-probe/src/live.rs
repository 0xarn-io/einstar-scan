//! Live view: a page on this computer showing the cameras and depth while they run, and
//! the model that grows from them.
//!
//! The scanner's lights are on only between Start and Stop, pressed on the page or on the
//! scanner, and only while a page is asking for images: closing the page, Ctrl+C or a stalled stream turn them off.
//! Images can also come from a recording, and saved scans open without any scanner.

use std::collections::VecDeque;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use nusb::transfer::{Bulk, In};
use nusb::Interface;
use serde_json::{json, Value};

use crate::calibrate;
use crate::calibration::Calibration;
use crate::commands::Editing;
use crate::capture::{self, AutoExposure, Before, Frame, Signal, HEIGHT, WIDTH};
use crate::coach::{self, Hint};
use crate::cover::Cover;
use crate::device::Ready;
use crate::finish::Finish;
use crate::gpu::Card;
use crate::joiner::{self, Task};
use crate::make::Made;
use crate::markers::Ticked;
use crate::marks::Count;
use crate::parts::{Model, ASIDE};
use crate::both::Adding;
use crate::compare::{Basis, Comparing};
use crate::inspect::Kept;
use crate::others::{self, Others};
use crate::refine::Report;
use crate::stray::Stray;
use crate::thin::{self, Thin};
use crate::said::Said;
use crate::track::Pose;
use crate::wire::{Images, Wire};
use crate::{depth, outside_device, scan, server, Link};

/// Without a request for images for this long, the lights go off.
const VIEWER_TIMEOUT: Duration = Duration::from_secs(2);
/// Without images from the scanner for this long, the session ends.
const STREAM_TIMEOUT: Duration = Duration::from_secs(3);
/// How often the scanner is asked for pressed buttons.
const BUTTONS_EVERY: Duration = Duration::from_millis(200);
/// Steps of brightness, darker and brighter.
pub const BRIGHTNESS: std::ops::RangeInclusive<i32> = -3..=3;
pub const VIEWS: [&str; 4] = ["right", "left", "color", "depth"];
pub const COLOR: usize = 2;
pub const DEPTH: usize = 3;

/// A scanner that lies still for this long goes off.
const LEFT: Duration = Duration::from_secs(300);
const FORGOTTEN: &str = "The scanner lay still for five minutes, so its lights are off. Press Scan to go on.";
pub const UNWATCHED: &str = "Lights turned off because no page was watching.";

/// Ctrl+C or a closed console was seen.
static QUIT: AtomicBool = AtomicBool::new(false);
/// The lights are off and it is safe to exit.
static FINISHED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct View {
    pub seq: u64,
    pub frame: u32,
    pub width: usize,
    pub height: usize,
    pub data: Arc<Vec<u8>>,
    /// How to place it in space; only for depth.
    pub geometry: Value,
    /// Arrival times of the latest images, for the frame rate.
    pub times: VecDeque<Instant>,
}

impl View {
    pub fn fps(&self) -> f64 {
        match (self.times.front(), self.times.back()) {
            (Some(a), Some(b)) if b > a && b.elapsed() < Duration::from_secs(2) => {
                (self.times.len() - 1) as f64 / (*b - *a).as_secs_f64()
            }
            _ => 0.0,
        }
    }
}

/// Work on a saved scan that takes a while.
#[derive(Clone)]
pub struct Job {
    pub what: &'static str,
    /// How much of it is done, 0 to 1.
    pub share: f64,
}

/// Joining frames into a model.
#[derive(Clone)]
pub struct Joining {
    /// Why this computer cannot do it.
    pub unavailable: Option<String>,
    pub on: bool,
    pub frames: usize,
    /// About where the object is, in the space of the grid; see `Cover::object`.
    pub object: Option<([f64; 3], f64)>,
    /// Pauses by itself when there are this many.
    pub until: Option<usize>,
    /// Why the last frame was not added.
    pub problem: Option<String>,
    /// What to say as long as the disk does not take all of the scan that is open.
    pub unwritten: Option<String>,
    /// The scanner lies still; see `resting`.
    pub still: bool,
    /// What someone who scans should know now.
    pub hint: Option<Hint>,
    /// Someone wants to see where another pass would help.
    pub checking: bool,
    /// An agent waits to be told that. Nobody else sees it.
    pub advising: bool,
    /// How well each place was seen, as of when that was asked for.
    pub cover: Option<Arc<Cover>>,
    /// What another pass could do. Only looked for when it is asked for.
    pub thin: Option<Arc<Thin>>,
    /// What was chosen about the scan that was left, and its start. It may have been chosen during
    /// a long job, and then is not in its folder yet.
    pub left: Option<(u64, Finish, Ticked)>,
    /// Spacing of the model there is, and for the next one.
    pub spacing: f64,
    pub next_spacing: f64,
    /// Only what lies between these distances from the scanner is used, in mm.
    pub range: [f64; 2],
    /// Where the farthest `range` ends, which means all: as far as the scanner sees.
    pub reach: f64,
    /// The kinds of stickers and tags that are looked for.
    pub markers: Ticked,
    /// There is a table, which can be left out.
    pub table: bool,
    /// The first model that stands as it does now; what was drawn on an earlier one is off.
    pub turned: u64,
    /// The first model that can be of this scan; the ones before are of others.
    pub first: u64,
    pub finish: Finish,
    /// As it is on disk, or will be with the first frame.
    pub kept: Finish,
    /// Counts new starts, so that nothing of an old model comes back after one.
    pub start: u64,
    pub model: Option<Arc<Model>>,
    /// Someone waits for a model with nothing left for later.
    pub complete: bool,
    /// Name and size of the scan on disk.
    pub saved: Option<(String, u64)>,
    /// The project that is open, by its folder. New scans go into it.
    pub project: Option<String>,
    pub tasks: VecDeque<Task>,
    pub job: Option<Job>,
    /// The job in work is no longer wanted.
    pub cancel: bool,
    /// Photos are being put on a model for a file. Taking this away stops it; the
    /// number tells it from a later one.
    pub baking: Option<(u64, Job)>,
    /// What refining did.
    pub report: Option<Report>,
    /// Counts the finished tasks, each of which needs a new model.
    pub asked: u64,
    /// A saved scan is being opened, and its own settings will replace the ones here.
    pub opening: bool,
    /// The mesh last made of this scan, and whether the frames are still where they were then.
    pub made: Option<Arc<Made>>,
    pub fits: bool,
    /// The mesh is shown, as long as there is one of the scan as it is now, instead of the points
    /// or the live surface.
    pub show_mesh: bool,
    /// What is chosen on it and was done to it. Goes with it.
    pub editing: Editing,
    /// Another scan is being added to this one or put in place, and someone has to say how they fit.
    pub adding: Option<Adding>,
    /// That is what the work there is now is for.
    pub putting: bool,
    /// That is what the work there is now is for.
    pub matching: bool,
    /// The scan is compared with a reference.
    pub comparing: Option<Comparing>,
    /// The small pieces that were found last, to be marked.
    pub stray: Option<Arc<Stray>>,
    /// What somebody measured on it. Kept with the scan.
    pub inspect: Arc<Kept>,
}

impl Joining {
    /// The distances used, in mm.
    pub fn used(&self) -> [f64; 2] {
        let [near, far] = self.range;
        [near, if far == scan::RANGE[1] { self.reach } else { far }]
    }

    /// Takes over the distances a saved scan was made with.
    pub fn uses(&mut self, [near, far]: [f64; 2]) {
        let all = scan::RANGE[1];
        (self.range, self.reach) = ([near, far.min(all)], far.max(all));
    }

    /// Scanning waits by itself until someone picks the scanner up.
    pub fn resting(&self) -> bool {
        self.on && self.still
    }

    /// Nobody wants to know any more where another pass would help.
    pub fn put_away(&mut self) {
        (self.checking, self.advising, self.cover, self.thin) = (false, false, None, None);
    }

    /// The small pieces that were found are those of the scan as it is now.
    pub fn stray_now(&self) -> bool {
        self.stray.as_ref().is_some_and(|f| !self.on && self.stands(f.model) && f.basis == Basis::of(self))
    }

    /// The mesh shows the scan as it is now.
    pub fn mesh_current(&self) -> bool {
        self.fits && self.made.as_ref().is_some_and(|m| m.cut_as(&self.finish))
    }

    /// The mesh that was made, as long as it is wanted and up to date.
    pub fn the_mesh(&self) -> Option<&Arc<Model>> {
        self.made.as_ref().filter(|_| self.show_mesh && self.mesh_current()).map(|m| &m.model)
    }

    /// What comparing has to show, as long as the scan is still the one that was compared.
    fn compared(&self) -> Option<&Arc<Model>> {
        self.comparing.as_ref().filter(|c| c.shown && c.current(self)).map(|c| c.model())
    }

    /// The mesh with the thickness of its walls as colours, while somebody looks at that.
    fn thick_mesh(&self) -> Option<&Arc<Model>> {
        self.the_mesh().and_then(|_| self.editing.walls(self.made.as_ref())).map(|w| w.0)
    }

    /// What is to be drawn: two scans being put together, a comparison if that is wanted, the
    /// mesh, else the points or the live surface.
    pub fn drawn(&self, compared: bool) -> Option<&Arc<Model>> {
        self.adding.as_ref().map(|a| &a.models[a.look]).or(self.compared().filter(|_| compared)).or(self.thick_mesh()).or(self.the_mesh()).or(self.model.as_ref())
    }

    /// The model is one that EXStar made. There are no frames to it, so it cannot be built
    /// another way.
    pub fn shown(&self) -> bool {
        self.frames == 0 && self.model.as_ref().is_some_and(|m| m.frames == 0)
    }

    /// Leaves the scan there was, for a new one or another one. Its frames stay on disk.
    pub fn forget(&mut self) {
        // Of several in a row, only the first had a scan.
        if self.saved.is_some() && self.left.is_none() {
            self.left = Some((self.start, self.finish.clone(), self.markers.clone()));
        }
        self.start += 1;
        (self.still, self.hint, self.object) = (false, None, None);
        self.put_away();
        self.frames = 0;
        (self.problem, self.unwritten) = (None, None);
        self.table = false;
        self.turned = 0;
        self.drop_model();
        self.saved = None;
        self.report = None;
        self.drop_mesh();
        self.until = None;
        self.opening = false;
        (self.adding, self.putting, self.comparing, self.stray, self.inspect) = (None, false, None, None, Arc::default());
        self.tasks.clear();
        self.cancel = self.job.is_some();
    }

    /// What was drawn on the model there was does not go with the next one.
    pub fn drop_model(&mut self) {
        self.first = self.model.take().map_or(self.first, |m| m.version + 1);
    }

    /// The same for a mesh, which can be newer than the model it was made of.
    pub fn drop_mesh(&mut self) {
        self.first = self.made.take().map_or(self.first, |m| self.first.max(m.model.version + 1));
        (self.fits, self.editing) = (false, self.editing.next());
    }

    /// Puts the scan somewhere else; `what` is for the person who may want to take that back.
    pub fn put(&mut self, what: &str, place: Pose) {
        self.finish.placing.put(what, place);
        self.stand();
    }

    /// Everything there is of the scan goes where it was put.
    pub fn stand(&mut self) {
        let place = self.finish.placing.now();
        if let Some(m) = self.model.as_mut().filter(|m| m.place != place) {
            let from = m.version;
            *m = Arc::new(m.standing(&place));
            Arc::make_mut(&mut self.inspect).stood(from, m.version);
            // Until the program has put it upright, nothing that is drawn on it will do.
            if self.turned != u64::MAX {
                self.turned = m.version;
            }
        }
        if let Some(made) = self.made.as_mut().filter(|m| m.model.place != place) {
            let (from, model) = (made.model.level, Arc::new(made.model.standing(&place)));
            self.editing.moved(&from, &model.level);
            *made = Arc::new(made.with(model));
        }
        if let Some(c) = &mut self.comparing {
            c.stand(&place);
        }
    }

    /// The scan may have been moved since this began to be built.
    fn standing(&self, m: &Arc<Model>, before: Option<u64>) -> Arc<Model> {
        let place = self.finish.placing.now();
        // A later model always has a higher number.
        if m.place == place && before.is_none_or(|v| m.version >= v) { m.clone() } else { Arc::new(m.standing(&place)) }
    }

    /// Shows a model that was just built. `turned` tells that the program levelled it anew.
    pub fn take_model(&mut self, model: &Arc<Model>, turned: bool) {
        let model = self.standing(model, self.model.as_ref().map(|m| m.version));
        if turned {
            self.turned = model.version;
        }
        self.model = Some(model);
    }

    /// The same for a mesh that was made, read or edited.
    pub fn take_mesh(&mut self, made: Arc<Made>) {
        let model = self.standing(&made.model, self.made.as_ref().map(|m| m.model.version));
        self.made = Some(if Arc::ptr_eq(&model, &made.model) { made } else { Arc::new(made.with(model)) });
    }

    /// What was drawn on this version of the model still fits the one there is. The mesh has a
    /// number of its own, and fits as long as the frames are where they were.
    pub fn stands(&self, version: u64) -> bool {
        (self.turned.max(self.first)..ASIDE).contains(&version) || self.fits && self.made.as_ref().is_some_and(|m| m.model.version == version)
            || self.thick_mesh().is_some_and(|m| m.version == version)
            || self.comparing.as_ref().is_some_and(|c| c.current(self) && c.stands(version))
    }

    /// The work that is going on or waiting is for a comparison.
    pub fn comparison(&self) -> bool {
        self.busy() && self.matching
    }

    /// Some work on a saved scan is going on or waiting.
    pub fn busy(&self) -> bool {
        self.job.is_some() || !self.tasks.is_empty()
    }

    /// Another scan is being put together with this one, or how is being asked.
    pub fn pairing(&self) -> bool {
        self.adding.is_some() || self.putting && self.busy()
    }

    /// Nothing is being worked on, and the model shows all that was scanned and chosen.
    pub fn ready(&self) -> bool {
        let current = |m: &Arc<Model>| !m.behind && !m.unchecked && m.frames == self.frames && m.asked == self.asked && m.markers == self.markers && m.finish.same_model(&self.finish);
        !self.busy() && (self.frames == 0 || self.model.as_ref().is_some_and(current))
    }
}

/// Distance between the points of a new scan in mm, unless something else was chosen: the finest
/// the window offers.
pub const DETAIL: f64 = 0.5;

/// What new scans begin with, beside the kinds of stickers and tags. The one that is open may have
/// come with others.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Usual {
    pub spacing: f64,
    pub range: [f64; 2],
    pub points: bool,
}

pub struct State {
    pub seq: u64,
    /// There is something to get images from.
    pub scanner: bool,
    /// Start has been pressed and Stop has not.
    pub wanted: bool,
    /// The program is about to end.
    pub quit: bool,
    /// White light and colour camera, switched together.
    pub color: bool,
    /// Whether the infrared floodlight is on, by the last order the scanner confirmed. None when
    /// one failed: it may be on then.
    pub floodlight: Option<bool>,
    pub phase: &'static str,
    /// Why the last session ended, when it was not the Stop button, and other news.
    pub message: Option<Said>,
    pub exposure: u32,
    /// Tells with sounds how the scan goes.
    pub sounds: bool,
    /// How many steps brighter than usual the infrared images should be; see `BRIGHTNESS`.
    pub brightness: i32,
    pub tilt_deg: Option<[f64; 3]>,
    /// Whether something fixed to the scanner says where it is.
    pub outside: outside_device::Told,
    /// The stickers and tags in the last pictures; none when nothing was looked for.
    pub seen: Option<Count>,
    /// The kinds of stickers and tags new scans look for. The one that is open may have come
    /// with others.
    pub markers: Ticked,
    pub usual: Usual,
    /// What computes the depth.
    pub engine: String,
    pub session: u64,
    /// When a page last asked for something.
    pub viewer_seen: Option<Instant>,
    pub views: [View; 4],
    /// The latest infrared pair waiting for the depth thread.
    pub pair: Option<(u64, Frame, Frame)>,
    /// The same from a scanner that makes its depth itself.
    pub ready: Option<(u64, Ready)>,
    /// The latest colour pictures by frame, for the model.
    pub pictures: VecDeque<(u32, Arc<Vec<u8>>)>,
    pub joining: Joining,
    /// Counts the changes to what scans and projects there are and what they are called.
    pub listed: u64,
    /// The scans of the project that are only looked at.
    pub others: Others,
    pub desk: calibrate::Desk,
    /// A few words about the assistant for the window, which asks it for the rest.
    pub chat: serde_json::Value,
    /// How an agent asked to show the model, with a count that tells one time from the next.
    pub view: serde_json::Value,
    /// The workspace that was chosen last; see `workspace`.
    pub place: Workspace,
}

/// What the window and the page are for now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Workspace {
    /// Everything about the scanner, with the points.
    #[default]
    Scanning,
    /// From the points to the finished mesh.
    Processing,
    /// Looking at the result and measuring it. Nothing of the scan changes here.
    Inspection,
}

impl Workspace {
    pub const ALL: [Workspace; 3] = [Workspace::Scanning, Workspace::Processing, Workspace::Inspection];

    pub fn name(self) -> &'static str {
        ["scanning", "processing", "inspection"][self as usize]
    }
}

impl State {
    /// No page is asking for images.
    pub fn unwatched(&self) -> bool {
        self.viewer_seen.is_none_or(|t| t.elapsed() > VIEWER_TIMEOUT)
    }

    /// Which workspace is open. The lights are on in the one for scanning only, and two scans are
    /// put together in the one for processing only.
    pub fn workspace(&self) -> Workspace {
        match () {
            () if self.wanted || self.joining.on || self.desk.looking() || self.desk.working() => Workspace::Scanning,
            () if self.joining.pairing() => Workspace::Processing,
            () => self.place,
        }
    }

    /// What is to be drawn. A comparison is something to look at, so it shows in Inspection only.
    pub fn drawn(&self) -> Option<&Arc<Model>> {
        self.joining.drawn(self.workspace() == Workspace::Inspection)
    }

    /// Switches the scanner on to look.
    pub fn look(&mut self) {
        (self.wanted, self.place, self.joining.show_mesh) = (true, Workspace::Scanning, false);
    }

    /// Starts joining frames, if that is possible, with the scanner if it is off.
    pub fn scan(&mut self) {
        if self.joining.unavailable.is_none() && self.scanner && !self.desk.looking() && !self.desk.working() {
            // There is no going on with a model of EXStar.
            if self.joining.shown() {
                self.begin();
            }
            self.joining.adding = None;
            self.joining.put_away();
            (self.joining.on, self.joining.until) = (true, None);
            self.look();
        }
    }

    /// Keeps how the scan looks that is about to be left, to show it beside the next one.
    pub fn leave_look(&mut self) {
        let j = &self.joining;
        if let (Some(_), Some((name, _)), Some(model)) = (&j.project, &j.saved, j.the_mesh().or(j.model.as_ref())) {
            self.others.left = Some((name.clone(), model.clone()));
        }
    }

    /// Leaves the scan there is for an empty one.
    pub fn begin(&mut self) {
        self.leave_look();
        self.joining.forget();
        (self.place, self.joining.show_mesh) = (Workspace::Scanning, false);
        self.joining.finish.cuts.clear();
        self.joining.finish.placing = Default::default();
        self.fresh();
    }

    /// Takes over what new scans begin with.
    pub fn fresh(&mut self) {
        let (j, usual) = (&mut self.joining, self.usual);
        j.finish.points = usual.points;
        (j.spacing, j.next_spacing, j.range) = (usual.spacing, usual.spacing, usual.range);
        j.reach = scan::RANGE[1];
        j.markers = self.markers.clone();
        j.kept = j.finish.clone();
    }

    pub fn pause(&mut self) {
        self.joining.on = false;
        (self.joining.still, self.joining.hint) = (false, None);
        self.joining.problem = None;
    }

    pub fn brighter(&mut self, steps: i32) {
        self.brightness = (self.brightness + steps).clamp(*BRIGHTNESS.start(), *BRIGHTNESS.end());
    }

    /// A button on the scanner was pressed: `how` is 1 for once, 2 for twice, 3 for long.
    /// The middle one goes from off to looking, to scanning, to pausing, and with a long
    /// press back to off. The others make the images darker and brighter. `running` is
    /// whether the scanner was on when it was pressed.
    fn press(&mut self, running: bool, button: usize, how: u8) {
        // The lights are never on without a page watching. If someone pressed Stop or Start
        // on the page meanwhile, that counts.
        if self.unwatched() || running != self.wanted {
            return;
        }
        let busy = self.joining.job.is_some() || !self.joining.tasks.is_empty();
        match (button, how) {
            (1, 1) if !self.wanted && self.scanner && !self.desk.working() && !self.joining.pairing() => self.look(),
            (1, 1) if !self.wanted => {}
            (1, 1) if self.joining.on => self.pause(),
            (1, 1) if !busy => self.scan(),
            (1, 3) => self.wanted = false,
            (0, 1) => self.brighter(-1),
            (2, 1) => self.brighter(1),
            _ => {}
        }
    }

    /// What the light on the scanner should show: green while frames find their place, red
    /// when they do not, blue when not scanning. Too near or
    /// too far it goes to and fro between red and green.
    pub fn signal(&self) -> Signal {
        match &self.joining {
            _ if self.desk.guiding() => self.desk.signal(),
            j if !j.on || j.still => Signal::Blue,
            j if matches!(j.hint, Some(Hint::Near | Hint::Far)) => if coach::blink() { Signal::Green } else { Signal::Red },
            j if j.problem.is_some() => Signal::Red,
            _ => Signal::Green,
        }
    }
}

/// How much brighter `brightness` steps are.
pub fn wish(brightness: i32) -> f64 {
    1.25f64.powi(brightness)
}

pub struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// The places that something fixed to the scanner sends.
    pub outside: Arc<outside_device::Desk>,
}

impl Shared {
    pub fn new() -> Self {
        let state = State {
            seq: 1,
            scanner: true,
            wanted: false,
            quit: false,
            color: true,
            floodlight: Some(false),
            phase: "off",
            message: None,
            exposure: 0,
            brightness: 0,
            tilt_deg: None,
            outside: Default::default(),
            seen: None,
            markers: Ticked::default(),
            // Points while scanning; a mesh is made of them afterwards.
            usual: Usual { spacing: DETAIL, range: scan::RANGE, points: true },
            sounds: false,
            engine: String::new(),
            session: 0,
            viewer_seen: None,
            views: Default::default(),
            pair: None,
            ready: None,
            pictures: VecDeque::new(),
            joining: Joining {
                unavailable: None,
                on: false,
                frames: 0,
                object: None,
                until: None,
                problem: None,
                still: false,
                hint: None,
                checking: false,
                advising: false,
                cover: None,
                thin: None,
                spacing: DETAIL,
                next_spacing: DETAIL,
                left: None,
                unwritten: None,
                range: scan::RANGE,
                reach: scan::RANGE[1],
                markers: Ticked::default(),
                table: false,
                turned: 0,
                first: 0,
                finish: Finish { points: true, ..Finish::default() },
                kept: Finish { points: true, ..Finish::default() },
                start: 0,
                model: None,
                complete: false,
                saved: None,
                project: None,
                tasks: VecDeque::new(),
                job: None,
                cancel: false,
                baking: None,
                report: None,
                asked: 0,
                opening: false,
                made: None,
                adding: None,
                comparing: None,
                stray: None,
                inspect: Arc::default(),
                matching: false,
                putting: false,
                fits: false,
                show_mesh: false,
                editing: Editing::default(),
            },
            listed: 0,
            others: Others::default(),
            desk: calibrate::Desk::default(),
            place: Workspace::default(),
            chat: serde_json::Value::Null,
            view: serde_json::Value::Null,
        };
        Shared { state: Mutex::new(state), changed: Condvar::new(), outside: Arc::default() }
    }

    /// A thread that failed while holding the state must not take the others along: they
    /// still have to turn the lights off.
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until something changes, or for the given time.
    pub fn wait<'a>(&self, state: MutexGuard<'a, State>, time: Duration) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(state, time).unwrap_or_else(PoisonError::into_inner).0
    }

    /// The model with everything seen so far, for files and measuring. The one that is drawn
    /// while scanning can be some frames behind in places, and does not close there.
    pub fn model(&self) -> Option<Arc<Model>> {
        const LONGEST: Duration = Duration::from_secs(5);
        let until = Instant::now() + LONGEST;
        let mut state = self.lock();
        // While a saved scan is worked on no newer one comes.
        while state.joining.model.as_ref().is_some_and(|m| m.behind) && !state.joining.busy() && !state.quit && Instant::now() < until {
            state.joining.complete = true;
            state = self.wait(state, Duration::from_millis(100));
        }
        state.joining.model.clone()
    }

    /// The model a file of this kind is made of: the mesh that was made if it is up to date,
    /// whatever is shown; for points alone the points.
    pub fn filed(&self, kind: &str) -> Option<Arc<Model>> {
        let made = { let s = self.lock(); s.joining.made.clone().filter(|_| kind != "asc" && s.joining.mesh_current()) };
        made.map(|m| m.model.clone()).or_else(|| self.model())
    }

    /// Changes the state and tells every waiting thread and page.
    pub fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.lock();
        change(&mut state);
        state.seq += 1;
        self.changed.notify_all();
    }

    pub fn show(&self, view: usize, frame: u32, (width, height): (usize, usize), data: Vec<u8>, geometry: Value) {
        self.update(|s| {
            let seq = s.seq + 1;
            let v = &mut s.views[view];
            v.times.push_back(Instant::now());
            if v.times.len() > 20 {
                v.times.pop_front();
            }
            (v.seq, v.frame, v.width, v.height, v.data, v.geometry) = (seq, frame, width, height, Arc::new(data), geometry);
        });
    }
}

/// Half-size infrared image. A pixel is 255 if any of its four was overexposed, so
/// averaging cannot hide it; otherwise it stays below that.
fn half_size(image: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(WIDTH * HEIGHT / 4);
    for rows in image.chunks_exact(2 * WIDTH) {
        let (a, b) = rows.split_at(WIDTH);
        for (a, b) in a.chunks_exact(2).zip(b.chunks_exact(2)) {
            let four = [a[0], a[1], b[0], b[1]];
            let mean = (four.iter().map(|&v| u16::from(v)).sum::<u16>() / 4) as u8;
            out.push(if four.iter().any(|&v| v >= 250) { 255 } else { mean });
        }
    }
    out
}

fn publish(shared: &Shared, frame: &Frame) {
    calibrate::keep(shared, frame);
    // The right infrared and the colour camera are mounted upside down.
    let half = (WIDTH / 2, HEIGHT / 2);
    let data = match frame.camera {
        0 => half_size(&frame.data).into_iter().rev().collect(),
        1 => half_size(&frame.data),
        _ => capture::upright_color(&frame.data),
    };
    if frame.camera as usize == COLOR {
        joiner::keep_picture(shared, frame.id, &data);
    }
    shared.show(frame.camera as usize, frame.id, half, data, Value::Null);
}

fn expose<T: Wire>(link: &mut Link<T>, shared: &Shared, exposure: u32) {
    let errors = capture::set_ir_exposure(link, exposure);
    shared.update(|s| {
        s.exposure = exposure;
        if let Some(e) = errors.first() {
            s.message = Some(Said::bad(format!("exposure: {e}")));
        }
    });
}

/// The presses that count. Holding the middle button turns everything off, and that holds
/// however long ago it was.
fn counting(how: [u8; 3], recent: bool) -> [u8; 3] {
    if recent { how } else { [0, if how[1] == 3 { 3 } else { 0 }, 0] }
}

/// The buttons and the light on the scanner itself.
#[derive(Default)]
struct Handle {
    /// When the buttons were last read. The scanner keeps presses until then.
    read: Option<Instant>,
    /// Not before this, after something went wrong.
    again: Option<Instant>,
    shown: Option<Signal>,
}

impl Handle {
    fn tend<T: Wire>(&mut self, link: &mut Link<T>, running: bool, shared: &Shared) {
        if self.read.is_some_and(|t| t.elapsed() < BUTTONS_EVERY) || self.again.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let pressed = capture::buttons(link);
        // What was pressed long ago, or before this program began, no longer counts.
        let recent = self.read.replace(Instant::now()).is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        let signal = match pressed {
            Ok(how) => {
                let how = counting(how, recent);
                if how != [0; 3] {
                    shared.update(|s| how.iter().enumerate().for_each(|(button, &how)| s.press(running, button, how)));
                }
                shared.lock().signal()
            }
            Err(_) => return self.fail(),
        };
        self.show(link, signal);
    }

    fn show<T: Wire>(&mut self, link: &mut Link<T>, signal: Signal) {
        if self.shown != Some(signal) {
            match capture::set_signal(link, signal) {
                Ok(()) => self.shown = Some(signal),
                Err(_) => self.fail(),
            }
        }
    }

    /// Scanning works without buttons and light, so it must not wait for them often. If the
    /// scanner is gone, the missing images tell.
    fn fail(&mut self) {
        (self.shown, self.read, self.again) = (None, None, Some(Instant::now() + Duration::from_secs(10)));
    }
}

/// Set to 1 it allows the infrared floodlight while scanning. Off until it was tried on a scanner.
const FLOODLIGHT: &str = "EINSTAR_FLOODLIGHT";

/// Runs the scanner until Stop, a closed page, or a fault. Returns why it ended, if it
/// was not Stop.
fn stream<T: Wire>(link: &mut Link<T>, images: &mut dyn Images, handle: &mut Handle, shared: &Shared) -> Option<Said> {
    let mut auto = AutoExposure::new(2000);
    auto.want(wish(shared.lock().brightness));
    let mut color = shared.lock().color;
    // The calibration board has its own light, and brightness is not adjusted to it.
    let board = shared.lock().desk.guiding();
    if board {
        auto = AutoExposure::new(capture::BOARD_EXPOSURE);
        // That is the floodlight, too, and it is not confirmed yet.
        shared.update(|s| s.floodlight = None);
    }
    if let Err(e) = if board { capture::start_board(link) } else { capture::start(link, auto.exposure, color) } {
        return Some(Said::bad(format!("The scanner did not start: {e}")));
    }
    shared.update(|s| {
        s.phase = "on";
        s.exposure = auto.exposure;
        s.floodlight = Some(board);
    });
    let session = shared.lock().session;
    let mut reason = Some(Said::bad("The scanner stopped sending images."));
    let mut last_frame = Instant::now();
    let mut lies: Option<Instant> = None;
    let mut held: [Option<Frame>; 2] = [None, None];
    // The exposure follows the floodlight only once there are images.
    let (mut floodlight, mut lit, mut images_came) = (!board && std::env::var(FLOODLIGHT).is_ok_and(|v| v == "1"), false, false);
    // Whether the white light may be on: also when switching it off failed.
    let mut white = color;
    let gone = images.pump(&mut |frame| {
        if let Some(frame) = frame {
            last_frame = Instant::now();
            images_came = true;
            if let Some(next) = auto.update(&frame).filter(|_| !board) {
                expose(link, shared, next);
            }
            // One more colour image can arrive just after switching it off.
            if frame.camera as usize != COLOR || color {
                publish(shared, &frame);
            }
            if frame.camera < 2 && !board {
                let camera = frame.camera as usize;
                held[camera] = Some(frame);
                if let [Some(a), Some(b)] = &held {
                    if a.id == b.id {
                        let (a, b) = (held[0].take().unwrap(), held[1].take().unwrap());
                        shared.update(|s| s.pair = Some((session, a, b)));
                    }
                }
            }
        }
        handle.tend(link, true, shared);
        let (wanted, unwatched, color_wanted, brightness, resting, find) = {
            let s = shared.lock();
            (s.wanted && !s.desk.waiting(), s.unwatched(), s.color && !s.joining.resting(), s.brightness, s.joining.resting(), !s.color && !s.joining.markers.none())
        };
        // Before anything else, so that no light goes on at the end.
        if !wanted || QUIT.load(Ordering::SeqCst) {
            reason = None;
            return false;
        }
        if unwatched {
            reason = Some(Said::look(UNWATCHED));
            return false;
        }
        if lies.is_some_and(|t| t.elapsed() > LEFT) {
            reason = Some(Said::look(FORGOTTEN));
            return false;
        }
        if resting != lies.is_some() {
            match capture::set_slow(link, resting) {
                // Going slower is not needed, but it must not stay slow: that is tried again.
                Err(e) if !resting => {
                    crate::log::note(&e);
                    lies = Some(Instant::now());
                }
                result => {
                    lies = resting.then(Instant::now);
                    if let Err(e) = result {
                        crate::log::note(&e);
                    }
                }
            }
        }
        if let Some(next) = auto.want(wish(brightness)).filter(|_| !board) {
            expose(link, shared, next);
        }
        // Instead of the white light, never with it, and only when there is something to find. It
        // stays while the scanner lies still: a change of light could look like picking it up.
        let light = floodlight && images_came && find && !white;
        if lit != light {
            let result = capture::set_floodlight(link, light);
            shared.update(|s| s.floodlight = result.is_ok().then_some(light));
            match result {
                Ok(()) => lit = light,
                // It was tried three times. The end of a session turns everything off and checks that.
                Err(e) if !light => {
                    reason = Some(Said::bad(format!("The infrared floodlight could not be switched off: {e}")));
                    return false;
                }
                // Part of it may be on, so it is switched off next, and not tried again in this session.
                Err(e) => {
                    crate::log::note(&format!("infrared floodlight: {e}"));
                    (floodlight, lit, last_frame) = (false, true, Instant::now());
                }
            }
            auto.floodlit(lit);
        }
        if color != color_wanted && !lit {
            color = color_wanted;
            let result = capture::set_color(link, color);
            white = color || result.is_err();
            // It switches by itself when the scanner is put down; that must not wipe a message
            // about something else.
            shared.update(|s| match result {
                Ok(()) => drop(s.message.take_if(|m| m.starts_with("Colour light: "))),
                Err(e) => s.message = Some(Said::bad(format!("Colour light: {e}"))),
            });
        }
        last_frame.elapsed() < STREAM_TIMEOUT
    });
    gone.map(Said::bad).or(reason)
}

/// Ctrl+C, or closing the console window, first lets the lights be turned off.
#[cfg(windows)]
pub fn catch_exit() {
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }
    extern "system" fn handler(event: u32) -> i32 {
        QUIT.store(true, Ordering::SeqCst);
        let what = match event {
            0 | 1 => "Ctrl+C or Ctrl+Break",
            2 => "the console it was started from was closed",
            _ => "Windows signs out or shuts down",
        };
        crate::log::note(&format!("the program ends: {what}"));
        // Windows ends the process when this returns after a closed window.
        let started = Instant::now();
        while !FINISHED.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        1
    }
    // SAFETY: the handler runs on a thread of its own and lives as long as the process.
    unsafe {
        // A program that ignores Ctrl+C passes that on to what it starts; undo it.
        SetConsoleCtrlHandler(None, 0);
        SetConsoleCtrlHandler(Some(handler), 1);
    }
}

#[cfg(not(windows))]
pub fn catch_exit() {}

/// Ends the program as Ctrl+C does.
pub fn quit() {
    QUIT.store(true, Ordering::SeqCst);
}

/// Ctrl+C or a closed console was seen, after `catch_exit`.
pub fn quitting() -> bool {
    QUIT.load(Ordering::SeqCst)
}

/// Everything is off, so the program may end.
pub fn finished() {
    FINISHED.store(true, Ordering::SeqCst);
}

/// Where the images come from.
pub trait Source {
    /// Whether there is anything at all.
    fn ready(&self) -> bool {
        true
    }

    /// Whether it hands over finished depth, as `State::ready`, and not infrared pairs.
    fn makes_depth(&self) -> bool {
        false
    }

    /// Whether someone holds it in the hand.
    fn held(&self) -> bool {
        false
    }

    /// Tells one scanner from another.
    fn name(&mut self) -> String {
        "recording".into()
    }

    /// Why there is nothing, if that should be told.
    fn trouble(&self) -> Option<Said> {
        None
    }

    /// Sends images until they are no longer wanted. Returns why it ended, if it was not
    /// Stop.
    fn play(&mut self, shared: &Shared) -> Option<Said>;

    /// Everything off. Returns what went wrong and whether the lights are off.
    fn rest(&mut self) -> (Vec<String>, bool) {
        (Vec::new(), true)
    }

    /// Called often while no images are wanted.
    fn idle(&mut self, _: &Shared) {}
}

pub struct Scanner<'a, T: Wire> {
    link: &'a mut Link<T>,
    images: Box<dyn Images + 'a>,
    before: Before,
    handle: Handle,
}

impl<'a, T: Wire> Scanner<'a, T> {
    pub fn new(link: &'a mut Link<T>, iface: &Interface) -> Result<Self, String> {
        let images = iface.endpoint::<Bulk, In>(capture::EP_STREAM_IN).map_err(|e| format!("endpoint 83: {e}"))?;
        Self::over(link, Box::new(images))
    }

    /// With pictures that come another way than through a USB cable.
    pub fn over(link: &'a mut Link<T>, images: Box<dyn Images + 'a>) -> Result<Self, String> {
        let before = Before::read(link)?;
        Ok(Scanner { link, images, before, handle: Handle::default() })
    }
}

impl<T: Wire> Source for Scanner<'_, T> {
    fn held(&self) -> bool {
        true
    }

    fn name(&mut self) -> String {
        self.link.serial().unwrap_or_default()
    }

    fn play(&mut self, shared: &Shared) -> Option<Said> {
        stream(self.link, &mut *self.images, &mut self.handle, shared)
    }

    fn rest(&mut self) -> (Vec<String>, bool) {
        let result = self.before.restore(self.link);
        // A press from before this must not switch the lights on again.
        self.handle.read = None;
        if result.1 {
            self.handle.show(self.link, Signal::Blue);
        }
        result
    }

    fn idle(&mut self, shared: &Shared) {
        self.handle.tend(self.link, false, shared);
    }
}

/// Plays the frames of a capture directory as if they came from the scanner, forwards and
/// backwards by turns so that nothing jumps.
pub struct Replay {
    /// Right infrared, left infrared, and colour if there is any.
    frames: Vec<[Vec<u8>; 3]>,
    next_id: u32,
}

impl Replay {
    pub fn new(dir: &Path) -> Result<Self, String> {
        let read = |stem: &String| {
            let (right, left) = depth::read_pair(dir, stem)?;
            Ok([right, left, depth::read_gray(&dir.join(format!("{stem}_color.png"))).unwrap_or_default()])
        };
        let frames: Vec<_> = depth::list(dir)?.iter().map(read).collect::<Result<_, String>>()?;
        if frames.is_empty() {
            return Err(format!("{}: no frames", dir.display()));
        }
        Ok(Replay { frames, next_id: 0 })
    }
}

impl Source for Replay {
    fn play(&mut self, shared: &Shared) -> Option<Said> {
        shared.update(|s| s.phase = "on");
        let (session, n) = (shared.lock().session, self.frames.len());
        for k in (0..n).chain((1..n.saturating_sub(1)).rev()).cycle() {
            let started = Instant::now();
            let (wanted, unwatched, color) = {
                let s = shared.lock();
                (s.wanted && !s.desk.waiting(), s.unwatched(), s.color)
            };
            if !wanted || QUIT.load(Ordering::SeqCst) {
                return None;
            }
            if unwatched {
                return Some(Said::look(UNWATCHED));
            }
            self.next_id += 1;
            let make = |camera: usize| Frame::new(camera as u8, self.next_id, self.frames[k][camera].clone());
            let (right, left) = (make(0), make(1));
            publish(shared, &right);
            publish(shared, &left);
            if color && !self.frames[k][COLOR].is_empty() {
                publish(shared, &make(COLOR));
            }
            shared.update(|s| s.pair = Some((session, right, left)));
            // About as fast as the scanner.
            std::thread::sleep(Duration::from_millis(90).saturating_sub(started.elapsed()));
        }
        None
    }
}

/// No scanner: saved scans can still be looked at and refined.
/// With the reason, if there is one but it could not be used.
pub struct Absent(pub Option<String>);

impl Source for Absent {
    fn ready(&self) -> bool {
        false
    }

    fn trouble(&self) -> Option<Said> {
        self.0.clone().map(Said::bad)
    }

    fn play(&mut self, _: &Shared) -> Option<Said> {
        Some(Said::bad("There is no scanner."))
    }
}

/// Runs `work` on a thread of its own. Should it ever fail, the page says so and the
/// lights go off, instead of everything just standing still.
fn spawn(shared: &Arc<Shared>, name: &'static str, work: impl FnOnce(&Shared) + Send + 'static) -> std::sync::mpsc::Receiver<()> {
    let (done, ended) = sync_channel(1);
    let shared = shared.clone();
    std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&shared)));
        if result.is_err() {
            shared.update(|s| {
                s.wanted = false;
                s.scanner = false;
                s.pause();
                s.desk.stop();
                s.joining.job = None;
                s.joining.unavailable = Some(format!("the {name} part of the program failed"));
                s.message = Some(Said::bad(format!("The {name} part of the program failed. Start it again; the frames scanned so far are saved.")));
            });
        }
        let _unused = done.send(());
    });
    ended
}

/// Turns the lights off, again and again for a while if the scanner does not confirm it.
fn until_off(source: &mut dyn Source, most: Duration, pause: Duration) -> (Vec<String>, bool) {
    let started = Instant::now();
    loop {
        let result = source.rest();
        if result.1 || started.elapsed() >= most {
            return result;
        }
        std::thread::sleep(pause);
    }
}

/// Serves the page until Ctrl+C. Without a calibration only saved scans can be used.
pub fn run(source: &mut dyn Source, calib: Option<Calibration>, port: u16, scans: &Path) -> Result<Value, String> {
    // A program that starts itself again holds the port for another moment.
    let bind = || TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    let listener = (0..10).find_map(|_| bind().ok().or_else(|| { std::thread::sleep(Duration::from_millis(200)); None }));
    let listener = listener.map_or_else(bind, Ok).map_err(|e| format!("port {port}: {e} (is another live view open?)"))?;
    // Where it is should not depend on where the program was started from.
    let scans: PathBuf = std::path::absolute(scans).map_err(|e| format!("{}: {e}", scans.display()))?;
    // Also covers lights left on by a run that was killed.
    let (mut errors, mut lights_off) = source.rest();
    let _first = crate::project::recover(&scans);
    let (store, news) = calib.map(|c| calibrate::Store::open(&scans, &source.name(), c)).unzip();
    let live = store.as_ref().map(|s| depth::Live::new(s.current().clone())).transpose()?;

    let shared = Arc::new(Shared::new());
    catch_exit();
    let card = live.as_ref().map_or_else(Card::open, |l| l.card.clone());
    {
        let mut state = shared.lock();
        state.floodlight = lights_off.then_some(false);
        state.scanner = source.ready() && (live.is_some() || source.makes_depth());
        state.engine = live.as_ref().map(|l| l.engine.clone()).unwrap_or_default();
        state.joining.unavailable = card.as_ref().err().cloned();
        (state.desk.store, state.message) = (store, news.flatten().or_else(|| source.trouble()));
        state.markers = Ticked::load(&scans);
        // The eyes are on the object then. A recording plays the same again and again.
        state.sounds = coach::load(&scans).unwrap_or(source.held());
        state.joining.markers = state.markers.clone();
    }
    crate::app::show(&shared, card.as_ref().ok(), &scans);
    let card_for_others = card.as_ref().ok().cloned();
    let (build, work) = sync_channel(1);
    let folder = scans.clone();
    let depth_ended = spawn(&shared, "depth", move |shared| joiner::depth_loop(shared, live, card, folder, build));
    spawn(&shared, "model", move |shared| joiner::build_loop(shared, &work));
    spawn(&shared, "calibration", calibrate::work_loop);
    spawn(&shared, "advice", thin::work_loop);
    let folder = scans.clone();
    spawn(&shared, "outside", move |shared| outside_device::run(shared, &folder));
    let (folder, room) = (scans.clone(), card_for_others);
    spawn(&shared, "others", move |shared| others::run(shared, room, folder));
    let server_shared = shared.clone();
    std::thread::spawn(move || server::run(&server_shared, &scans, &listener));
    eprintln!("live view: http://127.0.0.1:{port}  (Ctrl+C to quit)");

    let mut sessions = 0;
    let mut tried = Instant::now();
    while !quitting() {
        // Keeps trying for as long as the lights may be on.
        if !lights_off && tried.elapsed() > Duration::from_secs(1) {
            (errors, lights_off) = source.rest();
            tried = Instant::now();
            if lights_off {
                shared.update(|s| (s.phase, s.message, s.floodlight) = ("off", None, Some(false)));
            }
        }
        {
            let state = shared.lock();
            if !state.wanted {
                drop(shared.wait(state, Duration::from_millis(100)));
                source.idle(&shared);
                continue;
            }
        }
        let mut begun = false;
        shared.update(|s| {
            // Stop can have been pressed in between.
            if !s.wanted {
                return;
            }
            begun = true;
            s.phase = "starting";
            s.message = None;
            s.desk.started();
            s.session += 1;
            s.tilt_deg = None;
            s.views.iter_mut().for_each(|v| v.times.clear());
        });
        if !begun {
            continue;
        }
        sessions += 1;
        // Whatever happens in there, the lights go off below.
        let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| source.play(&shared)));
        let reason = played.unwrap_or_else(|_| Some(Said::bad("The scanner part of the program failed. If it happens again, start the program again.")));
        shared.update(|s| s.phase = "stopping");
        (errors, lights_off) = source.rest();
        tried = Instant::now();
        shared.update(|s| {
            // The guide goes on with its own light, unless Stop was pressed, nobody
            // watches any more or something is wrong.
            s.wanted &= s.desk.waiting() && lights_off && errors.is_empty() && reason.is_none() && !s.unwatched();
            s.session += 1;
            (s.pair, s.ready) = (None, None);
            s.pictures.clear();
            s.pause();
            s.phase = if lights_off { "off" } else { "unknown" };
            s.floodlight = lights_off.then_some(false);
            s.message = match errors.first() {
                Some(e) => Some(Said::bad(format!("Could not confirm that everything is off: {e}"))),
                None => reason.or(s.message.take()),
            };
        });
    }
    // Lets the last frames of a scan reach the disk.
    shared.update(|s| s.quit = true);
    if !lights_off {
        (errors, lights_off) = until_off(source, Duration::from_secs(10), Duration::from_secs(1));
    }
    depth_ended.recv_timeout(Duration::from_secs(3)).ok();
    finished();
    Ok(json!({ "sessions": sessions, "stop_errors": errors, "lights_off": lights_off }))
}

/// Does this when it goes out of scope, also when a test fails there. A scope waits for its
/// threads, so one that runs until it is told to end would keep a failed test from ending.
#[cfg(test)]
pub struct AtEnd<F: Fn()>(pub F);

#[cfg(test)]
impl<F: Fn()> Drop for AtEnd<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_trying_to_turn_the_lights_off() {
        /// Answers only after some tries.
        struct Deaf(usize);
        impl Source for Deaf {
            fn play(&mut self, _: &Shared) -> Option<Said> {
                None
            }
            fn rest(&mut self) -> (Vec<String>, bool) {
                self.0 = self.0.saturating_sub(1);
                (Vec::new(), self.0 == 0)
            }
        }
        let ms = Duration::from_millis;
        assert!(until_off(&mut Deaf(4), ms(5000), ms(1)).1);
        assert!(!until_off(&mut Deaf(usize::MAX), ms(20), ms(1)).1, "gives up in the end");
    }

    #[test]
    fn half_size_keeps_overexposed_pixels() {
        let mut image = vec![100u8; WIDTH * HEIGHT];
        image[WIDTH + 3] = 252;
        let small = half_size(&image);
        assert_eq!((small.len(), small[0], small[1], small[2]), (WIDTH * HEIGHT / 4, 100, 255, 100));
    }

    #[test]
    fn the_scanner_s_buttons_work_only_while_a_page_watches() {
        let shared = Shared::new();
        let mut s = shared.lock();
        let doing = |s: &State| (s.wanted, s.joining.on, s.signal());
        // No page yet.
        s.press(false, 1, 1);
        assert!(!s.wanted);
        s.viewer_seen = Some(Instant::now() + Duration::from_secs(3600));
        s.press(false, 1, 1);
        assert_eq!(doing(&s), (true, false, Signal::Blue));
        // Nothing is added to a scan that is being worked on.
        s.joining.job = Some(Job { what: "Refining", share: 0.0 });
        s.press(true, 1, 1);
        assert_eq!(doing(&s), (true, false, Signal::Blue));
        s.joining.job = None;
        s.press(true, 1, 1);
        assert_eq!(doing(&s), (true, true, Signal::Green));
        s.joining.problem = Some("Lost".into());
        assert_eq!(s.signal(), Signal::Red);
        s.press(true, 1, 1);
        assert_eq!(doing(&s), (true, false, Signal::Blue));
        s.press(true, 1, 3);
        assert_eq!(doing(&s), (false, false, Signal::Blue));
        // Pressed while still running, but Stop came first.
        s.press(true, 1, 1);
        assert!(!s.wanted);
        for (button, times, brightness) in [(2, 5, 3), (0, 1, 2), (0, 9, -3)] {
            (0..times).for_each(|_| s.press(false, button, 1));
            assert_eq!(s.brightness, brightness);
        }
        s.viewer_seen = Instant::now().checked_sub(VIEWER_TIMEOUT * 2);
        s.press(false, 1, 1);
        s.press(false, 2, 1);
        assert_eq!((s.wanted, s.brightness), (false, -3));
    }

    #[test]
    fn an_old_press_can_only_turn_things_off() {
        assert_eq!(counting([1, 1, 2], true), [1, 1, 2]);
        assert_eq!(counting([1, 1, 2], false), [0; 3]);
        assert_eq!(counting([1, 3, 0], false), [0, 3, 0]);
    }

    #[test]
    fn a_failed_part_turns_the_lights_off() {
        let shared = Arc::new(Shared::new());
        shared.lock().wanted = true;
        let ended = spawn(&shared, "test", |shared| {
            let _held = shared.lock();
            panic!("on purpose, while holding the state");
        });
        ended.recv_timeout(Duration::from_secs(60)).unwrap();
        let s = shared.lock();
        assert!(!s.wanted && s.message.as_ref().is_some_and(|m| m.contains("test part")));
    }
}
