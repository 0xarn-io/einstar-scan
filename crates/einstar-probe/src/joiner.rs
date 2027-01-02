//! The threads behind the live view that turn images into depth and depth into the model,
//! and that open, refine and shorten saved scans.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::both;
use crate::calibration::Camera;
use crate::commands::Editing;
use crate::coach::{self, Coach};
use crate::compare::{self, Ask, Basis, Comparing};
use crate::depth;
use crate::device::Ready;
use crate::exstar;
use crate::finish::Finish;
use crate::frames::{self, Frame, Notes, Recorder, Recording};
use crate::gpu::Card;
use crate::history::History;
use crate::infrared;
use crate::inspect::Kept;
use crate::live::{self, Job, Shared, DEPTH};
use crate::log;
use crate::make::{self, Made, Make};
use crate::markers::Ticked;
use crate::marks;
use crate::outside_device;
use crate::pairs::{self, Keeper, Pair};
use crate::parts::{aside, next_version, Parts};
use crate::placing;
use crate::project;
use crate::refine::{self, Report, STOPPED};
use crate::rest::{self, Rest};
use crate::scan::{Scan, EARLY};
use crate::settle;
use crate::stickers::Sticker;
use crate::thing::Thing;
use crate::track::{Pose, Surface};
use crate::said::Said;
use crate::volume::{some, Tiles};
use crate::whole;

/// The model shown is renewed this often while it grows: with every frame as long as it is
/// small, less often when building it takes longer.
const MODEL_EVERY: Duration = Duration::from_millis(50);
const MODEL_LATEST: Duration = Duration::from_millis(250);
/// Which way is up is looked at this often, and less often when the model is big.
const UPRIGHT_EVERY: Duration = Duration::from_millis(400);
/// So many corners are enough for that.
const UPRIGHT_SAMPLES: usize = 10_000;
/// After lying still the colour light needs a moment to come on, and colours help to find the
/// place. So long is waited for them.
const COLORS: Duration = Duration::from_millis(700);
/// While nothing else happens, the time between two looks at what is wanted.
const IDLE: Duration = Duration::from_millis(400);
/// Longest wait for a colour picture; the scanner takes one every 90 ms.
const PICTURE_LATEST: Duration = Duration::from_millis(120);

/// Something to do with a saved scan.
#[derive(Clone)]
pub enum Task {
    Open(PathBuf),
    /// Make a scan of an EXStar project and open it. One with several scans becomes a project
    /// with as many, or also one scan when they are wanted together.
    Import(PathBuf, bool),
    /// Make one scan of two saved ones of the same object and open it.
    Join(PathBuf, PathBuf, both::Place),
    /// The same for the scan that is open, which stays open until there is the new one. Asks
    /// for help when it is not sure how they fit. With what was told, and how both stood then.
    Add(PathBuf, PathBuf, Option<(both::Place, [Pose; 2])>),
    /// Finds where the second scan lies in its project, against that one of the first ones it fits
    /// best. Asks as `Add` does when it is not sure.
    Put(Vec<PathBuf>, PathBuf, Option<(both::Place, [Pose; 2])>),
    /// Lays all scans of this project that are in place on each other at once.
    Settle(PathBuf),
    /// Makes one scan of all scans of this project that are in place, and opens it.
    Whole(PathBuf),
    /// Opens the scan that was just made of two: this one, what to say then, and the one to go
    /// back to if that is stopped.
    Made(PathBuf, Said, PathBuf),
    /// Show the model EXStar made of a project. There are no frames to it.
    Show(PathBuf),
    /// Save the scan as an EXStar project in this new folder, or all scans of its project that
    /// were put in place.
    Export(PathBuf, bool),
    /// Better places for all frames, then a new model with this spacing.
    Refine(f64),
    /// Forget the last frames, as many as given.
    Back(usize),
    /// A mesh of the scan as it stands.
    Mesh(Make),
    /// How far the scan is from a reference.
    Compare(Ask),
}

impl Task {
    /// Leaves the scan there was for another one.
    pub fn opens(&self) -> bool {
        matches!(self, Task::Open(_) | Task::Import(..) | Task::Join(..) | Task::Whole(_) | Task::Made(..) | Task::Show(_))
    }
}

/// What goes to the thread that builds the model.
pub struct Work {
    start: u64,
    tasks: u64,
    spacing: f64,
    level: Pose,
    table: bool,
    /// It stands another way than the one before.
    turned: bool,
    /// Part of the surface comes later.
    behind: bool,
    tiles: Tiles,
    stickers: Vec<Sticker>,
    finish: Finish,
    frames: usize,
    asked: u64,
    markers: Ticked,
    unchecked: bool,
    /// Held as long as this waits or is worked on. Takes how long that took, in microseconds.
    ticket: Arc<AtomicU64>,
}

/// Builds the mesh apart from the depth thread, which has no time for it.
pub fn build_loop(shared: &Shared, work: &Receiver<Work>) {
    let mut parts = Parts::default();
    while let Ok(Work { start, tasks, spacing, level, table, turned, behind, tiles, stickers, finish, frames, asked, markers, unchecked, ticket }) = work.recv() {
        let began = Instant::now();
        let mut model = aside(|| parts.build((start, tasks), behind, tiles, spacing, level, table, &finish));
        (model.frames, model.asked, model.unchecked) = (frames, asked, unchecked);
        model.stickers = stickers.into_iter().map(|s| placing::sticker(s, &model.place)).collect();
        model.markers = markers;
        let model = Arc::new(model);
        ticket.store(began.elapsed().as_micros() as u64, Relaxed);
        drop(ticket);
        shared.update(|s| {
            if s.joining.start == start {
                s.joining.take_model(&model, turned);
                s.joining.complete &= behind;
            }
        });
    }
}

/// A depth image and what it was taken with.
struct Shot<'a> {
    id: u32,
    /// Good enough for the model.
    ready: bool,
    lens: [f64; 3],
    camera: Camera,
    depth: &'a [u16],
    /// The left infrared picture, if the scanner gives one, and what took it.
    left: (&'a [u8], Camera),
    /// When it was taken, in `outside_device::seconds`. None for a recording: what is fixed to the
    /// scanner now has nothing to do with it.
    at: Option<f64>,
}

/// Joins frames into the model, and keeps them on disk.
struct Joiner {
    card: Result<Card, String>,
    scans: PathBuf,
    /// New scans go into folders here: there, or in the project that was open when they began.
    into: PathBuf,
    scan: Option<Scan>,
    /// Which start the model in `scan` belongs to.
    start: u64,
    /// Tasks done so far. Each may move the scan to another place in the grid.
    tasks: u64,
    /// Whether the last frame was meant for the model, to notice a pause.
    joined_last: bool,
    /// Whether the scanner lies still, and the frames there were before it did.
    rest: Rest,
    before: usize,
    /// When it was picked up, until the first frame after that.
    woken: Option<Instant>,
    coach: Coach,
    /// The scan and its state that `Joining::cover` tells about.
    covered: Option<(u64, u64, u32, usize)>,
    /// The model has changed since it was last sent off to be built.
    grown: bool,
    /// It stands another way than when it was last sent off.
    turned: bool,
    /// When the next one is due.
    due: Instant,
    /// When to look at which way is up again, and whether the model has changed since.
    upright_due: Instant,
    unchecked: bool,
    /// How the last one was finished.
    finish: Finish,
    build: SyncSender<Work>,
    ticket: Arc<AtomicU64>,
    recorder: Option<Recorder>,
    /// Keeps the infrared pictures, where that is wanted, and those of the frame that is added now.
    pairs: Keeper,
    pair: Option<Pair>,
    /// Belongs to the scan on disk.
    notes: Notes,
    /// This scan could not be saved, so do not try with every frame.
    unsaved: bool,
    /// The notes are not on the disk as they are here: when to try again.
    behind: Option<Instant>,
    /// What was said of that, and of frames that are not there yet.
    unwritten: Option<String>,
    /// What to say of a scan that was left: what it lacks, and what was said before and is over now.
    lost: [Option<String>; 2],
    /// The scan just made of an EXStar project or of two others. It goes again when opening it is stopped.
    made: Option<PathBuf>,
    /// The scan to go back to when opening that one is stopped or fails.
    back_to: Option<PathBuf>,
    /// How many tasks are done; see `Joining::asked`.
    asked: u64,
    /// The stickers in the last pictures and whether the scan knows them. None when they were
    /// not looked for.
    seen: Option<Vec<(Sticker, bool)>>,
    /// What was last said about the room there is.
    told: Option<String>,
    /// When to try again to save a mesh that the disk refused.
    mesh_due: Instant,
}

/// Saves the scans of the project this one is in that were put in place, as one project of EXStar.
fn export_all(scan: &mut Scan, dir: &Path, calib: &crate::calibration::Calibration, out: &Path, progress: refine::Progress) -> Result<Said, String> {
    let project = dir.parent().ok_or("This scan is in no project")?;
    let called = |folder: &str| project::title(&project.join(folder)).unwrap_or_else(|| folder.into());
    let places = project::places(project);
    // In the order of the project.
    let (placed, left): (Vec<_>, Vec<_>) = project::scans_in(project).into_iter().map(|e| (places.iter().find(|p| p.0 == e.folder).map(|p| p.1.pose), e.folder)).partition(|s| s.0.is_some());
    if placed.len() < 2 {
        return Err("Fewer than two scans of this project were put in place. Use Put in Place first, or save a scan by itself".into());
    }
    let all: Vec<_> = placed.into_iter().filter_map(|(pose, folder)| Some((project.join(&folder), called(&folder), pose?))).collect();
    let (file, _) = exstar::export_each(scan, &all, calib, out, progress)?;
    let mut said = format!("{} scans saved for EXStar: {}", all.len(), file.display());
    if !left.is_empty() {
        said += &format!(". Not put in place, and so left out: {}", left.iter().map(|s| called(&s.1)).collect::<Vec<_>>().join(", "));
        return Ok(Said::look(said));
    }
    Ok(Said::good(said))
}

/// What to say when two scans became one.
fn joined(told: &Value) -> Said {
    let apart = told["apart_after_mm"].as_f64();
    let meet = apart.map_or(String::new(), |mm| format!(" Where they meet they lie {mm:.2} mm apart."));
    // The same measure as for a whole project.
    let mark = if apart.is_some_and(|mm| mm < 0.3) { Said::good } else { Said::look };
    mark(format!("Made one scan of both.{meet} The two you had are still there"))
}

/// Makes one scan of all in a project that are in place, and tells what it is.
fn whole_of(project: &Path, progress: refine::Progress) -> Result<(PathBuf, Said), String> {
    let places = project::places(project);
    let folders: Vec<String> = places.iter().map(|p| p.0.clone()).collect();
    let scans: Vec<_> = places.into_iter().map(|(folder, l)| (project.join(folder), l)).collect();
    let (dir, _) = whole::gather(&scans, project, progress)?;
    let n = folders.len();
    let named = { let _one = project::alone(); project::entitle(&dir, &format!("All {n} scans together")).and_then(|()| project::enter_joined(project, &dir, &folders)) };
    if let Err(e) = named {
        frames::discard(&dir);
        return Err(e);
    }
    let left = project::scans_in(project).len() - project::joined(project).len() - n;
    let more = match left { 0 => String::new(), 1 => ". One that is not in place was left out".into(), _ => format!(". {left} that are not in place were left out") };
    let said = if left == 0 { Said::good } else { Said::look };
    Ok((dir, said(format!("Made one scan of {n}, which are all still there{more}. Look at the Report Card first. Refine only if it says that frames could not be joined, as Refine can also move some that lie well. Make Mesh then makes one mesh of it"))))
}

impl Joiner {
    fn new(card: Result<Card, String>, scans: PathBuf, build: SyncSender<Work>) -> Self {
        Joiner {
            card,
            into: scans.clone(),
            scans,
            scan: None,
            start: 0,
            joined_last: false,
            rest: Rest::default(),
            before: 0,
            woken: None,
            coach: Coach::default(),
            covered: None,
            grown: false,
            turned: false,
            due: Instant::now(),
            upright_due: Instant::now(),
            unchecked: false,
            finish: Finish::default(),
            build,
            ticket: Arc::default(),
            recorder: None,
            pairs: Keeper::new(),
            pair: None,
            notes: Notes::default(),
            unsaved: false,
            behind: None,
            unwritten: None,
            lost: [None, None],
            told: None,
            tasks: 0,
            made: None,
            back_to: None,
            asked: 0,
            seen: None,
            mesh_due: Instant::now(),
        }
    }

    fn scan(&mut self, spacing: f64) -> Result<&mut Scan, String> {
        if self.scan.is_none() {
            self.scan = Some(Scan::new(self.card.as_ref().map_err(String::clone)?, spacing)?);
        }
        Ok(self.scan.as_mut().expect("just made"))
    }

    /// The folder for a scan that is made now.
    fn place(&self, shared: &Shared) -> PathBuf {
        shared.lock().joining.project.as_ref().map_or_else(|| self.scans.clone(), |p| self.scans.join(p))
    }

    /// Adds a frame when joining is on. Returns where the scanner was in the levelled
    /// space, if that is known.
    fn add(&mut self, shared: &Shared, shot: Shot) -> Result<Option<Pose>, String> {
        let Shot { id, ready, lens, camera, depth, left, at } = shot;
        let (on, start, spacing, range, markers, picture, colors, sounds, project) = {
            let s = shared.lock();
            let picture = s.pictures.iter().find(|p| p.0 == id).map(|p| p.1.clone());
            (s.joining.on, s.joining.start, s.joining.next_spacing, s.joining.used(), s.joining.markers.clone(), picture, s.color, s.sounds, s.joining.project.clone())
        };
        self.seen = None;
        let lies = self.lies(shared, on && ready, start, depth, range);
        // With the colour light off the infrared picture has to show the stickers.
        let infrared = (!colors && picture.is_none() && !markers.none() && !lies && !left.0.is_empty()).then(|| infrared::smooth(left.0));
        let wait = self.woken.is_some_and(|t| colors && picture.is_none() && rest::now().duration_since(t) < COLORS);
        if !on || !ready || lies || wait {
            self.joined_last = false;
            if !on {
                self.coach.clear();
            }
            if lies {
                return Ok(None);
            }
            // They show before a scan, too, so that they can be put in good places.
            let found_in = picture.as_ref().map(|p| (p.as_slice(), &camera)).or(infrared.as_ref().map(|p| (&p[..], &left.1)));
            if let Some((picture, camera)) = found_in.filter(|_| ready && !markers.none()) {
                let surface = Surface::new(depth, depth::Live::SIZE, lens, range, depth::cores());
                let known = |s: &Sticker| start == self.start && self.scan.as_ref().is_some_and(|scan| scan.board.knows(None, s));
                self.seen = Some(Scan::stickers(Some(picture), camera, &surface, &markers).into_iter().map(|s| (s, known(&s))).collect());
            }
            return Ok(None);
        }
        self.woken = None;
        let infrared = infrared.map(|picture| (picture, left.1));
        let new = self.scan.is_none();
        let (current, joined_last) = (self.start, std::mem::replace(&mut self.joined_last, true));
        if start != self.start {
            self.catch_up(shared);
        }
        let scan = self.scan(spacing)?;
        if new || start != current || scan.frames == 0 && scan.spacing() != spacing {
            scan.clear(spacing);
            self.start = start;
            (self.due, self.upright_due) = (Instant::now(), Instant::now());
            self.let_go();
            self.into = project.map_or_else(|| self.scans.clone(), |p| self.scans.join(p));
            let told = self.told.take();
            shared.update(|s| {
                s.joining.spacing = spacing;
                s.message.take_if(|m| told.as_ref() == Some(&m.text));
            });
        } else if !joined_last && scan.frames > 0 {
            scan.look_away();
        }
        if !joined_last && self.recorder.is_none() && self.scan.as_ref().is_some_and(|s| s.frames == 0) {
            // There may be room for it now.
            self.unsaved = false;
        }
        self.look_for(&markers);
        let tasks = self.tasks;
        // The detail chosen last is for the next scan, also when this one starts over by itself.
        let wanted = self.notes.spacing.map_or(spacing, |_| self.notes.detail());
        let put = self.finish.placing.now();
        let scan = self.scan(spacing)?;
        let moved = std::mem::replace(&mut scan.range, range) != range;
        scan.aim(lens, &camera);
        scan.instead = infrared;
        let run = scan.run;
        scan.outside = at.and_then(|at| shared.outside.guess(at, (start, tasks, run)));
        let step = scan.add(id, depth, picture.as_ref().map(|p| p.as_slice()))?;
        // Without room for more it goes on with coarser detail.
        let now = scan.spacing();
        let joined = step.problem.is_none();
        if let Some(at) = at {
            if joined {
                shared.outside.placed(at, (start, tasks, scan.run), &step.pose);
            }
            shared.outside.hopes(step.led, scan.follows());
        }
        let place = joined.then(|| put.after(&scan.level).after(&step.pose));
        let (mut frames, table, run, short, steep) = (scan.frames, scan.table, scan.run, scan.short(), scan.sides.hint());
        // An infrared picture is not saved, so what it showed is.
        let stickers = if picture.is_none() { scan.seen.clone() } else { Vec::new() };
        let seen = (!markers.none() && (picture.is_some() || !colors)).then(|| scan.seen.iter().map(|s| (*s, scan.board.knows(joined.then_some(&step.pose), s))).collect());
        self.seen = seen;
        self.grown |= joined;
        if joined {
            self.rest.place(&step.pose);
        }
        // Lost frames are kept too: refining may find their place.
        if frames > 0 && !self.unsaved {
            let frame = Frame {
                id,
                run,
                pose: joined.then_some(step.pose),
                lens,
                camera,
                size: depth::Live::SIZE,
                depth: depth.to_vec(),
                color: picture.map(|p| p.to_vec()),
                stickers,
            };
            if let Err(e) = self.keep(frame, (joined && frames == 1).then_some(wanted), moved) {
                // Of one that could not even be begun nothing is there to go on with.
                if self.recorder.is_none() && frames == 1 {
                    self.scan(spacing)?.start_over();
                    (frames, self.grown) = (0, false);
                }
                self.stop_saving(shared, &e);
                if sounds {
                    coach::play(coach::Cue::Stopped);
                }
            } else if let (Some(pair), Some(recorder)) = (self.pair.take(), &self.recorder) {
                let of = pairs::Of { id, run, pose: joined.then_some(step.pose) };
                self.pairs.keep(&project::name_of(&self.scans, &recorder.dir), pair, of);
            }
        }
        let before = self.notes.spacing.filter(|before| *before != now);
        if let Some(before) = before {
            if short {
                self.notes.wanted.get_or_insert(before);
            }
            self.notes.spacing = Some(now);
        }
        let further = joined && self.notes.wanted.is_some();
        if before.is_some() || further && !self.notes.further {
            self.notes.further |= further;
            self.note();
        }
        let saved = self.saved();
        // Before the first frame there is no place to lose.
        let cue = self.coach.look(joined || frames == 0, coach::distance(depth, range), rest::now());
        if let Some(cue) = self.coach.side(steep).or(cue).filter(|_| sounds && !self.unsaved) {
            coach::play(cue);
        }
        let hint = self.coach.hint();
        // It moves little from one frame to the next.
        let object = self.scan.as_ref().filter(|_| joined && frames % 8 == 0).map(|s| s.cover.object());
        shared.update(|s| {
            if s.joining.start == start {
                s.joining.object = object.unwrap_or(s.joining.object);
                s.joining.hint = hint.filter(|_| s.joining.on);
                s.joining.spacing = now;
                s.joining.frames = frames;
                s.joining.table = table;
                s.joining.saved = saved;
                s.joining.problem = step.problem.map(String::from);
                s.joining.fits &= !joined;
                if s.joining.on && s.joining.until.is_some_and(|most| frames >= most) {
                    s.pause();
                }
            }
        });
        Ok(place)
    }

