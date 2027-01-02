//! The scans of the open project that are only looked at, beside the one that is worked on.
//! They are plain models without a grid, so several fit on the graphics card.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::commands::Editing;
use crate::gpu::Card;
use crate::live::{Shared, State};
use crate::make::{self, Made};
use crate::mesh::Mesh;
use crate::track::Pose;
use crate::parts::{aside, next_version, Model};
use crate::{both, frames, project};

/// How a scan looked when it was worked on last, in its folder.
pub const FILE: &str = "look.bin";
const MAGIC: &[u8; 8] = b"ESLOOK1\n";
/// All of them together take no more than this on the card, and leave so much free for scanning.
const MOST: u64 = 2 << 30;
const SPARE: u64 = 2 << 30;
/// So much they may always take, and no more while the program scans or works on a scan: that needs the card itself.
const LIGHT: u64 = if cfg!(test) { 20_000 } else { 256 << 20 };
/// With less than this free all of them together take no more than `FEW`, or what they have. A
/// scan as it was left takes a few MB.
const LITTLE: u64 = 1 << 30;
const FEW: u64 = if cfg!(test) { 10_000 } else { 64 << 20 };
/// With less than this free no further ones are loaded.
const NONE_LEFT: u64 = 256 << 20;
const NO_ROOM: &str = "There is too little free memory on the graphics card. Close other programs that use it, or hide another scan";

pub struct Other {
    pub name: String,
    pub model: Arc<Model>,
    /// From the space the model is in to the scan's own, in which its place counts.
    pub own: Pose,
    /// Only every so many-th point of it is shown, as there is no room for more.
    pub every: usize,
    /// What it was read from, to see when that changes.
    made_of: Stamp,
}

/// Takes the scan's own space to where it is shown.
#[derive(Clone, Debug)]
pub enum Lay {
    /// To the own space of the scan that is worked on.
    On(Pose),
    /// To the project's, as that one is not in place itself.
    In(Pose),
}

type Stamp = (u64, Option<std::time::SystemTime>);

/// What is known of them, in the program's state.
#[derive(Default)]
pub struct Others {
    pub shown: Vec<Arc<Other>>,
    /// As they were before they made room for work on the open scan; empty when they did not.
    whole: Vec<Arc<Other>>,
    /// Where those lie that were put in place, by name.
    pub lies: Vec<(String, Lay)>,
    /// Counts the changes.
    pub version: u64,
    /// One that was just left, as it looked.
    pub left: Option<(String, Arc<Model>)>,
    /// Why one of them cannot be shown.
    pub trouble: Vec<(String, String)>,
}

impl Others {
    pub fn json(&self) -> Value {
        json!({
            "version": self.version,
            "scans": self.shown.iter().map(|o| json!({ "name": o.name, "corners": o.model.corners, "triangles": o.model.triangles, "every": o.every })).collect::<Vec<_>>(),
            "trouble": self.trouble.iter().map(|(name, why)| json!({ "name": name, "why": why })).collect::<Vec<_>>(),
        })
    }
}

fn stamp(dir: &Path) -> Stamp {
    let of = |name: &str| dir.join(name).metadata().ok();
    (of(frames::FRAMES).map_or(0, |m| m.len()), of(frames::NOTES).and_then(|m| m.modified().ok()))
}

/// What the model takes on the card: its corners, its triangles and the coarser ones.
fn room(m: &Model) -> u64 {
    (m.corners * 16 + m.triangles * 6 * 21 / 16) as u64
}

fn all(shown: &[Arc<Other>]) -> u64 {
    shown.iter().map(|o| room(&o.model)).sum()
}

/// Scanning, and work on the open scan, need the card themselves.
fn works(s: &State) -> bool {
    s.joining.on || s.joining.busy()
}

