//! Working on the mesh that was made: the card with its tools, what they send to the program,
//! and what is chosen, drawn over the model.

use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::{vec2, Rect, Sense, Ui};
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, Segments, StatusTone};

use crate::camera::{add, length, V3};
use crate::scene::{checked, watched};
use crate::status::count;
use crate::sketch::Outline;
use crate::view::Tool;
use crate::Host;

const TOOLS: [(Tool, &str); 4] = [(Tool::Brush, "Brush"), (Tool::Lasso, "Outline"), (Tool::Area, "Area"), (Tool::Piece, "Piece")];
/// How the program begins when it says that an edit was stopped.
pub const STOPPED: &str = "Stopped";
/// So many points of a stroke go to the program at once at most.
const AT_ONCE: usize = 2000;

/// What the program tells about the editing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    /// Counts the changes of what is chosen.
    pub version: u64,
    pub chosen: u64,
    pub area: f64,
    /// Edits that hold, and those that can be done again.
    pub done: u64,
    pub undone: u64,
    pub undo: Option<String>,
    pub redo: Option<String>,
    pub busy: bool,
    /// What is being done, when it takes a while, and the share that is done.
    pub long: Option<(String, f64)>,
    /// What one should know about the last edit, and a number that tells it from others.
    pub note: Option<(u64, String)>,
    /// What is wrong with the mesh, when that was asked for.
    pub problems: Option<Problems>,
    /// Whether it can be printed, when that was looked at.
    pub print: Option<crate::dfm::Print>,
    /// The ways of printing the program knows.
    pub processes: Vec<crate::dfm::Process>,
    /// The thinnest wall and where the scale ends, while the walls are shown as colours.
    pub walls: Option<[f64; 2]>,
}

/// How many holes, bad spots and loose bits there are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Problems {
    /// Counts the changes.
    pub version: u64,
    pub count: [u64; 3],
}

/// The small pieces of the points that are marked now.
#[derive(Clone, Debug, PartialEq)]
pub struct Stray {
    /// Counts the searches.
    pub version: u64,
    /// Noise, and not pieces that lie apart.
    pub noise: bool,
    /// Pieces under this size, or noise that sticks out by more, in mm.
    pub under: f64,
    pub pieces: u64,
    pub points: u64,
}

impl Stray {
    pub fn read(v: &Value) -> Option<Self> {
        let number = |k: &str| v[k].as_u64().unwrap_or(0);
        v.is_object().then(|| Stray { version: number("version"), noise: v["what"] == "noise", under: v["mm"].as_f64().unwrap_or(0.0), pieces: number("pieces"), points: number("points") })
    }

    fn said(&self) -> String {
        let some = |n: u64, one: &str, more: &str| if n == 1 { format!("1 {one}") } else { format!("{} {more}", count(n)) };
        match self.pieces {
            0 if self.noise => "No noise found.".into(),
            _ if self.noise => format!("Noise: {}.", some(self.points, "point", "points")),
            0 => "No small pieces lie apart.".into(),
            n => format!("{}, {}.", some(n, "small piece", "small pieces"), some(self.points, "point", "points")),
        }
    }

    /// The middle of each and how large it is.
    pub fn places(v: &Value) -> Vec<(V3, f64)> {
        let one = |v: &Value| {
            let at = v["at"].as_array()?;
            Some(([at.first()?.as_f64()?, at.get(1)?.as_f64()?, at.get(2)?.as_f64()?], v["mm"].as_f64()?))
        };
        v.as_array().into_iter().flatten().filter_map(one).collect()
    }
}

/// How small the pieces of the points are that are looked for, or how far noise sticks out, what
/// was found, and its deletion.
pub fn clean(ui: &mut Ui, tools: &mut Tools, found: Option<&Stray>) {
    let noise = found.is_some_and(|f| f.noise);
    let field = if noise {
        let tip = "Points that stick out of the surface around them by more than this and were seen little";
        ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Sticks out over", |ui| ui_kit::number_field(ui, &mut tools.noise, 0.05..=10.0, 0.05, " mm")))
    } else {
        let tip = "Pieces of the points that lie apart from the rest and are smaller than this";
        ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Small is under", |ui| ui_kit::number_field(ui, &mut tools.small, 0.1..=1000.0, 0.5, " mm")))
    };
    let Some(found) = found else { return };
    // They are looked for anew once another size was chosen.
    if (if noise { tools.noise } else { tools.small }) != tools.asked && !field.dragged() && !field.has_focus() {
        if noise { tools.find_noise(found.under) } else { tools.find_stray() }
    }
    ui_kit::status_line(ui, &found.said(), StatusTone::Dim);
    match pair(ui, [("unstray", "Hide marks", true, Button::Normal, ""), ("delete stray", "Delete", found.pieces > 0, Button::Primary, "Deletes what is marked. Undo Cut brings it back")]) {
        Some(0) => tools.hide_stray(),
        Some(_) => tools.ask("/stray/delete", json!({}), 0),
        None => {}
    }
}