    /// Adds a frame when joining is on, and shows it with what is known about it.
    fn take(&mut self, shared: &Shared, shot: Shot) {
        let (id, depth, camera) = (shot.id, shot.depth, shot.camera.clone());
        let mut geometry = depth::geometry(shot.lens, &camera);
        // The marks are for the picture they were found in.
        let eye = if shared.lock().color || shot.left.0.is_empty() { camera } else { shot.left.1.clone() };
        match self.add(shared, shot) {
            Ok(place) => geometry["place"] = json!(place.map(|p| p.columns())),
            Err(e) => stop_joining(shared, &e),
        }
        geometry["marks"] = self.seen.as_ref().map_or(Value::Null, |seen| marks::in_view(seen, &eye));
        // Before the image, which tells everyone that there is something new.
        shared.lock().seen = self.seen.as_ref().map(|seen| marks::count(seen));
        let bytes = depth.iter().flat_map(|z| z.to_le_bytes()).collect();
        shared.show(DEPTH, id, depth::Live::SIZE, bytes, geometry);
    }

    /// Whether the scanner lies still and the scan waits. Tells everyone when that changes.
    fn lies(&mut self, shared: &Shared, on: bool, start: u64, depth: &[u16], range: [f64; 2]) -> bool {
        if !on || start != self.start {
            self.rest.clear();
            self.woken = None;
        }
        let (lay, since) = (self.rest.lies(), self.rest.since());
        let lies = on && self.rest.look(depth, depth::Live::SIZE.0, range, rest::now());
        if lay && !lies {
            self.woken = Some(rest::now());
            // Started before the scanner was picked up: the real beginning is now.
            if let Some(scan) = self.scan.as_mut().filter(|_| self.before < EARLY) {
                scan.start_over();
                self.coach.clear();
            } else {
                self.coach.woken();
            }
        }
        if self.rest.since() != since {
            self.before = self.scan.as_ref().filter(|_| start == self.start).map_or(0, |s| s.frames);
        }
        if shared.lock().joining.still != lies {
            shared.update(|s| {
                s.joining.still = lies && s.joining.on;
                if lies {
                    (s.joining.problem, s.joining.hint) = (None, None);
                }
            });
        }
        lies
    }

    /// The scan has no place on the disk, and nobody should go on without knowing.
    fn stop_saving(&mut self, shared: &Shared, why: &str) {
        (self.unsaved, self.behind) = (true, None);
        if let Some(recorder) = self.recorder.take() {
            frames::failed(&recorder.dir, frames::FRAMES, Some(why.into()));
        }
        shared.update(|s| {
            s.pause();
            s.message = Some(Said::bad(format!("This scan cannot be saved ({why}), so scanning is paused. See to the disk before you scan on")));
        });
    }

    /// Writes the notes beside the frames. What the disk refuses is tried again.
    fn note(&mut self) {
        if let Some(recorder) = &self.recorder {
            self.behind = self.notes.save(&recorder.dir).is_err().then(|| Instant::now() + frames::AGAIN);
        }
    }

    /// Whether `make_good` has something to do. Nobody scans `on` while the disk refuses the scan; one
    /// that was left for the one of `start` is only to be closed.
    fn lags(&self, on: bool, start: u64) -> bool {
        let Some(recorder) = &self.recorder else { return false };
        let now = frames::unwritten(&recorder.dir);
        self.behind.is_some_and(|at| Instant::now() >= at) || now != self.unwritten || now.is_some() && on && start == self.start
    }

    /// Writes the notes again when it is time. Pauses and says so while the disk refuses a part of the
    /// scan, also when no other frame comes, and says when all of it is there.
    fn make_good(&mut self, shared: &Shared) {
        if self.behind.is_some_and(|at| Instant::now() >= at) {
            self.note();
        }
        let Some(recorder) = &self.recorder else { return };
        let (now, start) = (frames::unwritten(&recorder.dir), self.start);
        let before = std::mem::replace(&mut self.unwritten, now.clone());
        let mut call = false;
        shared.update(|s| {
            if s.joining.start != start {
                return;
            }
            if now.is_some() {
                call = s.sounds && s.joining.on;
                if s.joining.on {
                    s.pause();
                    s.message = now.clone().map(Said::bad);
                } else if now != before {
                    s.message = now.clone().map(Said::bad);
                }
            } else if before.is_some() {
                s.message = Some(Said::good("Everything is saved. You can scan on"));
            }
            s.joining.unwritten = now;
        });
        if call {
            coach::play(coach::Cue::Stopped);
        }
    }

    /// Tries again to save a mesh that the disk refused.
    fn keep_mesh(&mut self, shared: &Shared) {
        _ = crate::commands::keep_mesh(shared, &self.scans);
        // A large one takes a while to write.
        self.mesh_due = Instant::now() + MESH_AGAIN;
    }

    /// Lets go of the files of the scan. `farewell` says it when not all of it is on the disk.
    fn let_go(&mut self) {
        let dir = self.recorder.as_ref().map(|r| r.dir.clone());
        if let Some(dir) = dir.as_ref().filter(|_| self.behind.is_some()) {
            // Notes what goes wrong by itself.
            _ = self.notes.save(dir);
        }
        // Which writes what still waits.
        self.recorder = None;
        (self.notes, self.unsaved, self.behind) = (Notes::default(), false, None);
        if let Some(over) = self.unwritten.take() {
            self.lost[1] = Some(over);
        }
        if let Some((dir, why)) = dir.and_then(|dir| frames::lacking(&dir).map(|why| (dir, why))) {
            log::note(&format!("{} was left, and {why}", dir.display()));
            self.lost[0] = Some(format!("\u{201c}{}\u{201d} was left without what was done last: {why}", crate::packed::called(&dir)));
        }
    }

    /// Says what was lost with a scan that was left, beside what else there is to say.
    fn farewell(&mut self, shared: &Shared) {
        let [lost, over] = std::mem::take(&mut self.lost);
        shared.update(|s| {
            s.message.take_if(|m| over.as_ref() == Some(&m.text));
            if let Some(lost) = lost {
                let lost = Said::bad(lost);
                s.message = Some(match s.message.take() {
                    Some(said) => lost.and(said),
                    None => lost,
                });
            }
        });
    }

    /// `first` is the spacing that is wanted when the model has just begun, `moved` when the range is
    /// another one now.
    fn keep(&mut self, frame: Frame, first: Option<f64>, moved: bool) -> Result<(), String> {
        if self.recorder.is_none() {
            self.recorder = Some(Recorder::create(&self.into)?);
        }
        self.recorder.as_ref().expect("just made").keep(frame)?;
        if let Some(wanted) = first {
            // Also when the scan started over by itself, or had no room for its first frame.
            let scan = self.scan.as_ref().expect("has frames");
            let wanted = Some(wanted).filter(|w| *w < scan.spacing());
            self.notes = Notes { spacing: Some(scan.spacing()), wanted, range: Some(scan.range), markers: Some(scan.markers.clone()), level: Some((scan.level, scan.table)), finish: self.finish.json(), ..std::mem::take(&mut self.notes).over_again() };
            self.note();
        } else if moved {
            self.notes.range = self.scan.as_ref().map(|s| s.range);
            self.note();
        }
        Ok(())
    }

    /// Lets go of the scan, so that nothing new gets mixed up with it. It stays on disk as
    /// it was last saved.
    fn close(&mut self) {
        if let Some(scan) = &mut self.scan {
            scan.clear(scan.spacing());
        }
        self.told = None;
        self.let_go()
    }

    fn saved(&self) -> Option<(String, u64)> {
        self.recorder.as_ref().map(|r| (project::name_of(&self.scans, &r.dir), r.bytes()))
    }

    /// Takes over which kinds of stickers and tags are looked for.
    fn look_for(&mut self, markers: &Ticked) {
        let Some(scan) = self.scan.as_mut().filter(|s| s.markers != *markers) else { return };
        scan.markers = markers.clone();
        scan.board.keep(markers);
        if scan.frames == 0 {
            return;
        }
        // The model tells which ones the scan knows.
        (self.grown, self.due) = (true, Instant::now());
        self.notes.markers = Some(markers.clone());
        self.note();
    }

    /// Takes over what was chosen about the scan during a long job, also if it was left since.
    fn catch_up(&mut self, shared: &Shared) {
        let left = shared.lock().joining.left.clone();
        let any = left.is_some();
        self.take_over(shared, left.filter(|l| l.0 == self.start));
        // Only now that it is on the disk, as others wait for that.
        if any {
            shared.update(|s| s.joining.left = None);
        }
    }

    fn take_over(&mut self, shared: &Shared, left: Option<(u64, Finish, Ticked)>) {
        let chosen = {
            let s = shared.lock();
            left.or_else(|| (s.joining.start == self.start).then(|| (self.start, s.joining.finish.clone(), s.joining.markers.clone())))
        };
        let Some((_, finish, markers)) = chosen else { return };
        self.look_for(&markers);
        // A refining that was stopped leaves them out of the notes.
        if finish != self.finish || self.notes.markers.as_ref().is_some_and(|m| *m != markers) {
            self.notes.markers = Some(markers);
            self.follow(finish);
        }
    }

    /// Takes over how the model is to be finished.
    fn follow(&mut self, finish: Finish) {
        let before = std::mem::replace(&mut self.finish, finish);
        // Nothing has to be built when it only stands somewhere else.
        if !before.same_model(&self.finish) {
            self.due = Instant::now();
            self.grown = self.scan.as_ref().is_some_and(|s| s.frames > 0);
        }
        if self.recorder.is_some() {
            self.notes.finish = self.finish.json();
            self.note();
        }
    }

    /// Whether the model should be built again now, or it is time to look which way is up. Not
    /// while one is being built and the next one waits already.
    fn due(&self) -> bool {
        let now = Instant::now();
        (self.grown && now >= self.due || self.unchecked && now >= self.upright_due) && Arc::strong_count(&self.ticket) < 3
    }

    /// Sends the model off to be built when it is due.
    fn send(&mut self, shared: &Shared) -> Result<(), String> {
        if !self.due() {
            return Ok(());
        }
        let Some(scan) = &mut self.scan else { return Ok(()) };
        let on = {
            // Nobody waits for a model that was left, and it may be half done.
            let s = shared.lock();
            if s.quit || s.joining.start != self.start {
                (self.grown, self.unchecked) = (false, false);
                return Ok(());
            }
            s.joining.on && !s.joining.still && !s.joining.complete
        };
        // Building a big model takes the processor and the card from following the scanner, so it
        // rests twice as long as it works. Frames shortly after each other change the same tiles anyway.
        self.due = Instant::now() + Duration::from_micros(self.ticket.load(Relaxed) * 3).clamp(MODEL_EVERY, MODEL_LATEST);
        let tiles = scan.tiles(!on)?;
        let behind = scan.behind();
        let room = scan.room();
        if room.is_some() && room != self.told {
            shared.update(|s| s.message = room.clone().map(Said::look));
            self.told = room;
        }
        // The last one of a scan is always looked at, or it could turn after it was saved.
        self.unchecked = on && Instant::now() < self.upright_due;
        let better = if self.unchecked {
            None
        } else {
            let count: usize = tiles.values().map(|t| t.len()).sum();
            self.upright_due = Instant::now() + UPRIGHT_EVERY + Duration::from_micros(count as u64);
            scan.upright(&some(&tiles, (count / UPRIGHT_SAMPLES).max(1)), self.finish.stays())
        };
        if let Some(better) = better {
            self.turn(shared, better);
        }
        let scan = self.scan.as_ref().expect("has corners");
        // When the last one is still being built, this one waits for the next turn.
        let work = Work { start: self.start, tasks: self.tasks, spacing: scan.spacing(), level: scan.level, table: scan.table, turned: self.turned, behind, tiles, stickers: scan.known(), finish: self.finish.clone(), frames: scan.frames, asked: self.asked, markers: scan.markers.clone(), unchecked: self.unchecked, ticket: self.ticket.clone() };
        self.grown = self.build.try_send(work).is_err();
        self.turned &= self.grown;
        self.grown |= behind;
        Ok(())
    }

    /// Puts the scan upright another way, unless something was cut or a person has put it
    /// somewhere: both belong to the model as it stood. That it stands on a table, or on none,
    /// may come out then, too.
    fn turn(&mut self, shared: &Shared, better: (Pose, bool)) {
        let Some(scan) = &self.scan else { return };
        let (shift, turn) = scan.level.distance(&better.0);
        let stays = shift < 1e-3 && turn < 1e-4;
        if stays && scan.table == better.1 {
            return;
        }
        let mut turned = false;
        shared.update(|s| {
            turned = (stays || !s.joining.finish.stays()) && s.joining.start == self.start;
            if turned {
                s.joining.table = better.1;
            }
            if turned && !stays {
                (s.joining.turned, s.joining.fits) = (u64::MAX, false);
                // Moves that were taken back would lead somewhere else from here.
                s.joining.finish.placing = Default::default();
                if let Some(c) = &mut s.joining.comparing {
                    c.turned = true;
                }
            }
        });
        let Some(scan) = self.scan.as_mut().filter(|_| turned) else { return };
        (scan.level, scan.table) = better;
        self.turned |= !stays;
        self.notes.level = Some(better);
        self.note();
    }

