//! The commands that work on the mesh that was made: choosing on it, taking away, and back.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::*;
use crate::dfm::{Foot, Limits, Want};
use crate::edit::{About, Chosen, How, Work};
use crate::fill::Follow;
use crate::mend::Go;
use crate::parts::{aside, next_version, Model};
use crate::problems::{Problem, What};
use crate::refine::STOPPED;
use crate::select::NEAR;

/// The editing of the mesh there is, as everybody can see it. The mesh in work itself is
/// behind a lock that can be held for a second, so nobody else waits for that.
#[derive(Clone, Default)]
pub struct Editing {
    work: Arc<Mutex<Option<Work>>>,
    /// Edits that wait or are being done.
    busy: Arc<AtomicUsize>,
    /// What is being done, once it takes a while, and the share that is done.
    long: Option<(&'static str, f64)>,
    /// How many edits have been asked for, and how many of those, from the first, are no longer
    /// wanted. So a stop never reaches an edit that is asked for after it.
    asked: u64,
    stopped: u64,
    about: About,
    pub chosen: Option<Arc<Chosen>>,
    /// What is wrong with the mesh, while somebody wants to know.
    found: Option<Arc<Found>>,
    /// What was found when the mesh was last checked for printing, with what was done to make it
    /// printable if that came just before, and the mesh that was.
    print: Option<(std::sync::Weak<crate::parts::Model>, Arc<Value>)>,
    /// The mesh coloured by how thick its walls are, while somebody looks at that, with what the
    /// colours mean, and the mesh that was.
    walls: Option<(std::sync::Weak<Model>, Arc<Model>, Value)>,
    /// The mesh could not be saved with the scan. What is there belongs to the one before, so
    /// its edits stay as they are and those of this mesh are not kept.
    unsaved: bool,
    /// The number of that mesh when it could be saved after all, with what was done to it until then.
    kept: Option<u64>,
    /// What one should know about the last edit, and a number that tells it from others.
    note: Option<(u64, String)>,
    /// Why the edits there are could not be read.
    pub trouble: Option<String>,
}

/// What is wrong with the mesh.
struct Found {
    /// Counts the changes.
    version: u64,
    list: Arc<Vec<Problem>>,
    /// Those of them that could not be repaired.
    failed: Vec<u64>,
}

impl Found {
    /// The same after the mesh was put somewhere else.
    fn moved(self: &Arc<Self>, from: &Pose, to: &Pose) -> Arc<Self> {
        if from == to {
            return self.clone();
        }
        Arc::new(Found { version: next_version(), list: Arc::new(crate::problems::moved(&self.list, from, to)), failed: self.failed.clone() })
    }

    fn count(&self) -> Value {
        let count = What::ALL.map(|w| self.list.iter().filter(|p| p.what == w).count());
        json!({ "version": self.version, "holes": count[0], "bad": count[1], "loose": count[2] })
    }
}

/// How it is said that the disk refused a mesh.
pub const MESH_UNSAVED: &str = "The disk does not take the mesh";

/// Whether the mesh of the open scan is nowhere but here, as the disk did not take it.
pub fn only_here(j: &Joining) -> bool {
    j.saved.is_some() && j.made.as_ref().is_some_and(|made| j.editing.lost(made))
}

/// Saves a mesh that could not be saved with its scan when it was made, as it is now. Here its edits
/// can still be undone after that; when the scan is opened again they cannot.
pub fn keep_mesh(shared: &Shared, scans: &Path) -> Result<(), String> {
    let _one = crate::make::saving();
    let (made, dir) = {
        let s = shared.lock();
        let j = &s.joining;
        if !only_here(j) {
            return Ok(());
        }
        (j.made.clone(), name_of(j).and_then(|n| frames::find(scans, n)))
    };
    let (Some(made), Some(dir)) = (made, dir) else { return Err("The folder of the scan cannot be found".into()) };
    aside(|| made.save(&dir))?;
    // They were of the mesh there was.
    crate::history::History::remove(&dir);
    shared.update(|s| {
        s.joining.editing.kept = Some(made.model.version);
        if s.message.as_ref().is_some_and(|m| m.starts_with(MESH_UNSAVED)) {
            s.message = Some(crate::said::Said::good("The mesh is saved with the scan now"));
        }
    });
    Ok(())
}

impl Editing {
    /// Goes on with what was done to this mesh before, if anything was. Also returns the mesh
    /// as it is after that.
    pub fn load(made: crate::make::Made, dir: &Path) -> (crate::make::Made, Self) {
        if !crate::history::History::there(dir) {
            return (made, Editing::default());
        }
        match aside(|| Work::new(&made, Some(dir))) {
            Ok(work) => {
                let made = if work.holds() > 0 { made.with(work.model().clone()) } else { made };
                let editing = Editing { about: work.about(), chosen: Some(work.shown().clone()), work: Arc::new(Mutex::new(Some(work))), ..Editing::default() };
                (made, editing)
            }
            Err(e) => (made, Editing { trouble: Some(e), ..Editing::default() }),
        }
    }

    /// For a scan whose mesh could not be opened. Edits of one that cannot be read just now must not
    /// go without a word when another is made; those of a damaged one are of no use any more.
    pub fn without(why: &std::io::Error, dir: &Path) -> Self {
        let lost = why.kind() != std::io::ErrorKind::InvalidData && crate::history::History::there(dir);
        Editing { trouble: lost.then(|| format!("The mesh of this scan was edited and could not be read: {why}")), ..Editing::default() }
    }

    /// For a mesh that was just made.
    pub fn of_new(saved: bool) -> Self {
        Editing { unsaved: !saved, ..Editing::default() }
    }

    /// For when the mesh goes. An edit that is still being done counts until it has noticed.
    pub fn next(&self) -> Self {
        Editing { busy: self.busy.clone(), ..Editing::default() }
    }

    /// Whether the mesh is here only, as it could not be saved with the scan.
    pub fn lost(&self, made: &crate::make::Made) -> bool {
        self.unsaved && self.kept != Some(made.model.version)
    }

    /// Whether an edit waits or is being done.
    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst) > 0
    }

    /// Stops the edits that wait or are being done. False when there are none.
    pub fn stop(&mut self) -> bool {
        self.stopped = self.asked;
        self.busy()
    }

    /// The mesh was put from one place to another.
    pub fn moved(&mut self, from: &Pose, to: &Pose) {
        self.found = self.found.as_ref().map(|f| f.moved(from, to));
    }

    fn same(&self, other: &Editing) -> bool {
        Arc::ptr_eq(&self.work, &other.work)
    }

    pub fn json(&self) -> Value {
        let mut v = self.about.json();
        v["busy"] = json!(self.busy());
        v["long"] = self.long.map_or(Value::Null, |(what, share)| json!({ "what": what, "share": share }));
        v["problems"] = self.found.as_ref().map_or(Value::Null, |f| f.count());
        v["note"] = self.note.as_ref().map_or(Value::Null, |(version, text)| json!({ "version": version, "text": text }));
        v
    }

    /// All that is wrong with the mesh, for the marks on it.
    pub fn problems(&self) -> Value {
        let Some(found) = &self.found else { return Value::Null };
        let mut v = found.count();
        let failed: HashSet<u64> = found.failed.iter().copied().collect();
        v["list"] = found.list.iter().map(|p| {
            let mut one = p.json();
            one["failed"] = json!(failed.contains(&p.id));
            one
        }).collect();
        v
    }

    /// How much larger the mesh was made than what was scanned.
    pub fn scaled(&self) -> Option<crate::edit::Scaled> {
        self.about.scaled
    }

    /// What the last check for printing found, as long as the mesh is still that one.
    pub fn print(&self, made: Option<&Arc<crate::make::Made>>) -> Value {
        let same = |p: &&(std::sync::Weak<crate::parts::Model>, Arc<Value>)| made.is_some_and(|m| std::ptr::eq(p.0.as_ptr(), Arc::as_ptr(&m.model)));
        self.print.as_ref().filter(same).map_or(Value::Null, |p| (*p.1).clone())
    }

    /// The mesh with the colours of its walls, as long as it is still that one, and what those mean.
    pub fn walls(&self, made: Option<&Arc<crate::make::Made>>) -> Option<(&Arc<Model>, &Value)> {
        let same = |w: &&(std::sync::Weak<Model>, Arc<Model>, Value)| made.is_some_and(|m| std::ptr::eq(w.0.as_ptr(), Arc::as_ptr(&m.model)));
        self.walls.as_ref().filter(same).map(|w| (&w.1, &w.2))
    }

    /// How many edits would be lost with this mesh.
    pub fn done(&self) -> usize {
        self.about.done
    }
}

/// The edits of one mesh, to know them again without keeping the mesh.
#[derive(Clone)]
pub struct Edits(std::sync::Weak<Mutex<Option<Work>>>);

impl Edits {
    /// The mesh they belong to is gone.
    pub fn gone(&self) -> bool {
        self.0.strong_count() == 0
    }
}

impl PartialEq for Edits {
    fn eq(&self, other: &Edits) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Editing {
    pub fn edits(&self) -> Edits {
        Edits(Arc::downgrade(&self.work))
    }
}

/// Counts as busy for as long as it lives.
struct Busy<'a> {
    shared: &'a Shared,
    editing: &'a Editing,
    /// Which of the edits that were asked for it is.
    number: u64,
}

