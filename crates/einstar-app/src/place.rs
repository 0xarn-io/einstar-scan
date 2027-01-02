//! The card that moves and turns the scan by numbers, and says where its zero point lies.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::Ui;
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, Button, Segments, StatusTone};

use crate::camera::{M4, V3};
use crate::edit::pair;
use crate::view::Tool;
use crate::Host;

const AXES: [&str; 3] = ["x", "y", "z"];
const FACES: [&str; 6] = ["Bottom", "Top", "Front", "Back", "Left", "Right"];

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

pub struct Place {
    by: V3,
    about: usize,
    degrees: f64,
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

impl Place {
    pub fn new(host: Arc<dyn Host>) -> Self {
        Place { by: [0.0; 3], about: 2, degrees: 90.0, press: Press::Zero, by_what: FACE, side: 0, along: 0, from: None, host, busy: false, done: channel() }
    }

    /// Why the last step was not done, once.
    pub fn follow(&mut self) -> Option<String> {
        let done = self.done.1.try_recv().ok()?;
        self.busy = false;
        done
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

    fn turned(&self, degrees: f64) -> Step {
        ("scan.turn", json!({ "about": AXES[self.about.min(2)], "degrees": degrees }))
    }

    /// Draws it. `tool` is the one in hand.
    pub fn panel(&mut self, ui: &mut Ui, stands: &Stands, tool: &mut Option<Tool>) {
        let t = Tokens::get();
        let ctx = ui.ctx().clone();
        let mut step: Option<Step> = None;
        let on = *tool == Some(Tool::Zero);
        if !on {
            self.from = None;
        }
        let (pressing, laying) = (on && self.press == Press::Zero, on && self.press == Press::Axes);
        ui_kit::section_heading(ui, "Zero point");
        let centre = ("place centre", "Centre", !self.busy, Button::Primary, "Brings the middle of the scan over the zero point and stands it at height 0. What is cut away or hidden does not count");
        let press = ("place zero", if pressing { "Not now" } else { "Press a place" }, !self.busy, Button::Normal, "The place you press on the scan becomes the zero point");
        match pair(ui, [centre, press]) {
            Some(0) => step = Some(("scan.centre", json!({}))),
            Some(_) => (*tool, self.press) = (Some(Tool::Zero).filter(|_| !pressing), Press::Zero),
            None => {}
        }
        if pressing {
            ui_kit::status_line(ui, &format!("{}.", self.asks()), StatusTone::Dim);
        }
        ui.add_space(t.space_6);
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
        let lay = ("place axes", if laying { "Not now" } else { "Press it" }, !self.busy, Button::Normal, "Then press the face, the cylinder or both ends of the edge on the scan. Begin with the bottom, then the front or an axis");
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
        ui_kit::section_heading(ui, "Move");
        for (k, name) in ["Along X", "Along Y", "Up, Z"].into_iter().enumerate() {
            ui_kit::row(ui, name, |ui| ui_kit::number_field(ui, &mut self.by[k], -10_000.0..=10_000.0, 0.5, " mm"));
        }
        let some = self.by != [0.0; 3];
        match pair(ui, [("place clear", "Clear", some, Button::Normal, "Sets these three to 0 again"), ("place move", "Move", some && !self.busy, Button::Normal, "Moves the scan by this much from where it is now")]) {
            Some(0) => self.by = [0.0; 3],
            Some(_) => step = Some(("scan.move", json!({ "x": self.by[0], "y": self.by[1], "z": self.by[2] }))),
            None => {}
        }
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "Turn");
        ui_kit::row(ui, "About", |ui| ui_kit::segmented(ui, &mut self.about, &["X", "Y", "Z"], Segments::default()));
        match pair(ui, [("place left", "−90°", !self.busy, Button::Normal, "A quarter turn clockwise, seen from the end of that axis"), ("place right", "+90°", !self.busy, Button::Normal, "A quarter turn counter-clockwise, seen from the end of that axis")]) {
            Some(0) => step = Some(self.turned(-90.0)),
            Some(_) => step = Some(self.turned(90.0)),
            None => {}
        }
        ui_kit::row(ui, "Angle", |ui| ui_kit::number_field(ui, &mut self.degrees, -360.0..=360.0, 0.5, "°"));
        let some = self.degrees != 0.0 && !self.busy;
        match pair(ui, [("place other", "Other way", some, Button::Normal, "Turns the scan by this angle about its middle, the other way round"), ("place turn", "Turn", some, Button::Normal, "Turns the scan by this angle about its middle")]) {
            Some(0) => step = Some(self.turned(-self.degrees)),
            Some(_) => step = Some(self.turned(self.degrees)),
            None => {}
        }
        if self.about != 2 {
            ui_kit::status_line(ui, "After this, Centre stands it at height 0 again.", StatusTone::Dim);
        }
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "Steps");
        let said = |name: &Option<String>, what: &str| name.as_ref().map_or(format!("Nothing to {what}"), Clone::clone);
        let (back, again) = (said(&stands.undo, "take back"), said(&stands.redo, "do again"));
        match pair(ui, [("place undo", "Undo", stands.undo.is_some() && !self.busy, Button::Normal, &back), ("place redo", "Redo", stands.redo.is_some() && !self.busy, Button::Normal, &again)]) {
            Some(0) => step = Some(("scan.position_undo", json!({}))),
            Some(_) => step = Some(("scan.position_redo", json!({}))),
            None => {}
        }
        ui_kit::status_line(ui, if self.busy { "Working…" } else if stands.placed { "Moved from where the program put it. Nothing of the scan is changed." } else { "It stands where the program put it." }, StatusTone::Dim);
        if let Some(step) = step {
            *tool = tool.filter(|t| *t != Tool::Zero);
            self.run(&ctx, step);
        }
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