    /// Does one task; `start` is the start it was asked for in.
    fn run(&mut self, shared: &Shared, start: u64, task: Task) -> Result<Option<Report>, String> {
        let mut progress = |what: &'static str, share: f64| {
            shared.update(|s| s.joining.job = Some(Job { what, share }));
            let s = shared.lock();
            !s.joining.cancel && !s.quit
        };
        // Only the end of the program stops these. Then what was chosen last can still be saved.
        let mut always = |what: &'static str, share: f64| {
            shared.update(|s| s.joining.job = Some(Job { what, share }));
            !shared.lock().quit
        };
        progress("Reading the scan", 0.0);
        self.joined_last = false;
        if let Task::Show(file) = &task {
            self.close();
            self.start = start;
            let model = Arc::new(exstar::finished(&exstar::locate(file)?, next_version(), &mut progress)?);
            self.finish = Finish::default();
            shared.update(|s| {
                if s.joining.start == start {
                    (s.joining.kept, s.joining.finish, s.joining.model) = (Finish::default(), Finish::default(), Some(model));
                    // There is nothing to scan on, nor to change. But someone may have begun to look
                    // through the scanner meanwhile.
                    if !s.wanted && !s.desk.looking() && !s.desk.working() {
                        (s.place, s.joining.show_mesh) = (crate::live::Workspace::Inspection, true);
                    }
                }
            });
            return Ok(None);
        }
        if let Task::Add(first, second, told) = &task {
            return self.put_together(shared, start, [first, second], told.as_ref(), &mut progress).map(|()| None);
        }
        if let Task::Put(against, scan, told) = &task {
            return self.put_in_place(shared, start, against, scan, told.as_ref(), &mut progress).map(|()| None);
        }
        if let Task::Settle(project) = &task {
            return self.settle(shared, start, project, &mut progress).map(|()| None);
        }
        self.scan(1.0)?;
        // What to say once the new scan is open.
        let mut made = None;
        let task = match task {
            Task::Import(file, together) => {
                // The one that was open makes way first, as below.
                self.close();
                let markers = shared.lock().markers.clone();
                let file = exstar::locate(&file)?;
                if !together && exstar_files::Group::open(&file)?.scans.len() > 1 {
                    let (dir, said) = self.bring_all(shared, &file, &markers, &mut progress)?;
                    shared.update(|s| (s.listed, s.message) = (s.listed + 1, Some(said)));
                    return self.run(shared, start, Task::Open(dir));
                }
                let (dir, report) = exstar::import(&file, &self.place(shared), false, &markers, &mut progress)?;
                self.made = Some(dir.clone());
                if let Some(problem) = report["problems"][0].as_str() {
                    shared.update(|s| s.message = Some(Said::look(format!("Not all of the project could be read: {problem}"))));
                }
                Task::Open(dir)
            }
            task @ (Task::Join(..) | Task::Whole(_)) => {
                let before = self.recorder.as_ref().map(|r| r.dir.clone());
                self.close();
                let done = match task {
                    Task::Join(first, second, place) => {
                        let place = match project::between(&first, &second) {
                            Some(lies) if matches!(place, both::Place::Found) => both::Place::Own(lies),
                            _ => place,
                        };
                        both::join(&first, &second, &place, &self.place(shared), &mut progress).map(|(dir, told)| (dir, joined(&told)))
                    }
                    Task::Whole(project) => whole_of(&project, &mut progress),
                    _ => unreachable!("only these two"),
                };
                match done {
                    Ok((dir, said)) => {
                        (self.made, self.back_to) = (Some(dir.clone()), before);
                        made = Some(said);
                        Task::Open(dir)
                    }
                    // Back to the scan there was, unless nobody wants it any more.
                    Err(e) => {
                        let wanted = { let s = shared.lock(); s.joining.start == start && !s.quit };
                        let Some(dir) = before.filter(|_| wanted) else { return Err(e) };
                        shared.update(|s| {
                            s.joining.cancel = false;
                            s.message = (e != STOPPED).then(|| Said::bad(e));
                        });
                        Task::Open(dir)
                    }
                }
            }
            Task::Made(dir, said, before) => {
                (self.made, self.back_to, made) = (Some(dir.clone()), Some(before), Some(said));
                Task::Open(dir)
            }
            task => task,
        };
        if let Task::Open(dir) = &task {
            // First finishes writing the scan that was open; it may be the same one.
            self.close();
            let was = frames::lacking(dir).map(|why| Said::bad(format!("This is what was kept of this scan, as {why}")));
            self.start = start;
            let scan = self.scan.as_mut().expect("made above");
            let recording = Recording::open(dir)?;
            let recorder = Recorder::resume(&recording)?;
            let mut notes = Notes::load(dir)?;
            // About frames that are no longer there; new ones will take their numbers.
            notes.poses.truncate(recording.len());
            notes.dropped.retain(|&i| i < recording.len());
            scan.range = notes.range.unwrap_or(crate::scan::RANGE);
            scan.markers = notes.markers.clone().unwrap_or_else(Ticked::all);
            let wanted = notes.detail();
            refine::restore(scan, &recording, &mut notes, &mut progress)?;
            let less = scan.less_than(wanted);
            if less.is_some() {
                // Says it all, so the next model need not.
                self.told = scan.room();
            }
            // From here on what is shown is what is on the disk.
            frames::forget(dir);
            if notes.changed() {
                notes.save(dir)?;
            }
            notes.forget_from(recording.len());
            self.finish = Finish::from_json(&notes.finish);
            // Not while the mesh and its edits are being replaced.
            let one = make::saving();
            // The scan opens without the mesh, too; it can be made again.
            let mut without = Editing::default();
            let mesh = Made::open(dir, scan.known()).unwrap_or_else(|e| {
                eprintln!("{}: {e}", dir.join(make::FILE).display());
                without = Editing::without(&e, dir);
                None
            });
            let fits = mesh.as_ref().is_some_and(|m| m.fits(&make::places(&recording, &notes, &scan.level)));
            let (mesh, editing) = mesh.map(|m| Editing::load(m, dir)).unzip();
            drop(one);
            let (inspect, unread) = Kept::load(dir).map_or_else(|e| (Kept::default(), Some(e)), |kept| (kept, None));
            self.notes = notes;
            self.recorder = Some(recorder);
            let (finish, range, markers) = (self.finish.clone(), scan.range, scan.markers.clone());
            shared.update(|s| {
                if s.joining.start == start {
                    (s.joining.kept, s.joining.finish, s.joining.markers) = (finish.clone(), finish, markers);
                    s.joining.uses(range);
                    (s.joining.made, s.joining.fits) = (mesh.map(Arc::new), fits);
                    s.joining.editing = editing.unwrap_or(without);
                    s.joining.inspect = Arc::new(inspect);
                    s.joining.stand();
                }
                let said = was.or(made).or(s.joining.editing.trouble.clone().or(unread).map(Said::bad)).or(s.message.take());
                s.message = match (said, less.map(Said::look)) {
                    (Some(said), Some(less)) => Some(said.and(less)),
                    (said, less) => said.or(less),
                };
            });
            return Ok(None);
        }
        if let Task::Mesh(how) = &task {
            // It may still have to be put upright, which the next model would do otherwise.
            let scan = self.scan.as_mut().filter(|s| self.start == start && s.frames > 0).ok_or("there is no scan to make a mesh of")?;
            let tiles = scan.tiles(true)?;
            let count: usize = tiles.values().map(|t| t.len()).sum();
            // Asked before the `if let`: what is locked in its condition stays locked inside it, and `turn` locks again.
            let stays = shared.lock().joining.finish.stays();
            if let Some(better) = scan.upright(&some(&tiles, (count / UPRIGHT_SAMPLES).max(1)), stays) {
                self.turn(shared, better);
            }
            let recorder = self.recorder.as_ref().ok_or("there is no saved scan to work on")?;
            recorder.settle();
            frames::whole(&recorder.dir)?;
            let (recording, scan) = (Recording::open(&recorder.dir)?, self.scan.as_mut().expect("used above"));
            let finish = shared.lock().joining.finish.clone();
            let made = Arc::new(make::make(&self.card.clone()?, scan, &recording, &self.notes, &finish, how, &mut progress)?);
            // Until the program knows of it.
            let _one = make::saving();
            let saved = made.save(&recorder.dir);
            let editing = Editing::of_new(saved.is_ok());
            if saved.is_ok() {
                // They were of the mesh there was.
                History::remove(&recorder.dir);
            }
            let told = saved.err().map(|e| Said::bad(format!("{} ({e}). It is saved by itself once the disk takes it. Do not close the program before that", crate::commands::MESH_UNSAVED))).or(made.told.clone().map(Said::look));
            shared.update(|s| {
                if s.joining.start == start {
                    // Someone may have begun to look through the scanner or to calibrate meanwhile.
                    let free = !s.wanted && !s.desk.looking() && !s.desk.working();
                    s.joining.take_mesh(made);
                    (s.joining.fits, s.joining.show_mesh) = (true, free);
                    s.joining.editing = editing;
                    if let Some(c) = &mut s.joining.comparing {
                        c.shown = false;
                    }
                    if free && s.place == crate::live::Workspace::Scanning {
                        s.place = crate::live::Workspace::Processing;
                    }
                    s.message = told.or(s.message.take());
                }
            });
            return Ok(None);
        }
        if let Task::Compare(ask) = &task {
            return self.compare(shared, start, ask, &mut progress).map(|()| None);
        }
        let recorder = self.recorder.as_ref().filter(|_| self.start == start).ok_or("there is no saved scan to work on")?;
        recorder.settle();
        frames::whole(&recorder.dir)?;
        let recording = Recording::open(&recorder.dir)?;
        let scan = self.scan.as_mut().expect("made above");
        let spacing = scan.spacing();
        if let Task::Export(out, all) = &task {
            let calib = shared.lock().desk.store.as_ref().map(|s| s.current().clone()).ok_or(exstar::NO_CALIBRATION)?;
            exstar::free(out)?;
            let (range, dir) = (scan.range, recorder.dir.clone());
            let done = match all {
                false => exstar::export(scan, &dir, &calib, out, &mut progress).map(|(file, _)| Said::good(format!("Saved for EXStar: {}", file.display()))),
                true => export_all(scan, &dir, &calib, out, &mut progress),
            };
            // Making it took the model's place on the graphics card.
            let wanted = { let s = shared.lock(); s.joining.start == start && !s.quit };
            if wanted {
                scan.range = range;
                refine::rebuild(scan, &recording, &mut self.notes, spacing, &mut always)
                    .map_err(|e| format!("{}. Then the scan was closed ({e}); it can be opened again as it was", done.as_ref().map_or_else(|e| e.as_str(), |said| said)))
                    .inspect_err(|_| if !shared.lock().quit { self.close() })?;
                // Everything may stand elsewhere in the grid now, as new frames will.
                self.note();
            }
            let saved = done?;
            shared.update(|s| s.message = Some(saved));
            return Ok(None);
        }
        let mut notes = self.notes.clone();
        let placed: Vec<usize> = recording.poses(&notes).iter().enumerate().filter(|p| p.1.is_some()).map(|p| p.0).collect();
        if matches!(task, Task::Back(n) if n >= placed.len()) {
            return Err("that would take back the whole scan; start a new one instead".into());
        }
        let (range, markers) = { let s = shared.lock(); (s.joining.used(), s.joining.markers.clone()) };
        let (range, markers) = (std::mem::replace(&mut scan.range, range), std::mem::replace(&mut scan.markers, markers));
        let done = match task {
            Task::Refine(spacing) => refine::refine(scan, &recording, &mut notes, spacing, &mut progress).map(Some),
            Task::Back(n) => {
                let from = placed[placed.len() - n];
                notes.dropped.extend((from..recording.len()).filter(|i| !notes.dropped.contains(i)).collect::<Vec<_>>());
                refine::rebuild(scan, &recording, &mut notes, spacing, &mut progress).map(|()| None)
            }
            Task::Open(_) | Task::Import(..) | Task::Join(..) | Task::Whole(_) | Task::Add(..) | Task::Put(..) | Task::Settle(_) | Task::Made(..) | Task::Show(_) | Task::Export(..) | Task::Mesh(_) | Task::Compare(_) => unreachable!("handled above"),
        };
        match done {
            Ok(report) => {
                self.notes = notes;
                shared.update(|s| s.joining.fits &= s.joining.start != start);
                self.note();
                Ok(report)
            }
            Err(e) => {
                // Back to the model there was, unless nobody wants it any more.
                let wanted = { let s = shared.lock(); s.joining.start == start && !s.quit };
                if wanted {
                    (scan.range, scan.markers) = (range, markers);
                    if refine::rebuild(scan, &recording, &mut self.notes, spacing, &mut always).is_err() {
                        if shared.lock().quit {
                            return Err(e);
                        }
                        self.close();
                        return Err(format!("{e}. The scan was closed; it can be opened again as it was"));
                    }
                    // Everything may stand elsewhere in the grid now, as new frames will.
                    self.note();
                }
                Err(e)
            }
        }
    }

    /// Compares the scan as it stands with a reference, or goes on with what was told.
    fn compare(&mut self, shared: &Shared, start: u64, ask: &Ask, progress: refine::Progress) -> Result<(), String> {
        let done = match ask {
            Ask::Open { file, unit, within } => {
                // It may still have to be put upright, as for a mesh.
                let scan = self.scan.as_mut().filter(|s| self.start == start && s.frames > 0).ok_or("there is no scan to compare")?;
                let tiles = scan.tiles(true)?;
                let count: usize = tiles.values().map(|t| t.len()).sum();
                let stays = shared.lock().joining.finish.stays();
                if let Some(better) = scan.upright(&some(&tiles, (count / UPRIGHT_SAMPLES).max(1)), stays) {
                    self.turn(shared, better);
                }
                let recorder = self.recorder.as_ref().ok_or("there is no saved scan to work on")?;
                recorder.settle();
                frames::whole(&recorder.dir)?;
                let (recording, scan) = (Recording::open(&recorder.dir)?, self.scan.as_mut().expect("used above"));
                let (finish, basis) = { let s = shared.lock(); (s.joining.finish.clone(), Basis::of(&s.joining)) };
                let notes = Notes { finish: finish.json(), range: Some(scan.range), ..self.notes.clone() };
                let thing = Thing::of(&recording, &notes, progress)?;
                Comparing::begin(compare::bare(scan, &finish)?, thing, file, *unit, *within, basis, progress)?
            }
            Ask::Place(told) => {
                // Closed while this waited.
                let now = { let s = shared.lock(); s.joining.comparing.clone().ok_or(if s.joining.cancel { STOPPED } else { "nothing is being compared now" })? };
                now.placed(told, progress)?
            }
        };
        shared.update(|s| {
            // Stopped at the last moment, or left for another scan.
            if s.joining.start == start && !s.joining.cancel {
                s.joining.comparing = Some(done);
                s.joining.stand();
            }
        });
        Ok(())
    }

    /// Makes one scan of two and has it opened, or shows what someone has to tell for that.
    fn put_together(&mut self, shared: &Shared, start: u64, [first, second]: [&Path; 2], told: Option<&(both::Place, [Pose; 2])>, progress: refine::Progress) -> Result<(), String> {
        self.write_down(shared, start);
        // Where it lies may be known from putting it in place.
        let lies = project::between(first, second).filter(|_| told.is_none()).map(|p| (both::Place::Own(p), [Pose::default(); 2]));
        let done = both::add(first, second, told.or(lies.as_ref()), &self.place(shared), progress);
        let (mut problem, mut unwanted) = (None, None);
        shared.update(|s| {
            let j = &mut s.joining;
            match done {
                // Stopped at the last moment, or something else has been begun meanwhile.
                done if j.cancel || j.on || j.start != start => {
                    if let Ok(both::Added::Joined(dir, _)) = done {
                        unwanted = Some(dir).filter(|_| j.start == start);
                    }
                    problem = Some(STOPPED.into());
                }
                Ok(both::Added::Joined(dir, told)) => {
                    j.forget();
                    (j.cancel, j.opening, j.putting) = (false, true, true);
                    j.tasks.push_back(Task::Made(dir, joined(&told), first.into()));
                }
                Ok(both::Added::Unsure(adding)) => j.adding = Some(*adding),
                Err(e) => match &mut j.adding {
                    Some(adding) if e != STOPPED => adding.why = e,
                    _ => problem = Some(e),
                },
            }
        });
        if let Some(dir) = unwanted {
            frames::discard(&dir);
        }
        problem.map_or(Ok(()), Err)
    }

    /// What was done last in the scan that is open is on disk then, for what reads it there.
    fn write_down(&mut self, shared: &Shared, start: u64) {
        // What was cut or ticked last belongs to the scan, which may be left for the new one.
        let chosen = { let s = shared.lock(); (s.joining.start == start && self.start == start).then(|| (s.joining.finish.clone(), s.joining.markers.clone())) };
        if let Some((finish, markers)) = chosen {
            if finish != self.finish {
                self.follow(finish.clone());
                shared.update(|s| if s.joining.start == start { s.joining.kept = finish });
            }
            self.look_for(&markers);
        }
        // One of them may be the scan that is open.
        if let Some(r) = &self.recorder {
            r.settle();
        }
    }

    /// Brings in each scan of an EXStar project as a scan of its own, lying as it does there:
    /// into the open project, or into a new one. Returns the first of them, and what to say.
    fn bring_all(&self, shared: &Shared, file: &Path, markers: &Ticked, progress: refine::Progress) -> Result<(PathBuf, Said), String> {
        let open = shared.lock().joining.project.clone().map(|p| self.scans.join(p));
        let dir = match &open {
            Some(dir) => dir.clone(),
            None => project::create(&self.scans, &exstar::name(file))?,
        };
        let (made, report) = exstar::import_each(file, &dir, false, markers, progress).inspect_err(|_| {
            if open.is_none() {
                project::abandon(&dir);
            }
        })?;
        let _one = project::alone();
        // Where others lie already nobody knows how these lie to them.
        let fresh = project::places(&dir).is_empty();
        for (scan, title, pose) in &made {
            let folder = scan.file_name().unwrap_or_default().to_string_lossy();
            project::enter(&dir, scan);
            project::entitle(scan, title)?;
            if fresh {
                project::lay(&dir, &folder, Some(&project::Lies { pose: *pose, how: "exstar".into(), to: None, overlap: 0.0, apart: 0.0, say: None }))?;
            }
        }
        let mut mark: fn(String) -> Said = Said::good;
        let mut said = match made.len() {
            1 => "One scan was brought in".to_string(),
            n if fresh => format!("{n} scans were brought in. They lie together as in EXStar"),
            n => {
                mark = Said::look;
                format!("{n} scans were brought in. Use Put in Place for them, as others lie in this project already")
            }
        };
        let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
        let left: Vec<_> = report["left_out"].as_array().into_iter().flatten().map(|l| format!("\u{201c}{}\u{201d} ({})", text(&l["name"]), text(&l["why"]))).collect();
        if !left.is_empty() {
            said += &format!(". Left out: {}", left.join(", "));
            mark = Said::look;
        }
        if let Some(problem) = report["scans"].as_array().into_iter().flatten().find_map(|s| s["problems"][0].as_str()) {
            said += &format!(". Not all of the project could be read: {problem}");
            mark = Said::look;
        }
        Ok((made[0].0.clone(), mark(said)))
    }

    /// Finds where a scan lies in its project and writes that down, or shows what someone has to
    /// tell for that. Nothing in the scans changes.
    fn put_in_place(&mut self, shared: &Shared, start: u64, against: &[PathBuf], scan: &Path, told: Option<&(both::Place, [Pose; 2])>, progress: refine::Progress) -> Result<(), String> {
        self.write_down(shared, start);
        let (mut best, mut unsure, mut trouble): (Option<(&PathBuf, both::Placed)>, Option<Box<both::Adding>>, _) = (None, None, None);
        for first in against {
            match both::place(first, scan, told, progress) {
                Ok(both::Laid::Sure(p)) if best.as_ref().is_none_or(|(_, b)| b.rank < p.rank) => best = Some((first, p)),
                Ok(both::Laid::Sure(_)) => {}
                Ok(both::Laid::Unsure(adding)) => _ = unsure.get_or_insert(adding),
                Err(e) if e == STOPPED => return Err(e),
                Err(e) => _ = trouble.get_or_insert(e),
            }
        }
        let wanted = |s: &live::State| s.joining.start == start && !s.joining.cancel && !s.quit;
        if !wanted(&shared.lock()) {
            return Err(STOPPED.into());
        }
        let Some((first, placed)) = best else {
            let mut problem = None;
            shared.update(|s| match (unsure, &mut s.joining.adding) {
                (Some(mut adding), _) => {
                    adding.putting = true;
                    s.joining.adding = Some(*adding);
                }
                // Something else can be told then.
                (None, Some(adding)) => adding.why = trouble.take().unwrap_or_default(),
                (None, None) => problem = trouble.take(),
            });
            return problem.map_or(Ok(()), Err);
        };
        let (Some(dir), [Some(one), Some(name)]) = (scan.parent(), [first.as_path(), scan].map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))) else { return Err("This scan is in no project".into()) };
        {
            let _one = project::alone();
            let mut begun = None;
            let base = match project::places(dir).into_iter().find(|p| p.0 == one) {
                Some((_, lies)) => lies.pose,
                // The others go by this one from now on.
                None => {
                    let stands = Notes::load(first)?.stands();
                    begun = Some(project::Lies { pose: stands, how: "first".into(), to: None, overlap: 1.0, apart: 0.0, say: None });
                    stands
                }
            };
            let lies = project::Lies { pose: base.after(&placed.pose), how: placed.how.into(), to: Some(one.clone()), overlap: placed.overlap, apart: placed.apart, say: Some(placed.say.text.clone()) };
            let all: Vec<_> = begun.iter().map(|l| (one.as_str(), Some(l))).chain([(name.as_str(), Some(&lies))]).collect();
            project::lay_all(dir, &all, Some("Put in Place"))?;
        }
        let called = |d: &Path, n: &str| project::title(d).unwrap_or_else(|| n.into());
        let said = Said { text: format!("{}. It lies against \u{201c}{}\u{201d}", placed.say, called(first, &one)), mark: placed.say.mark };
        shared.update(|s| {
            s.joining.adding = None;
            s.listed += 1;
            s.message = Some(said);
        });
        Ok(())
    }

    /// Lays all scans of a project that are in place on each other at once, so that small errors
    /// do not add up from one to the next, and writes that down. Nothing in the scans changes.
    fn settle(&mut self, shared: &Shared, start: u64, dir: &Path, progress: refine::Progress) -> Result<(), String> {
        self.write_down(shared, start);
        let mut all = project::places(dir);
        // The one the others go by stays where it is.
        all.sort_by_key(|(_, l)| l.how != "first");
        let dirs: Vec<PathBuf> = all.iter().map(|(folder, _)| dir.join(folder)).collect();
        let names: Vec<String> = dirs.iter().zip(&all).map(|(d, (folder, _))| project::title(d).unwrap_or_else(|| folder.clone())).collect();
        let scans: Vec<(&Path, Pose)> = dirs.iter().zip(&all).map(|(d, (_, l))| (d.as_path(), l.pose)).collect();
        let done = settle::together(&scans, progress)?;
        if { let s = shared.lock(); s.joining.start != start || s.joining.cancel || s.quit } {
            return Err(STOPPED.into());
        }
        if done.better {
            let _one = project::alone();
            // What was found goes by the scans as they were read.
            let now = project::places(dir);
            let as_read = |(folder, l): &(String, project::Lies)| now.iter().any(|(f, n)| f == folder && { let (mm, degrees) = n.pose.distance(&l.pose); mm < 1e-3 && degrees < 1e-3 });
            if !all.iter().all(as_read) {
                return Err("The scans were changed meanwhile. Try again".into());
            }
            for (i, (_, l)) in all.iter_mut().enumerate().skip(1).filter(|(i, _)| !done.scans[*i].with.is_empty()) {
                (l.pose, l.apart, l.say) = (done.poses[i], done.scans[i].apart, Some(done.say_of(i, &names)));
            }
            project::lay_all(dir, &all.iter().skip(1).map(|(folder, l)| (folder.as_str(), Some(l))).collect::<Vec<_>>(), Some("Fit All Together"))?;
        }
        let said = done.say(&names);
        shared.update(|s| (s.listed, s.message) = (s.listed + 1, Some(said)));
        Ok(())
    }

    /// Does one task and shows how it went.
    fn work(&mut self, shared: &Shared, start: u64, task: Task) {
        // Making a mesh leaves the points and their model alone.
        let (opening, aside) = (task.opens(), matches!(task, Task::Mesh(_) | Task::Add(..) | Task::Put(..) | Task::Settle(_) | Task::Compare(_)));
        let same = aside || matches!(task, Task::Export(..));
        let failed = match task {
            Task::Join(..) | Task::Add(..) => "Could not make one scan of the two",
            Task::Whole(_) => "Could not make one scan of the project",
            Task::Put(..) => "Could not put the scan in place",
            Task::Settle(_) => "Could not fit the scans together",
            Task::Export(_, false) => "Could not save for EXStar",
            Task::Export(_, true) => "Could not save the project for EXStar",
            _ if opening => "Could not open the scan",
            _ => "That did not work",
        };
        if !aside {
            // What a mesh has to say is not to be replaced by what was said before.
            self.told = None;
        }
        self.tasks += u64::from(!aside);
        let result = self.run(shared, start, task);
        if opening && result.is_err() {
            self.close();
        }
        // A whole scan that was made stays when it is another one or the end that is wanted.
        let stopped = result.as_ref().is_err_and(|e| e == STOPPED) && { let s = shared.lock(); s.joining.start == start && !s.quit };
        let before = self.back_to.take().filter(|_| result.is_err());
        if let Some(dir) = self.made.take().filter(|_| stopped) {
            frames::discard(&dir);
        }
        let closed = result.is_err() && self.scan.as_ref().is_none_or(|s| s.frames == 0);
        let (frames, spacing, table) = self.scan.as_ref().map_or((0, 1.0, false), |s| (s.frames, s.spacing(), s.table));
        // After a mesh, too: the last model may not have been looked at, or stand another way now.
        (self.grown, self.due, self.upright_due) = (frames > 0, Instant::now(), Instant::now());
        // The next build looks at which way is up. Without a scan there is nothing to look at.
        self.unchecked = false;
        let (saved, wanted) = (self.saved(), self.notes.wanted.unwrap_or(spacing));
        let object = self.scan.as_ref().and_then(|s| s.cover.object());
        shared.update(|s| {
            s.joining.job = None;
            if s.joining.start != start {
                return;
            }
            // Going back can lead to another project.
            if let Some((name, _)) = &saved {
                s.joining.project = project::of(name);
            }
            (s.joining.frames, s.joining.spacing, s.joining.table, s.joining.saved) = (frames, spacing, table, saved);
            s.joining.object = object;
            s.joining.opening = false;
            s.joining.asked += u64::from(!aside);
            s.listed += u64::from(!same);
            self.asked = s.joining.asked;
            if opening && result.is_ok() && frames > 0 {
                s.joining.next_spacing = wanted;
            }
            // When the program ends in the middle of a job, the scan on disk keeps its cuts.
            if closed && !s.quit {
                s.joining.drop_model();
                s.joining.drop_mesh();
                s.joining.finish.cuts.clear();
                s.joining.finish.placing = Default::default();
            }
            match result {
                Ok(_) if same => {}
                Ok(report) => s.joining.report = report,
                Err(e) if e == STOPPED => {}
                Err(e) => s.message = Some(Said::bad(format!("{failed}: {e}"))),
            }
            if let Some(dir) = before {
                (s.joining.cancel, s.joining.opening, s.joining.putting) = (false, true, false);
                s.joining.tasks.push_back(Task::Open(dir));
            }
        });
    }
}

