//! The 3D mouse: what its cap and its buttons do to the 3D view. Made after SolidCraft
//! (`apps/solidcraft/src/space_mouse.rs` and `crates/ui-egui/src/space_mouse.rs`,
//! MIT OR Apache-2.0): the same axes, speeds, rest and timing, so that the cap feels alike in both.
//! Reading the device is in `hid.rs`; the page of Preferences is in `pages.rs`.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use solidcraft_ui_kit::space_mouse::buttons::{self, Action, Printed};
use solidcraft_ui_kit::space_mouse::{ButtonSet, Calibration, Kind, Report, Settle, Wizard, FULL_SCALE};

/// X, Y, Z and the turns about them, as the device counts: right, towards you, down.
pub type Axes = [i16; 6];
/// Who made a device and which one it is.
pub type Ids = (u16, u16);

/// An axis that was not heard of for this long is at rest: a held cap repeats its reports.
pub const STALE_AFTER: Duration = Duration::from_millis(150);
/// The longest time a picture's mean goes back.
const MEAN_WINDOW: Duration = Duration::from_millis(50);
/// A button told of so soon after the start was held before.
const FIRST_BUTTONS: Duration = Duration::from_millis(300);
/// What counts as rest for a cap that is read as it reports, either way of 0.
const DEAD_ZONE: f64 = 20.0;
/// For so many seconds after the cap moved, turns of the wheel are still taken for the driver's.
const QUIET: f64 = 0.15;
pub const SPEEDS: std::ops::RangeInclusive<f32> = 0.25..=5.0;
pub const SAME: [usize; 6] = [0, 1, 2, 3, 4, 5];

/// What each row of axes does to the view, and what is done with the cap to get it.
pub const ROWS: [&str; 6] = ["Sideways", "Closer and farther", "Up and down", "Tilt", "Lean", "Turn"];
pub const MOTIONS: [&str; 6] = ["Slide sideways", "Push and pull", "Press and lift", "Tilt to and fro", "Tilt sideways", "Twist"];

/// What a button can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Nothing,
    Fit,
    Home,
    Top,
    Bottom,
    Front,
    Back,
    Left,
    Right,
    Corner,
    /// A quarter turn about the line of sight.
    Lean,
    /// Keeps the cap from turning the view, until it is pressed again.
    NoTurn,
    Scanner,
    PutAway,
    Scan,
    Undo,
    Save,
    Preferences,
}

/// Each with its name in the settings and in the window.
pub const JOBS: [(Job, &str, &str); 18] = [
    (Job::Nothing, "nothing", "Nothing"),
    (Job::Fit, "fit", "Show everything"),
    (Job::Home, "home", "Home view"),
    (Job::Top, "top", "From above"),
    (Job::Bottom, "bottom", "From below"),
    (Job::Front, "front", "From the front"),
    (Job::Back, "back", "From behind"),
    (Job::Left, "left", "From the left"),
    (Job::Right, "right", "From the right"),
    (Job::Corner, "corner", "From a corner"),
    (Job::Lean, "lean", "Lean a quarter turn"),
    (Job::NoTurn, "no_turn", "Move without turning"),
    (Job::Scanner, "scanner", "From the scanner"),
    (Job::PutAway, "put_away", "Put the tool away"),
    (Job::Scan, "scan", "Scan or pause"),
    (Job::Undo, "undo", "Undo the last cut"),
    (Job::Save, "save", "Save"),
    (Job::Preferences, "preferences", "These settings"),
];

pub type Jobs = BTreeMap<u8, Job>;

/// What can be set.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub on: bool,
    pub speed: f32,
    /// Per row of `ROWS`.
    pub back: [bool; 6],
    pub gain: [f32; 6],
    /// Which motion of the cap each row takes; each one once.
    pub source: [usize; 6],
    /// The cap moves the camera rather than what is seen.
    pub camera: bool,
    /// Turns about what lies in the middle of the picture rather than about the view's own middle.
    pub traced: bool,
    /// Keeps the horizon level, so that the view never leans unless that is wanted.
    pub level: bool,
    pub no_turn: bool,
    /// By device, where they were set.
    pub jobs: BTreeMap<String, Jobs>,
    pub calibrations: BTreeMap<String, Calibration>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { on: true, speed: 1.0, back: [false; 6], gain: [1.0; 6], source: SAME, camera: false, traced: false, level: true, no_turn: false, jobs: BTreeMap::new(), calibrations: BTreeMap::new() }
    }
}