impl<'a> Busy<'a> {
    fn new(shared: &'a Shared, editing: &'a Editing) -> Self {
        let mut number = 0;
        shared.update(|s| {
            editing.busy.fetch_add(1, Ordering::SeqCst);
            let now = &mut s.joining.editing;
            if now.same(editing) {
                now.asked += 1;
                number = now.asked;
            }
        });
        Busy { shared, editing, number }
    }

    /// Nobody stopped it, and its mesh is still the one there is.
    fn wanted(&self, s: &State) -> bool {
        let now = &s.joining.editing;
        now.same(self.editing) && now.stopped < self.number && !s.quit
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.shared.update(|s| {
            if self.editing.busy.fetch_sub(1, Ordering::SeqCst) == 1 {
                s.joining.editing.long = None;
            }
        });
    }
}

const NO_MESH: &str = "There is no mesh of the scan as it is now. Make one first";
const REPLACED: &str = "The mesh has been replaced meanwhile";

/// Edits that take longer than this tell how far they are, so often.
const LONG: Duration = Duration::from_millis(400);
const TELL: Duration = Duration::from_millis(100);

/// Whether the mesh can be worked on now.
fn editable(s: &State) -> Result<(), Refusal> {
    changeable(s)?;
    if s.joining.busy() {
        return no(Kind::Conflict, BUSY, WAIT);
    }
    if !s.joining.mesh_current() {
        return no(Kind::Conflict, NO_MESH, "model.mesh, then state.wait for ready");
    }
    Ok(())
}

/// Does something with the mesh in work and shows what came out. Only this thread waits. What
/// it tells is put to what is told about the mesh.
fn work(env: &Env, what: impl FnOnce(&mut Work) -> Answer + Send) -> Answer {
    long_work(env, "", |w, _| what(w))
}

/// The same for what can take many seconds. `what` is given something to tell the share that is
/// done, which answers whether to go on.
pub(super) fn long_work(env: &Env, doing: &'static str, what: impl FnOnce(&mut Work, Go) -> Answer + Send) -> Answer {
    let editing = {
        let s = env.shared.lock();
        editable(&s)?;
        s.joining.editing.clone()
    };
    let busy = Busy::new(env.shared, &editing);
    let mut held = editing.work.lock().unwrap_or_else(|poisoned| {
        // Something failed half way in there. What was done before is in the file.
        editing.work.clear_poison();
        let mut held = PoisonError::into_inner(poisoned);
        *held = None;
        held
    });
    // Others may have been before this one, and as well have made another mesh.
    let off = (env.off)();
    let (made, name, kept, before) = {
        let s = env.shared.lock();
        editable(&s)?;
        if !s.joining.editing.same(&editing) {
            return no(Kind::Conflict, REPLACED, "");
        }
        if off || !busy.wanted(&s) {
            return Err(said(STOPPED.into()));
        }
        let about = &s.joining.editing.about;
        (s.joining.made.clone(), name_of(&s.joining).cloned(), about.done + about.undone > 0, about.done)
    };
    let Some(made) = made else { return no(Kind::Conflict, NO_MESH, "model.mesh") };
    let held = &mut *held;
    let done = aside(|| {
        if held.is_none() {
            let dir = name.filter(|_| !editing.unsaved).and_then(|n| frames::find(env.scans, &n));
            // What is shown has the edits in it already when they got lost here half way.
            let plain = if kept {
                let dir = dir.as_deref().ok_or("The mesh of this scan is not there")?;
                let back = made.model.place.inverse();
                let stickers = made.model.stickers.iter().map(|s| crate::placing::sticker(*s, &back)).collect();
                crate::make::Made::load(dir, stickers)?.map(Arc::new).ok_or("The mesh of this scan is not there")?
            } else {
                made.clone()
            };
            *held = Some(Work::new(&plain, dir.as_deref())?);
        }
        Ok::<_, String>(())
    });
    done.or_else(|e| no(Kind::Conflict, e, ""))?;
    let Some(work) = held.as_mut() else { return no(Kind::Conflict, NO_MESH, "model.mesh") };
    work.stand(&made.model);
    let (begun, mut told_at) = (Instant::now(), None::<Instant>);
    let mut go = |share: f64| {
        if begun.elapsed() > LONG && told_at.is_none_or(|t| t.elapsed() > TELL) {
            told_at = Some(Instant::now());
            env.shared.update(|s| if s.joining.editing.same(&editing) { s.joining.editing.long = Some((doing, share)) });
        }
        !(env.off)() && busy.wanted(&env.shared.lock())
    };
    let answer = aside(|| what(work, &mut go));
    let (about, found) = aside(|| (work.about(), work.watched.then(|| work.problems())));
    let found = found.map(|list| {
        let failed: Vec<u64> = list.iter().map(|p| p.id).filter(|id| work.failed.contains(id)).collect();
        editing.found.clone().filter(|f| Arc::ptr_eq(&f.list, &list) && f.failed == failed).unwrap_or_else(|| Arc::new(Found { version: next_version(), list, failed }))
    });
    let mut told = about.json();
    told["triangles"] = json!(work.live);
    let (mut current, now) = (false, about.done);
    env.shared.update(|s| {
        let j = &mut s.joining;
        current = j.editing.same(&editing);
        if !current {
            return;
        }
        if !Arc::ptr_eq(&made.model, work.model()) {
            j.take_mesh(Arc::new(made.with(work.model().clone())));
        }
        // It may have been moved meanwhile.
        let found = found.map(|f| j.made.as_ref().map_or(f.clone(), |m| f.moved(&work.level, &m.model.level)));
        // It stays until the mesh is another one.
        if let Some(note) = answer.as_ref().ok().and_then(|a| a["note"].as_str()) {
            j.editing.note = Some((next_version(), note.into()));
        } else if (j.editing.about.done, j.editing.about.undone) != (about.done, about.undone) {
            j.editing.note = None;
        }
        // Who chooses something wants to see it, and the colours of the walls hide that.
        if j.editing.about.version != about.version {
            j.editing.walls = None;
        }
        (j.editing.about, j.editing.chosen, j.editing.found, j.editing.trouble) = (about, Some(work.shown().clone()), found, None);
        j.editing.long = None;
        j.show_mesh |= answer.is_ok();
        if let (true, Some(c)) = (answer.is_ok(), &mut j.comparing) {
            c.shown = false;
        }
    });
    if current {
        note_added(Of::Mesh(editing.edits()), before, now);
    }
    if let Value::Object(more) = answer? {
        told.as_object_mut().into_iter().for_each(|t| t.extend(more.clone()));
    }
    if current { Ok(told) } else { no(Kind::Conflict, REPLACED, "") }
}

pub fn gives() -> Value {
    at_least(json!({
        "chosen": typed("integer", "Triangles that are chosen now"), "chosen_mm2": typed("number", "Their area"),
        "triangles": typed("integer", "Of the mesh in all"),
        "done": typed("integer", "Edits that hold"), "undone": typed("integer", "Edits that mesh.redo can do again"),
        "undo": { "type": ["string", "null"], "description": "What mesh.undo would take back" }, "redo": { "type": ["string", "null"] },
    }))
}

pub fn how() -> Value {
    choice(&["replace", "add", "remove"], "What becomes of what is chosen already: it goes, what is picked is added to it, or taken out of it. replace unless given")
}

pub fn select_takes() -> Value {
    object(
        json!({
            "by": choice(&["near", "box", "outline", "piece", "flat", "smooth", "color", "bent", "all"], "near: within radius_mm of a line through the points, as a brush does; box: between low_mm and high_mm; outline: what an outline in a picture goes round; piece: the loose pieces the points are on; flat: around each point as far as it faces the same way, up to degrees; smooth: around each point up to where the surface turns by more than degrees from one triangle to the next; color: what has the colour there is at the points; bent: sharp edges, where the surface turns by more than degrees from one triangle to the next; all"),
            "how": how(),
            "points": list(numbers(3, "x, y, z in mm"), 1, 10_000, "On the mesh or up to 10 mm away from it, as the scan is shown"),
            "pixels": list(numbers(2, "x, y"), 1, 1000, "Instead of points, with picture"),
            "radius_mm": named("Brush", number(0.05, 500.0, "With near")),
            "low_mm": numbers(3, "With box: its lowest corner, as the scan is shown"),
            "high_mm": numbers(3, "With box: its highest corner"),
            "outline": list(numbers(2, "x, y"), 3, 10_000, "With outline: its corners in turn, in pixels of the picture, or from -1 to 1 with a view"),
            "picture": whole(1, i64::MAX, "Number of the picture the outline or the pixels are in"),
            "view": numbers(16, "With outline, instead of a picture: 4x4 matrix from the scan as it is shown, in mm, to the view, column by column"),
            "version": whole(0, i64::MAX, "With view: version of the model it was drawn on"),
            "through": typed("boolean", "With near and outline: right through, also what is behind. Otherwise only what hangs together under the brush, or what can be seen"),
            "degrees": named("Angle", number(0.5, 180.0, "With flat, 15 unless given, smooth, 8 unless given, and bent, 20 unless given")),
            "tolerance": named("Tolerance", number(0.5, 100.0, "With color: how much it may differ, in hundredths of the way from black to white. 10 unless given")),
            "everywhere": typed("boolean", "With color: wherever on the mesh. Otherwise only what hangs together with the points"),
        }),
        &["by"],
    )
}