/// All there are, each as it was before it made room.
fn before(o: &Others) -> Vec<Arc<Other>> {
    let same = |o: &Arc<Other>, w: &&Arc<Other>| w.name == o.name && w.made_of == o.made_of && w.every < o.every;
    let gone = o.whole.iter().filter(|w| !o.shown.iter().any(|o| o.name == w.name));
    o.shown.iter().map(|s| o.whole.iter().find(|w| same(s, w)).unwrap_or(s)).chain(gone).cloned().collect()
}

/// Keeps what is shown in step with the project. Ends with the program.
pub fn run(shared: &Shared, card: Option<Card>, scans: PathBuf) {
    std::thread::scope(|threads| {
        threads.spawn(|| make_room(shared));
        load_all(shared, card, scans);
    });
}

/// Lets go of them as soon as the card is needed, also while another one is being read. Before its
/// model gets coarser a scan waits for less than a second.
fn make_room(shared: &Shared) {
    let mut s = shared.lock();
    while !s.quit {
        if !works(&s) || all(&s.others.shown) <= LIGHT {
            s = shared.wait(s, Duration::from_secs(1));
            continue;
        }
        drop(s);
        // Those that can stay as they are. Thinning out the others takes longer.
        let mut few = Vec::new();
        shared.update(|s| {
            few = before(&s.others);
            s.others.whole = few.clone();
            let mut room_left = LIGHT;
            s.others.shown.retain(|o| {
                let stays = room(&o.model) <= room_left;
                room_left -= if stays { room(&o.model) } else { 0 };
                stays
            });
            s.others.version += 1;
        });
        thin(&mut few, LIGHT);
        shared.update(|s| {
            // Another one may have come, or the work has ended.
            let same = s.others.whole.len() == few.len() && s.others.whole.iter().zip(&few).all(|(w, f)| w.name == f.name && w.made_of == f.made_of);
            if same && works(s) && s.others.shown.iter().all(|o| few.iter().any(|f| f.name == o.name)) {
                s.others.shown = few;
                s.others.version += 1;
            }
        });
        s = shared.lock();
    }
}

fn load_all(shared: &Shared, card: Option<Card>, scans: PathBuf) {
    let mut done = None;
    loop {
        let (wanted, left) = {
            let mut s = shared.lock();
            loop {
                if s.quit {
                    return;
                }
                let now = wanted(&s);
                let left = s.others.left.take();
                // Those that had no room are tried again when there is some.
                if s.others.trouble.iter().any(|t| t.1 == NO_ROOM) && card.as_ref().and_then(free).is_none_or(|free| free >= LITTLE) {
                    done = None;
                }
                // Scanning and heavy work go first.
                if left.is_some() || (done.as_ref() != Some(&now) || !s.others.whole.is_empty()) && !works(&s) && s.joining.baking.is_none() {
                    break (now, left);
                }
                s = shared.wait(s, Duration::from_secs(1));
            }
        };
        if let Some((name, model)) = &left {
            keep(shared, &scans, name, model);
            continue;
        }
        let (had, loaded) = { let o = &shared.lock().others; (before(o), all(&o.shown)) };
        done = follow(shared, card.as_ref(), &scans, &wanted, had, loaded).then_some(wanted);
    }
}

/// What decides which are shown: the project, the scan that is worked on, and the changes.
type Wanted = (Option<String>, Option<String>, u64);

fn wanted(s: &State) -> Wanted {
    // One that is being opened is shown as it was until it is there.
    let open = s.joining.saved.as_ref().filter(|_| s.joining.model.is_some());
    (s.joining.project.clone(), open.map(|x| x.0.clone()), s.listed)
}

