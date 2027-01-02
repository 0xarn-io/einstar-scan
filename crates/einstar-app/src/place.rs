//! The card that moves and turns the scan, by the handle in the 3D view or by numbers, and the one
//! that says where its zero point and its axes lie.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::{Event, Key, Ui};
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, Button, Segments, StatusTone};

use crate::camera::{multiply, place, undone, M4, V3};
use crate::edit::pair;
use crate::gizmo::{self, Change, Did, Gizmo};
use crate::view::{Tool, View};
use crate::Host;

const AXES: [&str; 3] = ["x", "y", "z"];
const FACES: [&str; 6] = ["Bottom", "Top", "Front", "Back", "Left", "Right"];
/// In one step, in mm.
const FAR: f64 = 10_000.0;
const STILL: M4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// What the next place that is pressed is for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Press {
    #[default]
    Zero,
    Axes,
}

/// What the axes are laid by.
const FACE: usize = 0;
const EDGE: usize = 2;

/// What was done to where the scan stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stands {
    /// It is not where the program put it.
    pub placed: bool,
    /// What would be taken back, and done again.
    pub undo: Option<String>,
    pub redo: Option<String>,
    /// From where the program put it to where it is.
    pub place: Option<M4>,
}

impl Stands {
    pub fn read(v: &Value) -> Self {
        let name = |k: &str| v[k].as_str().map(str::to_string);
        let place = v["place"].as_array().and_then(|m| m.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?.try_into().ok());
        Stands { placed: v["placed"] == true, undo: name("undo"), redo: name("redo"), place }
    }
}

type Step = (&'static str, Value);

/// What is typed in or dragged, and not done yet. The scan is shown as if it were.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Numbers {
    by: V3,
    about: usize,
    degrees: f64,
}

impl Numbers {
    fn some(&self) -> bool {
        self.by != [0.0; 3] || self.degrees != 0.0
    }

    /// The same as a matrix, for a scan with its middle there: it turns about that first.
    fn matrix(&self, middle: V3) -> M4 {
        let (sin, cos) = self.degrees.to_radians().sin_cos();
        let (a, b) = ((self.about + 1) % 3, (self.about + 2) % 3);
        let mut m = STILL;
        (m[a * 4 + a], m[a * 4 + b], m[b * 4 + a], m[b * 4 + b]) = (cos, sin, -sin, cos);
        let turned = place(&m, middle);
        (0..3).for_each(|k| m[12 + k] = middle[k] - turned[k] + self.by[k]);
        m
    }
}

/// The model on the screen.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    /// Which scan it is of.
    pub start: u64,
    pub version: u64,
    /// The program has no later one.
    pub current: bool,
    pub bounds: Option<[V3; 2]>,
    /// From its own space to where it stands.
    pub level: M4,
}

/// A step the program was asked for. Until the model stands there it is drawn there.
struct Sent {
    from: Shown,
    by: M4,
    /// What was typed in, to come back if it cannot be done.
    typed: Numbers,
}

pub struct Place {
    now: Numbers,
    /// As it was when the handle was taken.
    before: Numbers,
    gizmo: Gizmo,
    /// What is said beside the pointer while it is dragged.
    says: Option<String>,
    sent: Option<Sent>,
    /// The middle of the scan in its own space, so that it stays where it is on the scan, and for which model
    /// the program was asked for it.
    middle: Option<V3>,
    asked: Option<Shown>,
    found: (Sender<(u64, Option<V3>)>, Receiver<(u64, Option<V3>)>),
    /// The model the card works on now.
    shown: Option<Shown>,
    /// The card is that of the zero point and the axes.
    pub axes: bool,
    pub press: Press,
    /// A face, a cylinder or an edge; which side the face becomes; along which axis the others go.
    by_what: usize,
    side: usize,
    along: usize,
    /// Where the edge begins, and on which model that was pressed.
    from: Option<(V3, u64)>,
    host: Arc<dyn Host>,
    /// A step is being done; why it was not comes back from there.
    busy: bool,
    done: (Sender<Option<String>>, Receiver<Option<String>>),
}

/// To whole steps of that size, of which so many make 1; the others to so many of them.
fn stepped(v: f64, step: f64, parts: f64) -> f64 {
    let v = (v / step).round() * step;
    // No −0.
    (v * parts).round() / parts + 0.0
}

fn mm(v: f64) -> String {
    format!("{} mm", (v * 100.0).round() / 100.0)
}