impl Settings {
    fn flags(&mut self) -> [(&'static str, &mut bool); 5] {
        [("on", &mut self.on), ("camera", &mut self.camera), ("traced", &mut self.traced), ("level", &mut self.level), ("no_turn", &mut self.no_turn)]
    }

    /// As it was in the beginning, but for what belongs to the devices.
    pub fn restored(&self) -> Self {
        Settings { jobs: self.jobs.clone(), calibrations: self.calibrations.clone(), ..Settings::default() }
    }

    /// Only what is otherwise than in the beginning.
    pub fn write(&self) -> Value {
        let (mut now, mut born) = (self.clone(), Settings::default());
        let mut all = Map::new();
        for ((key, now), (_, born)) in now.flags().into_iter().zip(born.flags()) {
            if now != born {
                all.insert(key.into(), json!(now));
            }
        }
        let mut put = |key: &str, other: bool, v: Value| {
            if other {
                all.insert(key.into(), v);
            }
        };
        put("speed", self.speed != born.speed, json!(self.speed));
        put("back", self.back != born.back, json!(self.back));
        put("gain", self.gain != born.gain, json!(self.gain));
        put("source", self.source != born.source, json!(self.source));
        let jobs: Map<String, Value> = self.jobs.iter().map(|(device, jobs)| (device.clone(), jobs.iter().map(|(n, job)| (n.to_string(), json!(key(*job)))).collect::<Map<_, _>>().into())).collect();
        put("buttons", !jobs.is_empty(), jobs.into());
        put("calibrations", !self.calibrations.is_empty(), json!(self.calibrations));
        Value::Object(all)
    }

    /// Takes over what was written; what makes no sense stays as it is.
    pub fn read(&mut self, v: &Value) {
        for (key, now) in self.flags() {
            *now = v[key].as_bool().unwrap_or(*now);
        }
        fn six<T>(v: &Value, one: impl Fn(&Value) -> Option<T>) -> Option<[T; 6]> {
            v.as_array()?.iter().map(one).collect::<Option<Vec<T>>>()?.try_into().ok()
        }
        self.speed = v["speed"].as_f64().map(|s| s as f32).filter(|s| SPEEDS.contains(s)).unwrap_or(self.speed);
        self.back = six(&v["back"], Value::as_bool).unwrap_or(self.back);
        self.gain = six(&v["gain"], |g| g.as_f64().map(|g| g as f32).filter(|g| (0.0..=3.0).contains(g))).unwrap_or(self.gain);
        self.source = six(&v["source"], |s| s.as_u64().map(|s| s as usize)).filter(each_once).unwrap_or(self.source);
        for (device, jobs) in v["buttons"].as_object().into_iter().flatten() {
            let read = |(n, job): (&String, &Value)| Some((n.parse().ok().filter(|n| *n > 0)?, JOBS.iter().find(|j| *job == j.1)?.0));
            if let Some(jobs) = jobs.as_object() {
                self.jobs.insert(device.clone(), jobs.iter().filter_map(read).collect());
            }
        }
        for (device, c) in v["calibrations"].as_object().into_iter().flatten() {
            // One that was written by hand could take any touch for full speed.
            if let Ok(c) = serde_json::from_value::<Calibration>(c.clone()) && c.is_usable() {
                self.calibrations.insert(device.clone(), c);
            }
        }
    }

    /// What the buttons of a device do.
    pub fn jobs_of(&self, device: &str, ids: Ids) -> Jobs {
        self.jobs.get(device).cloned().unwrap_or_else(|| usual_jobs(ids))
    }

    /// Gives a button something to do.
    pub fn set_job(&mut self, device: &str, ids: Ids, number: u8, job: Job) {
        let mut jobs = self.jobs_of(device, ids);
        jobs.insert(number, job);
        self.jobs.insert(device.into(), jobs);
    }
}

fn key(job: Job) -> &'static str {
    JOBS.iter().find(|j| j.0 == job).map_or("nothing", |j| j.1)
}

fn each_once(source: &[usize; 6]) -> bool {
    SAME.iter().all(|k| source.contains(k))
}

/// Makes a row take a motion of the cap; the row that had it takes this one's.
pub fn reassign(source: &mut [usize; 6], row: usize, from: usize) {
    if let Some(other) = source.iter().position(|s| *s == from) && row < 6 {
        source.swap(row, other);
    }
}

/// What the buttons do until that is set: what is printed on them, where SolidCraft measured the
/// device. On any other, the first shows everything and the second goes home.
fn usual_jobs(ids: Ids) -> Jobs {
    let Some(printed) = buttons::defaults(ids.0, ids.1) else { return Jobs::from([(1, Job::Fit), (2, Job::Home)]) };
    let job = |action| match action {
        Action::Menu => Job::Preferences,
        Action::Fit => Job::Fit,
        Action::ViewTop => Job::Top,
        Action::ViewBottom => Job::Bottom,
        Action::ViewFront => Job::Front,
        Action::ViewBack => Job::Back,
        Action::ViewLeft => Job::Left,
        Action::ViewRight => Job::Right,
        Action::ViewIso => Job::Corner,
        Action::Roll => Job::Lean,
        Action::RotationLock => Job::NoTurn,
        Action::Esc => Job::PutAway,
        _ => Job::Nothing,
    };
    printed.into_iter().map(|(n, action)| (n, job(action))).collect()
}