/// One of them, to be marked on the mesh.
pub struct Flaw {
    pub id: u64,
    pub kind: Kind,
    pub at: V3,
    pub mm: f64,
    /// Repairing it did not work.
    pub failed: bool,
    why: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Hole,
    Bad,
    Loose,
}

/// So many of them are marked at most, the largest of each kind first.
const MARKED: usize = 400;

impl Flaw {
    pub fn list(v: &Value) -> Vec<Flaw> {
        let one = |v: &Value| {
            let kind = match v["what"].as_str()? {
                "hole" => Kind::Hole,
                "bad" => Kind::Bad,
                _ => Kind::Loose,
            };
            let at = v["at"].as_array()?;
            Some(Flaw {
                id: v["id"].as_u64()?,
                kind,
                at: [at.first()?.as_f64()?, at.get(1)?.as_f64()?, at.get(2)?.as_f64()?],
                mm: v["mm"].as_f64()?,
                failed: v["failed"] == true,
                why: v["why"].as_str().unwrap_or_default().into(),
            })
        };
        let all: Vec<Flaw> = v["list"].as_array().into_iter().flatten().filter_map(one).collect();
        let mut left = [MARKED; 3];
        all.into_iter().filter(|f| { let l = &mut left[f.kind as usize]; *l = l.saturating_sub(1); *l > 0 }).collect()
    }

    /// What it is and what a press on its mark does.
    pub fn tip(&self) -> String {
        let (what, press) = match (self.kind, &self.why[..]) {
            (Kind::Hole, _) => (format!("Hole, {:.0} mm around", self.mm), "fill it"),
            (Kind::Loose, _) => (format!("Loose bit, {:.1} mm across", self.mm), "take it away"),
            (_, "thin") => ("Triangle as thin as a needle".into(), "repair it"),
            (_, "flipped") => ("Triangles that face the wrong way".into(), "repair it"),
            (_, "folded") => ("Triangles that lie on each other".into(), "repair it"),
            (_, "crossing") => ("Surface that runs through itself".into(), "repair it"),
            _ => ("More than two triangles at one edge".into(), "repair it"),
        };
        if self.failed { format!("{what}. Repairing it did not work; choose the place and press Erase and fill") } else { format!("{what}. Press to {press}") }
    }
}

impl Edit {
    pub fn read(v: &Value) -> Option<Self> {
        let (number, name) = (|k: &str| v[k].as_u64().unwrap_or(0), |k: &str| v[k].as_str().map(str::to_string));
        v.is_object().then(|| Edit {
            version: number("version"),
            chosen: number("chosen"),
            area: v["chosen_mm2"].as_f64().unwrap_or(0.0),
            done: number("done"),
            undone: number("undone"),
            undo: name("undo"),
            redo: name("redo"),
            busy: v["busy"] == true,
            note: v["note"]["text"].as_str().map(|text| (v["note"]["version"].as_u64().unwrap_or(0), text.into())),
            long: v["long"]["what"].as_str().map(|what| (what.into(), v["long"]["share"].as_f64().unwrap_or(0.0))),
            print: crate::dfm::Print::read(&v["print"]),
            processes: crate::dfm::Process::list(&v["processes"]),
            walls: v["walls"]["wall_mm"].as_f64().zip(v["walls"]["up_to_mm"].as_f64()).map(|(a, b)| [a, b]),
            problems: v["problems"].is_object().then(|| Problems { version: v["problems"]["version"].as_u64().unwrap_or(0), count: ["holes", "bad", "loose"].map(|k| v["problems"][k].as_u64().unwrap_or(0)) }),
        })
    }
}

/// Something for the program to do with the mesh.
struct Ask {
    path: &'static str,
    body: Value,
    /// Which stroke of the brush it is a part of; 0 for anything else.
    stroke: u64,
}

impl Ask {
    /// Takes in what comes right after it, if both are one stroke.
    fn join(&mut self, next: &mut Ask) -> bool {
        let points = |a: &Ask| a.body["points"].as_array().map_or(0, Vec::len);
        if self.stroke == 0 || self.stroke != next.stroke || points(self) + points(next) > AT_ONCE {
            return false;
        }
        if let (Some(all), Some(more)) = (self.body["points"].as_array_mut(), next.body["points"].as_array_mut()) {
            // The next part begins where this one ended.
            if all.last() != more.first() {
                return false;
            }
            all.extend(more.drain(1..));
        }
        true
    }
}

