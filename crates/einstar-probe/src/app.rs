//! The program's own window: `--app`. It shows and does the same as the web page, which stays
//! there too. The window needs the program's first thread, so the rest runs on another one.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use einstar_app::{ColorImage, Gpu, Host, Marker, Mesh, Next, Piece, Raw};
use serde_json::{json, Value};

use crate::commands::{self, Env};
use crate::gpu::Card;
use crate::live::{self, Shared};
use crate::others::{Lay, Other};
use crate::parts::Model;
use crate::{chat, client, filetype, frames, front, log, server, sheet};

/// Where the live view goes when a window is waiting for it.
static WAITING: Mutex<Option<Sender<Program>>> = Mutex::new(None);
/// Held while a message is on the screen, which must stay until it was read.
static SPEAKING: Mutex<()> = Mutex::new(());
/// The graphics card stopped working, and the window with it.
static LOST: AtomicBool = AtomicBool::new(false);

/// Where the window's settings are kept, beside the scans.
const KEPT: &str = "settings.json";
/// What a saved scan looks like, for the list of them.
pub const PICTURE: &str = "picture.png";
/// A project file that was given to the program and that the window has not taken yet.
static GIVEN: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Whether Windows is to be told that such files belong to this program. Not for one that runs
/// on another port or plays a capture, as in tests.
static KINDS: AtomicBool = AtomicBool::new(false);
/// Windows opens such files with this program now, which the window has not said yet.
static NEW_KIND: AtomicBool = AtomicBool::new(false);
/// The program is to start again once it has ended.
static AGAIN: AtomicBool = AtomicBool::new(false);

pub struct Program {
    shared: Arc<Shared>,
    card: Option<Card>,
    scans: PathBuf,
    /// Nobody looks at the window.
    away: AtomicBool,
    chat: chat::Chat,
}

impl Mesh for Model {
    fn marks(&self) -> Value {
        crate::marks::known(&self.stickers)
    }

    fn version(&self) -> u64 {
        self.version
    }

    fn spacing(&self) -> f64 {
        self.spacing
    }

    fn level(&self) -> [f64; 16] {
        self.level.columns().map(f64::from)
    }

    fn epoch(&self) -> u64 {
        self.epoch
    }

    fn bounds(&self) -> Option<[[f64; 3]; 2]> {
        self.bounds
    }

    fn cloud(&self) -> bool {
        self.triangles == 0
    }

    fn since(&self, stamp: u64) -> Vec<Piece<'_>> {
        let new = self.since(stamp).iter();
        new.map(|p| Piece {
            key: p.key,
            stamp: p.stamp,
            span: p.span,
            corners: &p.corners,
            triangles: [&p.triangles, &p.coarser[0], &p.coarser[1]],
            points: [p.corners.len(), p.fewer[0], p.fewer[1]],
        })
        .collect()
    }
}

impl einstar_app::Chosen for crate::edit::Chosen {
    fn version(&self) -> u64 {
        self.version
    }

    fn epoch(&self) -> u64 {
        self.epoch
    }

    fn patches(&self) -> Vec<einstar_app::Patch<'_>> {
        self.patches.iter().map(|p| einstar_app::Patch { key: p.key, of: p.of, stamp: p.stamp, triangles: &p.triangles }).collect()
    }
}

impl Program {
    /// Has Windows open project files with this program, unless the settings say otherwise. `asked`
    /// tells that the person just set it.
    fn follow_kind(&self, settings: &Value, asked: bool) -> Result<(), String> {
        if !KINDS.load(Ordering::SeqCst) {
            return Ok(());
        }
        let on = settings["open_files"] != false;
        let done = if asked { filetype::set(on, &self.scans).map(|()| false) } else { filetype::follow(on, &self.scans) };
        done.map(|new| NEW_KIND.store(new, Ordering::SeqCst)).inspect_err(|why| log::note(&format!("which program opens project files was not changed: {why}")))
    }

    fn run(&self, id: &str, params: &Value) -> Result<Value, String> {
        commands::run(&Env { shared: &self.shared, scans: &self.scans, off: &commands::never }, id, params, true).map_err(|e| e.why)
    }
}

