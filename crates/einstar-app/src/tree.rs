//! The card at the left with the scans of the open project. A project holds several scans that
//! belong together, such as the parts of something big. Here they are begun, brought in, opened,
//! renamed and deleted. What is brought in is a copy: the scan it is made from stays as it is. Each of it is one of the program's own commands.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::{pos2, Context, Id, Rect, Ui};
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::browser::{Browser, BrowserState, Event, Node, NodeId, NodeMenu, Rename, Rows, Selectable, Style};
use solidcraft_ui_kit::{self as ui_kit, Item, Row, StatusTone};

use crate::status::{count, scan_title, size, Status};
use crate::window::{back_button, left_card, list_row, section};
use crate::Host;

/// The card takes no more than this share of the left side; longer lists scroll.
const MOST: f32 = 0.45;
/// So many bytes are not copied without asking.
const MUCH: f64 = 5e8;

#[derive(Clone, Debug, PartialEq)]
pub struct Scan {
    /// What the program calls it: in a project that comes first.
    pub name: String,
    /// What a person called it.
    title: Option<String>,
    bytes: f64,
    /// The scan it was copied from, if that is still there.
    copy_of: Option<String>,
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
}

impl Project {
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

impl List {
    fn read(v: &Value) -> Self {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let scans = |v: &Value| v.as_array().into_iter().flatten().map(|s| Scan { name: text(&s["name"]), title: s["title"].as_str().map(String::from), bytes: s["bytes"].as_f64().unwrap_or(0.0), copy_of: s["copy_of"].as_str().map(String::from) }).collect();
        List {
            projects: v["projects"].as_array().into_iter().flatten().map(|p| Project { name: text(&p["name"]), title: text(&p["title"]), scans: scans(&p["scans"]) }).collect(),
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
    List(List),
    /// Something was done, or why not.
    Done(Result<(), String>),
}

/// What the window does about a press here.
#[derive(Default)]
pub struct Out {
    /// What the card leaves free below it.
    pub rest: Option<Rect>,
    /// Why something was not done.
    pub failed: Option<String>,
    /// One of the window's own commands.
    pub act: Option<&'static str>,
    /// What of the open scan was pressed.
    pub show: Option<Show>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    Points,
    Mesh,
}

/// What the mesh is called here and what its tip says; whether it is there as the scan is now.
fn mesh(status: &Status) -> (String, String, bool) {
    match &status.scan.mesh {
        None if status.finished() => ("Mesh".into(), "The finished model of an EXStar project".into(), true),
        None => ("Mesh, not made yet".into(), "Make it in Processing".into(), false),
        Some(m) if m.current => ("Mesh".into(), format!("{} triangles", count(m.triangles)), true),
        Some(_) => ("Mesh, out of date".into(), "The scan has changed since this mesh was made".into(), false),
    }
}

/// The points and the mesh of the open scan, under it.
fn parts(rows: &mut Rows, depth: usize, status: &Status) {
    // EXStar's finished model has no points.
    if !status.shown() {
        let points = status.scan.model.as_ref().filter(|_| !status.finished()).map(|m| format!("{} points", count(m.corners)));
        let row = Row { depth, icon: "points", label: "Points", selected: !status.finished(), tip: points.as_deref(), ..Row::default() };
        rows.row(Node { id: id("/points"), key: "/points", row, select: Selectable::Yes(2), ..Node::default() });
    }
    let (name, tip, there) = mesh(status);
    let row = Row { depth, icon: "mesh", label: &name, selected: status.finished(), dim: !there, tip: Some(&tip), ..Row::default() };
    rows.row(Node { id: id("/mesh"), key: "/mesh", row, select: Selectable::Yes(2), ..Node::default() });
}

pub struct Tree {
    host: Arc<dyn Host>,
    list: List,
    /// What the list was asked for last: it is read again when this changes.
    known: Option<(u64, Option<String>, Option<String>)>,
    news: (Sender<News>, Receiver<News>),
    /// Something is being done.
    working: bool,
    rows: BrowserState,
    folded: bool,
    selected: Option<NodeId>,
    height: f32,
    asking: Option<Ask>,
    /// The list of scans to bring in is open in place of the settings.
    pub bringing: bool,
}

fn id(name: &str) -> NodeId {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

impl Tree {
    pub fn new(host: Arc<dyn Host>) -> Self {
        Tree {
            host,
            list: List::default(),
            known: None,
            news: channel(),
            working: false,
            rows: BrowserState::default(),
            folded: false,
            selected: None,
            height: 120.0,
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

    /// Does these one after the other, beside the drawing: copying takes a while.
    fn run(&mut self, ctx: &Context, steps: Vec<(&'static str, Value)>) {
        if std::mem::replace(&mut self.working, true) {
            return;
        }
        let (host, news, ctx) = (self.host.clone(), self.news.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let done = steps.into_iter().try_for_each(|(id, params)| host.command(id, &params).map(|_| ()));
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

    /// Takes in what has changed. Returns why the last thing was not done.
    fn follow(&mut self, ctx: &Context, status: &Status) -> Option<String> {
        let mut failed = None;
        while let Ok(news) = self.news.1.try_recv() {
            match news {
                News::List(list) => self.list = list,
                News::Done(done) => {
                    self.working = false;
                    failed = done.err();
                }
            }
        }
        let now = (status.listed, status.scan.project.clone(), status.scan.saved.as_ref().map(|s| s.0.clone()));
        if self.known.as_ref() != Some(&now) {
            self.known = Some(now);
            let (host, news, ctx) = (self.host.clone(), self.news.0.clone(), ctx.clone());
            // The disk may be asleep.
            std::thread::spawn(move || {
                if let Ok(list) = host.command("project.list", &json!({})) {
                    _ = news.send(News::List(List::read(&list)));
                    ctx.request_repaint();
                }
            });
        }
        failed
    }

    /// The card. `bounds` is the left side, and `width` how wide its cards are.
    pub fn show(&mut self, ui: &mut Ui, bounds: Rect, width: &mut f32, status: &Status) -> Out {
        let ctx = ui.ctx().clone();
        let mut out = Out { failed: self.follow(&ctx, status), ..Out::default() };
        let project = status.scan.project.as_ref().and_then(|name| self.list.projects.iter().find(|p| p.name == *name)).cloned();
        let open = status.scan.saved.as_ref().map(|s| s.0.as_str());
        let alone = self.list.alone.iter().find(|s| Some(s.name.as_str()) == open).cloned();
        // Scans only come and go while nothing works on them.
        let rests = !status.scan.on && status.scan.job.is_none() && !self.working;
        let why = if status.scan.on { "Pause the scan first" } else { "Wait until the program is done" };
        let upper = Rect::from_min_max(bounds.min, pos2(bounds.right(), bounds.top() + bounds.height() * MOST));
        let mut height = self.height;
        let mut events = Vec::new();
        let (mut begin, mut bring, mut gather, mut fresh) = (false, false, false, false);
        left_card(ui, upper, ["project", "Project", "folder"], (width, &mut height), |ui| {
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
                });
            } else if let Some(scan) = &alone {
                events = self.single(ui, &scan.title(), status);
                ui_kit::status_line(ui, "This scan is in no project. A project puts several scans together, such as the parts of something big.", StatusTone::Dim);
                gather = ui_kit::text_button(ui, "New Project with a Copy of It", rests).on_hover_text(format!("Takes {} on the disk. This scan stays as it is", size(scan.bytes))).clicked();
            } else if status.some() {
                events = self.single(ui, &open.map_or("New scan".to_string(), |name| self.title(name)), status);
            } else {
                ui_kit::status_line(ui, "No project is open. A project puts several scans together, such as the parts of something big.", StatusTone::Dim);
                fresh = ui_kit::text_button(ui, "New Project", rests && !status.some()).clicked();
            }
        });
        self.height = height;
        out.rest = Some(Rect::from_min_max(pos2(bounds.left(), (bounds.top() + height).min(upper.bottom())), bounds.max));
        if begin {
            self.run(&ctx, vec![("scan.new", json!({}))]);
        }
        if fresh {
            self.new_project(&ctx);
        }
        if let Some(scan) = alone.filter(|_| gather) {
            self.run(&ctx, vec![("project.new", json!({})), ("scan.import", json!({ "name": scan.name }))]);
        }
        self.bringing |= bring;
        self.bringing &= project.is_some();
        for event in events {
            match (&event, &project) {
                (Event::Select { id: which, .. }, _) if *which == id("/points") => out.show = Some(Show::Points),
                (Event::Select { id: which, .. }, _) if *which == id("/mesh") => out.show = Some(Show::Mesh),
                (_, Some(p)) => self.pressed(&ctx, event, p),
                (Event::Fold { open, .. }, None) => self.folded = !open,
                _ => {}
            }
        }
        self.question(&ctx);
        out
    }

    /// The open scan when it is in no project.
    fn single(&mut self, ui: &mut Ui, title: &str, status: &Status) -> Vec<Event> {
        let folded = self.folded;
        let browser = Browser::new(&mut self.rows, Style::default(), id("/scan")).scroll(false);
        let shown = browser.show(ui, |rows| {
            let row = Row { fold: Some(!folded), icon: "scan", label: title, name: true, radio: Some(true), ..Row::default() };
            rows.row(Node { id: id("/scan"), key: "/scan", row, ..Node::default() });
            if !folded {
                parts(rows, 1, status);
            }
        });
        shown.events
    }

    fn rows(&mut self, ui: &mut Ui, project: &Project, open: Option<&str>, status: &Status, rests: bool, why: &str) -> Vec<Event> {
        let top = id(&project.name);
        let entry = |id: &str, label: &str, icon: &str| Item::action(id, label, icon).off_because((!rests).then(|| why.to_string()));
        let project_menu = || {
            let danger = Item { danger: true, ..entry("delete project", "Delete project\u{2026}", "delete") };
            vec![Item::action("rename", "Rename", ""), entry("close project", "Close project", ""), Item::sep(), danger]
        };
        let (folded, selected) = (self.folded, self.selected);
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
                    vec![entry("open", "Open", "").on_if(rests && !here), Item::action("rename", "Rename", ""), Item::sep(), Item { danger: true, ..entry("delete", label, "delete") }]
                };
                let tip = format!("{}. {}", size(scan.bytes), if here { "It is open" } else { "Double-click to open it" });
                let row = Row { depth: 1, icon: "scan", label: &title, name: true, radio: Some(here), selected: selected == Some(id(&scan.name)), tip: Some(&tip), ..Row::default() };
                rows.row(Node { id: id(&scan.name), key: &scan.name, row, rename: Rename::Inline, menu: NodeMenu::Items(&menu), select: Selectable::Yes(1), ..Node::default() });
                if here {
                    parts(rows, 2, status);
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

    fn pressed(&mut self, ctx: &Context, event: Event, project: &Project) {
        let scan = |which: NodeId| project.scans.iter().find(|s| id(&s.name) == which);
        let top = id(&project.name);
        match event {
            Event::Select { id, .. } => self.selected = Some(id),
            Event::Fold { open, .. } => self.folded = !open,
            Event::Open(which) | Event::Activate(which) => {
                if let Some(s) = scan(which).filter(|s| self.known.as_ref().is_none_or(|k| k.2.as_ref() != Some(&s.name))) {
                    self.run(ctx, vec![("scan.open", json!({ "name": s.name }))]);
                }
            }
            Event::Rename { id, text } if id == top => self.run(ctx, vec![("project.rename", json!({ "project": project.name, "title": text }))]),
            Event::Rename { id, text } => {
                if let Some(s) = scan(id).filter(|s| s.title() != text.trim()) {
                    self.run(ctx, vec![("scan.rename", json!({ "name": s.name, "title": text }))]);
                }
            }
            Event::Action { id: which, action, .. } => match (action.as_str(), scan(which)) {
                ("rename", _) => self.rows.request_rename(which),
                ("close project", _) => self.run(ctx, vec![("project.close", json!({}))]),
                ("delete project", _) => self.asking = Some(Ask::DeleteProject(project.clone())),
                ("open", Some(s)) => self.run(ctx, vec![("scan.open", json!({ "name": s.name }))]),
                ("delete", Some(s)) => self.asking = Some(Ask::Delete(s.clone())),
                _ => {}
            },
            _ => {}
        }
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

    /// The card with the scans that can be brought into the open project.
    pub fn bring(&mut self, ui: &mut Ui, bounds: Rect, sizes: (&mut f32, &mut f32), status: &Status) -> Out {
        let mut out = Out::default();
        let (mut back, mut chosen) = (false, None);
        let here = status.scan.project.clone().unwrap_or_default();
        left_card(ui, bounds, ["bring", "Bring a scan in", "add"], sizes, |ui| {
            back = back_button(ui);
            section(ui, "Project of EXStar");
            if list_row(ui, "Its frames, as a scan\u{2026}", "", "").clicked() {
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
    fn says_what_became_of_the_mesh() {
        let of = |scan: Value| mesh(&Status::read(&json!({ "scan": scan })));
        assert!(!of(json!({ "frames": 12 })).2);
        let made = |current: bool| json!({ "frames": 12, "mesh": { "settings": {}, "detail_mm": 0.5, "corners": 7, "triangles": 1_234_567, "current": current, "shown": current, "apart_mm": { "half": 0, "most": 0, "worst": 0 } } });
        assert_eq!(of(made(true)).0, "Mesh");
        assert_eq!(of(made(false)).1, "The scan has changed since this mesh was made");
    }

    #[test]
    fn reads_what_the_program_lists() {
        let v = json!({ "open": "Bike", "projects": [{ "name": "Bike", "title": "My bike", "scans": [{ "name": "Bike/2027-01-02 10-00-00", "title": null, "bytes": 3e8, "copy_of": "2027-01-02 10-00-00" }, { "name": "Bike/b", "title": "Left side", "bytes": 1 }] }], "scans": [] });
        let list = List::read(&v);
        let titles: Vec<String> = list.projects[0].scans.iter().map(Scan::title).collect();
        assert_eq!((list.projects[0].title.as_str(), titles), ("My bike", vec!["2 Jan 2027, 10:00".to_string(), "Left side".into()]));
        assert!(List::read(&Value::Null) == List::default());
    }
}