/// What was set on the card, and the way to the program. An edit can take a second, which the
/// window must not wait for.
pub struct Tools {
    pub tool: Tool,
    pub radius: f64,
    through: bool,
    /// The same for an outline, which takes all that is inside unless told otherwise: whoever draws
    /// round something means all of it, also its back.
    through_outline: bool,
    degrees: f64,
    out: Sender<Ask>,
    /// Why something did not work.
    pub refused: Receiver<String>,
    strokes: u64,
    last: Option<V3>,
    /// Pieces smaller than this across are stray bits.
    small: f64,
    /// Points that stick out further are noise; 0 until it was looked for.
    noise: f64,
    /// The size small pieces of the points were looked for with last.
    asked: f64,
    /// Which way new surface goes.
    follow: usize,
    /// Holes up to this long around are filled with all others.
    most: f64,
    /// How wide a bridge is, and where it begins.
    wide: f64,
    pub begun: Option<V3>,
    pub rework: crate::rework::Rework,
    pub split: crate::split::Split,
    /// What the brush does, as in `BRUSH`, and how far it pushes.
    pub brush: usize,
    push: f64,
    /// Where it went in this stroke, when it does more than choose.
    went: Vec<Vec<V3>>,
    /// What the brush did when it was put down, until it is lifted.
    down: Option<usize>,
    /// What an area ends at, as in `AREA`, and the numbers for the last two.
    area: usize,
    bend: f64,
    colour: f64,
}

/// What the brush does: the program's name and ours.
const BRUSH: [(&str, &str); 4] = [("choose", "Choose"), ("smooth", "Smooth"), ("flatten", "Flatten"), ("push", "Push")];
/// How far an area goes.
const AREA: [(&str, &str); 3] = [("flat", "Flat"), ("smooth", "To an edge"), ("color", "One colour")];

/// How new surface goes: the program's name and ours.
const FOLLOW: [(&str, &str); 3] = [("curve", "Curve"), ("slope", "Slope"), ("flat", "Flat")];