fn stale<T>(hint: &str) -> Result<T, Refusal> {
    no(Kind::Conflict, STALE, hint)
}

/// The places asked for, as points or as pixels of a picture.
pub fn places(env: &Env, p: &Value) -> Result<Vec<Vec3>, Refusal> {
    let (given, pixels) = (points::<3>(&p["points"]), points::<2>(&p["pixels"]));
    match (given.is_empty(), p["picture"].as_u64()) {
        (false, None) if pixels.is_empty() => Ok(given),
        (true, Some(number)) if !pixels.is_empty() => {
            let found: Result<Vec<_>, String> = pixels.into_iter().map(|at| picture::point(number, at)).collect();
            let found = found.or_else(|e| no(Kind::Missing, "There is nothing of the mesh at this place", e))?;
            if found.iter().any(|f| !env.shared.lock().joining.stands(f.1)) {
                return stale("Take a new picture");
            }
            Ok(found.into_iter().map(|f| f.0).collect())
        }
        _ => no(Kind::Bad, "Point at a place on the mesh", "Give either points, or picture and pixels"),
    }
}

pub fn select(env: &Env, p: &Value) -> Answer {
    let by = p["by"].as_str().unwrap_or_default();
    let how = match p["how"].as_str() {
        Some("add") => How::Add,
        Some("remove") => How::Remove,
        _ => How::Replace,
    };
    let through = p["through"] == true;
    // What goes with which way, so that nothing that was asked for is left out silently.
    let fitting: &[&str] = match by {
        "near" => &["points", "pixels", "picture", "radius_mm", "through"],
        "box" => &["low_mm", "high_mm"],
        "outline" => &["outline", "picture", "view", "version", "through"],
        "flat" | "smooth" => &["points", "pixels", "picture", "degrees"],
        "piece" => &["points", "pixels", "picture"],
        "color" => &["points", "pixels", "picture", "tolerance", "everywhere"],
        "bent" => &["degrees"],
        _ => &[],
    };
    if let Some(other) = p.as_object().into_iter().flatten().map(|e| e.0.as_str()).find(|k| !matches!(*k, "by" | "how") && !fitting.contains(k)) {
        return no(Kind::Bad, "This way of choosing does not go with these values", format!("{other} does not go with by: {by}"));
    }
    // What is wrong is said before the mesh is got ready, which takes a moment.
    editable(&env.shared.lock())?;
    let pick: Box<dyn FnOnce(&mut Work) -> Result<Vec<u32>, Refusal> + Send> = match by {
        "near" => {
            let Some(radius) = p["radius_mm"].as_f64() else { return no(Kind::Bad, "This does not say how wide the brush is", "Give radius_mm") };
            let line = places(env, p)?;
            Box::new(move |w| Ok(w.near(&line, radius, through)))
        }
        "box" => {
            let (Some(low), Some(high)) = (point::<3>(&p["low_mm"]), point::<3>(&p["high_mm"])) else { return no(Kind::Bad, "This does not say which box", "Give low_mm and high_mm") };
            Box::new(move |w| Ok(w.inside([low, high])))
        }
        "outline" => {
            let outline = points(&p["outline"]);
            let (view, outline, version) = match (p["picture"].as_u64(), point::<16>(&p["view"])) {
                (Some(number), None) => picture::outline(number, &outline).map(|(view, outline, version)| (view, outline, Some(version))).or_else(|e| no(Kind::Missing, STALE, e))?,
                (None, Some(view)) => (view, outline, p["version"].as_u64()),
                _ => return no(Kind::Bad, "This does not say from which side the outline was drawn", "Give outline, and either picture or view"),
            };
            if version.is_some_and(|v| !env.shared.lock().joining.stands(v)) {
                return stale("It was put upright or is of another scan now; draw the outline on a new picture");
            }
            Box::new(move |w| Ok(w.outlined(&view, &outline, through)))
        }
        "all" => Box::new(|w| Ok(w.slots().collect())),
        "bent" => {
            let degrees = p["degrees"].as_f64().unwrap_or(20.0);
            Box::new(move |w| Ok(w.bent(degrees)))
        }
        _ => {
            let (tolerance, everywhere) = (p["tolerance"].as_f64().unwrap_or(10.0), p["everywhere"] == true);
            let (places, degrees, by) = (places(env, p)?, p["degrees"].as_f64(), by.to_string());
            Box::new(move |w| {
                let mut seeds = Vec::new();
                for at in places {
                    let Some(seed) = w.at(at, NEAR) else { return no(Kind::Conflict, "There is nothing of the mesh at this place", format!("The mesh is more than {NEAR} mm away from {at:?}")) };
                    seeds.push(seed);
                }
                if by == "piece" {
                    return Ok(w.whole_pieces(&seeds));
                }
                if by == "color" {
                    return Ok(w.alike(&seeds, tolerance, everywhere));
                }
                Ok(seeds.into_iter().flat_map(|n| if by == "flat" { w.flat(n, degrees.unwrap_or(15.0)) } else { w.smooth(n, degrees.unwrap_or(8.0)) }).collect())
            })
        }
    };
    work(env, move |w| {
        let picked = pick(w)?;
        w.take(&picked, how);
        Ok(Value::Null)
    })
}

pub fn change_takes() -> Value {
    object(
        json!({
            "to": choice(&["grow", "shrink", "piece", "invert", "clear"], "grow and shrink: by mm along the surface, or by one ring of triangles; piece: all of the loose pieces something is chosen of"),
            "mm": named("Distance", number(0.05, 500.0, "With grow and shrink")),
        }),
        &["to"],
    )
}

pub fn change_selection(env: &Env, p: &Value) -> Answer {
    let (to, mm) = (p["to"].as_str().unwrap_or_default().to_string(), p["mm"].as_f64());
    if mm.is_some() && !matches!(&to[..], "grow" | "shrink") {
        return no(Kind::Bad, "A distance goes only with more or less", "mm goes with to: grow and to: shrink");
    }
    work(env, move |w| {
        let (picked, how) = match &to[..] {
            "grow" => (w.ring(mm), How::Add),
            "shrink" => (w.edge(mm), How::Remove),
            "piece" => {
                let chosen = w.all_chosen();
                (w.whole_pieces(&chosen), How::Add)
            }
            "invert" => (w.slots().filter(|&n| !w.chosen[n as usize]).collect(), How::Replace),
            _ => (Vec::new(), How::Replace),
        };
        w.take(&picked, how);
        Ok(Value::Null)
    })
}

/// So that a person can read it.
pub(super) fn said(e: String) -> Refusal {
    if e == STOPPED {
        return Refusal { kind: Kind::Conflict, why: "Stopped. The mesh is as it was before".into(), hint: String::new() };
    }
    let mut letters = e.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    Refusal { kind: Kind::Conflict, why: first + letters.as_str(), hint: String::new() }
}

pub fn delete(env: &Env, _: &Value) -> Answer {
    work(env, |w| w.delete().map(|()| Value::Null).map_err(said))
}

pub fn steps_takes() -> Value {
    object(json!({ "steps": whole(1, 1_000_000, "How many; one unless given"), "all": { "type": "boolean" } }), &[])
}

fn steps(p: &Value) -> usize {
    if p["all"] == true { usize::MAX } else { p["steps"].as_u64().unwrap_or(1) as usize }
}

pub fn undo(env: &Env, p: &Value) -> Answer {
    let steps = steps(p);
    work(env, move |w| {
        if w.holds() == 0 {
            return no(Kind::Conflict, "There is nothing to take back", "");
        }
        w.go_to(w.holds().saturating_sub(steps)).map(|()| Value::Null).map_err(said)
    })
}

pub fn redo(env: &Env, p: &Value) -> Answer {
    let steps = steps(p);
    work(env, move |w| {
        if w.about().undone == 0 {
            return no(Kind::Conflict, "There is nothing to do again", "");
        }
        w.go_to(w.holds().saturating_add(steps)).map(|()| Value::Null).map_err(said)
    })
}

fn follow_takes(usual: &str) -> Value {
    choice(&Follow::NAMES, &format!("What the new surface goes by. flat: straight across; slope: leaves the edge the way the surface arrives there; curve: also goes on with the bend of the surface around it, which is for something round. {usual} unless given"))
}

fn follow(p: &Value, usual: Follow) -> Follow {
    p["follow"].as_str().and_then(Follow::named).unwrap_or(usual)
}

pub fn problems_takes() -> Value {
    object(
        json!({
            "what": choice(&["all", "hole", "bad", "loose"], "Only holes, bad spots or loose bits"),
            "most": whole(0, 10_000, "How many to list, the largest of each first; 50 unless given"),
            "marks": { "type": "boolean", "description": "Whether the window marks them on the mesh from now on. true unless given" },
        }),
        &[],
    )
}