/// Sets what new scans begin with; what is left out or makes no sense stays. The scan that is
/// open keeps its own, unless there is nothing in it yet.
fn usually(s: &mut live::State, what: &Value) {
    let within = |v: &Value, [from, to]: [f64; 2]| v.as_f64().filter(|v| (from..=to).contains(v));
    if let Some(mm) = within(&what["detail_mm"], commands::SPACINGS) {
        s.usual.spacing = mm;
    }
    let [near, far] = [0, 1].map(|k| within(&what["range_mm"][k], [0.0, commands::FARTHEST]));
    if let (Some(near), Some(far)) = (near, far)
        && near < far
    {
        s.usual.range = [near, far];
    }
    s.usual.points = what["points"].as_bool().unwrap_or(s.usual.points);
    if let Some(markers) = crate::markers::Ticked::from_json(&what["markers"]) {
        s.markers = markers;
    }
    let j = &s.joining;
    if j.frames == 0 && j.model.is_none() && j.saved.is_none() && j.adding.is_none() && !j.busy() {
        s.fresh();
    }
}

impl Host for Program {
    fn next(&self, after: u64) -> Next {
        let (state, images) = server::news(&self.shared, after, !self.away.load(Ordering::SeqCst));
        let pictures = images.into_iter().map(|i| Raw { view: i.view, frame: i.frame, size: [i.width, i.height], data: i.data, geometry: i.geometry });
        Next { seq: state["seq"].as_u64().unwrap_or(0), state, pictures: pictures.collect() }
    }

    fn send(&self, path: &str, query: &str, body: &[u8]) -> Result<(), String> {
        server::page(&self.shared, &self.scans, path, query, body)
    }

    fn model(&self) -> Option<Arc<dyn Mesh>> {
        self.shared.lock().drawn().cloned().map(|m| m as Arc<dyn Mesh>)
    }

    fn chosen(&self) -> Option<Arc<dyn einstar_app::Chosen>> {
        self.shared.lock().joining.editing.chosen.clone().map(|c| c as Arc<dyn einstar_app::Chosen>)
    }

    fn problems(&self) -> Value {
        let editing = self.shared.lock().joining.editing.clone();
        editing.problems()
    }

    fn keeps(&self, epoch: u64) -> bool {
        let j = &self.shared.lock().joining;
        // While scanning or during a long job the room is needed.
        let both = [j.model.as_ref(), j.made.as_ref().filter(|_| j.fits).map(|m| &m.model)];
        !j.on && !j.busy() && both.into_iter().flatten().any(|m| m.epoch == epoch)
    }

    fn others(&self) -> Vec<(Arc<dyn Mesh>, einstar_app::Lay)> {
        let s = self.shared.lock();
        let lay = |o: &Other| match s.others.lies.iter().find(|l| l.0 == o.name).map(|l| &l.1) {
            None => einstar_app::Lay::Alone,
            Some(Lay::On(p)) => einstar_app::Lay::On(p.after(&o.own).columns().map(f64::from)),
            Some(Lay::In(p)) => einstar_app::Lay::In(p.after(&o.own).columns().map(f64::from)),
        };
        s.others.shown.iter().map(|o| (o.model.clone() as Arc<dyn Mesh>, lay(o))).collect()
    }

    fn stray(&self) -> Value {
        // So many are marked.
        const MOST: usize = 10_000;
        self.shared.lock().joining.stray.as_ref().map_or(Value::Null, |f| f.list(MOST))
    }

    fn scans(&self) -> (PathBuf, Vec<(String, u64)>) {
        (self.scans.clone(), frames::list(&self.scans))
    }

    fn command(&self, id: &str, params: &Value) -> Result<Value, String> {
        self.run(id, params)
    }

    fn file(&self, kind: &str) -> Result<Vec<u8>, String> {
        server::file(&self.shared, &self.scans, kind)
    }

    fn save_photos(&self, path: &Path) -> Result<(), String> {
        // The file dialog has asked already whether a file may be replaced.
        self.run("model.export", &json!({ "format": "obj", "photos": true, "path": path, "overwrite": true })).map(|_| ())
    }

    fn ask(&self, command: &str, with: &Value) -> Result<Value, String> {
        self.run(command, with)
    }