impl Place {
    pub fn new(host: Arc<dyn Host>) -> Self {
        let now = Numbers { about: 2, ..Numbers::default() };
        Place { now, before: now, gizmo: Gizmo::default(), says: None, sent: None, middle: None, asked: None, found: channel(), shown: None, axes: false, press: Press::Zero, by_what: FACE, side: 0, along: 0, from: None, host, busy: false, done: channel() }
    }

    /// Why the last step was not done, once.
    pub fn follow(&mut self) -> Option<String> {
        let why = self.done.1.try_recv().ok()?;
        self.busy = false;
        if why.is_some() && let Some(sent) = self.sent.take() {
            self.now = sent.typed;
        }
        why
    }

    /// Where the middle of the scan is drawn, before what is typed or dragged now.
    fn middle(&self) -> Option<V3> {
        let at = place(&self.shown?.level, self.middle?);
        Some(self.sent.as_ref().map_or(at, |s| place(&s.by, at)))
    }

    /// Where the scan is drawn, from where it stands; None where it stands.
    pub fn carried(&self) -> Option<M4> {
        let sent = self.sent.as_ref().map_or(STILL, |s| s.by);
        let by = self.middle().filter(|_| self.now.some()).map_or(sent, |m| multiply(&self.now.matrix(m), &sent));
        (by != STILL).then_some(by)
    }