/// How long to wait before it is tried again.
const MESH_AGAIN: Duration = Duration::from_secs(15);

/// Whether there is a mesh that the disk refused, and nobody is at work.
fn mesh_waits(s: &live::State) -> bool {
    let j = &s.joining;
    crate::commands::only_here(j) && !j.on && !j.editing.busy() && j.baking.is_none() && j.tasks.is_empty()
}

fn stop_joining(shared: &Shared, why: &str) {
    shared.update(|s| {
        s.pause();
        s.message = Some(Said::bad(format!("Scanning stopped: {why}")));
    });
}

/// Turns infrared pairs into depth, always the latest one; pairs that arrive while it
/// is busy are skipped. Joins the depth into the model when that is on.
pub fn depth_loop(shared: &Shared, mut live: Option<depth::Live>, card: Result<Card, String>, scans: PathBuf, build: SyncSender<Work>) {
    let mut session = 0;
    let (mut kept, mut sounds) = { let s = shared.lock(); (s.markers.clone(), s.sounds) };
    let mut joiner = Joiner::new(card, scans, build);
    loop {
        let (task, pair, ready) = {
            let mut state = shared.lock();
            loop {
                if state.quit {
                    let (chosen, tones) = (state.markers.clone(), state.sounds);
                    drop(state);
                    if chosen != kept && let Err(e) = chosen.save(&joiner.scans) {
                        eprintln!("{e}");
                    }
                    if tones != sounds && let Err(e) = coach::save(&joiner.scans, tones) {
                        eprintln!("{e}");
                    }
                    joiner.catch_up(shared);
                    joiner.keep_mesh(shared);
                    joiner.let_go();
                    // Dropping the recorder writes what is still waiting.
                    return;
                }
                if joiner.lost.iter().any(Option::is_some) {
                    drop(state);
                    joiner.farewell(shared);
                    state = shared.lock();
                    continue;
                }
                if joiner.lags(state.joining.on, state.joining.start) {
                    drop(state);
                    joiner.make_good(shared);
                    state = shared.lock();
                    continue;
                }
                if Instant::now() >= joiner.mesh_due && mesh_waits(&state) {
                    drop(state);
                    joiner.keep_mesh(shared);
                    state = shared.lock();
                    continue;
                }
                // Before the next job, which may save the scan or close it.
                if state.joining.left.is_some() || !state.joining.tasks.is_empty() && state.joining.start == joiner.start && state.joining.finish != joiner.finish {
                    drop(state);
                    joiner.catch_up(shared);
                    state = shared.lock();
                    continue;
                }
                if let Some(task) = state.joining.tasks.pop_front() {
                    // From here on New scan and Cancel know that there is something to stop.
                    state.joining.job = Some(Job { what: "Reading the scan", share: 0.0 });
                    break (Some((state.joining.start, task)), None, None);
                }
                if state.sounds != sounds {
                    sounds = state.sounds;
                    drop(state);
                    if let Err(e) = coach::save(&joiner.scans, sounds) {
                        shared.update(|s| s.message = Some(Said::bad(format!("The choice of sounds could not be saved: {e}"))));
                    }
                    state = shared.lock();
                    continue;
                }
                if state.markers != kept {
                    kept = state.markers.clone();
                    drop(state);
                    if let Err(e) = kept.save(&joiner.scans) {
                        shared.update(|s| s.message = Some(Said::bad(format!("The choice of stickers and tags could not be saved: {e}"))));
                    }
                    state = shared.lock();
                    continue;
                }
                if state.joining.start == joiner.start && joiner.scan.as_ref().is_some_and(|s| s.markers != state.joining.markers) {
                    let markers = state.joining.markers.clone();
                    drop(state);
                    joiner.look_for(&markers);
                    state = shared.lock();
                    continue;
                }
                if state.joining.start == joiner.start && state.joining.finish != joiner.finish {
                    // Writes to disk, which nobody else should have to wait for.
                    let finish = state.joining.finish.clone();
                    drop(state);
                    joiner.follow(finish.clone());
                    let start = joiner.start;
                    shared.update(|s| if s.joining.start == start { s.joining.kept = finish });
                    state = shared.lock();
                    continue;
                }
                // A scan that was left must not keep its folder from being moved or deleted.
                if state.joining.start != joiner.start && joiner.recorder.is_some() {
                    drop(state);
                    joiner.close();
                    state = shared.lock();
                    continue;
                }
                if (state.joining.checking || state.joining.advising) && state.joining.start == joiner.start {
                    let now = joiner.scan.as_ref().filter(|s| s.frames > 0).map(|s| (joiner.start, joiner.tasks, s.run, s.frames));
                    if now.is_some() && (now != joiner.covered || state.joining.cover.is_none()) {
                        joiner.covered = now;
                        drop(state);
                        let cover = joiner.scan.as_ref().map(|s| Arc::new(s.cover.clone()));
                        shared.update(|s| {
                            if s.joining.start == joiner.start {
                                s.joining.cover = cover;
                            }
                        });
                        state = shared.lock();
                        continue;
                    }
                }
                if let Some(pair) = state.pair.take() {
                    break (None, Some(pair), None);
                }
                if let Some(ready) = state.ready.take() {
                    break (None, None, Some(ready));
                }
                if joiner.due() {
                    break (None, None, None);
                }
                state = shared.wait(state, IDLE);
            }
        };
        if let Some((start, task)) = task {
            joiner.work(shared, start, task);
        }
        if let (Some((id, right, left)), Some(live)) = (pair, &mut live) {
            if id != session {
                session = id;
                let news = shared.lock().desk.news();
                if let Some(Err(e)) = news.map(|calib| live.change(calib)) {
                    shared.update(|s| s.message = Some(Said::bad(format!("The calibration does not work: {e}"))));
                }
                live.restart();
                joiner.joined_last = false;
            }
            // Of this image; the next one may be corrected further.
            let (lens, camera, eye) = (live.lens(), live.color_camera(), live.left_camera());
            match live.depth(&right.data, &left.data) {
                Ok(depth) => {
                    // A pair can still be in work when its session has ended.
                    if shared.lock().session != id {
                        continue;
                    }
                    await_picture(shared, id, left.id, PICTURE_LATEST);
                    let shot = Shot { id: left.id, ready: live.corrected, lens, camera, depth: &depth, left: (&left.data, eye), at: left.at.map(outside_device::seconds) };
                    {
                        let mut state = shared.lock();
                        state.tilt_deg = live.tilt.map(|t| t.map(f64::to_degrees));
                        state.engine.clone_from(&live.engine);
                    }
                    joiner.pair = joiner.pairs.wanted().then(|| {
                        let seen = pairs::Seen { tilt: live.tilt, calibration: live.calibration().clone(), exposure: shared.lock().exposure };
                        Pair { right: right.data.to_vec(), left: left.data.to_vec(), seen }
                    });
                    joiner.take(shared, shot);
                    joiner.pair = None;
                }
                Err(e) => shared.update(|s| s.message = Some(Said::bad(format!("depth: {e}")))),
            }
        }
        if let Some((id, Ready { id: number, at, lens, camera, depth })) = ready.filter(|r| shared.lock().session == r.0) {
            if id != session {
                session = id;
                joiner.joined_last = false;
            }
            joiner.take(shared, Shot { id: number, ready: true, lens, camera: camera.clone(), depth: &depth, left: (&[], camera), at: at.map(outside_device::seconds) });
        }
        if let Err(e) = joiner.send(shared) {
            (joiner.grown, joiner.unchecked) = (false, false);
            stop_joining(shared, &e);
        }
    }
}

/// Waits for the colour picture of a frame: the scanner sends it after the infrared images, and the
/// depth can be ready sooner. Once the next pair or a later picture is there, it was lost. Without
/// pictures lately none will come.
fn await_picture(shared: &Shared, session: u64, id: u32, longest: Duration) {
    let until = Instant::now() + longest;
    let mut s = shared.lock();
    while s.color && s.wanted && s.session == session && !s.quit && s.pair.is_none() && s.pictures.back().is_some_and(|p| p.0 < id && id - p.0 <= 3) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        s = shared.wait(s, left);
    }
}