pub fn problems_gives() -> Value {
    at_least(json!({
        "holes": typed("integer", "How many in all"), "bad": typed("integer", "Spots where triangles cross, fold over, are turned round, as thin as a needle, or more than two share an edge"),
        "loose": typed("integer", "Pieces with less than 1 % of the surface of the largest"),
        "list": list(at_least(json!({
            "id": typed("integer", "For mesh.repair and mesh.fill"), "what": { "type": "string" }, "why": { "type": "string" },
            "at": numbers(3, "Where, as the scan is shown"), "mm": typed("number", "Around a hole; across the others"),
            "triangles": typed("integer", "How many are in it"), "failed": typed("boolean", "Repairing it was tried and did not work"),
        })), 0, 10_000, "Holes, then bad spots, then loose bits"),
    }))
}

pub fn problems(env: &Env, p: &Value) -> Answer {
    let what = p["what"].as_str().filter(|w| *w != "all").map(str::to_string);
    let (most, marks) = (p["most"].as_u64().unwrap_or(50) as usize, p["marks"] != false);
    work(env, move |w| {
        w.watched = marks;
        let all = w.problems();
        let count = What::ALL.map(|x| all.iter().filter(|p| p.what == x).count());
        let listed = all.iter().filter(|p| what.as_ref().is_none_or(|x| x == p.what.name())).take(most).map(|p| {
            let mut one = p.json();
            one["failed"] = json!(w.failed.contains(&p.id));
            one
        });
        Ok(json!({ "holes": count[0], "bad": count[1], "loose": count[2], "list": listed.collect::<Vec<_>>() }))
    })
}

/// Holes longer around than this are not closed with all others: they may be where the scan ends.
const USUAL_HOLE: f64 = 100.0;

pub fn repair_takes() -> Value {
    object(
        json!({
            "ids": list(whole(0, i64::MAX, "From mesh.problems"), 1, 10_000, "These ones"),
            "what": choice(&["all", "hole", "bad", "loose"], "Or all there are, or all of one kind"),
            "most_mm": number(0.1, 1e5, "With what: leaves holes that are longer than this around; 100 unless given"),
            "follow": follow_takes("curve"),
        }),
        &[],
    )
}

pub fn repair_gives() -> Value {
    let mut all = gives();
    all["properties"]["repaired"] = typed("integer", "How many");
    all["properties"]["failed"] = list(at_least(json!({ "id": { "type": "integer" }, "why": { "type": "string" } })), 0, 100_000, "Those that stay as they are");
    all
}

pub fn repair(env: &Env, p: &Value) -> Answer {
    let ids: Option<Vec<u64>> = p["ids"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect());
    let what = p["what"].as_str().map(str::to_string);
    if ids.is_some() == what.is_some() || ids.is_some() && !p["most_mm"].is_null() {
        return no(Kind::Bad, "This does not say what to repair", "Give either ids, or what and maybe most_mm");
    }
    let (most, follow) = (p["most_mm"].as_f64().unwrap_or(USUAL_HOLE), follow(p, Follow::Curve));
    long_work(env, "Repairing the mesh", move |w, go| {
        let all = w.problems();
        let wanted: Vec<Problem> = match &ids {
            Some(ids) => {
                if let Some(id) = ids.iter().find(|id| !all.iter().any(|p| p.id == **id)) {
                    return no(Kind::Missing, "That problem is not there any more", format!("There is none with id {id}; mesh.problems lists them"));
                }
                all.iter().filter(|p| ids.contains(&p.id)).cloned().collect()
            }
            None => all.iter().filter(|p| what.as_ref().is_some_and(|x| x == "all" || x == p.what.name()) && (p.what != What::Hole || p.mm <= most)).cloned().collect(),
        };
        if wanted.is_empty() {
            return no(Kind::Conflict, "There is nothing to repair", "mesh.problems lists what there is");
        }
        let mended = w.repair(&wanted, follow, go).map_err(said)?;
        w.failed.extend(mended.failed.iter().map(|f| f.0));
        if let (0, [(_, why)]) = (mended.done, &mended.failed[..]) {
            return Err(said(format!("this could not be repaired: {why}")));
        }
        Ok(json!({ "repaired": mended.done, "failed": mended.failed.iter().map(|(id, why)| json!({ "id": id, "why": why })).collect::<Vec<_>>() }))
    })
}

pub fn stray_takes() -> Value {
    object(
        json!({
            "triangles": whole(1, i64::MAX, "Pieces with fewer triangles than this"),
            "mm": number(0.01, 1e4, "Pieces smaller than this across"),
        }),
        &[],
    )
}

pub fn stray_gives() -> Value {
    let mut all = gives();
    all["properties"]["pieces"] = typed("integer", "How many pieces are chosen now");
    all
}

pub fn stray(env: &Env, p: &Value) -> Answer {
    let (triangles, mm) = (p["triangles"].as_u64().unwrap_or(0) as usize, p["mm"].as_f64().unwrap_or(0.0));
    if triangles == 0 && mm == 0.0 {
        return no(Kind::Bad, "This does not say how small", "Give triangles, mm or both");
    }
    work(env, move |w| {
        let (slots, pieces) = w.stray(triangles, mm);
        w.take(&slots, How::Replace);
        Ok(json!({ "pieces": pieces }))
    })
}

pub fn erase_takes() -> Value {
    object(json!({ "follow": follow_takes("curve") }), &[])
}

pub fn erase_gives() -> Value {
    let mut all = gives();
    all["properties"]["erased"] = typed("integer", "How many places that hang together");
    all["properties"]["failed"] = list(typed("string", "Why"), 0, 100_000, "One for each place that stays as it is");
    all
}

pub fn erase(env: &Env, p: &Value) -> Answer {
    let follow = follow(p, Follow::Curve);
    long_work(env, "Erasing and filling", move |w, go| {
        let mended = w.erase(follow, go).map_err(said)?;
        Ok(json!({ "erased": mended.done, "failed": mended.failed.into_iter().map(|f| f.1).collect::<Vec<_>>() }))
    })
}

pub fn fill_takes() -> Value {
    object(
        json!({
            "id": whole(0, i64::MAX, "Of a hole, from mesh.problems"),
            "at": numbers(3, "Or a place on its rim, up to 10 mm away, as the scan is shown"),
            "follow": follow_takes("slope"),
        }),
        &[],
    )
}

/// The rim of the hole that is closest to a place, and which of its corners is.
fn hole_at(w: &mut Work, at: Vec3) -> Result<(Problem, usize), Refusal> {
    let all = w.problems();
    let nearest = all.iter().filter(|p| p.what == What::Hole).filter_map(|p| corner_at(w, &p.rim, at).map(|(k, far)| (p, k, far))).min_by(|a, b| a.2.total_cmp(&b.2));
    match nearest {
        Some((p, k, far)) if far <= NEAR => Ok((p.clone(), k)),
        _ => no(Kind::Missing, "There is no hole at this place", format!("No rim is within {NEAR} mm; mesh.problems lists the holes")),
    }
}

fn corner_at(w: &Work, rim: &[u32], at: Vec3) -> Option<(usize, f64)> {
    let far = |c: &u32| crate::finish::length(crate::finish::minus(w.level.apply(w.point(*c)), at));
    rim.iter().map(far).enumerate().min_by(|a, b| a.1.total_cmp(&b.1))
}

pub fn fill(env: &Env, p: &Value) -> Answer {
    let (id, at, follow) = (p["id"].as_u64(), point::<3>(&p["at"]), follow(p, Follow::Slope));
    if id.is_some() == at.is_some() {
        return no(Kind::Bad, "This does not say which hole", "Give either id or at");
    }
    work(env, move |w| {
        let hole = match at {
            Some(at) => hole_at(w, at)?.0,
            None => match w.problems().iter().find(|p| Some(p.id) == id && p.what == What::Hole) {
                Some(p) => p.clone(),
                None => return no(Kind::Missing, "That hole is not there any more", "mesh.problems lists the holes"),
            },
        };
        w.fill_hole(&hole.rim, follow).map(|()| Value::Null).map_err(said)
    })
}

pub fn bridge_takes() -> Value {
    object(
        json!({
            "from": numbers(3, "A place on the rim of a hole, up to 10 mm away, as the scan is shown"),
            "to": numbers(3, "Another one on the same rim, across the hole"),
            "width_mm": named("Width", number(0.1, 500.0, "How wide the bridge is; 3 unless given")),
        }),
        &["from", "to"],
    )
}

pub fn bridge(env: &Env, p: &Value) -> Answer {
    let (Some(from), Some(to)) = (point::<3>(&p["from"]), point::<3>(&p["to"])) else { return no(Kind::Bad, "A bridge goes between two places", "Give from and to") };
    let wide = p["width_mm"].as_f64().unwrap_or(3.0);
    work(env, move |w| {
        let (hole, a) = hole_at(w, from)?;
        match corner_at(w, &hole.rim, to) {
            Some((b, far)) if far <= NEAR => w.bridge(&hole.rim, [a, b], wide).map(|()| Value::Null).map_err(said),
            _ => no(Kind::Missing, "The two places are not on the same hole", format!("to is more than {NEAR} mm from the rim that from is on")),
        }
    })
}