/// Shows one that was left at once, and writes down how it looked.
fn keep(shared: &Shared, scans: &Path, name: &str, model: &Arc<Model>) {
    // Nobody moves or deletes its folder meanwhile.
    let _one = project::alone();
    let Some(dir) = frames::find(scans, name) else { return };
    // One left in the middle of the work is only shown until the whole one was read.
    let made_of = if model.behind { Stamp::default() } else { stamp(&dir) };
    if !model.behind && let Err(e) = save(&dir, model) {
        eprintln!("{e}");
    }
    let other = Arc::new(Other { name: name.into(), model: model.clone(), own: Pose::default(), every: 1, made_of });
    shared.update(|s| {
        // It may have been opened again.
        if s.joining.project == project::of(name) && s.joining.saved.as_ref().is_none_or(|x| x.0 != name) {
            s.others.shown.retain(|o| o.name != name);
            s.others.shown.push(other);
            s.others.version += 1;
        }
    });
}

/// Every second point of it, without its triangles.
fn thinned(m: &Model) -> Arc<Model> {
    let corners = m.mesh().corners.iter().step_by(2).copied().collect();
    Arc::new(aside(|| Model::finished(Mesh { corners, triangles: Vec::new() }, m.spacing, m.level, next_version())))
}

/// Loads what is missing beside those there `had` been, one after the other. `loaded` is what the
/// card holds of them now. False when something else is wanted by now.
fn follow(shared: &Shared, card: Option<&Card>, scans: &Path, wanted: &Wanted, had: Vec<Arc<Other>>, loaded: u64) -> bool {
    let (project, active, _) = wanted;
    let Some(project) = project else {
        return set(shared, Vec::new(), Vec::new());
    };
    let dir = scans.join(project);
    // What was made of the others lies where they do: only one of both is shown.
    let (hidden, joined) = (project::hidden(&dir), project::joined(&dir));
    let whole = active.as_ref().is_some_and(|a| joined.iter().any(|f| *a == format!("{project}/{f}")));
    let names: Vec<String> = project::scans_in(&dir).into_iter().filter(|e| !whole && !hidden.contains(&e.folder) && !joined.contains(&e.folder)).map(|e| format!("{project}/{}", e.folder)).filter(|n| Some(n) != active.as_ref()).collect();
    let places = project::places(&dir);
    let base = active.as_ref().and_then(|a| places.iter().find(|(f, _)| *a == format!("{project}/{f}"))).map(|p| p.1.pose.inverse());
    let lies: Vec<(String, Lay)> = places.iter().map(|(f, l)| (format!("{project}/{f}"), base.map_or(Lay::In(l.pose), |b| Lay::On(b.after(&l.pose))))).collect();
    shared.update(|s| {
        s.others.lies = lies;
        s.others.version += 1;
    });
    // Once for all of them: what is on its way to the card is not seen there yet.
    let (most, further) = share(loaded, card.and_then(free));
    let (mut shown, mut trouble): (Vec<Arc<Other>>, _) = (Vec::new(), Vec::new());
    for name in &names {
        let now = stamp(&scans.join(name));
        if let Some(o) = had.iter().find(|o| o.name == *name && o.made_of == now) {
            shown.push(o.clone());
        }
    }
    thin(&mut shown, most);
    if !set(shared, shown.clone(), Vec::new()) {
        return false;
    }
    for name in names.iter().filter(|n| !shown.iter().any(|o| o.name == **n)).cloned().collect::<Vec<_>>() {
        let off = |s: &State| s.quit || works(s) || self::wanted(s) != *wanted;
        if off(&shared.lock()) {
            return false;
        }
        if !further {
            trouble.push((name, NO_ROOM.into()));
            if !set(shared, shown.clone(), trouble.clone()) {
                return false;
            }
            continue;
        }
        let made_of = stamp(&scans.join(&name));
        let found = look(&scans.join(&name), &mut |_, _| !off(&shared.lock()));
        if off(&shared.lock()) {
            return false;
        }
        match found {
            Ok((model, own)) => shown.push(Arc::new(Other { name, model, own, every: 1, made_of })),
            Err(why) => trouble.push((name, why)),
        }
        thin(&mut shown, most);
        if !set(shared, shown.clone(), trouble.clone()) {
            return false;
        }
    }
    true
}