/// Keeps a colour picture until the depth of the same moment is there.
pub fn keep_picture(shared: &Shared, id: u32, data: &[u8]) {
    let mut state = shared.lock();
    state.pictures.push_back((id, Arc::new(data.to_vec())));
    if state.pictures.len() > 6 {
        state.pictures.pop_front();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::said::Mark;
    use crate::{calibrate, capture};
    use crate::coach::Hint;
    use crate::live::AtEnd;
    use crate::same;
    use crate::scan::tests::{photograph, place, scene, LENS};

    /// Works on the simulated table without a scanner, and without the threads.
    struct Rig {
        joiner: Joiner,
        shared: Shared,
        work: Receiver<Work>,
    }

    impl Rig {
        /// Always gives one: without a graphics card, opening it ends the test.
        fn new(name: &str) -> Option<Self> {
            let card = Card::open().ok()?;
            let scans = std::env::temp_dir().join(format!("einstar-joiner-{name}-{}", std::process::id()));
            let (build, work) = std::sync::mpsc::sync_channel(1);
            let shared = Shared::new();
            {
                // Coarser than usual, which is enough here and quicker.
                let mut s = shared.lock();
                s.joining.on = true;
                (s.usual.spacing, s.joining.spacing, s.joining.next_spacing) = (1.0, 1.0, 1.0);
            }
            Some(Rig { joiner: Joiner::new(Ok(card), scans, build), shared, work })
        }

        /// Takes one frame from there; whether it was joined.
        fn see(&mut self, id: u32, at: &Pose) -> bool {
            self.see_taken(id, at, Some(f64::from(id) * 0.09))
        }

        /// The same for a frame taken then, or for one of a recording.
        fn see_taken(&mut self, id: u32, at: &Pose, when: Option<f64>) -> bool {
            rest::tests::later(Duration::from_millis(90));
            let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
            self.joiner.add(&self.shared, Shot { id, ready: true, lens: LENS, camera: camera.clone(), depth: &photograph(at, true, id), left: (&[], camera), at: when }).unwrap().is_some()
        }

        /// Scans from these angles; how many frames were joined.
        fn scan(&mut self, degrees: std::ops::Range<u32>) -> usize {
            degrees.filter(|&d| self.see(d, &place(f64::from(d)))).count()
        }

        fn range(&self, near: f64, far: f64) {
            self.shared.lock().joining.range = [near, far];
        }

        fn work(&mut self, task: Task) -> Option<String> {
            self.shared.lock().message = None;
            let start = self.shared.lock().joining.start;
            self.joiner.work(&self.shared, start, task);
            self.shared.lock().message.clone().map(|m| m.text)
        }

        fn mark(&self) -> Option<Mark> {
            self.shared.lock().message.as_ref().map(|m| m.mark)
        }

        fn folder(&self) -> PathBuf {
            self.joiner.recorder.as_ref().unwrap().dir.clone()
        }

        /// Opens a scan whose first frame was taken from `first` degrees. Returns the number
        /// of frames and the share of the model that is not where the simulated things are.
        fn reopened(&mut self, dir: &std::path::Path, first: f64) -> (usize, f64) {
            assert_eq!(self.work(Task::Open(dir.into())), None);
            let from = Recording::open(dir).unwrap().poses(&self.joiner.notes).into_iter().flatten().next().unwrap();
            let back = place(first).after(&from.inverse());
            let scan = self.joiner.scan.as_mut().unwrap();
            let spacing = scan.spacing();
            let corners = scan.corners().unwrap();
            let off = corners.iter().filter(|c| scene(back.apply(crate::mesh::position(c, spacing)), true).abs() > 3.0).count();
            (scan.frames, off as f64 / corners.len() as f64)
        }

        fn cancel(&self, cancel: bool) {
            self.shared.lock().joining.cancel = cancel;
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.joiner.recorder = None;
            std::fs::remove_dir_all(&self.joiner.scans).ok();
        }
    }

    #[test]
    fn a_model_is_not_the_last_before_its_way_up_was_looked_at() {
        let Some(mut rig) = Rig::new("upright") else { return };
        assert!(rig.scan(0..6) > 0);
        // While scanning that has time, but not after the last frame.
        rig.joiner.upright_due = Instant::now() + UPRIGHT_EVERY * 100;
        for on in [true, false] {
            (rig.shared.lock().joining.on, rig.joiner.grown, rig.joiner.due) = (on, true, Instant::now());
            rig.joiner.send(&rig.shared).unwrap();
            assert_eq!(rig.work.recv().unwrap().unchecked, on);
        }
    }

    #[test]
    fn a_wrong_table_comes_right_when_the_scan_is_opened() {
        let Some(mut rig) = Rig::new("table") else { return };
        rig.scan(0..20);
        rig.shared.update(|s| s.joining.saved = rig.joiner.saved());
        let dir = rig.folder();
        rig.reopened(&dir, 0.0);
        rig.joiner.send(&rig.shared).unwrap();
        let right = rig.joiner.notes.clone();
        let (level, table) = right.level.unwrap();
        assert!(table && level.apply(right.poses.iter().flatten().next().unwrap().t)[2] > 50.0);
        // 30 mm higher there is nothing flat, and most of it is below.
        let wrong = Pose { t: [level.t[0], level.t[1], level.t[2] - 30.0], ..level };
        let view = { let v: [f64; 16] = std::array::from_fn(|i| if i % 5 == 0 { 0.001 } else { 0.0 }); v };
        let cut = crate::finish::Cut::new(&view, &[0.9, 0.9, 1.0, 0.9, 1.0, 1.0]).unwrap();
        for cuts in [vec![cut], Vec::new()] {
            rig.joiner.close();
            let stays = !cuts.is_empty();
            let finish = Finish { no_table: true, cuts, ..Finish::default() };
            Notes { level: Some((wrong, true)), finish: finish.json(), ..right.clone() }.save(&dir).unwrap();
            while rig.work.try_recv().is_ok() {}
            rig.reopened(&dir, 0.0);
            rig.joiner.send(&rig.shared).unwrap();
            // The first model of it knows already, and so does the file.
            let (work, saved) = (rig.work.try_recv().unwrap(), Notes::load(&dir).unwrap());
            let (now, found) = saved.level.unwrap();
            assert!(found != stays && work.table == found && rig.shared.lock().joining.table == found);
            let off = now.distance(if stays { &wrong } else { &level });
            assert!(off.0 < 1.0 && off.1 < 0.5 && (!stays || off.0 < 1e-9), "{stays}: {off:?}");
            assert_eq!(work.turned, !stays);
            assert_eq!(Finish::from_json(&saved.finish), finish);
        }
    }

    #[test]
    fn a_mesh_and_a_comparison_put_a_scan_upright_first() {
        let Some(mut rig) = Rig::new("levels") else { return };
        rig.scan(0..20);
        rig.shared.update(|s| (s.joining.on, s.joining.saved) = (false, rig.joiner.saved()));
        let dir = rig.folder();
        rig.reopened(&dir, 0.0);
        rig.joiner.send(&rig.shared).unwrap();
        // On a thread of its own, as it once waited for itself for ever here.
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let right = rig.joiner.notes.clone();
            let (level, _) = right.level.unwrap();
            let wrong = Pose { t: [level.t[0], level.t[1], level.t[2] - 30.0], ..level };
            // It was moved, and that was taken back.
            let mut finish = Finish::default();
            finish.placing.put("Moved", placing::shift([0.0, 0.0, 9.0]));
            assert!(finish.placing.undo());
            for task in [Task::Mesh(Make::default()), Task::Compare(Ask::Open { file: dir.join("none.stl"), unit: None, within: 0.2 })] {
                let mesh = matches!(task, Task::Mesh(_));
                rig.joiner.close();
                Notes { level: Some((wrong, true)), finish: finish.json(), ..right.clone() }.save(&dir).unwrap();
                rig.reopened(&dir, 0.0);
                assert!(rig.joiner.scan.as_ref().unwrap().level.distance(&wrong).0 < 1e-6 && rig.shared.lock().joining.finish == finish);
                let told = rig.work(task);
                let off = rig.joiner.scan.as_ref().unwrap().level.distance(&level);
                assert!(off.0 < 1.0 && off.1 < 0.5, "{off:?} {told:?}");
                let s = rig.shared.lock();
                assert!(s.joining.finish.placing == Default::default() && (!mesh || s.joining.mesh_current()), "{told:?}");
            }
            done.send(()).unwrap();
        });
        ended.recv_timeout(Duration::from_secs(300)).expect("it failed, or waits for itself");
    }

    #[test]
    fn a_recording_says_nothing_about_what_sits_on_the_scanner() {
        let Some(mut rig) = Rig::new("recorded") else { return };
        assert_eq!(rig.scan(0..4), 4);
        assert_eq!(rig.shared.outside.frames(), 4);
        assert!((4..8).all(|d| rig.see_taken(d, &place(f64::from(d)), None)));
        assert_eq!(rig.shared.outside.frames(), 4);
    }

    /// How the scanner stands when it is picked up from where it looked from `degrees`.
    fn lifted(degrees: f64, up: f64) -> Pose {
        place(degrees).after(&Pose { t: [0.0, 0.0, -up], ..Pose::default() })
    }

    /// Scans from one place `n` times, a second apart, with frames numbered from `from` on. How
    /// many were joined.
    fn hold(rig: &mut Rig, from: u32, degrees: f64, n: u32) -> usize {
        let held = (0..n).filter(|i| {
            rest::tests::later(Duration::from_millis(810));
            rig.see(from + i, &place(degrees))
        });
        held.count()
    }

    #[test]
    fn a_scanner_that_lies_still_waits_and_goes_on() {
        let Some(mut rig) = Rig::new("rest") else { return };
        rig.shared.lock().color = false;
        assert_eq!(rig.scan(0..20), 20);
        // Coming to lie is a move, too.
        assert!((5..=6).contains(&hold(&mut rig, 20, 20.0, 8)));
        assert!(rig.shared.lock().joining.resting() && rig.shared.lock().signal() == capture::Signal::Blue);
        // One image that differs is not enough, and then the place has to be found and confirmed.
        assert!(!rig.see(28, &lifted(20.0, 20.0)) && rig.shared.lock().joining.resting());
        let found = (0..20).position(|i| rig.see(29 + i, &lifted(20.0 + f64::from(i), 20.0)));
        assert!(found.is_some_and(|n| n < 4), "{found:?}");
        assert!(!rig.shared.lock().joining.still && rig.shared.lock().joining.problem.is_none());
        // Pausing it meanwhile is pausing it.
        hold(&mut rig, 50, 24.0, 8);
        assert!(rig.shared.lock().joining.resting());
        rig.shared.lock().pause();
        assert!(!rig.shared.lock().joining.still && hold(&mut rig, 58, 24.0, 2) == 0);
        let dir = rig.folder();
        let (_, off) = rig.reopened(&dir, 0.0);
        assert!(off < 0.001, "{off} off");
    }

    #[test]
    fn who_scans_is_told_when_it_is_lost_and_found_again() {
        let Some(mut rig) = Rig::new("coach") else { return };
        assert_eq!(rig.scan(0..20), 20);
        let hint = |rig: &Rig| rig.shared.lock().joining.hint;
        assert_eq!(hint(&rig), None);
        // To the other side at once, where nothing is known yet.
        assert!((20..32).all(|i| !rig.see(i, &place(180.0 + f64::from(i)))));
        assert_eq!((hint(&rig), rig.shared.lock().signal()), (Some(Hint::Lost), capture::Signal::Red));
        assert!((32..44).any(|i| rig.see(i, &place(f64::from(i) - 25.0))) && hint(&rig).is_none());
        // Paused, there is nothing to tell.
        rig.shared.lock().joining.hint = Some(Hint::Near);
        rig.shared.lock().pause();
        assert_eq!(hint(&rig), None);
    }

    #[test]
    fn a_scan_that_began_lying_begins_when_picked_up() {
        let Some(mut rig) = Rig::new("lying") else { return };
        rig.shared.lock().color = true;
        assert_eq!(hold(&mut rig, 0, 50.0, 8), 5);
        assert!(rig.shared.lock().joining.resting());
        // The colour light takes a moment to come on.
        assert!((0..4).all(|i| !rig.see(8 + i, &lifted(f64::from(i), 20.0))));
        rig.shared.lock().color = false;
        assert!((4..20).all(|i| rig.see(8 + i, &place(f64::from(i)))));
        let scan = rig.joiner.scan.as_ref().unwrap();
        assert_eq!((scan.frames, scan.run), (16, 1));
        let dir = rig.folder();
        let (frames, off) = rig.reopened(&dir, 4.0);
        assert!(frames == 16 && off < 0.001, "{frames} frames, {off} off");
    }

    #[test]
    fn frames_after_refining_or_taking_back_fit() {
        let Some(mut rig) = Rig::new("after") else { return };
        assert_eq!(rig.scan(0..30), 30);
        let dir = rig.folder();
        assert_eq!(rig.work(Task::Refine(0.5)), None);
        // The next one finds the place and the one after it confirms that.
        assert_eq!(rig.scan(30..45), 14);
        assert_eq!(rig.work(Task::Back(10)), None);
        assert_eq!(rig.scan(35..45), 9);
        let (frames, off) = rig.reopened(&dir, 0.0);
        assert!(frames == 43 && off < 0.001, "{frames} frames, {off} off");
    }

    #[test]
    fn a_late_picture_is_waited_for_but_not_a_lost_one() {
        const LONG: Duration = Duration::from_secs(120);
        let shared = Arc::new(Shared::new());
        shared.lock().wanted = true;
        let wait = |id: u32, longest: Duration, then: fn(&mut crate::live::State)| {
            let other = shared.clone();
            let late = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                other.update(then);
            });
            let began = Instant::now();
            await_picture(&shared, 0, id, longest);
            let (took, last) = (began.elapsed(), shared.lock().pictures.back().map(|p| p.0));
            late.join().unwrap();
            assert!(took < LONG / 2, "{id}: {took:?}");
            (took, last)
        };
        let comes = |id: u32| (id, Arc::new(Vec::new()));
        // None so far, so none is waited for; then there is one.
        wait(7, LONG, |_| {});
        shared.lock().pictures.push_back(comes(7));
        wait(7, LONG, |_| {});
        // A late one is there when the wait is over, and also one that says that this one was lost.
        assert_eq!(wait(8, LONG, |s| s.pictures.push_back((8, Arc::new(Vec::new())))).1, Some(8));
        assert_eq!(wait(9, LONG, |s| s.pictures.push_back((10, Arc::new(Vec::new())))).1, Some(10));
        // The next pair, colour switched off, Stop, another session and the end end it, too.
        let ends: [fn(&mut crate::live::State); 5] = [
            |s| s.pair = Some((0, capture::Frame::new(0, 9, Vec::new()), capture::Frame::new(1, 9, Vec::new()))),
            |s| s.color = false,
            |s| s.wanted = false,
            |s| s.session = 1,
            |s| s.quit = true,
        ];
        for end in ends {
            wait(11, LONG, end);
            let mut s = shared.lock();
            (s.pair, s.color, s.wanted, s.session, s.quit) = (None, true, true, 0, false);
        }
        // Nothing comes any more.
        assert!(wait(12, Duration::from_millis(80), |_| {}).0 >= Duration::from_millis(80));
        wait(14, LONG, |_| {});
    }

    #[test]
    fn only_what_is_ticked_is_looked_for() {
        let Some(mut rig) = Rig::new("ticked") else { return };
        let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let mut tags = Ticked::default();
        tags.set("tags-24", true);
        // How many tags are in view, and how many corners the scan knows, after some frames.
        let look = |rig: &mut Rig, from: u32, ticked: &Ticked| {
            rig.shared.lock().joining.markers = ticked.clone();
            for id in from..from + 5 {
                let (at, picture) = (place(f64::from(id)), same::tests::picture(&place(f64::from(id)), &same::tests::four(), id));
                rig.shared.lock().pictures.push_back((id, Arc::new(picture)));
                rig.joiner.add(&rig.shared, Shot { id, ready: true, lens: LENS, camera: camera.clone(), depth: &photograph(&at, false, id), left: (&[], camera.clone()), at: Some(f64::from(id) * 0.09) }).unwrap();
            }
            let known = rig.joiner.scan.as_ref().map_or(0, |s| s.board.count());
            (rig.joiner.seen.as_ref().map(|seen| marks::count(seen).tags), known)
        };
        // Looking, before the scan.
        rig.shared.lock().joining.on = false;
        assert_eq!(look(&mut rig, 0, &tags), (Some(4), 0));
        rig.shared.lock().joining.on = true;
        assert_eq!(look(&mut rig, 0, &tags), (Some(4), 16));
        let dir = rig.folder();
        assert_eq!(Notes::load(&dir).unwrap().markers, Some(tags.clone()));
        // Tags of another size than the ones there.
        assert_eq!(look(&mut rig, 5, &Ticked::default()), (Some(0), 0));
        let mut nothing = Ticked::default();
        nothing.set("dots-6", false);
        nothing.set("tags-20", false);
        assert_eq!(look(&mut rig, 10, &nothing), (None, 0));
        assert_eq!(Notes::load(&dir).unwrap().markers, Some(nothing));
        // Refining looks again, for what is ticked then, and that comes back with the scan.
        rig.shared.lock().joining.markers = tags.clone();
        assert_eq!(rig.work(Task::Refine(1.0)), None);
        assert_eq!(rig.joiner.scan.as_ref().unwrap().board.count(), 16);
        rig.shared.lock().joining.markers = Ticked::default();
        assert_eq!(rig.work(Task::Open(dir.clone())), None);
        assert_eq!((rig.shared.lock().joining.markers.clone(), rig.joiner.scan.as_ref().unwrap().board.count()), (tags, 16));
        // Taking back too much changes nothing, not even what is ticked.
        let given = rig.shared.lock().joining.markers.clone();
        rig.shared.lock().joining.markers = Ticked::default();
        assert!(rig.work(Task::Back(100)).is_some_and(|m| m.contains("whole scan")) && rig.mark() == Some(Mark::Bad));
        assert_eq!(rig.joiner.scan.as_ref().unwrap().markers, given);
        // An older scan does not say. It was made when everything was looked for.
        let mut notes = Notes::load(&dir).unwrap();
        notes.markers = None;
        notes.save(&dir).unwrap();
        rig.shared.lock().joining.markers = Ticked::default();
        assert_eq!(rig.work(Task::Open(dir)), None);
        assert_eq!((rig.shared.lock().joining.markers.clone(), rig.joiner.scan.as_ref().unwrap().board.count()), (Ticked::all(), 16));
        rig.joiner.close();
        std::fs::remove_dir_all(&rig.joiner.scans).unwrap();
    }

    #[test]
    fn a_scan_is_compared_with_a_moved_copy_of_itself() {
        let Some(mut rig) = Rig::new("compare") else { return };
        assert!(rig.work(Task::Compare(Ask::Open { file: "x.stl".into(), unit: None, within: 0.2 })).is_some_and(|m| m.contains("no scan")));
        rig.scan(0..20);
        // Its own surface, moved.
        let m = compare::bare(rig.joiner.scan.as_mut().unwrap(), &Finish::default()).unwrap();
        let points: Vec<_> = m.mesh().corners.iter().map(|c| m.level.apply(crate::mesh::position(c, m.spacing))).collect();
        let r = crate::reference::Reference::new(points.clone(), m.mesh().triangles.clone(), 1.0).unwrap();
        let place = Pose { r: crate::depth::rotation([0.5, 1.0, -0.4]), t: [50.0, 70.0, -20.0] };
        let file = compare::tests::saved(&r, &place, "scan");
        let ask = || Task::Compare(Ask::Open { file: file.clone(), unit: None, within: 0.2 });
        let told = rig.work(ask());
        let seen = |rig: &Rig| crate::server::state_json(&rig.shared.lock())["scan"]["compare"].clone();
        println!("{told:?} {:#}", seen(&rig));
        // It may look the same from two sides; three places settle it.
        if seen(&rig)["sure"] == false {
            let back = place.inverse();
            let pairs = [[0.0; 3], [60.0, 0.0, 0.0], [0.0, 60.0, 0.0]].map(|p| (p, back.apply(p))).to_vec();
            assert_eq!(rig.work(Task::Compare(Ask::Place(compare::Told::Points(pairs)))), None);
        }
        let c = seen(&rig);
        println!("{c:#}");
        assert!(c["sure"] == true && c["current"] == true && c["result"]["most_mm"].as_f64().unwrap() < 0.1, "{c}");
        let version = rig.shared.lock().joining.comparing.as_ref().unwrap().model().version;
        assert!(rig.shared.lock().joining.drawn(true).is_some_and(|m| m.version == version));
        // A mesh made now is what is looked at; more frames put the comparison out of date.
        assert_eq!(rig.work(Task::Mesh(Make::default())), None);
        assert!(seen(&rig)["shown"] == false && seen(&rig)["current"] == true);
        rig.scan(20..23);
        assert!(seen(&rig)["current"] == false);
        // Cancelled, the one there was stays.
        rig.cancel(true);
        rig.work(ask());
        rig.cancel(false);
        assert!(seen(&rig)["current"] == false && seen(&rig)["result"] == c["result"]);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_scan_that_was_moved_stays_so_and_nothing_is_built_for_it() {
        let Some(mut rig) = Rig::new("placed") else { return };
        rig.scan(0..12);
        let dir = rig.folder();
        rig.shared.lock().joining.on = false;
        assert_eq!(rig.work(Task::Mesh(Make { smooth: crate::smooth::Smooth::Off, ..Make::default() })), None);
        rig.joiner.recorder.as_ref().unwrap().settle();
        let (before, frames) = (Notes::load(&dir).unwrap(), std::fs::read(dir.join("frames.bin")).unwrap());
        let level = before.level.unwrap().0;
        let mesh = || rig.shared.lock().joining.made.clone().unwrap().model.clone();
        let first = mesh();
        let place = placing::turn(1, 180.0, [10.0, 20.0, 30.0]).after(&placing::shift([5.0, -7.5, 0.25]));
        // As it goes in the program, which has heard of everything else before.
        let chosen = rig.shared.lock().joining.finish.clone();
        rig.joiner.follow(chosen);
        rig.joiner.grown = false;
        let finish = { let mut s = rig.shared.lock(); s.joining.put("Moved", place); s.joining.finish.clone() };
        rig.joiner.follow(finish);
        assert!(!rig.joiner.grown, "something is built");
        assert_eq!(mesh().level, place.after(&first.base));
        assert!(std::ptr::eq(mesh().mesh(), first.mesh()));
        // Only where it stands was written down.
        let notes = Notes::load(&dir).unwrap();
        assert!(notes.poses == before.poses && notes.level == before.level && notes.stands() == place.after(&level));
        assert!(std::fs::read(dir.join("frames.bin")).unwrap() == frames);
        // The next frame shows the scanner where the scan is, and the program levels it no more.
        rig.shared.lock().joining.on = true;
        assert!(rig.scan(12..15) > 0);
        rig.joiner.turn(&rig.shared, (Pose { t: [0.0, 0.0, 50.0], ..level }, false));
        assert!(rig.joiner.scan.as_ref().unwrap().level == level);
        rig.shared.lock().joining.on = false;

        // A copy of its folder, as in a project, opens where it was put, with its mesh.
        rig.joiner.recorder.as_ref().unwrap().settle();
        let copy = dir.with_file_name("copy");
        std::fs::create_dir_all(&copy).unwrap();
        for f in std::fs::read_dir(&dir).unwrap().flatten() {
            std::fs::copy(f.path(), copy.join(f.file_name())).unwrap();
        }
        rig.shared.update(|s| s.begin());
        assert!(rig.shared.lock().joining.finish.placing.none());
        assert_eq!(rig.work(Task::Open(copy.clone())), None);
        let (finish, made, fits) = { let s = rig.shared.lock(); (s.joining.finish.clone(), s.joining.made.clone().unwrap(), s.joining.fits) };
        assert!(finish.placing.now() == place && made.model.place == place && made.model.base == first.base);
        // Frames have come since the mesh was made.
        assert!(!fits);
        // And what is built from now on stands there too, also in files made without the window.
        let scan = rig.joiner.scan.as_mut().unwrap();
        let (tiles, spacing, base, table) = (scan.tiles(true).unwrap(), scan.spacing(), scan.level, scan.table);
        let model = Parts::default().build((1, 1), false, tiles, spacing, base, table, &finish);
        assert!(model.level == place.after(&base) && model.base == base && model.corners > 1000);
        let out = dir.with_file_name("out.ply");
        crate::export::run(&copy, &out, false).unwrap();
        let ply = std::fs::read(&out).unwrap();
        let body = ply.windows(11).position(|w| w == b"end_header\n").unwrap() + 11;
        let point: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(ply[body + 4 * k..][..4].try_into().unwrap()));
        let back = place.after(&base).inverse().apply(point.map(f64::from)).map(|v| v / spacing);
        assert!(back.iter().all(|v| (v * 32.0 - (v * 32.0).round()).abs() < 0.02), "{back:?}");
    }

    #[test]
    fn a_mesh_is_made_kept_and_out_of_date_when_it_should_be() {
        let plain = || Make { smooth: crate::smooth::Smooth::Off, kind: crate::make::Kind::Open, ..Make::default() };
        let Some(mut rig) = Rig::new("mesh") else { return };
        let state = |rig: &Rig| { let s = rig.shared.lock(); (s.joining.made.as_ref().map(|m| (m.model.corners, m.model.triangles)), s.joining.mesh_current()) };
        assert!(rig.work(Task::Mesh(plain())).is_some_and(|m| m.contains("no scan")));
        rig.scan(0..20);
        let dir = rig.folder();
        assert_eq!((rig.work(Task::Mesh(plain())), state(&rig).1), (None, true));
        let first = rig.shared.lock().joining.made.clone().unwrap();
        let points = rig.joiner.scan.as_mut().unwrap().corners().unwrap().len();
        println!("{} of {points} corners, {} triangles, {:?}, {:.2} s", first.model.corners, first.model.triangles, first.apart, first.seconds);
        // Nearly every point is a corner. A few, here 494 of 209034, are only in triangles that lay back to back with a
        // filling, which a mesh has not. The surface beside them is in a cube that touches theirs.
        assert!(first.model.triangles > 1000 && first.model.spacing == 1.0 && first.apart.most < 1e-6 && first.apart.worst < 2.0);
        assert!(points >= first.model.corners && (points - first.model.corners) * 200 < points);
        assert!(rig.shared.lock().joining.drawn(true).is_some_and(|m| m.version == first.model.version));
        // A cut puts it out of date, and taking that back does not.
        let mut view = [0.0; 16];
        (view[0], view[5], view[10], view[15]) = (0.01, 0.01, 0.01, 1.0);
        let cut = crate::finish::Cut::new(&view, &[-0.5, -0.5, 0.5, -0.5, 0.5, 0.5]).unwrap();
        rig.shared.lock().joining.finish.cuts.push(cut);
        assert!(!state(&rig).1 && rig.shared.lock().joining.drawn(true).is_none_or(|m| m.version != first.model.version));
        rig.shared.lock().joining.finish.cuts.clear();
        assert!(state(&rig).1);
        // Cancelled, the one there was stays.
        rig.cancel(true);
        rig.work(Task::Mesh(Make { detail: Some(0.7), ..plain() }));
        rig.cancel(false);
        assert!(state(&rig).1 && rig.shared.lock().joining.made.as_ref().unwrap().model.version == first.model.version);
        // Finer, in a grid of its own; the scan goes on in the one it had.
        assert_eq!(rig.work(Task::Mesh(Make { detail: Some(0.7), ..plain() })), None);
        let finer = rig.shared.lock().joining.made.clone().unwrap();
        println!("{} corners, {} triangles, {:?}, {:.2} s", finer.model.corners, finer.model.triangles, finer.apart, finer.seconds);
        assert!(finer.model.spacing == 0.7 && finer.model.corners as f64 > 1.7 * first.model.corners as f64 && finer.apart.most < 0.3);
        // The points are sent once more, in case they were not looked at yet; a cut drawn on the
        // mesh counts even if the scan was put upright for it.
        assert!(rig.joiner.grown);
        rig.joiner.grown = false;
        assert_eq!((rig.work(Task::Mesh(Make { detail: Some(0.7), ..plain() })), rig.joiner.grown), (None, true));
        let finer = rig.shared.lock().joining.made.clone().unwrap();
        rig.shared.lock().joining.turned = u64::MAX;
        assert!(rig.shared.lock().joining.stands(finer.model.version) && !rig.shared.lock().joining.stands(finer.model.version + 1));
        rig.shared.lock().joining.turned = 0;
        // The next frame finds the place again, as the scanner may have been moved meanwhile.
        assert_eq!(rig.scan(20..23), 2);
        assert!(!state(&rig).1);
        assert_eq!(rig.work(Task::Mesh(plain())), None);
        let before = state(&rig);
        // It is there again when the scan is opened, and out of date once frames are taken back.
        let (frames, off) = rig.reopened(&dir, 0.0);
        assert!(frames == 22 && off < 0.001, "{frames} frames, {off} off");
        assert_eq!((state(&rig), before.1), (before, true));
        assert_eq!(rig.work(Task::Back(3)), None);
        assert!(state(&rig).0.is_some() && !state(&rig).1);
        // A damaged one is left alone, and the scan opens.
        std::fs::write(dir.join("mesh.bin"), b"EINMESH1 and then nothing").unwrap();
        rig.reopened(&dir, 0.0);
        assert!(state(&rig).0.is_none());
        // One that cannot be read now, and was edited, is not made anew without asking.
        std::fs::write(dir.join(crate::history::FILE), b"edits").unwrap();
        rig.reopened(&dir, 0.0);
        assert!(rig.shared.lock().joining.editing.trouble.is_none());
        std::fs::remove_file(dir.join("mesh.bin")).unwrap();
        std::fs::create_dir(dir.join("mesh.bin")).unwrap();
        assert!(rig.work(Task::Open(dir.clone())).is_some_and(|m| m.contains("could not be read")));
        assert!(rig.shared.lock().joining.editing.trouble.is_some());
        rig.joiner.close();
        std::fs::remove_dir_all(&rig.joiner.scans).unwrap();
    }

    #[test]
    fn what_the_disk_refuses_is_said_and_written_later() {
        let Some(mut rig) = Rig::new("unwritten") else { return };
        rig.scan(0..10);
        let dir = rig.folder();
        let (full, all) = (dir.join(frames::NO_ROOM), || Recording::open(&dir).unwrap().len());
        let bare = || Finish::from_json(&Notes::load(&dir).unwrap().finish).no_table;
        let said = |rig: &Rig| rig.shared.lock().message.take().map(|m| m.text).unwrap_or_default();
        let fill = |on: bool| if on { std::fs::write(&full, "").unwrap() } else { std::fs::remove_file(&full).unwrap() };
        rig.joiner.recorder.as_ref().unwrap().settle();
        let before = all();
        assert!(!rig.joiner.lags(true, rig.joiner.start));
        // While scanning: it pauses at once, and says what to do.
        fill(true);
        rig.scan(10..13);
        rig.joiner.recorder.as_ref().unwrap().settle();
        assert!(rig.joiner.lags(true, rig.joiner.start));
        rig.joiner.make_good(&rig.shared);
        let message = said(&rig);
        assert!(message.starts_with("The disk is full, so scanning is paused. Free some space"), "{message}");
        assert!({ let s = rig.shared.lock(); !s.joining.on && s.joining.unwritten.is_some() } && frames::whole(&dir).is_err() && all() == before);
        // Said once, and once more to whoever scans on all the same.
        assert!(!rig.joiner.lags(false, rig.joiner.start) && rig.joiner.lags(true, rig.joiner.start));
        rig.shared.lock().joining.on = true;
        rig.joiner.make_good(&rig.shared);
        assert!(!rig.shared.lock().joining.on && said(&rig) == message);
        // With room again nothing is missing, and the scan goes on in the same folder.
        fill(false);
        rig.joiner.recorder.as_ref().unwrap().settle();
        rig.joiner.make_good(&rig.shared);
        assert!(said(&rig).starts_with("Everything is saved") && rig.shared.lock().joining.unwritten.is_none() && all() == before + 3);
        rig.shared.lock().joining.on = true;
        rig.scan(13..15);
        rig.joiner.recorder.as_ref().unwrap().settle();
        assert!(rig.folder() == dir && all() == before + 5 && frames::whole(&dir).is_ok());
        // The same for a cut or a setting.
        fill(true);
        rig.joiner.follow(Finish { no_table: true, ..Finish::default() });
        rig.joiner.make_good(&rig.shared);
        assert!(said(&rig).contains("your last change") && !bare() && frames::whole(&dir).is_err());
        fill(false);
        rig.joiner.behind = Some(Instant::now());
        assert!(rig.joiner.lags(false, rig.joiner.start));
        rig.joiner.make_good(&rig.shared);
        assert!(said(&rig).starts_with("Everything is saved") && bare() && frames::whole(&dir).is_ok());
        // Leaving the scan tries once more, and says so when that does not help.
        fill(true);
        rig.joiner.follow(Finish::default());
        fill(false);
        rig.joiner.close();
        assert!(rig.joiner.lost[0].is_none() && !bare());
        assert_eq!(rig.work(Task::Open(dir.clone())), None);
        fill(true);
        rig.joiner.follow(Finish { no_table: true, ..Finish::default() });
        rig.joiner.make_good(&rig.shared);
        // No job takes what is on the disk for all of it.
        assert!(rig.work(Task::Refine(1.0)).is_some_and(|m| m.contains("not whole")));
        // While somebody scans on with another one, it does not keep the loop busy.
        assert!(rig.joiner.lags(true, rig.joiner.start) && !rig.joiner.lags(true, rig.joiner.start + 1));
        rig.shared.lock().message = rig.joiner.unwritten.clone().map(Said::bad);
        rig.joiner.close();
        rig.joiner.farewell(&rig.shared);
        let message = said(&rig);
        assert!(message.contains("last cuts") && !message.contains("The disk is full.") && frames::whole(&dir).is_err(), "{message}");
        fill(false);
        // Opened again, it tells that this is not all there was, and then is as good as any.
        assert!(rig.work(Task::Open(dir.clone())).is_some_and(|m| m.contains("what was kept")));
        assert!(rig.joiner.scan.as_ref().unwrap().frames > 0 && !bare() && frames::whole(&dir).is_ok());
    }

    #[test]
    fn a_mesh_the_disk_refuses_is_saved_by_itself_later() {
        let Some(mut rig) = Rig::new("refused-mesh") else { return };
        rig.scan(0..10);
        let dir = rig.folder();
        rig.shared.lock().joining.on = false;
        // A folder where the new file should be.
        std::fs::create_dir(dir.join("mesh.bin.new")).unwrap();
        assert!(rig.work(Task::Mesh(Make::default())).is_some_and(|m| m.starts_with(crate::commands::MESH_UNSAVED)));
        assert!(mesh_waits(&rig.shared.lock()) && !dir.join("mesh.bin").exists());
        rig.joiner.keep_mesh(&rig.shared);
        assert!(mesh_waits(&rig.shared.lock()) && Instant::now() < rig.joiner.mesh_due, "not again at once");
        std::fs::remove_dir(dir.join("mesh.bin.new")).unwrap();
        rig.joiner.keep_mesh(&rig.shared);
        let said = rig.shared.lock().message.take();
        assert!(!mesh_waits(&rig.shared.lock()) && dir.join("mesh.bin").is_file());
        assert_eq!(said, Some(Said::good("The mesh is saved with the scan now")));
    }

    #[test]
    fn a_scan_that_cannot_be_begun_on_the_disk_pauses() {
        let Some(mut rig) = Rig::new("unbegun") else { return };
        // A file is where its folder should be.
        std::fs::remove_dir_all(&rig.joiner.scans).ok();
        std::fs::write(&rig.joiner.scans, "").unwrap();
        rig.scan(0..1);
        { let s = rig.shared.lock(); assert!(!s.joining.on && s.joining.frames == 0 && s.message.as_ref().is_some_and(|m| m.contains("cannot be saved"))) };
        std::fs::remove_file(&rig.joiner.scans).unwrap();
        rig.joiner.joined_last = false;
        rig.shared.lock().joining.on = true;
        rig.scan(0..5);
        let dir = rig.folder();
        rig.joiner.recorder.as_ref().unwrap().settle();
        assert!(Recording::open(&dir).unwrap().len() == 5 && Notes::load(&dir).unwrap().spacing.is_some() && frames::whole(&dir).is_ok());
    }

    #[test]
    fn what_was_chosen_during_a_long_job_is_kept() {
        let Some(mut rig) = Rig::new("chosen") else { return };
        rig.scan(0..10);
        let dir = rig.folder();
        let kept = || { let notes = Notes::load(&dir).unwrap(); (Finish::from_json(&notes.finish).no_table, notes.markers.unwrap()) };
        rig.shared.update(|s| (s.joining.saved, s.joining.finish.no_table) = (rig.joiner.saved(), true));
        assert!(!kept().0);
        // As when the program ends.
        rig.joiner.catch_up(&rig.shared);
        assert!(kept().0);
        // New scan, and then another one.
        rig.shared.update(|s| {
            (s.joining.finish.no_table, s.joining.markers) = (false, Ticked::default());
            s.begin();
            s.joining.finish.no_table = true;
            s.begin();
        });
        rig.joiner.catch_up(&rig.shared);
        assert_eq!(kept(), (false, Ticked::default()));
        // Nothing of the next scan goes to the one before.
        rig.shared.update(|s| s.joining.finish.no_table = true);
        rig.joiner.catch_up(&rig.shared);
        assert!(!kept().0 && rig.shared.lock().joining.left.is_none());
    }

    #[test]
    fn ending_the_program_while_a_model_is_built_keeps_the_cuts() {
        let Some(mut rig) = Rig::new("quit") else { return };
        rig.scan(0..10);
        let dir = rig.folder();
        let mut view = [0.0; 16];
        (view[0], view[5], view[10], view[15]) = (0.01, 0.01, 0.01, 1.0);
        let cut = crate::finish::Cut::new(&view, &[-0.5, -0.5, 0.5, -0.5, 0.5, 0.5]).unwrap();
        rig.shared.lock().joining.finish.cuts.push(cut);
        rig.joiner.catch_up(&rig.shared);
        rig.shared.lock().quit = true;
        rig.work(Task::Back(3));
        rig.joiner.catch_up(&rig.shared);
        let notes = Notes::load(&dir).unwrap();
        assert_eq!((Finish::from_json(&notes.finish).cuts.len(), notes.dropped.len()), (1, 0));
    }

    #[test]
    fn ending_the_program_while_the_old_model_comes_back_keeps_the_cuts() {
        let Some(mut rig) = Rig::new("quit-back") else { return };
        rig.scan(0..90);
        let (dir, all) = (rig.folder(), rig.joiner.scan.as_ref().unwrap().frames);
        let mut view = [0.0; 16];
        (view[0], view[5], view[10], view[15]) = (0.01, 0.01, 0.01, 1.0);
        let cut = crate::finish::Cut::new(&view, &[-0.5, -0.5, 0.5, -0.5, 0.5, 0.5]).unwrap();
        // A refining that is cancelled at once never gets to building; the way back does.
        rig.cancel(true);
        let (joiner, shared) = (&mut rig.joiner, &rig.shared);
        let start = shared.lock().joining.start;
        let ended = std::thread::scope(|scope| {
            let someone = scope.spawn(move || {
                let until = Instant::now() + Duration::from_secs(60);
                while Instant::now() < until {
                    let mut s = shared.lock();
                    if s.joining.job.as_ref().is_some_and(|j| j.what == "Building the model") {
                        s.joining.finish.cuts.push(cut);
                        s.quit = true;
                        return true;
                    }
                    drop(s);
                    std::thread::sleep(Duration::from_millis(1));
                }
                false
            });
            joiner.work(shared, start, Task::Refine(1.0));
            someone.join().unwrap()
        });
        assert!(ended);
        let built = rig.joiner.scan.as_ref().unwrap().frames;
        println!("{built} of {all} frames were built when it ended");
        assert!(built < all);
        rig.joiner.catch_up(&rig.shared);
        let notes = Notes::load(&dir).unwrap();
        assert_eq!((Finish::from_json(&notes.finish).cuts.len(), notes.spacing), (1, Some(1.0)));
    }

    #[test]
    fn cancelled_refining_after_another_range_changes_nothing() {
        let Some(mut rig) = Rig::new("range") else { return };
        rig.scan(0..20);
        let dir = rig.folder();
        rig.range(310.0, 1000.0);
        rig.scan(20..25);
        assert_eq!(Notes::load(&dir).unwrap().range, Some([310.0, 1000.0]));
        rig.cancel(true);
        rig.work(Task::Refine(1.0));
        rig.cancel(false);
        rig.range(0.0, 1000.0);
        assert!(rig.scan(25..45) > 15);
        let (frames, off) = rig.reopened(&dir, 0.0);
        assert!(frames > 40 && off < 0.001, "{frames} frames, {off} off");
    }

    #[test]
    fn cancelled_refining_after_getting_coarser_changes_nothing() {
        let Some(mut rig) = Rig::new("coarser") else { return };
        rig.scan(0..20);
        let dir = rig.folder();
        crate::scan::tests::coarsen(rig.joiner.scan.as_mut().unwrap());
        assert!(rig.scan(20..25) > 3);
        let notes = Notes::load(&dir).unwrap();
        assert_eq!((notes.spacing, notes.wanted, notes.further, rig.shared.lock().joining.spacing), (Some(2.0), Some(1.0), true, 2.0));
        rig.cancel(true);
        rig.work(Task::Refine(2.0));
        rig.cancel(false);
        assert!(rig.scan(25..45) > 15);
        let (frames, off) = rig.reopened(&dir, 0.0);
        assert!(frames > 40 && off < 0.001, "{frames} frames, {off} off");
        // With room again the detail that was wanted is back, and stays.
        let notes = Notes::load(&dir).unwrap();
        assert_eq!((notes.spacing, notes.wanted), (Some(1.0), None));
        let s = rig.shared.lock();
        assert_eq!((s.joining.spacing, s.joining.next_spacing), (1.0, 1.0));
    }

    #[test]
    fn a_scan_too_big_for_the_card_is_not_tried_finer_each_time() {
        let Some(mut rig) = Rig::new("big") else { return };
        rig.scan(0..20);
        let dir = rig.folder();
        crate::scan::tests::too_big(rig.joiner.scan.as_mut().unwrap());
        assert!(rig.scan(20..25) > 3);
        let notes = Notes::load(&dir).unwrap();
        assert_eq!((notes.spacing, notes.wanted, notes.further), (Some(2.0), None, false));
    }

    #[test]
    fn a_scan_that_starts_over_coarser_remembers_what_was_wanted() {
        let Some(mut rig) = Rig::new("over") else { return };
        rig.scan(0..5);
        crate::scan::tests::coarsen(rig.joiner.scan.as_mut().unwrap());
        rig.shared.lock().joining.next_spacing = 0.5;
        rig.scan(90..130);
        let notes = Notes::load(&rig.folder()).unwrap();
        assert!(rig.joiner.scan.as_ref().unwrap().run > 0);
        assert_eq!((notes.spacing, notes.wanted), (Some(2.0), Some(1.0)));
    }

    #[test]
    fn a_scan_that_got_coarser_opens_well_after_saving_it_for_exstar() {
        let Some(mut rig) = Rig::new("coarser-exstar") else { return };
        rig.scan(0..20);
        let dir = rig.folder();
        crate::scan::tests::coarsen(rig.joiner.scan.as_mut().unwrap());
        assert!(rig.scan(20..25) > 3);
        rig.shared.lock().desk.store = Some(calibrate::Store::open(&rig.joiner.scans, "T1", exstar::tests::scanner()).0);
        let folder = rig.joiner.scans.join("Mine");
        assert!(rig.work(Task::Export(folder, false)).is_some_and(|m| m.starts_with("Saved for EXStar")));
        assert!(rig.scan(25..45) > 15);
        let (frames, off) = rig.reopened(&dir, 0.0);
        assert!(frames > 40 && off < 0.001, "{frames} frames, {off} off");
    }

    #[test]
    fn a_scan_that_cannot_be_rebuilt_is_left_alone() {
        let Some(mut rig) = Rig::new("failed") else { return };
        rig.scan(0..20);
        let dir = rig.folder();
        rig.work(Task::Refine(1.0));
        rig.range(900.0, 1000.0);
        assert_eq!(rig.scan(20..21), 0);
        assert!(rig.work(Task::Back(5)).is_some_and(|m| m.contains("closed")));
        assert!(rig.shared.lock().joining.saved.is_none());
        rig.range(0.0, 1000.0);
        assert_eq!(rig.scan(90..100), 10);
        assert_ne!(rig.folder(), dir);
        let (frames, off) = {
            // Opens with the range it was last scanned with, where there is nothing to see.
            let mut notes = Notes::load(&dir).unwrap();
            assert_eq!(notes.poses.len(), 20);
            notes.range = None;
            notes.save(&dir).unwrap();
            rig.reopened(&dir, 0.0)
        };
        assert!(frames == 20 && off < 0.001, "{frames} frames, {off} off");
    }

    #[test]
    fn scans_of_a_project_are_put_in_place() {
        let Some(mut rig) = Rig::new("place") else { return };
        let scans = rig.joiner.scans.clone();
        std::fs::remove_dir_all(&scans).ok();
        rig.shared.lock().joining.on = false;
        let before = |d: &Path| std::fs::read(d.join(frames::NOTES)).unwrap();
        let p = project::create(&scans, "P").unwrap();
        let [a, b] = both::tests::two(&p, "thing");
        let was = [before(&a), before(&b)];
        let said = rig.work(Task::Put(vec![a.clone()], b.clone(), None)).unwrap();
        assert!(said.contains("first") && said.contains("by the surfaces"), "{said}");
        let lies = |p: &Path| { let all = project::places(p); ["first", "second"].map(|n| all.iter().find(|l| l.0 == n).unwrap().1.clone()) };
        let [one, two] = lies(&p);
        assert!(one.how == "first" && two.how == "shape" && two.to.as_deref() == Some("first"));
        assert!(both::tests::off(&one.pose.inverse().after(&two.pose), 30.0, 46.0) < 0.5);
        assert!([before(&a), before(&b)] == was && frames::list(&p).len() == 2, "nothing in the scans changes");
        let known = project::between(&a, &b).unwrap();
        assert!(known.distance(&one.pose.inverse().after(&two.pose)).0 < 1e-6 && project::between(&a, &scans.join("second")).is_none());
        // The other way round it lies in the same place, as what is there stays there.
        project::lay(&p, "first", None).unwrap();
        rig.work(Task::Put(vec![b], a, None)).unwrap();
        let [again, still] = lies(&p);
        assert!(still.how == "shape" && both::tests::off(&again.pose.inverse().after(&still.pose), 30.0, 46.0) < 0.5 && again.to.as_deref() == Some("second"));

        // Where it is not sure someone is asked, and nothing is written before the answer.
        let q = project::create(&scans, "Q").unwrap();
        let [a, b] = both::tests::two(&q, "brick");
        rig.work(Task::Put(vec![a.clone()], b.clone(), None));
        let (way, levels) = { let s = rig.shared.lock(); let asked = s.joining.adding.as_ref().unwrap(); assert!(asked.putting && asked.ways.len() > 1); (asked.ways[0].0, asked.levels) };
        assert!(project::places(&q).is_empty());
        let said = rig.work(Task::Put(vec![a], b, Some((both::Place::At(way), levels)))).unwrap();
        assert!(said.contains("as you showed") && rig.shared.lock().joining.adding.is_none() && lies(&q)[1].how == "chosen", "{said}");
        std::fs::remove_dir_all(&scans).unwrap();
    }

    /// Each scan was laid on the one before, a little off the same way.
    #[test]
    fn all_scans_of_a_project_settle_together() {
        let Some(mut rig) = Rig::new("settle") else { return };
        let scans = rig.joiner.scans.clone();
        std::fs::remove_dir_all(&scans).ok();
        rig.shared.lock().joining.on = false;
        let p = project::create(&scans, "P").unwrap();
        let blocks = |q: crate::calibration::Vec3| (0..8).map(|i| {
            let (i, k) = (f64::from(i), f64::from(i * 7 % 5));
            both::tests::block(q, [-90.0 + 70.0 * i, -8.0 - 4.0 * k, 12.0 * k - 30.0], [10.0 + 3.0 * k, 8.0 + 4.0 * k, 24.0 - 3.0 * k])
        }).fold(f64::INFINITY, f64::min);
        let (dirs, spaces) = both::tests::row(&p, blocks, 3, 130.0);
        let was: Vec<_> = dirs.iter().map(|d| std::fs::read(d.join(frames::NOTES)).unwrap()).collect();
        let folders: Vec<String> = dirs.iter().map(|d| d.file_name().unwrap().to_string_lossy().into_owned()).collect();
        for (k, (folder, space)) in folders.iter().zip(&spaces).enumerate() {
            let off = Pose { r: Pose::default().r, t: [0.5 * k as f64, -0.4 * k as f64, 0.6 * k as f64] };
            let how = if k == 0 { "first" } else { "shape" };
            project::lay(&p, folder, Some(&project::Lies { pose: off.after(&space.inverse()), how: how.into(), to: None, overlap: 0.5, apart: 0.5, say: None })).unwrap();
        }
        let poses = || { let all = project::places(&p); folders.iter().map(|f| all.iter().find(|l| l.0 == *f).unwrap().1.clone()).collect::<Vec<_>>() };
        let before = poses();
        let first = before[0].pose;
        let said = rig.work(Task::Settle(p.clone())).unwrap();
        let now = poses();
        // Where the far end comes out, against where it is in the first one's space.
        let end = [2.0 * 130.0 + 60.0, -20.0, 20.0];
        let (is, should) = (now[2].pose.after(&spaces[2]).apply(end), now[0].pose.after(&spaces[0]).apply(end));
        let off = (0..3).map(|k| (is[k] - should[k]).powi(2)).sum::<f64>().sqrt();
        assert!(off < 0.25 && said.starts_with("All 3 scans fit together well") && rig.mark() == Some(Mark::Good), "{off:.2} mm: {said}");
        assert!(now[0].pose.distance(&first).0 < 1e-9 && now[0].say.is_none() && now[2].say.as_ref().is_some_and(|s| s.starts_with("Fitted together with")));
        assert!(dirs.iter().zip(&was).all(|(d, w)| std::fs::read(d.join(frames::NOTES)).unwrap() == *w), "nothing in the scans changes");
        // All of them become one scan, which is none of the parts.
        rig.shared.lock().joining.project = Some("P".into());
        let said = rig.work(Task::Whole(p.clone())).unwrap();
        let whole = project::scans_in(&p).into_iter().map(|e| e.folder).find(|f| !folders.contains(f)).unwrap();
        assert!(said.starts_with("Made one scan of 3") && said.contains("Report Card") && !said.contains("left out") && rig.folder() == p.join(&whole) && rig.mark() == Some(Mark::Good), "{said}");
        assert!(rig.shared.lock().joining.frames == 36 && project::joined(&p) == [whole.clone()] && project::places(&p).len() == 3);
        assert_eq!(project::title(&p.join(&whole)).as_deref(), Some("All 3 scans together"));
        // Each of its frames is where the part lies, and as far from the next as in the project.
        let all = frames::Recording::open(&p.join(&whole)).unwrap().poses(&Notes::load(&p.join(&whole)).unwrap());
        let own = |k: usize, i: usize| now[k].pose.after(&frames::Recording::open(&dirs[k]).unwrap().poses(&Notes::load(&dirs[k]).unwrap())[i].unwrap());
        let (a, b) = (all[3].unwrap().inverse().after(&all[2 * 12 + 5].unwrap()), own(0, 3).inverse().after(&own(2, 5)));
        assert!({ let (mm, degrees) = a.distance(&b); mm < 1e-3 && degrees < 1e-3 }, "{:?}", a.distance(&b));
        assert!(dirs.iter().zip(&was).all(|(d, w)| std::fs::read(d.join(frames::NOTES)).unwrap() == *w), "nothing in the scans changes");
        // And all of it can be taken back.
        assert_eq!(project::undo(&p).unwrap().as_deref(), Some("Fit All Together"));
        assert!(poses().iter().zip(&before).all(|(a, b)| a.pose.distance(&b.pose).0 < 1e-9 && a.apart == b.apart));
        rig.joiner.close();
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn a_cancelled_opening_leaves_nothing_behind() {
        let Some(mut rig) = Rig::new("open") else { return };
        rig.scan(0..20);
        let first = rig.folder();
        rig.shared.lock().joining.start = 1;
        rig.scan(40..60);
        rig.work(Task::Refine(1.0));
        rig.shared.lock().joining.start = 2;
        rig.cancel(true);
        rig.work(Task::Open(first.clone()));
        rig.cancel(false);
        assert_eq!(rig.shared.lock().joining.frames, 0);
        assert_eq!(rig.scan(10..25), 15);
        let new = rig.folder();
        rig.joiner.follow(Finish { no_table: true, ..Finish::default() });
        assert!(new != first && Notes::load(&new).unwrap().poses.is_empty());
        rig.joiner.follow(Finish::default());
        let (frames, off) = rig.reopened(&new, 10.0);
        assert!(frames == 15 && off < 0.001, "{frames} frames, {off} off");
    }

    #[test]
    fn opening_writes_only_what_is_new() {
        let Some(mut rig) = Rig::new("untouched") else { return };
        rig.scan(0..30);
        let (dir, other) = (rig.folder(), rig.joiner.scans.join("other"));
        assert_eq!(rig.work(Task::Refine(1.0)), None);
        let file = |dir: &std::path::Path| { let f = dir.join("scan.json"); (std::fs::read(&f).unwrap(), f.metadata().unwrap().modified().unwrap()) };
        // Something only a newer version knows.
        let mut v: serde_json::Value = serde_json::from_slice(&file(&dir).0).unwrap();
        v["glue"] = serde_json::json!([1]);
        std::fs::write(dir.join("scan.json"), v.to_string()).unwrap();
        let before = file(&dir);
        for _ in 0..2 {
            assert_eq!(rig.work(Task::Open(dir.clone())), None);
            (rig.joiner.grown, rig.joiner.due) = (true, Instant::now());
            rig.joiner.send(&rig.shared).unwrap();
            rig.joiner.close();
            assert!(file(&dir) == before);
        }
        // As it came from the scanner, its places are written down once.
        std::fs::create_dir(&other).unwrap();
        std::fs::copy(dir.join("frames.bin"), other.join("frames.bin")).unwrap();
        assert_eq!(rig.work(Task::Open(other.clone())), None);
        let before = file(&other);
        assert_eq!(rig.work(Task::Open(other.clone())), None);
        assert!(file(&other) == before);
        rig.joiner.close();
        std::fs::remove_dir_all(&rig.joiner.scans).unwrap();
    }

    #[test]
    fn another_scan_is_added_with_some_help() {
        let Some(mut rig) = Rig::new("add") else { return };
        let scans = rig.joiner.scans.clone();
        let put = |from: [PathBuf; 2], names: [&str; 2]| for (dir, name) in from.iter().zip(names) { std::fs::rename(dir, scans.join(name)).unwrap() };
        put(both::tests::two(&scans.join("same"), "brick"), ["brick", "brick over"]);
        put(both::tests::two(&scans.join("sides"), "thing"), ["thing", "thing over"]);
        let Rig { joiner, shared, .. } = &mut rig;
        let shared = &*shared;
        let send = |path: &str, query: &str, body: Value| crate::server::page(shared, &scans, path, query, body.to_string().as_bytes());
        let adding = || crate::server::state_json(&shared.lock())["scan"]["adding"].clone();
        // Does what is waiting, as the thread would.
        let mut some = |most: usize| {
            for _ in 0..most {
                let (start, task) = { let mut s = shared.lock(); (s.joining.start, s.joining.tasks.pop_front()) };
                let Some(task) = task else { break };
                joiner.work(shared, start, task);
            }
            shared.lock().message.take()
        };
        assert!(send("/add", "brick", json!({})).unwrap_err().contains("Open a saved scan"));
        send("/open", "brick", json!({})).unwrap();
        some(9);
        assert!(send("/add", "brick", json!({})).unwrap_err().contains("different"));
        assert!(send("/add/way", "0", json!({})).is_err() && send("/add/look", "0", json!({})).is_err() && adding().is_null());

        send("/add", "brick%20over", json!({})).unwrap();
        assert_eq!(some(9), None);
        let told = adding();
        println!("{told}");
        assert!(told["step"] == "way" && told["other"] == "brick over" && told["look"] == 0 && told["ways"].as_array().unwrap().len() > 1);
        let first = shared.lock().joining.drawn(true).unwrap().clone();
        send("/add/look", "1", json!({})).unwrap();
        let second = shared.lock().joining.drawn(true).unwrap().clone();
        assert!(first.version != second.version && first.epoch != second.epoch && second.corners > 5000 && !shared.lock().joining.stands(second.version));
        // Advice is about the one scan, and the picture shows two.
        let advised = |asked: bool, longest_s: usize| {
            // Nobody builds the scan's own model here.
            let mut model = crate::picture::tests::plate();
            model.frames = 1;
            shared.update(|s| (s.joining.model, s.joining.cover, s.joining.thin, s.joining.checking) = (Some(Arc::new(model)), Some(Arc::default()), None, asked));
            std::thread::scope(|t| {
                let _end = AtEnd(|| shared.update(|s| s.quit = true));
                t.spawn(|| crate::thin::work_loop(shared));
                (0..longest_s * 10).any(|_| {
                    std::thread::sleep(Duration::from_millis(100));
                    shared.lock().joining.thin.is_some()
                })
            })
        };
        assert!(!advised(true, 3) && !shared.lock().joining.checking);
        shared.lock().quit = false;
        let why = crate::commands::run(&crate::commands::Env { shared, scans: &scans, off: &crate::commands::never }, "scan.advice", &json!({}), true).unwrap_err().why;
        assert!(why.contains("being fitted"), "{why}");
        let asking = shared.lock().joining.adding.take();
        // Nor does anyone look before being asked.
        assert!(!advised(false, 3));
        shared.lock().quit = false;
        // The threads that look are shared with other tests, which can take them for minutes.
        assert!(advised(true, 600));
        shared.update(|s| (s.quit, s.joining.adding, s.joining.model) = (false, asking, None));
        // The brick is 40 mm high, whichever way both lie together.
        for m in [&first, &second] {
            let [low, high] = m.bounds.unwrap();
            println!("{low:?} {high:?} {}", m.corners);
            assert!(low[2] > -1.0 && high[2] < 42.0 && high[2] > 38.0);
        }
        send("/add/look", "other", json!({})).unwrap();
        assert!(adding()["step"] == "points" && adding()["look"] == "other" && send("/add/look", "9", json!({})).is_err());
        let wrong = json!({ "points": [[0, 0, 0, 0, 0, 0], [50, 0, 0, 0, 20, 0], [0, 50, 0, 30, 30, 0]] });
        send("/add/points", "", wrong).unwrap();
        assert!(some(9).is_none() && adding()["why"].as_str().unwrap().contains("do not match") && adding()["look"] == "other");
        // What is not seen now cannot be changed.
        for (path, query) in [("/uncut", ""), ("/table", "remove"), ("/refine", "")] {
            let why = send(path, query, json!({})).unwrap_err();
            assert!(why.contains("being fitted"), "{path}: {why}");
        }
        // Nothing is said about places that do not match once it has been left.
        let wrong = json!({ "points": [[0, 0, 0, 0, 0, 0], [50, 0, 0, 0, 20, 0], [0, 50, 0, 30, 30, 0]] });
        send("/add/points", "", wrong).unwrap();
        send("/add/stop", "", json!({})).unwrap();
        assert!(some(9).is_none() && adding().is_null());
        // An agent can leave it, too.
        send("/add", "brick%20over", json!({})).unwrap();
        some(9);
        assert!(adding().is_object());
        send("/cancel", "", json!({})).unwrap();
        assert!(adding().is_null() && !shared.lock().joining.cancel);
        send("/add", "brick%20over", json!({})).unwrap();
        some(9);
        // It can be left, with the scan as it was. What was drawn on the picture does not count.
        send("/add/stop", "", json!({})).unwrap();
        assert!(!shared.lock().joining.stands(first.version) && !shared.lock().joining.stands(second.version));
        assert!(adding().is_null() && shared.lock().joining.frames == 24 && shared.lock().joining.saved.as_ref().unwrap().0 == "brick");

        // Stopping stops the work, too, before it begins or at its very end.
        let count = || frames::list(&scans).len();
        let here = count();
        // What was chosen just before is kept with the scan, and nothing more until it is done.
        shared.lock().joining.finish.no_table ^= true;
        let chosen = shared.lock().joining.finish.json();
        send("/add", "brick%20over", json!({})).unwrap();
        assert!(send("/uncut", "", json!({})).unwrap_err().contains("being fitted"));
        send("/add/stop", "", json!({})).unwrap();
        assert!(some(9).is_none() && adding().is_null() && Notes::load(&scans.join("brick")).unwrap().finish == chosen && shared.lock().joining.frames == 24);
        send("/add", "brick%20over", json!({})).unwrap();
        some(9);
        send("/add/way", "1", json!({})).unwrap();
        send("/add/stop", "", json!({})).unwrap();
        assert!(some(9).is_none() && adding().is_null() && shared.lock().joining.frames == 24 && count() == here);

        send("/add", "brick%20over", json!({})).unwrap();
        some(9);
        // The place holds when the scan has been put another way up meanwhile.
        let dir = scans.join("brick");
        let as_it_was = Notes::load(&dir).unwrap();
        let mut notes = as_it_was.clone();
        let turn = Pose { r: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], t: [30.0, 5.0, 0.0] };
        notes.level = notes.level.map(|(level, table)| (turn.after(&level), table));
        assert!(notes.level.is_some());
        notes.save(&dir).unwrap();
        send("/add/way", "1", json!({})).unwrap();
        // Stopped while the new scan is being opened: back to the one from before.
        assert_eq!(some(1), None);
        assert!(shared.lock().joining.opening && count() == here + 1, "{:?}", shared.lock().message);
        send("/add/stop", "", json!({})).unwrap();
        assert!(some(9).is_none() && count() == here && !shared.lock().joining.cancel && shared.lock().joining.saved.as_ref().unwrap().0 == "brick");

        send("/add", "brick%20over", json!({})).unwrap();
        some(9);
        send("/add/way", "1", json!({})).unwrap();
        assert!(some(9).unwrap().starts_with("Made one scan") && adding().is_null() && shared.lock().joining.frames == 48);

        // When it is sure nobody is asked.
        send("/open", "thing", json!({})).unwrap();
        some(9);
        send("/add", "thing%20over", json!({})).unwrap();
        assert!(some(9).unwrap().starts_with("Made one scan") && shared.lock().joining.frames == 48);
    }

    #[test]
    fn two_scans_are_joined_or_the_one_before_comes_back() {
        let Some(mut rig) = Rig::new("join") else { return };
        rig.scan(0..20);
        let before = rig.folder();
        let scans = rig.joiner.scans.clone();
        let count = || frames::list(&scans).len();
        let [a, b] = both::tests::two(&scans.join("same"), "brick");
        rig.shared.lock().joining.start = 1;
        let why = rig.work(Task::Join(a, b, both::Place::Found)).unwrap();
        assert!(why.contains("more than one way") && rig.folder() == before && count() == 1, "{why}");

        let [a, b] = both::tests::two(&scans.join("sides"), "thing");
        rig.shared.lock().joining.start = 2;
        rig.cancel(true);
        assert_eq!(rig.work(Task::Join(a.clone(), b.clone(), both::Place::Found)), None);
        rig.cancel(false);
        assert!(rig.folder() == before && count() == 1);

        rig.shared.lock().joining.start = 3;
        let said = rig.work(Task::Join(a, b, both::Place::Found)).unwrap();
        println!("{said}");
        assert!(said.starts_with("Made one scan of both") && rig.folder() != before && count() == 2);
        assert_eq!(rig.shared.lock().joining.frames, 48);
    }

    #[test]
    fn a_scan_goes_on_after_saving_it_for_exstar_and_opening_that() {
        let Some(mut rig) = Rig::new("exstar") else { return };
        rig.scan(0..20);
        let folder = rig.joiner.scans.join("Mine");
        assert!(rig.work(Task::Export(folder.clone(), false)).is_some_and(|m| m.contains("Connect the scanner")));
        rig.shared.lock().desk.store = Some(calibrate::Store::open(&rig.joiner.scans, "T1", exstar::tests::scanner()).0);
        assert!(rig.work(Task::Export(folder.clone(), false)).is_some_and(|m| m.starts_with("Saved for EXStar")));
        assert!(rig.work(Task::Export(folder.clone(), false)).is_some_and(|m| m.contains("this name already")));
        assert_eq!(rig.scan(20..30), 9);
        let first = rig.folder();

        let file = exstar::locate(&folder).unwrap();
        rig.shared.lock().joining.start = 1;
        assert!(rig.work(Task::Show(file.clone())).is_some_and(|m| m.contains("not made a finished model")));
        assert_eq!(rig.work(Task::Import(file, false)), None);
        assert!(rig.folder() != first && rig.shared.lock().joining.frames == 20);
        assert_eq!(rig.scan(20..30), 9);
        let dir = rig.folder();
        let (frames, off) = rig.reopened(&dir, 0.0);
        assert!(frames == 29 && off < 0.001, "{frames} frames, {off} off");
    }

    #[test]
    fn a_project_goes_to_exstar_and_comes_back() {
        let Some(mut rig) = Rig::new("group") else { return };
        let scans = rig.joiner.scans.clone();
        rig.shared.lock().joining.on = false;
        rig.shared.lock().desk.store = Some(calibrate::Store::open(&scans, "T1", exstar::tests::scanner()).0);
        let p = project::create(&scans, "P").unwrap();
        let [a, b] = both::tests::two(&p, "thing");
        project::entitle(&a, "Left side").unwrap();
        rig.work(Task::Open(a.clone()));
        let out = scans.join("Theirs");
        let said = rig.work(Task::Export(out.clone(), true)).unwrap();
        assert!(said.contains("Put in Place first") && !out.exists(), "{said}");
        rig.work(Task::Put(vec![a.clone()], b.clone(), None));
        let lies = project::between(&a, &b).unwrap();
        let said = rig.work(Task::Export(out.clone(), true)).unwrap();
        assert!(said.starts_with("2 scans saved for EXStar"), "{said}");

        // Into a project of its own, as none is open.
        rig.shared.lock().joining.project = None;
        let said = rig.work(Task::Import(out.clone(), false)).unwrap();
        assert!(said.starts_with("2 scans were brought in. They lie together as in EXStar"), "{said}");
        let first = rig.folder();
        let q = first.parent().unwrap().to_path_buf();
        let all = project::scans_in(&q);
        assert!(q != p && q.parent() == Some(&*scans) && all.len() == 2 && rig.shared.lock().joining.frames > 0);
        // In EXStar a scan stands where its first frame was taken, so what is compared is the
        // way between the same frames.
        let frame = |d: &Path| Recording::open(d).unwrap().poses(&Notes::load(d).unwrap()).into_iter().flatten().next().unwrap();
        let way = |one: &Path, two: &Path, lies: Pose| frame(one).inverse().after(&lies).after(&frame(two));
        let (c, d) = (q.join(&all[0].folder), q.join(&all[1].folder));
        let (mm, degrees) = way(&a, &b, lies).distance(&way(&c, &d, project::between(&c, &d).unwrap()));
        assert!(mm < 0.1 && degrees < 0.05, "{mm} mm, {degrees} degrees");
        // Into the open one, where scans lie already; and as one scan.
        let said = rig.work(Task::Import(out.clone(), false)).unwrap();
        assert!(said.contains("Use Put in Place") && project::scans_in(&q).len() == 4 && project::places(&q).len() == 2, "{said}");
        rig.work(Task::Import(out, true));
        assert_eq!(project::scans_in(&q).len(), 5);
        rig.joiner.close();
        std::fs::remove_dir_all(&scans).unwrap();
    }

    /// `EXSTAR_PROJECT` is a project EXStar recorded. Opens it, takes its second half back and
    /// feeds that in as if the scanner were seeing it now.
    #[test]
    #[ignore = "needs a project of EXStar"]
    fn a_project_of_exstar_goes_on() {
        let file = exstar::locate(std::path::Path::new(&std::env::var("EXSTAR_PROJECT").unwrap())).unwrap();
        let mut rig = Rig::new("goes-on").expect("a graphics card");
        assert_eq!(rig.work(Task::Import(file, false)), None);
        let dir = rig.folder();
        let recording = Recording::open(&dir).unwrap();
        let theirs = Notes::load(&dir).unwrap().poses;
        let (all, joined) = (recording.len(), rig.shared.lock().joining.frames);
        let half = all / 2;
        println!("{all} frames, {joined} in the model at {:.2} mm; taking back {}", rig.joiner.scan.as_ref().unwrap().spacing(), all - half);
        let gone = theirs[half..].iter().flatten().count();
        assert_eq!(rig.work(Task::Back(gone)), None);
        println!("{} left", rig.shared.lock().joining.frames);
        let level = |rig: &Rig| rig.joiner.scan.as_ref().unwrap().level;
        let (mut shifts, mut turns, mut lost, mut why) = (Vec::new(), Vec::new(), 0, std::collections::BTreeMap::new());
        for i in half..all {
            let f = recording.read(i).unwrap();
            if let Some(color) = f.color.clone() {
                rig.shared.lock().pictures.push_back((1000 + i as u32, Arc::new(color)));
            }
            let found = rig.joiner.add(&rig.shared, Shot { id: 1000 + i as u32, ready: true, lens: f.lens, camera: f.camera.clone(), depth: &f.depth, left: (&[], f.camera.clone()), at: None }).unwrap();
            match (found, theirs[i]) {
                (Some(place), Some(true_place)) => {
                    let (shift, turn) = level(&rig).inverse().after(&place).distance(&true_place);
                    shifts.push(shift);
                    turns.push(turn);
                }
                (None, _) => {
                    lost += 1;
                    *why.entry(rig.shared.lock().joining.problem.clone()).or_insert(0) += 1;
                }
                _ => {}
            }
        }
        for v in [&mut shifts, &mut turns] {
            v.sort_by(f64::total_cmp);
        }
        let at = |v: &[f64], share: f64| v.get((v.len() as f64 * share) as usize).copied().unwrap_or(f64::NAN);
        println!("{} joined, {lost} not {why:?}; off by {:.3} mm typically, {:.3} mm for 9 in 10; turned {:.3} and {:.3}", shifts.len(), at(&shifts, 0.5), at(&shifts, 0.9), at(&turns, 0.5), at(&turns, 0.9));
        let (dir, before) = (rig.folder(), rig.shared.lock().joining.frames);
        assert_eq!(rig.work(Task::Open(dir)), None);
        println!("opened again: {} of {before} frames", rig.shared.lock().joining.frames);
    }
}