impl Tools {
    pub fn new(host: Arc<dyn Host>, ctx: egui::Context) -> Self {
        let split = crate::split::Split::new(host.clone(), ctx.clone());
        let (out, asked) = channel::<Ask>();
        let (back, refused) = channel();
        std::thread::spawn(move || {
            let mut next = None;
            while let Some(mut ask) = next.take().or_else(|| asked.recv().ok()) {
                // While the program was busy, the brush went on.
                while let Ok(mut more) = asked.try_recv() {
                    if !ask.join(&mut more) {
                        next = Some(more);
                        break;
                    }
                }
                // If the program fails there, the tools go on working.
                let sent = catch_unwind(AssertUnwindSafe(|| host.send(ask.path, "", ask.body.to_string().as_bytes())));
                if let Err(why) = sent.unwrap_or_else(|_| Err("Something went wrong in the program. The mesh is as it was before".into())) {
                    if why.starts_with(STOPPED) {
                        // And all that was pressed while it went on.
                        next = None;
                        while asked.try_recv().is_ok() {}
                    }
                    if back.send(why).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
        });
        Tools { tool: Tool::Brush, radius: 5.0, through: false, through_outline: true, degrees: 15.0, out, refused, strokes: 0, last: None, small: 5.0, noise: 0.0, asked: 0.0, follow: 0, most: 100.0, wide: 3.0, begun: None, rework: Default::default(), split, brush: 0, push: 0.5, went: Vec::new(), down: None, area: 0, bend: 8.0, colour: 10.0 }
    }

    /// Marks small pieces of the points no longer.
    pub fn hide_stray(&self) {
        self.ask("/stray", json!({ "hide": true }), 0);
    }

    pub fn find_stray(&mut self) {
        self.asked = self.small;
        self.ask("/stray", json!({ "mm": self.small }), 0);
    }

    /// `usual` is where the limit begins.
    pub fn find_noise(&mut self, usual: f64) {
        if self.noise == 0.0 {
            self.noise = usual;
        }
        self.asked = self.noise;
        self.ask("/stray", json!({ "what": "noise", "mm": self.noise }), 0);
    }

    pub(crate) fn ask(&self, path: &'static str, body: Value, stroke: u64) {
        let _unused = self.out.send(Ask { path, body, stroke });
    }

    pub fn send(&self, press: Press) {
        match press {
            Press::Change(to) => self.ask("/edit/change", json!({ "to": to }), 0),
            Press::Delete => self.ask("/edit/delete", json!({}), 0),
            Press::Erase => self.ask("/edit/erase", json!({ "follow": self.way() }), 0),
            Press::Stray => self.ask("/edit/stray", json!({ "mm": self.small }), 0),
            Press::Find(marks) => self.ask("/edit/problems", json!({ "marks": marks, "most": 0 }), 0),
            Press::Repair => self.ask("/edit/repair", json!({ "what": "all", "most_mm": self.most, "follow": self.way() }), 0),
            Press::Undo => self.ask("/edit/undo", json!({}), 0),
            Press::Redo => self.ask("/edit/redo", json!({}), 0),
            Press::Rework((path, body)) => self.ask(path, body, 0),
            // The window does that.
            Press::SavePart => {}
        }
    }

    fn way(&self) -> &'static str {
        FOLLOW[self.follow.min(2)].0
    }

    /// Repairs one that was pressed.
    pub fn repair(&self, id: u64) {
        self.ask("/edit/repair", json!({ "ids": [id], "follow": self.way() }), 0);
    }

    /// Chooses along what the brush went over since the last time. None is where there was
    /// nothing under it. `begins`: a new stroke.
    pub fn paint(&mut self, went: &[Option<V3>], begins: bool, away: bool) {
        if begins {
            (self.strokes, self.last) = (self.strokes + 1, None);
            self.went.clear();
            self.down = Some(self.brush);
        }
        let how = if away { "remove" } else { "add" };
        for line in lines(self.last, went, self.radius) {
            if self.down.is_some_and(|does| does > 0) {
                match self.went.last_mut().filter(|w| w.last() == line.first()) {
                    Some(w) => w.extend(&line[1..]),
                    None => self.went.push(line),
                }
                continue;
            }
            self.ask("/edit/select", json!({ "by": "near", "how": how, "points": line, "radius_mm": self.radius, "through": self.through }), self.strokes);
        }
        if let Some(last) = went.last() {
            self.last = *last;
        }
    }

    /// The brush was lifted: what it went over is worked on as one edit.
    pub fn brushed(&mut self, away: bool) {
        let (went, does) = (std::mem::take(&mut self.went), self.down.take());
        let Some(does) = does.filter(|d| *d > 0 && !went.is_empty()) else { return };
        // Closer together than it takes to go along, and only as many as one message may hold.
        let mut step = self.radius / 8.0;
        let mut lines: Vec<Vec<V3>> = went.iter().map(|l| thinned(l, step)).collect();
        while lines.iter().map(Vec::len).sum::<usize>() > 4000 && step < self.radius {
            step *= 1.5;
            lines = went.iter().map(|l| thinned(l, step)).collect();
        }
        lines.truncate(1000);
        let mut body = json!({ "does": BRUSH[does.min(3)].0, "lines": lines, "radius_mm": self.radius });
        if does == 3 {
            body["mm"] = json!(if away { -self.push } else { self.push });
        }
        self.ask("/edit/brush", body, 0);
    }

    /// The brush was put away before it was lifted, or there is another mesh now.
    pub fn forget(&mut self) {
        (self.down, self.last) = (None, None);
        self.went.clear();
    }

    pub fn round(&self, outline: &Outline, version: Option<u64>, away: bool) {
        let corners: Vec<&[f64]> = outline.points.chunks_exact(2).collect();
        let how = if away { "remove" } else { "add" };
        self.ask("/edit/select", json!({ "by": "outline", "how": how, "view": outline.view, "outline": corners, "version": version, "through": self.through_outline }), 0);
    }

    pub fn press(&mut self, tool: Tool, at: V3, away: bool) {
        if tool == Tool::Bridge {
            match self.begun.take() {
                Some(from) => self.ask("/edit/bridge", json!({ "from": from, "to": at, "width_mm": self.wide }), 0),
                None => self.begun = Some(at),
            }
            return;
        }
        let mut body = json!({ "by": if self.tool == Tool::Piece { "piece" } else { AREA[self.area.min(2)].0 }, "how": if away { "remove" } else { "add" }, "points": [at] });
        if self.tool == Tool::Area {
            match self.area {
                0 => body["degrees"] = json!(self.degrees),
                1 => body["degrees"] = json!(self.bend),
                _ => body["tolerance"] = json!(self.colour),
            }
        }
        self.ask("/edit/select", body, 0);
    }

    pub fn wider(&mut self, by: f64) {
        self.radius = ((self.radius * by * 10.0).round() / 10.0).clamp(0.2, 200.0);
    }
}

/// Leaves out points closer than this to the one before, and never the last.
fn thinned(line: &[V3], step: f64) -> Vec<V3> {
    let mut all: Vec<V3> = Vec::new();
    for (i, p) in line.iter().enumerate() {
        if i + 1 == line.len() || all.last().is_none_or(|l| length(add(*p, *l, -1.0)) >= step) {
            all.push(*p);
        }
    }
    all
}

/// The lines that were painted: it goes on from the last point, and ends where there was nothing
/// under the brush or where it jumped to something farther away.
fn lines(last: Option<V3>, went: &[Option<V3>], radius: f64) -> Vec<Vec<V3>> {
    let mut all: Vec<Vec<V3>> = Vec::new();
    let (mut before, mut open) = (last, false);
    for at in went {
        if let Some(at) = *at {
            match before.filter(|b| length(add(at, *b, -1.0)) <= (radius * 4.0).max(15.0)) {
                Some(_) if open => all.last_mut().unwrap().push(at),
                Some(b) => all.push(vec![b, at]),
                None => all.push(vec![at]),
            }
        }
        (before, open) = (*at, at.is_some());
    }
    all
}

pub enum Press {
    /// What becomes of what is chosen.
    Change(&'static str),
    Delete,
    Erase,
    Stray,
    /// Looks for problems and marks them, or no longer.
    Find(bool),
    Repair,
    Undo,
    Redo,
    /// One of the tools in `rework`.
    Rework(crate::rework::Ask),
    /// Saves what is chosen as a file of its own, which the window asks the place of.
    SavePart,
}

/// Two buttons beside each other: id, label, whether it can be pressed, its kind and its tip.
pub fn pair(ui: &mut Ui, both: [(&str, &str, bool, Button, &str); 2]) -> Option<usize> {
    let gap = Tokens::get().space_6;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let wide = (rect.width() - gap) / 2.0;
    // In a place of their own, or each of them would move what comes next further down.
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let mut pressed = None;
    for (k, (id, label, on, kind, tip)) in both.into_iter().enumerate() {
        let place = Rect::from_min_size(rect.min + vec2(k as f32 * (wide + gap), 0.0), vec2(wide, rect.height()));
        let button = ui.add_enabled_ui(on, |ui| ui_kit::button_at(ui, id, place, label, kind)).inner;
        if button.backing_on_hover_text(tip).clicked() {
            pressed = Some(k);
        }
    }
    pressed
}

fn area(mm2: f64) -> String {
    if mm2 < 1000.0 { format!("{mm2:.0} mm²") } else { format!("{:.1} cm²", mm2 / 100.0) }
}

/// Shows the card. `tool` is the one in hand.
pub fn panel(ui: &mut Ui, tools: &mut Tools, edit: &Edit, tool: &mut Option<Tool>) -> Option<Press> {
    let t = Tokens::get();
    let mut press = None;
    ui_kit::section_heading(ui, "Choose with");
    let mut at = TOOLS.iter().position(|x| Some(x.0) == *tool).unwrap_or(usize::MAX);
    if ui_kit::segmented(ui, &mut at, &TOOLS.map(|x| x.1), Segments::default()) && let Some(x) = TOOLS.get(at) {
        (tools.tool, *tool) = (x.0, Some(x.0));
    }
    ui_kit::status_line(ui, match tools.tool {
        Tool::Brush if tools.brush == 3 => "Paint over the mesh. It moves out when you let go, or in while you hold Ctrl.",
        Tool::Brush if tools.brush > 0 => "Paint over the mesh. It changes when you let go.",
        Tool::Brush => "Paint over the mesh. Hold Ctrl to take away from what is chosen.",
        Tool::Lasso => "Draw around what you want. Hold Ctrl to take it away from what is chosen.",
        Tool::Area if tools.area == 1 => "Press a place to choose all up to where the surface turns sharply. Hold Ctrl to take it away.",
        Tool::Area if tools.area == 2 => "Press a place to choose what has its colour. Hold Ctrl to take it away.",
        Tool::Area => "Press a flat place to choose all of it. Hold Ctrl to take it away.",
        _ => "Press a loose piece to choose all of it. Hold Ctrl to take it away.",
    }, StatusTone::Dim);
    match tools.tool {
        Tool::Brush => {
            ui_kit::row(ui, "It does", |ui| ui_kit::segmented(ui, &mut tools.brush, &BRUSH.map(|b| b.1), Segments::default()));
            if tools.brush == 3 {
                let tip = "How far the surface moves in the middle of the brush. Its edge stays";
                ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Push by", |ui| ui_kit::number_field(ui, &mut tools.push, 0.05..=50.0, 0.1, " mm")));
            }
            let tip = "How far the brush reaches around the pointer. The keys [ and ] change it too";
            ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Radius", |ui| ui_kit::number_field(ui, &mut tools.radius, 0.2..=200.0, 0.5, " mm")));
        }
        Tool::Area => {
            ui_kit::row(ui, "What is", |ui| ui_kit::segmented(ui, &mut tools.area, &AREA.map(|a| a.1), Segments::default()));
            let (tip, of, most, unit) = match tools.area {
                0 => ("How much the surface may turn away from the place you press", &mut tools.degrees, 90.0, "°"),
                1 => ("It ends where the surface turns by more than this from one triangle to the next", &mut tools.bend, 90.0, "°"),
                _ => ("How much the colour may differ from the place you press", &mut tools.colour, 100.0, " %"),
            };
            ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Up to", |ui| ui_kit::number_field(ui, of, 1.0..=most, 1.0, unit)));
        }
        _ => {}
    }
    if tools.tool == Tool::Lasso || tools.tool == Tool::Brush && tools.brush == 0 {
        let through = if tools.tool == Tool::Lasso { &mut tools.through_outline } else { &mut tools.through };
        ui_kit::checkbox(ui, "Right through", through).backing_on_hover_text("Also what is behind. Otherwise only what you see");
    }
    ui.add_space(t.space_6);
    ui_kit::section_heading(ui, "Chosen");
    let some = edit.chosen > 0;
    ui_kit::status_line(ui, &if some { format!("{} triangles, {}", count(edit.chosen), area(edit.area)) } else { "Nothing yet".into() }, StatusTone::Dim);
    let rows: [[(&str, &str, bool, &str); 2]; 4] = [
        [("grow", "More", some, "One row of triangles more all around"), ("shrink", "Less", some, "One row of triangles less all around")],
        [("piece", "Whole piece", some, "All of each piece that something is chosen of"), ("invert", "The others", true, "All that is not chosen now, in place of what is")],
        [("clear", "None", some, "Nothing is chosen any more"), ("delete", "Delete", some, "Takes what is chosen out of the mesh, which leaves a hole (Del)")],
        [("stray", "Small pieces", true, "Chooses all loose pieces smaller than this, to look at before you delete them"), ("erase", "Erase and fill", some, "Takes what is chosen away and lets the surface around it go on there: for a bump, a sticker or a scar")],
    ];
    // Close together, as they are one set.
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = t.space_6;
        for row in rows {
            let strong = |id: &str| if id == "erase" { Button::Primary } else { Button::Normal };
            if let Some(k) = pair(ui, row.map(|(id, label, on, tip)| (id, label, on, strong(id), tip))) {
                press = Some(match row[k].0 {
                    "delete" => Press::Delete,
                    "erase" => Press::Erase,
                    "stray" => Press::Stray,
                    to => Press::Change(to),
                });
            }
        }
    });
    ui_kit::row(ui, "Small is under", |ui| ui_kit::number_field(ui, &mut tools.small, 0.1..=1000.0, 0.5, " mm"));
    ui.add_space(t.space_6);
    if let Some(ask) = tools.rework.panel(ui, edit) {
        press = Some(Press::Rework(ask));
    }
    ui.add_space(t.space_6);
    press = match tools.split.panel(ui, edit) {
        Some(crate::split::Press::Choose(at)) => Some(Press::Rework(("/edit/select", json!({ "by": "piece", "points": [at] })))),
        Some(crate::split::Press::Save) => Some(Press::SavePart),
        Some(crate::split::Press::Keep) => Some(Press::Rework(("/edit/keep", json!({})))),
        None => press,
    };
    ui.add_space(t.space_6);
    let repair = ui.cursor().top();
    ui_kit::section_heading(ui, "Repair");
    let tip = "Where a hole is closed: on with the curve of the surface around it, on with its slope, or straight across";
    ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Fill along", |ui| ui_kit::segmented(ui, &mut tools.follow, &FOLLOW.map(|f| f.1), Segments::default())));
    if let Some(found) = &edit.problems {
        ui_kit::status_line(ui, &found.said(), StatusTone::Dim);
        if found.count != [0; 3] {
            let tip = "Longer holes stay open, as they may be where the scan ends. Press the mark of one to fill it all the same";
            ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Holes up to", |ui| ui_kit::number_field(ui, &mut tools.most, 1.0..=10_000.0, 5.0, " mm")));
        }
        match pair(ui, [("unfind", "Hide marks", true, Button::Normal, ""), ("repair", "Repair marked", found.count != [0; 3], Button::Primary, "Fills the holes, makes bad spots anew and takes loose bits away, as one step")]) {
            Some(0) => press = Some(Press::Find(false)),
            Some(_) => press = Some(Press::Repair),
            None => {}
        }
    }
    let bridging = *tool == Some(Tool::Bridge);
    let find = ("find", "Find problems", edit.problems.is_none(), Button::Normal, "Marks every hole, bad spot and loose bit on the mesh");
    let bridge = ("bridge", if bridging { "No bridge" } else { "Bridge" }, true, Button::Normal, "Lays a strip across a long hole, which leaves two smaller ones");
    match pair(ui, [find, bridge]) {
        Some(0) => press = Some(Press::Find(true)),
        Some(_) => (*tool, tools.begun) = (Some(if bridging { tools.tool } else { Tool::Bridge }), None),
        None => {}
    }
    if bridging {
        ui_kit::status_line(ui, if tools.begun.is_some() { "Now press the edge on the other side of the hole." } else { "Press the mesh at the edge of a hole." }, StatusTone::Dim);
        ui_kit::row(ui, "Width", |ui| ui_kit::number_field(ui, &mut tools.wide, 0.2..=200.0, 0.5, " mm"));
    }
    // Both begin in the ribbon, too. What is said of them stands far down, so it is brought into sight.
    let (now, key) = ([edit.problems.is_some(), bridging], ui.scope_id().with("repair"));
    let before = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or(key, now), now));
    if (0..2).any(|k| now[k] && !before[k]) {
        ui.scroll_to_rect(ui.min_rect().with_min_y(repair), None);
    }
    ui.add_space(t.space_6);
    ui_kit::section_heading(ui, "Edits");
    let said = |name: &Option<String>, what: &str, keys: &str| name.as_ref().map_or(format!("Nothing to {what} ({keys})"), |n| format!("{n} ({keys})"));
    let (back, again) = (said(&edit.undo, "take back", "Ctrl+Z"), said(&edit.redo, "do again", "Ctrl+Y"));
    match pair(ui, [("mesh undo", "Undo", edit.done > 0, Button::Normal, &back), ("mesh redo", "Redo", edit.undone > 0, Button::Normal, &again)]) {
        Some(0) => press = Some(Press::Undo),
        Some(_) => press = Some(Press::Redo),
        None => {}
    }
    let kept = match edit.done {
        0 => "The mesh is as it was made.".into(),
        1 => "1 edit, kept with the scan.".into(),
        n => format!("{n} edits, kept with the scan."),
    };
    ui_kit::status_line(ui, if edit.busy { "Working…" } else { &kept }, StatusTone::Dim);
    if let Some((_, note)) = edit.note.as_ref().filter(|_| !edit.busy) {
        ui_kit::status_line(ui, note, StatusTone::Dim);
    }
    press
}

