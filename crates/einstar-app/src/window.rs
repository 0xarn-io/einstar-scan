//! The window: what is where, what can be pressed and what it says.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};

use egui::{pos2, vec2, Align2, Color32, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureId, Ui, ViewportCommand};
use egui_wgpu::{RenderState, WgpuConfiguration, WgpuSetup, WgpuSetupExisting};
use serde_json::{json, Value};
use solidcraft_theme::{TabAccent, Tokens};
use solidcraft_ui_kit::app_bar::{self, Control, Switcher};
use solidcraft_ui_kit::frame::Side;
use solidcraft_ui_kit::ribbon::{self, ButtonSize};
use solidcraft_ui_kit::window_chrome::{self, TitleBar};
use solidcraft_ui_kit::{self as ui_kit, toast, BackingTooltipExt as _, Container, Item, ItemDetail, Menu, Panel, Segments, Slider, StatusTone, Surface, SHELL_GAP};
use solidcraft_window_gpu::runner::{self, App, Frame, RunOptions};

use crate::calibrate::{self, Desk, Press, Room, Step};
use crate::camera::{dot, M4, UPRIGHT, V3};
use crate::cards::{self, CARDS};
use crate::brief::{self, Brief};
use crate::chat::{Chat, Place as Named};
use crate::crop::{self, Crop};
use crate::dfm;
use crate::edit;
use crate::features::{self, Features};
use crate::follow::{follow, loader, others, News};
use crate::measure::Measure;
use crate::pictures::{advice, Mark, Spot};
use crate::sketch::{self, Drawn, Stage};
use crate::scene::{grid_step, Colours, Model, Scene};
use crate::add::{self, Places, Press as Add};
use crate::compare::{Compare, Press as Against};
use crate::status::{scan_title, size, Adding, Ask, Comparing, Do, Look, Status, Workspace, COLOR, DEPTH, LEFT, RIGHT, TAKE_BACK};
use crate::opened::{Opened, Tab};
use crate::packs::{self, Packs};
use crate::tree::{Show, Tree};
use crate::versions::News as Versions;
use crate::view::{Slice, Tool, View};
use crate::panels::{Panels, Which};
use crate::place::{Place, Press as Placing, Shown};
use crate::prefs::{self, Prefs};
use crate::finish::{self, Finish};
use crate::report::{self, Report};
use crate::split;
use crate::start::{self, StartPage};
use crate::tabs::{Tabs, PLACES};
use crate::body::Body;
use crate::navigator::{self, Act, Corner, Navigator};
use crate::spacemouse::{self, Job};
use crate::themes::{in_view, readable};
use crate::ways::{self, Way, Wish};
use crate::{look, make, stickers, Gpu, Host, Lay, Marker};

#[path = "search.rs"]
mod search;
pub use search::known;
use search::Search;

pub const NAME: &str = "Einstar Scan";

/// Around tags the scan knows, and around stickers it knows.
const KNOWN: Color32 = Color32::from_rgb(120, 214, 150);
const KNOWN_STICKER: Color32 = Color32::from_rgb(196, 168, 255);

const BAR: f32 = app_bar::HEIGHT;
const RIBBON: f32 = ribbon::TAB_ROW_HEIGHT + ribbon::GROUP_HEIGHT + 2.0 * ribbon::CARD_INSET;
/// How wide the button for the workspaces is, left of the toolbar.
const SWITCHER: f32 = 88.0;
const STRIP: f32 = 34.0;
/// How far the handle reaches that moves where one looks inside.
const HANDLE: f32 = 15.0;
const PICTURES: [(usize, &str); 4] = [(DEPTH, "Depth"), (COLOR, "Colour"), (LEFT, "Left infrared"), (RIGHT, "Right infrared")];
/// What surfaces can be coloured by.
const COLOURS: [(Colours, &str, &str); 4] =
    [(Colours::Plain, "Plain", "plain"), (Colours::Camera, "Camera colour", "camera"), (Colours::Quality, "Scan quality", "quality"), (Colours::Distance, "Distance (live)", "distance")];
/// Said by the window when it took the box away. It has the mark of something to know.
const BOX_GONE: &str = "The scan stands differently now, so the box round it is gone. Lay a new one";
const DETAILS: [f64; 3] = [0.5, 1.0, 2.0];
const HOLES: [&str; 3] = ["keep", "small", "all"];

/// Held while a file is being written.
pub static WRITING: Mutex<()> = Mutex::new(());

pub fn run(host: Arc<dyn Host>, gpu: Option<Gpu>) -> Result<(), String> {
    look::install();
    solidcraft_theme::set_dark(true);
    let mut wgpu = WgpuConfiguration::default();
    if let Some(Gpu { instance, adapter, device, queue }) = gpu {
        wgpu.wgpu_setup = WgpuSetup::Existing(WgpuSetupExisting { instance, adapter, device, queue });
    }
    let options = RunOptions {
        viewport: window_chrome::viewport(NAME, "einstar-scan", true).with_icon(look::icon()),
        event_loop_builder: Some(Box::new(watch)),
        wgpu,
        renderer: Default::default(),
        transparent: false,
        window_settings: None,
        surface_host: None,
        memory: None,
    };
    runner::run(options, move |created| Box::new(Window::new(host, created.ctx, created.render_state))).map_err(|e| e.to_string())
}

/// Keeps which of Windows' messages may close the window next. Who sent it is not in there.
#[cfg(windows)]
fn watch<T: 'static>(events: &mut winit::event_loop::EventLoopBuilder<T>) {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    /// How Windows' MSG begins.
    #[repr(C)]
    struct Message {
        window: usize,
        number: u32,
        word: usize,
    }
    events.with_msg_hook(|message| {
        // SAFETY: winit hands over a MSG that lives as long as this call.
        let message = unsafe { &*message.cast::<Message>() };
        match (message.number, message.word & 0xfff0) {
            (0x10, _) => *SENDER.lock().unwrap() = Some("by another program"),
            (0x112, 0xf060) => *SENDER.lock().unwrap() = Some("from the taskbar or by another program"),
            _ => {}
        }
        false
    });
}

#[cfg(not(windows))]
fn watch<T: 'static>(_: &mut winit::event_loop::EventLoopBuilder<T>) {}

/// Where the last request to close came from, when a message tells.
static SENDER: Mutex<Option<&str>> = Mutex::new(None);

/// The drawing of the 3D view as the window's own renderer knows it.
struct Drawing {
    render: RenderState,
    scene: Scene,
    shown: Option<(TextureId, [u32; 2])>,
}

/// Why the program is to end.
#[derive(Clone, Copy, PartialEq)]
enum Leave {
    Close,
    /// To look for the scanner again.
    Again,
    /// Only the scan, for a new one or another, though the disk does not take all of it.
    Scan,
}

struct Window {
    host: Arc<dyn Host>,
    news: Receiver<News>,
    ask_model: Option<Sender<()>>,
    /// The same for the scans beside it, and which change of them was asked for last.
    ask_others: Option<Sender<()>>,
    loaded_others: Receiver<(Vec<(Arc<Model>, Lay)>, Option<String>)>,
    others: u64,
    loaded: Receiver<Option<Result<Model, String>>>,
    loading: bool,
    /// The last model could not be shown; when to try again.
    failed: Option<f64>,
    /// Whether the loader still keeps a model in the card's memory.
    held: bool,
    drawing: Option<Drawing>,
    status: Status,
    /// Counts new scans; None until the program first said something.
    start: Option<u64>,
    view: View,
    /// Where that handle was last.
    handle: Option<Pos2>,
    /// And those that move the sides of a box.
    grips: Vec<Pos2>,
    images: [Option<TextureHandle>; 4],
    /// A picture shown big in place of the 3D view.
    big: Option<usize>,
    /// Share of the depth picture that is known, and the distance to the middle of it.
    found: Option<(f64, Option<usize>)>,
    /// Where the pointer is on the depth picture.
    pointed: Option<[f64; 2]>,
    /// News of the last press, until when it is shown, and whether it is bad.
    notice: Option<(String, f64, bool)>,
    /// Said once as soon as there is nothing else to say; until when, once it is seen.
    hint: Option<(String, Option<f64>)>,
    /// The program was to end, and the question whether that is meant is open.
    asking: Option<Leave>,
    /// What was asked for when that question came, done once the scan is left.
    after: Option<Wish>,
    /// The command that is being done, and the work with a file that it or something else began.
    pressed: Option<String>,
    doing: Option<Wish>,
    /// Why something was not done, as it is shown, and what it was.
    missed: Option<(String, Wish)>,
    /// The answer was yes.
    ending: bool,
    /// Since when the window is put away with the program running.
    away: Option<f64>,
    /// The program's own message that was closed.
    closed: Option<String>,
    range: [f64; 2],
    /// The range is being typed or dragged; it is sent when that is done.
    ranging: bool,
    /// The card that has the place of the workspace's own panel. Changed only by `show`.
    card: Option<Task>,
    /// What the panel of the workspace asks in place of what it shows else. Changed only by `ask`.
    question: Option<Question>,
    /// The folder and the scans to open one of.
    chooser: (PathBuf, Vec<(String, u64)>),
    /// The scans of the open project.
    tree: Tree,
    /// What is open, in the title bar.
    opened: Opened,
    /// The stickers and tags on the colour picture.
    marks: Vec<Mark>,
    /// The same in the scanner's space, and where the scanner was in the model's.
    spots: (Vec<Spot>, Option<M4>),
    /// How it was told to close.
    told: Option<String>,
    /// All kinds of stickers and tags there are.
    markers: Vec<Marker>,
    finish: Finish,
    report: Report,
    /// The tab to open as soon as its workspace is there.
    bound: Option<(Workspace, &'static str)>,
    place: Place,
    /// Which kind of tags to print, and the number of the first one on the sheet.
    sheet: Option<usize>,
    first_tag: u64,
    /// What to say about a file that was written; None when that was given up.
    files: (Sender<Result<Option<String>, String>>, Receiver<Result<Option<String>, String>>),
    saving: bool,
    navigator: Navigator,
    mouse3d: spacemouse::Mouse,
    /// The saved scans to add one of, and the places pressed on both.
    to_add: Vec<(String, u64)>,
    places: Places,
    /// Places are to be pressed on the model, as when the last picture was drawn.
    marking: bool,
    make: make::Settings,
    measure: Measure,
    compare: Compare,
    features: Features,
    first: StartPage,
    tabs: Tabs,
    /// The scan and its model the last small picture was made of.
    pictured: Option<(String, u64)>,
    /// The program tells about itself.
    about: bool,
    /// What is new in the versions of it.
    versions: Option<Versions>,
    search: Search,
    /// The panel of the mesh shows the tools that edit it, not how it is made.
    editing: bool,
    tools: edit::Tools,
    /// Where the flat cut was when another card took its place, and in which mesh.
    flat_was: Option<(Option<u64>, Slice)>,
    /// The card for printing was there in the last picture.
    printing: bool,
    print: dfm::Settings,
    /// Brings what is chosen to the graphics card.
    ask_chosen: Option<Sender<()>>,
    chosen: Receiver<edit::Loaded>,
    /// What is wrong with the mesh, as of the version the state told of.
    flaws: (u64, Vec<edit::Flaw>),
    /// The same for small pieces of the points, and how large they are.
    strays: (u64, Vec<([f64; 3], f64)>),
    /// A place the assistant shows, and until when it has a ring around it.
    pointed_out: Option<([f64; 3], f64)>,
    choosing: bool,
    /// The note about an edit that was shown last.
    noted: u64,
    /// When to ask for it again after that failed.
    choose_again: f64,
    desk: Desk,
    room: Room,
    prefs: Prefs,
    chat: Chat,
    /// Something lay over its card.
    covered: bool,
    packs: Packs,
    brief: Brief,
    /// None only while they are drawn.
    panels: Option<Panels>,
    /// The panel of a calibration that runs was closed: whether to stop it is being asked.
    stopping: bool,
    /// How long the last drawings took, while they are shown (F12).
    times: Option<VecDeque<f32>>,
}

impl Window {
    fn new(host: Arc<dyn Host>, ctx: egui::Context, render: Option<RenderState>) -> Self {
        look::fonts(&ctx);
        let mut prefs = Prefs::default();
        prefs.read(host.kept());
        let panels = Panels::new(prefs.panels.as_ref());
        let mut opened = Opened::default();
        opened.read(&prefs.tabs);
        let print = dfm::Settings::kept(prefs.print.as_ref().unwrap_or(&Value::Null));
        prefs.facts.markers = host.markers();
        prefs.facts.folder = host.scans().0.display().to_string();
        prefs.facts.no_files = host.no_files();
        prefs.wear(&ctx);
        let mut first = StartPage::default();
        let packs = Packs::new(host.clone());
        if packs.given.is_some() {
            // That one is wanted now, not the last scan.
            prefs.again = None;
        }
        if prefs.again.is_none() {
            first.show(host.scans().1);
        }
        host.window_opened();
        let drawing = render.map(|render| Drawing { scene: Scene::new(&render.device, &render.queue), render, shown: None });
        let (ask_model, loaded) = match &drawing {
            Some(d) => {
                let (ask, loaded) = loader(host.clone(), ctx.clone(), d.render.device.clone(), d.render.queue.clone());
                (Some(ask), loaded)
            }
            None => (None, channel().1),
        };
        let (ask_chosen, chosen) = match &drawing {
            Some(d) => {
                let (ask, chosen) = edit::loader(host.clone(), ctx.clone(), d.render.device.clone(), d.render.queue.clone());
                (Some(ask), chosen)
            }
            None => (None, channel().1),
        };
        let (ask_others, loaded_others) = match &drawing {
            Some(d) => {
                let (ask, loaded) = others(host.clone(), ctx.clone(), d.render.device.clone(), d.render.queue.clone());
                (Some(ask), loaded)
            }
            None => (None, channel().1),
        };
        Window {
            tools: edit::Tools::new(host.clone(), ctx.clone()),
            features: Features::new(host.clone(), ctx.clone()),
            editing: false,
            flaws: (0, Vec::new()),
            strays: (0, Vec::new()),
            pointed_out: None,
            flat_was: None,
            printing: false,
            print,
            ask_chosen,
            chosen,
            choosing: false,
            choose_again: 0.0,
            noted: 0,
            news: follow(host.clone(), ctx),
            markers: host.markers(),
            tree: Tree::new(host.clone()),
            place: Place::new(host.clone()),
            opened,
            packs,
            brief: Brief::default(),
            host,
            ask_model,
            ask_others,
            loaded_others,
            others: 0,
            loaded,
            loading: false,
            failed: None,
            held: false,
            drawing,
            status: Status::default(),
            start: None,
            view: View::new(),
            handle: None,
            grips: Vec::new(),
            images: [const { None }; 4],
            big: None,
            found: None,
            pointed: None,
            notice: None,
            hint: None,
            asking: None,
            after: None,
            pressed: None,
            doing: None,
            missed: None,
            ending: false,
            away: None,
            closed: None,
            range: [0.0, 1000.0],
            ranging: false,
            card: None,
            question: None,
            chooser: Default::default(),
            marks: Vec::new(),
            spots: (Vec::new(), None),
            told: None,
            finish: Finish::default(),
            report: Report::default(),
            bound: None,
            sheet: None,
            first_tag: 0,
            files: channel(),
            saving: false,
            navigator: Navigator::default(),
            mouse3d: spacemouse::Mouse::default(),
            to_add: Vec::new(),
            places: Places::default(),
            marking: false,
            make: make::Settings::new(),
            measure: Measure::default(),
            compare: Compare::default(),
            desk: Desk::default(),
            room: Room::default(),
            prefs,
            first,
            tabs: Tabs::default(),
            pictured: None,
            about: false,
            versions: None,
            search: Search::default(),
            chat: Chat::default(),
            covered: false,
            panels: Some(panels),
            stopping: false,
            times: None,
        }
    }

    fn send(&mut self, now: f64, path: &str, query: &str) {
        self.send_with(now, path, query, &[]);
    }

    fn send_with(&mut self, now: f64, path: &str, query: &str, body: &[u8]) {
        if ways::leaves(path) && self.asks_first(|| Wish::Send(path.into(), query.into(), body.into())) {
            return;
        }
        // Why the last press did nothing is shown for a while.
        let done = self.host.send(path, query, body);
        if done.is_ok() {
            self.prefs.note(path, query);
        }
        self.notice = done.err().map(|why| (why, now + 5.0, true));
    }

    /// Asks before the open scan is left for what was pressed, when something of it would be lost.
    fn asks_first(&mut self, job: impl FnOnce() -> Wish) -> bool {
        let asks = self.status.loses().is_some();
        if asks {
            (self.asking, self.after) = (Some(Leave::Scan), Some(job()));
        }
        asks
    }

    /// Begins something once more.
    fn again(&mut self, ctx: &egui::Context, job: Wish) {
        let now = ctx.input(|i| i.time);
        match job {
            Wish::Act(what) => self.act(ctx, &what),
            Wish::Send(path, query, body) => self.send_with(now, &path, &query, &body),
            Wish::Steps(steps) => self.tree.run(ctx, steps),
            Wish::Save(what, title) => self.save_file(ctx, what, &title),
            Wish::Open(file, again) => self.open_file(ctx, file, again),
            Wish::Pack { cad, photos } => self.pack(ctx, cad, photos),
        }
    }

    /// The button beside a message.
    fn go(&mut self, ctx: &egui::Context, way: Way) {
        match way {
            Way::Again => if let Some((_, job)) = self.missed.take() {
                self.notice = None;
                self.again(ctx, job);
            },
            Way::Space => windows_page("ms-settings:storagesense"),
            Way::Folder => show_folder(&self.host.scans().0),
            // The usual kind of file may need a mesh.
            Way::Save if !self.saving && !self.command("save").0 => self.act(ctx, "points"),
            Way::Save => self.press(ctx, "save"),
            Way::Exstar => self.press(ctx, "to exstar"),
            Way::Mesh => {
                self.notice = None;
                self.act(ctx, "make mesh");
            }
        }
    }

    fn take_news(&mut self, ctx: &egui::Context, now: f64) {
        loop {
            let news = match self.news.try_recv() {
                Ok(news) => news,
                Err(TryRecvError::Empty) => break,
                // Better no window than one that shows an old state.
                Err(TryRecvError::Disconnected) => panic!("no more news"),
            };
            let status = news.status;
            // A new scan starts with an empty view; with the lights off, the last picture is old.
            if status.phase == "starting" && self.status.phase != "starting" || status.scan.start != self.status.scan.start && !status.some() {
                self.view.restart();
                self.found = None;
                if let Some(d) = &mut self.drawing {
                    d.scene.show(None);
                }
            }
            // So is what the 3D view showed of it.
            if self.status.running() && !status.running() {
                self.view.restart();
                self.found = None;
                if let Some(d) = &mut self.drawing {
                    d.scene.show(None);
                }
            }
            let other = self.start.is_some_and(|s| s != status.scan.start);
            if other {
                self.view.forget();
                self.measure.forget();
                self.features.forget();
            }
            self.start = Some(status.scan.start);
            // What is drawn while another scan is added has colours of its own, and places to press.
            let asked = status.scan.adding.as_ref();
            self.view.tinted = asked.is_some();
            self.view.walls = status.scan.edit.as_ref().is_some_and(|e| e.walls.is_some());
            self.view.even = asked.is_none() && status.workspace == Workspace::Inspection && status.scan.comparing.as_ref().is_some_and(|c| c.shown);
            if asked.is_some_and(|a| a.points) && self.view.tool != Some(Tool::Match) {
                self.view.pick_up(Some(Tool::Match));
            }
            // The reference alone stands where its file has it, perhaps far away.
            let apart = |s: &Status| s.workspace == Workspace::Inspection && s.scan.comparing.as_ref().is_some_and(|c| c.shown && c.look == Look::Reference);
            if apart(&status) != apart(&self.status) {
                self.view.changed();
            }
            self.compare.follow(self.status.scan.comparing.as_ref(), status.scan.comparing.as_ref());
            let was = self.status.scan.adding.as_ref();
            let name = |s: &Status| s.scan.saved.as_ref().map(|s| s.0.clone());
            // Done, or left. When the program was sure it asked nothing, and there is another scan.
            if asked.is_none() && (was.is_some() || name(&status) != name(&self.status)) {
                self.places = Places::default();
                if self.card == Some(Task::Add) {
                    self.card = None;
                }
            }
            // Nor do places count for another pair of scans.
            if asked.is_some() && (asked.map(|a| &a.other) != was.map(|a| &a.other) || status.scan.start != self.status.scan.start) {
                self.places = Places::default();
            }
            // The two scans stand in spaces of their own; the ways are all in the same one.
            let drawn = |a: Option<&Adding>| a.map(|a| (a.points, if a.points { a.look } else { 0 }));
            if drawn(asked) != drawn(was) {
                self.view.changed();
            }
            self.tabs.follow(&self.status, &status, self.editing);
            // What belongs to one workspace does not go along to the other.
            if status.workspace != self.status.workspace {
                let adding = asked.is_some();
                // What is being looked for goes on, and comes with its own card.
                if self.card == Some(Task::Add) {
                    self.card = None;
                }
                // Finish goes from one to the other by itself.
                if !(self.card == Some(Task::Finish) && self.finish.runs()) {
                    // Setup shows its card again when one comes back to it.
                    let list = status.scanning() && self.tabs.now(Workspace::Scanning) == "setup" && !self.markers.is_empty();
                    self.show(list.then_some(Task::Markers));
                }
                self.leave_editing();
                if !adding {
                    // Measuring is what one goes to Inspection for.
                    self.view.pick_up(Some(Tool::Measure).filter(|_| status.workspace == Workspace::Inspection && self.tabs.now(Workspace::Inspection) != "compare"));
                }
                self.big = None;
            } else if other && asked.is_none() && status.workspace == Workspace::Inspection && self.tabs.now(Workspace::Inspection) != "compare" {
                self.view.pick_up(Some(Tool::Measure));
            }
            // What is drawn then is not the scan, and must not be cut.
            if (asked.is_some() || status.finished()) && self.view.tool == Some(Tool::Cut) {
                self.view.pick_up(None);
            }
            // The first one tells what the program does by itself; then it is asked for what was
            // set the last time.
            let first = !self.prefs.started();
            let asks = self.prefs.follow(&status);
            for (path, query) in asks.sent {
                // What cannot be set now is no news.
                let _unused = self.host.send(path, &query, &[]);
            }
            if let Some(usual) = asks.usual {
                self.host.usual(&usual);
            }
            let made = |s: &Status| (s.scan.start, s.scan.mesh.is_some(), s.scan.make.clone());
            if let Some(make) = status.scan.make.as_ref().filter(|_| first || made(&self.status) != made(&status)) {
                self.make.clone_from(if status.scan.mesh.is_some() { make } else { self.prefs.mesh() });
            }
            if self.view.table != status.scan.table {
                (self.view.table, self.view.dirty) = (status.scan.table, true);
            }
            if status.scan.range != self.status.scan.range && !self.ranging {
                self.range = status.scan.range;
            }
            for (k, image) in news.images.into_iter().enumerate() {
                // What was seen before the lights went off must not pass for what is there now.
                if !status.shows(k) {
                    self.images[k] = None;
                    continue;
                }
                let Some(image) = image else { continue };
                match &mut self.images[k] {
                    Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                    none => *none = Some(ctx.load_texture(format!("picture {k}"), image, egui::TextureOptions::LINEAR)),
                }
            }
            if let Some(marks) = news.marks {
                self.marks = marks;
                self.spots = (news.spots, news.place);
            }
            if !status.running() {
                self.marks.clear();
                self.spots.0.clear();
            }
            if let Some(seen) = news.depth.filter(|_| status.shows(DEPTH)) {
                self.found = Some((seen.found, seen.middle));
                if let Some(depth) = seen.depth {
                    if let Some(d) = &mut self.drawing {
                        d.scene.show(Some(&depth));
                    }
                    self.view.show(depth);
                }
            }
            self.view.dirty |= status.scan.on != self.status.scan.on || status.phase != self.status.phase || status.scan.range != self.status.scan.range;
            self.view.join(status.some() || status.scan.beside > 0 && !status.running());
            if status.scan.start != self.status.scan.start {
                self.pointed_out = None;
            }
            // What was asked for before this window was there does not count any more.
            if !first && status.ask.count > self.status.ask.count {
                self.view.look(&status.ask, now);
                self.pointed_out = status.ask.centre.map(|at| (at, now + POINTED));
            }
            // Once for each: the rows in the tree look as if they were shown.
            if let Some((name, why)) = status.scan.left_out.iter().find(|t| !self.status.scan.left_out.contains(t)) {
                self.notice = Some((format!("\u{201c}{}\u{201d} is not shown beside the open scan. {why}", self.tree.title(name)), now + 10.0, true));
            }
            self.take_desk(news.desk);
            if let Some(chat) = news.chat {
                let first = !self.chat.there;
                // First how the scan stands now: what the agent says in the same news is said of that.
                self.chat.follow(&status);
                self.chat.take(&chat);
                if let Some(panels) = self.panels.as_mut().filter(|_| first && self.chat.there) {
                    panels.set_width(Which::Assistant, self.chat.width);
                }
            }
            self.status = status;
            if !self.status.running() {
                self.big = None;
            }
        }
        // The model grows in the program; fetch it when there is a newer one.
        while let Ok(result) = self.loaded.try_recv() {
            self.loading = false;
            self.held = result.as_ref().is_some_and(|r| !r.as_ref().is_ok_and(Model::is_empty));
            match result {
                Some(Ok(model)) if self.status.scan.model.is_some() => {
                    self.failed = None;
                    self.set_model(Some(Arc::new(model)), now);
                }
                Some(Err(why)) => {
                    // The second time in a row, the old one makes room and is no longer taken for the new one.
                    if self.failed.is_some() {
                        self.set_model(None, now);
                    }
                    self.failed = Some(now + 10.0);
                    self.notice = Some((why, now + 10.0, true));
                }
                _ => {}
            }
        }
        if self.others != self.status.scan.others && self.ask_others.as_ref().is_some_and(|ask| ask.send(()).is_ok()) {
            self.others = self.status.scan.others;
        }
        while let Ok((models, trouble)) = self.loaded_others.try_recv() {
            if let Some(d) = &mut self.drawing {
                d.scene.beside(models);
                self.view.show_beside(d.scene.bounds_beside(), now);
            }
            if let Some(why) = trouble {
                self.notice = Some((why, now + 10.0, true));
            }
        }
        let have = self.shown_version();
        if have.is_some() && have == self.status.scan.model.map(|m| m.version) {
            self.view.arrived(now);
        }
        match self.status.scan.model.filter(|m| m.corners > 0) {
            None if have.is_some() => self.set_model(None, now),
            // The loader finds that there is none and lets go of the last one.
            None if self.held && !self.loading => {
                self.loading = self.ask_model.as_ref().is_some_and(|ask| ask.send(()).is_ok());
            }
            Some(m) if have != Some(m.version) && self.failed.is_none_or(|again| now >= again) && !self.loading => {
                self.loading = self.ask_model.as_ref().is_some_and(|ask| ask.send(()).is_ok());
            }
            _ => {}
        }
        self.take_chosen(now);
        while let Ok(file) = self.compare.chosen.1.try_recv() {
            let with = self.compare.open(&file);
            self.compare.file = Some(file);
            self.send_with(now, "/compare/open", "", with.to_string().as_bytes());
        }
        while let Ok(result) = self.files.1.try_recv() {
            self.saving = false;
            self.notice = match result {
                Ok(told) => told.map(|told| (told, now + 6.0, false)),
                Err(why) => {
                    // Long enough to read it and to press what is beside it.
                    // What is unpacked already needs no second copy.
                    self.missed = self.doing.take().filter(|_| !why.contains("but was not opened")).map(|job| (why.clone(), job));
                    Some((why, now + if self.missed.is_some() { 60.0 } else { 10.0 }, true))
                }
            };
            self.doing = None;
        }
    }

    /// Keeps what is chosen of the mesh as the program has it.
    fn take_chosen(&mut self, now: f64) {
        while let Ok(why) = self.tools.refused.try_recv() {
            // That one was asked for.
            let bad = !why.starts_with(edit::STOPPED);
            self.notice = Some((why, now + 5.0, bad));
        }
        let note = self.status.scan.edit.as_ref().and_then(|e| e.note.clone());
        if let Some((version, text)) = note && version != self.noted {
            (self.noted, self.notice) = (version, Some((text, now + 12.0, false)));
        }
        while let Ok(result) = self.chosen.try_recv() {
            self.choosing = false;
            let picked = match result {
                Some(Err(why)) => {
                    self.notice = Some((why, now + 10.0, true));
                    self.choose_again = now + 10.0;
                    None
                }
                other => other.and_then(Result::ok),
            };
            if let Some(d) = &mut self.drawing {
                (d.scene.picked, self.view.dirty) = (picked, true);
            }
        }
        let Some(d) = &mut self.drawing else { return };
        let edit = self.status.scan.edit.as_ref();
        if edit.is_none() && d.scene.picked.take().is_some() {
            self.view.dirty = true;
        }
        // Until something is done to the mesh there is nothing to ask for.
        if let Some(e) = edit && !self.choosing && now >= self.choose_again && d.scene.picked.as_ref().map_or(0, |p| p.version) < e.version {
            self.choosing = self.ask_chosen.as_ref().is_some_and(|ask| ask.send(()).is_ok());
        }
        let version = self.status.scan.edit.as_ref().and_then(|e| e.problems.as_ref()).map_or(0, |p| p.version);
        if self.flaws.0 != version {
            self.flaws = (version, if version == 0 { Vec::new() } else { edit::Flaw::list(&self.host.problems()) });
        }
        let version = self.status.scan.stray.as_ref().map_or(0, |f| f.version);
        if self.strays.0 != version {
            self.strays = (version, if version == 0 { Vec::new() } else { edit::Stray::places(&self.host.stray()) });
        }
        // Without its mesh the card has nothing to work on.
        if self.editing && !self.status.scan.mesh.as_ref().is_some_and(|m| m.current) {
            self.leave_editing();
        }
    }

    /// The tools that edit the mesh come up, whatever was there before, and one of them is in hand.
    fn begin_editing(&mut self, now: f64) {
        self.show(None);
        self.tabs.open(Workspace::Processing, "mesh");
        self.bring_up(Which::Process);
        if !std::mem::replace(&mut self.editing, true) {
            self.view.pick_up(self.tools.in_hand());
        }
        if self.status.scan.mesh.as_ref().is_some_and(|m| !m.shown) {
            self.send(now, "/result", "mesh");
        }
    }

    /// Takes a tool for the mesh in hand, which shows its card.
    fn take(&mut self, id: &str, now: f64) {
        self.tools.hold(id);
        self.begin_editing(now);
        self.view.pick_up(self.tools.in_hand());
    }

    /// The panel of the mesh shows again how it is made, and the tools are put away.
    fn leave_editing(&mut self) {
        self.editing = false;
        self.tools.begun = None;
        self.tools.forget();
        if self.view.tool.is_some_and(Tool::chooses) {
            self.view.pick_up(None);
        }
    }

    /// Whether the steps of the mesh are what Undo means now.
    fn edited(&self) -> bool {
        let s = &self.status.scan;
        self.editing || s.mesh.as_ref().is_some_and(|m| m.current && m.shown) && s.edit.as_ref().is_some_and(|e| e.done + e.undone > 0)
    }

    fn take_desk(&mut self, desk: Desk) {
        match (&self.desk.guide, &desk.guide) {
            (Some(was), Some(is)) if is.taken > was.taken => calibrate::beep(false),
            // The last picture ends it all at once.
            (Some(_), None) if desk.step == Step::Work => calibrate::beep(true),
            (None, Some(_)) => (self.room, self.big) = (Room::default(), None),
            _ => {}
        }
        // An agent or the web page may have begun it.
        if desk.busy() && !self.desk.busy() {
            self.show(Some(Task::Calibrate));
        }
        self.desk = desk;
    }

    /// What ends when the program does.
    fn stake(&self) -> Vec<String> {
        let mut all = self.status.at_stake(self.host.shared());
        if self.desk.busy() {
            all.insert(0, "The calibration is not finished. Its pictures will be lost.".into());
        }
        all
    }

    fn shown_version(&self) -> Option<u64> {
        self.drawing.as_ref().and_then(|d| d.scene.model.as_ref()).map(|m| m.version)
    }

    fn set_model(&mut self, model: Option<Arc<Model>>, now: f64) {
        if let Some(d) = &mut self.drawing {
            d.scene.model = model.clone();
        }
        self.view.set_model(model, now);
    }

    fn scan_name(&self) -> String {
        self.status.scan.saved.as_ref().map_or("scan".into(), |s| s.0.replace('/', " - "))
    }

    /// Asks where to, then writes the model there. On a thread, as a big model takes seconds.
    fn save(&mut self, ctx: &egui::Context, kind: &'static str) {
        let host = self.host.clone();
        // What is meant now, though another workspace may be open by the time the dialog closes.
        let what = kind;
        let kind = if kind == "points" { "ply" } else { kind };
        self.store(ctx, self.scan_name(), kind, "", move |path| host.file(what).and_then(|data| write(path, &data).map_err(|e| ways::unwritten(path, &e))));
        // Also from a card.
        self.doing = Some(Wish::Act(what.into()));
    }

    /// Has the model saved into the folder exports and opened in SolidCraft. On a thread, as a
    /// big model takes seconds.
    fn to_solidcraft(&mut self, ctx: &egui::Context) {
        self.works(None);
        self.notice = Some(("Saving for SolidCraft…".into(), ctx.input(|i| i.time) + 60.0, false));
        let (host, out, ctx) = (self.host.clone(), self.files.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _writing = WRITING.lock();
            let done = host.ask("model.to_solidcraft", &serde_json::json!({}));
            let _unused = out.send(done.map(|told| Some(format!("Saved {} and passed it to SolidCraft", told["file"].as_str().unwrap_or("the file")))));
            ctx.request_repaint();
        });
    }

    fn open_scan(&self) -> Option<String> {
        let s = &self.status.scan;
        s.saved.as_ref().map(|(name, _)| name.clone()).or(s.project.clone())
    }

    /// Asks what the part is for before it is packed.
    fn ask_brief(&mut self, ctx: &egui::Context) {
        self.brief.follow(self.open_scan());
        if let Some(text) = self.chat.to_pack.take() {
            self.brief.ask_with(self.open_scan(), text);
        }
        if let Some(done) = self.chat.described.take().filter(|_| self.brief.asks()) {
            self.brief.take(done);
        }
        let packs = self.brief.question(ctx, self.command("pack").0, &self.chat.help());
        let (host, notice, now) = (self.host.clone(), &mut self.notice, ctx.input(|i| i.time));
        let mut tell = |what: &str, with: Value| tell(&*host, notice, now, what, with);
        let wish = self.brief.wish.take();
        if !self.brief.asks() || wish == Some(brief::Wish::Stop) {
            // Nobody waits for it any more.
            self.chat.leave_description(&mut tell);
        } else {
            self.chat.look(&mut tell);
            if wish == Some(brief::Wish::Write) {
                self.chat.view = self.view.seen();
                self.chat.describe(self.brief.typed(), &mut tell);
            }
        }
        if let Some((cad, photos)) = packs {
            self.pack(ctx, cad, photos);
        }
    }

    /// Has a folder made that an agent can be handed, or one that builds the part again in CAD,
    /// and shows it.
    fn pack(&mut self, ctx: &egui::Context, cad: bool, photos: bool) {
        self.works(Some(Wish::Pack { cad, photos }));
        self.notice = Some(("Packing. This can take a minute…".into(), ctx.input(|i| i.time) + 120.0, false));
        let (host, out, ctx) = (self.host.clone(), self.files.0.clone(), ctx.clone());
        let with = json!({ "for": if cad { "cad" } else { "agent" }, "photos": if photos { "cropped" } else { "none" }, "about": self.brief.text() });
        std::thread::spawn(move || {
            let _writing = WRITING.lock();
            let done = host.ask("model.pack", &with);
            let _unused = out.send(done.map(|told| {
                let folder = told["folder"].as_str().unwrap_or_default();
                show_folder(Path::new(folder));
                let none = || told["notes"].as_array()?.iter().filter_map(Value::as_str).find(|n| n.starts_with("There are no photos"));
                let look = if told["photos"].as_u64().unwrap_or(0) > 0 { "Look through its photos first: they can show what stood behind the object" } else { none().filter(|_| photos).unwrap_or_default() };
                Some(format!("Packed in {folder}. {look}").trim_end().into())
            }));
            ctx.request_repaint();
        });
    }

    /// Saves a sheet of tags for printing.
    fn print_board(&mut self, ctx: &egui::Context) {
        let host = self.host.clone();
        self.store(ctx, "calibration sheet".into(), "pdf", ". Print it at 100 % and lay it flat", move |path| write(path, &host.board_sheet()).map_err(|e| ways::unwritten(path, &e)));
    }

    fn save_tags(&mut self, ctx: &egui::Context, id: &str, size: f64) {
        let (host, first) = (self.host.clone(), self.first_tag);
        let more = if self.status.scan.markers.iter().any(|m| m == id) { ". Print it at 100 %" } else { ". Print it at 100 %, and tick this kind here so that it is looked for" };
        self.store(ctx, format!("tags {size} mm from {first}"), "pdf", more, move |path| host.tag_sheet(size, first, path));
    }

    /// Work with a file begins beside the window; without a `job` it is what was pressed.
    fn works(&mut self, job: Option<Wish>) {
        self.saving = true;
        self.doing = job.or_else(|| self.pressed.clone().map(Wish::Act));
    }

    /// Asks where to, then has the file written there. `more` is said when that is done.
    fn store(&mut self, ctx: &egui::Context, name: String, kind: &'static str, more: &'static str, work: impl FnOnce(&Path) -> Result<(), String> + Send + 'static) {
        self.store_as(ctx, name, &[kind], more, work);
    }

    /// The same where one of several kinds of files can be chosen.
    fn store_as(&mut self, ctx: &egui::Context, name: String, kinds: &[&'static str], more: &'static str, work: impl FnOnce(&Path) -> Result<(), String> + Send + 'static) {
        let kinds = kinds.to_vec();
        self.works(None);
        let (out, ctx) = (self.files.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let ask = rfd::FileDialog::new().set_file_name(format!("{name}.{}", kinds[0]));
            let ask = kinds.iter().fold(ask, |ask, kind| ask.add_filter(kind.to_uppercase(), &[kind]));
            let result = match ask.save_file() {
                Some(path) => {
                    let _writing = WRITING.lock();
                    work(&path).map(|()| Some(format!("Saved {}{more}", path.display())))
                }
                None => Ok(None),
            };
            let _unused = out.send(result);
            ctx.request_repaint();
        });
    }

    /// Asks which project of EXStar, or where a new one is to go, then has the program do it.
    fn exstar(&mut self, ctx: &egui::Context, what: &'static str) {
        if ways::leaves(what) && self.asks_first(|| Wish::Act(if what == "/exstar/open" { "from exstar" } else { "show exstar" }.into())) {
            return;
        }
        self.works(None);
        self.hide(Task::Open);
        let name = self.status.scan.saved.as_ref().map_or("scan".into(), |s| s.0.replace('/', " - "));
        let (host, out, ctx) = (self.host.clone(), self.files.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let ask = rfd::FileDialog::new();
            // The project becomes a new folder of the name that is typed.
            let path = match what {
                "/exstar/save" => ask.set_title("Save as a new EXStar project").set_file_name(name).save_file(),
                _ => ask.set_title("Choose the file of an EXStar project").add_filter("EXStar project", &["sln_E10_ir"]).pick_file(),
            };
            let result = path.map_or(Ok(()), |path| host.send(what, &escaped_path(&path), &[]));
            let _unused = out.send(result.map(|()| None));
            ctx.request_repaint();
        });
    }

    /// What "Save project as" saves, as the command takes it, and how people call it.
    fn whole_thing(&self) -> Option<(Value, String)> {
        let s = &self.status.scan;
        if let Some(name) = &s.project {
            let there = self.tree.projects().iter().any(|p| p.name == *name && !p.scans.is_empty());
            return there.then(|| (json!({ "project": name }), self.tree.called(&Tab::Project(name.clone()))));
        }
        s.saved.as_ref().map(|(name, _)| (json!({ "scan": name }), self.tree.title(name)))
    }

    /// How that is called.
    fn save_file_label(&self) -> &'static str {
        if self.status.scan.project.is_some() || self.status.scan.saved.is_none() { "Save project as…" } else { "Save scan as a file…" }
    }

    fn save_file(&mut self, ctx: &egui::Context, what: Value, title: &str) {
        self.works(Some(Wish::Save(what.clone(), title.into())));
        self.packs.save(ctx, &self.files.0, what, title);
    }

    fn open_file(&mut self, ctx: &egui::Context, file: Option<PathBuf>, again: Option<bool>) {
        if self.asks_first(|| Wish::Open(file.clone(), again)) {
            return;
        }
        self.works(Some(Wish::Open(file.clone(), again)));
        self.packs.open(ctx, &self.files.0, file, again);
    }

    /// Project files that were dropped on the window, given to the program or asked about.
    fn take_files(&mut self, ctx: &egui::Context, now: f64) {
        self.ask_brief(ctx);
        if let Some((file, again)) = self.packs.question(ctx) {
            self.open_file(ctx, Some(file), Some(again));
        }
        if let Some(file) = Packs::dropped(ctx) {
            match self.command("open file") {
                (true, _) => self.open_file(ctx, Some(file), None),
                (false, why) => self.notice = Some((why.into(), now + 6.0, true)),
            }
        }
        // One given while there is work waits for its end.
        if let Some(file) = self.host.given() {
            if !self.command("open file").0 {
                self.notice = Some(("The project opens as soon as the work here is done".into(), now + 6.0, false));
            }
            self.packs.given = Some(file);
        }
        if self.packs.given.is_some() && self.prefs.started() && !self.packs.asks() {
            if let Some(why) = &self.status.scan.unavailable {
                // It would wait for ever.
                self.notice = Some((format!("The project was not opened, which needs a graphics card: {why}"), now + 12.0, true));
                self.packs.given = None;
            } else if self.command("open file").0 {
                let file = self.packs.given.take();
                self.open_file(ctx, file, None);
            }
        }
    }

    /// Leaves the page one begins with for something that was pressed. True if that is there
    /// already, and a press would close or stop it.
    fn leave_first(&mut self, what: &str) -> bool {
        self.first.open = false;
        self.hide(Task::Open);
        match what {
            "add" => self.shows(Task::Add),
            "calibrate" => {
                if !self.desk.busy() {
                    self.hide(Task::Calibrate);
                }
                self.desk.busy()
            }
            _ => false,
        }
    }

    fn act(&mut self, ctx: &egui::Context, what: &str) {
        let before = self.pressed.replace(what.into());
        self.does(ctx, what);
        self.pressed = before;
    }

    fn does(&mut self, ctx: &egui::Context, what: &str) {
        let now = ctx.input(|i| i.time);
        // These show something where the page one begins with is.
        if self.first.open && ["open", "new", "fresh", "start", "scan", "from exstar", "show exstar", "processing", "inspection", "show compare", "add", "place", "settle", "join all", "undo places", "cut", "measure", "calibrate", "refine", "back", "uncut"].contains(&what) && self.leave_first(what) {
            return;
        }
        // A press closes its own card only if that is the one that is seen, not one under another.
        let was = self.task();
        // Another card takes its place.
        if matches!(what, "open file") {
            self.open_file(ctx, None, None);
            return;
        }
        if matches!(what, "scan" | "show points") {
            self.leave_editing();
        }
        if matches!(what, "new" | "fresh" | "place" | "refine") {
            self.hide(Task::Position);
            self.hide(Task::Axes);
        }
        match what {
            "centre" => self.place.run(ctx, ("scan.centre", json!({}))),
            "square" => self.place.run(ctx, ("scan.square", json!({}))),
            "position reset" => self.place.run(ctx, ("scan.position_reset", json!({}))),
            "axes" if was == Some(Task::Axes) => self.show(None),
            "axes" => {
                self.show(Some(Task::Axes));
                if self.shows(Task::Axes) {
                    self.place.press = Placing::Axes;
                    self.view.pick_up(Some(Tool::Zero));
                }
            }
            "position" => self.show(Some(Task::Position).filter(|t| was != Some(*t))),
            "start" if !self.status.scanner => match self.stake().is_empty() {
                true => self.host.again(),
                false => self.asking = Some(Leave::Again),
            },
            "start" => self.send(now, if self.status.running() { "/stop" } else { "/start" }, ""),
            "scan" => {
                self.show(None);
                self.send(now, "/scan", if self.status.scan.on { "off" } else { "on" });
            }
            "new" | "fresh" if self.status.loses().is_some() => (self.asking, self.after) = (Some(Leave::Scan), None),
            "new" => self.send(now, "/scan", "new"),
            "gaps" => self.send(now, "/check", if self.status.scan.checking { "off" } else { "on" }),
            "back" => self.send(now, "/back", &TAKE_BACK.to_string()),
            "refine" => self.send(now, "/refine", ""),
            "uncut" => self.send(now, "/uncut", ""),
            "preferences" => self.prefs.toggle(&self.status),
            "about" => self.about = true,
            "news" => {
                self.versions = Some(Versions::open(&self.status.version, self.prefs.news.as_deref()));
                // Read from now on.
                if !self.status.version.is_empty() {
                    self.prefs.news = Some(self.status.version.clone());
                }
            }
            "keys" => self.prefs.open_page(&self.status, "prefs:page:Keys"),
            "first" => {
                // A press on the page is none on the view under it.
                self.view.pick_up(None);
                self.first.show(self.host.scans().1);
            }
            "fresh" if self.command("new").0 => self.send(now, "/scan", "new"),
            "open" => {
                self.chooser = self.host.scans();
                self.show(Some(Task::Open).filter(|t| was != Some(*t)));
            }
            "scanning" | "processing" | "inspection" => self.send(now, "/workspace", what),
            // EXStar's model is the only thing there is.
            "show mesh" | "show points" if self.status.shown() => {}
            "show points" => self.send(now, "/result", if self.status.scan.points { "points" } else { "surface" }),
            // Where there is none of the scan as it is now, one goes to make it.
            "show mesh" if self.status.scan.mesh.as_ref().is_some_and(|m| m.current) => self.send(now, "/result", "mesh"),
            "show mesh" => {
                self.tabs.open(Workspace::Processing, "mesh");
                self.send(now, "/workspace", "processing");
            }
            "finish" => self.show(Some(Task::Finish).filter(|t| was != Some(*t))),
            "report" => self.show(Some(Task::Report).filter(|t| was != Some(*t))),
            "stray" | "noise" if was.is_none() && self.status.scan.stray.as_ref().is_some_and(|f| f.noise == (what == "noise")) => self.tools.hide_stray(),
            "stray" | "noise" => {
                // What was found is told, and deleted, in the panel Points: no other may stand in its place.
                // A box waits until the marks are gone.
                self.leave_editing();
                self.show(None);
                self.bring_up(Which::Process);
                if what == "stray" { self.tools.find_stray() } else { self.tools.find_noise(self.status.scan.spacing / 2.0) }
            }
            "box" | "below" => {
                let below = what == "below";
                let same = self.still_right(below, self.level());
                // As it was when the button was pressed: a card over it may have been closed just now.
                if same && self.view.boxing {
                    self.view.crop = None;
                } else {
                    self.view.pick_up(None);
                    // Its card has the button that cuts: nothing may lie over it, and its panel must be there.
                    self.show(None);
                    self.leave_editing();
                    self.bring_up(Which::Process);
                    self.tabs.open(Workspace::Processing, "points");
                    // Nor Delete for marked points in its place.
                    if self.status.scan.stray.is_some() {
                        self.tools.hide_stray();
                    }
                    // One that waited is as it was left.
                    if !same {
                        match Crop::begin(&*self.host, below, self.level()) {
                            Ok(crop) => self.view.crop = Some(crop),
                            Err(why) => self.notice = Some((why, now + 8.0, true)),
                        }
                    }
                }
                self.view.dirty = true;
            }
            "table" => self.send(now, "/table", if self.status.scan.no_table { "keep" } else { "remove" }),
            "ticks" => {
                self.show(Some(Task::Markers));
                self.tabs.open(Workspace::Scanning, "setup");
            }
            // The outline is drawn there.
            "across x" | "across y" | "across z" => {
                // Under another card it is not seen, and a press is to show it.
                let there = self.measure.axis().is_some_and(|k| what.ends_with(["x", "y", "z"][k]));
                if was.is_none() || !there {
                    self.measure.across(what);
                }
                self.show(None);
                self.bring_up(Which::Measure);
            }
            "save cut" => self.save_cut(ctx),
            "fit plane" | "fit cylinder" | "fit sphere" | "fit cone" => {
                let kind = features::KINDS.iter().position(|k| what.ends_with(k.0)).unwrap_or(0);
                // Under another card it does nothing, and a press is to begin it.
                let same = was.is_none() && self.view.tool == Some(Tool::Fit) && self.features.kind == kind;
                self.features.kind = kind;
                self.view.pick_up(Some(Tool::Fit).filter(|_| !same));
                // What is found is told there.
                if !same {
                    self.show(None);
                    self.bring_up(Which::Measure);
                }
            }
            "find shapes" => {
                self.features.find();
                self.show(None);
                self.bring_up(Which::Measure);
            }
            _ if features::DATUMS.iter().any(|d| d.0 == what) => {
                let now = self.status.scan.inspect.clone().unwrap_or_default();
                self.features.press_datums(what, &now);
                self.bring_up(Which::Measure);
            }
            "save part" => {
                let host = self.host.clone();
                self.store_as(ctx, format!("{} part", self.scan_name()), &split::KINDS, "", move |path| split::save(&*host, path));
            }
            "keep part" => self.tools.send(edit::Press::Rework(("/edit/keep", json!({})))),
            "save table" | "save table pdf" => {
                let host = self.host.clone();
                let format = if what == "save table" { "csv" } else { "pdf" };
                // The file dialog has asked already whether a file may be replaced.
                self.store(ctx, format!("{} dimensions", self.scan_name()), format, "", move |path| host.ask("dimension.export", &json!({ "format": format, "path": path, "overwrite": true })).map(|_| ()));
            }
            "navigator" => self.prefs.open_page(&self.status, "prefs:page:Navigation"),
            "reset panels" => {
                if let Some(panels) = &mut self.panels {
                    panels.reset();
                }
            }
            "panel project" | "panel own" | "panel pictures" => {
                let which = match what {
                    "panel project" => Which::Project,
                    "panel pictures" => Which::Pictures,
                    _ => self.own(),
                };
                if let Some(panels) = &mut self.panels {
                    panels.set_open(which, !panels.is_open(which));
                }
            }
            "view home" | "view fit" => {
                self.big = None;
                if what == "view fit" { self.view.fit(now) } else { self.view.home(now) }
            }
            "view top" | "view front" | "view side" => {
                self.big = None;
                let from = match what {
                    "view top" => [0.0, 0.0, 1.0],
                    "view front" => [0.0, -1.0, 0.0],
                    _ => [1.0, 0.0, 0.0],
                };
                self.view.snap(from, true, now);
            }
            "grid" => self.prefs.flip_grid(),
            "parallel" => self.prefs.flip_parallel(),
            "missing" => self.prefs.flip_lacking(),
            "inside x" | "inside y" | "inside z" => {
                self.big = None;
                self.view.look_inside(["inside x", "inside y", "inside z"].iter().position(|id| *id == what).unwrap_or(2));
            }
            "inside other" => self.view.other_side(),
            _ if what.starts_with("background ") => {
                if let Ok(k) = what["background ".len()..].parse::<usize>() {
                    *self.prefs.background() = k.min(2);
                }
            }
            "print board" => self.print_board(ctx),
            _ if what.starts_with("print ") => {
                let found = stickers::tags(&self.markers).find(|t| what["print ".len()..] == *t.0).map(|t| (t.0.to_string(), t.2));
                if let Some((id, size)) = found {
                    self.save_tags(ctx, &id, size);
                }
            }
            "view held" if self.matching() => {}
            "view held" => {
                self.big = None;
                if self.view.held { self.view.home(now) } else { self.view.hold(true) }
            }
            _ if what.starts_with("colour ") => {
                if let Some(c) = COLOURS.iter().find(|c| what.ends_with(c.2)) {
                    (self.view.colours, self.view.dirty) = (c.0, true);
                }
            }
            "make mesh" => {
                self.leave_editing();
                // Whoever presses Make Mesh wants the new mesh, and the edits of the old one go with it as the rest
                // of it does: no question, and no refusal that leaves no way on. Only where the edits could
                // not even be read does the card ask first, as opening the scan again may bring them back.
                if self.status.scan.unread.is_some() {
                    // Only the card's own button says yes: a double press must not.
                    // Nothing may lie over the question.
                    self.show(None);
                    self.ask(Some(Question::Losing));
                    self.bring_up(Which::Process);
                    self.tabs.open(Workspace::Processing, "mesh");
                    return;
                }
                self.show(None);
                self.bring_up(Which::Process);
                self.make_mesh(now, true);
            }
            "find" => {
                // The marks stay while other tools are in hand. Only a second press hides them.
                let (again, marked) = (self.editing && self.tools.card == what, self.status.scan.edit.as_ref().is_some_and(|e| e.problems.is_some()));
                self.take(what, now);
                if again || !marked {
                    self.tools.send(edit::Press::Find(!marked));
                }
            }
            "erase" => {
                self.begin_editing(now);
                self.tools.send(edit::Press::Erase);
            }
            "mesh undo" => self.tools.send(edit::Press::Undo),
            "mesh redo" => self.tools.send(edit::Press::Redo),
            "mesh delete" => self.tools.send(edit::Press::Delete),
            "dfm walls" => {
                let on = self.status.scan.edit.as_ref().is_some_and(|e| e.walls.is_some());
                let (path, body) = if on { ("/edit/walls", serde_json::json!({ "on": false })) } else { self.print.ask(dfm::Press::Walls, self.ways()) };
                self.tools.ask(path, body, 0);
            }
            "dfm flat" => {
                let ends = was.is_none() && self.question == Some(Question::Flat);
                // Its card has the button that cuts: nothing may lie over it.
                self.show(None);
                if ends {
                    self.flat_was = None;
                } else {
                    self.ask(Some(Question::Flat));
                    self.bring_up(Which::Process);
                }
            }
            "dfm make" | "dfm check" => {
                self.show(None);
                self.bring_up(Which::Process);
                self.print(if what == "dfm make" { dfm::Press::Make } else { dfm::Press::Check });
            }
            "dfm 3mf" | "dfm stl" => {
                let kind = if what == "dfm 3mf" { "3mf" } else { "stl" };
                match self.before_printing() {
                    None => self.save(ctx, kind),
                    Some(_) => {
                        self.show(None);
                        self.ask(Some(Question::Unfit(kind)));
                        self.bring_up(Which::Process);
                    }
                }
            }
            _ if cards::of(what).is_some() => self.take(what, now),
            "add" => {
                self.to_add = self.tree.all();
                self.show(Some(Task::Add).filter(|t| was != Some(*t)));
            }
            "place" => self.tree.put(ctx, &self.status),
            "settle" => self.tree.settle(ctx),
            "join all" => self.tree.join_all(ctx),
            "undo places" => self.tree.undo(ctx),
            "calibrate" => {
                self.tabs.open(Workspace::Scanning, "setup");
                if was != Some(Task::Calibrate) {
                    self.show(Some(Task::Calibrate));
                } else if self.desk.busy() {
                    self.stopping = true;
                } else {
                    self.show((!self.markers.is_empty()).then_some(Task::Markers));
                }
            }
            // The tool is in hand as soon as one is there.
            "measure" if self.status.workspace != Workspace::Inspection => self.send(now, "/workspace", "inspection"),
            "cut" | "measure" => {
                let tool = if what == "cut" { Tool::Cut } else { Tool::Measure };
                self.big = None;
                let mut ends = self.view.tool == Some(tool);
                if what == "measure" {
                    ends &= was.is_none();
                    self.show(None);
                    self.tabs.open(Workspace::Inspection, "measure");
                    if !ends {
                        self.bring_up(Which::Measure);
                    }
                }
                self.view.pick_up(Some(tool).filter(|_| !ends));
            }
            // Opens it, and never closes it.
            "show compare" => {
                self.show(None);
                self.tabs.open(Workspace::Inspection, "compare");
                if self.status.workspace != Workspace::Inspection {
                    self.send(now, "/workspace", "inspection");
                }
            }
            "compare model" => {
                self.show(None);
                self.bring_up(Which::Measure);
                self.choose_model(ctx);
            }
            "compare colours" => {
                let on = self.status.scan.comparing.as_ref().is_some_and(|c| c.shown);
                self.against(ctx, Against::Look(json!({ "at": if on { "nothing" } else { "distance" } })));
            }
            "compare report" => self.against(ctx, Against::Report),
            "compare close" => self.against(ctx, Against::Close),
            "save" => {
                let kind = self.save_kind();
                self.act(ctx, kind);
            }
            "assistant" => {
                let (host, notice) = (self.host.clone(), &mut self.notice);
                self.chat.toggle(ctx, &mut |what, with| tell(&*host, notice, now, what, with));
                if let Some(panels) = self.panels.as_mut().filter(|_| self.chat.open) {
                    panels.unfold(Which::Assistant);
                }
            }
            "ply" => self.save(ctx, "ply"),
            "points" => self.save(ctx, "points"),
            "stl" => self.save(ctx, "stl"),
            "obj" => self.save(ctx, "obj"),
            "asc" => self.save(ctx, "asc"),
            "3mf" => self.save(ctx, "3mf"),
            "glb" => self.save(ctx, "glb"),
            "photos" => {
                let host = self.host.clone();
                self.store(ctx, self.scan_name(), "obj", ". Its three files belong together", move |path| host.save_photos(path));
            }
            "save file" => {
                if let Some((what, title)) = self.whole_thing() {
                    self.save_file(ctx, what, &title);
                }
            }
            "from exstar" => self.exstar(ctx, "/exstar/open"),
            "show exstar" => self.exstar(ctx, "/exstar/show"),
            "to exstar" => self.exstar(ctx, "/exstar/save"),
            "solidcraft" => self.to_solidcraft(ctx),
            "pack agent" | "pack agent bare" | "pack cad" | "pack cad bare" => self.brief.ask(self.open_scan(), what.starts_with("pack cad"), !what.ends_with("bare")),
            _ => {}
        }
    }

    /// Whether a command can be used now, and why it is there.
    fn command(&self, id: &str) -> (bool, &'static str) {
        let can = |what| self.status.can(what);
        let surface = self.status.surface();
        // What is off says why.
        let s = &self.status.scan;
        let why = match () {
            () if s.adding.is_some() => Some("Finish or leave adding the other scan first"),
            () if self.status.job().is_some() => Some("Wait until the work on the scan is done, or cancel it"),
            () if self.saving => Some("Another file is being saved"),
            () if s.on => Some("Pause the scan first"),
            () if !self.status.some() => Some("Open a scan first, or make one"),
            () if self.status.shown() => Some("This is the finished model of an EXStar project, which stays as it is"),
            () => None,
        };
        let when = |can: bool, tip: &'static str| (can, why.filter(|_| !can).unwrap_or(tip));
        match id {
            "start" if !self.status.scanner => (can(Do::Connect) && !self.saving, "Looks for the scanner again; the program starts anew for that"),
            "start" if self.desk.step == Step::Work => (false, "The calibration is being worked out"),
            "scan" | "new" | "refine" | "open" | "open file" | "from exstar" | "show exstar" | "to exstar" | "processing" | "inspection" | "measure" | "make mesh" | "add" | "place" | "settle" | "ticks" if self.desk.busy() => (false, "Finish or stop the calibration first"),
            "calibrate" | "finish" if self.status.scan.adding.is_some() => (false, "Finish or leave adding the other scan first"),
            "measure" if self.matching() => (false, "Mark the places on both first"),
            "add" if self.status.scan.on => (false, "Pause the scan first"),
            "add" => when(can(Do::Add) || self.shows(Task::Add), "Makes one model of this scan and another one of the same object, such as of its other side"),
            "place" => match self.tree.next(&self.status) {
                Ok(_) => (true, "Finds where the next scan of the project lies, by tags, stickers or shape"),
                Err(why) => (false, why),
            },
            "settle" => match self.tree.settles(&self.status) {
                Ok(()) => (true, "Lays all scans of the project on each other at once, so that small errors do not add up"),
                Err(why) => (false, why),
            },
            "join all" => match self.tree.joins(&self.status) {
                Ok(()) => (true, "Makes one new scan of all scans of the project that are in place, so that one mesh can be made of them. They stay as they are"),
                Err(why) => (false, why),
            },
            "undo places" => match self.tree.undoes(&self.status) {
                Some((_, None)) => (true, "Lays the scans of the project where they were before the last step, such as Put in Place or Fit All Together"),
                Some((_, Some(why))) => (false, why),
                None => (false, "There is no step to take back"),
            },
            "start" => (can(Do::Start), "Turns the scanner's lights and cameras on or off"),
            "scan" => (can(Do::Scan), "Space, or the middle button on the scanner: once to look, again to scan, again to pause; hold it to turn everything off"),
            "fresh" => (!self.status.some() || can(Do::New), "Leaves what is open, which stays saved, for an empty space"),
            "first" if self.status.running() => (false, "Turn the scanner off first"),
            "first" => when(!self.status.scan.on && self.status.scan.job.is_none(), "New scan, saved scans and the last ones with a picture"),
            "new" => when(can(Do::New), "Starts a new scan; the last one stays saved"),
            "back" => when(can(Do::Back), "Forgets the last 3 seconds of the scan"),
            "gaps" if self.status.scan.on && !self.status.scan.resting => (false, "Pause the scan first"),
            "gaps" => when(can(Do::Gaps) || self.status.scan.checking, "Marks gaps in the object that were not scanned yet. Press again to hide them"),
            "refine" => when(can(Do::Refine), "Finds better places for all frames of this scan together, then builds the model again with the detail chosen"),
            "processing" | "inspection" | "measure" | "show compare" if self.status.scan.on => (false, "Pause scanning first"),
            "scanning" | "inspection" | "measure" | "show compare" if self.status.scan.adding.is_some() => (false, "Finish or leave adding the other scan first"),
            "scanning" => (true, "The scanner, and scanning"),
            "processing" => (true, "From the points to the finished mesh. Turns the lights off"),
            "inspection" => (true, "Looking at the result and measuring it. Turns the lights off"),
            "make mesh" => when(can(Do::Mesh), "Makes one clean surface of all that was scanned, with the settings at the left"),
            // The points alone have a kind of their own.
            "ply" | "obj" | "glb" if can(Do::Save) && !surface => (false, "This needs a surface; make the mesh first"),
            "cut" if self.status.finished() && !self.status.shown() => (false, "Show the points first: this cuts the scan, not the mesh"),
            "stray" | "noise" | "box" | "below" if self.status.finished() && !self.status.shown() => (false, "Show the points first: this cleans the points. The mesh has tools of its own, under Mesh"),
            "finish" if self.status.scan.on => (false, "Pause the scan first"),
            "finish" => when(self.shows(Task::Finish) || self.finish.runs() || s.frames > 0 && s.job.is_none(), "From the scan to a finished mesh in one press: a list of steps to tick, done one after the other"),
            "report" => when(self.shows(Task::Report) || self.status.some() && !s.on && s.job.is_none(), "Says in a few lines how good the scan is, and what would make it better"),
            "centre" => when(can(Do::Position), "Brings the middle of the scan over the zero point and stands it at height 0. What is cut away or hidden does not count"),
            "position" => when(can(Do::Position) || self.shows(Task::Position), "Moves and turns the scan: drag its arrows and rings in the view, or type how far"),
            "axes" => when(can(Do::Position) || self.shows(Task::Axes), "Says which way is up, front and along, and where zero is: press a flat face that becomes the bottom or the front, or a cylinder or an edge that lies along X, Y or Z"),
            "square" => when(can(Do::Position), "Turns the scan about Z so that its sides lie along X and Y, the longer ones along X"),
            "position reset" if can(Do::Position) && !s.stands.placed => (false, "The scan stands where the program put it"),
            "position reset" => when(can(Do::Position), "Puts the scan back to how the program levelled it"),
            "stray" => when(can(Do::Stray), "Marks all small pieces of the points that lie apart, to look at before you delete them. Press again to hide the marks"),
            "noise" => when(can(Do::Stray), "Marks points that stick out of the surface around them and were seen little, to look at before you delete them. Press again to hide the marks"),
            "box" => when(can(Do::Stray), "Lays a box round the object. What is outside is red, and goes when you press Cut outside. Press Hide Table first if there is a table: then the box begins close to the object"),
            "below" => when(can(Do::Stray), "Cuts away all that lies below a height, which you drag in the view"),
            "table" if !s.table && s.frames > 0 && !self.status.shown() => (s.no_table, "No table was found under this scan, so there is nothing to leave out"),
            "table" => when(can(Do::Table), if s.no_table { "Shows the flat surface the object stands on again" } else { "Leaves out the flat surface the object stands on" }),
            "ticks" => (true, "Which stickers and numbered tags are looked for, and sheets of tags to print"),
            "across x" | "across y" | "across z" => when(can(Do::Measure) && !s.on, "Cuts the model there with a flat plane and shows the outline. The model stays whole"),
            "save cut" if self.measure.axis().is_none() => (false, "Cut across X, Y or Z first"),
            "save cut" => when(self.measure.ready() && !self.saving, "Saves the outline as a drawing in mm (DXF), for CAD programs"),
            "show compare" => (s.compares, "How far the scan is from a model of how it should be"),
            "compare model" => when(self.compares(), "Lays a model of how the thing should be on the scan: STL, OBJ, PLY, 3MF, and with SolidCraft also STEP"),
            "compare colours" | "compare report" if !s.comparing.as_ref().is_some_and(|c| c.current && c.found.is_some()) => (false, "Compare the scan with a model first"),
            "compare colours" => (true, "Shows on the scan how far it is from the model. Press again to hide it"),
            "compare report" => when(!self.saving && s.job.is_none(), "Saves the numbers, two views, the places that are off and the dimensions as pages (PDF)"),
            "compare close" => (s.comparing.is_some(), "Forgets the model. The scan stays as it is"),
            "fit plane" => when(can(Do::Measure) && !s.on, "Lays a flat face through the scan where you press it"),
            "fit cylinder" => when(can(Do::Measure) && !s.on, "For a hole or a round post: its diameter and its axis"),
            "fit sphere" => when(can(Do::Measure) && !s.on, "For a ball: its diameter and its middle"),
            "fit cone" => when(can(Do::Measure) && !s.on, "For a cone or a countersink: its angle, its diameter and its axis"),
            "find shapes" if self.features.busy() => (false, "Still measuring"),
            "find shapes" => when(can(Do::Measure) && !s.on, "Finds the largest flat faces, holes and round posts by itself. Takes up to a minute"),
            _ if features::DATUMS.iter().any(|d| d.0 == id) => match when(can(Do::Measure) && !s.on, "") {
                (true, _) => self.features.can(id, s.inspect.as_ref().unwrap_or(&features::Inspect::default()), self.lined_up()),
                off => off,
            },
            "save table" | "save table pdf" if !s.inspect.as_ref().is_some_and(features::Inspect::some) => (false, "Lay a shape through the scan first"),
            "save table" => when(can(Do::Measure) && !s.on && !self.saving, "Saves the shapes and dimensions as a table (CSV) for a spreadsheet"),
            "save table pdf" => when(can(Do::Measure) && !s.on && !self.saving, "Saves the shapes and dimensions as pages to print (PDF)"),
            "navigator" => (true, "What stands in the corner of the 3D view, and where"),
            "panel own" if self.task().is_some() => (false, "Something else is in its place now"),
            "panel project" | "panel own" | "panel pictures" => (true, "Shows this panel, or closes it"),
            "reset panels" => (true, "Puts all panels back to where they were in the beginning"),
            "view home" => (true, "Back to the first view"),
            "view fit" => (true, "Everything there is, as large as it fits"),
            "view held" => (!self.matching(), "From where the scanner is"),
            "view top" => (true, "From above, everything in view"),
            "view front" => (true, "From the front, everything in view"),
            "view side" => (true, "From the right, everything in view"),
            "grid" => (true, "The lines on the table. How far they are apart stands at the bottom right"),
            "missing" => (true, "Marks on the model what needs another pass: orange was seen too little, and striped red is the inside of the surface, seen where nothing was scanned yet"),
            "parallel" => (true, "Without perspective, as in a drawing: what is equally long looks equally long, near or far"),
            "inside x" | "inside y" | "inside z" => when(s.model.is_some(), "Hides the half in front, to look inside. Drag the round handle to move the place. Nothing is cut from the scan"),
            "inside other" if self.view.slice.is_none() => (false, "Press Across X, Y or Z first"),
            "inside other" => (true, "Hides the other half instead"),
            "background" => (true, "Dark or light behind the model"),
            "print tags" => when(!self.saving && stickers::tags(&self.markers).next().is_some(), "A sheet of numbered tags to print and lay around the object, as a PDF"),
            "print board" => when(!self.saving, "The sheet with dots to calibrate the scanner with, as a PDF"),
            "colour plain" => (true, "Grey, so that the shape is seen best"),
            "colour camera" => (true, "The colours the scanner's camera saw"),
            "colour quality" => (true, "How well each place was seen: red is little, green is well"),
            "colour distance" => (true, "How far the scanner is from what it sees now"),
            _ if edits_mesh(id) && !s.on && s.job.is_none() && !s.mesh.as_ref().is_some_and(|m| m.current) => (false, "Make the mesh first: this works on the mesh"),
            "dfm make" | "dfm check" | "dfm walls" | "dfm flat" | "dfm 3mf" | "dfm stl" if !s.on && s.job.is_none() && !s.mesh.as_ref().is_some_and(|m| m.current) => (false, "Make the mesh first: this works on the mesh"),
            "dfm make" => when(can(Do::Edit), "Makes one closed body of the mesh that can be printed, and checks it. Undo brings the mesh back as it was"),
            "dfm flat" => when(can(Do::Edit), "Cuts the mesh along a plane and closes it there with a flat face, to stand on when it is printed"),
            "dfm walls" if !s.edit.as_ref().is_some_and(|e| e.walls.is_some() || e.print.as_ref().is_some_and(dfm::Print::closed)) => (false, "Press Check first. Only a closed mesh has walls: Make Printable closes it"),
            "dfm walls" => when(can(Do::Edit), "Shows as colours how thick the walls are. Press again for the colours of before"),
            "dfm check" => when(can(Do::Edit), "Looks whether the mesh can be printed as it is, and changes nothing"),
            "dfm 3mf" => when(can(Do::Edit) && can(Do::SaveStl) && !self.saving, "Saves the mesh for the programs of 3D printers, with its size in mm"),
            "dfm stl" => when(can(Do::Edit) && can(Do::SaveStl) && !self.saving, "Saves the mesh for 3D printing. This kind of file does not say that it is in mm"),
            "mesh undo" | "mesh redo" if self.status.workspace != Workspace::Processing => (false, "The mesh is edited in Processing"),
            "mesh undo" => when(can(Do::Edit) && s.edit.as_ref().is_some_and(|e| e.done > 0), "Takes back the last edit of the mesh (Ctrl+Z)"),
            "mesh redo" => when(can(Do::Edit) && s.edit.as_ref().is_some_and(|e| e.undone > 0), "Does it again (Ctrl+Y)"),
            "mesh delete" | "erase" | "save part" | "keep part" if !self.editing || !s.edit.as_ref().is_some_and(|e| e.chosen > 0) => (false, "Choose a part of the mesh first"),
            "mesh delete" => when(can(Do::Edit), "Takes what is chosen out of the mesh, which leaves a hole (Del)"),
            "erase" => when(can(Do::Edit), "Takes what is chosen away and lets the surface around it go on there"),
            _ if let Some(card) = cards::of(id) => when(can(Do::Edit), card.tip),
            "save part" | "keep part" => when(can(Do::Edit), split::BUTTONS.iter().find(|b| b.0 == id).map_or("", |b| b.3)),
            "cut" => when(can(Do::Cut), "Draw around what should go"),
            "uncut" if self.status.workspace != Workspace::Processing => (false, "Cuts are undone in Processing"),
            "uncut" if !can(Do::Uncut) && self.status.scan.adding.is_none() => (false, "Nothing is cut away"),
            "uncut" => when(can(Do::Uncut), "Brings back what the last cut took away (Ctrl+Z)"),
            "measure" => when(can(Do::Measure), "Distances, size, surface and volume of the model, and cross-sections"),
            "open" => when(can(Do::Open), "Opens a saved scan (Ctrl+O)"),
            "open file" => when(can(Do::Open) && !self.saving, "Opens a project, or a scan, that was saved as one file"),
            "save file" if s.project.is_some() && self.whole_thing().is_none() => (false, "There is no scan in this project yet"),
            "save file" => when(can(Do::Open) && !self.saving && self.whole_thing().is_some(), "Saves all of it as one file, to keep or to open on another computer: every frame, cut, mesh and photo"),
            "from exstar" => when(can(Do::Open) && !self.saving, "Makes a new scan from the frames of an EXStar project, to refine it or go on with it. The project stays as it is"),
            "show exstar" => when(can(Do::Open) && !self.saving, "Shows the finished model EXStar made, to look at, measure and save"),
            "to exstar" if !self.desk.scanner => (false, "Needs the scanner's calibration: connect the scanner and start the program again"),
            "to exstar" => when(can(Do::ToExstar) && !self.saving, "Saves the scan with all its frames as a new EXStar project"),
            "calibrate" => (true, "Checks how exactly the scanner measures, and helps to calibrate it"),
            "save" => self.command(self.save_kind()),
            "save as" => when(can(Do::Save) && !self.saving, "Saves the mesh or the points as a file"),
            "solidcraft" => when(can(Do::Save) && !self.saving, "Saves the mesh, or the points while there is no mesh, and opens the file in SolidCraft as a new design"),
            "pack" | "pack agent" | "pack agent bare" | "pack cad" | "pack cad bare" => when(can(Do::Save) && !self.saving && !s.on && s.job.is_none(), "Makes a folder that an AI agent without this program understands by itself: the mesh, sizes, cross-sections, views, photos, and what it is all about. The photos are cropped to the object, but what stood right behind it can still show"),
            "ply" | "obj" => when(can(Do::Save) && !self.saving, "Saves the model as a file, with its colours"),
            "points" => when(can(Do::Save) && !self.saving, "Saves the scanned points with their colours"),
            "asc" => when(can(Do::Save) && !self.saving, "Saves the points as plain text, one in each line"),
            "stl" | "3mf" | "photos" if can(Do::Save) && !surface => (false, "This needs a surface; make the mesh first"),
            "3mf" => when(can(Do::SaveStl) && !self.saving, "Saves the shape for the programs of 3D printers"),
            "glb" => when(can(Do::Save) && !self.saving, "Saves the model with the scan's photos on it, all in one file, for viewers and Blender"),
            "photos" => when(can(Do::SaveStl) && !self.saving, "Saves the shape with the scan's photos on it, as three files that belong together"),
            "stl" => when(can(Do::SaveStl) && !self.saving, "Saves the model as a file for 3D printing"),
            _ => (true, ""),
        }
    }

    /// What can be saved, and how it is called: first the kinds for a surface, then those for the points.
    fn kinds(&self) -> [Vec<(&'static str, &'static str)>; 2] {
        let mut mesh = vec![("stl", "STL, for 3D printing"), ("3mf", "3MF, for 3D printing"), ("obj", "OBJ, with colours"), ("photos", "OBJ with photos"), ("glb", "GLB with photos"), ("ply", "PLY, with colours")];
        if self.status.scan.saves.is_none() {
            mesh.retain(|k| !["3mf", "photos", "glb"].contains(&k.0));
        }
        [mesh, vec![("points", "PLY, with colours"), ("asc", "ASC, plain text")]]
    }

    /// What a button with a menu offers.
    fn offers(&self, button: &str, before: &str) -> Vec<Item> {
        match button {
            "background" => ["As the theme", "Dark", "Light"].iter().enumerate().map(|(k, name)| Item::action(&format!("background {k}"), &format!("{before}{name}"), "").checked(k == self.prefs.background_now())).collect(),
            "pack" => [("pack agent", "For Any Agent"), ("pack cad", "For an Agent That Builds It in CAD"), ("pack agent bare", "For Any Agent, No Photos"), ("pack cad bare", "For CAD, No Photos")]
                .map(|(id, name)| Item::action(id, &format!("{before}{name}"), "").on_if(self.command(id).0)).into(),
            "print tags" => stickers::tags(&self.markers).map(|(id, name, _)| Item::action(&format!("print {id}"), &format!("{before}{name}"), "").on_if(!self.saving)).collect(),
            _ => self.save_menus().into(),
        }
    }

    /// A line of a menu for a command. What is off says why.
    fn line(&self, id: &str, label: &str, icon: &str) -> Item {
        let (can, why) = self.command(id);
        Item::action(id, label, icon).on_if(can).off_because(Some(why.to_string()).filter(|w| !can && !w.is_empty()))
    }

    /// A menu in a menu. When nothing in it can be chosen it is off, and says why as its lines do.
    fn under(id: &str, label: &str, icon: &str, lines: Vec<Item>) -> Item {
        let why = lines.iter().find_map(|l| l.tip.clone());
        let menu = Item::submenu(id, label, icon, lines);
        let on = menu.enabled;
        menu.off_because(why.filter(|_| !on))
    }

    /// Where the model can go, for the File menu and the button Save.
    fn save_menus(&self) -> [Item; 3] {
        let preferred = self.save_kind();
        let [mesh, points] = self.kinds().map(|kinds| {
            let line = |(id, label): (&str, &str)| if id == preferred { self.line(id, label, "save").key("Ctrl+S") } else { self.line(id, label, "save") };
            kinds.into_iter().map(line).collect()
        });
        let there = [("solidcraft", "SolidCraft", "cad"), ("pack agent", "An agent, as a pack", "pack"), ("pack cad", "CAD, as a pack", "pack"), ("to exstar", "EXStar, as a project", "save")];
        [
            Self::under("save mesh as", "Save mesh as", "save", mesh),
            Self::under("save points as", "Save points as", "save", points),
            Self::under("send to", "Send to", "export", there.map(|(id, label, icon)| self.line(id, label, icon)).into()),
        ]
    }

    fn file_menu(&self) -> Vec<Item> {
        let open = vec![
            self.line("open", "Saved scan…", "folder").key("Ctrl+O"),
            self.line("open file", "Project file…", "folder"),
            self.line("from exstar", "EXStar project…", "folder"),
            self.line("show exstar", "EXStar's model…", "folder"),
        ];
        let first = [self.line("first", "Start page", "home"), self.line("new", "New scan", "fresh"), Self::under("open as", "Open", "folder", open), Item::sep(), self.line("save file", self.save_file_label(), "save").key("Ctrl+Shift+S")];
        let last = [Item::sep(), self.line("preferences", "Preferences…", "settings").key("Ctrl+,"), self.line("news", "What is new…", "help"), self.line("about", "About", "help")];
        first.into_iter().chain(self.save_menus()).chain(last).collect()
    }

    /// What Ctrl+S saves: the kind chosen in Preferences, or the points while there is nothing else.
    fn save_kind(&self) -> &'static str {
        match prefs::KINDS.iter().find(|k| k.0 == self.prefs.save_as()).map_or("ply", |k| k.0) {
            "ply" if !self.status.surface() => "points",
            kind => kind,
        }
    }

    /// What that is called: "the mesh as STL".
    fn saved_now(&self) -> String {
        let (now, [mesh, points]) = (self.save_kind(), self.kinds());
        let name = |kinds: &[(&str, &'static str)]| kinds.iter().find(|k| k.0 == now).map(|k| k.1.split(',').next().unwrap_or(k.1));
        name(&mesh).map(|n| format!("the mesh as {n}")).or(name(&points).map(|n| format!("the points as {n}"))).unwrap_or("the model".into())
    }

    fn title_bar(&mut self, ui: &mut Ui, bar: Rect) {
        let t = Tokens::get();
        ui.painter().rect_filled(bar, 0.0, t.app_bar);
        let scan = &self.status.scan;
        // While a scan is being opened nothing is, for a moment.
        if scan.saved.is_some() || scan.project.is_some() || scan.job.is_none() {
            self.opened.follow(scan.project.as_deref(), scan.saved.as_ref().map(|s| s.0.as_str()), |tab| self.tree.has(tab));
            self.prefs.tabs = self.opened.keep();
        }
        let mut turn = None;
        let mut chosen = None;
        let action = TitleBar { caption_buttons: true, ..Default::default() }.show(ui, bar, |ui, content| {
            let mut x = app_bar::paint_brand(ui.painter(), content, &|p, at| look::mark(p, at, 17.0, readable(t.form_primary, t.app_bar, 3.0)), Some(NAME).filter(|_| bar.width() >= 800.0)) + t.space_12;
            let item = |ui: &mut Ui, x: &mut f32, id: &str, control: Control, tip: &str| {
                let size = app_bar::control_size(ui.ctx(), control);
                let rect = Rect::from_min_size(pos2(*x, bar.center().y - size.y / 2.0), size);
                *x = rect.right() + t.space_4;
                let response = ui.interact(rect, Id::unique(("bar", id)), Sense::click());
                app_bar::paint_item(ui, rect, control, &response, 1.0, id);
                if tip.is_empty() { response } else { response.backing_on_hover_text(tip) }
            };
            item(ui, &mut x, "line", Control::Separator, "");
            let file = item(ui, &mut x, "file", Control::File { label: "File", enabled: true, open: false }, "");
            chosen = Menu::button_items(&file, &self.file_menu()).map(|i| i.id);
            for (id, icon, tip) in [("open", "folder", "Open a saved scan"), ("save", "save", "Save the model (Ctrl+S)"), (if self.edited() { "mesh undo" } else { "uncut" }, "undo", if self.edited() { "Takes back the last edit of the mesh (Ctrl+Z)" } else { "Undo the last cut (Ctrl+Z)" }), ("mesh redo", "redo", "Does the edit of the mesh again (Ctrl+Y)")] {
                let (enabled, why) = self.command(id);
                let tip = if enabled { tip } else { why };
                if item(ui, &mut x, &format!("{id} icon"), Control::Icon { icon, size: 16.0, enabled }, tip).clicked() && enabled {
                    chosen = Some(id.to_string());
                }
            }
            // The lights at the end, and what is open between.
            let font = FontId::proportional(t.font_body);
            let color = match self.status.phase.as_str() {
                "on" => t.agent_ok,
                "starting" | "stopping" | "unknown" => t.warning,
                _ => t.icon.gamma_multiply(0.6),
            };
            let control = Control::Icon { icon: "settings", size: 16.0, enabled: true };
            let mut right = content.right() - t.space_4 - app_bar::control_size(ui.ctx(), control).x;
            let mut end = right - t.space_8;
            if self.chat.there && self.prefs.now.chat.button {
                let control = Control::Assistant { state: self.chat.sign(), open: self.chat.open };
                let mut x = end - app_bar::control_size(ui.ctx(), control).x;
                end = x - t.space_8;
                if item(ui, &mut x, "assistant", control, "The assistant: ask it, or have it work the program (Ctrl+Shift+A)").clicked() {
                    chosen = Some("assistant".to_string());
                }
            }
            if item(ui, &mut right, "preferences icon", control, "Preferences (Ctrl+,)").clicked() {
                chosen = Some("preferences".to_string());
            }
            // The tabs of what is open come before the words in it.
            let end = self.search_field(ui, bar, end, x + 560.0) - t.space_16;
            let at = ui.painter().text(pos2(end, content.center().y), Align2::RIGHT_CENTER, self.status.lights(), font.clone(), t.app_bar_text);
            let dot = at.left_center() - vec2(t.space_10, 0.0);
            ui.painter().circle_filled(dot, 4.0, readable(color, t.app_bar, 3.0));
            let mut end = dot.x - t.space_16;
            // In a narrow window the tabs need its room; About says it as well.
            if !self.status.version.is_empty() && end - x > 240.0 {
                end = ui.painter().text(pos2(end, dot.y), Align2::RIGHT_CENTER, format!("v{}", self.status.version), FontId::proportional(t.font_small), readable(t.text_dim, t.app_bar, 4.5)).left() - t.space_16;
            }
            if end - x > 60.0 {
                let fresh = if self.status.shown() { ["EXStar's model", "Only to look at"] } else { ["New scan", "It is saved with its first frame"] };
                turn = self.opened.show(ui, bar, x + t.space_8, end, fresh, |tab| self.tree.called(tab));
            }
        });
        if let Some(action) = action {
            if action == window_chrome::WindowAction::Close {
                *SENDER.lock().unwrap() = Some("with its own button");
            }
            action.send(ui.ctx());
        }
        if let Some(step) = turn {
            match self.tree.turn(ui.ctx(), &self.status, step) {
                // Otherwise the page one begins with, or the list of scans, stays over what was opened.
                Ok(()) => {
                    self.first.open = false;
                    self.hide(Task::Open);
                }
                Err(why) => {
                    self.opened.refused();
                    self.notice = Some((why.into(), ui.input(|i| i.time) + 5.0, true));
                }
            }
        }
        if let Some(id) = chosen {
            self.act(&ui.ctx().clone(), &id);
        }
    }

    /// The button at the left of the toolbar, with the list of the workspaces.
    fn switcher(&mut self, ui: &mut Ui, rect: Rect) {
        let t = Tokens::get();
        let now = self.status.workspace;
        let place = &PLACES[now as usize];
        let accent = TabAccent::for_ramp(&t, place.ramp).color;
        let chosen = card(ui, "switcher", rect, Surface::Chrome, |ui| {
            let over = ui.rect_contains_pointer(rect);
            app_bar::switcher(ui, &Switcher { name: place.name, caption: "Workspace", icon: place.icon, tip: "", open: over, floating: true, labels: true, folded: false, stage: false, accent, handle_rect: "w:rect", handle_target: "w:target" }, rect);
            // The kit's button says only that it was pressed; the list needs to know where.
            let response = ui.interact(rect, Id::unique("workspaces"), Sense::click()).backing_on_hover_text("Change workspace");
            let items = PLACES.iter().enumerate().map(|(k, p)| {
                let (can, why) = self.command(p.id);
                let about = if can { p.about } else { why };
                let tabs: Vec<_> = p.tabs.iter().map(|t| t.1).collect();
                let detail = ItemDetail { lines: vec![about.into(), tabs.join(" · ")], badge: Some("Current".to_string()).filter(|_| k == now as usize), ramp: Some(p.ramp) };
                Item::action(p.id, p.name, p.icon).on_if(can).detail(detail)
            });
            let items: Vec<_> = [Item::heading("Change workspace")].into_iter().chain(items).collect();
            Menu::button_items(&response, &items).map(|i| i.id)
        });
        if let Some(id) = chosen.filter(|id| *id != *place.id) {
            self.act(&ui.ctx().clone(), &id);
        }
    }

    /// One of the tabs was pressed. Those for the points and the mesh show what they are for.
    fn open_tab(&mut self, ctx: &egui::Context, id: &str) {
        self.tabs.open(self.status.workspace, id);
        self.bound = None;
        // It is still being looked how another scan fits: that goes on, with its card.
        if !(self.card == Some(Task::Add) && self.status.scan.job.is_some()) {
            // Setting up begins with what is looked for.
            self.show((self.status.scanning() && id == "setup" && !self.markers.is_empty()).then_some(Task::Markers));
        }
        // Pressing the tab of the mesh goes back from a tool to how it is made.
        self.leave_editing();
        // Places are marked while their card is there.
        if id != "compare" && self.status.scan.adding.is_none() && self.view.tool == Some(Tool::Match) {
            self.view.pick_up(None);
        }
        match id {
            "compare" if self.view.tool == Some(Tool::Measure) => self.view.pick_up(None),
            "points" if self.status.finished() => self.act(ctx, "show points"),
            "mesh" | "dfm" if !self.status.finished() && self.status.scan.mesh.as_ref().is_some_and(|m| m.current) => self.act(ctx, "show mesh"),
            _ => {}
        }
    }

    /// What the button that takes back a cut is called.
    fn uncut(&self) -> String {
        let cuts = self.status.scan.cuts;
        if cuts > 1 { format!("Undo Cut ({cuts})") } else { "Undo Cut".to_string() }
    }

    /// What the toolbar shows in a tab of the workspace.
    fn groups<'a>(&'a self, painter: &egui::Painter, tab: &str, uncut: &'a str) -> Vec<ribbon::Group<'a>> {
        let s = &self.status;
        let running = s.running();
        // No name is cut in a narrow window: each is given the width that it needs on two lines.
        let least = |label: &str| {
            let wide = |text: &str| ribbon::label_width(painter, text);
            let narrowest = label.match_indices(' ').map(|(k, _)| wide(&label[..k]).max(wide(&label[k + 1..]))).fold(wide(label), f32::min);
            // A little more, so that no rounding cuts it after all.
            (narrowest + ribbon::BUTTON_LABEL_PADDING + 1.0).clamp(ribbon::BUTTON_MIN_WIDTH, ribbon::button_max_width(label))
        };
        let button = |id, label, icon, pressed| ribbon::Button {
            id,
            run: id,
            label,
            name: label,
            icon,
            size: ButtonSize { width: ribbon::BUTTON_MAX_WIDTH, min_width: least(label) },
            enabled: self.command(id).0,
            planned: false,
            pressed,
            exit: false,
            split: None,
            app_paints: false,
            covers: &[],
        };
        let open = button("open", "Open Scan", "open", self.shows(Task::Open));
        // Its picture saves at once, as Ctrl+S does; the word under it opens the menu with all kinds.
        let save = || ribbon::Button {
            run: "save",
            enabled: self.command("save").0,
            split: Some(ribbon::Split { key: "save as", title: "Save", name: "Save as another kind of file" }),
            ..button("save as", "Save", "export", false)
        };
        let cad = || button("solidcraft", "Open in SolidCraft", "cad", false);
        let pack = || button("pack", "Pack for an Agent", "pack", false);
        let colour = |k: usize, label, icon| {
            let id = ["colour plain", "colour camera", "colour quality", "colour distance"][k];
            button(id, label, icon, self.view.colours == COLOURS[k].0)
        };
        let tools = |group: &str| CARDS.iter().filter(|c| c.group == group).map(|c| button(c.id, c.name, c.icon, self.editing && self.tools.card == c.id)).collect::<Vec<_>>();
        let open_panel = |which| self.panels.as_ref().is_some_and(|p| p.is_open(which));
        let (own, [title, icon]) = (self.own(), self.own_face());
        let across = |k: usize, label| button(["across x", "across y", "across z"][k], label, "section", self.measure.axis() == Some(k));
        let inside = |k: usize, label| button(["inside x", "inside y", "inside z"][k], label, "section", self.view.slice.is_some_and(|s| s.axis == k));
        let shape = |k: usize, id| button(id, features::KINDS[k].1, features::KINDS[k].0, self.view.tool == Some(Tool::Fit) && self.features.kind == k);
        match tab {
            "scan" => vec![
                group("Scanner", "lamp", vec![button("start", if !s.scanner { "Connect" } else if running { "Stop" } else { "Start" }, if running { "stop" } else { "lamp" }, false)]),
                group(
                    "Scan",
                    "scan",
                    vec![
                        button("scan", s.scan_label(), if s.scan.on { "pause" } else { "scan" }, s.scan.on),
                        button("back", "Take Back", "back", false),
                        button("missing", "Missing", "missing", self.prefs.lacking()),
                        button("gaps", "Find Gaps", "gaps", s.scan.checking),
                        button("finish", "Finish", "finish", self.shows(Task::Finish)),
                    ],
                ),
                group("File", "export", vec![button("new", "New Scan", "fresh", false), open]),
            ],
            "setup" => vec![
                group("Look For", "markers", vec![button("ticks", "Stickers and Tags", "markers", self.shows(Task::Markers))]),
                group("Scanner", "target", vec![button("calibrate", "Calibrate", "target", self.shows(Task::Calibrate))]),
                group("Print", "print", vec![button("print tags", "Tag Sheet", "print", false), button("print board", "Dot Sheet", "board", false)]),
            ],
            "points" => vec![
                group("Quick", "finish", vec![button("finish", "Finish", "finish", self.shows(Task::Finish))]),
                group(
                    "Improve",
                    "refine",
                    [button("refine", "Refine", "refine", false)]
                        .into_iter()
                        .chain(s.scan.adds.then(|| button("add", "Add Scan", "add", self.shows(Task::Add))))
                        .chain([button("place", "Put in Place", "target", false), button("settle", "Fit All Together", "settle", false), button("join all", "Make One Scan", "add", false)])
                        .chain(self.tree.undoes(&self.status).map(|_| button("undo places", "Undo Places", "undo", false)))
                        .collect(),
                ),
                group(
                    "Position",
                    "move",
                    vec![button("centre", "Centre", "centre", false), button("position", "Move and Turn", "move", self.shows(Task::Position)), button("axes", "Axes", "axes", self.shows(Task::Axes)), button("square", "Square It", "square", false), button("position reset", "Reset Position", "reset", false)],
                ),
                group("Clean Up", "cut", vec![button("cut", "Cut", "cut", self.view.tool == Some(Tool::Cut)), button("stray", "Small Pieces", "piece", s.scan.stray.as_ref().is_some_and(|f| !f.noise)), button("noise", "Noise", "smooth", s.scan.stray.as_ref().is_some_and(|f| f.noise)), button("box", "Keep Box", "inside", self.view.boxing && self.view.crop.as_ref().is_some_and(|c| !c.below)), button("below", "Cut Below", "section", self.view.boxing && self.view.crop.as_ref().is_some_and(|c| c.below)), button("uncut", uncut, "undo", false), button("table", "Hide Table", "table", s.scan.no_table)]),
                group("File", "export", vec![open, save(), cad(), pack()]),
            ],
            "dfm" => vec![
                group("Prepare", "dfm", vec![button("dfm make", "Make Printable", "dfm", false), button("dfm flat", "Cut Flat", "section", self.question == Some(Question::Flat))]),
                group("Check", "dfm_check", vec![button("dfm check", "Check", "dfm_check", false), button("dfm walls", "Show Walls", "colours", s.scan.edit.as_ref().is_some_and(|e| e.walls.is_some()))]),
                group("Steps", "undo", vec![button("mesh undo", "Undo", "undo", false), button("mesh redo", "Redo", "redo", false)]),
                group("Save for Printing", "export", vec![button("dfm 3mf", "Save 3MF", "export", self.question == Some(Question::Unfit("3mf"))), button("dfm stl", "Save STL", "export", self.question == Some(Question::Unfit("stl"))), cad()]),
            ],
            "mesh" => vec![
                group("Mesh", "mesh", vec![button("make mesh", if s.scan.mesh.is_some() { "Make Again" } else { "Make Mesh" }, "mesh", false)]),
                group("Clean Up", "loose", tools("Clean Up")),
                group("Choose", "edit", tools("Choose")),
                group("Chosen Part", "delete", vec![button("mesh delete", "Delete", "delete", false), button("erase", "Erase and Fill", "fill", false)]),
                group("Repair", "gaps", tools("Repair")),
                group("Surface", "smooth", tools("Surface")),
                group("Shape", "thicken", tools("Shape")),
                group("Steps", "undo", vec![button("mesh undo", "Undo", "undo", false), button("mesh redo", "Redo", "redo", false)]),
                group("File", "export", vec![open, save(), cad(), pack()]),
            ],
            "measure" => vec![
                group("Judge", "report", vec![button("report", "Report Card", "report", self.shows(Task::Report))]),
                group("Distance", "measure", vec![button("measure", "Two Points", "measure", self.view.tool == Some(Tool::Measure))]),
                group("Cross-Section", "section", vec![across(0, "Across X"), across(1, "Across Y"), across(2, "Across Z"), button("save cut", "Save DXF", "export", false)]),
                group("File", "export", vec![open, save(), cad(), pack()]),
            ],
            "compare" => vec![
                group("Model", "mesh", vec![button("compare model", "Choose Model", "open", false), button("compare close", "Close", "close", false)]),
                group("Result", "colours", vec![button("compare colours", "Distances", "colours", s.scan.comparing.as_ref().is_some_and(|c| c.shown && c.found.is_some())), button("compare report", "Save Report", "export", false)]),
                group("File", "export", vec![open, save()]),
            ],
            "features" => vec![
                group("Lay a Shape", "plane", vec![shape(0, "fit plane"), shape(1, "fit cylinder"), shape(2, "fit sphere"), shape(3, "fit cone"), button("find shapes", "Find All", "zoom", false)]),
                group("Table", "export", vec![button("save table", "Save CSV", "export", false), button("save table pdf", "Save PDF", "export", false)]),
                group("File", "export", vec![open, save(), pack()]),
            ],
            _ => vec![
                // What is about the scanner only where that is used.
                group(
                    "Look From",
                    "eye",
                    [button("view fit", "Show All", "fit", false), button("view top", "Top", "top", false), button("view front", "Front", "front", false), button("view side", "Side", "side", false)]
                        .into_iter()
                        .chain((s.scanning() || self.view.held).then(|| button("view held", "From Scanner", "handheld", self.view.held)))
                        .collect(),
                ),
                group("Look Inside", "section", vec![inside(0, "Across X"), inside(1, "Across Y"), inside(2, "Across Z"), button("inside other", "Other Side", "back", false)]),
                group(
                    "Colours",
                    "colours",
                    [colour(0, "Plain", "plain"), colour(1, "Camera", "camera"), colour(2, "Quality", "colours")]
                        .into_iter()
                        .chain((s.scanning() || self.view.colours == Colours::Distance).then(|| colour(3, "Distance", "reach")))
                        .collect(),
                ),
                group("Show", "grid", vec![button("grid", "Grid", "grid", self.prefs.grid()), button("parallel", "Parallel", "parallel", self.prefs.parallel()), button("background", "Background", "backdrop", false), button("navigator", "Navigator", "axes", false)]),
                group(
                    "Panels",
                    "sliders",
                    [button("panel project", "Project", "folder", open_panel(Which::Project)), button("panel own", if own == Which::Settings { "Scan Settings" } else { title }, icon, open_panel(own))]
                        .into_iter()
                        .chain(s.scanning().then(|| button("panel pictures", "Live Pictures", "camera", open_panel(Which::Pictures))))
                        .chain([button("reset panels", "Reset Layout", "back", false)])
                        .collect(),
                ),
            ],
        }
    }

    fn ribbon(&mut self, ui: &mut Ui, rect: Rect) {
        let t = Tokens::get();
        let (place, tab, uncut) = (&PLACES[self.status.workspace as usize], self.tabs.now(self.status.workspace), self.uncut());
        let mut groups = self.groups(ui.painter(), tab, &uncut);
        // In a narrow window what these buttons offer stands in the menu of the group itself.
        for (id, before) in [("save as", ""), ("pack", "Pack: "), ("background", "Background: "), ("print tags", "Tags of ")] {
            for group in groups.iter_mut().filter(|g| g.more.iter().any(|i| i.id == id)) {
                // That menu ends with what is a button beside it.
                group.more.retain(|i| i.id != id && !(id == "save as" && ["solidcraft", "pack"].contains(&&*i.id)));
                group.more.extend(self.offers(id, before));
            }
        }
        if tab == "mesh" {
            make_room(&mut groups, rect.width() - 2.0 * ribbon::CARD_INSET);
        }
        let row = ribbon::Row {
            groups,
            labels: true,
            small_icons: false,
            accent: TabAccent::for_ramp(&t, place.ramp),
            exit: false,
            reveal: None,
            more_tip: "More",
            handles: ribbon::Handles {
                button: &[],
                button_rect: "r:rect:",
                split: "r:split:",
                cell: &[],
                collapsed: "r:collapsed:",
                section: "r:section:",
                section_target: "r:target:",
                group: "r:group:",
                running: "r:running:",
                reveal: "r:reveal",
                more: "r:more",
                more_row: "r:more:",
                collapsed_count: "r:collapsed",
                more_count: "r:count",
                trimmed_count: "r:trimmed",
                drag: "r:drag",
                drag_remove: "r:remove",
            },
        };
        let tabs = ribbon::Tabs {
            tabs: place.tabs.iter().map(|(id, label)| ribbon::Tab { id, label, accent: row.accent, contextual: false, aliases: &[] }).collect(),
            active: tab,
            add: None,
            menu_open_from: &|_| false,
            search_width: 0.0,
            buttons: Vec::new(),
            floating: true,
            underline: None,
            handles: ribbon::TabHandles { tab: "t:tab:", tab_rect: "t:rect:", add: "t:add", action: "t:run:" },
        };
        let (upper, lower) = rect.split_top_bottom_at_y(rect.top() + ribbon::TAB_ROW_HEIGHT);
        let (opened, out) = card(ui, "ribbon", rect, Surface::Chrome, |ui| (ribbon::tabs(ui, &tabs, upper).actions, ribbon::show(ui, &row, lower.shrink(ribbon::CARD_INSET), &mut |_| None)));
        // Pressed when it is open already, such a tab goes back to its first card.
        let opened = opened.into_iter().find_map(|a| match a {
            ribbon::TabAction::Select { index, already } => Some(place.tabs[index].0).filter(|id| !already || matches!(*id, "mesh" | "measure" | "features")),
            _ => None,
        });
        let (mut kind, mut corner) = (None, None);
        for drawn in out.buttons {
            if let Some(id) = row.groups.get(drawn.group).and_then(|g| g.buttons.get(drawn.index)).map(|b| b.id) {
                let tip = match (id, &self.status.scan.unavailable) {
                    ("scan", Some(why)) => format!("Scanning needs a graphics card: {why}"),
                    ("save as", _) if self.command("save").0 => format!("Saves {} at once (Ctrl+S). The word under it has the other kinds", self.saved_now()),
                    ("save as", _) => self.command("save").1.to_string(),
                    _ => self.command(id).1.to_string(),
                };
                if let Some(word) = drawn.split {
                    let word = word.backing_on_hover_text("All kinds of files, and other programs");
                    kind = Menu::button_items(&word, &self.offers(id, "")).map(|i| i.id).or(kind);
                }
                let response = drawn.response.backing_on_hover_text(tip.clone()).backing_on_disabled_hover_text(tip);
                if matches!(id, "pack" | "background" | "print tags") {
                    kind = Menu::button_items(&response, &self.offers(id, "")).map(|i| i.id).or(kind);
                }
                if id == "navigator" {
                    corner = Menu::button_items(&response, &navigator::menu(self.prefs.navigator_now())).and_then(|i| navigator::chosen(&i.id));
                }
            }
        }
        // The name of a group opens a menu of all it has, also of what has no room as a button.
        let mut listed = None;
        for drawn in &out.groups {
            let small = out.actions.iter().any(|a| matches!(a, ribbon::Action::Open { group } if *group == drawn.group));
            let name = &drawn.label_response;
            listed = Menu::button_items_triggered(name, &row.groups[drawn.group].more, small || name.clicked()).picked.or(listed);
        }
        drop(row);
        if let Some(item) = listed {
            self.act(&ui.ctx().clone(), &item.id);
        }
        if let Some(kind) = kind {
            self.act(&ui.ctx().clone(), &kind);
        }
        if let Some(act) = corner {
            self.navigate(act, ui.input(|i| i.time));
        }
        for action in out.actions {
            if let ribbon::Action::Run { id, .. } = action {
                self.act(&ui.ctx().clone(), &id);
            }
        }
        if let Some(item) = out.menu_picked.first() {
            self.act(&ui.ctx().clone(), &item.id);
        }
        if let Some(id) = opened {
            self.open_tab(&ui.ctx().clone(), id);
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        let mut sent: Vec<(&str, String)> = Vec::new();
        ui.scope(|ui| {
            let s = self.status.clone();
            ui_kit::section_heading(ui, "Scan");
            if let Some(k) = segments(ui, "Detail, mm", DETAILS.iter().position(|d| *d == s.scan.next_spacing), &["0.5", "1", "2"], "Finer detail fills up sooner. Used by the next new scan, and by Refine") {
                sent.push(("/detail", DETAILS[k].to_string()));
            }
            let (mut ranging, mut changed) = (false, false);
            for (k, label, tip) in [(0, "Nearest", "What is closer to the scanner than this is not used"), (1, "Farthest", "What is farther from the scanner than this is not used")] {
                let field = ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, label, |ui| ui_kit::number_field(ui, &mut self.range[k], 0.0..=1000.0, 5.0, " mm")));
                ranging |= field.has_focus() || field.dragged();
                changed |= field.changed();
            }
            // Half a number is not what is meant, so only once it is finished.
            changed |= std::mem::replace(&mut self.ranging, ranging);
            if changed && !ranging && self.range != s.scan.range {
                sent.push(("/range", format!("{}-{}", self.range[0], self.range[1])));
                if self.range[0] >= self.range[1] {
                    // This is refused, and the program says why.
                    self.range = s.scan.range;
                }
            }
            if let Some(mut sounds) = s.sounds && ui_kit::checkbox(ui, "Sounds while scanning", &mut sounds).backing_on_hover_text("Tells you without looking whether the scan goes on or is lost").changed() {
                sent.push(("/sounds", if sounds { "on" } else { "off" }.into()));
            }
            // Programs without a list have nothing to choose here.
            if !self.markers.is_empty() {
                section(ui, "Stickers and tags");
                if ui_kit::row(ui, "Look for", |ui| stickers::chosen(ui, &self.markers, &s.scan.markers)).clicked() {
                    self.show(Some(Task::Markers));
                    self.tabs.open(Workspace::Scanning, "setup");
                }
            }
            section(ui, "Light");
            let mut color = s.color;
            if ui_kit::checkbox(ui, "Colour light", &mut color).backing_on_hover_text("White light and the colour camera").changed() {
                sent.push(("/color", if color { "on" } else { "off" }.into()));
            }
            let mut brightness = s.brightness;
            ui_kit::row(ui, "Brightness", |ui| ui_kit::slider(ui, &mut brightness, -3..=3, Slider { step: Some(1.0), format: |v| format!("{v:+.0}"), integer: true, ..Default::default() }));
            if brightness != s.brightness {
                sent.push(("/brightness", brightness.to_string()));
            }
            // With the lights off there is nothing to tell of now.
            if s.running() {
                section(ui, "Now");
                let distance = self.view.depth().and_then(|d| d.distance(self.pointed.unwrap_or([0.5, 0.5]))).map_or("–".into(), |mm| format!("{mm:.1} mm"));
                let found = format!("Share of the picture whose distance is known. Worked out on {}", s.engine_short());
                for (label, value, tip) in [
                    ("Distance", distance, "To the middle of the depth picture, or to the place under the pointer on it"),
                    ("Depth found", self.found.map_or("–".into(), |f| format!("{:.0} %", f.0 * 100.0)), &found),
                    ("Exposure", s.exposure(), "Of the infrared pictures"),
                ] {
                    ui_kit::value_row(ui, label, &value).backing_on_hover_text(tip);
                }
            }
        });
        for (path, query) in sent {
            self.send(now, path, &query);
        }
    }

    /// The panel with what one sets in this workspace.
    fn own(&self) -> Which {
        match self.status.workspace {
            Workspace::Scanning => Which::Settings,
            Workspace::Processing => Which::Process,
            Workspace::Inspection => Which::Measure,
        }
    }

    /// Its title and icon: two of them show one thing or another.
    fn own_face(&self) -> [&'static str; 2] {
        match self.own() {
            Which::Process if self.to_print() => ["3D printing", "dfm"],
            Which::Process if self.to_mesh() && self.editing => self.tools.face(),
            Which::Process if self.to_mesh() => ["Mesh", "mesh"],
            Which::Measure if self.to_compare() => ["Compare", "colours"],
            Which::Measure if self.to_features() => ["Features", "plane"],
            own => [own.title(), own.icon()],
        }
    }

    fn to_print(&self) -> bool {
        self.tabs.now(Workspace::Processing) == "dfm" && self.question != Some(Question::Losing)
    }

    fn to_compare(&self) -> bool {
        self.tabs.now(Workspace::Inspection) == "compare"
    }

    fn to_features(&self) -> bool {
        self.status.workspace == Workspace::Inspection && self.tabs.now(Workspace::Inspection) == "features"
    }

    /// The card that stands in the place of the workspace's own panel, if there is one.
    fn task(&self) -> Option<Task> {
        match () {
            // These go on whatever is pressed, and have the buttons that end them.
            () if self.desk.busy() => Some(Task::Calibrate),
            () if self.status.scan.adding.is_some() => Some(Task::Add),
            // They move the points, and stand beside them only.
            () if matches!(self.card, Some(Task::Position | Task::Axes)) && (self.status.workspace != Workspace::Processing || self.to_mesh() || self.to_print()) => None,
            () => self.card,
        }
    }

    /// Whether that card is the one that is seen.
    fn shows(&self, card: Task) -> bool {
        self.task() == Some(card)
    }

    /// Puts that card in the place of the one that is there, or none. What was typed or ticked in
    /// the old one is kept where it was set, for when it comes back. No tool stays in hand without
    /// its card, and no question stays open under this one.
    fn show(&mut self, card: Option<Task>) {
        // What came of one that runs is told there.
        let card = if self.desk.busy() { Some(Task::Calibrate) } else { card };
        if card != self.card {
            if self.card == Some(Task::Axes) && self.view.tool == Some(Tool::Zero) {
                self.view.pick_up(None);
            }
            // Nothing more is to come of looking how another scan fits.
            if self.card == Some(Task::Add) && self.status.scan.adding.is_none() {
                let _unused = self.host.send("/add/stop", "", &[]);
            }
        }
        if card.is_some() {
            self.leave_editing();
        }
        self.ask(None);
        (self.card, self.big) = (card, None);
        self.place.axes = card == Some(Task::Axes);
        self.tree.bringing = card == Some(Task::Bring);
    }

    /// Puts that card away, if it is there.
    fn hide(&mut self, card: Task) {
        if self.card == Some(card) {
            self.show(None);
        }
    }

    /// Asks this in the panel of the workspace, or nothing any more.
    fn ask(&mut self, question: Option<Question>) {
        let flat = Some(Question::Flat);
        let mesh = self.status.scan.model.map(|m| m.version);
        if self.question == flat && question != flat {
            // It stays where it was put, for when its button is pressed again.
            self.flat_was = self.view.slice.take().map(|s| (mesh, s));
            self.view.dirty = true;
        } else if question == flat && self.question != flat {
            match self.flat_was.take().filter(|was| was.0 == mesh) {
                Some((_, slice)) => (self.view.slice, self.view.dirty) = (Some(slice), true),
                None => self.view.cut_low(),
            }
        }
        self.question = question;
    }

    /// Closing that panel leaves what was being done, as its way back does.
    fn leave(&mut self, task: Task, now: f64) {
        match task {
            // One that runs is asked about first.
            Task::Calibrate if self.desk.busy() => self.stopping = true,
            Task::Add => {
                self.send(now, "/add/stop", "");
                self.card = None;
            }
            _ => self.show(None),
        }
    }

    /// Asks before a calibration that runs is stopped by closing its panel.
    fn stop_calibration(&mut self, ctx: &egui::Context, now: f64) {
        // It may have come to its end meanwhile.
        self.stopping &= self.desk.busy();
        if !self.stopping {
            return;
        }
        let window = ui_kit::Confirm::new(Id::unique("stop calibration"), "target", "Stop this calibration?").actions("Stop", "Go on", None);
        let (closed, action) = window.tone(ui_kit::Tone::Warning).selected(ui_kit::Action::Cancel).show(ctx, true, |ui| {
            let t = Tokens::get();
            ui.add(egui::Label::new(egui::RichText::new("What was measured so far is lost. The calibration in use stays as it is.").size(t.font_label).color(t.form_ink)).wrap());
        });
        match action {
            ui_kit::Action::Ok => {
                (self.stopping, self.card) = (false, None);
                self.send(now, "/calibrate/stop", "");
            }
            ui_kit::Action::Cancel => self.stopping = false,
            _ if closed => self.stopping = false,
            _ => {}
        }
    }

    /// The panels that have something to show now, and where what. Returns what they leave free.
    fn place_panels(&mut self, ctx: &egui::Context, view: Rect, room: Rect, taken: &[Rect]) -> Rect {
        let (task, own) = (self.task(), self.own());
        let mut offered = Vec::new();
        if !self.first.open {
            // Calibrating is about no scan.
            if !self.desk.busy() {
                offered.push(Which::Project);
            }
            offered.push(if task.is_some() { Which::Task } else { own });
            if self.status.scanning() {
                offered.push(Which::Pictures);
            }
        }
        if self.chat.open {
            offered.push(Which::Assistant);
        }
        let face = self.own_face();
        let putting = self.status.scan.adding.as_ref().is_some_and(|a| a.putting);
        let talk = self.chat.some();
        let Some(panels) = &mut self.panels else { return room };
        panels.set_task(task.map(|t| match t {
            Task::Add if putting => ["Put in place", "target"],
            t => t.face(),
        }));
        panels.set_face(own, face);
        panels.set_talk(talk);
        panels.prepare(ctx, view, room, taken, &offered)
    }

    fn show_panels(&mut self, ui: &mut Ui) {
        // As it was when this picture began: a press in it may have ended it.
        let task = self.task();
        let mut pointed = None;
        let Some(mut panels) = self.panels.take() else { return };
        // The pictures are small while the assistant needs the room in their column.
        let small = self.chat.open && panels.together(Which::Pictures, Which::Assistant);
        panels.show(ui, &mut |which, ui| match which {
            Which::Project => self.project(ui),
            Which::Settings => self.settings(ui),
            Which::Process if self.to_print() => self.printable(ui),
            Which::Process if self.to_mesh() && self.editing && self.question.is_none() => self.edit(ui),
            Which::Process => self.process(ui),
            Which::Measure if self.to_compare() => self.comparison(ui),
            Which::Measure if self.to_features() => self.features(ui),
            Which::Measure => self.measures(ui),
            Which::Pictures => pointed = self.pictures(ui, small),
            Which::Assistant => self.assistant(ui),
            Which::Task => match task {
                Some(Task::Calibrate) => self.calibration(ui),
                Some(Task::Add) => self.add(ui),
                Some(Task::Open) => self.chooser(ui),
                Some(Task::Markers) => self.ticks(ui),
                Some(Task::Bring) => self.bring(ui),
                Some(Task::Finish) => self.complete(ui),
                Some(Task::Report) => self.judge(ui),
                Some(Task::Position | Task::Axes) => self.position(ui),
                None => {}
            },
        });
        if let Some(at) = ui.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None }) {
            self.chat.touched = panels.place(Which::Assistant).is_some_and(|r| r.contains(at));
        }
        if panels.new_talk() {
            self.chat.clear();
        }
        (self.panels, self.pointed) = (Some(panels), pointed);
    }

    /// After everything else is drawn: what was asked of the panels.
    fn finish_panels(&mut self, ui: &mut Ui, now: f64) {
        let task = self.task();
        let Some(panels) = &mut self.panels else { return };
        panels.finish(ui);
        // These two are there when they are needed. Closing them ends what they are for.
        let [no_task, no_chat] = [Which::Task, Which::Assistant].map(|which| {
            let closed = !panels.is_open(which);
            panels.set_open(which, true);
            closed
        });
        if let Some(arranged) = panels.changed() {
            self.prefs.panels = Some(arranged);
        }
        // Once it is let go, not at each step of the way there.
        if let Some(width) = panels.width(Which::Assistant).filter(|_| !ui.input(|i| i.pointer.any_down())) {
            let (host, notice) = (&self.host, &mut self.notice);
            self.chat.resized(width, &mut |what, with| tell(&**host, notice, now, what, with));
        }
        if let Some(task) = task.filter(|_| no_task) {
            self.leave(task, now);
        }
        if no_chat && self.chat.open {
            self.act(&ui.ctx().clone(), "assistant");
        }
        self.stop_calibration(ui.ctx(), now);
    }

    /// What is in the panel for calibrations.
    fn calibration(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        match calibrate::panel(ui, &self.desk, self.saving) {
            Some(Press::Send(what, query)) => self.send(now, &format!("/calibrate/{what}"), query),
            Some(Press::Use(n)) => self.send(now, "/calibrate/use", &n.to_string()),
            Some(Press::Sheet) => {
                self.print_board(ui.ctx());
            }
            Some(Press::Leave) => {
                self.show(None);
                self.tabs.open(Workspace::Scanning, "scan");
            }
            None => {}
        }
    }

    /// Places are being marked on two scans.
    fn matching(&self) -> bool {
        self.status.scan.adding.as_ref().is_some_and(|a| a.points) || self.placing().is_some()
    }

    /// Places are being marked on the scan and its reference, while the card for that is there.
    fn placing(&self) -> Option<&Comparing> {
        let here = self.status.workspace == Workspace::Inspection && self.tabs.now(Workspace::Inspection) == "compare" && self.status.scan.adding.is_none();
        self.status.scan.comparing.as_ref().filter(|c| here && c.shown && c.points())
    }

    /// The scan can be compared with a model now.
    fn compares(&self) -> bool {
        let s = &self.status.scan;
        s.compares && !s.on && s.job.is_none() && s.adding.is_none() && !self.saving && !self.status.shown() && s.frames > 0 && s.model.is_some()
    }

    /// Asks for the file of a model to compare the scan with.
    fn choose_model(&mut self, ctx: &egui::Context) {
        self.saving = true;
        let (chosen, out, ctx) = (self.compare.chosen.0.clone(), self.files.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let ask = rfd::FileDialog::new().set_title("Choose the model of how it should be").add_filter("Models", &["stl", "obj", "ply", "3mf", "step", "stp", "sc", "solidcraft"]);
            if let Some(path) = ask.pick_file() {
                let _unused = chosen.send(path);
            }
            let _unused = out.send(Ok(None));
            ctx.request_repaint();
        });
    }

    fn against(&mut self, ctx: &egui::Context, press: Against) {
        let now = ctx.input(|i| i.time);
        let (path, with) = match press {
            Against::Choose => return self.choose_model(ctx),
            Against::Again => match self.compare.file.clone() {
                Some(file) => ("/compare/open", self.compare.open(&file)),
                None => return,
            },
            Against::Look(what) => ("/compare/look", what),
            Against::Way(k) => ("/compare/place", json!({ "way": k })),
            Against::Points => ("/compare/place", json!({ "points": add::pairs(&self.compare.places) })),
            Against::Within(mm) => ("/compare/result", json!({ "within_mm": mm })),
            Against::Close => ("/compare/close", json!({})),
            Against::Undo => {
                let side = self.status.scan.comparing.as_ref().map_or(0, Comparing::side);
                self.compare.places[side].pop();
                return ctx.request_repaint();
            }
            Against::Report => {
                let host = self.host.clone();
                // The file dialog has asked already whether a file may be replaced.
                return self.store(ctx, format!("{} compared", self.scan_name()), "pdf", "", move |path| host.command("compare.report", &json!({ "path": path, "overwrite": true })).map(|_| ()));
            }
        };
        self.send_with(now, path, "", with.to_string().as_bytes());
    }

    /// The card that compares the scan with a model.
    fn comparison(&mut self, ui: &mut Ui) {
        let shown = self.up_to_date();
        let (now, ready, some) = (self.status.scan.comparing.clone(), self.compares(), self.status.some());
        let mut press = None;
        ui.scope(|ui| {
            if !some {
                ui_kit::status_line(ui, "Open a saved scan, or scan something first.", StatusTone::Dim);
                return;
            }
            press = self.compare.panel(ui, now.as_ref(), ready, shown);
        });
        if let Some(press) = press {
            self.against(&ui.ctx().clone(), press);
        }
    }

    /// The model the state tells of is the one on the screen.
    fn up_to_date(&self) -> bool {
        self.view.shown() && self.shown_version() == self.status.scan.model.map(|m| m.version)
    }

    /// Which scan's places are marked now, once it is the one on the screen: 0 for this one.
    fn marked(&self) -> Option<usize> {
        self.status.scan.adding.as_ref().filter(|a| a.points && self.up_to_date()).map(|a| a.look.min(1))
    }

    /// Adds another scan.
    fn add(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        let (mut back, mut press) = (false, None);
        let (asked, job) = (self.status.scan.adding.clone(), self.status.scan.job.is_some());
        let shown = self.up_to_date();
        let ready = !job && (asked.is_some() || self.status.can(Do::Add));
        let this = self.status.scan.saved.as_ref().map(|s| s.0.as_str());
        ui.scope(|ui| {
            // Esc does not throw away what was pressed.
            back = if asked.is_some() { ui_kit::text_button(ui, "‹ Leave it", true).clicked() } else { back_button(ui) };
            press = ui.add_enabled_ui(ready, |ui| match &asked {
                Some(a) => add::panel(ui, a, &self.places, shown),
                None => add::choose(ui, &self.to_add, this),
            }).inner;
        });
        if back {
            // Also when it is still being looked how they fit. Without any of it, this does nothing.
            press = Some(Add::Stop);
            self.card = None;
        }
        match press {
            Some(Add::Scan(name)) => {
                self.places = Places::default();
                self.send(now, "/add", &escaped_path(Path::new(&name)));
            }
            Some(Add::Look(which)) => self.send(now, "/add/look", which),
            Some(Add::LookWay(k)) => self.send(now, "/add/look", &k.to_string()),
            Some(Add::Way(k)) => self.send(now, "/add/way", &k.to_string()),
            Some(Add::Points) => self.send_with(now, "/add/points", "", json!({ "points": add::pairs(&self.places) }).to_string().as_bytes()),
            Some(Add::Undo) => {
                self.places[asked.map_or(0, |a| a.look.min(1))].pop();
                ui.ctx().request_repaint();
            }
            Some(Add::Stop) => self.send(now, "/add/stop", ""),
            None => {}
        }
    }

    fn make_mesh(&mut self, now: f64, lose_edits: bool) {
        let mut settings = self.make.clone();
        if lose_edits {
            settings.insert("lose_edits".into(), Value::Bool(true));
        }
        self.ask(None);
        self.send_with(now, "/mesh", "", Value::Object(settings).to_string().as_bytes());
    }

    /// Whether the panel of Processing is about the mesh, and not about the points.
    fn to_mesh(&self) -> bool {
        let tab = self.tabs.now(Workspace::Processing);
        self.question == Some(Question::Losing) || tab == "mesh" || tab == "view" && self.status.finished()
    }

    /// The way from the points to a mesh.
    fn process(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        let (mut pressed, mut sent, mut answer) = (false, Vec::new(), None);
        let (shown, boxing, mut boxed) = (self.shown_version(), self.boxing(), None);
        let edits = self.status.scan.edits;
        if self.question == Some(Question::Losing) && !(self.status.scan.unread.is_some() && self.status.can(Do::Mesh)) {
            self.ask(None);
        }
        let status = &self.status;
        let s = &status.scan;
        let (some, theirs) = (status.some(), status.shown());
        let (ready, job) = (status.can(Do::Mesh) && !self.desk.busy(), s.job.as_ref().filter(|j| j.0.contains("mesh")).map(|j| j.1));
        let mesh = self.to_mesh();
        ui.scope(|ui| {
            if theirs || !some {
                let why = match () {
                    () if theirs => "This is the finished model of an EXStar project. It stays as it is; you can measure and save it.",
                    () if s.job.is_some() => "The scan is on its way. How far it is stands at the bottom of the window.",
                    () => "Open a saved scan, or scan something first. Then make its mesh here.",
                };
                ui_kit::status_line(ui, why, StatusTone::Dim);
                return;
            }
            if self.question == Some(Question::Losing) {
                answer = edit::losing(ui, edits, s.unread.as_deref());
                return;
            }
            if mesh {
                pressed = make::panel(ui, &mut self.make, s.mesh.as_ref(), s.spacing, ready, job);
                return;
            }
            let was = usize::from(!s.points);
            let mut at = was;
            ui_kit::with_row_label_tooltip(ui, "What you see of the scan: its points, or a quick surface over them. For the finished one, go to Mesh", |ui| {
                ui_kit::row(ui, "Show", |ui| ui_kit::segmented(ui, &mut at, &["Points", "Surface"], Segments::default()))
            });
            if at != was {
                sent.push(("/result", ["points", "surface"][at].to_string()));
            }
            if let Some(k) = segments(ui, "Refine to, mm", DETAILS.iter().position(|d| *d == s.next_spacing), &["0.5", "1", "2"], "How fine the points are after the next Refine, and in the next new scan") {
                sent.push(("/detail", DETAILS[k].to_string()));
            }
            if let Some(crop) = self.view.crop.as_mut().filter(|_| boxing) {
                boxed = crop::panel(ui, crop, shown, &*self.host);
                // As it was turned or typed.
                self.view.dirty = true;
                return;
            }
            ui.add_enabled_ui(status.can(Do::Stray), |ui| edit::clean(ui, &mut self.tools, s.stray.as_ref()));
            // Of the quick surface; the mesh has its own.
            if at == 1 {
                ui.add_enabled_ui(status.can(Do::Holes), |ui| {
                    if let Some(k) = segments(ui, "Holes", HOLES.iter().position(|h| *h == s.holes), &["Keep", "Small", "All"], "Which holes of the quick surface are filled") {
                        sent.push(("/holes", HOLES[k].into()));
                    }
                });
            }
        });
        for (path, query) in sent {
            self.send(now, path, &query);
        }
        if let Some(cuts) = boxed {
            let crop = self.view.crop.take().filter(|_| cuts);
            self.view.dirty = true;
            if let Some(crop) = crop {
                self.send_with(now, "/cut", "", crop.cut().to_string().as_bytes());
            }
        }
        if answer == Some(false) {
            self.ask(None);
        }
        if answer == Some(true) {
            self.make_mesh(now, true);
        } else if pressed {
            self.act(&ui.ctx().clone(), "make mesh");
        }
    }

    /// What is between two pictures: what the program answered about shapes, and the press that
    /// asks for one. Not with the panel, which may be closed.
    fn attend_features(&mut self, ctx: &egui::Context) {
        if !self.to_features() {
            // The tool belongs to that tab.
            if self.view.tool == Some(Tool::Fit) {
                self.view.pick_up(None);
            }
            return;
        }
        if self.view.tool == Some(Tool::Measure) {
            self.view.pick_up(None);
        }
        let scan = &self.status.scan;
        let none = features::Inspect::default();
        let version = scan.model.filter(|m| m.corners > 0 && !scan.on && scan.job.is_none()).map(|m| m.version);
        if let Some((text, bad)) = self.features.follow(scan.inspect.as_ref().unwrap_or(&none), version) {
            self.notice = Some((text, ctx.input(|i| i.time) + 8.0, bad));
        }
        if self.view.tool == Some(Tool::Fit) && let Some(at) = self.view.pressed.take() && version.is_some() && self.task().is_none() {
            self.features.press(at);
        }
    }

    /// The places pressed on the model while a scan is added or compared. Not with their panels,
    /// which may be folded or closed.
    fn attend_places(&mut self, ctx: &egui::Context) {
        let adding = self.status.scan.adding.as_ref().map(|a| a.points);
        let placing = self.placing().map(Comparing::side);
        let (asked, which) = if adding.is_some() { (adding == Some(true), Which::Task) } else { (placing.is_some(), Which::Measure) };
        // In hand only as long as it is asked for, whatever was done in between.
        if asked != (self.view.tool == Some(Tool::Match)) {
            self.view.pick_up(asked.then_some(Tool::Match));
        }
        // What to press is told there. Folded again after that, it stays so.
        if asked && !std::mem::replace(&mut self.marking, asked) {
            self.bring_up(which);
        }
        self.marking = asked;
        if !asked || self.view.pressed.is_none() {
            return;
        }
        let side = if adding.is_some() { self.marked() } else { placing.filter(|_| self.up_to_date()) };
        let (at, free) = (self.view.pressed.take(), self.status.scan.job.is_none());
        let (Some(at), Some(side)) = (at, side) else { return };
        let places = if adding.is_some() { &mut self.places[side] } else { &mut self.compare.places[side] };
        // A double click is one place, also when it meets two dots next to each other.
        let again = places.last().is_some_and(|p| crate::camera::length(crate::camera::add(*p, at, -1.0)) < 3.0);
        if free && !again && places.len() < add::MOST {
            places.push(at);
            // The marks were drawn before this.
            ctx.request_repaint();
        }
    }

    /// Opens a panel, also when it is folded.
    fn bring_up(&mut self, which: Which) {
        if let Some(panels) = &mut self.panels {
            panels.set_open(which, true);
            panels.unfold(which);
        }
    }

    /// Whether the last move of the scan was by the datums.
    fn lined_up(&self) -> bool {
        self.status.scan.stands.undo.as_ref().is_some_and(|u| u.starts_with("Lined up by"))
    }

    /// Shapes and dimensions.
    fn features(&mut self, ui: &mut Ui) {
        let in_hand = self.view.tool == Some(Tool::Fit);
        ui.scope(|ui| {
            if !self.status.some() {
                ui_kit::status_line(ui, "Open a saved scan, or scan something first.", StatusTone::Dim);
            } else if self.status.scan.on {
                ui_kit::status_line(ui, "Pause the scan to measure it.", StatusTone::Dim);
            } else {
                let none = features::Inspect::default();
                let lined_up = self.lined_up();
                self.features.panel(ui, self.status.scan.inspect.as_ref().unwrap_or(&none), in_hand, lined_up);
            }
        });
    }

    /// How good the scan is, and the way to what helps.
    fn judge(&mut self, ui: &mut Ui) {
        self.report.follow(&self.host, ui.ctx(), &self.status);
        let pressed = self.report.panel(ui, &self.status);
        let Some((place, tab, _)) = pressed.as_deref().and_then(report::way) else { return };
        let now = ui.input(|i| i.time);
        if pressed.as_deref() == Some("scan.check") && !self.status.scan.checking {
            self.send(now, "/check", "on");
        }
        let there = PLACES.iter().position(|p| p.id == place).map(|k| [Workspace::Scanning, Workspace::Processing, Workspace::Inspection][k]);
        self.bound = there.map(|w| (w, tab));
        if there != Some(self.status.workspace) {
            self.send(now, "/workspace", place);
        }
    }

    /// The steps to a finished mesh, and then how good it is.
    fn complete(&mut self, ui: &mut Ui) {
        let (ctx, now) = (ui.ctx().clone(), ui.input(|i| i.time));
        match self.finish.panel(ui, &self.status, &mut self.make) {
            Some(finish::Press::Go) => self.finish.start(&self.host, &ctx, &self.status, &self.make),
            Some(finish::Press::Stop) => {
                self.finish.stop();
                if self.status.job().is_some() {
                    self.send(now, "/cancel", "");
                }
            }
            Some(finish::Press::Uncut) => self.send(now, "/uncut", ""),
            Some(finish::Press::Again) => self.finish.again(&self.status),
            Some(finish::Press::Leave) => self.show(None),
            None => {}
        }
        if self.finish.told() {
            ui.add_space(Tokens::get().space_6);
            ui_kit::section_heading(ui, "How good it is");
            self.judge(ui);
        }
    }

    /// Opens the tab one was on the way to, and hears how the steps go.
    fn arrive(&mut self, ctx: &egui::Context) {
        if self.finish.follow(&self.status) && !self.shows(Task::Finish) {
            self.notice = Some(("The scan is finished as far as was ticked. Press Finish to see what came out".into(), ctx.input(|i| i.time) + 10.0, false));
        }
        if let Some((_, tab)) = self.bound.take_if(|(place, _)| *place == self.status.workspace) {
            self.open_tab(ctx, tab);
        }
    }

    /// What measures.
    fn measures(&mut self, ui: &mut Ui) {
        if let Some(m) = self.status.scan.model.filter(|_| !self.status.scan.on) {
            self.measure.follow(&self.host, ui.ctx(), m.version);
        }
        let mut save = false;
        let (between, can_save) = (self.view.distance_between(), !self.saving);
        ui.scope(|ui| {
            if !self.status.some() {
                ui_kit::status_line(ui, "Open a saved scan, or scan something first.", StatusTone::Dim);
                return;
            }
            save = self.measure.panel(ui, between, &self.status.scan, self.view.tool == Some(Tool::Measure), self.status.finished(), can_save);
        });
        if save {
            self.save_cut(&ui.ctx().clone());
        }
    }

    /// Asks where to, then saves the outline that is drawn.
    fn save_cut(&mut self, ctx: &egui::Context) {
        if let Some((at, work)) = self.measure.save() {
            let host = self.host.clone();
            self.store(ctx, format!("{} {at}", self.scan_name()), "dxf", "", move |path| work(&*host, path));
        }
    }

    /// Moves and turns the scan.
    fn position(&mut self, ui: &mut Ui) {
        let (ready, current) = (self.status.can(Do::Position), self.up_to_date());
        let mut tool = self.view.tool;
        if tool == Some(Tool::Zero)
            && let (Some(at), true, Some(m)) = (self.view.pressed.take(), ready && current, self.status.scan.model)
        {
            tool = tool.filter(|_| !self.place.take(ui.ctx(), at, m.version));
        }
        let back = back_button(ui);
        let (place, stands) = (&mut self.place, &self.status.scan.stands);
        ui.add_enabled_ui(ready, |ui| place.panel(ui, stands, &mut tool));
        if tool != self.view.tool {
            self.view.pick_up(tool);
        }
        if back {
            self.show(None);
        }
    }

    /// What works on the mesh.
    fn edit(&mut self, ui: &mut Ui) {
        let back = escaped(ui.ctx());
        let (e, before) = (self.status.scan.edit.clone().unwrap_or_default(), self.tools.in_hand());
        let ready = self.status.can(Do::Edit);
        let press = ui.add_enabled_ui(ready, |ui| cards::panel(ui, &mut self.tools, &e)).inner;
        if self.tools.in_hand() != before {
            self.view.pick_up(self.tools.in_hand());
        }
        match press {
            Some(edit::Press::SavePart) => self.act(&ui.ctx().clone(), "save part"),
            Some(press) => self.tools.send(press),
            None => {}
        }
        if back {
            self.leave_editing();
        }
    }

    /// What to ask before the mesh is saved for printing, if it is not known to be fit for it.
    fn before_printing(&self) -> Option<(String, [&'static str; 2], Option<dfm::Press>)> {
        dfm::before_saving(&self.print, self.ways(), self.status.scan.edit.as_ref().and_then(|e| e.print.as_ref()))
    }

    fn ways(&self) -> &[dfm::Process] {
        self.status.scan.edit.as_ref().map_or(&[], |e| &e.processes)
    }

    fn print(&self, press: dfm::Press) {
        let (path, body) = self.print.ask(press, self.ways());
        self.tools.ask(path, body, 0);
    }

    /// What belongs to the card for printing ends when one leaves it.
    fn attend_print(&mut self, ctx: &egui::Context) {
        let here = self.to_print() && self.status.workspace == Workspace::Processing;
        // Not at each step while a number is dragged.
        if !ctx.input(|i| i.pointer.any_down()) {
            self.prefs.print = self.print.keep();
        }
        if self.question == Some(Question::Flat) && (!here || self.view.slice.is_none()) {
            self.ask(None);
        }
        if std::mem::replace(&mut self.printing, here) && !here && self.status.scan.edit.as_ref().is_some_and(|e| e.walls.is_some()) {
            self.tools.ask("/edit/walls", serde_json::json!({ "on": false }), 0);
        }
    }

    /// The card for getting the mesh ready to be printed.
    fn printable(&mut self, ui: &mut Ui) {
        let (ready, made) = (self.status.can(Do::Edit), self.status.scan.mesh.as_ref().is_some_and(|m| m.current));
        let unfit = if let Some(Question::Unfit(kind)) = self.question { Some(kind) } else { None };
        let question = unfit.and_then(|kind| Some((kind, self.before_printing()?)));
        let (print, ways) = (self.status.scan.edit.as_ref().and_then(|e| e.print.clone()), self.ways().to_vec());
        let (mut press, mut save, mut looks) = (None, None, false);
        if let (true, Some(slice), Some(bounds)) = (self.question == Some(Question::Flat) && made, self.view.slice, self.view.bounds()) {
            let mut now = slice;
            let mut answer = None;
            ui.add_enabled_ui(ready, |ui| answer = dfm::flat(ui, &mut now, bounds));
            (self.view.slice, self.view.dirty) = (Some(now), self.view.dirty || now != slice);
            if let Some(cut) = answer {
                if cut {
                    let (path, body) = dfm::cut(now, bounds);
                    self.tools.ask(path, body, 0);
                }
                self.ask(None);
                self.flat_was = None;
            }
            return;
        }
        ui.scope(|ui| {
            if !made {
                ui_kit::status_line(ui, "Make the mesh first. Then get it ready for the printer here.", StatusTone::Dim);
                return;
            }
            ui.add_enabled_ui(ready, |ui| match &question {
                Some((kind, (text, [first, all_the_same], then))) => {
                    crate::themes::status_line(ui, text, StatusTone::Warning);
                    ui.add_space(Tokens::get().space_6);
                    match edit::pair(ui, [("fit first", *first, true, ui_kit::Button::Primary, ""), ("save unfit", *all_the_same, true, ui_kit::Button::Normal, "")]) {
                        Some(0) => (press, looks) = (*then, true),
                        Some(_) => save = Some(*kind),
                        None => {}
                    }
                }
                None => press = dfm::panel(ui, &mut self.print, &ways, print.as_ref()),
            });
        });
        if unfit.is_some() && (looks || press.is_some() || save.is_some() || question.is_none()) {
            self.ask(None);
        }
        if let Some(press) = press {
            self.print(press);
        }
        if let Some(kind) = save {
            self.save(&ui.ctx().clone(), kind);
        }
    }

    /// Hands on what the tools for the mesh did in the 3D view.
    fn choose(&mut self) {
        let (painted, pressed) = (std::mem::take(&mut self.view.painted), self.view.pressed.take());
        // Only the mesh itself can be chosen from, not the points.
        // A stroke that changes the surface goes on while the one before is worked on.
        let waits = self.tools.does() > 0 && self.status.scan.edit.as_ref().is_some_and(|e| e.long.is_some()) && self.status.scan.mesh.as_ref().is_some_and(|m| m.current);
        if !(self.status.can(Do::Edit) || waits) || !self.status.scan.mesh.as_ref().is_some_and(|m| m.shown) {
            return self.tools.forget();
        }
        if !painted.is_empty() {
            self.tools.paint(&painted, std::mem::take(&mut self.view.begins), self.view.away);
        }
        if !self.view.paints() {
            self.tools.brushed(self.view.away);
        }
        if let (Some(at), Some(tool)) = (pressed, self.view.tool) {
            self.tools.press(tool, at, self.view.away);
        }
    }

    /// The live pictures. Returns the place on the depth picture that the pointer is on.
    fn pictures(&mut self, ui: &mut Ui, small: bool) -> Option<[f64; 2]> {
        let mut pointed = None;
        if !self.status.running() {
            ui_kit::status_line(ui, "What the scanner sees shows here while its lights are on.", StatusTone::Dim);
            return None;
        }
        let (whole, gap) = (ui.available_width(), Tokens::get().space_8);
        let rows: &[&[(usize, &str)]] = if small { &[&PICTURES[..2], &PICTURES[2..]] } else { &[&PICTURES[..1], &PICTURES[1..2], &PICTURES[2..]] };
        for &pair in rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                let wide = ((whole + gap) / pair.len() as f32 - gap).floor();
                for &(k, label) in pair {
                    let response = self.picture(ui, k, label, wide);
                    if k == DEPTH && self.status.shows(k) && let Some([near, far]) = self.view.depth().map(|d| d.colours) {
                        self.scale(ui, response.rect, near, far);
                    }
                    if k == DEPTH && let Some(p) = response.hover_pos() {
                        let at = (p - response.rect.min) / response.rect.size();
                        pointed = Some([f64::from(at.x), f64::from(at.y)]);
                    }
                    if response.clicked() {
                        self.big = if self.big == Some(k) { None } else { Some(k) };
                    }
                }
            });
        }
        pointed
    }

    fn assistant(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        self.chat.view = self.view.seen();
        let (host, notice) = (self.host.clone(), &mut self.notice);
        self.chat.panel(ui, &mut |what, with| tell(&*host, notice, now, what, with));
        if let Some(place) = self.chat.go.take() {
            self.show_place(place, now);
        }
        if let Some(path) = self.chat.show.take()
            && !show_file(&path)
        {
            self.notice = Some((format!("{} is not there any more", path.display()), now + 5.0, true));
        }
    }

    /// Turns the view to a place that an answer names, and puts a ring around it.
    fn show_place(&mut self, place: Named, now: f64) {
        let scan = &self.status.scan;
        let why = if scan.model.is_none() {
            "There is no scan to show this on"
        } else if place.scan != scan.start {
            "This was said about another scan than the one that is open"
        } else if scan.on {
            "Pause the scan first: the view goes with the scanner"
        } else {
            ""
        };
        if !why.is_empty() {
            self.notice = Some((why.into(), now + 5.0, true));
            return;
        }
        (self.first.open, self.big) = (false, None);
        let seen = self.view.seen();
        let [yaw, pitch] = place.from.unwrap_or_else(|| ["yaw", "pitch"].map(|k| seen[k].as_f64().unwrap_or(20.0)));
        self.view.look(&Ask { count: 0, yaw, pitch, centre: Some(place.at), width: place.width }, now);
        self.pointed_out = Some((place.at, now + POINTED));
    }

    fn picture(&self, ui: &mut Ui, k: usize, label: &str, width: f32) -> egui::Response {
        let t = Tokens::get();
        let (rect, response) = ui.allocate_exact_size(vec2(width, (width * 0.8).round()), Sense::click());
        let p = ui.painter();
        p.rect_filled(rect, t.radius_sm, if self.images[k].is_some() { Color32::BLACK } else { t.field });
        let on = self.status.shows(k);
        match &self.images[k] {
            Some(image) => {
                egui::Image::new(image).corner_radius(t.radius_sm).paint_at(ui, rect);
                // With the colour light off they are found in the left infrared picture.
                if k == if self.status.color { COLOR } else { LEFT } {
                    self.seen(&p.with_clip_rect(rect), rect);
                }
                // Where the calibration board was found.
                for [x, y] in self.desk.guide.iter().filter(|_| k == LEFT).flat_map(|g| &g.dots) {
                    p.circle_stroke(rect.min + vec2(*x, *y) * rect.size(), (rect.width() * 0.014).max(1.5), Stroke::new(1.0, KNOWN));
                }
            }
            None => {
                let why = match self.status.running() {
                    false => self.status.lights(),
                    true if !on => "Colour light off",
                    true => "No picture yet",
                };
                p.text(rect.center(), Align2::CENTER_CENTER, why, FontId::proportional(t.font_small), readable(t.text_dim, t.field, 4.5));
            }
        }
        let rate = match (on, self.status.fps[k]) {
            (true, fps) if fps > 0.0 && self.status.phase == "on" => format!("{fps:.1} fps"),
            _ => String::new(),
        };
        let small = FontId::proportional(t.font_small);
        for (at, align, text) in [(rect.left_top() + vec2(6.0, 5.0), Align2::LEFT_TOP, label), (rect.right_top() + vec2(-6.0, 5.0), Align2::RIGHT_TOP, &rate)] {
            let laid = p.layout_no_wrap(text.to_string(), small.clone(), Color32::WHITE);
            let place = align.anchor_size(at, laid.size());
            if !text.is_empty() && (align == Align2::LEFT_TOP || width > 150.0) {
                p.rect_filled(place.expand2(vec2(4.0, 1.0)), 3.0, Color32::from_black_alpha(140));
                p.galley(place.min, laid, Color32::WHITE);
            }
        }
        let edge = if self.big == Some(k) || response.hovered() { readable(t.form_primary, t.panel, 2.5) } else { t.border };
        p.rect_stroke(rect, t.radius_sm, Stroke::new(1.0, edge), StrokeKind::Inside);
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    }

    /// Rings the stickers and tags on the picture they were found in; brighter those the scan knows.
    fn seen(&self, p: &egui::Painter, rect: Rect) {
        let on = |a: [f64; 2]| rect.min + vec2(a[0] as f32, a[1] as f32) * rect.size();
        for mark in &self.marks {
            let color = mark_color(mark.known, mark.at.len() == 1);
            let at: Vec<Pos2> = mark.at.iter().map(|a| on(*a)).collect();
            match (at[..].len(), mark.id) {
                (1, _) => sticker(p, at[0], mark.edge.iter().map(|a| on(*a)).collect(), color),
                (_, id) => tag(p, &at, id, color),
            }
        }
    }

    /// What the colours of the depth picture mean.
    fn scale(&self, ui: &Ui, picture: Rect, near: f64, far: f64) {
        let (p, font) = (ui.painter(), FontId::proportional(Tokens::get().font_small));
        let line = Rect::from_min_max(picture.left_bottom() + vec2(1.0, -19.0), picture.right_bottom() - vec2(1.0, 1.0));
        p.rect_filled(line, 0.0, Color32::from_black_alpha(140));
        let left = p.text(line.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, format!("{near:.0}"), font.clone(), Color32::WHITE);
        let right = p.text(line.right_center() - vec2(6.0, 0.0), Align2::RIGHT_CENTER, format!("{far:.0} mm"), font, Color32::WHITE);
        let colors = [Color32::RED, Color32::YELLOW, Color32::GREEN, Color32::from_rgb(0, 255, 255), Color32::BLUE];
        gradient(p, Rect::from_min_max(pos2(left.right() + 8.0, line.center().y - 3.0), pos2(right.left() - 8.0, line.center().y + 3.0)), &colors);
    }

    /// The one thing worth knowing now, in big letters, and its colour.
    fn say(&self, t: &Tokens) -> Option<(String, Color32)> {
        let s = &self.status;
        if s.lost() {
            Some((s.progress(), t.error))
        } else if let (true, false, true, Some(hint)) = (s.scan.on, s.scan.resting, s.some(), &s.scan.hint) {
            Some((hint.clone(), t.text))
        } else if let Some(said) = self.gaps() {
            Some((said, t.text))
        } else if s.scan.on && s.scan.resting {
            Some(("Pick up the scanner".into(), t.text))
        } else if s.scan.on && !s.some() {
            Some((s.progress(), t.text))
        } else if !s.scan.on && !s.some() && !self.shows(Task::Calibrate) {
            Some(("Press Scan, or the middle button on the scanner".into(), t.text))
        } else {
            None
        }
    }

    /// What was found out about gaps in the scan, once someone asked.
    fn gaps(&self) -> Option<String> {
        let s = &self.status;
        match s.thin() {
            _ if !s.scan.checking || self.shows(Task::Calibrate) || !s.scanning() => None,
            Some(thin) => Some(thin.advice.clone()).filter(|a| !a.is_empty()),
            // On a large scan this takes some seconds.
            None if s.scan.thin.is_none() => Some("Looking for gaps…".into()),
            None => None,
        }
    }

    /// How far to hold the scanner. Gives the height under it, where there is room again.
    fn gauge(&self, ui: &Ui, room: Rect) -> f32 {
        let t = Tokens::get();
        let said = self.say(&t);
        let found = self.found.filter(|_| self.status.phase == "on");
        if found.is_none() && (said.is_none() || !self.status.scan.on && self.gaps().is_none()) {
            return room.top();
        }
        let width = room.width().clamp(120.0, 360.0);
        // In the middle of the view, but beside what stands in its corner when it gets narrow.
        let aside = ((room.width() - width) / 2.0).max(0.0);
        let x = room.center().x + (self.view.free.center().x - room.center().x).clamp(-aside, aside);
        let rect = Rect::from_center_size(pos2(x, room.top() + 24.0), vec2(width, 48.0));
        let p = ui.painter();
        let clear = |color| readable(color, t.overlay, 4.5);
        // With the lights off there is no distance to tell.
        let mut below = if found.is_some() { rect.bottom() + 8.0 } else { rect.top() };
        if let Some((next, color)) = said.map(|(next, color)| (next, clear(color))) {
            // Seen from where one stands with the scanner.
            let widest = 2.0 * (rect.center().x - room.left()).min(room.right() - rect.center().x) - 28.0;
            let mut job = egui::text::LayoutJob::simple(next, ui_kit::type_face::semibold(t.font_title), color, widest.clamp(120.0, 520.0));
            job.halign = egui::Align::Center;
            let laid = p.layout_job(job);
            let card = Rect::from_min_size(pos2(rect.center().x - laid.size().x / 2.0 - 14.0, below), laid.size() + vec2(28.0, 14.0));
            p.rect(card, t.radius_lg, t.overlay, Stroke::new(1.0, color.gamma_multiply(0.6)), StrokeKind::Inside);
            p.galley(card.center_top() + vec2(0.0, 7.0), laid, color);
            below = card.bottom() + 8.0;
        }
        let Some((_, middle)) = found else { return below };
        // Programs without a list do not look for any.
        let seen = if self.markers.is_empty() || self.shows(Task::Calibrate) { String::new() } else { self.status.in_view() };
        if !seen.is_empty() {
            let color = clear(if self.status.seen.is_some() { t.text } else { t.warning });
            let laid = p.layout_no_wrap(seen, FontId::proportional(t.font_label), color);
            let card = Rect::from_center_size(pos2(rect.center().x, below + 13.0), vec2(laid.size().x + 24.0, 26.0));
            p.rect(card, t.radius_lg, t.overlay, Stroke::new(1.0, t.border), StrokeKind::Inside);
            p.galley(card.center() - laid.size() / 2.0, laid, color);
            below = card.bottom() + 8.0;
        }
        p.rect(rect, t.radius_lg, t.overlay, Stroke::new(1.0, t.border), StrokeKind::Inside);
        let text = middle.map_or("Nothing in range".to_string(), |mm| format!("{mm} mm · {}", advice(mm)));
        p.text(rect.center_top() + vec2(0.0, 15.0), Align2::CENTER_CENTER, text, ui_kit::type_face::semibold(t.font_heading), t.text);
        let track = Rect::from_min_size(rect.left_bottom() + vec2(16.0, -18.0), vec2(rect.width() - 32.0, 7.0));
        let x = |mm: f32| track.left() + ((mm - 180.0) / 820.0).clamp(0.0, 1.0) * track.width();
        let (bad, fair, good) = (Color32::from_rgb(214, 92, 84), Color32::from_rgb(226, 178, 80), Color32::from_rgb(86, 178, 112));
        for (from, to, color) in [(180.0, 230.0, bad), (230.0, 280.0, fair), (280.0, 550.0, good), (550.0, 700.0, fair), (700.0, 1000.0, bad)] {
            p.rect_filled(Rect::from_x_y_ranges(x(from)..=x(to) - 1.0, track.y_range()), 2.0, color.gamma_multiply(0.85));
        }
        if let Some(mm) = middle {
            let mark = Rect::from_center_size(pos2(x(mm as f32), track.center().y), vec2(5.0, 17.0));
            p.rect(mark, 2.5, Color32::WHITE, Stroke::new(1.0, Color32::from_black_alpha(160)), StrokeKind::Outside);
        }
        below
    }

    /// What stands in the corner of the 3D view, and what is pressed on it.
    /// What was pressed or chosen for the view's corner.
    fn navigate(&mut self, act: Act, now: f64) {
        let fit = self.prefs.navigator().fit;
        match act {
            Act::Drag(dx, dy) => self.view.turn(dx, dy, now),
            Act::Axis(direction) => self.view.snap(direction, fit, now),
            Act::Side(direction) => self.view.face(direction, fit, now),
            Act::Turn(turn) => self.view.turn_by(turn, fit, now),
            Act::Home => self.view.home(now),
            Act::Solid(solid) => self.prefs.navigator().solid = solid,
            Act::Corner(corner) => self.prefs.navigator().corner = corner,
            Act::UseScan => self.use_scan(now),
            Act::Preferences => self.prefs.open_page(&self.status, "prefs:page:Navigation"),
        }
    }

    fn compass(&mut self, ui: &mut Ui, centre: Pos2, now: f64) {
        let (set, axes) = (self.prefs.navigator().clone(), self.view.camera.axes());
        let free = !Menu::any_open(ui.ctx());
        if let Some(act) = self.navigator.show(ui, &set, axes, centre, free) {
            self.navigate(act, now);
        }
    }

    /// Keeps a small copy of the scan that is open, to stand in the corner.
    fn use_scan(&mut self, now: f64) {
        let made = self.host.model().ok_or_else(|| "Open a scan first".to_string()).and_then(|m| Body::of_scan(&*m));
        match made {
            Ok(body) => {
                let set = self.prefs.navigator();
                (set.body, set.scan, set.solid) = (Some(Arc::new(body)), true, true);
            }
            Err(why) => self.notice = Some((why, now + 8.0, true)),
        }
    }

    fn navigation(&mut self, ui: &mut Ui, bottom: Pos2) {
        let colours = COLOURS.iter().find(|c| c.0 == self.view.colours).unwrap_or(&COLOURS[0]);
        let metrics = ui_kit::NavigationMetrics::for_size(ui_kit::NavigationSize::Regular);
        let buttons = [("home", "Home view", "home", false, false), ("fit", "Show everything", "fit", false, false), ("held", "From the scanner", "handheld", self.view.held, false), ("colours", colours.1, "colours", false, true)];
        let font = FontId::proportional(Tokens::get().font_label);
        let label = ui.painter().layout_no_wrap(colours.1.to_string(), font.clone(), Color32::WHITE).size().x;
        let wide = |menu: bool| if menu { metrics.button + label + 26.0 } else { metrics.button };
        let inset = ui_kit::NAV_BORDER + ui_kit::NAV_PADDING;
        let total = buttons.iter().map(|b| wide(b.4) + ui_kit::NAV_GAP).sum::<f32>() - ui_kit::NAV_GAP + 2.0 * inset;
        let rect = Rect::from_min_size(bottom - vec2((total / 2.0).round(), metrics.height()), vec2(total, metrics.height()));
        // Under a panel there is nothing to press. All of it is in the tab View, too.
        let Some(rect) = self.panels.as_ref().map_or(Some(rect), |p| p.beside(rect, self.view.free)) else { return };
        let mut pressed = None;
        egui::Area::new(Id::unique("navigation")).order(egui::Order::Middle).movable(false).fixed_pos(rect.min).show(ui.ctx(), |ui| {
            ui.allocate_rect(rect, Sense::click());
            ui_kit::navigation_surface(ui, rect, ui_kit::NavigationSize::Regular, false);
            let mut x = rect.left() + inset;
            for (id, name, icon, selected, menu) in buttons {
                let place = Rect::from_min_size(pos2(x, rect.top() + inset), vec2(wide(menu), metrics.button));
                x = place.right() + ui_kit::NAV_GAP;
                let kind = if menu { ui_kit::NavigationKind::Menu } else if id == "held" { ui_kit::NavigationKind::Toggle } else { ui_kit::NavigationKind::Action };
                let response = ui_kit::navigation_button(ui, place, ui_kit::NavigationButton { id, label: name, icon, selected, kind, labels: menu, menu });
                if menu {
                    let items: Vec<_> = COLOURS.iter().map(|(c, name, id)| Item::action(id, name, "").checked(*c == self.view.colours)).collect();
                    if let Some(c) = Menu::button_items(&response, &items).and_then(|i| COLOURS.iter().find(|c| c.2 == i.id)) {
                        self.view.colours = c.0;
                        self.view.dirty = true;
                    }
                } else if response.clicked() {
                    pressed = Some(format!("view {id}"));
                }
            }
        });
        if let Some(id) = pressed {
            self.act(&ui.ctx().clone(), &id);
        }
        if self.big.is_none() && self.view.colours == Colours::Quality && !self.view.tinted && !self.view.even && !self.view.walls && self.view.joining && self.status.scan.model.is_some() {
            legend(ui, rect.center_top() - vec2(0.0, 22.0), ["Seen little", "well"], &[Color32::from_rgb(232, 82, 74), Color32::from_rgb(242, 194, 79), Color32::from_rgb(79, 176, 110)]);
        }
        if self.big.is_none() && self.view.marks_lacking() {
            key(ui, rect.center_top() - vec2(0.0, 22.0), &[("Seen little", ORANGE), ("Not scanned", RED)]);
        }
        if let Some(walls) = self.status.scan.edit.as_ref().and_then(|e| e.walls).filter(|_| self.big.is_none()) {
            legend(ui, rect.center_top() - vec2(0.0, 22.0), ["Walls 0 mm", &format!("{:.1} mm or more", walls[1])], &dfm::thickness(walls));
        }
    }

    fn strip(&mut self, ui: &mut Ui, bounds: Rect) {
        let t = Tokens::get();
        let now = ui.input(|i| i.time);
        let job = self.status.job().cloned();
        let mut cancel = false;
        Panel::bottom_strip(ui, "strip", bounds, STRIP, |ui| {
            let rect = ui.max_rect().shrink2(vec2(t.space_8, 0.0));
            let font = FontId::proportional(t.font_label);
            let hint = match self.view.tool {
                _ if self.shows(Task::Calibrate) && self.desk.guide.is_some() => "Drag to turn the drawing",
                Some(Tool::Cut | Tool::Lasso) if self.view.shape() == sketch::Shape::Polygon => "Wheel to zoom, middle-drag to move, Backspace takes a corner back",
                Some(Tool::Cut) if self.view.cuts_by_brush() => "[ and ] set how wide it is. Wheel to zoom, middle-drag to move",
                Some(Tool::Cut) => "Wheel to zoom, middle-drag to move, Esc ends",
                Some(Tool::Brush) if self.tools.does() > 0 => "Paint over the surface, it changes when you let go. Right-drag turns, wheel zooms",
                Some(Tool::Brush) => "Paint to choose, Ctrl takes away. Right-drag turns, wheel zooms",
                Some(Tool::Lasso) => "Ctrl takes away from what is chosen. Wheel to zoom, middle-drag to move",
                Some(Tool::Area | Tool::Piece) => "Press a place to choose, Ctrl takes away. Drag still turns",
                Some(Tool::Bridge) => "Press two places at the edge of a hole. Drag still turns",
                Some(Tool::Match) if self.status.scan.adding.is_none() => "Press the same places on the scan and on the model. Drag still turns",
                Some(Tool::Match) => "Press the same places on both scans. Drag still turns",
                Some(Tool::Measure) => "Press two points of the model. Drag still turns, Esc ends",
                Some(Tool::Fit) => "Press the surface the shape belongs to. Drag still turns, Esc ends",
                Some(Tool::Zero) => self.place.asks(),
                None => "Drag to turn, wheel to zoom, middle-drag to move",
            };
            let lost = self.status.lost();
            let (text, color) = match self.status.progress() {
                text if text.is_empty() => (if self.desk.busy() { "Calibrating" } else { "Ready" }.to_string(), t.text_dim),
                text => (text, if lost { readable(t.error, t.panel, 4.5) } else { t.text }),
            };
            let face = ui_kit::type_face::medium(t.font_label);
            let mut right = hint.to_string();
            if self.view.joining || self.view.empty() {
                let grid = format!("{} mm grid", grid_step(self.view.camera.distance));
                let wide = |text: &str, font: &FontId| ui.painter().layout_no_wrap(text.to_string(), font.clone(), color).size().x;
                right = format!("{right}   ·   {grid}");
                // How to turn the view is said again and again; what was scanned is not cut off for it.
                if self.view.tool.is_none() && job.is_none() && 18.0 + wide(&text, &face) + t.space_16 + wide(&right, &font) > rect.width() {
                    right = grid;
                }
            }
            if let Some(times) = &self.times {
                let mean = times.iter().sum::<f32>() / times.len().max(1) as f32;
                right = format!("{:.1} ms, slowest {:.1}   ·   {right}", mean * 1000.0, times.iter().copied().fold(0.0, f32::max) * 1000.0);
            }
            let end = ui.painter().text(rect.right_center(), Align2::RIGHT_CENTER, right, font.clone(), t.text_dim);
            let room = Rect::from_min_max(rect.min, pos2(end.left() - t.space_16, rect.bottom()));
            if let Some((what, share)) = job {
                ui.scope_builder(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                    cancel = ui_kit::progress_action(ui, "job", &what, &format!("{:.0} %", share * 100.0), share as f32, "Cancel").clicked();
                });
                return;
            }
            let dot = if lost { readable(t.error, t.panel, 3.0) } else if self.status.scan.on && !self.status.scan.resting { readable(t.agent_ok, t.panel, 3.0) } else { t.icon.gamma_multiply(0.5) };
            ui.painter().circle_filled(room.left_center() + vec2(5.0, 0.0), 4.0, dot);
            let mut line = egui::text::LayoutJob::simple_singleline(text, face, color);
            line.wrap = egui::text::TextWrapping::truncate_at_width((room.width() - 18.0).max(0.0));
            let line = ui.painter().layout_job(line);
            ui.painter().galley(pos2(room.left() + 18.0, room.center().y - line.size().y / 2.0), line, color);
        });
        if cancel {
            // No other step is to begin after the one that is stopped here.
            self.finish.stop();
            self.send(now, "/cancel", "");
        }
    }

    /// What to do first, while there is nothing else to see.
    fn welcome(&mut self, ui: &Ui, free: Rect) {
        let s = &self.status;
        if s.phase != "off" || s.some() || s.scan.beside > 0 || s.scan.job.is_some() || self.shows(Task::Calibrate) || self.shows(Task::Open) {
            return;
        }
        let (title, text, first) = match s.scanner {
            _ if !s.scanning() => ("No scan yet", "Open a saved one, or go to Scanning and make one.", "Go to Scanning"),
            true => ("Ready to scan", "Press Scan and move slowly around the object, 30 to 50 cm away. A recording is scanned from its beginning. Start only shows the pictures.", "Scan"),
            false => ("No scanner found", "Plug the scanner in, wait a few seconds, then press Connect. Saved scans open without it.", "Connect"),
        };
        let t = Tokens::get();
        let inner = 336.0_f32.min(free.width() - 40.0);
        let laid = ui.painter().layout(text.to_string(), FontId::proportional(t.font_label), t.text_dim, inner);
        let rect = Rect::from_center_size(free.center(), vec2(inner + 40.0, laid.size().y + 124.0));
        let mut chosen = None;
        card(ui, "welcome", rect, Surface::Chrome, |ui| {
            let at = rect.min + vec2(20.0, 18.0);
            ui.painter().text(at, Align2::LEFT_TOP, title, ui_kit::type_face::semibold(t.font_title), t.text);
            let below = at.y + 32.0 + laid.size().y + 16.0;
            ui.painter().galley(at + vec2(0.0, 32.0), laid, t.text_dim);
            let place = |x: f32, width: f32| Rect::from_min_size(pos2(at.x + x, below), vec2(width, 32.0));
            let what = if !s.scanning() { "scanning" } else if s.scanner { "scan" } else { "start" };
            ui.add_enabled_ui(self.command(what).0, |ui| {
                if ui_kit::button_at(ui, "first", place(0.0, 130.0), first, ui_kit::Button::Primary).clicked() {
                    chosen = Some(what);
                }
            });
            if ui_kit::button_at(ui, "open", place(138.0, 150.0), "Open a saved scan…", ui_kit::Button::Normal).clicked() {
                chosen = Some("open");
            }
        });
        if let Some(id) = chosen {
            self.act(&ui.ctx().clone(), id);
        }
    }

    /// Over the empty table, what comes next, until the scanner sees something.
    fn next_step(&self, ui: &Ui, free: Rect) {
        let s = &self.status;
        if s.some() || !self.view.empty() || self.shows(Task::Calibrate) {
            return;
        }
        let says = match &*s.phase {
            "on" if s.scan.on => "Nothing seen yet. Hold the scanner 30 to 50 cm from the object",
            "on" => "Hold the scanner 30 to 50 cm from the object, then press Scan",
            "starting" => "The scanner is starting",
            _ => return,
        };
        let t = Tokens::get();
        let laid = ui.painter().layout(says.into(), FontId::proportional(t.font_body), t.text, (free.width() - 40.0).max(80.0));
        // Above the middle, where the axes cross.
        let place = Rect::from_center_size(free.center() - vec2(0.0, 60.0), laid.size() + vec2(28.0, 14.0));
        ui.painter().rect(place, t.radius_md, t.overlay, Stroke::new(1.0, t.border), StrokeKind::Inside);
        ui.painter().galley(place.center() - laid.size() / 2.0, laid, t.text);
    }

    /// The Preferences window, and all that what is set there does.
    fn preferences(&mut self, ctx: &egui::Context, now: f64) {
        let was = self.prefs.open();
        if was {
            self.prefs.facts.spacing = self.status.scan.spacing;
            self.prefs.facts.calibration = self.desk.in_use();
            self.prefs.outside.told.clone_from(&self.status.outside);
        }
        if std::mem::take(&mut self.chat.wants) {
            self.prefs.show_assistant(&self.status);
        }
        // Lent to its page.
        std::mem::swap(&mut self.chat, &mut self.prefs.chat);
        let (asks, ask) = self.prefs.show(ctx);
        std::mem::swap(&mut self.chat, &mut self.prefs.chat);
        for (what, with) in std::mem::take(&mut self.prefs.told) {
            tell(&*self.host, &mut self.notice, now, &what, with);
        }
        for (id, with) in std::mem::take(&mut self.prefs.outside.asks) {
            if let Err(why) = self.host.command(id, &with) {
                self.notice = Some((why, now + 8.0, true));
            }
        }
        // Also when another page is shown, however one got there.
        let (host, notice) = (self.host.clone(), &mut self.notice);
        self.chat.settings_left(ctx, &mut |what, with| tell(&*host, notice, now, what, with));
        for (path, query) in asks.sent {
            self.send(now, path, &query);
        }
        if let Some(usual) = asks.usual {
            self.host.usual(&usual);
        }
        // A mesh that is there has settings of its own.
        if std::mem::take(&mut self.prefs.mesh_set) && self.status.scan.mesh.is_none() {
            self.make.clone_from(self.prefs.mesh());
        }
        if was {
            // The keys are for that window alone.
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { .. })));
        }
        match ask {
            Some(prefs::Ask::Folder) => show_folder(&self.host.scans().0),
            Some(prefs::Ask::Tell(said)) => {
                self.notice = match said {
                    Ok(told) => told.map(|told| (told, now + 6.0, false)),
                    Err(why) => Some((why, now + 10.0, true)),
                }
            }
            Some(prefs::Ask::Calibrate) if !self.shows(Task::Calibrate) => self.act(ctx, "calibrate"),
            Some(prefs::Ask::UseScan) => self.use_scan(now),
            _ => {}
        }
        self.prefs.wear(ctx);
        let paper = prefs::paper();
        if let Some(d) = &mut self.drawing
            && (d.scene.paper != paper || self.view.grid != self.prefs.grid())
        {
            d.scene.paper = paper;
            (self.view.grid, self.view.dirty) = (self.prefs.grid(), true);
        }
        // For who scans. Later it would only hide how the scan looks. A finished mesh was not seen by anyone.
        let lacking = self.prefs.lacking() && self.status.scanning() && !self.status.finished();
        self.view.dirty |= self.view.lacking != lacking;
        self.view.lacking = lacking;
        self.view.dirty |= lacking && self.view.object != self.status.scan.object;
        self.view.object = self.status.scan.object;
        self.view.dirty |= self.view.flat != self.prefs.parallel();
        self.view.flat = self.prefs.parallel();
        self.view.wheel = self.prefs.wheel();
        self.view.glide = self.prefs.navigator().time();
        // The last scan, as soon as nothing else is open.
        let mut last = None;
        if self.prefs.started() && self.status.scan.unavailable.is_none() && self.command("open").0 {
            let (folder, alone) = self.host.scans();
            let there = |last: &String| alone.iter().any(|s| s.0 == *last) || last.contains('/') && folder.join(last).is_dir();
            last = self.prefs.again.take().filter(|last| self.status.scan.saved.is_none() && there(last));
        }
        if last.is_some() {
            self.prefs.opens();
        }
        if let Some(Err(why)) = self.prefs.to_keep().map(|all| self.host.keep(all)) {
            self.notice = Some((why, now + 8.0, true));
        }
        // Only now that this is kept, in case the program ends over it.
        if let Some(last) = last {
            self.send(now, "/open", &escaped_path(Path::new(&last)));
        }
    }

    /// The cap of the 3D mouse and its buttons.
    fn cap(&mut self, ctx: &egui::Context, now: f64) {
        let open = self.prefs.open();
        let (set, cap) = self.prefs.mouse3d();
        if !open {
            cap.wizard = None;
        }
        let push = self.mouse3d.frame(ctx, set, cap);
        // There is nothing to move while a picture of the scanner fills the view, and nothing may
        // while a line is being drawn.
        let here = self.big.is_none() && !(self.shows(Task::Calibrate) && self.desk.guide.is_some()) && !self.view.drawing();
        if let Some(d) = &self.drawing {
            self.view.drive(push.filter(|_| here), &d.scene, now);
        }
        // In the settings a press finds the button in the list instead.
        if self.busy(ctx) || !ctx.input(|i| i.focused) {
            return;
        }
        let (set, cap) = self.prefs.mouse3d();
        let Some((ids, key)) = cap.device.as_ref().map(|d| d.0).zip(cap.key()) else { return };
        let jobs = set.jobs_of(&key, ids);
        let wanted: Vec<Job> = cap.taps.iter().filter_map(|n| jobs.get(&n).copied()).collect();
        for job in wanted {
            self.job(ctx, job, here, now);
        }
    }

    fn job(&mut self, ctx: &egui::Context, job: Job, here: bool, now: f64) {
        let fit = self.prefs.navigator().fit;
        let side = match job {
            Job::Top => [0.0, 0.0, 1.0],
            Job::Bottom => [0.0, 0.0, -1.0],
            Job::Front => [0.0, -1.0, 0.0],
            Job::Back => [0.0, 1.0, 0.0],
            Job::Left => [-1.0, 0.0, 0.0],
            Job::Right => [1.0, 0.0, 0.0],
            Job::Corner => [1.0, -1.0, 1.0],
            _ => [0.0; 3],
        };
        match job {
            Job::Nothing => {}
            Job::Scan => self.press(ctx, "scan"),
            Job::Undo => self.press(ctx, "uncut"),
            Job::Save => self.press(ctx, "save"),
            Job::Preferences => self.prefs.open_page(&self.status, "prefs:page:SpaceMouse"),
            Job::NoTurn => {
                let set = self.prefs.mouse3d().0;
                set.no_turn = !set.no_turn;
                let what = if set.no_turn { "The SpaceMouse moves the view and no longer turns it" } else { "The SpaceMouse turns the view again" };
                self.notice = Some((what.into(), now + 3.0, false));
            }
            _ if !here => {}
            // Places are being marked on two scans, which these would end.
            Job::Scanner | Job::PutAway if self.matching() => {}
            Job::Fit => self.view.fit(now),
            Job::Home => self.view.home(now),
            Job::Scanner => self.view.hold(!self.view.held),
            Job::PutAway => self.view.pick_up(None),
            Job::Lean => self.view.turn_by([0.0, 0.0, std::f64::consts::FRAC_PI_2], fit, now),
            _ => self.view.snap(side, fit, now),
        }
    }

    /// Something is being typed or asked, or a window of its own is open.
    fn busy(&self, ctx: &egui::Context) -> bool {
        // Also while the project's card asks something: a button of the SpaceMouse must not act behind the question.
        self.asking.is_some() || self.tree.asks() || self.packs.asks() || self.brief.asks() || self.search.busy() || self.desk.busy() || self.prefs.open() || self.about || self.versions.is_some() || ui_kit::Menu::any_open(ctx) || ctx.memory(|m| m.focused().is_some())
    }

    /// Does what a key or a button stands for, or says why not.
    fn press(&mut self, ctx: &egui::Context, id: &'static str) {
        match self.command(id) {
            (true, _) => self.act(ctx, id),
            // The kind of file that was chosen may not be possible yet.
            (false, why) if id == "save" && self.status.can(Do::Save) && !self.saving => self.notice = Some((why.into(), ctx.input(|i| i.time) + 6.0, true)),
            _ => {}
        }
    }

    /// Keys for what is done most often, unless something is being typed or asked.
    fn keys(&mut self, ctx: &egui::Context) {
        use egui::{Event, Key, Modifiers};
        let shift = Modifiers { shift: true, ..Modifiers::COMMAND };
        let asked = self.asking.is_some() || self.tree.asks() || self.packs.asks() || self.brief.asks();
        if self.chat.there && !asked && ctx.input_mut(|i| i.consume_key(shift, Key::A)) {
            self.act(ctx, "assistant");
        }
        if asked || self.busy(ctx) {
            return;
        }
        // Exactly these, and once: holding Space must not scan and pause in turn, and Alt+Space is
        // the menu of the window.
        let pressed = |with: Modifiers, wanted: Key| {
            ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Key { key, pressed: true, repeat: false, modifiers, .. } if *key == wanted && modifiers.matches_exact(with))))
        };
        for (key, by) in [(Key::OpenBracket, 0.8), (Key::CloseBracket, 1.25)] {
            if self.view.brushes() && pressed(Modifiers::NONE, key) {
                self.tools.wider(by);
            }
        }
        let all = [
            (Modifiers::NONE, Key::Space, "scan"),
            (Modifiers::COMMAND, Key::O, "open"),
            (Modifiers::COMMAND, Key::Comma, "preferences"),
            (Modifiers::COMMAND, Key::S, "save"),
            (shift, Key::S, "save file"),
            (Modifiers::COMMAND, Key::Z, if self.edited() { "mesh undo" } else { "uncut" }),
            (Modifiers::COMMAND, Key::Y, "mesh redo"),
            (Modifiers::COMMAND | Modifiers::SHIFT, Key::Z, "mesh redo"),
            (Modifiers::NONE, Key::Delete, "mesh delete"),
        ];
        // On the page one begins with and in the other workspaces, Space has nothing to scan.
        let idle = self.first.open || !self.status.scanning();
        // Nor does someone mean a scan who talks to the assistant and types on beside its box.
        let other = self.chat.open && self.chat.touched;
        let all = all.into_iter().filter(|k| (!idle || k.2 != "scan") && (!other || !matches!(k.2, "scan" | "mesh delete")));
        if let Some(id) = all.into_iter().find(|k| pressed(k.0, k.1)).map(|k| k.2) {
            self.press(ctx, id);
        }
    }

    /// What is said once and must not be missed: it waits until nothing else is said, and then stays a while.
    fn hint(&mut self, ui: &Ui, free: Rect, now: f64) {
        const SECONDS: f64 = 30.0;
        if self.host.opens_files() {
            self.hint = Some((format!("Windows now opens .{} files with this program. Preferences > Files changes that", packs::ENDING), None));
        }
        let Some((text, until)) = &mut self.hint else { return };
        let left = *until.get_or_insert(now + SECONDS) - now;
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left.max(0.05)));
        let extras = toast::Extras { close: Some("hint"), ..Default::default() };
        if left <= 0.0 || toast::show(ui, free, toast::Place::Corner, text.clone(), toast::Lead::Dot(false), &[], extras).is_some_and(|s| s.closed) {
            self.hint = None;
        }
    }

    /// The program's message, or why the last press did nothing.
    fn messages(&mut self, ui: &Ui, free: Rect, now: f64) {
        self.notice.take_if(|n| now >= n.1);
        // That a scan is not saved comes before what merely went well, and is not replaced by other news.
        let unwritten = self.status.scan.unwritten.clone();
        let own = unwritten.clone().or(self.status.message.clone());
        if own.is_none() {
            self.closed = None;
        }
        let urgent = unwritten.is_some() && self.closed != unwritten;
        let (text, lead) = match (self.notice.as_ref().filter(|n| n.2 || !urgent), own.clone().filter(|m| self.closed.as_ref() != Some(m))) {
            (Some((text, until, bad)), _) => {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((until - now).max(0.05)));
                (text.clone(), if text == BOX_GONE { toast::Lead::Look } else { toast::Lead::Dot(*bad) })
            }
            (None, Some(message)) => {
                let lead = match self.status.meant() {
                    _ if urgent => toast::Lead::Dot(true),
                    report::Mark::Look => toast::Lead::Look,
                    mark => toast::Lead::Dot(mark == report::Mark::Bad),
                };
                (message, lead)
            }
            (None, None) => return self.hint(ui, free, now),
        };
        // One after the other, or the two would be taken for each other.
        let again = self.missed.as_ref().is_some_and(|f| f.0 == text) && !self.saving && !self.tree.works();
        let ways = ways::of(&text, &self.status, again);
        let tips: Vec<&str> = ways.iter().map(|w| w.tip()).collect();
        let extras = toast::Extras { close: Some("message"), tips: &tips, ..Default::default() };
        let shown = toast::show(ui, free, toast::Place::Corner, text, lead, &ways::buttons(&ways), extras);
        if let Some(way) = shown.as_ref().and_then(|s| s.clicked).and_then(|n| ways.get(n)) {
            self.go(&ui.ctx().clone(), *way);
        } else if shown.is_some_and(|s| s.closed) && self.notice.take().is_none_or(|n| urgent && !n.2) {
            self.closed = own;
        }
    }

    /// The stickers and tags to look for.
    fn ticks(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        let (mut asked, mut back) = (stickers::Asked::default(), false);
        ui.scope(|ui| {
            back = back_button(ui);
            asked = stickers::list(ui, &self.markers, &self.status.scan.markers, &mut self.sheet, &mut self.first_tag, self.saving);
        });
        if let Some((id, on)) = asked.tick {
            self.send(now, "/marker", &format!("{id}={}", if on { "on" } else { "off" }));
        }
        if let Some((id, size)) = asked.print {
            self.save_tags(ui.ctx(), &id, size);
        }
        if back {
            self.show(None);
            self.tabs.open(Workspace::Scanning, "scan");
        }
    }

    /// The page one begins with, in the place of everything else.
    fn first_page(&mut self, ui: &mut Ui, space: Rect, now: f64) {
        let mut page = std::mem::take(&mut self.first);
        self.notice.take_if(|n| now >= n.1);
        if let Some(n) = &self.notice {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((n.1 - now).max(0.05)));
        }
        // Only what went wrong or should be known, and was not closed yet.
        let (scan, notice) = (self.scan_name(), self.notice.as_ref().filter(|n| n.2).map(|n| n.0.clone()));
        let unwritten = self.status.scan.unwritten.as_deref();
        let message = unwritten.or(self.status.message.as_deref().filter(|_| self.status.meant() != report::Mark::Good)).filter(|m| self.closed.as_deref() != Some(*m));
        let can = |id: &str| self.command(id).0;
        let facts = start::Facts {
            scan: Some(scan.as_str()).filter(|_| self.status.some()),
            scanner: self.status.scanner,
            problem: notice.as_deref().or(message),
            can: &can,
            save_file: self.save_file_label(),
            covered: self.about || self.versions.is_some() || self.asking.is_some() || self.packs.asks() || self.brief.asks(),
        };
        let host = self.host.clone();
        let pressed = ui.scope_builder(egui::UiBuilder::new().max_rect(space), |ui| page.draw(ui, &facts, |name| host.picture(name), |name| self.tree.title(name))).inner;
        self.first = page;
        self.hint(ui, space, now);
        let Some(pressed) = pressed else { return };
        // What only shows something over the page leaves it there.
        // For a file it stays until that is being opened.
        self.first.open = matches!(pressed, start::Press::Folder(_) | start::Press::Act("preferences" | "keys" | "about" | "news" | "open file" | "save file"));
        match pressed {
            start::Press::Act(id) if !self.first.open && self.leave_first(id) => {}
            start::Press::Act(id) => self.act(&ui.ctx().clone(), id),
            start::Press::Open(name) => self.send(now, "/open", &escaped_path(Path::new(&name))),
            start::Press::Folder(name) => show_folder(&self.host.scans().0.join(name)),
            start::Press::Leave => {}
        }
    }

    /// Keeps a small picture with a saved scan, for the page one begins with.
    fn portrait(&mut self) {
        let s = &self.status;
        let Some((name, _)) = s.scan.saved.as_ref().filter(|_| !s.running() && s.scan.job.is_none() && s.scan.adding.is_none() && !s.shown()) else { return };
        let Some(version) = self.shown_version() else { return };
        let now = (name.clone(), version);
        if self.pictured.as_ref() == Some(&now) || s.scan.model.as_ref().map(|m| m.version) != Some(now.1) {
            return;
        }
        if let Some(d) = &mut self.drawing
            && let Some(picture) = self.view.portrait(&mut d.scene, start::PICTURE)
        {
            self.host.keep_picture(&now.0, &picture);
        }
        self.pictured = Some(now);
    }

    /// What is new in this version and in those before it.
    fn versions(&mut self, ctx: &egui::Context) {
        let Some(news) = &self.versions else { return };
        let mut ask = ui_kit::Confirm::new(Id::unique("news"), "help", "What is new").actions("Close", "", None);
        ask.window = ask.window.cards(2.0);
        let high = (ctx.content_rect().height() - 220.0).clamp(160.0, 560.0);
        let (closed, action) = ask.show(ctx, true, |ui| news.show(ui, high));
        if closed || action != ui_kit::Action::None {
            self.versions = None;
        }
    }

    /// What the program is and what it is made of.
    fn about(&mut self, ctx: &egui::Context) {
        self.versions(ctx);
        if !self.about {
            return;
        }
        let ask = ui_kit::Confirm::new(Id::unique("about"), "help", NAME).actions("OK", "Close", None);
        let (closed, action) = ask.show(ctx, true, |ui| {
            let t = Tokens::get();
            let folder = self.host.scans().0;
            for (text, color) in [
                (format!("Version {}", self.status.version), t.form_ink),
                ("Scans with the Einstar handheld scanner. Independent, not made by Shining3D.".into(), t.form_ink),
                (format!("Scans, settings and the log of what went wrong are in {}", folder.display()), t.text_dim),
                ("The look of this window and parts of its code are SolidCraft's, used under the MIT and Apache 2.0 licences. All notices are in the file NOTICE.".into(), t.text_dim),
            ] {
                ui.add(egui::Label::new(egui::RichText::new(text).size(t.font_label).color(color)).wrap());
            }
        });
        self.about = !closed && action == ui_kit::Action::None;
    }

    /// Asks before the window closes, if something ends with it.
    fn leaving(&mut self, ctx: &egui::Context, now: f64) {
        let (wanted, down) = ctx.input(|i| (i.viewport().close_requested(), i.viewport().minimized == Some(true)));
        if wanted && !self.ending {
            let from = SENDER.lock().unwrap().take().unwrap_or("with Alt+F4 or by a message sent straight to it");
            let front = if ctx.input(|i| i.viewport().focused == Some(true)) { "in front" } else { "not in front" };
            self.told = Some(format!("{from}, {front}"));
        }
        if wanted && !self.ending && !self.stake().is_empty() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            // The question must be seen.
            if down {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            }
            (self.asking, self.after) = (Some(Leave::Close), None);
        }
        // Going down takes a moment.
        self.away.take_if(|since| now > *since + 1.0);
        // Nobody sees the pictures then, so the lights go off by themselves.
        self.host.away(down || self.away.is_some());
        let Some(leave) = self.asking else { return };
        let stake = if leave == Leave::Scan { self.status.loses().into_iter().map(String::from).collect() } else { self.stake() };
        // Nothing is lost any more: what was asked for is done.
        let over = leave == Leave::Scan && stake.is_empty();
        let title = match leave {
            Leave::Close => "End the program?",
            Leave::Again => "Start the program again?",
            Leave::Scan => "Leave this scan?",
        };
        let ask = ui_kit::Confirm::new(Id::unique("leaving"), "stop", title)
            .tone(ui_kit::Tone::Warning)
            .secondary_left();
        let ask = match leave {
            Leave::Close => ask// Ending is what was asked for. Enter does it, unless something would be lost for good.
            .actions("End", "Cancel", Some("Keep Running")).selected(if self.desk.busy() || self.status.loses().is_some() { ui_kit::Action::Apply } else { ui_kit::Action::Ok }),
            Leave::Again => ask.actions("Start Again", "Cancel", None).selected(ui_kit::Action::Cancel),
            Leave::Scan => ask.actions("Leave It", "Cancel", (self.status.can(Do::Save) && !self.saving).then_some("Save Model\u{2026}")).selected(ui_kit::Action::Cancel),
        };
        let (closed, action) = ask.show(ctx, true, |ui| {
            let t = Tokens::get();
            let text = |ui: &mut Ui, text: &str, color| _ = ui.add(egui::Label::new(egui::RichText::new(text).size(t.font_label).color(color)).wrap());
            for one in &stake {
                text(ui, one, t.form_ink);
            }
            let what = match leave {
                Leave::Close => "Keep Running turns the lights off and puts the window down to the taskbar.",
                Leave::Again => "The program looks for the scanner when it starts.",
                Leave::Scan if self.status.unsaved() => "Save Model keeps the model as a file, where you choose.",
                Leave::Scan => "Once there is space on the disk again, it is saved by itself within seconds.",
            };
            text(ui, what, t.text_dim);
        });
        match action {
            _ if over => {
                self.asking = None;
                match self.after.take() {
                    Some(job) => self.again(ctx, job),
                    None => self.send(now, "/scan", "new"),
                }
            }
            ui_kit::Action::Ok if leave == Leave::Again => {
                self.asking = None;
                self.host.again();
            }
            ui_kit::Action::Ok if leave == Leave::Scan => {
                self.asking = None;
                self.send(now, "/scan", "leave");
                let after = self.after.take();
                if self.notice.is_none() {
                    // The next news says so, too.
                    (self.status.scan.unwritten, self.status.scan.mesh_unsaved, self.status.scan.frames) = (None, false, 0);
                    if let Some(job) = after {
                        self.again(ctx, job);
                    }
                }
            }
            ui_kit::Action::Apply if leave == Leave::Scan => {
                (self.asking, self.after) = (None, None);
                self.go(ctx, Way::Save);
            }
            ui_kit::Action::Ok => {
                (self.asking, self.ending) = (None, true);
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            ui_kit::Action::Apply => {
                if self.desk.busy() {
                    self.send(now, "/calibrate/stop", "");
                }
                self.send(now, "/stop", "");
                self.host.away(true);
                (self.away, self.asking, self.told) = (Some(now), None, None);
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            ui_kit::Action::None if !closed => {}
            _ => {
                (self.asking, self.told, self.after) = (None, None, None);
                // What helps is beside the message.
                if self.status.loses().is_some() {
                    self.closed = None;
                }
            }
        }
    }

    /// What the tree with the projects did by itself.
    fn follow_tree(&mut self, ctx: &egui::Context, now: f64) {
        if let Some(why) = self.place.follow() {
            self.notice = Some((why, now + 6.0, true));
        }
        let out = self.tree.follow(ctx, &self.status);
        self.show_part(ctx, out.show);
        if let Some(why) = out.failed {
            let leaves = out.steps.first().is_some_and(|s| matches!(s.0, "project.open" | "project.new" | "project.close" | "scan.open" | "scan.new"));
            // How the program says that something of the open scan would be lost.
            let lost = why.contains("would be lost") || why.contains("New Scan leaves it");
            if !leaves || !lost || !self.asks_first(|| Wish::Steps(out.steps.clone())) {
                // What the disk refused can be asked for again, once there is room.
                let helps = !out.steps.is_empty() && !ways::of(&why, &self.status, false).is_empty();
                self.missed = helps.then(|| (why.clone(), Wish::Steps(out.steps)));
                self.notice = Some((why, now + if helps { 60.0 } else { 5.0 }, true));
            }
            self.opened.refused();
        }
        // Pressed in the tree, or its project is gone.
        if self.tree.bringing != (self.card == Some(Task::Bring)) {
            self.show(self.tree.bringing.then_some(Task::Bring));
        }
    }

    fn show_part(&mut self, ctx: &egui::Context, part: Option<Show>) {
        match part {
            Some(Show::Points) => self.act(ctx, "show points"),
            Some(Show::Mesh) => self.act(ctx, "show mesh"),
            None => {}
        }
    }

    /// The open project.
    fn project(&mut self, ui: &mut Ui) {
        let out = self.tree.show(ui, &self.status);
        if let Some((what, title)) = out.save.filter(|_| !self.saving) {
            self.save_file(&ui.ctx().clone(), what, &title);
        }
        self.show_part(&ui.ctx().clone(), out.show);
    }

    fn bring(&mut self, ui: &mut Ui) {
        let out = self.tree.bring(ui, &self.status);
        if let Some(id) = out.act {
            self.act(&ui.ctx().clone(), id);
        }
    }

    /// The saved scans.
    fn chooser(&mut self, ui: &mut Ui) {
        let (folder, scans) = &self.chooser;
        let (mut chosen, mut back, mut exstar) = (None, false, None);
        let (mut project, mut fresh) = (None, false);
        let projects = [("from exstar", "Open its frames as a scan…"), ("show exstar", "Show its finished model…")].map(|(id, label)| (id, label, self.command(id)));
        ui.scope(|ui| {
            back = back_button(ui);
            let kept = if scans.is_empty() { "No scans yet. Every scan will be kept in" } else { "Every scan is kept in" };
            ui_kit::status_line(ui, &format!("{kept} {}", folder.display()), StatusTone::Dim);
            // Above the scans, which can be many.
            section(ui, "From a file");
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let (can, tip) = self.command("open file");
                if ui.add_enabled_ui(can, |ui| list_row(ui, "Open a project file…", "", &format!(".{}", packs::ENDING))).inner.on_hover_text(tip).clicked() {
                    exstar = Some("open file");
                }
            });
            section(ui, "Project of EXStar");
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (id, label, (can, tip)) in projects {
                    if ui.add_enabled_ui(can, |ui| list_row(ui, label, "", "")).inner.on_hover_text(tip).clicked() {
                        exstar = Some(id);
                    }
                }
            });
            section(ui, "Projects");
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for p in self.tree.projects() {
                    let n = p.scans.len();
                    if list_row(ui, &p.title, "", &if n == 1 { "1 scan".into() } else { format!("{n} scans") }).clicked() {
                        project = Some(p.name.clone());
                    }
                }
                fresh = list_row(ui, "New project", "", "").clicked();
            });
            section(ui, "Scans in no project");
            ui.spacing_mut().item_spacing.y = 2.0;
            for (name, bytes) in scans {
                let (title, about) = (self.tree.title(name), scan_title(name).1);
                if list_row(ui, &title, &about, &size(*bytes as f64)).clicked() {
                    chosen = Some(name.clone());
                }
            }
        });
        if let Some(id) = exstar {
            self.act(&ui.ctx().clone(), id);
        }
        if let Some(name) = &chosen {
            let now = ui.input(|i| i.time);
            self.send(now, "/open", &escaped_path(Path::new(name)));
        }
        if let Some(name) = &project {
            self.tree.open_project(ui.ctx(), name);
        }
        if fresh {
            self.tree.new_project(ui.ctx());
        }
        if back || chosen.is_some() || project.is_some() || fresh {
            self.hide(Task::Open);
        }
    }

    /// What is drawn around and measured, over the picture.
    fn marks(&self, ui: &Ui) {
        let (p, blue) = (ui.painter(), in_view(Color32::from_rgb(110, 172, 235)));
        // These lines cross the model and what is behind it: they have some of the ground beside them.
        let beside = Stroke::new(5.0, Tokens::view().viewport_top.gamma_multiply(0.6));
        let axes = self.view.camera.axes();
        let Some(scene) = self.drawing.as_ref().map(|d| &d.scene) else { return };
        // Stickers say nothing about how two scans fit, and may belong to the other one.
        // While the scan is dragged they would stay behind.
        let plain = self.status.scan.adding.is_some() || self.view.even || scene.carried.is_some();
        for (k, spot) in scene.model.iter().filter(|_| !plain).flat_map(|m| &m.spots).enumerate() {
            // Only those that face the eye, with nothing in front.
            if dot(spot.facing, axes.back) <= 0.0 || scene.hidden.is(k) || self.view.left_out(spot.at[0]) {
                continue;
            }
            self.spot(p, spot);
        }
        for spot in live_spots(&self.spots, self.view.joining).iter().filter(|s| dot(s.facing, axes.back) > 0.0 && !scene.hidden_now.near(s)) {
            self.spot(p, spot);
        }
        for (spot, edge) in self.status.thin().iter().flat_map(|t| &t.spots) {
            if dot(spot.facing, axes.back) > 0.0 && !scene.hidden_now.near(spot) && !self.view.left_out(spot.at[0]) && let Some(middle) = self.view.on_screen(spot.at[0]) {
                gap(p, middle, edge.iter().filter_map(|a| self.view.on_screen(*a)).collect());
            }
        }
        let pointer = p.ctx().input(|i| i.pointer.hover_pos()).filter(|at| p.clip_rect().contains(*at));
        if let Some((line, stage)) = self.view.outline(pointer) {
            for stroke in [beside, Stroke::new(2.0, blue)] {
                p.add(if stage == Stage::Open { Shape::line(line.clone(), stroke) } else { around(line.clone(), stroke) });
            }
            if self.view.shape() == sketch::Shape::Polygon {
                for at in &line[..line.len() - usize::from(stage == Stage::Open && pointer.is_some())] {
                    p.circle(*at, 4.0, Color32::WHITE, Stroke::new(2.0, blue));
                }
            }
        }
        for (radius, line) in &self.view.strokes.lines {
            let wide = |at: V3| Some((self.view.on_screen(at)?, self.view.on_screen(std::array::from_fn(|k| at[k] + axes.right[k] * radius))?));
            let Some((first, edge)) = wide(line[0]) else { continue };
            let (half, color) = (first.distance(edge), blue.gamma_multiply(0.45));
            let path: Vec<Pos2> = line.iter().filter_map(|a| self.view.on_screen(*a)).collect();
            if path.len() > 1 {
                p.add(Shape::line(path, Stroke::new(2.0 * half, color)));
            } else {
                p.circle_filled(first, half, color);
            }
        }
        // A lone point can hardly be seen, so each small piece has a ring around it.
        if !self.status.scan.mesh.as_ref().is_some_and(|m| m.shown) {
            let noise = self.status.scan.stray.as_ref().is_some_and(|f| f.noise);
            for (at, mm) in &self.strays.1 {
                let Some(middle) = self.view.on_screen(*at) else { continue };
                // Of noise there can be thousands all over the surface; rings would hide it.
                if noise {
                    p.circle_filled(middle, 2.0, Color32::from_rgb(226, 140, 200));
                    continue;
                }
                let edge = self.view.on_screen(std::array::from_fn(|k| at[k] + axes.right[k] * mm * 0.5));
                let radius = edge.map_or(5.0, |e| e.distance(middle) + 2.0).clamp(5.0, 200.0);
                p.circle_stroke(middle, radius, Stroke::new(1.25, Color32::from_rgb(226, 140, 200)));
            }
        }
        if let Some((at, until)) = self.pointed_out
            && let Some(middle) = self.view.on_screen(at)
        {
            let left = until - p.ctx().input(|i| i.time);
            if left > 0.0 {
                for stroke in [beside, Stroke::new(2.0, blue)] {
                    p.circle_stroke(middle, 16.0, stroke);
                }
                p.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
            }
        }
        if self.status.workspace == Workspace::Inspection && self.tabs.now(Workspace::Inspection) != "compare" {
            // Not over a model that grows, nor over two that are being put together.
            let scan = &self.status.scan;
            let shown = scan.model.as_ref().filter(|_| !scan.on && scan.adding.is_none()).map(|m| m.version);
            self.measure.marks(p, &self.view, shown);
            if let Some(now) = scan.inspect.as_ref().filter(|_| shown.is_some() && self.tabs.now(Workspace::Inspection) == "features") {
                self.features.marks(p, &self.view, now);
            }
        }
        // How far the brush reaches.
        if let Some(over) = self.view.over.filter(|_| self.view.brushes())
            && let Some(middle) = self.view.on_screen(over)
            && let Some(edge) = self.view.on_screen(std::array::from_fn(|k| over[k] + axes.right[k] * self.tools.radius))
        {
            p.circle_stroke(middle, middle.distance(edge), Stroke::new(3.0, Color32::from_black_alpha(60)));
            p.circle_stroke(middle, middle.distance(edge), Stroke::new(1.25, Color32::WHITE));
        }
        if let Some(from) = self.tools.begun.and_then(|b| self.view.on_screen(b)) {
            p.circle(from, 5.0, blue, Stroke::new(1.5, Color32::WHITE));
        }
        let at: Vec<Pos2> = self.view.ends.iter().filter_map(|e| self.view.on_screen(*e)).collect();
        if let ([a, b], Some(d)) = (&at[..], self.view.distance_between()) {
            p.line_segment([*a, *b], beside);
            p.line_segment([*a, *b], Stroke::new(2.0, blue));
            let t = Tokens::get();
            let far = p.layout_no_wrap(format!("{:.2} mm", crate::camera::length(d)), ui_kit::type_face::semibold(t.font_title), t.text);
            let parts = p.layout_no_wrap(format!("x {:.1}   y {:.1}   z {:.1}", d[0], d[1], d[2]), FontId::proportional(t.font_small), t.text);
            let size = vec2(far.size().x.max(parts.size().x), far.size().y + parts.size().y) + vec2(20.0, 12.0);
            let card = Rect::from_center_size(pos2((a.x + b.x) / 2.0, a.y.min(b.y) - size.y / 2.0 - 14.0), size);
            p.rect(card, t.radius_md, t.overlay, Stroke::new(1.0, t.border), StrokeKind::Inside);
            p.galley(pos2(card.center().x - far.size().x / 2.0, card.top() + 6.0), far.clone(), t.text);
            p.galley(pos2(card.center().x - parts.size().x / 2.0, card.top() + 6.0 + far.size().y), parts, t.text);
        }
        let against = self.placing().filter(|_| self.up_to_date()).map(|c| &self.compare.places[c.side()]);
        for (k, place) in self.marked().map(|k| &self.places[k]).into_iter().chain(against).flatten().enumerate() {
            if let Some(at) = self.view.on_screen(*place) {
                p.circle(at, 10.0, blue, Stroke::new(1.5, Color32::WHITE));
                p.text(at, Align2::CENTER_CENTER, k + 1, ui_kit::type_face::semibold(Tokens::get().font_label), readable(Color32::from_rgb(20, 28, 40), blue, 4.5));
            }
        }
        // The places that are off, with the numbers they have on the card; not what is behind the thing.
        let found = self.status.scan.comparing.as_ref().filter(|c| c.shown && self.up_to_date()).and_then(|c| c.found.as_ref());
        if self.status.workspace == Workspace::Inspection && self.tabs.now(Workspace::Inspection) == "compare" {
            for (k, (.., place, facing)) in found.iter().flat_map(|f| &f.places).take(crate::compare::LISTED).enumerate() {
                if let Some(at) = self.view.on_screen(*place).filter(|_| dot(*facing, axes.back) > 0.0) {
                    p.circle(at, 8.0, Color32::from_black_alpha(150), Stroke::new(1.0, Color32::from_white_alpha(200)));
                    p.text(at, Align2::CENTER_CENTER, k + 1, ui_kit::type_face::semibold(Tokens::get().font_caption), Color32::WHITE);
                }
            }
        }
        for a in at {
            p.circle(a, 5.0, blue, Stroke::new(1.5, Color32::WHITE));
        }
    }

    /// Where the model is divided to look inside, and the handle that moves that.
    fn slice_handle(&mut self, ui: &mut Ui) {
        self.handle = None;
        let Some((corners, s)) = self.view.divided().zip(self.view.slice) else { return };
        let blue = in_view(Color32::from_rgb(110, 172, 235));
        let edge: Vec<_> = corners.iter().filter_map(|c| self.view.on_screen(*c)).collect();
        if edge.len() == 4 {
            ui.painter().add(around(edge, Stroke::new(1.0, blue.gamma_multiply(0.7))));
        }
        let middle: V3 = std::array::from_fn(|k| (corners[0][k] + corners[2][k]) / 2.0);
        let along = std::array::from_fn(|k| if k == s.axis { 1.0 } else { 0.0 });
        let Some((at, moved)) = self.grip(ui, Id::unique("slice"), middle, along, &format!("{} {:.1} mm", ["X", "Y", "Z"][s.axis], s.at)) else { return };
        self.handle = Some(at);
        if let Some(mm) = moved {
            self.view.slide(mm);
        }
    }

    /// The box is worked on: its card is there and nothing else is in hand.
    fn boxing(&self) -> bool {
        self.view.crop.is_some() && self.view.tool.is_none() && self.status.can(Do::Stray) && !self.status.finished() && self.status.workspace == Workspace::Processing
            && self.status.scan.stray.is_none() && self.task().is_none() && !self.to_mesh() && !self.to_print() && self.panels.as_ref().is_none_or(|p| p.is_open(Which::Process))
    }

    /// How the scan that is shown stands.
    fn level(&self) -> Option<M4> {
        self.drawing.as_ref().and_then(|d| d.scene.model.as_ref()).map(|m| m.level)
    }

    /// Whether such a box is there and still round the right place. One that waited while the scan
    /// was moved is not.
    fn still_right(&self, below: bool, level: Option<M4>) -> bool {
        self.view.crop.as_ref().is_some_and(|c| c.below == below && level.zip(self.view.bounds()).is_none_or(|(level, bounds)| c.stays(&level, bounds)))
    }

    /// While something else is done the box waits, unseen: its sides were set by hand. When the scan
    /// stands differently now, moved by a person or levelled anew by the program, it would be round
    /// the wrong place.
    fn attend_box(&mut self, now: f64, level: Option<M4>) {
        // Laid before the model was drawn: it goes by how the model stands when it first is.
        if let (Some(level), Some(crop)) = (level, &mut self.view.crop) {
            crop.stood.get_or_insert(level);
        }
        let mut boxing = self.boxing();
        if boxing && let Some(((crop, level), bounds)) = self.view.crop.as_ref().zip(level).zip(self.view.bounds()) && !crop.stays(&level, bounds) {
            (self.view.crop, boxing) = (None, false);
            self.notice = Some((BOX_GONE.into(), now + 8.0, false));
        }
        self.view.dirty |= boxing != self.view.boxing;
        self.view.boxing = boxing;
    }

    /// The box that is laid round what is to stay, and the handles on its faces.
    fn box_handles(&mut self, ui: &mut Ui) {
        self.grips.clear();
        let Some((bounds, crop)) = self.view.bounds().zip(self.view.crop.as_ref().filter(|_| self.view.boxing)) else { return };
        let red = in_view(Color32::from_rgb(235, 120, 110));
        for [a, b] in crop.edges(bounds) {
            if let Some((a, b)) = self.view.on_screen(a).zip(self.view.on_screen(b)) {
                ui.painter().line_segment([a, b], Stroke::new(1.0, red));
            }
        }
        for (which, middle, along, says) in crop.faces(bounds) {
            let Some((at, moved)) = self.grip(ui, Id::unique(("box", which)), middle, along, &says) else { continue };
            self.grips.push(at);
            if let (Some(mm), Some(crop)) = (moved, &mut self.view.crop) {
                crop.slide(which, mm);
                self.view.dirty = true;
            }
        }
    }

    /// A round handle at a place of the model that is dragged along a line, and what is said beside
    /// it then. Where it is, and how many mm it was dragged.
    fn grip(&self, ui: &mut Ui, id: Id, middle: V3, line: V3, says: &str) -> Option<(Pos2, Option<f64>)> {
        let (t, blue, camera) = (Tokens::get(), in_view(Color32::from_rgb(110, 172, 235)), &self.view.camera);
        let there = self.view.on_screen(middle)?;
        // Which way it goes in the picture, in pixels for each mm.
        let step = camera.distance * 0.01;
        let on: V3 = std::array::from_fn(|k| middle[k] + line[k] * step);
        let way = self.view.on_screen(on).map_or(egui::Vec2::ZERO, |p| (p - there) / step as f32);
        let full = self.view.on_screen(std::array::from_fn(|k| middle[k] + camera.axes().right[k] * step)).map_or(1.0, |p| p.distance(there) / step as f32).max(1e-6);
        // Looking along the axis, up in the picture is towards the eye.
        let way = if way.length() > full * 0.15 { way } else { vec2(0.0, -full * dot(camera.axes().back, line).signum() as f32) };
        let at = self.view.free.shrink(HANDLE).clamp(there);
        let grip = ui.interact(Rect::from_center_size(at, vec2(2.0, 2.0) * HANDLE), id, Sense::drag()).on_hover_cursor(egui::CursorIcon::Grab);
        // The way to the handle is no part of the drag, but when the window draws slowly the pointer
        // gets there and is pressed between two pictures.
        let by = if grip.drag_started() { ui.input(|i| i.pointer.interact_pos().zip(i.pointer.press_origin())).map_or(egui::Vec2::ZERO, |(at, from)| at - from) } else { grip.drag_delta() };
        let moved = grip.dragged().then(|| f64::from(by.dot(way) / way.length_sq()));
        let (lit, along) = (grip.hovered() || grip.dragged(), way.normalized());
        ui.painter().circle(at, HANDLE - 3.0, if lit { blue } else { t.overlay }, Stroke::new(1.5, blue));
        for end in [along, -along] {
            let (tip, side) = (at + end * 9.0, end.rot90() * 4.0);
            ui.painter().add(Shape::convex_polygon(vec![tip, tip - end * 5.0 + side, tip - end * 5.0 - side], if lit { Color32::WHITE } else { blue }, Stroke::NONE));
        }
        if lit {
            let laid = ui.painter().layout_no_wrap(says.into(), FontId::proportional(t.font_label), t.text);
            let place = Rect::from_min_size(at + vec2(HANDLE + 4.0, -laid.size().y / 2.0 - 4.0), laid.size() + vec2(16.0, 8.0));
            ui.painter().rect(place, t.radius_md, t.overlay, Stroke::new(1.0, t.border), StrokeKind::Inside);
            ui.painter().galley(place.min + vec2(8.0, 4.0), laid, t.text);
        }
        Some((at, moved))
    }

    /// Rings where the mesh is too thin to print, while the card says so.
    fn mark_thin(&self, ui: &Ui) {
        let (Some(print), Some(scene)) = (self.status.scan.edit.as_ref().and_then(|e| e.print.as_ref()), self.drawing.as_ref().map(|d| &d.scene)) else { return };
        if !self.to_print() || self.status.workspace != Workspace::Processing || !self.status.scan.mesh.as_ref().is_some_and(|m| m.shown) {
            return;
        }
        let (axes, color) = (self.view.camera.axes(), Color32::from_rgb(240, 176, 64));
        let away = |p: [f64; 3]| -dot(std::array::from_fn(|k| p[k] - self.view.camera.target[k]), axes.back);
        for thin in &print.thin {
            let Some(at) = self.view.on_screen(thin.at) else { continue };
            let wide = (thin.mm2 / std::f64::consts::PI).sqrt();
            let edge = self.view.on_screen(std::array::from_fn(|k| thin.at[k] + axes.right[k] * wide));
            let radius = edge.map_or(7.0, |e| e.distance(at)).max(7.0);
            // Behind the surface it is fainter.
            if self.view.pick(at, scene).is_some_and(|p| away(p) < away(thin.at) - wide.max(2.0)) {
                ui.painter().circle_stroke(at, radius, Stroke::new(1.0, color.gamma_multiply(0.35)));
                continue;
            }
            ui.painter().circle_stroke(at, radius, Stroke::new(3.0, Color32::from_black_alpha(70)));
            ui.painter().circle_stroke(at, radius, Stroke::new(1.5, color));
            let place = Rect::from_center_size(at, vec2(2.0, 2.0) * radius.min(12.0));
            if ui.rect_contains_pointer(place) {
                ui.painter().text(at + vec2(radius + 6.0, 0.0), Align2::LEFT_CENTER, format!("{:.2} mm thick", thin.mm), FontId::proportional(Tokens::get().font_label), color);
            }
        }
    }

    /// Rings what is wrong with the mesh; a press on one repairs it.
    fn mark_flaws(&mut self, ui: &mut Ui) {
        let Some(scene) = self.drawing.as_ref().map(|d| &d.scene) else { return };
        if !self.editing || !self.status.scan.mesh.as_ref().is_some_and(|m| m.shown) {
            return;
        }
        let (axes, can) = (self.view.camera.axes(), self.status.can(Do::Edit));
        let away = |p: [f64; 3]| -dot(std::array::from_fn(|k| p[k] - self.view.camera.target[k]), axes.back);
        let mut pressed = None;
        for flaw in &self.flaws.1 {
            let Some(at) = self.view.on_screen(flaw.at) else { continue };
            let edge = self.view.on_screen(std::array::from_fn(|k| flaw.at[k] + axes.right[k] * flaw.mm * if flaw.kind == edit::Kind::Hole { 0.16 } else { 0.5 }));
            let radius = edge.map_or(7.0, |e| e.distance(at)).clamp(7.0, 60.0);
            // Behind the surface it is fainter, and cannot be pressed.
            let hidden = self.view.pick(at, scene).is_some_and(|p| away(p) < away(flaw.at) - flaw.mm.max(2.0));
            let color = match flaw.kind {
                _ if flaw.failed => Color32::from_rgb(160, 164, 172),
                edit::Kind::Hole => Color32::from_rgb(110, 172, 235),
                edit::Kind::Bad => Color32::from_rgb(232, 104, 92),
                edit::Kind::Loose => Color32::from_rgb(226, 140, 200),
            };
            if hidden {
                ui.painter().circle_stroke(at, radius, Stroke::new(1.0, color.gamma_multiply(0.35)));
                continue;
            }
            // Large holes are pressed in the middle, so that the tools still reach their rim.
            let place = Rect::from_center_size(at, vec2(1.0, 1.0) * (2.0 * radius.min(12.0)));
            let over = ui.interact(place, Id::unique(("flaw", flaw.id)), if can { Sense::click() } else { Sense::hover() });
            let wide = if over.hovered() { 2.5 } else { 1.5 };
            ui.painter().circle_stroke(at, radius, Stroke::new(wide + 1.5, Color32::from_black_alpha(70)));
            ui.painter().circle_stroke(at, radius, Stroke::new(wide, color));
            ui.painter().circle_filled(at, 2.5, color);
            if over.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(flaw.tip()).clicked() && !flaw.failed {
                pressed = Some(flaw.id);
            }
        }
        if let Some(id) = pressed {
            self.tools.repair(id);
        }
    }

    fn spot(&self, p: &egui::Painter, spot: &Spot) {
        let at: Vec<Pos2> = spot.at.iter().filter_map(|a| self.view.on_screen(*a)).collect();
        let color = match spot.known || solidcraft_theme::viewport_dark() {
            true => mark_color(spot.known, spot.at.len() == 1),
            // White would not show on a light ground.
            false => Color32::from_black_alpha(150),
        };
        match at[..] {
            [middle] => sticker(p, middle, spot.around(48, 1.0).filter_map(|a| self.view.on_screen(a)).collect(), color),
            _ if at.len() == spot.at.len() => tag(p, &at, spot.id, color),
            _ => {}
        }
    }

    /// The 3D view fills everything under the bar; the cards float over it.
    fn space(&mut self, ui: &mut Ui, rect: Rect, compass: Pos2, now: f64) {
        let ppp = ui.pixels_per_point();
        let response = ui.interact(rect, Id::unique("space"), Sense::click_and_drag());
        let moves = (self.task() == Some(Task::Position) && self.status.can(Do::Position), self.up_to_date());
        let Some(d) = &mut self.drawing else {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "The 3D view needs a graphics card", FontId::proportional(16.0), Tokens::get().text);
            return;
        };
        let on_panel = self.panels.as_ref().is_some_and(|p| p.under_pointer(ui.ctx()));
        let on_compass = ui.input(|i| i.pointer.latest_pos()).is_some_and(|p| self.prefs.navigator().covers(compass, p));
        let on_handle = self.handle.zip(ui.input(|i| i.pointer.latest_pos())).is_some_and(|(at, p)| at.distance(p) < HANDLE)
            || ui.input(|i| i.pointer.latest_pos()).is_some_and(|p| self.grips.iter().any(|at| at.distance(p) < HANDLE));
        let covered = on_compass || on_panel || on_handle || Menu::any_open(ui.ctx());
        let shown = d.scene.model.as_ref().map(|m| Shown { start: self.status.scan.start, version: m.version, current: moves.1, bounds: m.bounds, level: m.level });
        let covered = self.place.handle(ui, &mut self.view, shown, moves.0, response.contains_pointer() && !covered) || covered;
        let carried = self.place.carried();
        self.view.dirty |= carried != d.scene.carried;
        d.scene.carried = carried;
        self.view.radius = self.tools.radius;
        let drawn = self.view.handle(&response, rect, &d.scene, covered);
        if self.view.tool.is_some() {
            response.on_hover_cursor(egui::CursorIcon::Crosshair);
        }
        // Before the window has its size, egui makes up one that no card can draw.
        let most = d.render.device.limits().max_texture_dimension_2d;
        let size = [rect.width(), rect.height()].map(|v| ((v * ppp).round() as u32).clamp(1, most));
        let scan = (self.status.scan.on, self.status.scan.range);
        let mut live = live_spots(&self.spots, self.view.joining);
        live.extend(self.status.thin().iter().flat_map(|t| &t.spots).map(|s| s.0.clone()));
        if self.times.is_some() {
            // Drawn without a pause, to see how fast it is.
            self.view.dirty = true;
        }
        if self.view.draw(&mut d.scene, size, now, self.status.phase == "on", scan) | d.scene.look_at_marks(&live) || self.times.is_some() {
            ui.ctx().request_repaint();
        }
        if let Some((view, now)) = d.scene.picture() {
            let mut renderer = d.render.renderer.write();
            let id = match d.shown {
                Some((id, before)) if before == now => id,
                Some((id, _)) => {
                    renderer.update_egui_texture_from_wgpu_texture(&d.render.device, view, wgpu::FilterMode::Nearest, id);
                    id
                }
                None => renderer.register_native_texture(&d.render.device, view, wgpu::FilterMode::Nearest),
            };
            d.shown = Some((id, now));
            ui.painter().image(id, rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        }
        self.marks(ui);
        self.slice_handle(ui);
        self.box_handles(ui);
        self.mark_flaws(ui);
        self.mark_thin(ui);
        self.place.paint(ui, &self.view);
        if self.view.tool.is_some_and(Tool::chooses) {
            self.choose();
        } else {
            self.tools.forget();
        }
        if let Some(drawn) = drawn {
            self.use_drawn(&drawn, now);
        }
    }

    fn use_drawn(&mut self, drawn: &Drawn, now: f64) {
        // Of the model that the outline was drawn on; there may be a newer one already.
        let version = self.shown_version();
        let what = match drawn {
            Drawn::Outline(outline) if self.view.tool == Some(Tool::Lasso) => return self.tools.round(outline, version, self.view.away),
            Drawn::Outline(outline) => json!({ "view": outline.view, "outline": outline.points, "version": version, "keep": self.view.inside, "only_seen": self.view.front && !self.view.inside, "open": self.view.open() }),
            Drawn::Strokes(strokes) => {
                let line = |line: &[V3]| line.iter().map(|p| p.map(|v| (v * 100.0).round() / 100.0)).collect::<Vec<_>>();
                let all: Vec<_> = strokes.lines.iter().map(|l| json!({ "radius_mm": l.0, "line": line(&l.1) })).collect();
                json!({ "strokes": all, "version": version })
            }
        };
        self.send_with(now, "/cut", "", what.to_string().as_bytes());
    }

    /// Over the view while one draws outlines: with which shape, what becomes of it, and how to
    /// go on. `top` is the middle of its upper edge.
    fn shapes(&mut self, ui: &Ui, top: Pos2, room: f32, now: f64) {
        let cuts = self.view.tool == Some(Tool::Cut);
        if !cuts && self.view.tool != Some(Tool::Lasso) {
            return;
        }
        let (t, metrics) = (Tokens::get(), ui_kit::NavigationMetrics::for_size(ui_kit::NavigationSize::Regular));
        let (shape, stage, inside) = (self.view.shape(), self.view.stage(), self.view.inside);
        // Name, icon, what it says, its tip and whether it is chosen; an empty name leaves a gap.
        type Entry = (&'static str, &'static str, &'static str, &'static str, Option<bool>);
        let mut buttons: Vec<Entry> = sketch::SHAPES.iter().filter(|s| cuts || s.0 != sketch::Shape::Brush).map(|s| (s.1, s.1, s.2, s.3, Some(s.0 == shape))).collect();
        if cuts {
            // What is painted over goes; there is no inside to keep.
            if !self.view.cuts_by_brush() {
                buttons.push(("", "", "", "", None));
                buttons.push(("away", "cut", "Cut Inside Away", "What is inside of the outline goes", Some(!inside)));
                buttons.push(("keep", "inside", "Keep Inside", "All that is outside of the outline goes", Some(inside)));
                if !inside {
                    buttons.push(("front", "eye", "Only What Is Seen", "Only the surface one sees from here goes. What lies behind it stays", Some(self.view.front)));
                }
            }
            if stage == Some(Stage::Closed) {
                buttons.push(("", "", "", "", None));
                buttons.push(("apply", "cut", "Cut", "Enter", None));
                buttons.push(("drop", "close", "Drop", "Esc", None));
            }
        }
        let font = ui_kit::type_face::medium(ui_kit::NAV_TEXT);
        let wide = |label: &str, labels: bool| match label {
            "" => ui_kit::NAV_SEPARATOR,
            _ if labels => metrics.icon + ui_kit::NAV_LABEL_GAP + ui.painter().layout_no_wrap(label.into(), font.clone(), t.text).size().x + 2.0 * ui_kit::NAV_LABEL_PADDING,
            _ => metrics.button,
        };
        let inset = ui_kit::NAV_BORDER + ui_kit::NAV_PADDING;
        let width = |some: &[Entry], labels: bool| (some.iter().map(|b| wide(b.2, labels) + ui_kit::NAV_GAP).sum::<f32>() - ui_kit::NAV_GAP + 2.0 * inset).ceil();
        // With less room only the marks are left, and what they mean is in the tips.
        let labels = width(&buttons, true) <= room;
        // Where even they are too many for one row, what belongs together goes on in the next.
        let mut rows: Vec<Vec<Entry>> = Vec::new();
        for group in buttons.split(|b| b.0.is_empty()) {
            match rows.last_mut() {
                Some(row) if width(&row[..], labels) + width(group, labels) + ui_kit::NAV_SEPARATOR <= room => {
                    row.push(("", "", "", "", None));
                    row.extend_from_slice(group);
                }
                _ => rows.push(group.to_vec()),
            }
        }
        let across = rows.iter().map(|row| width(row, labels)).fold(0.0, f32::max);
        let high = metrics.height() + (rows.len() - 1) as f32 * (metrics.button + ui_kit::NAV_GAP);
        let reach = format!("{:.1} mm", 2.0 * self.tools.radius);
        let says = match (stage, shape) {
            _ if self.view.strokes.full() => "That is as much as goes at once. Enter cuts it, Esc drops it".into(),
            (Some(_), sketch::Shape::Brush) => format!("Paint on, {reach} wide. Enter cuts it, Esc drops it"),
            (None, sketch::Shape::Brush) => format!("Paint over what should go, {reach} wide. Drag beside it to turn the view"),
            (Some(Stage::Closed), _) => "Turn the view to check it. Enter cuts, Esc drops it".into(),
            (_, sketch::Shape::Polygon) => "Press the corners. Enter or a double-click closes it. Dragging turns the view".into(),
            _ => "Drag to draw. Drag with the right button to turn the view".into(),
        };
        let rect = Rect::from_min_size(pos2((top.x - across / 2.0).round(), top.y), vec2(across, high));
        let rect = self.panels.as_ref().and_then(|p| p.beside(rect, self.view.free)).unwrap_or(rect);
        let mut pressed = None;
        egui::Area::new(Id::unique("shapes")).order(egui::Order::Middle).movable(false).fixed_pos(rect.min).show(ui.ctx(), |ui| {
            ui.allocate_rect(rect, Sense::click());
            ui_kit::navigation_surface(ui, rect, ui_kit::NavigationSize::Regular, false);
            let mut y = rect.top() + inset;
            for row in &rows {
                let mut x = rect.left() + inset;
                for (id, icon, label, tip, chosen) in row {
                    let place = Rect::from_min_size(pos2(x, y), vec2(wide(label, labels), metrics.button));
                    x = place.right() + ui_kit::NAV_GAP;
                    if id.is_empty() {
                        ui_kit::navigation_separator(ui, place);
                        continue;
                    }
                    let kind = if chosen.is_some() { ui_kit::NavigationKind::Toggle } else { ui_kit::NavigationKind::Action };
                    let button = ui_kit::NavigationButton { id, label, icon, selected: *chosen == Some(true), kind, labels, menu: false };
                    let tip = if labels { tip.to_string() } else { format!("{label}: {tip}") };
                    if ui_kit::navigation_button(ui, place, button).backing_on_hover_text(tip).clicked() {
                        pressed = Some(*id);
                    }
                }
                y += metrics.button + ui_kit::NAV_GAP;
            }
            let laid = ui.painter().layout(says, FontId::proportional(t.font_label), t.text, (room - 24.0).max(120.0));
            let under = Rect::from_center_size(rect.center_bottom() + vec2(0.0, 10.0 + laid.size().y / 2.0), laid.size() + vec2(24.0, 8.0));
            ui.painter().rect(under, t.radius_md, t.overlay, Stroke::new(1.0, t.border), StrokeKind::Inside);
            ui.painter().galley(under.center() - laid.size() / 2.0, laid, t.text);
        });
        match pressed {
            Some("away" | "keep") => self.view.inside = pressed == Some("keep"),
            Some("front") => self.view.front = !self.view.front,
            Some("apply") => {
                if let Some(drawn) = self.view.take_drawn() {
                    self.use_drawn(&drawn, now);
                }
            }
            Some("drop") => self.view.drop_drawn(),
            Some(id) => {
                // Half an outline of one shape is none of another.
                self.view.drop_drawn();
                self.view.shape = sketch::SHAPES.iter().find(|s| s.1 == id).map_or(shape, |s| s.0);
            }
            None => {}
        }
    }

    fn big_picture(&mut self, ui: &mut Ui, k: usize, rect: Rect, free: Rect) {
        ui.painter().rect_filled(rect, 0.0, Tokens::view().viewport_top);
        let width = free.width().min(free.height() / 0.8).max(50.0).floor();
        let place = Rect::from_center_size(free.center(), vec2(width, width * 0.8));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place));
        let label = PICTURES.iter().find(|p| p.0 == k).map_or("", |p| p.1);
        let response = self.picture(&mut child, k, label, width);
        if k == DEPTH && let Some(p) = response.hover_pos() {
            let at = (p - response.rect.min) / response.rect.size();
            self.pointed = Some([f64::from(at.x), f64::from(at.y)]);
        }
        if response.backing_on_hover_text("Press to go back to the 3D view").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.big = None;
        }
    }
}

/// Text on one line, cut off where it gets too wide.
fn one_line(text: &str, font: FontId, color: Color32, width: f32) -> egui::text::LayoutJob {
    egui::text::LayoutJob { wrap: egui::text::TextWrapping::truncate_at_width(width), ..egui::text::LayoutJob::simple_singleline(text.into(), font, color) }
}

/// A row of a list to press, with something at its end and maybe a quieter line under it. What
/// does not fit is left out, and told under the pointer.
pub fn list_row(ui: &mut Ui, label: &str, about: &str, end: &str) -> egui::Response {
    let t = Tokens::get();
    let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), if about.is_empty() { 30.0 } else { 44.0 }), Sense::click());
    if row.hovered() || row.has_focus() {
        ui.painter().rect_filled(rect, t.radius_sm, t.hover);
    }
    let (p, font) = (ui.painter(), FontId::proportional(t.font_label));
    let end = p.text(rect.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, end, font.clone(), t.text_dim);
    let line = |text: &str, font, color| p.layout_job(one_line(text, font, color, end.left() - rect.left() - 16.0));
    let laid = line(label, font, if ui.is_enabled() { t.text } else { t.text_dim });
    let under = (!about.is_empty()).then(|| line(about, FontId::proportional(t.font_small), t.text_dim));
    let cut = laid.elided || under.as_ref().is_some_and(|u| u.elided);
    let top = rect.center().y - (laid.size().y + under.as_ref().map_or(0.0, |u| u.size().y)) / 2.0;
    let below = top + laid.size().y;
    p.galley(pos2(rect.left() + 8.0, top), laid, t.text);
    if let Some(under) = under {
        p.galley(pos2(rect.left() + 8.0, below), under, t.text_dim);
    }
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    if cut { row.on_hover_text(format!("{label}\n{about}").trim()) } else { row }
}

/// A path as it goes into an address.
fn escaped_path(path: &Path) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.:\\/".contains(&b);
    path.to_string_lossy().bytes().map(|b| if plain(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Opens a page of the settings of Windows.
fn windows_page(name: &str) {
    let _unused = std::process::Command::new("explorer").arg(name).spawn();
}

/// Shows a folder where Windows shows files.
fn show_folder(path: &Path) {
    let path = std::path::absolute(path).unwrap_or(path.into());
    let _unused = std::process::Command::new("explorer").arg(path).spawn();
}

/// Shows a file in its folder, or opens a folder. False if it is not there.
fn show_file(path: &Path) -> bool {
    if path.is_dir() {
        show_folder(path);
        return true;
    }
    #[cfg(windows)]
    if path.is_file() {
        use std::os::windows::process::CommandExt;
        // Explorer wants the quotes around the path only.
        let _unused = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
    }
    path.is_file()
}

/// Esc closes a list.
fn escaped(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(egui::Key::Escape))
}

/// A heading with some room above, so that it belongs to what follows.
pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(Tokens::get().space_6);
    ui_kit::section_heading(ui, title);
}

/// What can be done in the panel that stands in for the one of the workspace.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Task {
    Calibrate,
    Add,
    Open,
    Markers,
    Bring,
    Finish,
    Report,
    /// Move and Turn, with its handle in the view.
    Position,
    Axes,
}

/// What a panel asks, or has one place, before it goes on.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Question {
    /// The mesh is to be made again and would lose its edits.
    Losing,
    /// It was to be saved for printing as this kind of file, but may not be fit for it.
    Unfit(&'static str),
    /// Where the flat cut goes.
    Flat,
}

/// The tab Mesh has more buttons than a window has room for. These stand only in the menu of their
/// group then, the first of them first. What is not here always has its button: to make the mesh,
/// to choose, to delete, one tool of each group, the steps and Save.
const GIVE_WAY: [&str; 19] = ["pack", "solidcraft", "open", "turn_over", "sharpen", "even", "scale", "spikes", "flatten", "push", "more", "hollow", "pieces", "bridge", "fewer", "find", "erase", "thicken", "smooth"];

fn make_room(groups: &mut [ribbon::Group], room: f32) {
    for id in GIVE_WAY {
        let widths = |g: &ribbon::Group| g.buttons.iter().map(|b| b.size.min_width).collect::<Vec<_>>();
        if groups.iter().map(|g| ribbon::panel_width(&widths(g)) + ribbon::PANEL_GAP).sum::<f32>() <= room {
            return;
        }
        // A group without a button would be one that only opens its menu, and as wide.
        for group in groups.iter_mut().filter(|g| g.buttons.len() > 1) {
            // The name of the group is lit then for the tool in hand.
            group.running = group.buttons.iter().find(|b| b.id == id && b.pressed).map(|b| b.id).or(group.running);
            group.buttons.retain(|b| b.id != id);
        }
    }
}

/// The buttons that work on the mesh itself.
fn edits_mesh(id: &str) -> bool {
    matches!(id, "mesh delete" | "erase") || cards::of(id).is_some()
}

impl Task {
    /// The title and the icon of the panel then.
    fn face(self) -> [&'static str; 2] {
        match self {
            Task::Calibrate => ["Calibration", "target"],
            Task::Add => ["Add another scan", "add"],
            Task::Open => ["Open a saved scan", "folder"],
            Task::Markers => ["Stickers and tags", "scan"],
            Task::Bring => ["Bring a scan in", "add"],
            Task::Finish => ["Finish", "finish"],
            Task::Report => ["Report card", "report"],
            Task::Position => ["Move and turn", "move"],
            Task::Axes => ["Axes", "axes"],
        }
    }
}

/// A row with a choice of few. What was chosen, if that is another one now.
fn segments(ui: &mut Ui, label: &str, now: Option<usize>, names: &[&str], tip: &str) -> Option<usize> {
    let mut at = now.unwrap_or(usize::MAX);
    ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, label, |ui| ui_kit::segmented(ui, &mut at, names, Segments::default())));
    (Some(at) != now && at < names.len()).then_some(at)
}

/// A line around something on the model, which may be drawn or seen so flat that it turns straight back.
/// There a closed line sticks out over the whole window; a line with ends has such corners cut. Its
/// ends meet in the middle of a side, where they do not show.
fn around(mut points: Vec<Pos2>, stroke: Stroke) -> Shape {
    let (Some(first), Some(last)) = (points.first().copied(), points.last().copied()) else { return Shape::Noop };
    let middle = first.lerp(last, 0.5);
    points.insert(0, middle);
    points.push(middle);
    points.dedup();
    Shape::line(points, stroke)
}

/// A line that stays soft: a wide faint shade under a thin line, readable on black and white.
fn soft_line(p: &egui::Painter, points: Vec<Pos2>, color: Color32, shade: f32) {
    p.add(around(points.clone(), Stroke::new(3.0, Color32::from_black_alpha((50.0 * shade) as u8))));
    p.add(around(points, Stroke::new(1.25, color)));
}

/// What the scanner sees now, where it is in the space shown. On a model, those the scan knows are
/// drawn already.
fn live_spots((spots, place): &(Vec<Spot>, Option<M4>), joining: bool) -> Vec<Spot> {
    let to = if joining { *place } else { Some(UPRIGHT) };
    to.map_or(Vec::new(), |to| spots.iter().filter(|s| !joining || !s.known).map(|s| s.moved(&to)).collect())
}

/// Those the scan knows are bright.
fn mark_color(known: bool, sticker: bool) -> Color32 {
    match known {
        true if sticker => KNOWN_STICKER,
        true => KNOWN,
        false => Color32::from_white_alpha(190),
    }
}

/// A sticker that was found: its outer edge, and closer the same quiet ground and dot as a tag.
fn sticker(p: &egui::Painter, middle: Pos2, edge: Vec<Pos2>, color: Color32) {
    let radius = edge.iter().map(|e| e.distance(middle)).fold(0.0, f32::max);
    if radius < 2.5 {
        // Too far away for its shape.
        p.circle_filled(middle, 2.0, color.gamma_multiply(0.75));
        return;
    }
    let near = ((radius - 8.0) / 10.0).clamp(0.0, 1.0);
    p.add(Shape::convex_polygon(edge.clone(), Color32::from_rgb(34, 28, 50).gamma_multiply(0.4 * near), Stroke::NONE));
    soft_line(p, edge, color.gamma_multiply(0.8 + 0.15 * near), near);
    if near > 0.0 {
        p.circle_filled(middle, (radius * 0.07).clamp(1.5, 3.0), color.gamma_multiply(near));
    }
}

/// A gap nobody scanned yet: a line along its edge. What it is comes up under the pointer.
fn gap(p: &egui::Painter, middle: Pos2, edge: Vec<Pos2>) {
    let radius = edge.iter().map(|e| e.distance(middle)).fold(0.0, f32::max);
    let amber = Color32::from_rgb(240, 180, 90);
    if edge.len() < 3 || radius < 2.5 {
        // Too far away for its shape.
        p.circle_filled(middle, 2.5, amber);
        return;
    }
    let pointed = p.ctx().pointer_hover_pos().is_some_and(|at| at.distance(middle) < radius.max(10.0));
    p.add(around(edge.clone(), Stroke::new(4.0, Color32::from_black_alpha(70))));
    p.add(around(edge, Stroke::new(if pointed { 2.5 } else { 1.75 }, amber)));
    if pointed {
        let t = Tokens::get();
        let text = p.layout_no_wrap("Not scanned yet".into(), FontId::proportional(t.font_small), t.text);
        let card = Rect::from_center_size(middle - vec2(0.0, radius.min(60.0) + 20.0), text.size() + vec2(16.0, 8.0));
        p.rect(card, t.radius_md, t.overlay, Stroke::new(1.0, t.border), StrokeKind::Inside);
        p.galley(card.min + vec2(8.0, 4.0), text, t.text);
    }
}

/// A tag that was found. From afar it is only outlined; closer, or under the pointer, its number
/// comes up on a quiet ground, with a dot at its middle.
fn tag(p: &egui::Painter, corners: &[Pos2], id: Option<u64>, color: Color32) {
    let Some(middle) = crossing(corners) else { return };
    let next = |k: usize| corners[(k + 1) % corners.len()];
    let side = (0..corners.len()).map(|k| corners[k].distance(next(k))).fold(f32::MAX, f32::min);
    let pointed = p.ctx().pointer_hover_pos().is_some_and(|at| at.distance(middle) < side * 0.5);
    let near = ((side - 30.0) / 22.0).clamp(0.0, 1.0);
    let near = near.max(p.ctx().animate_bool_with_time(Id::unique(("tag", p.clip_rect().width() as i32, id)), pointed, 0.12));
    let mut round = Vec::with_capacity(6 * corners.len());
    for k in 0..corners.len() {
        // Each corner is a curve between points a little way along its two edges.
        let (before, at, after) = (corners[(k + corners.len() - 1) % corners.len()], corners[k], next(k));
        let (from, to) = (at.lerp(before, 0.16), at.lerp(after, 0.16));
        round.extend((0..6).map(|n| n as f32 / 5.0).map(|t| from.lerp(at, t).lerp(at.lerp(to, t), t)));
    }
    p.add(Shape::convex_polygon(round.clone(), Color32::from_rgb(20, 34, 32).gamma_multiply(0.62 * near), Stroke::NONE));
    // Small ones would only get dirty from the shade.
    soft_line(p, round, color.gamma_multiply(0.75 + 0.2 * near), ((side - 18.0) / 12.0).clamp(0.0, 1.0));
    if side > 12.0 {
        p.circle_filled(middle, (side * 0.035).clamp(1.5, 3.0), color.gamma_multiply(0.7 + 0.3 * near));
    }
    if let Some(id) = id.filter(|_| near > 0.0) {
        // Small tags under the pointer have their number beside them, where it can be read.
        let (font, at, anchor) = match side > 30.0 {
            true => ((side * 0.23).clamp(10.0, 17.0), middle + vec2(0.0, side * 0.09 + 2.0), Align2::CENTER_TOP),
            false => (13.0, middle - vec2(0.0, side * 0.5 + 8.0), Align2::CENTER_BOTTOM),
        };
        let white = Color32::from_white_alpha((235.0 * near) as u8);
        let laid = p.layout_no_wrap(id.to_string(), ui_kit::type_face::medium(font), white);
        let place = anchor.anchor_size(at, laid.size());
        if side <= 30.0 {
            let t = Tokens::get();
            p.rect_filled(place.expand2(vec2(7.0, 3.0)), 7.0, t.overlay.gamma_multiply(near));
            p.galley_with_override_text_color(place.min, laid, t.text.gamma_multiply(near));
            return;
        }
        p.galley(place.min, laid, white);
    }
}

/// Where the diagonals of a tag cross: its true middle, however it is tilted.
fn crossing(corners: &[Pos2]) -> Option<Pos2> {
    let [a, b, c, d] = *corners else { return None };
    let (u, v, w) = (c - a, d - b, b - a);
    let below = u.x * v.y - u.y * v.x;
    let middle = a + u * ((w.x * v.y - w.y * v.x) / below);
    middle.is_finite().then_some(middle)
}

/// The way back to the settings, by a press or Esc.
pub fn back_button(ui: &mut Ui) -> bool {
    ui_kit::text_button(ui, "‹ Back", true).clicked() || escaped(ui.ctx())
}

/// Colours that run into each other from left to right.
/// What the colours on the model mean.
fn legend(ui: &Ui, at: Pos2, [least, most]: [&str; 2], colors: &[Color32]) {
    let t = Tokens::get();
    let rect = Rect::from_center_size(at, vec2(300.0, 26.0));
    let (p, font) = (ui.painter(), FontId::proportional(t.font_small));
    p.rect(rect, t.radius_md, t.overlay, Stroke::new(1.0, t.border), StrokeKind::Inside);
    let left = p.text(rect.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, least, font.clone(), t.text);
    let right = p.text(rect.right_center() - vec2(12.0, 0.0), Align2::RIGHT_CENTER, most, font, t.text);
    gradient(p, Rect::from_min_max(pos2(left.right() + 10.0, at.y - 3.5), pos2(right.left() - 10.0, at.y + 3.5)), colors);
}

/// What the marks of `scene.wgsl` mean, in their colours.
const ORANGE: Color32 = Color32::from_rgb(250, 128, 20);
const RED: Color32 = Color32::from_rgb(237, 33, 51);

fn key(ui: &Ui, at: Pos2, entries: &[(&str, Color32)]) {
    let t = Tokens::get();
    let p = ui.painter();
    let words: Vec<_> = entries.iter().map(|(word, color)| (p.layout_no_wrap(word.to_string(), FontId::proportional(t.font_small), t.text), *color)).collect();
    let rect = Rect::from_center_size(at, vec2(words.iter().map(|w| w.0.size().x + 30.0).sum::<f32>() + 10.0, 26.0));
    p.rect(rect, t.radius_md, t.overlay, Stroke::new(1.0, t.border), StrokeKind::Inside);
    let mut x = rect.left() + 12.0;
    for (word, color) in words {
        p.rect_filled(Rect::from_center_size(pos2(x + 5.0, at.y), vec2(10.0, 10.0)), 2.0, color);
        let wide = word.size();
        p.galley(pos2(x + 16.0, at.y - wide.y / 2.0), word, t.text);
        x += wide.x + 30.0;
    }
}

fn gradient(p: &egui::Painter, track: Rect, colors: &[Color32]) {
    let mut scale = egui::Mesh::default();
    for (k, color) in colors.iter().enumerate() {
        let x = track.left() + track.width() * k as f32 / (colors.len() - 1) as f32;
        scale.colored_vertex(pos2(x, track.top()), *color);
        scale.colored_vertex(pos2(x, track.bottom()), *color);
        if k > 0 {
            let k = 2 * k as u32;
            scale.add_triangle(k - 2, k - 1, k);
            scale.add_triangle(k - 1, k, k + 1);
        }
    }
    p.add(Shape::mesh(scale));
}

/// Commands that belong together in the ribbon.
fn group<'a>(key: &'static str, icon: &'static str, buttons: Vec<ribbon::Button<'a>>) -> ribbon::Group<'a> {
    ribbon::Group {
        key,
        name: key,
        label: key,
        tip: key,
        more: buttons
            .iter()
            .map(|b| {
                let item = Item::action(b.id, b.label, b.icon).on_if(b.enabled);
                if b.pressed { item.checked(true) } else { item }
            })
            .collect(),
        commands: buttons.iter().map(|b| b.id).collect(),
        buttons,
        cells: Vec::new(),
        icon: Some(icon),
        enabled: true,
        open: false,
        running: None,
    }
}

/// A floating card in the kit's look.
fn card<R>(ui: &Ui, id: &'static str, rect: Rect, surface: Surface, add: impl FnOnce(&mut Ui) -> R) -> R {
    let container = Container::floating_card(surface);
    let ctx = ui.ctx();
    let shown = container.area(Id::unique(id)).fixed_pos(rect.min).movable(false).show(ctx, |ui| {
        let frame = container.frame(ctx, Tokens::get().toolbar, Side::Left).inner_margin(0.0);
        container
            .show_frame(ui, frame, rect, |ui| {
                ui.set_min_size((rect.size() - frame.total_margin().sum()).max(egui::Vec2::ZERO));
                add(ui)
            })
            .inner
    });
    shown.inner
}

/// How long a place that is shown has a ring around it, in seconds.
const POINTED: f64 = 10.0;

/// Has the program do what was pressed in the assistant's card, or says why it did not.
fn tell(host: &dyn Host, notice: &mut Option<(String, f64, bool)>, now: f64, what: &str, with: Value) -> bool {
    let done = host.chat_do(what, with);
    let good = done.is_ok();
    if let Err(why) = done {
        *notice = Some((why, now + 6.0, true));
    }
    good
}

/// Writes a file beside its place first, so that an unfinished one never replaces an old one.
fn write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let done = std::fs::write(&part, data).and_then(|()| std::fs::rename(&part, path));
    if done.is_err() {
        std::fs::remove_file(&part).ok();
    }
    done
}

impl App for Window {
    fn on_exit(&mut self) {
        self.chat.instruct(&mut |what, with| self.host.chat_do(what, with).is_ok());
        self.host.closing(self.told.as_deref());
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        window_chrome::release_press_taken_by_os(ctx, raw);
        window_chrome::release_stale_input(ctx, raw);
        window_chrome::collapse_pointer_motion(ctx, raw);
        let (set, cap) = self.prefs.mouse3d();
        self.mouse3d.sift(set, cap, &mut raw.events);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &Frame<'_>) {
        self.whole(ui);
    }
}

impl Window {
    /// All there is to see.
    fn whole(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        self.take_news(&ctx, now);
        if ctx.input(|i| i.key_pressed(egui::Key::F12)) {
            self.times = if self.times.is_some() { None } else { Some(VecDeque::new()) };
        }
        if let Some(times) = &mut self.times {
            times.push_back(ctx.input(|i| i.unstable_dt));
            if times.len() > 120 {
                times.pop_front();
            }
        }
        if let Some(panels) = &mut self.panels {
            panels.begin(&ctx);
        }
        self.take_files(&ctx, now);
        self.preferences(&ctx, now);
        self.arrive(&ctx);
        self.searching(&ctx, now);
        self.portrait();
        // The scanner's own button, a page or an agent may have begun something.
        if self.first.open && !self.status.phase.is_empty() {
            let begun = *self.first.begun.get_or_insert(self.status.scan.start);
            self.first.open = !self.status.running() && self.status.scan.job.is_none() && begun == self.status.scan.start;
        }
        self.chat.follow(&self.status);
        // A question counts as read only while nothing lies over it.
        let over = self.search.busy() || self.prefs.open() || self.asking.is_some() || self.tree.asks() || self.packs.asks() || self.brief.asks() || Menu::any_open(&ctx) || egui::Popup::is_any_open(&ctx);
        let covered = !self.chat.open || over || ctx.input(|i| i.viewport().focused == Some(false));
        // Also in the first frame after it: there may have been none for a while.
        if std::mem::replace(&mut self.covered, covered) || covered {
            self.chat.unread(now);
        }
        {
            // Before any card can take them for its own.
            let (host, notice) = (self.host.clone(), &mut self.notice);
            let mut tell = |what: &str, with: Value| tell(&*host, notice, now, what, with);
            self.chat.keys(&ctx, !covered, &mut tell);
            self.chat.wishes = self.prefs.now.chat;
            if self.prefs.started() {
                self.chat.begin(&mut tell);
            }
        }
        self.cap(&ctx, now);
        let whole = ctx.content_rect();
        Packs::hint(&ctx, whole);
        // On whole pixels, so that the picture is not smeared.
        let ppp = ctx.pixels_per_point();
        let top = ((whole.top() + BAR) * ppp).round() / ppp;
        let space = Rect::from_min_max(pos2(whole.left(), top), whole.max);
        let ribbon = Rect::from_min_size(space.min + vec2(SHELL_GAP, SHELL_GAP), vec2(space.width() - 2.0 * SHELL_GAP, RIBBON));
        let cards = Rect::from_min_max(pos2(space.left(), ribbon.bottom() + SHELL_GAP), pos2(space.right(), space.bottom() - STRIP - SHELL_GAP));
        self.follow_tree(&ctx, now);
        // What the panels leave free.
        let free = if self.first.open {
            self.place_panels(&ctx, space, space.shrink(SHELL_GAP), &[])
        } else {
            let room = Rect::from_min_max(cards.min + vec2(SHELL_GAP, 0.0), cards.max - vec2(SHELL_GAP, SHELL_GAP));
            self.place_panels(&ctx, space, room, &[ribbon, Rect::from_min_max(pos2(space.left(), cards.bottom()), space.max)])
        };
        let floating = self.panels.as_ref().map_or_else(Vec::new, Panels::floating);
        let set = self.prefs.navigator();
        let (corner, half) = (set.corner, set.half());
        // At the bottom it stands above the bar there when there is no room beside that.
        let low = if free.width() < 640.0 && matches!(corner, Corner::BottomLeft | Corner::BottomRight) { 44.0 } else { 0.0 };
        let compass = set.clear(Rect::from_min_max(free.min, free.max - vec2(0.0, low)), SHELL_GAP, &floating);

        let guided = self.shows(Task::Calibrate) && self.desk.guide.is_some();
        self.view.free = free;
        match self.big {
            // Nothing is seen of it, and it must not take the mouse.
            _ if self.first.open => {}
            Some(k) => self.big_picture(ui, k, space, free.shrink2(vec2(8.0, 60.0))),
            // Being led round the board needs the whole view.
            None if guided => {
                if let Some(guide) = &self.desk.guide {
                    self.room.show(ui, space, free, guide, now);
                }
            }
            None => {
                self.space(ui, space, compass, now);
                self.compass(ui, compass, now);
            }
        }
        if !guided && !self.first.open {
            // Beside what stands in the corner, or under it when that is too narrow.
            let (left, right) = (compass.x - half - 2.0 * SHELL_GAP, compass.x + half + 2.0 * SHELL_GAP);
            let beside = match corner {
                Corner::TopLeft => Rect::from_min_max(pos2(right, free.top()), free.max),
                Corner::TopRight => Rect::from_min_max(free.min, pos2(left, free.bottom())),
                Corner::BottomLeft | Corner::BottomRight => free,
            };
            let under = Rect::from_min_max(pos2(free.left(), compass.y + half + SHELL_GAP), free.max);
            let room = if beside.width() < 200.0 && beside != free { under } else { beside };
            let below = self.gauge(ui, room);
            if self.big.is_none() && !self.desk.busy() && !self.shows(Task::Add) && self.question != Some(Question::Losing) {
                self.shapes(ui, pos2(room.center().x, below), room.width(), now);
            }
        }
        self.title_bar(ui, Rect::from_min_max(whole.min, pos2(whole.right(), top)));
        if self.first.open {
            let room = Rect::from_x_y_ranges(free.left() - SHELL_GAP..=free.right() + SHELL_GAP, space.y_range());
            self.first_page(ui, room, now);
            // After the page, which covers all of its room.
            self.show_panels(ui);
            self.about(&ctx);
            self.keys(&ctx);
            self.leaving(&ctx, now);
            self.finish_panels(ui, now);
            window_chrome::resize_zones(ui);
            return;
        }
        self.about(&ctx);
        let (button, bar) = ribbon.split_left_right_at_x(ribbon.left() + SWITCHER);
        self.switcher(ui, button);
        self.ribbon(ui, bar.with_min_x(bar.left() + SHELL_GAP));
        if self.desk.busy() {
            self.view.pressed = None;
        }
        self.attend_features(ui.ctx());
        self.attend_places(ui.ctx());
        self.attend_print(ui.ctx());
        self.attend_box(ui.input(|i| i.time), self.level());
        self.show_panels(ui);
        if !guided {
            self.navigation(ui, free.center_bottom());
        }
        self.strip(ui, space);
        if self.big.is_none() {
            self.welcome(ui, free);
            self.next_step(ui, free);
        }
        self.messages(ui, free.shrink2(vec2(0.0, 44.0)), now);
        self.keys(&ctx);
        self.leaving(&ctx, now);
        self.finish_panels(ui, now);
        window_chrome::resize_zones(ui);
        navigator::settle(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_middle_of_a_tilted_tag() {
        // The far side looks shorter, so the middle is nearer to it than to the near one.
        let seen = [(-1.0, 0.0), (1.0, 0.0), (3.0, 4.0), (-3.0, 4.0)].map(|(x, y)| pos2(x, y));
        assert!((crossing(&seen).unwrap() - pos2(0.0, 1.0)).length() < 1e-5);
        assert_eq!((crossing(&[Pos2::ZERO; 4]), crossing(&seen[..3])), (None, None));
    }

    #[test]
    fn paths_go_whole_into_an_address() {
        assert_eq!(escaped_path(Path::new("D:\\Mis cosas\\taza 50%+ñ&#")), "D:\\Mis%20cosas\\taza%2050%25%2B%C3%B1%26%23");
    }

    #[test]
    fn a_failed_save_keeps_the_old_file() {
        let dir = std::env::temp_dir().join(format!("einstar-app-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.ply");
        write(&file, b"old").unwrap();
        write(&file, b"new").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        // A folder of that name cannot be replaced; nothing is left behind.
        let folder = dir.join("b.ply");
        std::fs::create_dir_all(folder.join("full")).unwrap();
        assert!(write(&folder, b"x").is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A program that only knows its workspace and a scan with a mesh.
    /// The second is what it was told to do.
    struct Fake(Mutex<(u64, String, bool)>, Mutex<Vec<(String, Value)>>);

    impl Host for Fake {
        fn next(&self, _: u64) -> crate::Next {
            let now = self.0.lock().unwrap();
            let size = json!({ "version": 1, "corners": 7, "triangles": 9 });
            let mesh = json!({ "settings": {}, "detail_mm": 1, "triangles": 9, "current": true, "shown": now.2 });
            let scan = json!({ "frames": 9, "model": size, "mesh": mesh, "edit": { "version": 1 }, "inspect": features::tests::told(), "make": {}, "saved": { "name": "one", "bytes": 9 }, "saves": ["ply", "stl"] });
            crate::Next { seq: now.0, state: json!({ "phase": "off", "workspace": now.1, "scan": scan, "chat": {} }), pictures: Vec::new() }
        }
        fn send(&self, path: &str, query: &str, body: &[u8]) -> Result<(), String> {
            let mut now = self.0.lock().unwrap();
            match path {
                _ if path == "/stray" || path.starts_with("/edit/") => self.1.lock().unwrap().push((path.into(), serde_json::from_slice(body).unwrap())),
                "/workspace" => now.1 = query.into(),
                "/result" => now.2 = query == "mesh",
                "/scan" if query == "leave" => now.1 = query.into(),
                "/open" => now.1 = format!("opened {query}"),
                _ => {}
            }
            now.0 += 1;
            Ok(())
        }
        fn command(&self, id: &str, with: &Value) -> Result<Value, String> {
            self.1.lock().unwrap().push((id.into(), with.clone()));
            match id {
                "project.file_info" => Ok(json!({ "title": "Bike", "kind": "project", "here": "Bike" })),
                "project.open_file" => {
                    self.0.lock().unwrap().1 = with.to_string();
                    Ok(json!({ "title": "Bike" }))
                }
                _ if id.starts_with("scan.") => Ok(Value::Null),
                _ => Err("not here".into()),
            }
        }
        fn model(&self) -> Option<Arc<dyn crate::Mesh>> { None }
        fn opens_files(&self) -> bool {
            let mut now = self.0.lock().unwrap();
            let new = now.1 == "new kind";
            if new {
                now.1 = "scanning".into();
            }
            new
        }
        fn chosen(&self) -> Option<Arc<dyn crate::Chosen>> { None }
        fn problems(&self) -> Value { Value::Null }
        fn scans(&self) -> (PathBuf, Vec<(String, u64)>) { Default::default() }
        fn file(&self, _: &str) -> Result<Vec<u8>, String> { Err(String::new()) }
        fn save_photos(&self, _: &Path) -> Result<(), String> { Err(String::new()) }
        fn calibration(&self) -> Value { Value::Null }
        fn board_sheet(&self) -> Vec<u8> { Vec::new() }
        fn markers(&self) -> Vec<Marker> { vec![Marker { id: "tags-20".into(), name: "20 mm tags".into(), about: String::new(), usual: true }] }
        fn tag_sheet(&self, _: f64, _: u64, _: &Path) -> Result<(), String> { Err(String::new()) }
        fn window_opened(&self) {}
        fn closing(&self, _: Option<&str>) {}
        fn shared(&self) -> bool { false }
        fn away(&self, _: bool) {}
        fn again(&self) {}
        fn ask(&self, id: &str, with: &Value) -> Result<Value, String> {
            if id == "model.pack" {
                self.1.lock().unwrap().push((id.into(), with.clone()));
            }
            let around = json!({ "low_mm": [10, 10, 5], "high_mm": [90, 70, 45], "turn_deg": 0 });
            match id {
                "model.report" => Ok(report::tests::told()),
                "model.box" => Ok(json!({ "box": around, "points": 9, "outside": 2, "version": 1 })),
                _ => Err(String::new()),
            }
        }
        fn found(&self, all: &[Value], words: &str) -> Vec<String> {
            let has = |c: &&Value| c["label"].as_str().is_some_and(|l| l.to_lowercase().contains(words));
            all.iter().filter(has).filter_map(|c| c["id"].as_str().map(String::from)).collect()
        }
    }

    /// Brings the window its state before every frame. The thread that does it in the program can be
    /// late on a busy computer, and a frame here does not wait for it.
    fn by_hand(host: Arc<Fake>, window: &mut Window) -> impl Fn() + use<> {
        let (out, news) = std::sync::mpsc::channel();
        window.news = news;
        move || out.send(News { status: Status::read(&host.next(0).state), ..News::default() }).unwrap()
    }

    fn words(shape: &Shape, out: &mut Vec<(String, Pos2)>) {
        match shape {
            Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect().center())),
            Shape::Vec(all) => all.iter().for_each(|s| words(s, out)),
            _ => {}
        }
    }

    #[test]
    fn the_handle_moves_where_one_looks_inside() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default())), ctx.clone(), None);
        window.view = View::of_a_box();
        let mut time = 0.0;
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            time += 0.1;
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(time), events, ..Default::default() };
            let _ = ctx.run_ui(raw, |ui| window.slice_handle(ui));
        };
        for axis in 0..3 {
            window.view.look_inside(axis);
            frame(&mut window, Vec::new());
            let (from, before) = (window.handle.unwrap(), window.view.slice.unwrap().at);
            // Dragged to where a point 10 mm on is seen.
            let [a, .., c] = window.view.divided().unwrap();
            let middle: V3 = std::array::from_fn(|k| (a[k] + c[k]) / 2.0);
            let mut on = middle;
            on[axis] += 10.0;
            let to = from + (window.view.on_screen(on).unwrap() - window.view.on_screen(middle).unwrap());
            let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![egui::Event::PointerMoved(from)], vec![button(from, true)], vec![egui::Event::PointerMoved(from + (to - from) / 2.0)], vec![egui::Event::PointerMoved(to)], vec![button(to, false)]] {
                frame(&mut window, events);
            }
            let moved = window.view.slice.unwrap().at - before;
            assert!((moved - 10.0).abs() < 1.5, "{axis}: {moved}");
        }
    }

    /// A lasso drawn straight to and fro once hid the model behind one colour.
    #[test]
    fn a_line_around_something_flat_stays_where_it_is() {
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |_| ());
        for flat in [vec![[100.0, 100.0], [180.0, 160.0], [260.0, 220.0]], vec![[100.0, 100.0], [260.0, 220.0], [100.0, 100.0]], vec![[100.0, 100.0], [260.0, 220.0], [101.0, 100.0]], vec![[150.0, 150.0]; 3]] {
            let shape = around(flat.iter().map(|a| Pos2::from(*a)).collect(), Stroke::new(5.0, Color32::WHITE));
            let clip_rect = Rect::EVERYTHING;
            for part in ctx.tessellate(vec![egui::epaint::ClippedShape { clip_rect, shape, transform_after_tessellation: Default::default() }], 1.0) {
                let egui::epaint::Primitive::Mesh(mesh) = part.primitive else { continue };
                assert!(mesh.vertices.iter().all(|v| Rect::from_min_max(pos2(90.0, 90.0), pos2(270.0, 230.0)).contains(v.pos)), "{flat:?}: {:?}", mesh.calc_bounds());
            }
        }
    }

    /// The handle of Move and Turn, in a view without a picture.
    #[test]
    fn a_scan_is_dragged_by_its_handle() {
        use crate::camera::{multiply, place as placed, M4};
        use crate::gizmo::{Gizmo, Handle};
        look::install();
        let ctx = egui::Context::default();
        let host = Arc::new(Fake(Mutex::new((1, "processing".into(), false)), Mutex::default()));
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        window.view = View::of_a_box();
        // From so far away all of it is as large.
        window.view.camera.flat = true;
        let middle = [50.0, 40.0, 30.0];
        let begun = Shown { start: 1, version: 5, current: true, bounds: Some([[0.0; 3], [100.0, 80.0, 60.0]]), level: crate::camera::UPRIGHT };
        let (mut time, mut card) = (0.0, true);
        let mut frame = |window: &mut Window, shown: Shown, card: bool, ctrl: bool, events: Vec<egui::Event>| {
            time += 0.1;
            let keys = egui::Event::ModifiersChanged(egui::Modifiers { ctrl, command: ctrl, ..Default::default() });
            let events = [vec![keys], events].concat();
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(time), events, ..Default::default() };
            let mut busy = false;
            let _ = ctx.run_ui(raw, |ui| {
                busy = window.place.handle(ui, &mut window.view, Some(shown), card, true);
                window.place.paint(ui, &window.view);
            });
            busy
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let told = || std::mem::take(&mut *host.1.lock().unwrap());
        let on = |window: &Window, p: V3| window.view.on_screen(p).unwrap();
        // Beside it the pointer is for the view.
        assert!(!frame(&mut window, begun, card, false, vec![egui::Event::PointerMoved(pos2(20.0, 20.0))]));

        // Up by about 20 mm. Nothing is done before the button is let go, but it is shown.
        let from = Gizmo::grip(&window.view, middle, Handle::Axis(2));
        let way = on(&window, [50.0, 40.0, 50.0]) - on(&window, middle);
        assert!(frame(&mut window, begun, card, false, vec![egui::Event::PointerMoved(from), button(from, true)]));
        assert!(frame(&mut window, begun, card, false, vec![egui::Event::PointerMoved(from + way)]));
        let up = window.place.typed().0[2];
        assert!((up - 20.0).abs() < 0.11 && (up * 10.0 - (up * 10.0).round()).abs() < 1e-9, "{up}");
        assert!(placed(&window.place.carried().unwrap(), middle) == [50.0, 40.0, 30.0 + up] && told().is_empty());
        // With Ctrl to whole mm.
        frame(&mut window, begun, card, true, Vec::new());
        let whole = window.place.typed().0[2];
        assert!(whole == whole.round() && (whole - up).abs() <= 0.5);
        // Esc puts it back, also with Ctrl held, and letting go does nothing then.
        let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        frame(&mut window, begun, card, true, vec![esc.clone()]);
        frame(&mut window, begun, card, false, vec![button(from + way, false)]);
        assert!(window.place.carried().is_none() && window.place.typed() == ([0.0; 3], 0.0) && told().is_empty());

        // Another window came in front while it was dragged: the kit lets go of it far away.
        for again in [false, true] {
            frame(&mut window, begun, card, false, vec![egui::Event::PointerMoved(from), button(from, true)]);
            frame(&mut window, begun, card, false, vec![egui::Event::PointerMoved(from + way)]);
            assert!(window.place.carried().is_some());
            let next = if again { from } else { from + way };
            let away = next + vec2(1000.0, 1000.0);
            let mut events = vec![egui::Event::PointerMoved(away), button(away, false)];
            events.push(if again { egui::Event::PointerMoved(next) } else { egui::Event::PointerGone });
            frame(&mut window, begun, card, false, events);
            assert!(window.place.carried().is_none() && window.place.typed() == ([0.0; 3], 0.0) && told().is_empty());
        }

        // Typed first, then dragged on from there: one step for both. The handle stands where the numbers say.
        window.place.type_in([0.0, 0.0, 5.0], 0.0);
        frame(&mut window, begun, card, false, Vec::new());
        let from = Gizmo::grip(&window.view, [50.0, 40.0, 35.0], Handle::Axis(2));
        frame(&mut window, begun, card, true, vec![egui::Event::PointerMoved(from), button(from, true)]);
        frame(&mut window, begun, card, true, vec![egui::Event::PointerMoved(from + way)]);
        frame(&mut window, begun, card, true, vec![button(from + way, false)]);
        window.place.finish();
        let all = told();
        let up = all[0].1["z"].as_f64().unwrap();
        assert!(all.len() == 1 && all[0].0 == "scan.move" && up == up.round() && up == 25.0, "{all:?}");
        // The numbers are at 0, and the scan stays where it was dragged until its model is there.
        assert_eq!(window.place.typed(), ([0.0; 3], 0.0));
        let by = window.place.carried().unwrap();
        assert!(!frame(&mut window, begun, card, false, Vec::new()) && window.place.carried() == Some(by));
        let moved = Shown { version: 6, level: multiply(&by, &begun.level), ..begun };
        window.place.follow();
        frame(&mut window, moved, card, false, Vec::new());
        assert!(window.place.carried().is_none());

        // Round the middle, which went along.
        let middle = [50.0, 40.0, 30.0 + up];
        let from = Gizmo::grip(&window.view, middle, Handle::Ring(2));
        // About a quarter of it.
        let along = on(&window, middle) + (from - on(&window, middle)).rot90();
        frame(&mut window, moved, card, false, vec![egui::Event::PointerMoved(from), button(from, true)]);
        frame(&mut window, moved, card, false, vec![egui::Event::PointerMoved(along)]);
        frame(&mut window, moved, card, true, Vec::new());
        let (_, degrees) = window.place.typed();
        assert!(degrees != 0.0 && degrees % 15.0 == 0.0, "{degrees}");
        frame(&mut window, moved, card, true, vec![button(along, false)]);
        window.place.finish();
        let all = told();
        let at: Vec<f64> = all[0].1["at"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        assert!(all.len() == 1 && all[0].0 == "scan.turn" && all[0].1["degrees"] == degrees && all[0].1["about"] == "z" && all[0].1["version"] == 6, "{all:?}");
        assert!((0..3).all(|k| (at[k] - middle[k]).abs() < 1e-9), "{at:?}");
        let by: M4 = window.place.carried().unwrap();
        assert!(placed(&by, middle).iter().zip(middle).all(|(a, b)| (a - b).abs() < 1e-9));
        let turned = Shown { version: 7, level: multiply(&by, &moved.level), ..begun };
        window.place.follow();

        // A press without a drag does nothing. With the card out of sight there is no handle, and what was typed is gone.
        frame(&mut window, turned, card, false, Vec::new());
        let from = Gizmo::grip(&window.view, middle, Handle::Ball);
        frame(&mut window, turned, card, false, vec![egui::Event::PointerMoved(from), button(from, true)]);
        frame(&mut window, turned, card, false, vec![button(from, false)]);
        assert!(told().is_empty() && window.place.carried().is_none());
        window.place.type_in([3.0, 0.0, 0.0], 0.0);
        frame(&mut window, turned, card, false, Vec::new());
        assert!(window.place.carried().is_some());
        card = false;
        assert!(!frame(&mut window, turned, card, false, vec![egui::Event::PointerMoved(from)]));
        assert!(window.place.carried().is_none() && window.place.typed() == ([0.0; 3], 0.0));
    }

    #[test]
    fn a_side_of_the_box_is_dragged() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default())), ctx.clone(), None);
        window.view = View::of_a_box();
        window.status = Status::read(&json!({ "workspace": "processing", "scan": { "frames": 5, "model": { "version": 1, "corners": 9 } } }));
        assert!(window.status.can(Do::Stray));
        window.view.crop = Crop::begin(&*window.host, false, None).ok();
        let (mut time, level) = (0.0, std::cell::Cell::new(UPRIGHT));
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            time += 0.1;
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), time: Some(time), events, ..Default::default() };
            let _ = ctx.run_ui(raw, |ui| {
                window.attend_box(time, Some(level.get()));
                window.box_handles(ui);
            });
        };
        frame(&mut window, Vec::new());
        assert_eq!(window.grips.len(), 6);
        // The upper face is the last.
        let from = window.grips[5];
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // Came from far away and was pressed between two pictures: that moves nothing yet.
        frame(&mut window, vec![egui::Event::PointerMoved(pos2(20.0, 20.0))]);
        frame(&mut window, vec![egui::Event::PointerMoved(from), button(from, true)]);
        assert!(window.view.crop.as_ref().unwrap().cut()["box"]["high_mm"][2] == 45.0);
        for events in [vec![egui::Event::PointerMoved(from + vec2(0.0, -20.0))], vec![egui::Event::PointerMoved(from + vec2(0.0, -40.0))], vec![button(from + vec2(0.0, -40.0), false)]] {
            frame(&mut window, events);
        }
        let cut = window.view.crop.as_ref().unwrap().cut();
        assert!(cut["box"]["high_mm"][2].as_f64().unwrap() > 45.0 && cut["box"]["low_mm"] == json!([10.0, 10.0, 5.0]), "{cut}");
        // With another tool in hand, and while something is worked out, it waits as it is.
        let same = |window: &Window| window.view.crop.as_ref().is_some_and(|c| c.cut()["box"] == cut["box"]);
        window.view.pick_up(Some(Tool::Cut));
        frame(&mut window, Vec::new());
        assert!(window.grips.is_empty() && !window.view.boxing && same(&window));
        window.view.pick_up(None);
        window.status.scan.job = Some(("Refining".into(), 0.5));
        frame(&mut window, Vec::new());
        assert!(window.grips.is_empty() && same(&window));
        window.status.scan.job = None;
        frame(&mut window, Vec::new());
        assert!(window.grips.len() == 6 && window.view.boxing && same(&window));
        // Levelled anew by less than a millimetre it stays. Round a scan that was moved it would be in
        // the wrong place.
        let aside = |mm| level.set(std::array::from_fn(|i| if i == 12 { mm } else { UPRIGHT[i] }));
        aside(0.5);
        frame(&mut window, Vec::new());
        assert!(window.view.boxing && same(&window));
        // Pressed again after the scan was moved, the button lays a new one: the old does not count.
        assert!(window.still_right(false, Some(level.get())) && !window.still_right(true, Some(level.get())));
        aside(30.0);
        assert!(!window.still_right(false, Some(level.get())));
        frame(&mut window, Vec::new());
        assert!(window.view.crop.is_none() && window.grips.is_empty() && window.notice.is_some());
    }

    #[test]
    fn a_pack_asks_first_what_the_part_is_for() {
        look::install();
        let ctx = egui::Context::default();
        let host = Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default()));
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        window.first.open = false;
        let tell = by_hand(host.clone(), &mut window);
        let mut time = 0.0;
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            tell();
            time += 0.1;
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), time: Some(time), events, ..Default::default() };
            let _unused = ctx.run_ui(raw, |ui| window.whole(ui));
        };
        (0..4).for_each(|_| frame(&mut window, Vec::new()));
        // It lies over whatever card is there.
        window.show(Some(Task::Finish));
        window.act(&ctx, "pack cad bare");
        (0..3).for_each(|_| frame(&mut window, Vec::new()));
        let packed = || host.1.lock().unwrap().iter().find(|c| c.0 == "model.pack").map(|c| c.1.clone());
        assert!(window.brief.asks() && packed().is_none());
        // Nor does the search come up over it.
        frame(&mut window, vec![egui::Event::Key { key: egui::Key::K, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers { ctrl: true, command: true, ..Default::default() } }]);
        assert!(window.brief.asks() && !window.search.busy());
        // It can be typed right away, and Enter is the button.
        frame(&mut window, vec![egui::Event::Text("A lid".into())]);
        assert!(window.brief.asks() && window.brief.text() == "A lid");
        frame(&mut window, vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        assert!(!window.brief.asks());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while packed().is_none() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(packed(), Some(json!({ "for": "cad", "photos": "none", "about": "A lid" })));
    }

    #[test]
    fn the_list_and_the_tabs_can_be_pressed() {
        look::install();
        let host = Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default()));
        let ctx = egui::Context::default();
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        window.first.open = false;
        let tell = by_hand(host.clone(), &mut window);
        let mut time = 0.0;
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            tell();
            time += 0.1;
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), time: Some(time), events, ..Default::default() };
            let mut seen = Vec::new();
            ctx.run_ui(raw, |ui| window.whole(ui)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen
        };
        // Presses the topmost of these words.
        let mut press = |window: &mut Window, text: &str| {
            let mut seen = (0..4).map(|_| frame(window, Vec::new())).last().unwrap();
            // What a thread of its own has to find out first, as for the report card, can be late on a busy computer.
            let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !seen.iter().any(|w| w.0 == text) && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(5));
                seen = (0..4).map(|_| frame(window, Vec::new())).last().unwrap();
            }
            let at = seen.iter().filter(|w| w.0 == text).map(|w| w.1).min_by(|a, b| a.y.total_cmp(&b.y)).unwrap_or_else(|| panic!("no {text} in {seen:?}"));
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
                frame(window, events);
            }
            (0..4).for_each(|_| drop(frame(window, Vec::new())));
        };
        for (k, place) in PLACES.iter().enumerate().cycle().skip(1).take(3) {
            let before = PLACES[window.status.workspace as usize].name;
            press(&mut window, before);
            press(&mut window, place.name);
            assert_eq!((host.0.lock().unwrap().1.as_str(), window.status.workspace as usize), (place.id, k));
            for (id, name) in place.tabs {
                press(&mut window, name);
                assert_eq!((window.tabs.now(window.status.workspace), window.editing, window.shows(Task::Markers)), (*id, false, *id == "setup"), "{name}");
                if *id == "features" {
                    press(&mut window, "Cylinder");
                    assert_eq!((window.view.tool, window.features.kind), (Some(Tool::Fit), 1));
                    press(&mut window, "Bore");
                    press(&mut window, "Top");
                    assert_eq!(window.features.chosen(), [2, 1]);
                    press(&mut window, "Make Datums A and B");
                    assert!(window.features.chosen().is_empty() && window.features.datums() == [2, 1]);
                    press(&mut window, "Clear");
                    assert!(window.features.datums().is_empty());
                }
            }
        }
        // Now the tab View of Scanning is open.
        assert!(window.prefs.grid() && window.prefs.background_now() == 0 && !window.prefs.navigator_now().solid);
        press(&mut window, "Grid");
        press(&mut window, "Background");
        press(&mut window, "Dark");
        press(&mut window, "Navigator");
        press(&mut window, "Solid");
        assert!(!window.prefs.grid() && window.prefs.background_now() == 1 && window.prefs.navigator_now().solid);
        // Setup opens with its list, and calibrating takes its place.
        press(&mut window, "Setup");
        press(&mut window, "Calibrate");
        assert!(window.shows(Task::Calibrate));
        press(&mut window, "Scan");
        assert!(window.task().is_none());
        // The report card leads to what helps.
        for (line, place, tab) in [("Closed", Workspace::Processing, "mesh"), ("Covered", Workspace::Scanning, "scan")] {
            let before = PLACES[window.status.workspace as usize].name;
            press(&mut window, before);
            press(&mut window, "Inspection");
            press(&mut window, "Measure");
            press(&mut window, "Report Card");
            assert!(window.shows(Task::Report));
            press(&mut window, line);
            assert_eq!((window.status.workspace, window.tabs.now(place), window.shows(Task::Report)), (place, tab, false), "{line}");
        }

        // The scan is moved by the buttons and the card.
        let open = PLACES[window.status.workspace as usize].name;
        press(&mut window, open);
        press(&mut window, "Processing");
        press(&mut window, "Points");
        let told = |host: &Fake| std::mem::take(&mut *host.1.lock().unwrap()).into_iter().filter(|c| c.0.starts_with("scan.")).collect::<Vec<_>>();
        _ = told(&host);
        // Each step is done beside the drawing, and the next one waits for it.
        press(&mut window, "Centre");
        window.place.finish();
        assert_eq!(told(&host), [("scan.centre".to_string(), json!({}))]);
        window.act(&ctx, "position");
        press(&mut window, "+90°");
        window.place.finish();
        assert_eq!(told(&host), [("scan.turn".to_string(), json!({ "about": "z", "degrees": 90.0 }))]);
        // What is typed is done as one step, and the numbers are at 0 again.
        window.place.type_in([1.0, 0.0, 2.5], 30.0);
        press(&mut window, "Apply");
        window.place.finish();
        assert_eq!(told(&host), [("scan.turn".to_string(), json!({ "about": "z", "degrees": 30.0, "x": 1.0, "y": 0.0, "z": 2.5 }))]);
        press(&mut window, "Apply");
        assert!(told(&host).is_empty());
        // The axes and the zero point have a card of their own: first what it is laid by, then the places that are
        // pressed.
        window.act(&ctx, "axes");
        press(&mut window, "Press a place");
        assert!(window.shows(Task::Axes) && window.view.tool == Some(Tool::Zero) && window.place.press == Placing::Zero);
        window.act(&ctx, "axes");
        assert!(window.task().is_none() && window.view.tool.is_none());
        window.act(&ctx, "axes");
        assert!(window.shows(Task::Axes) && window.view.tool == Some(Tool::Zero) && window.place.press == Placing::Axes);
        window.place.finish();
        assert!(window.place.take(&ctx, [1.0, 2.0, 3.0], 7));
        window.place.finish();
        // Too narrow for three words in a row, this is a list.
        press(&mut window, "Face");
        press(&mut window, "Edge");
        assert!(!window.place.take(&ctx, [1.0, 2.0, 3.0], 7) && !window.place.take(&ctx, [1.0, 2.0, 3.0], 8) && window.place.take(&ctx, [4.0, 2.0, 3.0], 8));
        window.place.finish();
        assert_eq!(told(&host), [
            ("scan.axes".to_string(), json!({ "at": [1.0, 2.0, 3.0], "version": 7, "face": "bottom" })),
            ("scan.axes".to_string(), json!({ "at": [1.0, 2.0, 3.0], "to": [4.0, 2.0, 3.0], "version": 8, "along": "x" })),
        ]);
        window.view.pick_up(Some(Tool::Zero));
        window.act(&ctx, "position");
        assert!(window.shows(Task::Position) && window.view.tool.is_none());
        press(&mut window, "‹ Back");
        assert!(window.task().is_none() && window.view.tool.is_none() && told(&host).is_empty());
        // Another card takes its place.
        window.act(&ctx, "position");
        window.act(&ctx, "ticks");
        assert!(window.shows(Task::Markers));
        window.act(&ctx, "position");
        assert!(window.shows(Task::Position));
    }

    /// Folded or closed, the panel that says what to press would leave the tool without a word.
    #[test]
    fn what_is_begun_opens_its_panel_once() {
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "inspection".into(), false)), Mutex::default())), ctx.clone(), None);
        window.first.open = false;
        window.tabs.open(Workspace::Inspection, "compare");
        let fold = |window: &mut Window, which| window.panels.as_mut().unwrap().fold(which);
        let folded = |window: &Window, which| window.panels.as_ref().unwrap().is_folded(which);
        window.panels.as_mut().unwrap().set_open(Which::Measure, false);
        window.status = Status::read(&json!({ "phase": "off", "workspace": "inspection", "scan": { "frames": 9, "compare": { "id": 1, "current": true, "shown": true, "look": "scan" } } }));
        window.attend_places(&ctx);
        assert!(window.panels.as_ref().unwrap().is_open(Which::Measure) && window.view.tool == Some(Tool::Match));
        fold(&mut window, Which::Measure);
        window.attend_places(&ctx);
        assert!(folded(&window, Which::Measure), "folded again, it stays so");
        // Without the places there is nothing to press.
        window.status.scan.comparing = None;
        window.attend_places(&ctx);
        assert_eq!(window.view.tool, None);
    }

    /// Each has a card of its own in the same place, and a box without its card could not be cut.
    #[test]
    fn the_box_and_moving_the_scan_take_turns() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "processing".into(), false)), Mutex::default())), ctx.clone(), None);
        window.first.open = false;
        window.view = View::of_a_box();
        window.status = Status::read(&json!({ "workspace": "processing", "scan": { "frames": 5, "model": { "version": 1, "corners": 9 } } }));
        window.act(&ctx, "position");
        assert!(matches!(window.task(), Some(Task::Position)));
        window.act(&ctx, "box");
        window.attend_box(0.0, None);
        assert!(window.task().is_none() && window.view.boxing);
        // It waits under the card of the other, and its button brings it back.
        window.act(&ctx, "position");
        window.attend_box(0.0, None);
        assert!(matches!(window.task(), Some(Task::Position)) && !window.view.boxing && window.view.crop.is_some());
        window.act(&ctx, "box");
        window.attend_box(0.0, None);
        assert!(window.task().is_none() && window.view.boxing);
        window.act(&ctx, "box");
        assert!(window.view.crop.is_none());
        // So it is with the other cards, and each button shows its own, whatever stood there.
        for (what, card) in [("finish", Task::Finish), ("report", Task::Report), ("position", Task::Position), ("axes", Task::Axes)] {
            window.act(&ctx, "box");
            window.show(Some(Task::Bring));
            window.act(&ctx, what);
            window.attend_box(0.0, None);
            assert!(window.task().is_some_and(|t| t.face() == card.face()) && !window.view.boxing && window.view.crop.is_some(), "{what}");
            window.show(Some(Task::Bring));
            window.ask(Some(Question::Losing));
            window.panels.as_mut().unwrap().set_open(Which::Process, false);
            window.act(&ctx, "box");
            window.attend_box(0.0, None);
            assert!(window.task().is_none() && window.view.boxing && !window.to_mesh(), "{what}");
            window.act(&ctx, "box");
            assert!(window.view.crop.is_none());
        }
        window.act(&ctx, "position");
        // Getting the mesh ready for printing has its own card as well.
        window.tabs.open(Workspace::Processing, "dfm");
        assert!(window.task().is_none());
    }

    /// Without its edits the mesh is only made anew once somebody said so.
    #[test]
    fn a_mesh_that_cannot_be_read_is_made_anew_after_a_question() {
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Default::default())), ctx.clone(), None);
        window.first.open = false;
        window.status.scan.edit = None;
        window.act(&ctx, "make mesh");
        assert!(window.question.is_none());
        window.status.scan.unread = Some("It could not be read".into());
        window.show(Some(Task::Finish));
        window.act(&ctx, "make mesh");
        assert!(window.question == Some(Question::Losing) && window.task().is_none());
        // Pressed twice it still asks.
        window.act(&ctx, "make mesh");
        assert!(window.question == Some(Question::Losing));
        window.make_mesh(0.0, true);
        assert!(window.question.is_none());
    }

    /// Each button of the toolbar with each card open, by hand and by the search. A new button has to
    /// be put into one of these lists: its card, the panel of its tab, or nothing that one must see.
    #[test]
    fn what_a_button_is_for_is_in_sight_whatever_was_open() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default())), ctx.clone(), None);
        drop(ctx.run_ui(egui::RawInput::default(), |ui| window.whole(ui)));
        window.first.open = false;
        window.view = View::of_a_box();
        let card = |id: &str| match id {
            "finish" => Some(Task::Finish),
            "report" => Some(Task::Report),
            "open" => Some(Task::Open),
            "position" => Some(Task::Position),
            "axes" => Some(Task::Axes),
            "ticks" => Some(Task::Markers),
            "calibrate" => Some(Task::Calibrate),
            "add" => Some(Task::Add),
            _ => None,
        };
        let panel = |id: &str| edits_mesh(id) || id.starts_with("fit ") || id.starts_with("across ") || ["stray", "noise", "box", "below", "make mesh", "dfm make", "dfm check", "dfm flat", "dfm 3mf", "dfm stl", "measure", "find shapes", "compare model"].contains(&id);
        // They work on the scan or the view at once, or ask for a file.
        let alone = |id: &str| ["colour ", "inside ", "view ", "panel "].iter().any(|b| id.starts_with(b))
            || ["start", "scan", "back", "gaps", "missing", "new", "print tags", "print board", "refine", "place", "settle", "join all", "undo places", "centre", "square", "cut", "uncut", "table", "save as", "save cut", "solidcraft", "pack", "mesh undo", "mesh redo", "dfm walls", "compare colours", "compare report", "compare close", "save table", "save table pdf", "grid", "parallel", "navigator", "background", "reset panels", "position reset"].contains(&id);
        let status = |place: Workspace, tab: &str| {
            let mut s = json!({ "phase": "off", "workspace": PLACES[place as usize].id });
            s["scan"] = json!({ "frames": 9, "model": { "version": 1, "corners": 7, "triangles": 9 }, "adding": null, "make": {}, "edit": { "version": 1, "chosen": 3 }, "inspect": features::tests::told(),
                "mesh": { "settings": {}, "detail_mm": 1, "triangles": 9, "current": true, "shown": tab != "points" }, "saved": { "name": "one", "bytes": 9 } });
            Status::read(&s)
        };
        let covers = [None, Some(Task::Calibrate), Some(Task::Add), Some(Task::Open), Some(Task::Markers), Some(Task::Bring), Some(Task::Finish), Some(Task::Report), Some(Task::Position), Some(Task::Axes)];
        let painter = ctx.layer_painter(egui::LayerId::background());
        let (mut wrong, mut tried) = (Vec::new(), std::collections::BTreeSet::new());
        for (k, place) in PLACES.iter().enumerate() {
            let there = [Workspace::Scanning, Workspace::Processing, Workspace::Inspection][k];
            for (tab, _) in place.tabs {
                window.status = status(there, tab);
                let ids: Vec<String> = window.groups(&painter, tab, "Undo Cut").iter().flat_map(|g| &g.buttons).map(|b| b.id.to_string()).collect();
                for id in ids.iter().map(String::as_str) {
                    if card(id).is_none() && !panel(id) {
                        if !alone(id) {
                            wrong.push(format!("{id} is in no list"));
                        }
                        continue;
                    }
                    // It asks for a file at once.
                    if id == "compare model" {
                        continue;
                    }
                    for (cover, found) in covers.iter().flat_map(|c| [(*c, false), (*c, true)]) {
                        window.status = status(there, tab);
                        (window.measure, window.features.kind) = (Measure::default(), 0);
                        window.view.crop = None;
                        window.view.pick_up(None);
                        window.show(None);
                        window.leave_editing();
                        window.tabs.open(there, tab);
                        window.show(cover);
                        let own = window.own();
                        window.panels.as_mut().unwrap().set_open(own, false);
                        // Grey, as those that need something chosen with a tool that is in hand.
                        if !window.command(id).0 {
                            continue;
                        }
                        tried.insert(id.to_string());
                        if found {
                            let Some(entry) = window.entries(&ctx).into_iter().find(|e| e.id == id) else {
                                wrong.push(format!("{id} is not found"));
                                continue;
                            };
                            window.press_found(&ctx, entry, 0.0);
                        } else {
                            window.act(&ctx, id);
                        }
                        let own = window.panels.as_ref().unwrap().is_open(window.own());
                        let good = match card(id) {
                            // Pressed when it is there already, it goes.
                            // The search may have opened its tab first, which puts it away.
                            Some(c) if cover == Some(c) && found => true,
                            Some(c) if cover == Some(c) && id != "ticks" => window.task() != Some(c),
                            Some(c) => window.task() == Some(c),
                            None => window.task().is_none() && own,
                        };
                        if !good {
                            wrong.push(format!("{} {tab}: {id} over {:?}, found {found}: {:?}, panel {own}", place.id, cover.map(|c| c.face()[0]), window.task().map(|c| c.face()[0])));
                        }
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        for id in ["finish", "report", "position", "axes", "calibrate", "add", "stray", "box", "make mesh", "with lasso", "find", "smooth", "dfm make", "dfm flat", "dfm 3mf", "measure", "across x", "fit plane", "find shapes"] {
            assert!(tried.contains(id), "{id} was never pressed");
        }
    }

    #[test]
    fn what_is_beside_a_card_leaves_it_there() {
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default())), ctx.clone(), None);
        window.first.open = false;
        for card in [Task::Bring, Task::Finish] {
            window.show(Some(card));
            for press in ["view home", "grid", "assistant", "show mesh", "colour plain"] {
                window.act(&ctx, press);
                assert!(window.shows(card), "{press}");
            }
            window.open_tab(&ctx, "mesh");
            assert!(window.task().is_none());
        }
    }

    /// The mesh has one tab: first how it is made, then the tools that work on it.
    #[test]
    fn a_tool_for_the_mesh_and_making_it_take_turns() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default())), ctx.clone(), None);
        window.first.open = false;
        window.status = Status::read(&window.host.next(0).state);
        window.open_tab(&ctx, "mesh");
        assert!(!window.editing && window.own_face()[0] == "Mesh");
        window.act(&ctx, "with lasso");
        assert!(window.editing && window.view.tool == Some(Tool::Lasso) && window.own_face()[0] == "Draw Around");
        // Another card ends it, and no tool stays in hand under that.
        window.act(&ctx, "finish");
        assert!(!window.editing && window.view.tool.is_none() && window.shows(Task::Finish));
        window.act(&ctx, "with brush");
        assert!(window.editing && window.task().is_none());
        // So does its tab.
        window.open_tab(&ctx, "mesh");
        assert!(!window.editing && window.view.tool.is_none());
        window.act(&ctx, "with brush");
        // One press makes it, with edits and with a tool in hand.
        window.status.scan.edits = 4;
        window.act(&ctx, "make mesh");
        assert!(!window.editing && window.question.is_none() && window.view.tool.is_none());
        window.status.scan.unread = Some("It could not be read".into());
        window.act(&ctx, "make mesh");
        assert!(window.question == Some(Question::Losing));
        // A tool puts the question away.
        window.act(&ctx, "with piece");
        assert!(window.question.is_none() && window.editing);
        window.open_tab(&ctx, "points");
        assert!(!window.editing && window.view.tool.is_none());
    }

    #[test]
    fn a_press_on_the_open_tab_goes_back_to_making_the_mesh() {
        look::install();
        let ctx = egui::Context::default();
        let host = Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default()));
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        window.first.open = false;
        let _news = by_hand(host.clone(), &mut window);
        window.status = Status::read(&host.next(0).state);
        window.act(&ctx, "with lasso");
        let mut time = 0.0;
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            time += 0.1;
            window.status = Status::read(&host.next(0).state);
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), time: Some(time), events, ..Default::default() };
            let mut seen = Vec::new();
            ctx.run_ui(raw, |ui| window.whole(ui)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen
        };
        let seen = (0..4).map(|_| frame(&mut window, Vec::new())).last().unwrap();
        assert!(window.editing);
        // The highest of them: the others are under the toolbar and in the project.
        let at = seen.iter().filter(|w| w.0 == "Mesh").map(|w| w.1).min_by(|a, b| a.y.total_cmp(&b.y)).unwrap() + vec2(4.0, 4.0);
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![press(true)], vec![press(false)], Vec::new()] {
            frame(&mut window, events);
        }
        assert!(!window.editing && window.view.tool.is_none() && window.own_face()[0] == "Mesh");
    }

    #[test]
    fn a_flat_cut_is_where_it_was_left() {
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default())), ctx.clone(), None);
        window.first.open = false;
        window.view = View::of_a_box();
        window.act(&ctx, "dfm flat");
        window.view.slice.as_mut().unwrap().at = 7.5;
        window.act(&ctx, "finish");
        assert!(window.view.slice.is_none() && window.question.is_none());
        window.act(&ctx, "dfm flat");
        assert!(window.view.slice.is_some_and(|s| s.at == 7.5) && window.question == Some(Question::Flat));
        // Given up by its own button, it begins anew.
        window.act(&ctx, "dfm flat");
        assert!(window.view.slice.is_none());
        window.act(&ctx, "dfm flat");
        assert!(window.view.slice.is_some_and(|s| s.at != 7.5));
    }

    /// The names of these presses once ran into those of the sheets with tags.
    #[test]
    fn saving_for_a_printer_asks_first_when_it_is_not_checked() {
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default())), ctx.clone(), None);
        window.first.open = false;
        for (press, kind) in [("dfm 3mf", "3mf"), ("dfm stl", "stl")] {
            window.act(&ctx, press);
            assert!(window.question == Some(Question::Unfit(kind)) && !window.saving, "{press}");
        }
    }

    /// A new button of the toolbar says what it does, and the search has it.
    #[test]
    fn every_button_has_a_hint_and_is_found() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default())), ctx.clone(), None);
        drop(ctx.run_ui(egui::RawInput::default(), |ui| window.whole(ui)));
        let all = window.entries(&ctx);
        let painter = ctx.layer_painter(egui::LayerId::background());
        let mut missing = Vec::new();
        for (tab, _) in PLACES.iter().flat_map(|p| p.tabs) {
            for b in window.groups(&painter, tab, "Undo Cut").iter().flat_map(|g| &g.buttons) {
                if window.command(b.id).1.is_empty() {
                    missing.push(format!("{} has no hint", b.id));
                }
                // These open a menu, and what is in it is found.
                if !["save as", "background", "print tags", "pack"].contains(&b.id) && !all.iter().any(|e| e.id == b.id) {
                    missing.push(format!("{} is not found", b.id));
                }
            }
        }
        // Those that stand only in a card have a place of their own there.
        for id in features::DATUMS.iter().map(|d| d.0).chain(split::BUTTONS.iter().map(|b| b.0)) {
            if window.command(id).1.is_empty() || !all.iter().any(|e| e.id == id && e.home.is_some()) {
                missing.push(format!("{id} has no hint or is not found"));
            }
        }
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn what_marks_points_shows_where_they_are_deleted() {
        let ctx = egui::Context::default();
        let host = Arc::new(Fake(Mutex::new((1, "processing".into(), false)), Mutex::default()));
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        // What is sent goes through another thread.
        let sent = |hide: bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let all = std::mem::take(&mut *host.1.lock().unwrap());
                if all.iter().any(|a| a.0 == "/stray" && (a.1["hide"] == true) == hide) {
                    return true;
                }
                if std::time::Instant::now() > until {
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        window.status = Status::read(&json!({ "phase": "off", "workspace": "processing", "scan": { "frames": 9, "model": { "version": 1, "corners": 9 } } }));
        window.tabs.open(Workspace::Processing, "points");
        for what in ["stray", "noise"] {
            window.show(Some(Task::Finish));
            window.ask(Some(Question::Losing));
            // The card of a box would stand where Delete does.
            window.view.crop = Crop::begin(&*window.host, false, None).ok();
            window.panels.as_mut().unwrap().set_open(Which::Process, false);
            window.act(&ctx, what);
            assert!(window.task().is_none() && !window.to_mesh() && window.panels.as_ref().unwrap().is_open(Which::Process), "{what}");
            assert!(sent(false), "{what}");
            // As soon as they are marked the box waits.
            window.status.scan.stray = edit::Stray::read(&json!({ "pieces": 2, "points": 5, "mm": 3.0, "what": what }));
            assert!(window.status.scan.stray.is_some());
            window.attend_box(0.0, None);
            assert!(!window.view.boxing && !window.boxing() && window.view.crop.is_some(), "{what}");
            // Its button puts the marks away, and it is back.
            window.act(&ctx, "box");
            assert!(sent(true) && window.view.crop.is_some(), "{what}");
            window.status.scan.stray = None;
            window.attend_box(0.0, None);
            assert!(window.view.boxing, "{what}");
        }
    }

    /// A window with a tool for the mesh in hand, and what shows in it. So much of the mesh is chosen.
    fn while_editing(host: &Arc<Fake>, ctx: &egui::Context) -> (Window, impl FnMut(&mut Window, Vec<egui::Event>, u64) -> Vec<(String, Pos2)>) {
        look::install();
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        window.first.open = false;
        let news = by_hand(host.clone(), &mut window);
        let (ctx, mut time) = (ctx.clone(), 0.0);
        window.status = Status::read(&host.next(0).state);
        window.act(&ctx, "loose");
        (window, move |window: &mut Window, events: Vec<egui::Event>, chosen: u64| {
            time += 0.1;
            // Its state is set here, and nothing else may come in between.
            let _kept = &news;
            let mut state = host_state(window.status.workspace);
            state["scan"]["edit"] = json!({ "version": 1, "chosen": chosen, "chosen_mm2": 868 });
            window.status = Status::read(&state);
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), time: Some(time), events, ..Default::default() };
            let mut seen = Vec::new();
            ctx.run_ui(raw, |ui| window.whole(ui)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen
        })
    }

    fn host_state(workspace: Workspace) -> Value {
        Fake(Mutex::new((1, PLACES[workspace as usize].id.into(), true)), Mutex::default()).next(0).state
    }

    #[test]
    fn each_tool_for_editing_has_a_card_of_its_own() {
        let host = Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default()));
        let ctx = egui::Context::default();
        let (mut window, mut frame) = while_editing(&host, &ctx);
        assert_eq!((window.editing, window.tools.card, window.view.tool), (true, "loose", None));
        let applies = ["repair_all", "smooth", "fewer", "more", "flatten", "spikes", "even", "sharpen", "thicken", "hollow", "scale", "turn_over"];
        let controls: [(&str, &[&str]); 14] = [
            ("Small is under", &["loose"]),
            ("Radius", &["with brush"]),
            ("Right through", &["with brush", "with lasso"]),
            ("Up to", &["with area"]),
            ("Width", &["bridge"]),
            ("Holes up to", &["repair_all"]),
            ("Ripples up to", &["smooth"]),
            ("Keep edges sharp", &["smooth"]),
            ("Keep", &["fewer"]),
            ("Wall", &["thicken", "hollow"]),
            ("Push by", &["push"]),
            ("Scale to", &["scale"]),
            ("Paint it on", &["smooth", "flatten", "push"]),
            ("Apply", &applies),
        ];
        for c in &CARDS {
            for chosen in [0, 11_000] {
                window.act(&ctx, c.id);
                let seen = (0..4).map(|_| frame(&mut window, Vec::new(), chosen)).last().unwrap();
                let there = |text: &str| seen.iter().any(|w| w.0 == text);
                assert!(there(c.name), "{}", c.name);
                // The list of Pieces has a line of its own.
                let edit = window.status.scan.edit.clone().unwrap();
                assert!(c.id == "pieces" || cards::says(&window.tools, &edit).contains("mesh"), "{} says that it works on the mesh", c.name);
                for (text, of) in controls {
                    assert_eq!(there(text), of.contains(&c.id), "{text} in {} with {chosen}: {seen:?}", c.name);
                }
                // What is chosen shows only when something is, and only where one chooses.
                for text in ["The Others", "Whole Piece", "11 thousand triangles, 868 mm²"] {
                    assert_eq!(there(text), chosen > 0 && c.on == cards::On::Chooses, "{text} in {} with {chosen}", c.name);
                }
            }
        }
        assert!(host.1.lock().unwrap().iter().all(|sent| !sent.0.starts_with("/edit/") || sent.0 == "/edit/problems"), "the toolbar changes nothing by itself");
    }

    #[test]
    fn what_one_needs_most_has_a_button_in_a_narrow_window_too() {
        let host = Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default()));
        let ctx = egui::Context::default();
        let (mut window, mut frame) = while_editing(&host, &ctx);
        frame(&mut window, Vec::new(), 0);
        window.act(&ctx, "turn_over");
        let painter = ctx.layer_painter(egui::LayerId::background());
        let shown = |room: f32| {
            let mut groups = window.groups(&painter, "mesh", "");
            make_room(&mut groups, room);
            let widths: Vec<Vec<f32>> = groups.iter().map(|g| g.buttons.iter().map(|b| b.size.min_width).collect()).collect();
            let used: f32 = widths.iter().map(|w| ribbon::panel_width(w) + ribbon::PANEL_GAP).sum();
            assert!(used <= room, "{used} in {room}");
            let lit = groups.iter().any(|g| g.running == Some("turn_over"));
            (groups.iter().flat_map(|g| &g.buttons).map(|b| b.id.to_string()).collect::<Vec<_>>(), lit)
        };
        // What the toolbar has in a window 1100 and 1280 points wide.
        for room in [960.0, 1140.0] {
            let (ids, lit) = shown(room);
            for id in ["make mesh", "loose", "with brush", "with lasso", "with area", "with piece", "mesh delete", "repair_all", "mesh undo", "mesh redo", "save as"] {
                assert!(ids.iter().any(|i| i == id), "{id} in {ids:?}");
            }
            assert!(lit && !ids.iter().any(|i| i == "turn_over"));
        }
        let (all, lit) = shown(4000.0);
        assert!(CARDS.iter().all(|c| all.iter().any(|i| i == c.id)) && !lit);
    }

    #[test]
    fn a_tool_keeps_its_numbers_and_its_button_works() {
        let host = Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default()));
        let ctx = egui::Context::default();
        let (mut window, mut frame) = while_editing(&host, &ctx);
        // Smooth can be painted on, which the others know nothing of.
        window.act(&ctx, "smooth");
        assert!(window.view.tool.is_none());
        *window.tools.brushes().unwrap() = true;
        window.tools.rework.push = 1.5;
        for (what, tool, does) in [("push", None, 0), ("with lasso", Some(Tool::Lasso), 0), ("bridge", Some(Tool::Bridge), 0), ("smooth", Some(Tool::Brush), 1), ("with brush", Some(Tool::Brush), 0)] {
            window.act(&ctx, what);
            assert_eq!((window.view.tool, window.tools.does()), (tool, does), "{what}");
        }
        assert!(window.tools.rework.push == 1.5 && window.tools.through_outline && !window.tools.through);
        // How the mesh is made, and a tool again: nothing that was set is lost.
        window.open_tab(&ctx, "mesh");
        assert!(!window.editing && window.view.tool.is_none() && window.own_face()[0] == "Mesh");
        window.act(&ctx, "smooth");
        assert!(window.view.tool == Some(Tool::Brush) && window.tools.rework.push == 1.5 && window.own_face()[0] == "Smooth");
        for (what, button, sent) in [("thicken", "Apply", ("/edit/thicken", json!({ "mm": 2.0 }))), ("push", "Push In", ("/edit/push", json!({ "mm": -1.5 }))), ("with area", "Delete", ("/edit/delete", json!({}))), ("loose", "Remove Loose Bits", ("/edit/remove_loose", json!({ "mm": 5.0 })))] {
            window.act(&ctx, what);
            host.1.lock().unwrap().clear();
            let seen = (0..4).map(|_| frame(&mut window, Vec::new(), 9)).last().unwrap();
            // The lowest of them: others are in the toolbar and in the title.
            let at = seen.iter().filter(|w| w.0 == button).map(|w| w.1).max_by(|a, b| a.y.total_cmp(&b.y)).unwrap_or_else(|| panic!("no {button} in {seen:?}"));
            let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![egui::Event::PointerMoved(at)], vec![press(true)], vec![press(false)]] {
                frame(&mut window, events, 9);
            }
            let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
            // The window also asks for lists of its own.
            let edits = || host.1.lock().unwrap().iter().filter(|s| s.0.starts_with("/edit/")).cloned().collect::<Vec<_>>();
            while edits().is_empty() && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(edits(), [(sent.0.to_string(), sent.1)], "{what}");
        }
    }

    #[test]
    fn the_search_knows_every_tool_by_its_one_name() {
        let host = Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default()));
        let ctx = egui::Context::default();
        let (mut window, mut frame) = while_editing(&host, &ctx);
        frame(&mut window, Vec::new(), 0);
        let all = window.entries(&ctx);
        for c in &CARDS {
            let found: Vec<_> = all.iter().filter(|e| e.id == c.id || e.label == c.name).collect();
            assert!(found.len() == 1 && found[0].label == c.name && found[0].can, "{}", c.name);
        }
        assert!(!all.iter().any(|e| ["Brush", "Outline"].contains(&e.label.as_str())));
    }

    #[test]
    fn what_is_found_is_pressed_in_its_tab() {
        look::install();
        let host = Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::new(Vec::new())));
        let ctx = egui::Context::default();
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        window.first.open = false;
        let tell = by_hand(host, &mut window);
        let mut time = 0.0;
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            tell();
            time += 0.1;
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), time: Some(time), events, ..Default::default() };
            let mut seen = Vec::new();
            ctx.run_ui(raw, |ui| window.whole(ui)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen
        };
        let key = |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        // A click within one frame, as when drawing is slow, opens it and does not close it again.
        (0..4).for_each(|_| drop(frame(&mut window, Vec::new())));
        let at = window.search.slot.unwrap().center();
        frame(&mut window, vec![egui::Event::PointerMoved(at)]);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut window, vec![button(true), button(false)]);
        frame(&mut window, Vec::new());
        assert!(window.search.open);
        frame(&mut window, vec![key(egui::Key::Escape, egui::Modifiers::NONE)]);
        assert!(!window.search.open);
        let mut find = |window: &mut Window, text: &str| {
            (0..4).for_each(|_| drop(frame(window, Vec::new())));
            frame(window, vec![key(egui::Key::K, egui::Modifiers::COMMAND)]);
            assert!(window.search.open);
            (0..3).for_each(|_| drop(frame(window, Vec::new())));
            let typed = frame(window, vec![egui::Event::Text(text.into())]);
            frame(window, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
            assert!(!window.search.open);
            (0..6).for_each(|_| drop(frame(window, Vec::new())));
            typed
        };
        // In another workspace, and behind a card that has to open first.
        let seen = find(&mut window, "draw around");
        assert!(seen.iter().any(|w| w.0 == "Draw Around"), "{seen:?}");
        assert_eq!((window.status.workspace, window.tabs.now(Workspace::Processing), window.editing, window.view.tool), (Workspace::Processing, "mesh", true, Some(Tool::Lasso)));
        // Also what a narrow window has no room for, with what stands under it.
        let all = window.entries(&ctx);
        assert!(all.iter().any(|e| e.id == "inside x" && e.path.ends_with("View, Look Inside")));
        // One whose name was typed comes before one that only has the words.
        find(&mut window, "what is new");
        assert!(window.versions.take().is_some());
        // A tool for the mesh brings its card.
        window.tabs.open(Workspace::Processing, "points");
        find(&mut window, "pieces");
        assert!(window.editing && window.tools.card == "pieces");
        // In a tab of the same one; the mesh that was shown makes way for the points.
        find(&mut window, "cut");
        assert_eq!((window.tabs.now(Workspace::Processing), window.editing, window.view.tool), ("points", false, Some(Tool::Cut)));
        let grid = window.prefs.grid();
        find(&mut window, "grid");
        assert!(window.prefs.grid() != grid && window.status.workspace == Workspace::Processing);
        find(&mut window, "navigation");
        assert!(window.prefs.open());
        window.prefs.toggle(&window.status.clone());
        // One without a button asks first. What is typed goes into its field, and presses nothing.
        find(&mut window, "detail");
        assert!(window.search.asks());
        frame(&mut window, vec![egui::Event::Text("c".into())]);
        assert!(window.search.asks());
    }

    #[test]
    fn what_windows_opens_now_is_said_once() {
        look::install();
        let host = Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default()));
        let ctx = egui::Context::default();
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        let mut time = 0.0;
        let mut said = |window: &mut Window, first: bool, seconds: f64| {
            time += seconds;
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), time: Some(time), ..Default::default() };
            let mut seen = Vec::new();
            let space = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
            let out = ctx.run_ui(raw, |ui| if first { window.first_page(ui, space, time) } else { window.messages(ui, space, time) });
            out.shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen.iter().any(|w| w.0.contains("Windows now opens .escan files"))
        };
        for first in [true, false] {
            assert!(!said(&mut window, first, 1.0));
            host.0.lock().unwrap().1 = "new kind".into();
            // What was just pressed is told before it, and does not take its time.
            window.notice = Some(("Saved".into(), 1.0e6, false));
            assert_eq!(said(&mut window, false, 40.0), false);
            window.notice = None;
            assert!(said(&mut window, first, 40.0) && said(&mut window, first, 20.0));
            assert!(!said(&mut window, first, 20.0) && !said(&mut window, first, 1.0));
        }
    }

    #[test]
    fn a_scan_the_disk_does_not_take_is_left_after_a_question() {
        look::install();
        let host = Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default()));
        let ctx = egui::Context::default();
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        let mut time = 0.0;
        // Shows the question, and presses this on it.
        let mut press = |window: &mut Window, text: &str| {
            let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
                time += 0.1;
                let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), time: Some(time), events, ..Default::default() };
                let mut seen = Vec::new();
                ctx.run_ui(raw, |ui| window.leaving(&ui.ctx().clone(), time)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
                seen
            };
            let seen = (0..4).map(|_| frame(window, Vec::new())).last().unwrap();
            assert!(seen.iter().any(|w| w.0.contains("Leave this scan?")) && seen.iter().any(|w| w.0.contains("It will be lost")), "{seen:?}");
            let at = seen.iter().find(|w| w.0 == text).unwrap_or_else(|| panic!("no {text} in {seen:?}")).1;
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
                frame(window, events);
            }
        };
        window.status.scan.unwritten = Some("The disk is full".into());
        // That is seen at once, also right after something went well, until it is closed.
        let shows = |window: &mut Window, text: &str| {
            let (mut seen, space) = (Vec::new(), Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0)));
            let raw = egui::RawInput { screen_rect: Some(space), time: Some(0.0), ..Default::default() };
            ctx.run_ui(raw, |ui| window.messages(ui, space, 0.0)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen.iter().any(|w| w.0.contains(text))
        };
        (window.notice, window.status.message) = (Some(("Opened a scan".into(), 9.0, false)), Some("The mesh is ready".into()));
        assert!(shows(&mut window, "The disk is full"));
        window.notice = Some(("This is not possible now".into(), 9.0, true));
        assert!(shows(&mut window, "This is not possible now"));
        window.notice = None;
        window.closed.clone_from(&window.status.scan.unwritten);
        assert!(!shows(&mut window, "The disk is full"));
        (window.closed, window.status.message) = (None, None);
        for (answer, left) in [("Cancel", false), ("Leave It", true)] {
            window.act(&ctx, "new");
            assert!(window.asking == Some(Leave::Scan) && host.0.lock().unwrap().1 == "scanning");
            press(&mut window, answer);
            assert!(window.asking.is_none() && (host.0.lock().unwrap().1 == "leave") == left, "{answer}");
        }
        // What was asked for before another question is not done after a later one.
        window.status.scan.unwritten = Some("The disk is full".into());
        window.send(0.0, "/open", "old");
        window.act(&ctx, "new");
        assert!(window.asking == Some(Leave::Scan) && window.after.is_none());
        window.asking = None;
        // Another scan is opened after the same question, with the same press.
        for (answer, opened) in [("Cancel", false), ("Leave It", true)] {
            (window.status.scan.unwritten, host.0.lock().unwrap().1) = (Some("The disk is full".into()), "scanning".into());
            window.send(0.0, "/open", "other");
            assert!(window.asking == Some(Leave::Scan) && host.0.lock().unwrap().1 == "scanning");
            press(&mut window, answer);
            assert!(window.asking.is_none() && window.after.is_none() && (host.0.lock().unwrap().1 == "opened other") == opened, "{answer}");
        }
        // When the disk has taken all of it meanwhile there is nothing to ask.
        window.status.scan.mesh_unsaved = true;
        window.send(0.0, "/open", "third");
        window.status.scan.mesh_unsaved = false;
        _ = ctx.run_ui(egui::RawInput::default(), |ui| window.leaving(&ui.ctx().clone(), 50.0));
        assert!(window.asking.is_none() && host.0.lock().unwrap().1 == "opened third");
    }

    #[test]
    fn what_could_not_be_saved_has_a_button_to_try_again() {
        look::install();
        let host = Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default()));
        let ctx = egui::Context::default();
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        let (mut time, space) = (0.0, Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0)));
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            time += 0.1;
            let raw = egui::RawInput { screen_rect: Some(space), time: Some(time), events, ..Default::default() };
            let mut seen = Vec::new();
            ctx.run_ui(raw, |ui| window.messages(ui, space, time)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen
        };
        let why = "There is not enough room on the disk. The copy takes 3 GB, and 1 GB are free";
        (window.notice, window.missed) = (Some((why.into(), 60.0, true)), Some((why.into(), Wish::Send("/scan".into(), "leave".into(), Vec::new()))));
        let seen = (0..3).map(|_| frame(&mut window, Vec::new())).last().unwrap();
        assert!(seen.iter().any(|w| w.0.starts_with("Free Up Space")), "{seen:?}");
        let at = seen.iter().find(|w| w.0 == "Try Again").unwrap_or_else(|| panic!("{seen:?}")).1;
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
            frame(&mut window, events);
        }
        assert!(window.missed.is_none() && window.notice.is_none() && host.0.lock().unwrap().1 == "leave");
    }

    #[test]
    fn only_a_command_is_begun_again_as_one() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default())), ctx.clone(), None);
        window.works(None);
        assert!(window.saving && window.doing.is_none());
        window.pressed = Some("to exstar".into());
        window.works(None);
        assert_eq!(window.doing, Some(Wish::Act("to exstar".into())));
    }

    #[test]
    fn a_dropped_project_is_opened_after_a_question() {
        #[derive(Debug)]
        struct Dropped(PathBuf);
        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &Path { &self.0 }
            fn bytes(&self) -> Result<Vec<u8>, String> { Err(String::new()) }
        }
        look::install();
        let host = Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default()));
        let ctx = egui::Context::default();
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        let mut time = 0.0;
        let mut frame = |window: &mut Window, events: Vec<egui::Event>, dropped: Option<&str>| {
            std::thread::sleep(std::time::Duration::from_millis(15));
            time += 0.1;
            let dropped_files = dropped.map(|f| Arc::new(Dropped(f.into())) as egui::DroppedFileHandle).into_iter().collect();
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), time: Some(time), events, dropped_files, ..Default::default() };
            let mut seen = Vec::new();
            ctx.run_ui(raw, |ui| window.whole(ui)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen
        };
        (0..6).for_each(|_| drop(frame(&mut window, Vec::new(), None)));
        // Something else is none of this.
        frame(&mut window, Vec::new(), Some("C:/a/letter.txt"));
        assert!(!window.saving && !window.packs.asks());
        let file = format!("C:/a/Bike.{}", packs::ENDING);
        frame(&mut window, Vec::new(), Some(&file));
        // What is asked and what came out is found beside the window, which takes its time on a busy computer.
        for _ in 0..1000 {
            if window.packs.asks() {
                break;
            }
            frame(&mut window, Vec::new(), None);
        }
        let seen = (0..8).map(|_| frame(&mut window, Vec::new(), None)).last().unwrap();
        assert!(window.packs.asks() && !window.saving, "{seen:?}");
        assert!(seen.iter().any(|w| w.0.contains("is here already")), "{seen:?}");
        let at = seen.iter().find(|w| w.0 == "Open as a Second One").unwrap_or_else(|| panic!("{seen:?}")).1;
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
            frame(&mut window, events, None);
        }
        for _ in 0..1000 {
            if window.notice.as_ref().is_some_and(|n| n.0.starts_with("Opened")) {
                break;
            }
            frame(&mut window, Vec::new(), None);
        }
        assert!(!window.packs.asks());
        assert_eq!(serde_json::from_str::<Value>(&host.0.lock().unwrap().1).unwrap(), json!({ "path": file, "again": true }));
        assert!(window.notice.as_ref().is_some_and(|n| n.0.starts_with("Opened") && !n.2), "{:?}", window.notice);
    }

    /// All of it is in the File menu, in few lines, and found by the same words as ever.
    #[test]
    fn the_file_menu_is_short_and_has_everything() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default())), ctx.clone(), None);
        drop(ctx.run_ui(egui::RawInput::default(), |ui| window.whole(ui)));
        let model = |triangles: u32| json!({ "version": 1, "corners": 9, "triangles": triangles });
        let scans = [json!({ "saves": ["ply", "stl"] }), json!({ "frames": 9, "model": model(0), "saves": ["ply", "stl"] }), json!({ "frames": 9, "model": model(3), "saves": ["ply", "stl"] })];
        let named = [
            ("first", "Start page"), ("new", "New Scan"), ("open", "Open Scan"), ("open file", "Open a Project File"), ("from exstar", "Open an EXStar Project"), ("show exstar", "Show EXStar's Model"),
            ("stl", "Save as STL, for 3D printing"), ("3mf", "Save as 3MF, for 3D printing"), ("obj", "Save as OBJ, with colours"), ("photos", "Save as OBJ with photos"), ("glb", "Save as GLB with photos"), ("ply", "Save as PLY, with colours"),
            ("points", "Save points as PLY, with colours"), ("asc", "Save points as ASC, plain text"), ("to exstar", "Save a project for EXStar"), ("solidcraft", "Open in SolidCraft"), ("pack agent", "Pack"), ("pack cad", "Pack"),
            ("save file", "Save project as"), ("preferences", "Preferences"), ("news", "What is new"), ("about", "About"),
        ];
        for (k, scan) in scans.into_iter().enumerate() {
            window.status = Status::read(&json!({ "phase": "off", "workspace": "processing", "scan": scan }));
            let menu = window.file_menu();
            assert!(menu.iter().filter(|i| !i.is_sep()).count() <= 11);
            let all = window.entries(&ctx);
            let mut seen = Vec::new();
            for top in &menu {
                let lines = if top.children.is_empty() { std::slice::from_ref(top) } else { &top.children[..] };
                if !top.children.is_empty() {
                    assert_eq!(top.enabled, lines.iter().any(|l| l.enabled), "{k} {}", top.label);
                    assert!(top.enabled == top.tip.is_none(), "{k} {} says why", top.label);
                }
                for line in lines.iter().filter(|l| !l.is_sep()) {
                    let (can, why) = window.command(&line.id);
                    assert!(line.enabled == can && (can || line.tip.as_deref() == Some(why)), "{k} {}", line.id);
                    let found = all.iter().find(|e| e.id == line.id).unwrap_or_else(|| panic!("{k} {} is not found", line.id));
                    let name = named.iter().find(|n| n.0 == line.id).unwrap().1;
                    assert!(found.label.to_lowercase().contains(&name.to_lowercase()), "{k} {}: {}", line.id, found.label);
                    if let Some(way) = found.path.strip_prefix("File › ").filter(|_| !top.children.is_empty()) {
                        assert!(way.starts_with(&format!("{} › ", top.label)), "{way}");
                    }
                    seen.push(line.id.as_str());
                }
            }
            seen.sort();
            let mut wanted = named.map(|n| n.0);
            wanted.sort();
            assert_eq!(seen, wanted);
            let keys: Vec<_> = menu.iter().flat_map(|i| std::iter::once(i).chain(&i.children)).filter(|i| !i.shortcut.is_empty()).map(|i| (i.id.as_str(), i.shortcut.as_str())).collect();
            assert_eq!(keys, [("open", "Ctrl+O"), ("save file", "Ctrl+Shift+S"), (if k == 2 { "ply" } else { "points" }, "Ctrl+S"), ("preferences", "Ctrl+,")]);
            assert_eq!(window.saved_now(), if k == 2 { "the mesh as PLY" } else { "the points as PLY" });
            // Without a mesh that menu is off as a whole.
            assert_eq!(menu.iter().find(|i| i.label == "Save mesh as").unwrap().enabled, k == 2);
        }
    }

    #[test]
    fn a_menu_in_the_file_menu_is_used() {
        look::install();
        let ctx = egui::Context::default();
        let host = Arc::new(Fake(Mutex::new((1, "processing".into(), true)), Mutex::default()));
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        window.first.open = false;
        let tell = by_hand(host, &mut window);
        let mut time = 0.0;
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            tell();
            time += 0.1;
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0))), time: Some(time), events, ..Default::default() };
            let mut seen = Vec::new();
            ctx.run_ui(raw, |ui| window.whole(ui)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut go = |window: &mut Window, text: &str, press: bool| {
            let seen = (0..8).map(|_| frame(window, Vec::new())).last().unwrap();
            let at = seen.iter().find(|w| w.0 == text).unwrap_or_else(|| panic!("no {text} in {seen:?}")).1;
            frame(window, vec![egui::Event::PointerMoved(at)]);
            if press {
                frame(window, vec![button(at, true)]);
                frame(window, vec![button(at, false)]);
            }
        };
        go(&mut window, "File", true);
        go(&mut window, "Save mesh as", false);
        go(&mut window, "Open", false);
        go(&mut window, "Saved scan…", true);
        assert!(window.task() == Some(Task::Open));
        // The word Save of the toolbar has the same menus.
        go(&mut window, "Save", true);
        go(&mut window, "Send to", false);
        go(&mut window, "An agent, as a pack", false);
        // A key needs no menu.
        for pressed in [true, false] {
            frame(&mut window, vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() }]);
            frame(&mut window, vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() }]);
        }
        assert!(!Menu::any_open(&ctx) && !window.prefs.open());
        let key = egui::Event::Key { key: egui::Key::Comma, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
        (0..8).for_each(|_| drop(frame(&mut window, Vec::new())));
        frame(&mut window, vec![key]);
        assert!(window.prefs.open());
    }

    /// In a narrow window not all buttons of a group have room: its menu has them all.
    #[test]
    fn the_name_of_a_group_opens_its_menu() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default())), ctx.clone(), None);
        window.first.open = false;
        window.tabs.open(Workspace::Scanning, "view");
        let mut time = 0.0;
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            time += 0.1;
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0))), time: Some(time), events, ..Default::default() };
            let mut seen = Vec::new();
            ctx.run_ui(raw, |ui| window.whole(ui)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut press = |window: &mut Window, text: &str| {
            let at = (0..8).map(|_| frame(window, Vec::new())).last().unwrap().iter().rev().find(|w| w.0 == text).unwrap_or_else(|| panic!("no {text}")).1;
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)]] {
                frame(window, events);
            }
            (0..8).map(|_| frame(window, Vec::new())).last().unwrap()
        };
        window.panels.as_mut().unwrap().set_open(Which::Project, false);
        let listed = |seen: &[(String, Pos2)]| seen.iter().any(|w| w.0 == "Reset Layout");
        assert!(!listed(&press(&mut window, "View")), "it has no room as a button, or this shows nothing");
        assert!(listed(&press(&mut window, "Panels")));
        press(&mut window, "Reset Layout");
        assert!(window.panels.as_ref().unwrap().is_open(Which::Project));
    }

    #[test]
    fn the_assistant_is_as_wide_as_it_was_made() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default())), ctx.clone(), None);
        window.first.open = false;
        let mut time = 0.0;
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            time += 0.1;
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), time: Some(time), events, ..Default::default() };
            let _ = ctx.run_ui(raw, |ui| window.whole(ui));
        };
        let place = |window: &Window| window.panels.as_ref().unwrap().place(Which::Assistant);
        (0..8).for_each(|_| frame(&mut window, Vec::new()));
        window.chat.take(&json!({ "panel": { "open": true, "width": 320 } }));
        (0..8).for_each(|_| frame(&mut window, Vec::new()));
        let edge = place(&window).unwrap().left_center();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut window, vec![egui::Event::PointerMoved(edge)]);
        frame(&mut window, vec![button(edge, true)]);
        for k in 1..=9 {
            frame(&mut window, vec![egui::Event::PointerMoved(edge - vec2(10.0 * k as f32, 0.0))]);
        }
        assert_eq!(window.chat.width, 320.0, "not before it is let go");
        frame(&mut window, vec![button(edge - vec2(90.0, 0.0), false)]);
        (0..8).for_each(|_| frame(&mut window, Vec::new()));
        assert_eq!((place(&window).unwrap().width(), window.chat.width), (410.0, 410.0));
        for open in [false, true] {
            window.act(&ctx, "assistant");
            (0..8).for_each(|_| frame(&mut window, Vec::new()));
            assert_eq!(place(&window).map(|r| r.width()), open.then_some(410.0));
        }
    }

    #[test]
    fn a_panel_is_dragged_over_the_view_closed_and_put_back() {
        look::install();
        let ctx = egui::Context::default();
        let host = Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default()));
        let mut window = Window::new(host.clone(), ctx.clone(), None);
        window.first.open = false;
        let tell = by_hand(host, &mut window);
        let mut time = 0.0;
        let mut frame = |window: &mut Window, events: Vec<egui::Event>| {
            tell();
            time += 0.1;
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), time: Some(time), events, ..Default::default() };
            let mut seen = Vec::new();
            ctx.run_ui(raw, |ui| window.whole(ui)).shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen
        };
        let place = |window: &Window, which| window.panels.as_ref().unwrap().place(which);
        let camera = |window: &Window| window.view.seen();
        (0..8).for_each(|_| drop(frame(&mut window, Vec::new())));
        let (began, wide) = (place(&window, Which::Project).unwrap(), window.view.free.width());
        assert!(began.left() < 20.0 && place(&window, Which::Settings).unwrap().top() >= began.bottom(), "{began}");
        assert!(wide < 900.0, "{wide}");

        let (from, to, seen) = (began.left_top() + vec2(70.0, 14.0), pos2(700.0, 450.0), camera(&window));
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut window, vec![egui::Event::PointerMoved(from)]);
        frame(&mut window, vec![button(from, true)]);
        for k in 1..=10 {
            frame(&mut window, vec![egui::Event::PointerMoved(from + (to - from) * k as f32 / 10.0)]);
        }
        frame(&mut window, vec![button(to, false)]);
        (0..8).for_each(|_| drop(frame(&mut window, Vec::new())));
        let moved = place(&window, Which::Project).unwrap();
        assert!(moved.contains(to) && (moved.width() - began.width()).abs() < 2.0, "{moved}");
        assert_eq!(camera(&window), seen, "the view behind it was not turned");
        assert!(window.prefs.panels.is_some(), "it is kept");

        window.act(&ctx, "reset panels");
        (0..8).for_each(|_| drop(frame(&mut window, Vec::new())));
        assert!(place(&window, Which::Project).unwrap().left() < 20.0);
        window.act(&ctx, "panel project");
        (0..4).for_each(|_| drop(frame(&mut window, Vec::new())));
        assert!(place(&window, Which::Project).is_none() && place(&window, Which::Settings).is_some());

        // The buttons of its header: the menu, fold and close.
        let mut click = |window: &mut Window, at: Pos2| {
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)]] {
                frame(window, events);
            }
            (0..8).map(|_| frame(window, Vec::new())).last().unwrap()
        };
        let on = |window: &Window, which, k: f32| place(window, which).unwrap().right_top() + vec2(-16.0 - 28.0 * k, 16.0);
        let header = |window: &Window, k: f32| on(window, Which::Settings, k);
        let mut choose = |window: &mut Window, which, item: &str| {
            // Where it is now, after what was done to it just before.
            click(window, pos2(700.0, 880.0));
            let at = on(window, which, 2.0);
            let seen = click(window, at);
            let item = seen.iter().find(|w| w.0 == item).unwrap_or_else(|| panic!("no {item} in {seen:?}")).1;
            click(window, item);
        };
        let stood = place(&window, Which::Settings).unwrap().height();
        // At the side of others it is as high as what is in it, and so are they.
        window.act(&ctx, "panel project");
        choose(&mut window, Which::Settings, "Right");
        choose(&mut window, Which::Pictures, "Left");
        choose(&mut window, Which::Settings, "Left");
        let high = |window: &Window, which| place(window, which).unwrap().height();
        assert!((high(&window, Which::Project) - began.height()).abs() < 2.0, "{} {}", high(&window, Which::Project), began.height());
        assert!((high(&window, Which::Settings) - stood).abs() < 2.0 && high(&window, Which::Pictures) < 150.0);
        window.act(&ctx, "panel project");
        window.act(&ctx, "panel pictures");
        choose(&mut window, Which::Settings, "Floating");
        assert!((high(&window, Which::Settings) - stood).abs() < 2.0, "{} {stood}", high(&window, Which::Settings));
        assert!(window.view.free.left() < 20.0, "nothing stands at the left: {}", window.view.free);
        let high = place(&window, Which::Settings).unwrap().height();
        for folded in [true, false] {
            let at = header(&window, 1.0);
            click(&mut window, at);
            assert_eq!(place(&window, Which::Settings).unwrap().height() < 0.5 * high, folded);
        }
        let at = header(&window, 0.0);
        click(&mut window, at);
        assert!(place(&window, Which::Settings).is_none());
        // The assistant stands at the edge, beside the pictures; its x closes it as its button does.
        window.act(&ctx, "panel pictures");
        window.act(&ctx, "assistant");
        click(&mut window, pos2(700.0, 880.0));
        let (pictures, chat) = (place(&window, Which::Pictures).unwrap(), place(&window, Which::Assistant).unwrap());
        assert!(chat.height() > 600.0 && chat.width() == 320.0 && chat.bottom() < 900.0 && chat.left() > pictures.right(), "{pictures} {chat}");
        click(&mut window, chat.right_top() + vec2(-16.0, 16.0));
        assert!(!window.chat.open && place(&window, Which::Assistant).is_none());
        window.act(&ctx, "assistant");
        click(&mut window, pos2(700.0, 880.0));
        assert!(window.chat.open && place(&window, Which::Assistant).is_some());
        window.act(&ctx, "assistant");

        // What is done stands in for the settings, and only for them.
        window.act(&ctx, "panel own");
        window.show(Some(Task::Calibrate));
        click(&mut window, pos2(700.0, 880.0));
        assert!(place(&window, Which::Task).is_some() && place(&window, Which::Settings).is_none());

        // The button that puts all of them back.
        window.show(None);
        for name in ["View", "Reset"] {
            let seen = click(&mut window, pos2(700.0, 880.0));
            let at = seen.iter().find(|w| w.0.starts_with(name)).unwrap_or_else(|| panic!("no {name} in {seen:?}")).1;
            click(&mut window, at);
        }
        for which in [Which::Project, Which::Settings] {
            assert!(place(&window, which).unwrap().left() < 20.0);
        }
        assert!(place(&window, Which::Pictures).unwrap().right() > 1380.0);
    }

    /// The mark comes from where the message is made, and not from its words.
    #[test]
    fn only_what_went_wrong_has_the_dot_of_an_error() {
        look::install();
        let ctx = egui::Context::default();
        let mut window = Window::new(Arc::new(Fake(Mutex::new((1, "scanning".into(), false)), Mutex::default())), ctx.clone(), None);
        let space = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
        let t = Tokens::get();
        for (mark, color) in [("good", t.text), ("look", t.warning), ("bad", t.error)] {
            window.status = Status::read(&json!({ "message": "All of it", "message_mark": mark }));
            let raw = egui::RawInput { screen_rect: Some(space), time: Some(1.0), ..Default::default() };
            let out = ctx.run_ui(raw, |ui| window.messages(ui, space, 1.0));
            let dots: Vec<_> = out.shapes.iter().filter_map(|s| if let Shape::Circle(c) = &s.shape { Some(c.fill) } else { None }).collect();
            assert!(dots.contains(&color), "{mark}: {dots:?}");
        }
        // That the box went is worth a look, though it is the window that says so.
        window.notice = Some((BOX_GONE.into(), 9.0, false));
        let raw = egui::RawInput { screen_rect: Some(space), time: Some(1.0), ..Default::default() };
        let out = ctx.run_ui(raw, |ui| window.messages(ui, space, 1.0));
        assert!(out.shapes.iter().any(|s| matches!(&s.shape, Shape::Circle(c) if c.fill == t.warning)));
    }
}