/// What a button is called: what is printed on it, if that is known.
pub fn button_name(ids: Ids, number: u8) -> String {
    match buttons::printed(ids.0, ids.1, number) {
        Some(Printed::Text(text)) => text.into(),
        Some(Printed::Roll) => "Roll".into(),
        Some(Printed::Lock) => "Lock".into(),
        None => format!("Button {number}"),
    }
}

/// What the window asks of the thread that reads the device.
#[derive(Default)]
pub struct Wish {
    pub on: AtomicBool,
    /// The window is in front, so what the cap does is to be seen.
    pub seen: AtomicBool,
    pub over: AtomicBool,
}

/// What the device last said. The thread writes it, the window takes it once per picture.
#[derive(Clone, Debug)]
pub struct Reading {
    pub device: Option<(Ids, String)>,
    /// There is one, but it cannot be opened.
    pub shut: bool,
    axes: Axes,
    /// When each axis was last heard of.
    at: [Instant; 6],
    down: ButtonSet,
    /// Those that went down since they were last taken, even if they are up again.
    taps: ButtonSet,
    /// The buttons were heard of: what is down in a report right after the start was so before.
    known: bool,
    connected: Instant,
    /// A report with axes came since the last picture.
    arrived: bool,
    /// For the mean: what each axis summed up to and until when, when that began, and from when on
    /// each axis counts; none until it is first heard of.
    sum: [f64; 6],
    counted: [Instant; 6],
    since: Instant,
    from: [Option<Instant>; 6],
}

impl Reading {
    pub fn new(now: Instant) -> Self {
        Reading {
            device: None,
            shut: false,
            axes: [0; 6],
            at: [now; 6],
            down: ButtonSet::EMPTY,
            taps: ButtonSet::EMPTY,
            known: false,
            connected: now,
            arrived: false,
            sum: [0.0; 6],
            counted: [now; 6],
            since: now,
            from: [None; 6],
        }
    }

    /// Another device is read from now on.
    pub fn connect(&mut self, ids: Ids, name: &str, buttons: Option<u32>, now: Instant) {
        *self = Reading { device: Some((ids, name.into())), ..Reading::new(now) };
        // Nothing was heard of the axes yet, so their zeros stand for nothing.
        self.at = [now.checked_sub(STALE_AFTER).unwrap_or(now); 6];
        if let Some(down) = buttons {
            self.buttons(down, now);
        }
    }

    /// What there would be to see of it.
    pub fn looks(&self) -> (Option<Ids>, Axes, ButtonSet, ButtonSet) {
        (self.device.as_ref().map(|d| d.0), self.axes, self.down, self.taps)
    }

    /// What was pressed while nobody looked does nothing later.
    pub fn forget_taps(&mut self) {
        self.taps = ButtonSet::EMPTY;
    }

    fn buttons(&mut self, down: u32, now: Instant) {
        let down = ButtonSet::from_mask(down);
        // Some devices only tell of their buttons once one is pressed.
        if std::mem::replace(&mut self.known, true) || now.saturating_duration_since(self.connected) > FIRST_BUTTONS {
            self.taps |= down.minus(self.down);
        }
        self.down = down;
    }

    /// Takes a report. Moving and turning may come in separate ones, so what it does not carry stays.
    pub fn take(&mut self, report: &Report, now: Instant) {
        for (k, value) in report.axes.iter().enumerate() {
            let Some(value) = value else { continue };
            if now.saturating_duration_since(self.since) > MEAN_WINDOW {
                self.restart(now);
            }
            self.count(k, now);
            self.from[k].get_or_insert(now);
            (self.axes[k], self.at[k], self.arrived) = (*value, now, true);
        }
        if let Some(down) = report.buttons {
            self.buttons(down, now);
        }
    }

    fn count(&mut self, k: usize, now: Instant) {
        if self.from[k].is_some() {
            self.sum[k] += f64::from(self.axes[k]) * now.saturating_duration_since(self.counted[k]).as_secs_f64();
        }
        self.counted[k] = self.counted[k].max(now);
    }

    fn restart(&mut self, now: Instant) {
        (self.sum, self.counted, self.since) = ([0.0; 6], [now; 6], now);
        self.from = self.from.map(|from| from.map(|_| now));
    }