/// False when the card is needed for something else by now; then nothing changes.
fn set(shared: &Shared, shown: Vec<Arc<Other>>, trouble: Vec<(String, String)>) -> bool {
    let same = |a: &[Arc<Other>], b: &[Arc<Other>]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b));
    let unchanged = { let o = &shared.lock().others; same(&o.shown, &shown) && o.trouble == trouble && o.whole.is_empty() };
    let mut done = true;
    if !unchanged {
        shared.update(|s| {
            done = !works(s);
            if done {
                (s.others.shown, s.others.trouble) = (shown, trouble);
                s.others.whole.clear();
                s.others.version += 1;
            }
        });
    }
    done
}

/// What this program can still take of the card, also by its own limit.
fn free(card: &Card) -> Option<u64> {
    let own = card.most.zip(card.memory()).map(|(most, (_, used))| most.saturating_sub(used));
    card.free().into_iter().chain(own).min()
}

/// How much all of them together may take when `loaded` of it is on the card already and so much
/// is `free` beside that, and whether further ones may come.
fn share(loaded: u64, free: Option<u64>) -> (u64, bool) {
    free.map_or((MOST, true), |free| {
        let most = (loaded + free).saturating_sub(SPARE).clamp(LIGHT, MOST);
        (if free < LITTLE { most.min(loaded.max(FEW)) } else { most }, free >= NONE_LEFT)
    })
}

/// Thins out the largest until all have room.
fn thin(all: &mut [Arc<Other>], most: u64) {
    while all.iter().map(|o| room(&o.model)).sum::<u64>() > most {
        let Some(big) = all.iter_mut().max_by_key(|o| room(&o.model)).filter(|o| o.model.corners > 1000) else { return };
        *big = Arc::new(Other { name: big.name.clone(), model: thinned(&big.model), own: big.own, every: big.every * 2, made_of: big.made_of });
    }
}

/// How a saved scan looks: as it was left, else its mesh with the edits, else the points its frames give.
/// With it the way from the model's space to the scan's own.
pub fn look(dir: &Path, progress: crate::refine::Progress) -> Result<(Arc<Model>, Pose), String> {
    if let Some(model) = load(dir) {
        return Ok((model, Pose::default()));
    }
    if let Ok(Some(made)) = Made::load(dir, Vec::new()) {
        // On the disk it stands as the program levelled it.
        let (model, notes) = (Editing::load(made, dir).0.model, frames::Notes::load(dir)?);
        let place = crate::placing::Placing::from_json(&notes.finish["placing"]).now();
        return Ok((if place == model.place { model } else { Arc::new(model.standing(&place)) }, Pose::default()));
    }
    // Those points were put upright already, and where a person has put the scan.
    let model = both::look(dir, progress)?;
    let own = frames::Notes::load(dir)?.stands().inverse().after(&model.level);
    Ok((model, own))
}

fn save(dir: &Path, m: &Model) -> Result<(), String> {
    let mesh = m.mesh();
    let head = json!({ "spacing_mm": m.spacing, "level": frames::pose_json(&m.level), "corners": mesh.corners.len(), "triangles": mesh.triangles.len() }).to_string();
    let mut out = Vec::with_capacity(12 + head.len() + mesh.corners.len() * 16 + mesh.triangles.len() * 12);
    out.extend(MAGIC);
    out.extend((head.len() as u32).to_le_bytes());
    out.extend(head.as_bytes());
    mesh.corners.iter().flatten().chain(mesh.triangles.iter().flatten()).for_each(|v| out.extend(v.to_le_bytes()));
    let (file, new) = (dir.join(FILE), dir.join("look.bin.new"));
    let write = || {
        let mut to = std::fs::File::create(&new)?;
        to.write_all(&out)?;
        to.sync_all()?;
        drop(to);
        std::fs::rename(&new, &file)
    };
    write().inspect_err(|_| std::fs::remove_file(&new).unwrap_or_default()).map_err(|e: std::io::Error| format!("{}: {e}", file.display()))
}

