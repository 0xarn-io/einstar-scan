//! The card at the left with the scans of the open project. A project holds several scans that
//! belong together, such as the parts of something big. Here they are begun, brought in, opened,
//! renamed and deleted. What is brought in is a copy: the scan it is made from stays as it is. Each of it is one of the program's own commands.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::{Context, Id, Ui};
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::browser::{Browser, BrowserState, Event, Node, NodeId, NodeMenu, Rename, Rows, Selectable, Style};
use solidcraft_ui_kit::{self as ui_kit, Item, Row, StatusTone};

use crate::status::{count, scan_title, size, Status};
use crate::opened::Tab;
use crate::window::{back_button, list_row, section};
use crate::Host;

/// So many bytes are not copied without asking.
const MUCH: f64 = 5e8;
const NO_MESH: &str = "Mesh, not made yet";

#[derive(Clone, Debug, PartialEq)]
pub struct Scan {
    /// What the program calls it: in a project that comes first.
    pub name: String,
    /// What a person called it.
    title: Option<String>,
    bytes: f64,
    /// Not shown beside the open one.
    hidden: bool,
    /// The scan it was copied from, if that is still there.
    copy_of: Option<String>,
    /// How it was put in place, if it was.
    place: Option<String>,
    /// It was made of the other ones in its project.
    joined: bool,
    /// How many bytes its mesh has, if one was made.
    mesh: Option<f64>,
}