pub fn plane_takes(closes: bool) -> Value {
    let mut all = json!({
        "at": numbers(3, "A place the plane goes through, as the scan is shown"),
        "keep": numbers(3, "Which way from there is the side that stays; the plane stands across it. [0, 0, 1] keeps what is above"),
    });
    if closes {
        all["close"] = typed("boolean", "Puts a flat end there. true unless given");
    }
    object(all, &["at", "keep"])
}

/// The plane asked for, in grid space: a place and the way to the side that stays.
fn plane(w: &Work, p: &Value) -> Result<[Vec3; 2], Refusal> {
    let (Some(at), Some(keep)) = (point::<3>(&p["at"]), point::<3>(&p["keep"]).filter(|k| crate::finish::length(*k) > 1e-6)) else {
        return no(Kind::Bad, "This does not say where to cut", "Give at, and keep as a direction that is not 0");
    };
    let back = w.level.inverse();
    let from = back.apply(at);
    Ok([from, crate::finish::minus(back.apply(std::array::from_fn(|k| at[k] + keep[k])), from)])
}

pub fn cut_flat(env: &Env, p: &Value) -> Answer {
    let p = p.clone();
    work(env, move |w| {
        let [from, way] = plane(w, &p)?;
        w.cut_flat(from, way, p["close"] != false).map(|()| Value::Null).map_err(|e| {
            let close = e.contains("Make Printable");
            let mut no = said(e);
            if close {
                no.hint = "Or cut it with close: false, which leaves it open there".into();
            }
            no
        })
    })
}

pub fn mirror(env: &Env, p: &Value) -> Answer {
    let p = p.clone();
    work(env, move |w| {
        let [from, way] = plane(w, &p)?;
        w.mirror(from, way).map(|()| Value::Null).map_err(said)
    })
}

/// With these, what a mesh is held against.
fn held_against(mut entries: Value) -> Value {
    entries["for"] = named("Printed from", choice(&["filament", "resin", "powder"], "Takes the numbers usual for it where none are given below, and looks at what only it needs. They are guides: ask what the printer and the material can do"));
    entries["wall_mm"] = named("Thinnest wall", number(0.05, 50.0, "Unless given 0.8 for filament and powder, 0.4 for resin, and 0.8 without `for`"));
    entries["gap_mm"] = named("Narrowest gap", number(0.05, 50.0, "Gaps and holes narrower than this may close up. Unless given 2 for filament, 0.5 for resin, 1 for powder; not looked at without `for`"));
    entries["opening_mm"] = named("Opening of a hollow", number(0.1, 50.0, "How wide the openings of a hollow have to be. Unless given 2.5 for resin, 3.5 for powder"));
    object(entries, &[])
}

pub fn printable_takes() -> Value {
    held_against(
        json!({
            "foot": named("Foot", choice(&["auto", "flat", "none"], "flat: closes it below with a level face, at the height of the table when that was taken away; none: closes it round like any other hole; auto: flat when the scan is open below. auto unless given")),
            "detail_mm": named("Detail", number(0.1, 10.0, "How far corners are apart; 1.5 times the detail of the mesh unless given, as there are corners between as well. Never finer than the mesh is")),
        }),
    )
}

pub fn printable_gives() -> Value {
    let mut all = gives();
    all["properties"]["printable"] = at_least(json!({
        "triangles_before": { "type": "integer" }, "triangles": { "type": "integer" }, "detail_mm": { "type": "number" },
        "open_mm": typed("number", "How much open edge there was"),
        "foot": { "type": ["number", "null"], "description": "Height of the flat foot in mm, where 0 is the table unless the scan was moved; null without one" },
        "made_up_share": typed("number", "Share of the new surface that was not scanned, from 0 to 1"),
        "moved_mm": numbers(2, "How far the scanned surface is from the new one: half of it less than the first, 95 % less than the second"),
        "lost_share": typed("number", "Share of the scanned surface that is not in the new one, as thin sheets and loose parts"),
        "others": typed("integer", "Separate parts that were left out"), "others_mm3": { "type": "array" },
        "hollows": typed("integer", "Hollows inside that were filled"), "hollows_mm3": { "type": "array" },
        "volume_mm3": { "type": "number" },
    }));
    all["properties"]["check"] = json!({ "type": "object", "description": "What mesh.check_print says about it" });
    all
}

/// Whether its holes were covered with large triangles while all others are small.
fn covered(make: &crate::make::Make) -> bool {
    use crate::make::Kind;
    matches!(make.kind, Kind::Watertight | Kind::Filled) && make.triangles.is_none() && make.within.is_none()
}

pub fn make_printable(env: &Env, p: &Value) -> Answer {
    let foot = match p["foot"].as_str() {
        Some("flat") => Foot::Flat,
        Some("none") => Foot::Open,
        _ => Foot::Auto,
    };
    let made = env.shared.lock().joining.made.clone();
    let (table, cuts, covered) = made.map_or((false, Vec::new(), false), |m| (m.no_table, m.cuts.clone(), covered(&m.make)));
    let detail = p["detail_mm"].as_f64();
    let limits = Limits::of(p);
    let mut of = None;
    let of_in = &mut of;
    let told = long_work(env, "Making it printable", move |w, go| {
        // The mesh stands where a person put it, and so does the foot.
        let want = Want { foot, table: packing::height(table, &w.model().place), cuts, covered, detail };
        let done = w.make_printable(want, &mut |share| go(0.8 * share)).map_err(said)?;
        let mut told = json!({ "printable": done });
        // When it is stopped now, the body is there all the same.
        if let Ok(found) = w.check_print(&limits, &mut |share| go(0.8 + 0.2 * share)) {
            *of_in = Some((Arc::downgrade(w.model()), Arc::new(json!({ "check": found, "done": done }))));
            told["check"] = found;
        }
        Ok(told)
    })?;
    env.shared.update(|s| s.joining.editing.print = of);
    Ok(told)
}

pub fn check_takes() -> Value {
    held_against(json!({}))
}

pub fn check_gives() -> Value {
    at_least(json!({ "check": at_least(json!({
        "ready": typed("boolean", "It can be printed"),
        "list": list(at_least(json!({
            "id": choice(&["closed", "one", "through", "walls", "hollow", "gaps", "foot", "overhang"], "What was looked at"),
            "ok": { "type": ["boolean", "null"], "description": "null: not known, or not needed but good to know" },
            "say": typed("string", "The same for a person"),
        })), 4, 8, "What a print needs"),
        "for": { "type": ["string", "null"] }, "wall_mm": { "type": "number" }, "gap_mm": { "type": ["number", "null"] }, "opening_mm": { "type": ["number", "null"] }, "size_mm": numbers(3, "Along x, y and z, as the scan is shown"),
        "volume_cm3": { "type": ["number", "null"], "description": "null while it is open" },
        "foot_mm2": typed("number", "The flat face it stands on"), "thin_mm2": typed("number", "Surface where it is too thin"), "triangles": { "type": "integer" },
        "spots": list(at_least(json!({ "at": numbers(3, "Where, as the scan is shown"), "mm": typed("number", "How thick it is there"), "mm2": typed("number", "How large the place is") })), 0, 50, "Where it is too thin, the largest first"),
    })) }))
}

pub fn check_print(env: &Env, p: &Value) -> Answer {
    let limits = Limits::of(p);
    let mut of = None;
    let of_in = &mut of;
    let told = long_work(env, "Checking for printing", move |w, go| {
        let found = w.check_print(&limits, go).map_err(said)?;
        *of_in = Some((Arc::downgrade(w.model()), Arc::new(json!({ "check": found }))));
        Ok(json!({ "check": found }))
    })?;
    env.shared.update(|s| s.joining.editing.print = of);
    Ok(told)
}

pub fn walls_takes() -> Value {
    object(
        json!({
            "on": named("Show", typed("boolean", "false: the mesh gets its own colours back. true unless given")),
            "for": choice(&["filament", "resin", "powder"], "Takes the thinnest wall usual for it, unless wall_mm is given"),
            "wall_mm": named("Thinnest wall", number(0.05, 50.0, "Thinner is dark red to orange. As in mesh.check_print unless given")),
        }),
        &[],
    )
}

pub fn walls_gives() -> Value {
    at_least(json!({ "walls": {
        "type": ["object", "null"],
        "description": "Dark red to orange: thinner than wall_mm; then yellow, and grey from up_to_mm on. null when it is not shown",
        "properties": { "wall_mm": { "type": "number" }, "up_to_mm": { "type": "number" } },
    } }))
}

pub fn show_walls(env: &Env, p: &Value) -> Answer {
    if p["on"] == false {
        env.shared.update(|s| s.joining.editing.walls = None);
        return Ok(json!({ "walls": null }));
    }
    let limits = Limits::of(p);
    let mut of = None;
    let of_in = &mut of;
    let told = long_work(env, "Measuring the walls", move |w, go| {
        let m = w.model();
        let Some((colored, most)) = crate::dfm::colored(m, &limits, go) else { return Err(said(STOPPED.into())) };
        let told = json!({ "wall_mm": limits.wall, "up_to_mm": (most * 1000.0).round() / 1000.0 });
        *of_in = Some((Arc::downgrade(m), Arc::new(colored), told.clone()));
        Ok(json!({ "walls": told }))
    })?;
    env.shared.update(|s| s.joining.editing.walls = of);
    Ok(told)
}