    fn commands(&self) -> Vec<Value> {
        commands::COMMANDS.iter().map(commands::Command::describe).collect()
    }

    fn found(&self, all: &[Value], words: &str) -> Vec<String> {
        let found = crate::mcp::found(all, words, 40);
        found["matches"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(String::from)).collect()
    }

    fn calibration(&self) -> Value {
        self.shared.lock().desk.json()
    }

    fn board_sheet(&self) -> Vec<u8> {
        sheet::pdf()
    }

    fn markers(&self) -> Vec<Marker> {
        let list = self.run("markers.list", &json!({})).unwrap_or_default();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let usual = crate::markers::Ticked::default();
        list["kinds"].as_array().into_iter().flatten().map(|k| Marker { id: text(&k["id"]), name: text(&k["name"]), about: text(&k["about"]), usual: usual.has(&text(&k["id"])) }).collect()
    }

    fn tag_sheet(&self, size_mm: f64, first: u64, path: &Path) -> Result<(), String> {
        // The file dialog has asked already whether a file may be replaced.
        self.run("tags.sheet", &json!({ "size_mm": size_mm, "first": first, "path": path, "overwrite": true })).map(|_| ())
    }

    fn usual(&self, what: &Value) {
        self.shared.update(|s| usually(s, what));
    }

    fn kept(&self) -> Value {
        std::fs::read(self.scans.join(KEPT)).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
    }

    fn keep(&self, settings: &Value) -> Result<(), String> {
        // Beside its place first: what was there stays until all of the new is written.
        let (file, part) = (self.scans.join(KEPT), self.scans.join(format!("{KEPT}.part")));
        let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
        let told = if self.kept()["open_files"] == settings["open_files"] { Ok(()) } else { self.follow_kind(settings, true) };
        std::fs::create_dir_all(&self.scans).and_then(|()| std::fs::write(&part, text)).and_then(|()| std::fs::rename(&part, &file)).map_err(|e| format!("The settings could not be kept: {e}"))?;
        told
    }

    fn opens_files(&self) -> bool {
        let new = NEW_KIND.swap(false, Ordering::SeqCst);
        if new && let Err(why) = filetype::told() {
            log::note(&format!("the next start says again that Windows opens project files with this program: {why}"));
        }
        new
    }

    fn no_files(&self) -> Option<&'static str> {
        (!filetype::may()).then_some(filetype::PASSING)
    }

    fn picture(&self, scan: &str) -> Option<ColorImage> {
        let file = std::fs::File::open(frames::find(&self.scans, scan)?.join(PICTURE)).ok()?;
        let mut from = png::Decoder::new(std::io::BufReader::new(file)).read_info().ok()?;
        let info = from.info();
        let size = [info.width as usize, info.height as usize];
        if info.color_type != png::ColorType::Rgb || info.bit_depth != png::BitDepth::Eight || size[0] * size[1] > 4_000_000 {
            return None;
        }
        let mut rgb = vec![0; size[0] * size[1] * 3];
        from.next_frame(&mut rgb).ok()?;
        Some(ColorImage::from_rgb(size, &rgb))
    }

    fn keep_picture(&self, scan: &str, picture: &ColorImage) {
        let Some(dir) = frames::find(&self.scans, scan) else { return };
        let rgb: Vec<u8> = picture.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
        // Without it the scan is only listed without a picture.
        if let Err(why) = crate::capture::write_png(&dir.join(PICTURE), picture.size[0], picture.size[1], png::ColorType::Rgb, &rgb) {
            log::note(&format!("no small picture of a scan: {why}"));
        }
    }

    fn window_opened(&self) {
        if let Some(card) = &self.card {
            card.listen(Some(std::thread::current().id()));
        }
    }

    fn closing(&self, asked: Option<&str>) {
        AGAIN.store(false, Ordering::SeqCst);
        live::quit();
        // Tells a person from another program that closed it.
        let how = asked.map_or(" with the program".into(), |how| format!(" {how}"));
        let hand = log::untouched().map_or(String::new(), |s| format!("; keyboard and mouse were last used {s} s before"));
        log::note(&format!("the program ends: its window was closed{how}{hand}"));
    }

    fn shared(&self) -> bool {
        server::used(Duration::from_secs(120))
    }

    fn away(&self, away: bool) {
        self.away.store(away, Ordering::SeqCst);
    }

    fn chat(&self, after: u64) -> Value {
        self.chat.state(after)
    }

    fn chat_do(&self, what: &str, with: Value) -> Result<(), String> {
        self.chat.press(what, with)
    }

    fn given(&self) -> Option<PathBuf> {
        GIVEN.lock().unwrap().take()
    }

    fn again(&self) {
        AGAIN.store(true, Ordering::SeqCst);
        live::quit();
    }
}