/// The look beside the frames, unless the scan changed since.
fn load(dir: &Path) -> Option<Arc<Model>> {
    let when = |name: &str| dir.join(name).metadata().and_then(|m| m.modified()).ok();
    let at = when(FILE)?;
    if when(frames::FRAMES)? > at || when(frames::NOTES).is_some_and(|t| t > at) {
        return None;
    }
    let mut data = Vec::new();
    std::fs::File::open(dir.join(FILE)).ok()?.read_to_end(&mut data).ok()?;
    let (head, mesh) = make::unpacked(&data, MAGIC)?;
    let spacing = head["spacing_mm"].as_f64().filter(|s| (0.1..=10.0).contains(s))?;
    let level = frames::pose_from(&head["level"])?;
    Some(Arc::new(aside(|| Model::finished(mesh, spacing, level, next_version()))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn plate() -> Arc<Model> {
        let m = crate::picture::tests::plate();
        Arc::new(Model::finished(Mesh { corners: m.mesh().corners.clone(), triangles: m.mesh().triangles.clone() }, m.spacing, m.level, next_version()))
    }

    #[test]
    fn a_look_counts_until_the_scan_changes() {
        let dir = std::env::temp_dir().join(format!("einstar-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(frames::FRAMES), b"frames").unwrap();
        let m = plate();
        assert!(load(&dir).is_none());
        save(&dir, &m).unwrap();
        let back = load(&dir).unwrap();
        assert!(back.corners == m.corners && back.triangles == m.triangles && back.spacing == m.spacing && back.bounds == m.bounds);
        std::fs::write(dir.join(FILE), b"ESLOOK1\n....").unwrap();
        assert!(load(&dir).is_none(), "damaged");
        save(&dir, &m).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(dir.join(frames::NOTES), b"{}").unwrap();
        assert!(load(&dir).is_none(), "the scan was worked on since");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn points_of_a_scan_never_opened_lie_in_its_own_space() {
        let p = std::env::temp_dir().join(format!("einstar-own-{}", std::process::id()));
        let (dirs, _) = both::tests::parts(&p, |p| p.iter().map(|v| v * v).sum::<f64>().sqrt() - 30.0, true);
        for (dir, moved) in dirs.iter().flat_map(|d| [(d, false), (d, true)]) {
            if moved {
                let mut notes = frames::Notes::load(dir).unwrap();
                let mut finish = crate::finish::Finish::from_json(&notes.finish);
                finish.placing.put("Turned", crate::placing::turn(0, 90.0, [0.0; 3]).after(&crate::placing::shift([900.0, 0.0, 0.0])));
                notes.finish = finish.json();
                notes.save(dir).unwrap();
            }
            let (model, own) = look(dir, &mut |_, _| true).unwrap();
            let spots = crate::thing::Thing::of(&frames::Recording::open(dir).unwrap(), &frames::Notes::load(dir).unwrap(), &mut |_, _| true).unwrap().spots;
            for c in model.mesh().corners.iter().step_by(97) {
                let at = own.apply(crate::mesh::position(c, model.spacing));
                let near = spots.iter().map(|s| (0..3).map(|k| (s.at[k] - at[k]).powi(2)).sum::<f64>().sqrt()).fold(f64::INFINITY, f64::min);
                // Off by metres when the scan's own upright place is forgotten.
                assert!(near < 15.0, "{near:.1} mm from the scan");
            }
        }
        std::fs::remove_dir_all(&p).unwrap();
    }

    #[test]
    fn the_largest_are_thinned_out_when_there_is_no_room() {
        let corner = |i: u32| [i % 4000 | 50 << 16, 50, 0, 0];
        let big = |n: u32| Arc::new(Model::finished(Mesh { corners: (0..n).map(corner).collect(), triangles: Vec::new() }, 1.0, Default::default(), next_version()));
        let other = |name: &str, n| Arc::new(Other { name: name.into(), model: big(n), own: Pose::default(), every: 1, made_of: (0, None) });
        let mut all = [other("a", 40_000), other("b", 6_000)];
        thin(&mut all, 400_000);
        assert_eq!(all.iter().map(|o| (o.every, o.model.corners)).collect::<Vec<_>>(), [(4, 10_000), (1, 6_000)]);
    }

    #[test]
    fn what_is_loaded_already_does_not_count_twice() {
        const GB: u64 = 1 << 30;
        assert_eq!(share(0, Some(3 * GB)), (GB, true));
        assert_eq!(share(GB, Some(3 * GB)), (2 * GB, true));
        assert_eq!(share(GB, Some(GB / 2)), (LIGHT, true));
        // A few small ones have room also where little is free.
        assert_eq!((share(0, Some(GB / 2)), share(0, Some(GB / 8))), ((FEW, true), (FEW, false)));
        assert_eq!((share(0, Some(9 * GB)), share(0, None)), ((MOST, true), (MOST, true)));
    }

    #[test]
    fn the_others_of_the_project_follow() {
        let scans = std::env::temp_dir().join(format!("einstar-others-{}", std::process::id()));
        for name in ["P/a", "P/b", "P/c", "d"] {
            std::fs::create_dir_all(scans.join(name)).unwrap();
            std::fs::write(scans.join(name).join(frames::FRAMES), b"frames").unwrap();
            if name != "P/c" {
                save(&scans.join(name), &plate()).unwrap();
            }
        }
        let shared = Arc::new(Shared::new());
        let thread = { let (shared, scans) = (shared.clone(), scans.clone()); std::thread::spawn(move || run(&shared, None, scans)) };
        let shown = |names: &[&str]| {
            let begun = Instant::now();
            loop {
                let now: Vec<String> = { let mut all: Vec<String> = shared.lock().others.shown.iter().map(|o| o.name.clone()).collect(); all.sort(); all };
                if now == names || begun.elapsed() > Duration::from_secs(60) {
                    assert_eq!(now, names);
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let open = |name: &str| shared.update(|s| {
            s.joining.project = project::of(name);
            (s.joining.saved, s.joining.model) = (Some((name.into(), 6)), Some(plate()));
        });
        open("P/a");
        // One that cannot be read says so and does not keep the others away.
        shown(&["P/b"]);
        // It is read after the other one.
        let begun = Instant::now();
        while !shared.lock().others.trouble.iter().any(|t| t.0 == "P/c") {
            assert!(begun.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(20));
        }
        project::hide(&scans.join("P"), "b", true).unwrap();
        shared.update(|s| s.listed += 1);
        shown(&[]);
        project::hide(&scans.join("P"), "b", false).unwrap();
        // While there is work they make room, and are whole again after it.
        shared.update(|s| s.listed += 1);
        shown(&["P/b"]);
        let every = |work: bool| {
            shared.update(|s| s.joining.on = work);
            let begun = Instant::now();
            while shared.lock().others.shown.first().is_none_or(|o| (o.every > 1) != work) {
                assert!(begun.elapsed() < Duration::from_secs(60), "{work}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        assert!(room(&plate()) > LIGHT);
        every(true);
        assert!(all(&shared.lock().others.shown) <= LIGHT);
        every(false);
        assert!(shared.lock().others.whole.is_empty());
        // What is left for an empty scan stays to be seen, as it was.
        shared.update(|s| {
            s.listed += 1;
            s.begin();
        });
        shown(&["P/a", "P/b"]);
        open("d");
        shown(&[]);
        shared.update(|s| s.quit = true);
        thread.join().unwrap();
        std::fs::remove_dir_all(&scans).unwrap();
    }
}