impl Problems {
    fn said(&self) -> String {
        let names = [["hole", "holes"], ["bad spot", "bad spots"], ["loose bit", "loose bits"]];
        let all: Vec<String> = self.count.iter().zip(names).filter(|c| *c.0 > 0).map(|(n, name)| format!("{} {}", count(*n), name[usize::from(*n != 1)])).collect();
        match &all[..] {
            [] => "Nothing is wrong with the mesh.".into(),
            [one] => format!("{one}. Press a mark to repair it."),
            [a, b] => format!("{a} and {b}. Press a mark to repair it."),
            [a, b, c, ..] => format!("{a}, {b} and {c}. Press a mark to repair it."),
        }
    }
}

/// Asks whether the edits may go. Some(true) if they may.
pub fn losing(ui: &mut Ui, done: u64, unread: Option<&str>) -> Option<bool> {
    let many = if done == 1 { "that edit".into() } else { format!("those {done} edits") };
    let (text, again) = match unread {
        Some(why) => (format!("{why}. Opening the scan again may help. If the mesh is made anyway, your edits are lost."), "Make it anyway"),
        None => (format!("You edited this mesh. If it is made again, {many} will be lost."), "Make it again"),
    };
    crate::themes::status_line(ui, &text, StatusTone::Warning);
    ui.add_space(Tokens::get().space_6);
    pair(ui, [("keep edits", "Keep the edits", true, Button::Primary, ""), ("lose edits", again, true, Button::DangerOutlined, "")]).map(|k| k == 1)
}