    /// The mean of each axis since the last picture, every report counting as long as it stood,
    /// rather than whichever came last.
    fn mean(&mut self, now: Instant) -> Axes {
        // A report may have come after the picture's clock was read.
        let now = self.counted.iter().fold(now, |now, at| now.max(*at));
        let mut mean = self.axes;
        for (k, mean) in mean.iter_mut().enumerate() {
            self.count(k, now);
            let span = self.from[k].map_or(0.0, |from| now.saturating_duration_since(from).as_secs_f64());
            if span > 0.0 {
                *mean = (self.sum[k] / span).round().clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
            }
        }
        self.restart(now);
        mean
    }

    /// `axes` with those at `rest` that were not heard of lately.
    fn fresh(&self, mut axes: Axes, rest: Axes, now: Instant) -> Axes {
        for k in 0..6 {
            if now.saturating_duration_since(self.at[k]) >= STALE_AFTER {
                axes[k] = rest[k];
            }
        }
        axes
    }
}

/// What one picture does to the view, each from −1 to 1, and for how long.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Push {
    /// What is seen goes right, comes closer (negative: goes away), goes down.
    pub shift: [f64; 3],
    /// Tilts as a drag downwards does, turns as one to the right does, leans to the left.
    pub turn: [f64; 3],
    pub seconds: f64,
    pub traced: bool,
    pub level: bool,
}

/// A reading in parts of the whole way, past a rest that is round: it is taken off the length of
/// a push as a whole, so that slow and slanting pushes keep their direction.
fn shares(axes: Axes, rest: f64) -> [f64; 6] {
    let full = f64::from(FULL_SCALE);
    let mut all = axes.map(f64::from);
    for group in all.chunks_mut(3) {
        let length = group.iter().map(|v| v * v).sum::<f64>().sqrt();
        for v in group {
            *v = if length > rest { (*v * (length - rest) / (length * (full - rest))).clamp(-1.0, 1.0) } else { 0.0 };
        }
    }
    all
}

/// What is known of the device while the window is open.
#[derive(Default)]
pub struct Cap {
    pub device: Option<(Ids, String)>,
    pub shut: bool,
    /// As the device reports, and as it is set right.
    pub raw: Axes,
    /// The buttons that went down for this picture.
    pub taps: ButtonSet,
    /// All that were pressed since it was plugged in, and the last one.
    pub pressed: ButtonSet,
    pub last: Option<u8>,
    /// Setting it right, for the device it began with.
    pub wizard: Option<(String, Wizard)>,
    settle: Settle,
    settled_for: Option<Calibration>,
}

/// What a device's settings are kept under.
fn key_of((vendor, product): Ids) -> String {
    format!("{vendor:04x}:{product:04x}")
}

impl Cap {
    /// What its settings are kept under.
    pub fn key(&self) -> Option<String> {
        self.device.as_ref().map(|d| key_of(d.0))
    }

    pub fn calibrate(&mut self) {
        self.wizard = self.key().map(|key| (key, Wizard::new(Kind::ReturnToCenter)));
    }

    /// How far each row of the page is pushed, and how much of that counts as rest to either side.
    pub fn meter(&self, set: &Settings, row: usize) -> (f32, [f32; 2]) {
        let from = set.source[row].min(5);
        match self.key().and_then(|key| set.calibrations.get(&key)) {
            Some(c) => (c.travel(self.raw)[from], c.dead_zone_shares()[from]),
            None => (f32::from(self.raw[from]) / f32::from(FULL_SCALE), [DEAD_ZONE as f32 / f32::from(FULL_SCALE); 2]),
        }
    }

    /// The reading set right, and what of it is rest.
    fn right(&self, axes: Axes, calibration: Option<&Calibration>, settle: &mut Settle, seconds: f64) -> (Axes, f64) {
        match calibration {
            // A hand that leans on the cap does not creep the view.
            Some(c) if c.kind == Kind::ReturnToCenter => (settle.filter(c.apply(axes), seconds), 0.0),
            Some(c) => (c.apply(axes), 0.0),
            None => (axes, DEAD_ZONE),
        }
    }

    /// Whether the cap moves the view with this reading.
    fn moving(&self, set: &Settings, reading: &Reading, now: Instant) -> bool {
        let calibration = self.key().and_then(|key| set.calibrations.get(&key));
        let rest = calibration.map_or([0; 6], Calibration::raw_rest);
        let (axes, rest) = self.right(reading.fresh(reading.axes, rest, now), calibration, &mut { self.settle }, 0.0);
        shares(axes, rest) != [0.0; 6]
    }