    /// Finds the middle of a scan that is another one or was cut. It may take a moment for a big one.
    fn look(&mut self, ctx: &egui::Context, shown: Shown) {
        while let Ok((version, middle)) = self.found.1.try_recv() {
            if version == shown.version && !self.gizmo.held() && middle.is_some() {
                self.middle = middle;
            }
        }
        // One that only stands somewhere else has the same middle.
        let moved = |a: Shown| a.version != shown.version && a.level != shown.level;
        if self.asked.is_some_and(|a| a.version == shown.version || self.middle.is_some() && moved(a)) {
            self.asked = Some(shown);
            return;
        }
        if self.gizmo.held() || !shown.current {
            return;
        }
        self.asked = Some(shown);
        // Until then that of all there is.
        let back = undone(&shown.level);
        self.middle = shown.bounds.map(|[a, b]| place(&back, std::array::from_fn(|k| (a[k] + b[k]) / 2.0)));
        let (host, found, ctx) = (self.host.clone(), self.found.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let middle = host.ask("scan.position", &json!({})).ok().and_then(|v| {
                let of = |k: usize| v["middle_mm"][k].as_f64();
                Some(place(&back, [of(0)?, of(1)?, of(2)?]))
            });
            _ = found.send((shown.version, middle));
            ctx.request_repaint();
        });
    }

    /// Follows the handle in the view. `model` is what is on the screen; `card` tells that the card is in
    /// sight and the scan can be moved, and `free` that nothing lies over the view where the pointer
    /// is. Whether the pointer is for the handle, and not for the view.
    pub fn handle(&mut self, ui: &Ui, view: &mut View, model: Option<Shown>, card: bool, free: bool) -> bool {
        // The model may come after the card was closed.
        let busy = self.busy;
        self.sent.take_if(|s| model.is_none_or(|m| m.start != s.from.start || m.level != s.from.level || !busy && m.version != s.from.version));
        let Some(shown) = model.filter(|_| card && !self.axes && view.tool.is_none()) else {
            self.leave();
            return false;
        };
        self.shown = Some(shown);
        self.look(ui.ctx(), shown);
        let Some(middle) = self.middle() else { return false };
        // What was sent has to be done first.
        if !self.gizmo.held() && (self.busy || self.sent.is_some() || !shown.current) {
            return false;
        }
        let at = std::array::from_fn(|k| middle[k] + self.now.by[k]);
        match self.gizmo.follow(ui, view, at, free) {
            Some(Did::Taken(_)) => {
                self.before = self.now;
                // The view would go after the scan, and that would look as if nothing had moved.
                view.taken(ui.input(|i| i.time));
            }
            Some(Did::Dragged(change)) => self.drag(ui, view, change, at),
            Some(Did::Let(change)) => {
                self.drag(ui, view, change, at);
                self.says = None;
                // The other number, if there is one, was typed and still waits.
                let (mut step, mut left) = (self.now, self.now);
                match change {
                    Change::Move(_) => (step.degrees, left.by) = (0.0, [0.0; 3]),
                    Change::Turn(..) => (step.by, left.degrees) = ([0.0; 3], 0.0),
                }
                if self.now == self.before || !step.some() {
                    self.now = self.before;
                } else {
                    self.now = step;
                    self.apply(ui.ctx());
                    self.now = left;
                    if let Some(sent) = &mut self.sent {
                        sent.typed = left;
                    }
                }
            }
            Some(Did::Dropped) => (self.now, self.says) = (self.before, None),
            None if self.now.some() && !ui.ctx().egui_wants_keyboard_input() => {
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                    (self.now.by, self.now.degrees) = ([0.0; 3], 0.0);
                }
            }
            None => {}
        }
        self.gizmo.busy()
    }

    /// The numbers go with the handle: to a tenth, and with Ctrl to whole mm and to 15 degrees.
    fn drag(&mut self, ui: &Ui, view: &View, change: Change, at: V3) {
        let whole = ui.input(|i| i.modifiers.command || i.events.iter().any(|e| matches!(e, Event::PointerButton { modifiers, .. } if modifiers.command)));
        match change {
            Change::Move(by) => {
                // From very near a tenth of a mm is a long way on the screen.
                let step = if whole { 1.0 } else if gizmo::scale(view, at).is_some_and(|s| s < 0.02) { 0.01 } else { 0.1 };
                self.now.by = std::array::from_fn(|k| if by[k].abs() < 1e-9 { self.before.by[k] } else { stepped(self.before.by[k] + by[k], step, 100.0).clamp(-FAR, FAR) });
                let some: Vec<_> = (0..3).filter(|k| by[*k].abs() > 1e-9).collect();
                self.says = Some(match some[..] {
                    [] => mm(0.0),
                    [k] => mm(self.now.by[k]),
                    _ => some.iter().map(|k| format!("{} {}", AXES[*k].to_uppercase(), mm(self.now.by[*k]))).collect::<Vec<_>>().join(", "),
                });
            }
            Change::Turn(about, by) => {
                // What was typed for another axis is not part of this one.
                let from = if self.before.about == about { self.before.degrees } else { 0.0 };
                if by != 0.0 {
                    let degrees = stepped(from + by, if whole { 15.0 } else { 0.1 }, 10.0) % 360.0;
                    self.now = Numbers { about, degrees, ..self.before };
                }
                self.says = Some(format!("{}°", self.now.degrees));
            }
        }
    }

    /// Draws the handle over the view.
    pub fn paint(&self, ui: &Ui, view: &View) {
        if let Some(middle) = self.middle().filter(|_| self.shown.is_some()) {
            self.gizmo.paint(ui, view, std::array::from_fn(|k| middle[k] + self.now.by[k]), self.says.as_deref());
        }
    }

    /// The card is out of sight: what was not done yet is dropped.
    fn leave(&mut self) {
        self.gizmo.forget();
        (self.now.by, self.now.degrees) = ([0.0; 3], 0.0);
        (self.says, self.shown, self.asked, self.middle) = (None, None, None, None);
    }

    /// Has the scan done what the numbers say, as one step.
    fn apply(&mut self, ctx: &egui::Context) {
        // Whole turns change nothing.
        self.now.degrees %= 360.0;
        let Numbers { by, about, degrees } = self.now;
        let moves = by != [0.0; 3];
        if degrees == 0.0 && !moves || self.busy {
            return;
        }
        let mut with = json!({});
        if degrees != 0.0 {
            (with["about"], with["degrees"]) = (json!(AXES[about.min(2)]), json!(degrees));
            // As it was shown.
            if let Some((at, shown)) = self.middle().zip(self.shown) {
                (with["at"], with["version"]) = (json!(at), json!(shown.version));
            }
        }
        if moves {
            (0..3).for_each(|k| with[AXES[k]] = json!(by[k]));
        }
        if let Some((middle, shown)) = self.middle().zip(self.shown) {
            self.sent = Some(Sent { from: shown, by: self.now.matrix(middle), typed: self.now });
        }
        (self.now.by, self.now.degrees) = ([0.0; 3], 0.0);
        self.run(ctx, (if degrees != 0.0 { "scan.turn" } else { "scan.move" }, with));
    }

    #[cfg(test)]
    pub fn type_in(&mut self, by: V3, degrees: f64) {
        (self.now.by, self.now.degrees) = (by, degrees);
    }

    #[cfg(test)]
    pub fn typed(&self) -> (V3, f64) {
        (self.now.by, self.now.degrees)
    }

    /// Waits for the step that is being done.
    #[cfg(test)]
    pub fn finish(&mut self) {
        if std::mem::take(&mut self.busy) {
            self.done.1.recv().unwrap();
        }
    }

    /// Does it beside the drawing, as a big scan is looked at as a whole for some of them.
    pub fn run(&mut self, ctx: &egui::Context, (id, params): Step) {
        if std::mem::replace(&mut self.busy, true) {
            return;
        }
        let (host, done, ctx) = (self.host.clone(), self.done.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            _ = done.send(host.command(id, &params).err());
            ctx.request_repaint();
        });
    }

    /// Takes a place that was pressed on this model. Whether that was all there is to press.
    pub fn take(&mut self, ctx: &egui::Context, at: V3, version: u64) -> bool {
        if self.press == Press::Zero {
            self.run(ctx, ("scan.zero", json!({ "at": at, "version": version })));
            return true;
        }
        let mut params = json!({ "at": at, "version": version });
        match self.by_what {
            FACE => params["face"] = json!(FACES[self.side.min(5)].to_lowercase()),
            EDGE => {
                // The beginning counts only as long as the scan stands where it stood then.
                let Some((from, _)) = self.from.take_if(|f| f.1 == version) else {
                    self.from = Some((at, version));
                    return false;
                };
                (params["at"], params["to"], params["along"]) = (json!(from), json!(at), json!(AXES[self.along.min(2)]));
            }
            _ => params["along"] = json!(AXES[self.along.min(2)]),
        }
        self.run(ctx, ("scan.axes", params));
        true
    }

    /// What to press now.
    pub fn asks(&self) -> &'static str {
        match (self.press, self.by_what) {
            (Press::Zero, _) => "Press the place on the scan that should be zero",
            (_, FACE) => "Press the middle of that flat face",
            (_, EDGE) if self.from.is_some() => "Now press where the edge ends",
            (_, EDGE) => "Press where the edge begins",
            _ => "Press the cylinder, a shaft or a hole",
        }
    }

    /// Draws the card. `tool` is the one in hand.
    pub fn panel(&mut self, ui: &mut Ui, stands: &Stands, tool: &mut Option<Tool>) {
        if *tool != Some(Tool::Zero) {
            self.from = None;
        }
        let ctx = ui.ctx().clone();
        let step = if self.axes { self.lay(ui, tool) } else { self.shift(ui) };
        ui.add_space(Tokens::get().space_6);
        let step = self.steps(ui, stands).or(step);
        if let Some(step) = step {
            *tool = tool.filter(|t| *t != Tool::Zero);
            self.run(&ctx, step);
        }
    }

    /// Where the zero point and the axes lie.
    fn lay(&mut self, ui: &mut Ui, tool: &mut Option<Tool>) -> Option<Step> {
        let t = Tokens::get();
        let mut step: Option<Step> = None;
        let on = *tool == Some(Tool::Zero);
        let (pressing, laying) = (on && self.press == Press::Zero, on && self.press == Press::Axes);
        ui_kit::section_heading(ui, "Axes");
        let before = self.by_what;
        ui_kit::row(ui, "By a", |ui| ui_kit::segmented(ui, &mut self.by_what, &["Face", "Cylinder", "Edge"], Segments::default()));
        if self.by_what != before {
            self.from = None;
        }
        if self.by_what == FACE {
            ui_kit::row(ui, "Becomes the", |ui| ui_kit::dropdown(ui, "place side", &mut self.side, &FACES));
        } else {
            ui_kit::row(ui, "Lies along", |ui| ui_kit::segmented(ui, &mut self.along, &["X", "Y", "Z"], Segments::default()));
        }
        let lay = ("place axes", if laying { "Not now" } else { "Press it" }, !self.busy, Button::Primary, "Then press the face, the cylinder or both ends of the edge on the scan. Begin with the bottom, then the front or an axis");
        let square = ("place square", "Square it", !self.busy, Button::Normal, "Turns the scan about Z so that its sides lie along X and Y, the longer ones along X");
        match pair(ui, [lay, square]) {
            Some(0) => (*tool, self.press) = (Some(Tool::Zero).filter(|_| !laying), Press::Axes),
            Some(_) => step = Some(("scan.square", json!({}))),
            None => {}
        }
        if laying {
            ui_kit::status_line(ui, &format!("{}.", self.asks()), StatusTone::Dim);
        }
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "Zero point");
        let centre = ("place centre", "Centre", !self.busy, Button::Normal, "Brings the middle of the scan over the zero point and stands it at height 0. What is cut away or hidden does not count");
        let press = ("place zero", if pressing { "Not now" } else { "Press a place" }, !self.busy, Button::Normal, "The place you press on the scan becomes the zero point");
        match pair(ui, [centre, press]) {
            Some(0) => step = Some(("scan.centre", json!({}))),
            Some(_) => (*tool, self.press) = (Some(Tool::Zero).filter(|_| !pressing), Press::Zero),
            None => {}
        }
        if pressing {
            ui_kit::status_line(ui, &format!("{}.", self.asks()), StatusTone::Dim);
        }
        step
    }

    /// Moves and turns it.
    fn shift(&mut self, ui: &mut Ui) -> Option<Step> {
        let t = Tokens::get();
        ui_kit::status_line(ui, "The scan as it is shown. Drag an arrow or a ring in the view, or type it here.", StatusTone::Dim);
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "Move");
        for (k, name) in ["Along X", "Along Y", "Up, Z"].into_iter().enumerate() {
            ui_kit::row(ui, name, |ui| ui_kit::number_field(ui, &mut self.now.by[k], -FAR..=FAR, 0.5, " mm"));
        }
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "Turn");
        ui_kit::row(ui, "About", |ui| ui_kit::segmented(ui, &mut self.now.about, &["X", "Y", "Z"], Segments::default()));
        ui_kit::row(ui, "Angle", |ui| ui_kit::number_field(ui, &mut self.now.degrees, -360.0..=360.0, 0.5, "°"));
        // Not before the last step is in the model that is shown: the program would take the place
        // this one is sent with for an old one.
        let free = !self.busy && self.sent.is_none();
        let quarter = match pair(ui, [("place left", "−90°", free, Button::Normal, "A quarter turn clockwise, seen from the end of that axis"), ("place right", "+90°", free, Button::Normal, "A quarter turn counter-clockwise, seen from the end of that axis")]) {
            Some(0) => -90.0,
            Some(_) => 90.0,
            None => 0.0,
        };
        ui.add_space(t.space_6);
        let some = self.now.some();
        match pair(ui, [("place clear", "Clear", some, Button::Normal, "Sets the numbers to 0 again. The scan is shown where it was"), ("place apply", "Apply", some && free, Button::Primary, "Moves and turns the scan by these numbers, as it is shown now")]) {
            Some(0) => (self.now.by, self.now.degrees) = ([0.0; 3], 0.0),
            Some(_) => self.apply(ui.ctx()),
            None => {}
        }
        if quarter != 0.0 {
            let typed = self.now;
            self.now = Numbers { by: [0.0; 3], degrees: quarter, ..typed };
            self.apply(ui.ctx());
            // If the step is refused, what was typed comes back, not the quarter turn.
            if let Some(sent) = &mut self.sent {
                sent.typed = typed;
            }
            self.now = typed;
        }
        ui_kit::status_line(ui, "Ctrl while you drag: whole mm and 15°. Esc: back to where it was.", StatusTone::Dim);
        None
    }

    fn steps(&mut self, ui: &mut Ui, stands: &Stands) -> Option<Step> {
        let mut step = None;
        ui_kit::section_heading(ui, "Steps");
        let said = |name: &Option<String>, what: &str| name.as_ref().map_or(format!("Nothing to {what}"), Clone::clone);
        let (back, again) = (said(&stands.undo, "take back"), said(&stands.redo, "do again"));
        match pair(ui, [("place undo", "Undo", stands.undo.is_some() && !self.busy, Button::Normal, &back), ("place redo", "Redo", stands.redo.is_some() && !self.busy, Button::Normal, &again)]) {
            Some(0) => step = Some(("scan.position_undo", json!({}))),
            Some(_) => step = Some(("scan.position_redo", json!({}))),
            None => {}
        }
        let now = match &stands.undo {
            _ if self.busy => "Working…".into(),
            Some(last) => format!("Last: {last}."),
            None if stands.placed => "Moved from where the program put it. Nothing of the scan is changed.".into(),
            None => "It stands where the program put it.".to_string(),
        };
        ui_kit::status_line(ui, &now, StatusTone::Dim);
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_done_is_read() {
        let s = Stands::read(&json!({ "placed": true, "undo": "Centred", "redo": null }));
        assert_eq!(s, Stands { placed: true, undo: Some("Centred".into()), redo: None, place: None });
        assert_eq!(Stands::read(&Value::Null), Stands::default());
    }
}