/// What is chosen, in the card's memory.
pub struct Picked {
    pub version: u64,
    epoch: u64,
    patches: BTreeMap<u32, Arc<Lit>>,
}

/// What is chosen in one part of the model.
pub struct Lit {
    of: u64,
    stamp: u64,
    pub data: wgpu::Buffer,
    /// Numbers of corners in it.
    pub count: u32,
}

impl Picked {
    /// What to draw over a part, if it is this very one that it was chosen on.
    pub fn of(&self, epoch: u64, key: u32, stamp: u64) -> Option<&Lit> {
        self.patches.get(&key).filter(|p| self.epoch == epoch && p.of == stamp).map(|p| &**p)
    }

    fn take(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, chosen: &dyn crate::Chosen) -> Result<(), String> {
        let scopes = watched(device);
        let mut patches = BTreeMap::new();
        for patch in chosen.patches().into_iter().filter(|p| !p.triangles.is_empty()) {
            if let Some(same) = self.patches.get(&patch.key).filter(|p| p.stamp == patch.stamp) {
                patches.insert(patch.key, same.clone());
                continue;
            }
            let mut data = bytemuck::cast_slice::<_, u8>(patch.triangles).to_vec();
            // The card takes four bytes at a time.
            data.resize(data.len().next_multiple_of(4), 0);
            let usage = wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST;
            let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("chosen"), size: data.len() as u64, usage, mapped_at_creation: false });
            queue.write_buffer(&buffer, 0, &data);
            patches.insert(patch.key, Arc::new(Lit { of: patch.of, stamp: patch.stamp, data: buffer, count: patch.triangles.len() as u32 * 3 }));
        }
        queue.submit([]);
        checked(scopes)?;
        *self = Picked { version: chosen.version(), epoch: chosen.epoch(), patches };
        Ok(())
    }
}