    /// Takes over what the device said since the last picture, `seconds` ago. Gives what that does
    /// to the view, if the window is in front.
    pub fn step(&mut self, set: &Settings, reading: &mut Reading, seconds: f64, front: bool, now: Instant) -> Option<Push> {
        if self.device != reading.device {
            *self = Cap { device: reading.device.clone(), wizard: self.wizard.take(), ..Cap::default() };
        }
        self.shut = reading.shut;
        self.taps = std::mem::replace(&mut reading.taps, ButtonSet::EMPTY);
        self.pressed |= self.taps;
        self.last = self.taps.iter().next().or(self.last);
        let arrived = std::mem::take(&mut reading.arrived);
        let mean = reading.mean(now);
        let key = self.key();
        let calibration = key.as_ref().and_then(|key| set.calibrations.get(key));
        if self.settled_for.as_ref() != calibration {
            (self.settled_for, self.settle) = (calibration.copied(), Settle::default());
        }
        if let Some((device, wizard)) = &mut self.wizard {
            if Some(&*device) == key.as_ref() {
                // That measures the device's own unrest, so it gets the reports as they come.
                self.raw = reading.fresh(reading.axes, [0; 6], now);
                wizard.feed_reading(self.raw, seconds, arrived);
                return None;
            }
            self.wizard = None;
        }
        self.raw = reading.fresh(mean, calibration.map_or([0; 6], Calibration::raw_rest), now);
        let mut settle = self.settle;
        let (axes, rest) = self.right(self.raw, calibration, &mut settle, seconds);
        self.settle = settle;
        let share = shares(set.source.map(|from| axes[from.min(5)]), rest);
        if !set.on || !front || share == [0.0; 6] {
            return None;
        }
        let way = if set.camera { -1.0 } else { 1.0 };
        let row = |k: usize| share[k] * f64::from(set.gain[k]) * if set.back[k] { -way } else { way };
        // Tilting the cap sideways leans and twisting it turns, both the other way about than the
        // device counts, as 3Dconnexion's own driver has it.
        let turn = if set.no_turn { [0.0; 3] } else { [row(3), -row(5), -row(4)] };
        let shift = [row(0), row(1), row(2)];
        if shift == [0.0; 3] && turn == [0.0; 3] {
            return None;
        }
        // After a pause the first picture goes no farther than any other.
        let seconds = seconds.clamp(0.0, 0.05) * f64::from(set.speed.clamp(0.1, 5.0));
        Some(Push { shift, turn, seconds, traced: set.traced, level: set.level })
    }
}

/// Drops what the maker's driver makes of the device for programs it does not know: turns of the
/// wheel while the cap moves, and presses of the mouse's other buttons for its own.
#[derive(Default)]
struct Sieve {
    moved: Option<f64>,
    pressed: Option<f64>,
    /// Mouse buttons whose press was dropped, so that their release is, too.
    dropped: Vec<egui::PointerButton>,
}

impl Sieve {
    fn clean(&mut self, moving: bool, pressed: bool, now: f64, events: &mut Vec<egui::Event>) {
        use egui::{Event, PointerButton};
        let lately = |on: bool, at: &mut Option<f64>| {
            if on {
                *at = Some(now);
            }
            at.is_some_and(|at| (0.0..=QUIET).contains(&(now - at)))
        };
        let (wheel, button) = (lately(moving, &mut self.moved), lately(pressed, &mut self.pressed));
        events.retain(|event| match event {
            Event::MouseWheel { .. } | Event::Zoom(_) => !wheel,
            Event::PointerButton { button: which, pressed, .. } if *which != PointerButton::Primary => {
                let held = self.dropped.iter().position(|d| d == which);
                match (*pressed, held) {
                    (true, _) if button => {
                        if held.is_none() {
                            self.dropped.push(*which);
                        }
                        false
                    }
                    (pressed, Some(k)) => {
                        // A press here means that the release of the one before never came.
                        self.dropped.remove(k);
                        pressed
                    }
                    _ => true,
                }
            }
            _ => true,
        });
    }
}

/// The reader, as the window holds it.
pub struct Mouse {
    shared: Arc<Mutex<Reading>>,
    wish: Arc<Wish>,
    /// Started once it is wanted.
    thread: Option<std::thread::Thread>,
    started: bool,
    begun: Instant,
    last: Instant,
    sieve: Sieve,
}

impl Default for Mouse {
    fn default() -> Self {
        let now = Instant::now();
        Mouse { shared: Arc::new(Mutex::new(Reading::new(now))), wish: Arc::default(), thread: None, started: false, begun: now, last: now, sieve: Sieve::default() }
    }
}