/// Hands the live view to the window, if there is to be one.
pub fn show(shared: &Arc<Shared>, card: Option<&Card>, scans: &Path) {
    if let Some(window) = WAITING.lock().unwrap().take() {
        let program = Program { shared: shared.clone(), card: card.cloned(), scans: scans.to_path_buf(), away: AtomicBool::new(false), chat: chat::Chat::new(shared.clone(), scans.to_path_buf()) };
        _ = program.follow_kind(&program.kept(), false);
        let _unused = window.send(program);
    }
}

/// Gives the window a project file to open.
pub fn give(shared: &Shared, file: PathBuf) -> Result<(), &'static str> {
    if !einstar_app::is_one(&file) || !file.is_absolute() {
        return Err("this is no project file");
    }
    *GIVEN.lock().unwrap() = Some(file);
    // Which wakes the window.
    shared.update(|_| {});
    Ok(())
}

/// Whether a window still waits for the live view.
pub fn waiting() -> bool {
    WAITING.lock().unwrap().is_some()
}

/// Says why there will be no window, if one is waited for.
pub fn failed(why: &str) {
    if WAITING.lock().unwrap().is_some() {
        complain(why);
    }
}

/// Tells the user, and keeps it.
fn complain(what: &str) {
    log::note(what);
    einstar_app::complain(what);
}

/// Says what the user must know when the program ends.
pub fn ended(report: &Value) {
    if let Some(e) = error(report) {
        failed(e);
    }
    if lights_on(report) {
        complain("The scanner did not confirm that its lights are off. Unplug it to be sure.");
    }
}

fn lights_on(report: &Value) -> bool {
    match report {
        Value::Object(o) => o.get("lights_off") == Some(&Value::Bool(false)) || o.values().any(lights_on),
        Value::Array(a) => a.iter().any(lights_on),
        _ => false,
    }
}

/// The first thing that went wrong in a report.
pub fn error(report: &Value) -> Option<&str> {
    match report {
        Value::Object(o) => o.get("error").and_then(Value::as_str).or_else(|| o.values().find_map(error)),
        Value::Array(a) => a.iter().find_map(error),
        _ => None,
    }
}

/// What the program is started again with: the same, but a project that was given is here by now.
fn anew(mut args: Vec<OsString>, exe: &Path) -> Vec<OsString> {
    let all = args.len();
    args.retain(|a| !einstar_app::is_one(Path::new(a)));
    if args.len() < all {
        // What the file alone stood for.
        if !args.iter().any(|a| a == "--scans") {
            args.extend(["--scans".into(), exe.with_file_name("scans").into()]);
        }
        if !args.iter().any(|a| a == "--app") {
            args.push("--app".into());
        }
    }
    args
}