/// Copies what is chosen to the graphics card whenever it is asked to. None when there is no
/// mesh to choose on.
pub type Loaded = Option<Result<Picked, String>>;

pub fn loader(host: Arc<dyn Host>, ctx: egui::Context, device: wgpu::Device, queue: wgpu::Queue) -> (Sender<()>, Receiver<Loaded>) {
    let (ask, asked) = channel();
    let (out, loaded) = channel();
    std::thread::spawn(move || {
        let none = || Picked { version: 0, epoch: 0, patches: BTreeMap::new() };
        let mut kept = none();
        while asked.recv().is_ok() {
            let picked = host.chosen().map(|chosen| {
                kept.take(&device, &queue, &*chosen)?;
                Ok(Picked { patches: kept.patches.clone(), ..kept })
            });
            if picked.is_none() {
                kept = none();
            }
            if out.send(picked).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    });
    (ask, loaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stroke_breaks_where_nothing_is_under_it() {
        let p = |x: f64| Some([x, 0.0, 0.0]);
        assert_eq!(lines(None, &[p(0.0), p(1.0), p(2.0)], 5.0), [vec![[0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]]]);
        // It goes on from before.
        assert_eq!(lines(p(0.0), &[p(1.0)], 5.0), [vec![[0.0; 3], [1.0, 0.0, 0.0]]]);
        // Not over a gap, nor to something far behind.
        let all = lines(p(0.0), &[None, p(3.0), p(4.0), p(80.0), p(81.0)], 5.0);
        assert_eq!(all.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2]);
        assert_eq!((all[0][0][0], all[1][0][0]), (3.0, 80.0));
        assert!(lines(p(0.0), &[None], 5.0).is_empty());
    }

    #[test]
    fn small_pieces_are_read_and_told() {
        let of = |pieces, points| Stray::read(&json!({ "version": 3, "mm": 5.0, "pieces": pieces, "points": points })).unwrap().said();
        assert_eq!((of(0, 0), of(1, 1)), ("No small pieces lie apart.".into(), "1 small piece, 1 point.".into()));
        assert_eq!(of(12, 9310), format!("12 small pieces, {} points.", count(9310)));
        let noise = |points: u64| Stray::read(&json!({ "version": 3, "what": "noise", "mm": 0.5, "pieces": points.min(3), "points": points })).unwrap().said();
        assert_eq!((noise(0), noise(1), noise(20)), ("No noise found.".into(), "Noise: 1 point.".into(), "Noise: 20 points.".into()));
        assert!(Stray::read(&json!(null)).is_none());
        assert_eq!(Stray::places(&json!([{ "at": [1, 2, 3], "mm": 1.5, "points": 9 }, { "at": [1] }])), [([1.0, 2.0, 3.0], 1.5)]);
    }

    #[test]
    fn problems_are_read_and_told() {
        let edit = Edit::read(&json!({ "problems": { "version": 7, "holes": 1, "bad": 0, "loose": 1200 } })).unwrap();
        assert_eq!(edit.problems.as_ref().unwrap().said(), format!("1 hole and {} loose bits. Press a mark to repair it.", count(1200)));
        assert_eq!(Problems::default().said(), "Nothing is wrong with the mesh.");
        assert!(Edit::read(&json!({ "problems": null })).unwrap().problems.is_none());
        assert_eq!(Edit::read(&json!({ "long": { "what": "Repairing", "share": 0.5 } })).unwrap().long, Some(("Repairing".into(), 0.5)));
        let all = Flaw::list(&json!({ "list": [{ "id": 3, "what": "hole", "why": "open", "at": [1, 2, 3], "mm": 20.4, "failed": false }, { "id": 4, "what": "bad", "why": "flipped", "at": [1, 2, 3], "mm": 1, "failed": true }] }));
        assert_eq!((all.len(), all[0].at, &all[0].tip()[..]), (2, [1.0, 2.0, 3.0], "Hole, 20 mm around. Press to fill it"));
        assert!(all[1].tip().contains("did not work"));
        assert!(Flaw::list(&Value::Null).is_empty());
    }

    #[test]
    fn only_parts_of_one_stroke_are_joined() {
        let ask = |stroke, from: i32, to: i32| Ask { path: "/edit/select", body: json!({ "points": (from..=to).collect::<Vec<_>>() }), stroke };
        let mut first = ask(1, 0, 3);
        assert!(first.join(&mut ask(1, 3, 5)));
        assert_eq!(first.body["points"], json!([0, 1, 2, 3, 4, 5]));
        assert!(!first.join(&mut ask(1, 7, 9)) && !first.join(&mut ask(2, 5, 6)));
        assert!(!ask(0, 0, 1).join(&mut ask(0, 1, 2)) && !first.join(&mut ask(1, 5, 3000)));
        assert_eq!(first.body["points"].as_array().unwrap().len(), 6);
    }

    #[test]
    fn a_stroke_keeps_its_ends_when_it_is_thinned() {
        let line: Vec<V3> = (0..=20).map(|i| [f64::from(i) * 0.1, 0.0, 0.0]).collect();
        let thin = thinned(&line, 0.95);
        assert!(thin.len() == 3 && thin[0] == line[0] && thin[2] == line[20], "{thin:?}");
        assert_eq!(thinned(&line[..1], 1.0), line[..1]);
    }
}