impl Mouse {
    /// Once per picture: what the cap does to the view.
    pub fn frame(&mut self, ctx: &egui::Context, set: &Settings, cap: &mut Cap) -> Option<Push> {
        use std::sync::atomic::Ordering::Relaxed;
        let front = ctx.input(|i| i.focused);
        self.wish.seen.store(front, Relaxed);
        if self.wish.on.swap(set.on, Relaxed) != set.on {
            if let Some(thread) = &self.thread {
                thread.unpark();
            }
            if set.on && !std::mem::replace(&mut self.started, true) {
                #[cfg(windows)]
                {
                    self.thread = crate::hid::start(ctx.clone(), self.shared.clone(), self.wish.clone());
                }
            }
        }
        let now = Instant::now();
        let seconds = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        let before = cap.raw;
        let push = cap.step(set, &mut *self.shared.lock().ok()?, seconds, front, now);
        if push.is_some() {
            ctx.request_repaint();
        } else if cap.wizard.is_some() {
            // It goes by the clock, so it needs pictures while nothing moves, too.
            ctx.request_repaint_after(Duration::from_millis(if !front { 250 } else if cap.raw != before { 33 } else { 100 }));
        }
        push
    }

    /// Before a picture sees what came in.
    pub fn sift(&mut self, set: &Settings, cap: &Cap, events: &mut Vec<egui::Event>) {
        if !set.on {
            return;
        }
        let now = Instant::now();
        let Ok(reading) = self.shared.lock() else { return };
        let Some(ids) = reading.device.as_ref().map(|d| d.0) else { return };
        // One that does nothing here must not take the mouse's own buttons away while it is held.
        let jobs = set.jobs_of(&key_of(ids), ids);
        let busy = |of: &ButtonSet| of.iter().any(|n| jobs.get(&n).is_some_and(|job| *job != Job::Nothing));
        let (moving, pressed) = (cap.moving(set, &reading, now), busy(&reading.taps) || busy(&reading.down));
        drop(reading);
        self.sieve.clean(moving, pressed, now.duration_since(self.begun).as_secs_f64(), events);
    }
}