impl Scan {
    fn title(&self) -> String {
        self.title.clone().unwrap_or_else(|| scan_title(&self.name).0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub name: String,
    pub title: String,
    pub scans: Vec<Scan>,
    /// The last step with the places of its scans, if it can be taken back.
    undo: Option<String>,
}

impl Project {
    /// The scan to put in place next. The open one is what the others go by, or the first.
    fn next(&self, open: Option<&str>) -> Option<&Scan> {
        let first = self.scans.iter().find(|s| Some(s.name.as_str()) == open && !s.joined).or(self.scans.iter().find(|s| !s.joined)).map(|s| &s.name);
        let begun = self.scans.iter().any(|s| s.place.is_some());
        self.scans.iter().find(|s| s.place.is_none() && !s.joined && (begun || Some(&s.name) != first))
    }

    fn placed(&self) -> usize {
        self.scans.iter().filter(|s| s.place.is_some()).count()
    }

    /// How many of its scans nothing is left of when it goes: what one was copied from may be
    /// in it, too.
    fn only_here(&self) -> usize {
        let inside = |from: &String| self.scans.iter().any(|s| s.name == *from);
        self.scans.iter().filter(|s| s.copy_of.as_ref().is_none_or(inside)).count()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct List {
    projects: Vec<Project>,
    /// In no project.
    alone: Vec<Scan>,
    /// Bytes on the disk, if that is known.
    free: Option<f64>,
}

/// Why no other scan can be opened now.
fn waits(status: &Status, working: bool) -> Option<&'static str> {
    if status.scan.on {
        Some("Pause the scan first")
    } else {
        (working || status.scan.job.is_some()).then_some("Wait until the program is done")
    }
}

/// The question how two scans fit together is open.
fn asks(status: &Status) -> Option<&'static str> {
    status.scan.adding.as_ref().map(|_| "Finish or leave adding the other scan first")
}

/// How a scan was put in place, in a few words.
fn place(v: &Value) -> Option<String> {
    let apart = v["apart_mm"].as_f64().unwrap_or(0.0);
    if let Some(say) = v["say"].as_str() {
        return Some(say.into());
    }
    Some(match v["how"].as_str()? {
        "first" => "The others are put in place against it".into(),
        "exstar" => "In place as in EXStar".into(),
        "tags" => format!("In place by its tags, {apart:.2} mm apart"),
        "stickers" => format!("In place by its stickers, {apart:.2} mm apart"),
        "shape" => format!("In place by its shape, {apart:.2} mm apart"),
        _ => format!("In place as you said, {apart:.2} mm apart"),
    })
}

impl List {
    fn read(v: &Value) -> Self {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let scans = |v: &Value| v.as_array().into_iter().flatten().map(|s| Scan { name: text(&s["name"]), title: s["title"].as_str().map(String::from), bytes: s["bytes"].as_f64().unwrap_or(0.0), hidden: s["hidden"] == true, copy_of: s["copy_of"].as_str().map(String::from), place: place(&s["place"]), joined: s["joined"] == true, mesh: s["mesh"].as_f64() }).collect();
        List {
            projects: v["projects"].as_array().into_iter().flatten().map(|p| Project { name: text(&p["name"]), title: text(&p["title"]), scans: scans(&p["scans"]), undo: p["undo"].as_str().map(String::from) }).collect(),
            alone: scans(&v["scans"]),
            free: v["free"].as_f64(),
        }
    }
}

/// What has to be confirmed first.
#[derive(Clone, PartialEq)]
enum Ask {
    Delete(Scan),
    DeleteProject(Project),
    /// One that takes much room on the disk.
    Copy(Scan),
}

enum News {
    /// None when it could not be read.
    List(Option<List>),
    /// Something was done, or why not.
    Done(Result<(), String>),
    /// The same, with what was asked for and is not done.
    Ran(Result<(), String>, Vec<(&'static str, Value)>),
}

/// What the window does about a press here.
#[derive(Default)]
pub struct Out {
    /// Why something was not done.
    pub failed: Option<String>,
    /// What that was, when it can be asked for again.
    pub steps: Vec<(&'static str, Value)>,
    /// One of the window's own commands.
    pub act: Option<&'static str>,
    /// The points or the mesh of the open scan were pressed.
    pub show: Option<Show>,
    /// A project or a scan to be saved as a file, as the command takes it, and its title.
    pub save: Option<(Value, String)>,
}

/// What of a scan is to be seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    Points,
    Mesh,
}

/// Another scan is being opened to show its points or its mesh.
struct Going {
    scan: String,
    to: Show,
    /// The one that was open.
    from: Option<String>,
}

impl Going {
    /// Whether it is there; None when something else was opened meanwhile.
    fn there(&self, status: &Status) -> Option<bool> {
        let open = status.scan.saved.as_ref().map(|s| &s.0);
        match open {
            Some(name) if *name == self.scan => Some(status.scan.job.is_none() && status.scan.model.is_some()),
            Some(_) if open != self.from.as_ref() => None,
            _ => Some(false),
        }
    }
}

pub struct Tree {
    host: Arc<dyn Host>,
    list: List,
    /// How often the list is still being read, and whether it was.
    reading: usize,
    read: bool,
    /// It could not be read.
    again: bool,
    /// What the list was asked for last: it is read again when this changes.
    known: Option<(u64, Option<String>, Option<String>)>,
    news: (Sender<News>, Receiver<News>),
    /// Something is being done.
    working: bool,
    rows: BrowserState,
    folded: bool,
    /// Scans that were folded or unfolded by hand. Of the others only the open one is unfolded.
    folds: HashMap<NodeId, bool>,
    going: Option<Going>,
    selected: Option<NodeId>,
    asking: Option<Ask>,
    /// The list of scans to bring in is open in place of the settings.
    pub bringing: bool,
}

fn id(name: &str) -> NodeId {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

/// The row of a scan's points or mesh. No folder's name has a line break.
fn part(scan: &str, to: Show) -> NodeId {
    id(&format!("{scan}\n{to:?}"))
}

/// What a scan holds. These are places to go to, not things of their own.
fn parts(rows: &mut Rows<'_>, scan: &Scan, depth: usize, here: bool, status: &Status) {
    // Of the open one the program tells more, once it is there.
    let (label, about) = match &status.scan.mesh {
        Some(m) if here && m.current => ("Mesh", format!("{} triangles", count(m.triangles))),
        Some(_) if here => ("Mesh, out of date", "The scan has changed since this mesh was made".into()),
        None if here && status.finished() => ("Mesh", "The finished model of an EXStar project".into()),
        None if here && status.scan.model.is_some() => (NO_MESH, "Press to make one".into()),
        _ => scan.mesh.map_or((NO_MESH, "Press to make one".into()), |bytes| ("Mesh", size(bytes))),
    };
    let points = if here { format!("{} frames", count(status.scan.frames)) } else { "What was scanned".into() };
    for (to, icon, label, tip) in [(Show::Points, "points", "Points", points), (Show::Mesh, "mesh", label, about)] {
        // EXStar's finished model has no points.
        if here && to == Show::Points && status.shown() {
            continue;
        }
        let row = Row { depth, icon, label, dim: label == NO_MESH, selected: here && status.finished() == (to == Show::Mesh), tip: Some(&tip), ..Row::default() };
        let key = format!("{} {}", scan.name, if to == Show::Mesh { "mesh" } else { "points" });
        rows.row(Node { id: part(&scan.name, to), key: &key, row, ..Node::default() });
    }
}

impl Tree {
    pub fn new(host: Arc<dyn Host>) -> Self {
        Tree {
            host,
            list: List::default(),
            reading: 0,
            read: false,
            again: false,
            known: None,
            news: channel(),
            working: false,
            rows: BrowserState::default(),
            folded: false,
            folds: HashMap::new(),
            going: None,
            selected: None,
            asking: None,
            bringing: false,
        }
    }

    /// A question of its own is open.
    pub fn asks(&self) -> bool {
        self.asking.is_some()
    }

    pub fn projects(&self) -> &[Project] {
        &self.list.projects
    }

    /// All scans, in projects or not: what the program calls them and their size.
    pub fn all(&self) -> Vec<(String, u64)> {
        let open = self.known.as_ref().and_then(|k| k.1.as_ref());
        // Those of the open project are meant most often.
        let (here, others): (Vec<_>, Vec<_>) = self.list.projects.iter().partition(|p| Some(&p.name) == open);
        here.iter().chain(&others).flat_map(|p| &p.scans).chain(&self.list.alone).map(|s| (s.name.clone(), s.bytes as u64)).collect()
    }

    /// What a person calls this scan.
    pub fn title(&self, name: &str) -> String {
        let all = self.list.projects.iter().flat_map(|p| &p.scans).chain(&self.list.alone);
        all.into_iter().find(|s| s.name == name).map_or_else(|| scan_title(name).0, Scan::title)
    }

    /// Whether there is such a project or scan, as far as that is known now.
    pub fn has(&self, tab: &Tab) -> Option<bool> {
        (self.read && self.reading == 0).then(|| match tab {
            Tab::Project(name) => self.list.projects.iter().any(|p| p.name == *name),
            Tab::Scan(name) => self.list.alone.iter().any(|s| s.name == *name),
        })
    }

    /// What a person calls it.
    pub fn called(&self, tab: &Tab) -> String {
        match tab {
            Tab::Project(name) => self.list.projects.iter().find(|p| p.name == *name).map_or_else(|| name.clone(), |p| p.title.clone()),
            Tab::Scan(name) => self.title(name),
        }
    }

    /// Opens something else, or tells why that cannot be done now.
    pub fn turn(&mut self, ctx: &Context, status: &Status, step: (&'static str, Value)) -> Result<(), &'static str> {
        match waits(status, self.working) {
            Some(why) => Err(why),
            None => {
                self.run(ctx, vec![step]);
                Ok(())
            }
        }
    }

    pub fn works(&self) -> bool {
        self.working
    }

    /// Does these one after the other, beside the drawing: copying takes a while.
    pub fn run(&mut self, ctx: &Context, steps: Vec<(&'static str, Value)>) {
        if std::mem::replace(&mut self.working, true) {
            return;
        }
        let (host, news, ctx) = (self.host.clone(), self.news.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut done = Ok(());
            let at = steps.iter().position(|(id, params)| {
                done = host.command(id, params).map(|_| ());
                done.is_err()
            });
            // What is done already is not done again with the rest.
            _ = news.send(News::Ran(done, at.map_or(Vec::new(), |n| steps[n..].to_vec())));
            ctx.request_repaint();
        });
    }

    /// Which scan of the open project is to be put in place next, or why none can be now.
    pub fn next(&self, status: &Status) -> Result<&Scan, &'static str> {
        let project = self.list.projects.iter().find(|p| Some(&p.name) == status.scan.project.as_ref()).filter(|p| p.scans.len() > 1);
        let project = project.ok_or("Open a project with at least two scans first")?;
        let next = project.next(status.scan.saved.as_ref().map(|s| s.0.as_str())).ok_or("All scans of this project are in place")?;
        asks(status).or(waits(status, self.working)).map_or(Ok(next), Err)
    }

    /// Finds where that one lies.
    pub fn put(&mut self, ctx: &Context, status: &Status) {
        if let Ok(name) = self.next(status).map(|s| s.name.clone()) {
            self.run(ctx, vec![("scan.place", json!({ "name": name }))]);
        }
    }

    /// Whether all scans of the open project can be laid on each other at once, or why not.
    pub fn settles(&self, status: &Status) -> Result<(), &'static str> {
        let placed = self.list.projects.iter().find(|p| Some(&p.name) == status.scan.project.as_ref()).map_or(0, Project::placed);
        if placed < 2 {
            return Err("Put at least two scans of the project in place first");
        }
        asks(status).or(waits(status, self.working)).map_or(Ok(()), Err)
    }

    /// Whether one scan can be made of the open project, or why not.
    pub fn joins(&self, status: &Status) -> Result<(), &'static str> {
        let placed = self.list.projects.iter().find(|p| Some(&p.name) == status.scan.project.as_ref()).map_or(0, Project::placed);
        if placed < 2 {
            return Err("Put at least two scans of the project in place first");
        }
        asks(status).or(waits(status, self.working)).map_or(Ok(()), Err)
    }

    pub fn join_all(&mut self, ctx: &Context) {
        self.run(ctx, vec![("scan.join_all", json!({}))]);
    }

    /// The last step with the places in the open project, and why it cannot be taken back now.
    pub fn undoes(&self, status: &Status) -> Option<(&str, Option<&'static str>)> {
        let project = self.list.projects.iter().find(|p| Some(&p.name) == status.scan.project.as_ref())?;
        Some((project.undo.as_deref()?, asks(status).or(waits(status, self.working))))
    }

    pub fn undo(&mut self, ctx: &Context) {
        self.run(ctx, vec![("project.undo", json!({}))]);
    }

    pub fn settle(&mut self, ctx: &Context) {
        self.run(ctx, vec![("scan.settle", json!({}))]);
    }

    /// Asks where the project is to go for EXStar, and has the program save it there.
    fn to_exstar(&mut self, ctx: &Context, project: Option<&Project>) {
        let Some(name) = project.map(|p| p.name.clone()).filter(|_| !self.working) else { return };
        self.working = true;
        let (host, news, ctx) = (self.host.clone(), self.news.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            // It becomes a new folder of the name that is typed.
            let path = rfd::FileDialog::new().set_title("Save as a new EXStar project").set_file_name(name).save_file();
            let done = path.map_or(Ok(()), |path| host.command("exstar.save", &json!({ "path": path, "whole_project": true })).map(|_| ()));
            _ = news.send(News::Done(done));
            ctx.request_repaint();
        });
    }

    /// Said after what something takes on the disk.
    fn free(&self) -> String {
        self.list.free.map_or(String::new(), |b| format!("; {} are free", size(b)))
    }

    pub fn open_project(&mut self, ctx: &Context, name: &str) {
        self.run(ctx, vec![("project.open", json!({ "project": name }))]);
    }

    pub fn new_project(&mut self, ctx: &Context) {
        self.run(ctx, vec![("project.new", json!({}))]);
    }

    /// Takes in what has changed, and asks what is to be asked. For every picture, also while the
    /// panel is closed.
    pub fn follow(&mut self, ctx: &Context, status: &Status) -> Out {
        let (mut failed, mut steps) = (None, Vec::new());
        while let Ok(news) = self.news.1.try_recv() {
            match news {
                News::List(list) => {
                    self.reading -= 1;
                    match list {
                        Some(list) => (self.list, self.read) = (list, true),
                        None => self.again = true,
                    }
                }
                News::Done(done) => {
                    self.working = false;
                    failed = done.err();
                }
                News::Ran(done, asked) => {
                    self.working = false;
                    (failed, steps) = (done.err(), asked);
                }
            }
        }
        let now = (status.listed, status.scan.project.clone(), status.scan.saved.as_ref().map(|s| s.0.clone()));
        if self.known.as_ref() != Some(&now) || std::mem::take(&mut self.again) {
            self.known = Some(now);
            self.reading += 1;
            let (host, news, ctx) = (self.host.clone(), self.news.0.clone(), ctx.clone());
            // The disk may be asleep.
            std::thread::spawn(move || {
                let list = host.command("project.list", &json!({})).ok();
                if list.is_none() {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                _ = news.send(News::List(list.as_ref().map(List::read)));
                ctx.request_repaint();
            });
        }
        let mut out = Out { failed, steps, ..Out::default() };
        match self.going.as_ref().map(|g| g.there(status)) {
            Some(Some(true)) if !self.working => out.show = self.going.take().map(|g| g.to),
            Some(None) => self.going = None,
            _ if out.failed.is_some() => self.going = None,
            _ => {}
        }
        let project = status.scan.project.as_ref();
        self.bringing &= project.is_some_and(|name| self.list.projects.iter().any(|p| p.name == *name));
        self.question(ctx);
        out
    }

    /// What is in the panel.
    pub fn show(&mut self, ui: &mut Ui, status: &Status) -> Out {
        let ctx = ui.ctx().clone();
        let mut out = Out::default();
        let project = status.scan.project.as_ref().and_then(|name| self.list.projects.iter().find(|p| p.name == *name)).cloned();
        let open = status.scan.saved.as_ref().map(|s| s.0.as_str());
        let alone = self.list.alone.iter().find(|s| Some(s.name.as_str()) == open).cloned().or_else(|| {
            // One that is not saved yet, or not in the list so far, or EXStar's model.
            let title = open.is_none().then(|| if status.shown() { "EXStar's model" } else { "New scan" }.to_string());
            status.some().then(|| Scan { name: open.unwrap_or_default().into(), title, bytes: 0.0, hidden: false, copy_of: None, place: None, joined: false, mesh: None })
        });
        // Scans only come and go while nothing works on them.
        let waits = asks(status).or(waits(status, self.working));
        let (rests, why) = (waits.is_none(), waits.unwrap_or_default());
        let mut events = Vec::new();
        let (mut begin, mut bring, mut gather, mut fresh, mut put) = (false, false, false, false, None);
        let t = Tokens::get();
        if let Some(p) = &project {
            events = self.rows(ui, p, open, status, rests, why);
            if p.scans.is_empty() && open.is_none() {
                ui_kit::status_line(ui, "Nothing in it yet. Press Scan to begin, or bring a scan in.", StatusTone::Dim);
            }
            ui.add_space(t.space_6);
            ui.horizontal(|ui| {
                begin = ui_kit::text_button(ui, "New Scan", rests).on_hover_text("Starts another scan in this project; the last one stays saved").clicked();
                ui.add_space(t.space_12);
                bring = ui_kit::text_button(ui, "Bring In\u{2026}", rests).on_hover_text("Copies a saved scan or a project of EXStar into this project").clicked();
                if let Some(next) = p.next(open) {
                    ui.add_space(t.space_12);
                    let tip = format!("Finds where \u{201c}{}\u{201d} lies, by tags, stickers or shape", next.title());
                    put = ui_kit::text_button(ui, "Put in Place", rests).on_hover_text(tip).clicked().then(|| next.name.clone());
                }
            });
        } else if let Some(scan) = &alone {
            events = self.row_alone(ui, scan, status, why);
            ui.add_space(t.space_6);
            if scan.bytes > 0.0 {
                ui_kit::status_line(ui, "This scan is in no project. A project puts several scans together, such as the parts of something big.", StatusTone::Dim);
                gather = ui_kit::text_button(ui, "New Project with a Copy of It", rests).on_hover_text(format!("Takes {} on the disk. This scan stays as it is", size(scan.bytes))).clicked();
            }
        } else {
            ui_kit::status_line(ui, "No project is open. A project puts several scans together, such as the parts of something big.", StatusTone::Dim);
            fresh = ui_kit::text_button(ui, "New Project", rests && !status.some()).clicked();
        }
        if begin {
            self.run(&ctx, vec![("scan.new", json!({}))]);
        }
        if fresh {
            self.new_project(&ctx);
        }
        if let Some(name) = put {
            self.run(&ctx, vec![("scan.place", json!({ "name": name }))]);
        }
        if let Some(scan) = alone.as_ref().filter(|_| gather) {
            self.run(&ctx, vec![("project.new", json!({})), ("scan.import", json!({ "name": scan.name }))]);
        }
        self.bringing |= bring;
        let scans = project.as_ref().map_or(alone.as_slice(), |p| &p.scans);
        for event in events {
            if let Event::Action { id: which, action, .. } = &event && action == "save file" {
                let scan = scans.iter().find(|s| id(&s.name) == *which).map(|s| (json!({ "scan": s.name }), s.title()));
                out.save = scan.or_else(|| project.as_ref().map(|p| (json!({ "project": p.name }), p.title.clone())));
                continue;
            }
            if let Some(to) = self.pressed(&ctx, event, project.as_ref(), scans) {
                out.show = Some(to);
            }
        }
        out
    }

    /// The open scan, when it is in no project.
    fn row_alone(&mut self, ui: &mut Ui, scan: &Scan, status: &Status, why: &str) -> Vec<Event> {
        let (top, title, tip, saved) = (id(&scan.name), scan.title(), size(scan.bytes), scan.bytes > 0.0);
        let (unfolded, selected) = (self.folds.get(&top).copied().unwrap_or(true), self.selected);
        let why = if saved { why } else { "Nothing is saved yet" };
        let menu = || vec![Item::action("rename", "Rename", "").on_if(saved), Item::action("save file", "Save as a file\u{2026}", "save").off_because(Some(why.to_string()).filter(|w| !w.is_empty()))];
        let browser = Browser::new(&mut self.rows, Style::default(), top).scroll(false).keyboard(true);
        let shown = browser.show(ui, |rows| {
            let row = Row { fold: Some(unfolded), icon: "scan", label: &title, name: true, selected: selected == Some(top), tip: saved.then_some(&*tip), ..Row::default() };
            rows.row(Node { id: top, key: &scan.name, row, rename: if saved { Rename::Inline } else { Rename::default() }, menu: NodeMenu::Items(&menu), select: Selectable::Yes(1), ..Node::default() });
            if unfolded {
                parts(rows, scan, 1, true, status);
            }
        });
        shown.events
    }

    fn rows(&mut self, ui: &mut Ui, project: &Project, open: Option<&str>, status: &Status, rests: bool, why: &str) -> Vec<Event> {
        let top = id(&project.name);
        let entry = |id: &str, label: &str, icon: &str| Item::action(id, label, icon).off_because((!rests).then(|| why.to_string()));
        let project_menu = || {
            let danger = Item { danger: true, ..entry("delete project", "Delete project\u{2026}", "delete") };
            let why_not = if !rests {
                Some(why)
            } else if project.placed() < 2 {
                Some("Put at least two of its scans in place first")
            } else {
                // Any of them, as it is made of what is saved.
                open.is_none().then_some("Open one of its scans first")
            };
            let to_exstar = Item::action("project to exstar", "Save for EXStar\u{2026}", "save").off_because(why_not.map(String::from));
            let empty = project.scans.is_empty().then_some("There is no scan in it yet");
            let save = Item::action("save file", "Save project as\u{2026}", "save").off_because((!rests).then_some(why).or(empty).map(String::from));
            let few = (project.placed() < 2).then(|| "Put at least two of its scans in place first".to_string());
            let settle = entry("settle", "Fit all together", "").off_because(few);
            let few = (project.placed() < 2).then(|| "Put at least two of its scans in place first".to_string());
            let join = entry("join all", "Make one scan of all", "").off_because(few);
            let undo = project.undo.as_ref().map(|step| entry("undo", &format!("Undo: {step}"), "undo"));
            let first = [Item::action("rename", "Rename", ""), entry("close project", "Close project", ""), settle, join];
            first.into_iter().chain(undo).chain([save, to_exstar, Item::sep(), danger]).collect()
        };
        let (folded, selected, folds) = (self.folded, self.selected, &self.folds);
        let browser = Browser::new(&mut self.rows, Style::default(), top).scroll(false).keyboard(true);
        let shown = browser.show(ui, |rows| {
            let row = Row { fold: Some(!folded), icon: "folder", label: &project.title, name: true, selected: selected == Some(top), ..Row::default() };
            rows.row(Node { id: top, key: &project.name, row, rename: Rename::Inline, menu: NodeMenu::Items(&project_menu), select: Selectable::Yes(0), ..Node::default() });
            if folded {
                return;
            }
            for scan in &project.scans {
                let (title, here) = (scan.title(), open == Some(scan.name.as_str()));
                let menu = || {
                    let label = if scan.copy_of.is_some() { "Remove from project\u{2026}" } else { "Delete scan\u{2026}" };
                    let lies = if scan.place.is_some() {
                        entry("unplace", "Take out of its place", "")
                    } else {
                        let ways = vec![entry("place", "The surest way", ""), entry("place tags", "By numbered tags", ""), entry("place stickers", "By plain stickers", ""), entry("place surfaces", "By the surfaces", "")];
                        Item::submenu("ways", "Put in place", "", ways).on_if(rests && !scan.joined && project.scans.len() > 1)
                    };
                    vec![entry("open", "Open", "").on_if(rests && !here), lies, Item::action("rename", "Rename", ""), entry("save file", "Save as a file\u{2026}", "save"), Item::sep(), Item { danger: true, ..entry("delete", label, "delete") }]
                };
                let lies = match &scan.place {
                    Some(how) => format!(". {how}"),
                    None if scan.joined => ". Made of the others, which are all still there".into(),
                    None if project.scans.len() > 1 => ". Not put in place yet".into(),
                    None => String::new(),
                };
                let tip = format!("{}{lies}. {}", size(scan.bytes), if here { "It is open" } else { "Double-click to open it" });
                let unfolded = folds.get(&id(&scan.name)).copied().unwrap_or(here);
                let row = Row { depth: 1, fold: Some(unfolded), icon: "scan", label: &title, name: true, radio: Some(here), eye: (!here && !scan.joined).then_some(!scan.hidden), selected: selected == Some(id(&scan.name)), tip: Some(&tip), ..Row::default() };
                rows.row(Node { id: id(&scan.name), key: &scan.name, row, rename: Rename::Inline, menu: NodeMenu::Items(&menu), select: Selectable::Yes(1), ..Node::default() });
                if unfolded {
                    parts(rows, scan, 2, here, status);
                }
            }
            // One that is not on disk yet.
            if open.is_none() && !project.scans.is_empty() && status.scan.job.is_none() {
                let row = Row { depth: 1, icon: "scan", label: "New scan, still empty", radio: Some(true), dim: true, ..Row::default() };
                rows.row(Node { id: id("/new"), key: "new", row, ..Node::default() });
            }
        });
        shown.events
    }

    /// Does what was pressed. `scans` are those of the project, or the one that is in none. Returns
    /// where to go when it was the points or the mesh of the open one.
    fn pressed(&mut self, ctx: &Context, event: Event, project: Option<&Project>, scans: &[Scan]) -> Option<Show> {
        let scan = |which: NodeId| scans.iter().find(|s| id(&s.name) == which);
        let top = project.map(|p| id(&p.name));
        if let Event::Click(which) | Event::Open(which) = event {
            let to = [Show::Points, Show::Mesh];
            if let Some((s, to)) = scans.iter().flat_map(|s| to.map(|to| (s, to))).find(|(s, to)| part(&s.name, *to) == which) {
                let from = self.known.as_ref().and_then(|k| k.2.clone());
                if from.as_deref().unwrap_or_default() == s.name {
                    return Some(to);
                }
                // A double-click comes as two.
                if !self.working {
                    self.going = Some(Going { scan: s.name.clone(), to, from });
                    self.run(ctx, vec![("scan.open", json!({ "name": s.name }))]);
                }
                return None;
            }
        }
        match event {
            Event::Select { id, .. } => self.selected = Some(id),
            Event::Fold { id, open } if Some(id) == top => self.folded = !open,
            Event::Fold { id, open } => _ = self.folds.insert(id, open),
            Event::Open(which) | Event::Activate(which) => {
                if let Some(s) = scan(which).filter(|s| self.known.as_ref().is_none_or(|k| k.2.as_ref() != Some(&s.name))) {
                    self.run(ctx, vec![("scan.open", json!({ "name": s.name }))]);
                }
            }
            Event::Eye { id, visible } => {
                if let Some(s) = scan(id) {
                    self.run(ctx, vec![("scan.show", json!({ "name": s.name, "show": visible }))]);
                }
            }
            Event::Rename { id, text } if Some(id) == top => self.run(ctx, vec![("project.rename", json!({ "project": project.map(|p| &p.name), "title": text }))]),
            Event::Rename { id, text } => {
                if let Some(s) = scan(id).filter(|s| s.title() != text.trim()) {
                    self.run(ctx, vec![("scan.rename", json!({ "name": s.name, "title": text }))]);
                }
            }
            Event::Action { id: which, action, .. } => match (action.as_str(), scan(which)) {
                ("rename", _) => self.rows.request_rename(which),
                ("settle", _) => self.settle(ctx),
                ("join all", _) => self.join_all(ctx),
                ("undo", _) => self.undo(ctx),
                ("close project", _) => self.run(ctx, vec![("project.close", json!({}))]),
                ("project to exstar", _) => self.to_exstar(ctx, project),
                ("delete project", _) => self.asking = project.cloned().map(Ask::DeleteProject),
                ("open", Some(s)) => self.run(ctx, vec![("scan.open", json!({ "name": s.name }))]),
                ("place", Some(s)) => self.run(ctx, vec![("scan.place", json!({ "name": s.name }))]),
                (way @ ("place tags" | "place stickers" | "place surfaces"), Some(s)) => self.run(ctx, vec![("scan.place", json!({ "name": s.name, "way": &way[6..] }))]),
                ("unplace", Some(s)) => self.run(ctx, vec![("scan.unplace", json!({ "name": s.name }))]),
                ("delete", Some(s)) => self.asking = Some(Ask::Delete(s.clone())),
                _ => {}
            },
            _ => {}
        }
        None
    }

    /// Asks before something is deleted or much is copied.
    fn question(&mut self, ctx: &Context) {
        let Some(ask) = self.asking.clone() else { return };
        let (title, yes, told) = match &ask {
            Ask::Delete(s) => match &s.copy_of {
                Some(from) => (
                    "Remove this scan from the project?",
                    "Remove",
                    vec![
                        format!("The project\u{2019}s copy \u{201c}{}\u{201d} ({}) goes to the Recycle Bin, with what was cut, refined and meshed in it. You can bring it back from there.", s.title(), size(s.bytes)),
                        format!("The scan it was copied from, \u{201c}{}\u{201d}, stays as it is.", self.title(from)),
                    ],
                ),
                None => (
                    "Delete this scan?",
                    "Delete",
                    vec![format!("\u{201c}{}\u{201d} goes to the Recycle Bin, with its frames and its mesh ({}). You can bring it back from there.", s.title(), size(s.bytes)), "No other scan has all of its frames.".into()],
                ),
            },
            Ask::DeleteProject(p) => {
                let (n, bytes) = (p.scans.len(), p.scans.iter().map(|s| s.bytes).sum());
                let only_here = p.only_here();
                let what = match n {
                    0 => "It is empty.".into(),
                    1 => format!("The scan in it goes, too ({}).", size(bytes)),
                    n => format!("All {n} scans in it go, too ({}).", size(bytes)),
                };
                let rest = match only_here {
                    0 if n == 0 => None,
                    0 => Some("The scans they were copied from stay as they are.".into()),
                    k if k == n => Some("No other scans have all of their frames.".into()),
                    k => Some(format!("{k} of them are only here. What the others were copied from stays as it is.")),
                };
                let goes = format!("\u{201c}{}\u{201d} goes to the Recycle Bin. You can bring it back from there. {what}", p.title);
                ("Delete this project?", "Delete", std::iter::once(goes).chain(rest).collect())
            }
            Ask::Copy(s) => (
                "Copy this scan into the project?",
                "Copy",
                vec![format!("The copy of \u{201c}{}\u{201d} takes {} on the disk{}.", s.title(), size(s.bytes), self.free()), "It can be stopped while it runs. The scan itself stays as it is.".into()],
            ),
        };
        let deletes = !matches!(ask, Ask::Copy(_));
        let window = ui_kit::Confirm::new(Id::unique("project question"), if deletes { "delete" } else { "folder" }, title).actions(yes, "Cancel", None);
        let window = if deletes { window.tone(ui_kit::Tone::Warning).selected(ui_kit::Action::Cancel) } else { window };
        let (closed, action) = window.show(ctx, true, |ui| {
            let t = Tokens::get();
            for one in &told {
                ui.add(egui::Label::new(egui::RichText::new(one).size(t.font_label).color(t.form_ink)).wrap());
            }
        });
        match action {
            ui_kit::Action::Ok => {
                self.asking = None;
                let step = match ask {
                    Ask::Delete(s) => ("scan.delete", json!({ "name": s.name, "bytes": s.bytes as u64, "copy_of": s.copy_of })),
                    Ask::DeleteProject(p) => {
                        // As it was shown: what came in since is not to go with it.
                        let bytes: f64 = p.scans.iter().map(|s| s.bytes).sum();
                        ("project.delete", json!({ "project": p.name, "scans": p.scans.len(), "bytes": bytes as u64, "only_here": p.only_here() }))
                    },
                    Ask::Copy(s) => ("scan.import", json!({ "name": s.name })),
                };
                self.run(ctx, vec![step]);
            }
            ui_kit::Action::Cancel => self.asking = None,
            _ if closed => self.asking = None,
            _ => {}
        }
    }

    /// The scans that can be brought into the open project.
    pub fn bring(&mut self, ui: &mut Ui, status: &Status) -> Out {
        let mut out = Out::default();
        let mut chosen = None;
        let here = status.scan.project.clone().unwrap_or_default();
        let back = back_button(ui);
        section(ui, "Project of EXStar");
        if list_row(ui, "Its scans\u{2026}", "", "").clicked() {
            out.act = Some("from exstar");
        }
        section(ui, "Saved scans");
        ui_kit::status_line(ui, &format!("The project gets a copy, which takes its size on the disk again{}. The scan itself stays as it is.", self.free()), StatusTone::Dim);
        ui.spacing_mut().item_spacing.y = 2.0;
        // Those of this project last: one of them twice is rare.
        let (here, others): (Vec<_>, Vec<_>) = self.list.projects.iter().partition(|p| p.name == here);
        let others = others.into_iter().chain(here).flat_map(|p| p.scans.iter().map(move |s| (s, p.title.as_str())));
        let all: Vec<_> = self.list.alone.iter().map(|s| (s, "")).chain(others).collect();
        if all.is_empty() {
            ui_kit::status_line(ui, "There are no other scans.", StatusTone::Dim);
        }
        ui.add_enabled_ui(!self.working, |ui| {
            for (scan, from) in all {
                if list_row(ui, &scan.title(), from, &size(scan.bytes)).clicked() {
                    chosen = Some(scan.clone());
                }
            }
        });
        match &chosen {
            Some(scan) if scan.bytes > MUCH => self.asking = Some(Ask::Copy(scan.clone())),
            Some(scan) => self.run(&ui.ctx().clone(), vec![("scan.import", json!({ "name": scan.name }))]),
            None => {}
        }
        if back || chosen.is_some() || out.act.is_some() {
            self.bringing = false;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_program_lists() {
        let v = json!({ "open": "Bike", "projects": [{ "name": "Bike", "title": "My bike", "scans": [{ "name": "Bike/2027-01-02 10-00-00", "title": null, "bytes": 3e8, "copy_of": "2027-01-02 10-00-00" }, { "name": "Bike/b", "title": "Left side", "bytes": 1 }] }], "scans": [] });
        let list = List::read(&v);
        let titles: Vec<String> = list.projects[0].scans.iter().map(Scan::title).collect();
        assert_eq!((list.projects[0].title.as_str(), titles), ("My bike", vec!["2 Jan 2027, 10:00".to_string(), "Left side".into()]));
        assert!(List::read(&Value::Null) == List::default());
    }

    #[test]
    fn goes_to_the_mesh_once_its_scan_is_there() {
        let status = |open: Option<&str>, busy: bool| {
            let job = busy.then(|| json!({ "what": "Opening the scan", "share": 0.5 }));
            let model = (!busy).then(|| json!({ "version": 1, "corners": 3, "triangles": 1 }));
            Status::read(&json!({ "scan": { "saved": open.map(|n| json!({ "name": n, "bytes": 1 })), "job": job, "model": model } }))
        };
        let going = Going { scan: "P/b".into(), to: Show::Mesh, from: Some("P/a".into()) };
        let there = [(Some("P/a"), false), (None, true), (Some("P/b"), true), (Some("P/b"), false), (Some("c"), false)].map(|(open, busy)| going.there(&status(open, busy)));
        assert_eq!(there, [Some(false), Some(false), Some(false), Some(true), None]);
        // The rows of a scan are told from each other and from the scan.
        assert!(part("P/a", Show::Points) != part("P/a", Show::Mesh) && part("P/a", Show::Points) != id("P/a"));
    }
}