/// Runs the program with a window. Closing the window ends the program, once the lights are off.
/// `file` is a project to open there; `usual` tells that Windows may open such files with it.
pub fn run(port: u16, file: Option<PathBuf>, usual: bool, work: impl FnOnce() + Send + 'static) {
    let Some(only) = front::only(port) else {
        log::note("it runs already; its window comes to the front");
        let shown = front::show(port).and_then(|()| file.map_or(Ok(()), |file| client::hand(port, &file)));
        return shown.unwrap_or_else(|e| complain(&e));
    };
    *GIVEN.lock().unwrap() = file;
    KINDS.store(usual, Ordering::SeqCst);
    let (window, program) = channel();
    *WAITING.lock().unwrap() = Some(window);
    let working = std::thread::spawn(move || {
        // Whatever happens in there, a window that waits must not wait forever.
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
        WAITING.lock().unwrap().take();
        if LOST.load(Ordering::SeqCst) {
            complain("The graphics card stopped working, so the program has to end. The scan is saved; start the program again.");
        }
        chat::end();
        // The lights are off by now. A message must be read and a file be whole before the end.
        let _read = SPEAKING.lock();
        let _whole = einstar_app::settle();
        if AGAIN.load(Ordering::SeqCst) {
            drop(only);
            let started = std::env::current_exe().and_then(|exe| std::process::Command::new(&exe).args(anew(std::env::args_os().skip(1).collect(), &exe)).spawn());
            if let Err(e) = started {
                complain(&format!("The program could not start again: {e}"));
            }
        }
        log::note("it has ended");
        std::process::exit(i32::from(done.is_err()));
    });
    if let Ok(program) = program.recv() {
        if let Some(card) = &program.card {
            // Nothing can be drawn any more: nobody would see that the lights are still on.
            card.device.set_device_lost_callback(|why, what| {
                LOST.store(true, Ordering::SeqCst);
                live::quit();
                log::note(&format!("the graphics card stopped working: {why:?} {what}"));
            });
        }
        let gpu = program.card.as_ref().map(|c| Gpu { instance: c.instance.clone(), adapter: c.adapter.clone(), device: c.device.clone(), queue: c.queue.clone() });
        // The lights must also go off when the window fails.
        let shown = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| einstar_app::run(Arc::new(program), gpu)));
        let _speaking = SPEAKING.lock();
        live::quit();
        match shown {
            Ok(Ok(())) => {}
            Ok(Err(e)) => complain(&format!("The window could not be opened: {e}")),
            Err(_) => complain("The window failed. The scan is saved; start the program again."),
        }
    }
    let _unused = working.join();
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// What a window would get once the live view runs.
    pub fn wait_for_window() -> std::sync::mpsc::Receiver<Program> {
        let (window, program) = channel();
        *WAITING.lock().unwrap() = Some(window);
        program
    }

    #[test]
    fn the_search_of_the_window_knows_the_commands() {
        let shared = Arc::new(Shared::new());
        let p = Program { chat: chat::Chat::new(shared.clone(), "no such folder".into()), shared, card: None, scans: "no such folder".into(), away: AtomicBool::new(false) };
        let all = p.commands();
        for (id, asks) in einstar_app::known() {
            let of = all.iter().find(|c| c["id"] == id).unwrap_or_else(|| panic!("there is no {id}"));
            for name in asks {
                assert!(of["params"]["properties"][name].is_object(), "{id} has no {name}");
            }
        }
    }

    #[test]
    fn the_window_gets_what_the_page_gets() {
        let shared = Arc::new(Shared::new());
        let p = Program { chat: chat::Chat::new(shared.clone(), "no such folder".into()), shared, card: None, scans: "no such folder".into(), away: AtomicBool::new(false) };
        p.shared.show(2, 7, (2, 1), vec![1; 6], Value::Null);
        let next = p.next(0);
        assert_eq!((next.pictures.len(), next.pictures[0].view, next.pictures[0].size), (1, 2, [2, 1]));
        assert!(p.shared.lock().viewer_seen.is_some(), "asking keeps the lights on");
        p.shared.lock().viewer_seen = None;
        p.away(true);
        p.next(0);
        assert!(p.shared.lock().viewer_seen.is_none(), "but not when nobody looks");
        assert!(p.next(next.seq).pictures.is_empty());
        assert_eq!(p.send("/range", "200-600", &[]), Ok(()));
        assert_eq!(p.next(0).state["scan"]["range_mm"], json!([200.0, 600.0]));
        assert!(p.send("/range", "600-200", &[]).is_err());
        assert!(p.send("/reboot", "", &[]).is_err());
        assert_eq!(p.file("ply"), Err("no model yet".into()));
        assert!(p.model().is_none() && p.scans().1.is_empty());
    }

    #[test]
    fn a_given_project_reaches_the_window_once() {
        let shared = Arc::new(Shared::new());
        let p = Program { chat: chat::Chat::new(shared.clone(), "no such folder".into()), shared, card: None, scans: "no such folder".into(), away: AtomicBool::new(false) };
        let seq = p.shared.lock().seq;
        assert!(p.given().is_none() && p.send("/given", "C:/a/letter.txt", &[]).is_err() && p.send("/given", "a.escan", &[]).is_err());
        assert_eq!(p.send("/given", "C%3A%5Cmy%20files%5CT%C3%BCr.escan", &[]), Ok(()));
        assert!(p.shared.lock().seq > seq, "which wakes the window");
        assert_eq!((p.given(), p.given()), (Some("C:\\my files\\Tür.escan".into()), None));
        let args = |all: &[&str]| all.iter().map(OsString::from).collect::<Vec<_>>();
        let exe = Path::new("C:/p/einstar.exe");
        assert_eq!(anew(args(&["--app", "--port", "9000"]), exe), args(&["--app", "--port", "9000"]));
        assert_eq!(anew(args(&["--app", "--scans", "D:/s", "D:/a b.escan"]), exe), args(&["--app", "--scans", "D:/s"]));
        let alone = anew(args(&["D:/a.escan"]), exe);
        assert!(alone.len() == 3 && alone[0] == "--scans" && Path::new(&alone[1]) == Path::new("C:/p/scans") && alone[2] == "--app", "{alone:?}");
    }

    #[test]
    fn a_new_scan_begins_as_usual() {
        let shared = Shared::new();
        let mut s = shared.lock();
        // Where nothing was chosen, the finest the window offers; what was chosen counts.
        let detail = |s: &live::State| (s.usual.spacing, s.joining.spacing, s.joining.next_spacing);
        assert_eq!(detail(&s), (0.5, 0.5, 0.5));
        usually(&mut s, &json!({ "range_mm": [0, 1000] }));
        assert_eq!(detail(&s), (0.5, 0.5, 0.5));
        usually(&mut s, &json!({ "detail_mm": 1 }));
        assert_eq!(detail(&s), (1.0, 1.0, 1.0));
        usually(&mut s, &json!({ "detail_mm": 0.5, "range_mm": [200, 600], "points": false, "markers": ["tags-20"] }));
        let now = |s: &live::State| (s.joining.spacing, s.joining.next_spacing, s.joining.range, s.joining.finish.points, s.joining.markers.json());
        let usual = (0.5, 0.5, [200.0, 600.0], false, json!(["tags-20"]));
        assert_eq!(now(&s), usual);
        // Nonsense changes nothing.
        usually(&mut s, &json!({ "detail_mm": 50, "range_mm": [600, 200], "points": "no" }));
        assert_eq!(now(&s), usual);
        // An old scan brings its own and keeps them; the next new one is as usual again.
        (s.joining.frames, s.joining.spacing, s.joining.next_spacing, s.joining.range) = (9, 2.0, 2.0, [0.0, 400.0]);
        usually(&mut s, &json!({ "range_mm": [100, 700] }));
        assert_eq!((s.joining.next_spacing, s.joining.range), (2.0, [0.0, 400.0]));
        s.begin();
        assert_eq!(now(&s), (0.5, 0.5, [100.0, 700.0], false, json!(["tags-20"])));
    }

    #[test]
    fn keeps_the_settings_beside_the_scans() {
        let scans = std::env::temp_dir().join(format!("einstar-kept-{}", std::process::id()));
        let shared = Arc::new(Shared::new());
        let p = Program { chat: chat::Chat::new(shared.clone(), scans.clone()), shared, card: None, scans: scans.clone(), away: AtomicBool::new(false) };
        assert_eq!(p.kept(), Value::Null);
        p.keep(&json!({ "grid": false })).unwrap();
        p.keep(&json!({ "grid": true })).unwrap();
        assert_eq!((p.kept(), p.scans().1.len()), (json!({ "grid": true }), 0));
        std::fs::write(scans.join(KEPT), "{ half").unwrap();
        assert_eq!(p.kept(), Value::Null, "a broken file is none");
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn finds_what_went_wrong() {
        assert_eq!(error(&json!({ "devices": [{ "a": 1 }, { "session": { "live": { "error": "port 1" } } }] })), Some("port 1"));
        assert_eq!(error(&json!({ "devices": [], "stop_errors": [] })), None);
        let session = |off: bool| json!({ "devices": [{ "session": { "live": { "lights_off": off } } }] });
        assert!(lights_on(&session(false)) && !lights_on(&session(true)) && !lights_on(&json!({})));
    }
}