impl Drop for Mouse {
    fn drop(&mut self) {
        self.wish.over.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = &self.thread {
            thread.unpark();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Ids = (0x256f, 0xc63a);

    fn axes(a: Axes) -> Report {
        Report { axes: a.map(Some), buttons: None }
    }

    fn pressed(down: u32) -> Report {
        Report { axes: [None; 6], buttons: Some(down) }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// What a cap held like this does in the second picture.
    fn held(set: &Settings, a: Axes) -> Option<Push> {
        let now = Instant::now();
        let (mut cap, mut r) = (Cap::default(), Reading::new(now));
        r.connect(ONE, "made up", None, now);
        for k in 0..5 {
            r.take(&axes(a), now + ms(8 * k));
        }
        cap.step(set, &mut r, 0.016, true, now + ms(40))
    }

    #[test]
    fn a_push_goes_one_way_and_a_touch_nowhere() {
        let set = Settings::default();
        assert_eq!(held(&set, [14, -10, 8, 15, 0, -12]), None, "a resting hand");
        let p = held(&set, [350, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!((p.shift, p.turn, p.seconds), ([1.0, 0.0, 0.0], [0.0; 3], 0.016));
        // A twist clockwise counts as more and turns the view the other way than a drag to the right.
        assert_eq!(held(&set, [0, 0, 0, 0, 0, 350]).unwrap().turn, [0.0, -1.0, 0.0]);
        assert_eq!(held(&set, [0, 0, 0, 0, 350, 0]).unwrap().turn, [0.0, 0.0, -1.0]);
        // Slanting and slow, it keeps its direction.
        let s = held(&set, [40, 30, 0, 0, 0, 0]).unwrap().shift;
        assert!((s[0] / s[1] - 4.0 / 3.0).abs() < 1e-9 && s[0] > 0.0, "{s:?}");
    }

    #[test]
    fn what_is_set_goes_with_the_axis() {
        let mut set = Settings { speed: 2.0, ..Settings::default() };
        (set.back[0], set.gain[0]) = (true, 0.5);
        reassign(&mut set.source, 0, 2);
        assert_eq!(set.source, [2, 1, 0, 3, 4, 5]);
        let p = held(&set, [0, 0, 350, 0, 0, 0]).unwrap();
        assert_eq!((p.shift, p.seconds), ([-0.5, 0.0, 0.0], 0.032));
        set.camera = true;
        assert_eq!(held(&set, [0, 0, 350, 0, 0, 0]).unwrap().shift[0], 0.5);
        set.no_turn = true;
        assert_eq!(held(&set, [0, 0, 350, 0, 0, 350]).unwrap().turn, [0.0; 3]);
        set.on = false;
        assert_eq!(held(&set, [350; 6]), None);
    }

    #[test]
    fn the_mean_counts_each_report_as_long_as_it_stood() {
        let now = Instant::now();
        let mut r = Reading::new(now);
        r.take(&axes([100, 0, 0, 0, 0, 0]), now);
        r.take(&axes([300, 0, 0, 0, 0, 0]), now + ms(30));
        assert_eq!(r.mean(now + ms(40))[0], 150);
        // From there on, the last one.
        assert_eq!(r.mean(now + ms(50))[0], 300);
        assert_eq!(r.mean(now + ms(50))[0], 300, "no time in between");
        // One that is first heard of late counts from then on.
        let mut r = Reading::new(now);
        r.take(&axes([200, 0, 0, 0, 0, 0]), now + ms(30));
        assert_eq!(r.mean(now + ms(40))[0], 200);
    }

    #[test]
    fn it_stops_when_nothing_is_heard_and_behind_other_windows() {
        let now = Instant::now();
        let (mut cap, mut r, set) = (Cap::default(), Reading::new(now), Settings::default());
        r.connect(ONE, "made up", None, now);
        r.take(&axes([350, 0, 0, 0, 0, 0]), now);
        assert!(cap.step(&set, &mut r, 0.016, false, now + ms(16)).is_none());
        assert!(cap.step(&set, &mut r, 0.016, true, now + ms(32)).is_some());
        assert!(cap.step(&set, &mut r, 0.016, true, now + ms(200)).is_none());
        // Moving it again after a pause does not leap.
        r.take(&axes([350, 0, 0, 0, 0, 0]), now + ms(5000));
        assert_eq!(cap.step(&set, &mut r, 4.8, true, now + ms(5001)).unwrap().seconds, 0.05);
    }

    #[test]
    fn a_short_press_counts_once_and_one_from_before_not_at_all() {
        let now = Instant::now();
        let (mut cap, mut r, set) = (Cap::default(), Reading::new(now), Settings::default());
        r.connect(ONE, "made up", None, now);
        r.take(&pressed(0b1), now);
        r.take(&pressed(0), now);
        r.take(&pressed(0b10), now);
        r.take(&pressed(0), now);
        cap.step(&set, &mut r, 0.016, true, now);
        assert_eq!((cap.taps.iter().collect::<Vec<_>>(), cap.last), (vec![2], Some(2)));
        cap.step(&set, &mut r, 0.016, true, now);
        assert!(cap.taps.is_empty() && cap.pressed.contains(2));
        // Another device starts afresh.
        r.connect((1, 2), "other", Some(0), now);
        r.take(&pressed(1), now);
        cap.step(&set, &mut r, 0.016, true, now);
        assert_eq!((cap.key().as_deref(), cap.pressed.iter().collect::<Vec<_>>()), (Some("0001:0002"), vec![1]));
    }

    #[test]
    fn a_first_press_long_after_the_start_counts_and_one_nobody_saw_does_not() {
        let now = Instant::now();
        let (mut cap, mut r, set) = (Cap::default(), Reading::new(now), Settings::default());
        r.connect(ONE, "made up", None, now);
        r.take(&pressed(0b1), now + ms(900));
        cap.step(&set, &mut r, 0.016, true, now + ms(901));
        assert_eq!(cap.taps.iter().collect::<Vec<_>>(), vec![1]);
        r.take(&pressed(0b10), now + ms(950));
        r.forget_taps();
        cap.step(&set, &mut r, 0.016, true, now + ms(960));
        assert!(cap.taps.is_empty());
    }

    #[test]
    fn nothing_moves_before_the_axes_are_heard_of_or_by_what_is_switched_off() {
        // This one rests far from 0.
        let now = Instant::now();
        let mut set = Settings::default();
        set.calibrations.insert("256f:c63a".into(), resting_at(100));
        let (mut cap, mut r) = (Cap::default(), Reading::new(now));
        r.connect(ONE, "made up", None, now);
        assert!(cap.step(&set, &mut r, 0.016, true, now + ms(1)).is_none());
        let set = Settings { no_turn: true, ..Settings::default() };
        assert_eq!(held(&set, [0, 0, 0, 0, 0, 350]), None);
    }

    #[test]
    fn buttons_begin_with_what_is_printed_on_them() {
        let pro = usual_jobs((0x046d, 0xc62b));
        assert_eq!((pro[&2], pro[&3], pro[&9], pro[&27]), (Job::Fit, Job::Top, Job::Lean, Job::NoTurn));
        assert_eq!(usual_jobs(ONE), Jobs::from([(1, Job::Fit), (2, Job::Home)]));
        assert_eq!((button_name((0x046d, 0xc62b), 3), button_name(ONE, 2)), ("T".into(), "Button 2".into()));
    }

    /// Goes through all it is asked to do, as a hand would.
    fn set_right() -> Calibration {
        resting_at(5)
    }

    fn resting_at(rest: i16) -> Calibration {
        use solidcraft_ui_kit::space_mouse::{Stage, STEPS};
        let mut w = Wizard::new(Kind::ReturnToCenter);
        for _ in 0..4000 {
            let Stage::Step(k) = w.stage() else {
                if w.stage() == Stage::Done {
                    break;
                }
                w.feed_reading([rest, 0, 0, 0, 0, 0], 0.02, true);
                continue;
            };
            let mut out = [rest, 0, 0, 0, 0, 0];
            out[STEPS[k].axis] += if STEPS[k].positive { 300 } else { -300 };
            for at in [out, [rest, 0, 0, 0, 0, 0]] {
                for _ in 0..40 {
                    w.feed_reading(at, 0.02, true);
                }
            }
        }
        w.result().expect("it ends").expect("it works out")
    }

    #[test]
    fn set_right_it_rests_where_it_rests() {
        let c = set_right();
        let mut set = Settings::default();
        set.calibrations.insert("256f:c63a".into(), c);
        assert_eq!(held(&set, [5, 0, 0, 0, 0, 0]), None);
        assert!((held(&set, [305, 0, 0, 0, 0, 0]).unwrap().shift[0] - 1.0).abs() < 0.02);
        // Not heard of for a while, it is at its rest and not at 0, which would be a push.
        let now = Instant::now();
        let (mut cap, mut r) = (Cap::default(), Reading::new(now));
        r.connect(ONE, "made up", None, now);
        r.take(&axes([305, 0, 0, 0, 0, 0]), now);
        assert!(cap.step(&set, &mut r, 0.016, true, now + ms(300)).is_none());
        // While it is being set right, the view stays.
        cap.calibrate();
        r.take(&axes([305, 0, 0, 0, 0, 0]), now + ms(310));
        assert!(cap.step(&set, &mut r, 0.016, true, now + ms(316)).is_none() && cap.wizard.is_some() && cap.raw[0] == 305);
    }

    #[test]
    fn settings_come_back_as_they_were_written() {
        let mut set = Settings { speed: 1.5, level: false, source: [1, 0, 2, 3, 4, 5], gain: [1.0, 2.0, 1.0, 0.5, 1.0, 1.0], ..Settings::default() };
        set.set_job("256f:c63a", ONE, 2, Job::Top);
        set.calibrations.insert("256f:c63a".into(), set_right());
        let mut back = Settings::default();
        back.read(&set.write());
        assert_eq!(back, set);
        assert_eq!(back.jobs_of("256f:c63a", ONE), Jobs::from([(1, Job::Fit), (2, Job::Top)]));
        assert_eq!(Settings::default().write(), json!({}));
        assert_eq!(set.restored().calibrations, set.calibrations);
        // What makes no sense changes nothing.
        let mut still = Settings::default();
        still.read(&json!({ "speed": 90, "gain": [1, 2], "source": [0, 0, 1, 2, 3, 4], "back": "yes", "buttons": { "a": 7 }, "calibrations": { "a": {} } }));
        assert_eq!(still, Settings::default());
        still.read(&json!({ "buttons": { "a": { "0": "fit", "x": "fit", "3": "dance", "4": "save" } } }));
        assert_eq!(still.jobs["a"], Jobs::from([(4, Job::Save)]));
    }

    #[test]
    fn what_the_driver_makes_of_the_cap_is_dropped() {
        use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, TouchPhase};
        let wheel = || Event::MouseWheel { unit: MouseWheelUnit::Line, delta: egui::vec2(0.0, 1.0), phase: TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Modifiers::NONE };
        let click = |button, pressed| Event::PointerButton { pos: egui::Pos2::ZERO, button, pressed, modifiers: Modifiers::NONE };
        let mut s = Sieve::default();
        let mut left = |moving, pressed, now, mut events: Vec<Event>| {
            s.clean(moving, pressed, now, &mut events);
            events.len()
        };
        assert_eq!(left(false, false, 1.0, vec![wheel()]), 1);
        assert_eq!(left(true, false, 2.0, vec![wheel(), click(PointerButton::Secondary, true)]), 1);
        assert_eq!(left(false, false, 2.1, vec![wheel(), click(PointerButton::Secondary, false)]), 1);
        assert_eq!(left(false, false, 2.3, vec![wheel()]), 1);
        // A button of the cap: the press that comes of it and its release, however late.
        assert_eq!(left(false, true, 3.0, vec![click(PointerButton::Middle, true), click(PointerButton::Primary, true)]), 1);
        assert_eq!(left(false, false, 9.0, vec![click(PointerButton::Middle, false)]), 0);
        assert_eq!(left(false, false, 9.1, vec![click(PointerButton::Middle, true), click(PointerButton::Middle, false)]), 2);
        // The release of a dropped press never came; the next real one is whole again.
        assert_eq!(left(false, true, 10.0, vec![click(PointerButton::Middle, true)]), 0);
        assert_eq!(left(false, false, 12.0, vec![click(PointerButton::Middle, true), click(PointerButton::Middle, false)]), 2);
    }
}