/// Edits go with the mesh they were made on.
pub fn losing(s: &State, p: &Value) -> Result<(), Refusal> {
    if let Some(why) = s.joining.editing.trouble.as_ref().filter(|_| p["lose_edits"] != true) {
        return no(Kind::Conflict, why.clone(), "Open the scan again. lose_edits: true makes the mesh anew and loses them");
    }
    match s.joining.editing.done() {
        n if n > 0 && p["lose_edits"] != true => no(
            Kind::Conflict,
            format!("The mesh has been edited, and {} would be lost with it", if n == 1 { "that edit".into() } else { format!("those {n} edits") }),
            "Ask the person first; lose_edits: true makes the mesh anew all the same. model.export saves the edited one",
        ),
        _ => Ok(()),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::commands::tests::Rig;
    use crate::edit::tests::sheet;
    use crate::live::AtEnd;
    use crate::make::Made;

    /// Gives it a mesh of a wavy sheet, kept in the folder of scan "one".
    pub fn with_mesh(rig: &Rig) {
        let level = Pose { t: [-50.0, 10.0, 5.0], ..Pose::default() };
        let made = Made::test(Model::finished(sheet(150), 0.5, level, next_version()));
        made.save(&rig.folder.join("scans/one")).unwrap();
        show(rig, made, Editing::default());
    }

    /// The same with a closed mesh.
    pub fn with_ball(rig: &Rig) {
        let made = Made::test(Model::finished(crate::finish::tests::ball(|_| false), 0.5, Pose::default(), next_version()));
        made.save(&rig.folder.join("scans/one")).unwrap();
        show(rig, made, Editing::default());
    }

    fn rig(name: &str) -> Rig {
        let rig = Rig::new(name);
        with_mesh(&rig);
        rig
    }

    fn show(rig: &Rig, made: Made, editing: Editing) {
        rig.shared.update(|s| {
            s.joining.saved = Some(("one".into(), 1));
            (s.joining.finish.no_table, s.joining.adding) = (false, None);
            s.joining.tasks.clear();
            (s.joining.made, s.joining.fits, s.joining.show_mesh, s.joining.editing) = (Some(Arc::new(made)), true, true, editing);
        });
    }

    #[test]
    fn a_mesh_is_edited_and_opens_again_as_it_was_left() {
        let rig = rig("editing");
        let whole = 149 * 149 * 2;
        let first = rig.shared.lock().joining.made.clone().unwrap();
        // Where the middle of the sheet is, from a picture of it.
        let picture = rig.run("model.picture", json!({ "from": "top", "size": [400, 400] }), true).unwrap()["picture"].clone();
        let v = rig.run("mesh.select", json!({ "by": "near", "picture": picture, "pixels": [[200, 200]], "radius_mm": 5 }), false).unwrap();
        let round = v["chosen"].as_u64().unwrap();
        assert!((450..800).contains(&round) && v["triangles"] == whole && v["done"] == 0, "{v}");
        let v = rig.run("mesh.select", json!({ "by": "outline", "picture": picture, "outline": [[150, 150], [250, 150], [250, 250], [150, 250]], "how": "add" }), false).unwrap();
        assert!(v["chosen"].as_u64().unwrap() > 2 * round, "{v}");
        let v = rig.run("mesh.change_selection", json!({ "to": "invert" }), false).unwrap();
        let chosen = whole as u64 - rig.run("mesh.change_selection", json!({ "to": "invert" }), false).unwrap()["chosen"].as_u64().unwrap();
        assert_eq!(v["chosen"], chosen);
        let seen = rig.seen()["scan"]["edit"].clone();
        assert_eq!((&seen["chosen"], &seen["busy"], &seen["undo"]), (&json!(whole as u64 - chosen), &json!(false), &Value::Null));
        // Gone, in the picture and in files too.
        let v = rig.run("mesh.delete", json!({}), false).unwrap();
        assert_eq!((&v["triangles"], &v["chosen"], &v["undo"]), (&json!(chosen), &json!(0), &json!("Delete")));
        assert_eq!(rig.run("model.export", json!({ "format": "stl" }), false).unwrap()["triangles"], chosen);
        // What was drawn before is still in the same place, unless the scan was turned since.
        let outline = json!({ "by": "outline", "picture": picture, "outline": [[1, 1], [9, 1], [9, 9]] });
        rig.run("mesh.select", outline.clone(), false).unwrap();
        let first_ones = std::mem::replace(&mut rig.shared.lock().joining.first, u64::MAX);
        assert_eq!(rig.run("mesh.select", outline, false).unwrap_err().why, STALE);
        rig.shared.lock().joining.first = first_ones;
        rig.run("mesh.select", json!({ "by": "box", "low_mm": [-100, -100, -100], "high_mm": [-20, 100, 100] }), false).unwrap();
        let left = rig.run("mesh.delete", json!({}), false).unwrap()["triangles"].clone();
        // Also once the scan has changed the window has to know how many edits go with the old mesh.
        let fits = std::mem::replace(&mut rig.shared.lock().joining.fits, false);
        let told = crate::server::state_json(&rig.shared.lock())["scan"].clone();
        assert_eq!((&told["mesh"]["current"], &told["edits"], &told["edit"]), (&json!(false), &json!(2), &Value::Null));
        rig.shared.lock().joining.fits = fits;
        // Made anew only when somebody says that the edits may go.
        let e = rig.run("model.mesh", json!({}), true).unwrap_err();
        assert!(e.kind == Kind::Conflict && e.why.contains("2 edits") && e.hint.contains("lose_edits"));
        assert_eq!(rig.run("model.mesh", json!({ "lose_edits": true }), false).unwrap_err().kind, Kind::Unsure);
        rig.run("model.mesh", json!({ "lose_edits": true }), true).unwrap();
        // Not while that is going on.
        assert_eq!(rig.run("mesh.undo", json!({}), false).unwrap_err().why, BUSY);
        rig.shared.lock().joining.tasks.clear();
        let v = rig.run("mesh.undo", json!({}), false).unwrap();
        assert!(v["triangles"] == chosen && v["chosen"].as_u64() == Some(chosen - left.as_u64().unwrap()) && v["redo"] == "Delete", "{v}");

        // Closed and opened again.
        let (made, editing) = Editing::load(Made::load(&rig.folder.join("scans/one"), Vec::new()).unwrap().unwrap(), &rig.folder.join("scans/one"));
        assert_eq!(made.model.triangles as u64, chosen);
        show(&rig, made, editing);
        let v = rig.seen()["scan"]["edit"].clone();
        assert_eq!((&v["done"], &v["undone"]), (&json!(1), &json!(1)));
        assert_eq!(rig.run("mesh.redo", json!({}), false).unwrap()["triangles"], left);
        assert_eq!(rig.run("mesh.redo", json!({}), false).unwrap_err().kind, Kind::Conflict);
        // All the way back it is the mesh that was made.
        let v = rig.run("mesh.undo", json!({ "all": true }), false).unwrap();
        assert!(v["triangles"] == whole && v["done"] == 0 && v["undone"] == 2);
        let now = rig.shared.lock().joining.made.clone().unwrap();
        assert!(now.model.mesh().triangles == first.model.mesh().triangles && now.model.mesh().corners == first.model.mesh().corners);
        rig.run("model.mesh", json!({}), false).unwrap();
    }

    #[test]
    fn what_fails_half_way_is_got_from_the_file() {
        let rig = rig("half way");
        rig.run("mesh.select", json!({ "by": "box", "low_mm": [-100, -100, -100], "high_mm": [0, 100, 100] }), false).unwrap();
        let left = rig.run("mesh.delete", json!({}), false).unwrap()["triangles"].clone();
        let env = Env { shared: &rig.shared, scans: &rig.folder.join("scans"), off: &never };
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&env, |w| { w.gone.clear(); panic!("as a test") })));
        assert!(failed.is_err() && rig.seen()["scan"]["edit"]["busy"] == false);
        let v = rig.run("mesh.change_selection", json!({ "to": "clear" }), false).unwrap();
        assert!(v["triangles"] == left && v["done"] == 1);
        assert_eq!(rig.run("mesh.undo", json!({}), false).unwrap()["triangles"], 149 * 149 * 2);
    }

    #[test]
    fn edits_of_a_mesh_that_could_not_be_saved_leave_those_there_are() {
        let rig = rig("unsaved");
        let dir = rig.folder.join("scans/one");
        let cut = || {
            rig.run("mesh.select", json!({ "by": "box", "low_mm": [-100, -100, -100], "high_mm": [0, 100, 100] }), false).unwrap();
            rig.run("mesh.delete", json!({}), false).unwrap()["triangles"].clone()
        };
        let left = cut();
        let kept = std::fs::read(dir.join(crate::history::FILE)).unwrap();
        // Another mesh, while the disk was full.
        show(&rig, Made::test(Model::finished(sheet(120), 0.5, Pose { t: [-50.0, 10.0, 5.0], ..Pose::default() }, next_version())), Editing::of_new(false));
        cut();
        assert_eq!(rig.run("mesh.undo", json!({}), false).unwrap()["triangles"], 119 * 119 * 2);
        assert!(std::fs::read(dir.join(crate::history::FILE)).unwrap() == kept);
        // The one before opens as it was left.
        let (made, editing) = Editing::load(Made::load(&dir, Vec::new()).unwrap().unwrap(), &dir);
        assert!(left == made.model.triangles && editing.done() == 1);
    }

    #[test]
    fn a_mesh_the_disk_refused_is_saved_later_with_its_edits() {
        let rig = rig("later");
        let (scans, dir) = (rig.folder.join("scans"), rig.folder.join("scans/one"));
        let cut = |from: i32| {
            rig.run("mesh.select", json!({ "by": "box", "low_mm": [from, -100, -100], "high_mm": [from + 10, 100, 100] }), false).unwrap();
            rig.run("mesh.delete", json!({}), false).unwrap()["triangles"].clone()
        };
        let here = || only_here(&rig.shared.lock().joining);
        let there = || Editing::load(Made::load(&dir, Vec::new()).unwrap().unwrap(), &dir);
        cut(-10);
        assert!(!here() && keep_mesh(&rig.shared, &scans).is_ok() && there().1.done() == 1, "nothing to do");
        show(&rig, Made::test(Model::finished(sheet(120), 0.5, Pose { t: [-50.0, 10.0, 5.0], ..Pose::default() }, next_version())), Editing::of_new(false));
        // A folder where the new file should be.
        std::fs::create_dir(dir.join("mesh.bin.new")).unwrap();
        let refused = rig.run("project.save_file", json!({}), false).unwrap_err();
        assert!(here() && refused.why.contains("save the project again") && there().1.done() == 1, "{}", refused.why);
        std::fs::remove_dir(dir.join("mesh.bin.new")).unwrap();
        let left = cut(-10);
        rig.run("project.save_file", json!({}), false).unwrap();
        let (made, editing) = there();
        assert!(!here() && made.model.triangles == left && editing.done() == 0);
        // It can still be undone here, and then that is what is to be saved.
        assert_eq!(rig.run("mesh.undo", json!({}), false).unwrap()["triangles"], 119 * 119 * 2);
        assert!(here() && keep_mesh(&rig.shared, &scans).is_ok() && !here() && there().0.model.triangles == 119 * 119 * 2);
    }

    #[test]
    fn a_bridge_stays_when_what_is_beside_it_is_filled() {
        let rig = rig("bridge");
        let holes = || rig.run("mesh.problems", json!({ "what": "hole" }), false).unwrap()["holes"].clone();
        rig.run("mesh.select", json!({ "by": "near", "points": [[0, 50, 55]], "radius_mm": 8, "through": true }), false).unwrap();
        rig.run("mesh.delete", json!({}), false).unwrap();
        rig.run("mesh.bridge", json!({ "from": [-10, 50, 55], "to": [10, 50, 55] }), false).unwrap();
        // The end of the sheet is one as well.
        assert_eq!(holes(), 3);
        rig.run("mesh.fill", json!({ "at": [0, 60, 55] }), false).unwrap();
        assert_eq!(holes(), 2);
        assert_eq!(rig.run("mesh.repair", json!({ "what": "all", "most_mm": 90 }), false).unwrap()["repaired"], 1);
        assert_eq!(holes(), 1);
        assert_eq!(rig.run("mesh.problems", json!({}), false).unwrap()["bad"], 0);
    }

    #[test]
    fn what_waited_for_an_edit_sees_what_came_of_it() {
        let rig = rig("waiting");
        rig.run("mesh.select", json!({ "by": "box", "low_mm": [-100, -100, -100], "high_mm": [0, 100, 100] }), false).unwrap();
        let env = Env { shared: &rig.shared, scans: &rig.folder.join("scans"), off: &never };
        let begun = std::sync::Barrier::new(2);
        let over = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let _end = AtEnd(|| over.store(true, Ordering::SeqCst));
            s.spawn(|| work(&env, |w| {
                begun.wait();
                // Until the one below waits for it.
                while rig.shared.lock().joining.editing.busy.load(Ordering::SeqCst) < 2 && !over.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                w.delete().unwrap();
                Ok(json!({}))
            }).unwrap());
            begun.wait();
            // A new mesh would take the first edit with it, which nobody was told of yet.
            assert_eq!(rig.run("model.mesh", json!({}), false).unwrap_err().why, "The mesh is still being edited");
            assert_eq!(rig.run("mesh.undo", json!({}), false).unwrap()["triangles"], 149 * 149 * 2);
        });
        assert_eq!(rig.shared.lock().joining.made.as_ref().unwrap().model.triangles, 149 * 149 * 2);
    }

    #[test]
    fn what_somebody_else_did_meanwhile_is_not_counted() {
        let rig = rig("meanwhile");
        let env = Env { shared: &rig.shared, scans: &rig.folder.join("scans"), off: &never };
        let choose = |x: f64| rig.run("mesh.select", json!({ "by": "box", "low_mm": [x, 0, -100], "high_mm": [x + 15.0, 100, 100] }), false).unwrap()["chosen"].as_u64().unwrap();
        assert!(choose(-45.0) > 0);
        let begun = std::sync::Barrier::new(2);
        let done = || rig.shared.lock().joining.editing.done();
        let over = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let _end = AtEnd(|| over.store(true, Ordering::SeqCst));
            s.spawn(|| long_work(&env, "Testing", |w, _| {
                begun.wait();
                // Until the other one waits for this.
                while rig.shared.lock().joining.editing.busy.load(Ordering::SeqCst) < 2 && !over.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                w.delete().unwrap();
                Ok(json!({}))
            }).unwrap());
            begun.wait();
            let (chosen, added) = noting(|| choose(-25.0));
            assert!(chosen > 0 && added.is_empty());
            assert_eq!(done(), 1, "the other one's");
        });
        let (_, added) = noting(|| rig.run("mesh.delete", json!({}), false).unwrap());
        assert!(matches!(added[..], [(Of::Mesh(_), 1, 2)]));
        let (_, added) = noting(|| rig.run("mesh.undo", json!({}), false).unwrap());
        assert!(added.is_empty() && done() == 1);
    }

    #[test]
    fn nothing_is_deleted_or_begun_while_an_edit_runs() {
        let rig = rig("deleting");
        let env = Env { shared: &rig.shared, scans: &rig.folder.join("scans"), off: &never };
        let one = rig.folder.join("scans/one");
        let calls = [("scan.delete", json!({ "name": "one", "bytes": 1 })), ("project.new", json!({ "title": "Bike" }))];
        long_work(&env, "Testing", |_, _| {
            for (id, p) in &calls {
                assert_eq!(rig.run(id, p.clone(), true).unwrap_err().why, BUSY, "{id}");
            }
            Ok(Value::Null)
        }).unwrap();
        assert!(one.join("mesh.bin").exists());
        assert!(!rig.shared.lock().joining.editing.busy());
    }

    #[test]
    fn a_moved_mesh_is_cut_flat_where_it_is_seen() {
        let rig = rig("moved cut");
        rig.run("mesh.make_printable", json!({ "foot": "flat" }), false).unwrap();
        rig.shared.update(|s| s.joining.put("Move", Pose { t: [100.0, 0.0, 0.0], ..Pose::default() }));
        let seen = |k: usize| {
            let m = rig.shared.lock().joining.made.clone().unwrap().model.clone();
            m.mesh().positions(m.spacing).iter().map(|p| m.level.apply(*p)[k]).fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], x| [a.min(x), b.max(x)])
        };
        let [low, high] = seen(0);
        let middle = (low + high) / 2.0;
        rig.run("mesh.cut_flat", json!({ "at": [middle, 0, 0], "keep": [1, 0, 0] }), false).unwrap();
        let [now, same] = seen(0);
        assert!((now - middle).abs() < 0.05 && (same - high).abs() < 0.05, "{now} {same}, cut at {middle} of {low} to {high}");
    }

    #[test]
    fn a_mesh_is_made_printable_and_what_the_check_said_goes_with_it() {
        let rig = rig("printable");
        let seen = |rig: &Rig| { let s = rig.shared.lock(); s.joining.editing.print(s.joining.made.as_ref()) };
        let first = rig.run("mesh.check_print", json!({}), false).unwrap();
        assert!(first["check"]["ready"] == false && seen(&rig)["check"]["ready"] == false, "{first}");
        let v = rig.run("mesh.make_printable", json!({ "foot": "flat" }), false).unwrap();
        assert!(v["undo"] == "Make printable" && v["printable"]["lost_share"].as_f64().unwrap() < 0.01, "{v}");
        // It is looked at right away.
        assert!(seen(&rig)["check"] == v["check"] && seen(&rig)["done"] == v["printable"] && !v["check"].is_null());
        let v = rig.run("mesh.check_print", json!({ "wall_mm": 0.4 }), false).unwrap();
        assert!(v["check"]["ready"] == true && seen(&rig)["check"] == v["check"], "{v}");
        // The walls are shown in place of the mesh until they are not wanted or it changes.
        let drawn = |rig: &Rig| { let s = rig.shared.lock(); (s.joining.the_mesh().unwrap().version, s.joining.drawn(false).unwrap().version) };
        let v = rig.run("mesh.show_walls", json!({ "wall_mm": 1 }), false).unwrap();
        assert_eq!(v["walls"], json!({ "wall_mm": 1.0, "up_to_mm": 3.0 }));
        let colors = drawn(&rig).1;
        let stands = |rig: &Rig| rig.shared.lock().joining.stands(colors);
        assert!(drawn(&rig).0 != colors && !seen(&rig).is_null());
        // What is drawn on the colours counts, and files are of the mesh itself.
        assert!(stands(&rig) && rig.shared.filed("ply").unwrap().version == drawn(&rig).0);
        rig.run("mesh.show_walls", json!({ "on": false }), false).unwrap();
        assert!(drawn(&rig).0 == drawn(&rig).1 && !stands(&rig));
        rig.run("mesh.show_walls", json!({}), false).unwrap();
        rig.run("mesh.undo", json!({}), false).unwrap();
        assert!(seen(&rig).is_null() && drawn(&rig).0 == drawn(&rig).1);
    }

    #[test]
    fn a_long_edit_tells_how_far_it_is_and_can_be_stopped() {
        let rig = rig("stopping");
        assert_eq!(rig.run("scan.cancel", json!({}), false).unwrap()["cancelling"], false);
        let env = Env { shared: &rig.shared, scans: &rig.folder.join("scans"), off: &never };
        let stopped = "Stopped. The mesh is as it was before";
        let over = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let _end = AtEnd(|| over.store(true, Ordering::SeqCst));
            let long = s.spawn(|| long_work(&env, "Testing", |_, go| {
                while go(0.5) && !over.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(said(STOPPED.into()))
            }).unwrap_err());
            while rig.seen()["scan"]["edit"]["long"] != json!({ "what": "Testing", "share": 0.5 }) {
                std::thread::sleep(Duration::from_millis(5));
            }
            // What waits for it goes with it.
            let next = s.spawn(|| rig.run("mesh.select", json!({ "by": "all" }), false).unwrap_err());
            let waits = |count| while rig.shared.lock().joining.editing.busy.load(Ordering::SeqCst) < count { std::thread::sleep(Duration::from_millis(5)) };
            waits(2);
            // Stopped in a batch that comes to nothing, it goes on.
            let batch = json!({ "steps": [{ "id": "scan.cancel" }, { "id": "scan.refine" }] });
            assert!(ask(&env, "/batch", &batch).unwrap().is_err() && rig.shared.lock().joining.editing.stopped == 0);
            // What is asked for after the stop is done, also when it has to wait for those.
            rig.shared.update(|s| assert!(s.joining.editing.stop()));
            let later = s.spawn(|| rig.run("mesh.change_selection", json!({ "to": "invert" }), false));
            assert_eq!([long.join().unwrap().why, next.join().unwrap().why], [stopped, stopped]);
            assert_eq!(later.join().unwrap().unwrap()["chosen"], 149 * 149 * 2);
            rig.run("mesh.change_selection", json!({ "to": "clear" }), false).unwrap();
        });
        let edit = rig.seen()["scan"]["edit"].clone();
        assert!(edit["long"].is_null() && edit["busy"] == false && edit["chosen"] == 0, "{edit}");
        // Whoever asked for it does not want it any more.
        let (off, calls) = (std::sync::atomic::AtomicBool::new(false), AtomicUsize::new(0));
        let gone = Env { off: &|| off.load(Ordering::SeqCst), ..env };
        let why = long_work(&gone, "Testing", |_, go| {
            while go(0.5) {
                off.store(calls.fetch_add(1, Ordering::SeqCst) == 2, Ordering::SeqCst);
            }
            Err(said(STOPPED.into()))
        }).unwrap_err().why;
        assert_eq!((why.as_str(), calls.load(Ordering::SeqCst)), (stopped, 3));
        let why = long_work(&gone, "Testing", |_, _| panic!("it was called off before")).unwrap_err().why;
        assert_eq!(why, stopped);
        // With its mesh gone, nobody wants it any more.
        let went = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            let long = s.spawn(|| long_work(&env, "Testing", |_, go| {
                went.wait();
                while go(0.5) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(said(STOPPED.into()))
            }));
            went.wait();
            rig.shared.update(|s| s.joining.drop_mesh());
            assert!(long.join().unwrap().is_err());
        });
        assert!(!rig.shared.lock().joining.editing.busy());
    }

    #[test]
    fn edits_that_cannot_be_read_are_not_lost_silently() {
        let rig = rig("unread edits");
        let dir = rig.folder.join("scans/one");
        // A folder in place of the file cannot be read as one.
        std::fs::create_dir(dir.join(crate::history::FILE)).unwrap();
        let (made, editing) = Editing::load(Made::load(&dir, Vec::new()).unwrap().unwrap(), &dir);
        show(&rig, made, editing);
        assert!(rig.run("model.mesh", json!({}), false).unwrap_err().why.contains("could not be read"));
        rig.run("model.mesh", json!({ "lose_edits": true }), true).unwrap();
    }

    #[test]
    fn edits_of_a_mesh_that_cannot_be_read_are_not_lost_silently() {
        let rig = rig("unread mesh");
        let (dir, file) = (rig.folder.join("scans/one"), crate::make::FILE);
        let open = || {
            let without = Editing::without(&Made::open(&dir, Vec::new()).err().unwrap(), &dir);
            rig.shared.update(|s| {
                s.joining.tasks.clear();
                (s.joining.made, s.joining.editing) = (None, without);
            });
            rig.run("model.mesh", json!({}), false)
        };
        // A damaged one can be made again, edited or not.
        std::fs::write(dir.join(crate::history::FILE), b"edits").unwrap();
        std::fs::write(dir.join(file), b"half").unwrap();
        open().unwrap();
        std::fs::remove_file(dir.join(file)).unwrap();
        std::fs::create_dir(dir.join(file)).unwrap();
        assert!(open().unwrap_err().why.contains("could not be read"));
        std::fs::remove_file(dir.join(crate::history::FILE)).unwrap();
        open().unwrap();
    }

    #[test]
    fn problems_are_told_marked_and_repaired() {
        let rig = rig("problems");
        // The end of the sheet is a hole as well, but not one to close with the others.
        let v = rig.run("mesh.problems", json!({}), false).unwrap();
        assert!(v["holes"] == 1 && v["bad"] == 0 && v["loose"] == 0 && v["list"][0]["mm"].as_f64().unwrap() > 290.0, "{v}");
        assert_eq!(rig.run("mesh.repair", json!({ "what": "all" }), false).unwrap_err().why, "There is nothing to repair");
        for x in [-20, 0] {
            rig.run("mesh.select", json!({ "by": "near", "points": [[x, 50, 55]], "radius_mm": 4, "through": true }), false).unwrap();
            rig.run("mesh.delete", json!({}), false).unwrap();
        }
        // They are told anew after each edit.
        let seen = rig.seen()["scan"]["edit"]["problems"].clone();
        assert_eq!(seen["holes"], 3);
        let list = rig.shared.lock().joining.editing.problems();
        assert!(list["version"] == seen["version"] && list["list"].as_array().unwrap().len() == 3, "{list}");
        let id = list["list"][2]["id"].clone();
        let v = rig.run("mesh.repair", json!({ "ids": [id] }), false).unwrap();
        assert!(v["repaired"] == 1 && v["chosen"].as_u64().unwrap() > 50 && v["undo"] == "Fill hole" && v["holes"].is_null(), "{v}");
        assert_eq!(rig.run("mesh.repair", json!({ "ids": [id] }), false).unwrap_err().kind, Kind::Missing);
        let v = rig.run("mesh.repair", json!({ "what": "all" }), false).unwrap();
        assert!(v["repaired"] == 1 && rig.seen()["scan"]["edit"]["problems"]["holes"] == 1);
        // Nobody wants to know any more.
        rig.run("mesh.problems", json!({ "marks": false }), false).unwrap();
        assert!(rig.seen()["scan"]["edit"]["problems"].is_null());
    }

    #[test]
    fn without_a_mesh_nothing_can_be_chosen() {
        let rig = rig("no mesh");
        let all = json!({ "by": "all" });
        rig.run("mesh.select", all.clone(), false).unwrap();
        assert!(rig.run("mesh.delete", json!({}), false).unwrap_err().why.starts_with("That would be"));
        assert!(rig.run("mesh.select", json!({ "by": "piece", "points": [[0, 0, 900]] }), false).unwrap_err().hint.contains("10 mm"));
        assert_eq!(rig.run("mesh.select", json!({ "by": "all", "degrees": 5 }), false).unwrap_err().kind, Kind::Bad);
        // The mesh is not of the scan as it is now.
        rig.shared.update(|s| s.joining.fits = false);
        assert_eq!(rig.run("mesh.select", all.clone(), false).unwrap_err().why, NO_MESH);
        rig.shared.update(|s| s.joining.drop_mesh());
        assert_eq!(rig.run("mesh.select", all, false).unwrap_err().why, NO_MESH);
        assert!(rig.seen()["scan"]["edit"].is_null());
    }
}
