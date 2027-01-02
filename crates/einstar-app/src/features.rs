//! The card of what is measured like on a drawing: shapes laid through the scan where one
//! pressed it, and dimensions between them. Both are kept by the program, with the scan.

use std::f64::consts::TAU;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, Pos2, Rect, Sense, Shape as Drawn, Stroke, StrokeKind, Ui};
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, Segments, StatusTone};

use crate::camera::{add, cross, dot, length, V3};
use crate::edit::pair;
use crate::view::View;
use crate::window::list_row;
use crate::Host;

/// What can be laid through the scan: the program's name, ours, and where to press for it.
pub const KINDS: [(&str, &str, &str); 4] = [
    ("plane", "Plane", "Press a flat face of the model."),
    ("cylinder", "Cylinder", "Press the wall of a hole, or a round post."),
    ("sphere", "Sphere", "Press a ball, or a hollow like one."),
    ("cone", "Cone", "Press a cone, or a hole that narrows."),
];
/// What a flat face becomes when the scan is lined up by it, and along what the others go. The
/// last takes it away again.
const FACES: [&str; 8] = ["Nearest side", "Bottom", "Top", "Front", "Back", "Left", "Right", "Not a datum"];
const AXES: [&str; 5] = ["Nearest axis", "X", "Y", "Z", "Not a datum"];
const LETTERS: [&str; 3] = ["A", "B", "C"];
const LINE_UP: &str = "Turns and moves the scan so that these faces and axes lie on X, Y and Z, and the zero point where they meet. A button below takes it back";

/// The buttons of the card that the search finds as well: what the window calls them, their names
/// and their icons.
pub const DATUMS: [(&str, &str, &str); 4] = [
    ("make datum", "Make Datum", "plane"),
    ("datums line up", "Line Up Scan", "axes"),
    ("datums design", "Lay Design on Datums", "target"),
    ("datums undo", "Undo Line Up", "undo"),
];

/// The program's word for what this becomes, and all that it can be.
fn becomes(s: &Shape) -> (&'static str, &'static [&'static str]) {
    if s.kind == 0 { ("face", &FACES) } else { ("along", &AXES) }
}

/// Once round a ring, in so many steps.
const ROUND: usize = 48;

#[derive(Clone, Debug, PartialEq)]
struct Shape {
    id: u64,
    name: String,
    kind: usize,
    /// Why it is not found any more, and then nothing else is known.
    lost: Option<String>,
    at: V3,
    /// Square to a plane, or along an axis.
    way: V3,
    along: V3,
    size: [f64; 2],
    diameter: f64,
    tip: Option<V3>,
    hollow: bool,
    points: u64,
    scatter: f64,
    /// How far apart the two planes are between which all of a flat face lies.
    flat: Option<f64>,
    sure: f64,
    seen: Option<f64>,
    design: Option<Design>,
}

/// The face of the design that a shape was made from.
#[derive(Clone, Debug, PartialEq)]
struct Design {
    face: String,
    /// What the diameter should be, and how far it is off. Nothing for a plane.
    diameter: Option<[f64; 2]>,
    /// How far it lies from there, unless the scan has changed since.
    aside: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
struct Dimension {
    id: u64,
    name: String,
    what: String,
    unit: &'static str,
    of: Vec<u64>,
    lost: Option<String>,
    value: f64,
    sure: f64,
    ends: [V3; 2],
    /// What it should be, and how far it may be off below and above.
    wanted: Option<(f64, [f64; 2])>,
    verdict: String,
    /// What it is between the faces of the design.
    design: Option<f64>,
}

/// What the program has measured on this scan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inspect {
    /// Nothing changed on the scan since.
    current: bool,
    /// Tells apart the designs the scan is compared with, and how they lie.
    design: Option<u64>,
    shapes: Vec<Shape>,
    dimensions: Vec<Dimension>,
    /// A, B and C: the shapes, and what each of them becomes.
    datums: Vec<(u64, usize)>,
}

fn place(v: &Value) -> Option<V3> {
    v.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?.try_into().ok()
}

impl Inspect {
    pub fn read(v: &Value) -> Option<Self> {
        v.is_object().then(|| {
            let all = |k: &str| v[k].as_array().into_iter().flatten();
            let shapes: Vec<Shape> = all("shapes").filter_map(Shape::read).collect();
            let datum = |d: &Value| {
                let s = shapes.iter().find(|s| d["shape"] == s.id)?;
                let (key, words) = becomes(s);
                Some((s.id, d[key].as_str().and_then(|w| words.iter().position(|b| b.eq_ignore_ascii_case(w))).unwrap_or(0)))
            };
            let datums = all("datums").filter_map(datum).collect();
            Inspect { current: v["current"] == true, design: v["design"].as_u64(), shapes, dimensions: all("dimensions").filter_map(Dimension::read).collect(), datums }
        })
    }

    pub fn some(&self) -> bool {
        !self.shapes.is_empty()
    }

    fn shape(&self, id: u64) -> Option<&Shape> {
        self.shapes.iter().find(|s| s.id == id)
    }
}

impl Shape {
    fn read(v: &Value) -> Option<Self> {
        let number = |k: &str| v[k].as_f64().unwrap_or(0.0);
        let lost = v["lost"].as_str().map(str::to_string);
        // One that is lost is nowhere.
        let at = |k: &str| place(&v[k]).or(lost.as_ref().map(|_| [0.0; 3]));
        let kind = KINDS.iter().position(|k| v["kind"] == k.0)?;
        let flat = kind == 0;
        Some(Shape {
            id: v["id"].as_u64()?,
            name: v["name"].as_str()?.into(),
            kind,
            at: at("at")?,
            way: place(&v[if flat { "facing" } else { "axis" }]).unwrap_or([0.0, 0.0, 1.0]),
            along: place(&v["along"]).unwrap_or([1.0, 0.0, 0.0]),
            size: if flat { [0, 1].map(|k| v["size_mm"][k].as_f64().unwrap_or(0.0)) } else { [number("length_mm"); 2] },
            diameter: number("diameter_mm"),
            tip: place(&v["tip"]),
            hollow: v["hollow"] == true,
            points: v["points"].as_u64().unwrap_or(0),
            scatter: number("scatter_mm"),
            flat: v["flatness_mm"].as_f64(),
            sure: number("give_or_take_mm"),
            seen: v["seen_degrees"].as_f64(),
            design: v["design"]["face"].as_str().map(|face| Design {
                face: face.into(),
                diameter: v["design"]["diameter_mm"].as_f64().map(|d| [d, v["design"]["off_mm"].as_f64().unwrap_or(0.0)]),
                aside: v["design"]["aside_mm"].as_f64(),
            }),
            lost,
        })
    }

    /// Its size, as it stands at the end of its row.
    fn said(&self) -> String {
        match self.kind {
            _ if self.lost.is_some() => "not found".into(),
            0 => format!("{:.0} × {:.0} mm", self.size[0], self.size[1]),
            _ => format!("Ø {:.2} mm", self.diameter),
        }
    }

    fn about(&self) -> String {
        if let Some(why) = &self.lost {
            return why.clone();
        }
        // A diameter from a narrow strip of the wall says little, so that comes before the rest.
        let design = self.design.as_ref().map(|d| (d.diameter, d.aside));
        match self.seen.filter(|s| *s < 180.0) {
            _ if self.kind == 0 => match design {
                Some((_, Some(mm))) => format!("{:+.2} mm to design", mm + 0.0),
                _ => self.flat.map_or_else(|| format!("scatter {:.2} mm", self.scatter), |mm| format!("flat to {mm:.2} mm")),
            },
            None if let Some((Some([d, off]), _)) = design => format!("Design {d:.2}, {:+.2}", off + 0.0),
            Some(s) => format!("±{:.2} mm, {s:.0}° seen", self.sure),
            None => format!("±{:.2} mm, scatter {:.2}", self.sure, self.scatter),
        }
    }

    /// All of it, for who rests on the row.
    fn full(&self) -> String {
        if let Some(why) = &self.lost {
            return why.clone();
        }
        let hole = if self.hollow { "Hole, " } else { "" };
        let seen = self.seen.filter(|s| *s < 180.0).map_or(String::new(), |s| format!(", only {s:.0}° of it seen"));
        let sure = if self.kind == 0 { String::new() } else { format!("±{:.2} mm, ", self.sure) };
        let flat = self.flat.map_or(String::new(), |mm| format!("Flat to {mm:.2} mm, "));
        let mut all = format!("{hole}{flat}{sure}points scatter {:.2} mm{seen}. {} points", self.scatter, self.points);
        if let Some(d) = &self.design {
            if let Some([should, off]) = d.diameter {
                all += &format!(". Ø {should:.2} mm in the design, {:+.2} mm off", off + 0.0);
            }
            if let Some(mm) = d.aside {
                all += &format!(". Lies {:.2} mm from its place there, which also depends on how the two were laid together", mm.abs());
            }
            all += &format!(". Face of the design: {}", d.face);
        }
        all
    }

    /// What can be measured of it alone: the program's word and ours.
    fn measures(&self) -> &'static [(&'static str, &'static str)] {
        match self.kind {
            0 => &[("flatness", "Flatness")],
            1 => &[("diameter", "Diameter"), ("roundness", "Roundness"), ("cylindricity", "Cylinder form")],
            2 => &[("diameter", "Diameter")],
            _ => &[("diameter", "Diameter"), ("angle", "Angle"), ("roundness", "Roundness")],
        }
    }

    /// The lines it is drawn with, and where its name goes.
    fn lines(&self, view: &View) -> (Vec<Vec<V3>>, V3) {
        let go = |from: V3, u: V3, a: f64, v: V3, b: f64| add(add(from, u, a), v, b);
        if self.kind == 0 {
            let (u, v) = (self.along, cross(self.way, self.along));
            let [a, b] = self.size.map(|s| s / 2.0);
            return (vec![[(-a, -b), (a, -b), (a, b), (-a, b), (-a, -b)].map(|(x, y)| go(self.at, u, x, v, y)).to_vec()], self.at);
        }
        let ring = |middle: V3, u: V3, v: V3, r: f64| (0..=ROUND).map(|k| (k as f64 / ROUND as f64 * TAU).sin_cos()).map(|(s, c)| go(middle, u, c * r, v, s * r)).collect::<Vec<_>>();
        let axes = view.camera.axes();
        if self.kind == 2 {
            // As one sees a ball.
            let r = self.diameter / 2.0;
            return (vec![ring(self.at, axes.right, axes.up, r)], self.at);
        }
        let side = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]].into_iter().map(|a| cross(self.way, a)).max_by(|a, b| length(*a).total_cmp(&length(*b))).unwrap_or([1.0, 0.0, 0.0]);
        let u = side.map(|k| k / length(side).max(1e-9));
        let v = cross(self.way, u);
        let half = self.size[0] / 2.0;
        // How wide a cone is goes with how far it is from its tip.
        let wide = |far: f64| match self.tip.map(|t| dot(add(t, self.at, -1.0), self.way)) {
            Some(tip) if tip.abs() > 1e-6 => self.diameter / 2.0 * ((tip - far) / tip).max(0.0),
            _ => self.diameter / 2.0,
        };
        let ends = [-half, half].map(|far| (add(self.at, self.way, far), wide(far)));
        let mut lines: Vec<Vec<V3>> = ends.iter().map(|(middle, r)| ring(*middle, u, v, *r)).collect();
        // The axis stands out a little.
        lines.push([-half - 3.0, half + 3.0].map(|far| add(self.at, self.way, far)).to_vec());
        (lines, self.at)
    }
}

impl Dimension {
    fn read(v: &Value) -> Option<Self> {
        let number = |k: &str| v[k].as_f64().unwrap_or(0.0);
        let lost = v["lost"].as_str().map(str::to_string);
        Some(Dimension {
            id: v["id"].as_u64()?,
            name: v["name"].as_str()?.into(),
            what: v["what"].as_str()?.into(),
            unit: if v["unit"] == "degrees" { "°" } else { " mm" },
            of: v["of"].as_array()?.iter().filter_map(Value::as_u64).collect(),
            value: number("value"),
            sure: number("give_or_take"),
            ends: [0, 1].map(|k| place(&v["ends"][k]).unwrap_or([0.0; 3])),
            wanted: v["nominal"].as_f64().map(|n| (n, [0, 1].map(|k| v["limits"][k].as_f64().unwrap_or(0.0)))),
            verdict: v["verdict"].as_str().unwrap_or_default().into(),
            design: v["design"].as_f64(),
            lost,
        })
    }

    fn said(&self) -> String {
        if self.lost.is_some() { "not found".into() } else { format!("{:.2}{}", self.value, self.unit) }
    }

    fn about(&self) -> String {
        if let Some(why) = &self.lost {
            return why.clone();
        }
        let word = match self.verdict.as_str() {
            "right" => "Right",
            "wrong" => "Wrong",
            "" => return self.design.map_or_else(|| format!("±{:.2}{}", self.sure, self.unit), |d| format!("Design {d:.2}, {:+.2}", self.value - d + 0.0)),
            _ => "Unsure",
        };
        self.wanted.map_or(word.into(), |w| format!("{word}: {}", limits(w)))
    }

    /// All of it, for who rests on the row.
    fn full(&self) -> String {
        if let Some(why) = &self.lost {
            return why.clone();
        }
        let word = match self.verdict.as_str() {
            "right" => "Within the tolerance",
            "wrong" => "Out of the tolerance",
            "" => "Without a tolerance",
            _ => "Too close to the limit for this scanner to tell",
        };
        let asked = self.wanted.map_or(String::new(), |w| format!(", {}", limits(w)));
        format!("{word}{asked}. Measured {:.2} ±{:.2}{}", self.value, self.sure, self.unit)
    }

    fn color(&self, t: &Tokens) -> Option<Color32> {
        match self.verdict.as_str() {
            _ if self.lost.is_some() => Some(t.warning),
            "right" => Some(t.form_success),
            "wrong" => Some(t.error),
            "" => None,
            _ => Some(t.warning),
        }
    }
}

/// What it should be, with how much more and less it may be.
fn limits((nominal, [low, high]): (f64, [f64; 2])) -> String {
    match () {
        () if nominal == 0.0 && low == 0.0 => format!("up to {high:.2}"),
        () if low == -high => format!("{nominal:.2} ±{high:.2}"),
        () => format!("{nominal:.2} {high:+.2} {low:+.2}"),
    }
}

/// A number as somebody types it, also with a comma.
fn typed(text: &str) -> Result<Option<f64>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite()).map(Some).ok_or(())
}

/// The card, and the way to the program, which the window must not wait for.
pub struct Features {
    /// Which kind the next press on the model is for.
    pub kind: usize,
    /// Up to two shapes, in the order they were pressed, or a dimension.
    chosen: Vec<u64>,
    dimension: Option<u64>,
    what: usize,
    /// The size it should have, and the tolerance up and down, as typed.
    typed: [String; 3],
    /// The datums as they were chosen here, and as the program told them last.
    datums: Vec<(u64, usize)>,
    told: Vec<(u64, usize)>,
    /// What to say when the program has done what was asked for last.
    done: Option<String>,
    /// How many things the program still has to do, and the last shape there is.
    waits: usize,
    newest: u64,
    /// A shape was asked for here, and is to be chosen when it comes.
    pick: bool,
    /// The model it was asked for last to measure everything again on.
    again: Option<u64>,
    /// The design the shapes were looked for on last.
    checked: Option<u64>,
    out: Sender<(&'static str, Value)>,
    back: Receiver<Result<(), String>>,
}

impl Features {
    pub fn new(host: Arc<dyn Host>, ctx: egui::Context) -> Self {
        let (out, asked) = channel::<(&'static str, Value)>();
        let (told, back) = channel();
        std::thread::spawn(move || {
            while let Ok((path, body)) = asked.recv() {
                // If the program fails there, the card goes on working.
                let sent = catch_unwind(AssertUnwindSafe(|| host.send(path, "", body.to_string().as_bytes())));
                if told.send(sent.unwrap_or_else(|_| Err("Something went wrong in the program. The scan is as it was".into()))).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Features { kind: 0, chosen: Vec::new(), dimension: None, what: 0, typed: Default::default(), datums: Vec::new(), told: Vec::new(), done: None, waits: 0, newest: 0, pick: false, again: None, checked: None, out, back }
    }

    /// Another scan: what was chosen is not in it.
    pub fn forget(&mut self) {
        (self.chosen, self.dimension, self.pick, self.again, self.checked) = (Vec::new(), None, false, None, None);
        (self.datums, self.told) = (Vec::new(), Vec::new());
    }

    fn ask(&mut self, path: &'static str, body: Value) {
        self.waits += 1;
        let _unused = self.out.send((path, body));
    }

    /// Lets the program look for shapes by itself.
    pub fn find(&mut self) {
        self.ask("/shape/find", json!({}));
    }

    pub fn busy(&self) -> bool {
        self.waits > 0
    }

    /// The datums as they count now: this may be asked before the card was drawn.
    fn datums_now<'a>(&'a self, now: &'a Inspect) -> &'a [(u64, usize)] {
        if self.told == now.datums { &self.datums } else { &now.datums }
    }

    /// The chosen shapes that are no datums yet, with the letters they get, if they can be some.
    fn to_datums(&self, now: &Inspect) -> Option<(Vec<u64>, &'static [&'static str])> {
        let datums = self.datums_now(now);
        let new: Vec<u64> = self.chosen.iter().copied().filter(|id| datums.iter().all(|d| d.0 != *id)).collect();
        let found = self.chosen.iter().all(|id| now.shape(*id).is_some_and(|s| s.lost.is_none()));
        let letters = LETTERS.get(datums.len()..datums.len() + new.len())?;
        (!new.is_empty() && found).then_some((new, letters))
    }

    /// Whether one of `DATUMS` can be pressed, and what it does or why not.
    pub fn can(&self, id: &str, now: &Inspect, lined_up: bool) -> (bool, &'static str) {
        let datums = self.datums_now(now);
        let of = |id: u64| now.shape(id);
        match id {
            _ if self.waits > 0 => (false, "Still measuring"),
            "make datum" if datums.len() >= LETTERS.len() => (false, "A, B and C are chosen already"),
            "make datum" if self.to_datums(now).is_none() => (false, "Choose one or two shapes in the list of Features first"),
            "make datum" => (true, "Makes the chosen shapes the next of A, B and C of the drawing"),
            "datums undo" if !lined_up => (false, "The last move of the scan was no Line Up"),
            "datums undo" => (true, "Lays the scan where it was before Line Up Scan"),
            _ if datums.is_empty() => (false, "Make one to three shapes in Features the datums first"),
            "datums line up" => (true, LINE_UP),
            _ if now.design.is_none() => (false, "Compare the scan with a STEP file or a SolidCraft design first"),
            _ if !datums.iter().all(|d| of(d.0).is_some_and(|s| s.design.is_some())) => (false, "Not every datum is on the design"),
            _ => (true, "Lays the design on these shapes instead of fitting all of it"),
        }
    }

    /// One of `DATUMS` was pressed, here or in the search.
    pub fn press_datums(&mut self, id: &str, now: &Inspect) {
        if self.told != now.datums {
            (self.datums, self.told) = (now.datums.clone(), now.datums.clone());
        }
        match id {
            "make datum" => {
                if let Some((new, _)) = self.to_datums(now) {
                    self.datums.extend(new.into_iter().map(|id| (id, 0)));
                    self.chosen.clear();
                    self.ask("/shape/datums", line_up(&self.datums, now));
                }
            }
            "datums line up" => self.ask("/scan/align", line_up(&self.datums, now)),
            "datums undo" => self.ask("/scan/position_undo", json!({})),
            "datums design" => self.ask("/compare/datums", json!({ "shapes": self.datums.iter().map(|d| d.0).collect::<Vec<_>>() })),
            _ => {}
        }
    }

    /// The model was pressed.
    pub fn press(&mut self, at: V3) {
        self.pick = true;
        self.ask("/shape/fit", json!({ "kind": KINDS[self.kind].0, "points": [at] }));
    }

    /// Takes what the program answered. Returns why something did not work, with true, or what
    /// was done. `version`: of the model that is shown, while it can be measured.
    pub fn follow(&mut self, now: &Inspect, version: Option<u64>) -> Option<(String, bool)> {
        let (mut why, mut done) = (None, None);
        while let Ok(answer) = self.back.try_recv() {
            self.waits = self.waits.saturating_sub(1);
            // It was asked for while nothing else was, so this is the answer to it.
            done = self.done.take().filter(|_| answer.is_ok()).or(done);
            why = answer.err().or(why);
        }
        self.chosen.retain(|id| now.shape(*id).is_some());
        // What was chosen here counts until the program tells something else, or refuses it.
        if self.told != now.datums || why.is_some() {
            (self.datums, self.told) = (now.datums.clone(), now.datums.clone());
        }
        self.dimension = self.dimension.filter(|id| now.dimensions.iter().any(|d| d.id == *id));
        // A new shape is what one goes on with: two in a row are what a distance is between.
        let newest = now.shapes.iter().map(|s| s.id).max().unwrap_or(0);
        if newest > self.newest && self.pick {
            self.choose(newest);
            self.pick = self.waits > 0;
        }
        self.newest = newest;
        if let Some(version) = version {
            if !now.current && now.some() && self.again != Some(version) {
                self.ask("/shape/list", json!({}));
            }
            self.again = Some(version);
            if now.design.is_some() && now.some() && self.checked != now.design {
                self.ask("/shape/to_design", json!({}));
                self.checked = now.design;
            }
        }
        why.map(|w| (w, true)).or(done.map(|d| (d, false)))
    }

    #[cfg(test)]
    pub fn chosen(&self) -> &[u64] {
        &self.chosen
    }

    #[cfg(test)]
    pub fn datums(&self) -> Vec<u64> {
        self.datums.iter().map(|d| d.0).collect()
    }

    fn choose(&mut self, id: u64) {
        self.dimension = None;
        if let Some(at) = self.chosen.iter().position(|c| *c == id) {
            self.chosen.remove(at);
        } else {
            self.chosen.push(id);
            if self.chosen.len() > 2 {
                self.chosen.remove(0);
            }
        }
        self.what = 0;
    }

    /// Shows the card. `in_hand`: a press on the model lays a shape through it.
    pub fn panel(&mut self, ui: &mut Ui, now: &Inspect, in_hand: bool, lined_up: bool) {
        let t = Tokens::get();
        let (text, tone) = match () {
            () if self.waits > 0 => ("Measuring…", StatusTone::Dim),
            () if in_hand => (KINDS[self.kind].2, StatusTone::Dim),
            () => ("Press Plane, Cylinder, Sphere or Cone above, then the model there. Or let Find All look.", StatusTone::Dim),
        };
        ui_kit::status_line(ui, text, tone);
        if !now.some() {
            return;
        }
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "Shapes");
        let looked = now.design.is_some() && self.checked == now.design && self.waits == 0;
        for s in &now.shapes {
            let about = if looked && s.design.is_none() && s.lost.is_none() { "Not on the design".into() } else { s.about() };
            if row(ui, self.chosen.contains(&s.id), None, &s.name, &about, &s.said()).backing_on_hover_text(format!("{}. Press one or two to measure them", s.full())).clicked() {
                self.choose(s.id);
            }
        }
        self.measures(ui, now);
        self.datum_card(ui, now, lined_up);
        // What was found by itself may be more than one wants.
        let (unused, datums) = unused(now, &self.datums);
        if self.chosen.is_empty() && unused.len() > 2 && button(ui, "delete unused", "Delete Unmeasured Shapes", self.waits == 0) {
            self.ask("/shape/delete", json!({ "ids": unused }));
            self.done = Some(match datums {
                0 => format!("{} shapes deleted", unused.len()),
                1 => format!("{} shapes deleted. 1 is a datum and was kept", unused.len()),
                _ => format!("{} shapes deleted. {datums} are datums and were kept", unused.len()),
            });
        }
        if !now.dimensions.is_empty() {
            ui.add_space(t.space_6);
            ui_kit::section_heading(ui, "Dimensions");
            for d in &now.dimensions {
                if row(ui, self.dimension == Some(d.id), d.color(&t), &d.name, &d.about(), &d.said()).backing_on_hover_text(d.full()).clicked() {
                    (self.dimension, self.chosen) = (Some(d.id).filter(|_| self.dimension != Some(d.id)), Vec::new());
                }
            }
            if let Some(id) = self.dimension && button(ui, "delete dimension", "Delete Dimension", true) {
                self.ask("/dimension/delete", json!({ "ids": [id] }));
            }
            ui.add_space(t.space_6);
            ui_kit::status_line(ui, "A handheld scanner is good to about 0.1 mm at best, so this is no certified measurement.", StatusTone::Dim);
        }
    }

    /// What can be measured of the shapes that are chosen.
    fn measures(&mut self, ui: &mut Ui, now: &Inspect) {
        let t = Tokens::get();
        let chosen: Vec<&Shape> = self.chosen.iter().filter_map(|id| now.shape(*id)).collect();
        let all: &[(&str, &str)] = match &chosen[..] {
            [] => return,
            [one] => one.measures(),
            _ => &[("distance", "Distance"), ("angle", "Angle")],
        };
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "Measure");
        ui_kit::status_line(ui, &chosen.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(" to "), StatusTone::Dim);
        self.what = self.what.min(all.len() - 1);
        if all.len() > 1 {
            ui_kit::segmented(ui, &mut self.what, &all.iter().map(|a| a.1).collect::<Vec<_>>(), Segments::default());
        }
        let what = all[self.what].0;
        let form = matches!(what, "flatness" | "roundness" | "cylindricity");
        let design = chosen.iter().all(|s| s.design.is_some());
        // A form should be nothing, and has one limit.
        let rows: &[(usize, &str, &str)] = if form { &[(1, "At most", "any")] } else { &[(0, "Should be", if design { "as designed" } else { "any" }), (1, "Plus", "0.1"), (2, "Minus", "the same")] };
        for (k, label, hint) in rows {
            ui_kit::row(ui, label, |ui| ui_kit::hint_field(ui, &mut self.typed[*k], hint));
        }
        let asked = wanted(form, design, &self.typed);
        if let Err(why) = &asked {
            ui_kit::status_line(ui, why, StatusTone::Warning);
        }
        ui.add_space(t.space_6);
        let free = self.waits == 0;
        if button(ui, "add dimension", if all.len() > 1 { "Add Dimension" } else { ["Add Diameter", "Add Flatness"][usize::from(form)] }, free && asked.is_ok()) && let Ok(mut body) = asked {
            (body["what"], body["of"]) = (json!(what), json!(self.chosen));
            self.ask("/dimension/add", body);
            self.typed = Default::default();
        }
        if let Some((_, letters)) = self.to_datums(now) {
            let label = if let [a, b] = letters { format!("Make Datums {a} and {b}") } else { format!("Make Datum {}", letters[0]) };
            if button(ui, "make datum", &label, free) {
                return self.press_datums("make datum", now);
            }
        }
        if button(ui, "delete shape", if chosen.len() > 1 { "Delete These Shapes" } else { "Delete Shape" }, free) {
            self.ask("/shape/delete", json!({ "ids": self.chosen }));
        }
    }

    /// The datums, and what is laid by them. `lined_up`: that was the last move of the scan.
    fn datum_card(&mut self, ui: &mut Ui, now: &Inspect, lined_up: bool) {
        if self.datums.is_empty() {
            return;
        }
        let t = Tokens::get();
        let before = self.datums.clone();
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "Datums");
        for (k, (id, chosen)) in self.datums.iter_mut().enumerate() {
            let Some(s) = now.shape(*id) else { continue };
            let all = becomes(s).1;
            ui_kit::row(ui, &format!("{}: {}", LETTERS[k.min(2)], s.name), |ui| ui_kit::dropdown(ui, &format!("datum {k}"), chosen, all));
        }
        self.datums.retain(|(id, chosen)| now.shape(*id).is_some_and(|s| chosen + 1 < becomes(s).1.len()));
        ui_kit::status_line(ui, "A is met exactly, B and C as far as the ones before leave it open.", StatusTone::Dim);
        ui.add_space(t.space_6);
        let free = self.waits == 0;
        let lay = ("datums line up", "Line Up Scan", free, Button::Primary, LINE_UP);
        match pair(ui, [("datums clear", "Clear", true, Button::Normal, "Forgets which shapes are datums. The shapes stay"), lay]) {
            Some(0) => self.datums.clear(),
            Some(_) => self.press_datums("datums line up", now),
            None => {}
        }
        if self.datums != before {
            self.ask("/shape/datums", line_up(&self.datums, now));
        }
        if lined_up && button(ui, "datums undo", "Undo Line Up", free) {
            self.press_datums("datums undo", now);
        }
        let on_design = now.design.is_some() && self.datums.iter().all(|(id, _)| now.shape(*id).is_some_and(|s| s.design.is_some()));
        if on_design && button(ui, "datums design", "Lay Design on Datums", free) {
            self.press_datums("datums design", now);
        }
    }

    /// The shapes and the dimensions, where they are on the model.
    pub fn marks(&self, p: &egui::Painter, view: &View, now: &Inspect) {
        let t = Tokens::view();
        let dimension = self.dimension.and_then(|id| now.dimensions.iter().find(|d| d.id == id));
        let screen = |line: &[V3]| line.iter().map(|c| view.on_screen(*c)).collect::<Option<Vec<Pos2>>>();
        let mut labels = Vec::new();
        for s in now.shapes.iter().filter(|s| s.lost.is_none()) {
            let chosen = self.chosen.contains(&s.id) || dimension.is_some_and(|d| d.of.contains(&s.id));
            let color = if chosen { t.form_primary } else { Color32::from_white_alpha(170) };
            let (lines, at) = s.lines(view);
            for line in lines.iter().filter_map(|l| screen(l)) {
                p.add(Drawn::line(line.clone(), Stroke::new(3.5, Color32::from_black_alpha(70))));
                p.add(Drawn::line(line, Stroke::new(if chosen { 2.0 } else { 1.25 }, color)));
            }
            if let Some(at) = view.on_screen(at) {
                labels.push(Label { at, text: s.name.clone(), color: None, rank: if chosen { 0 } else { 2 } });
            }
        }
        for d in now.dimensions.iter().filter(|d| d.lost.is_none()) {
            let Some(ends) = screen(&d.ends) else { continue };
            let chosen = self.dimension == Some(d.id);
            // Only the chosen one of a form or an angle, which is nowhere between two places.
            if matches!(d.what.as_str(), "distance" | "diameter") {
                let color = d.color(&t).unwrap_or(t.form_primary);
                p.line_segment([ends[0], ends[1]], Stroke::new(4.5, Color32::from_black_alpha(70)));
                p.line_segment([ends[0], ends[1]], Stroke::new(if chosen { 2.5 } else { 1.5 }, color));
                for end in &ends {
                    p.circle_filled(*end, 3.0, color);
                }
            } else if !chosen {
                continue;
            }
            labels.push(Label { at: ends[0].lerp(ends[1], 0.5) - vec2(0.0, 16.0), text: d.said(), color: d.color(&t), rank: if chosen { 0 } else { 1 } });
        }
        write(p, &labels);
    }
}

/// The shapes nothing needs, and how many without a dimension are kept because they are datums.
fn unused(now: &Inspect, datums: &[(u64, usize)]) -> (Vec<u64>, usize) {
    let free = now.shapes.iter().map(|s| s.id).filter(|id| !now.dimensions.iter().any(|d| d.of.contains(id)));
    let (datums, unused): (Vec<u64>, Vec<u64>) = free.partition(|id| datums.iter().any(|d| d.0 == *id));
    (unused, datums.len())
}

/// What the program is asked to line the scan up by.
fn line_up(datums: &[(u64, usize)], now: &Inspect) -> Value {
    json!({ "datums": datums.iter().map(|(id, chosen)| {
        let mut one = json!({ "shape": id });
        if *chosen > 0 && let Some(s) = now.shape(*id) {
            let (key, all) = becomes(s);
            one[key] = json!(all[*chosen].to_lowercase());
        }
        one
    }).collect::<Vec<_>>() })
}

/// What was typed, as the program takes it, or what is wrong with it.
fn wanted(form: bool, design: bool, text: &[String; 3]) -> Result<Value, &'static str> {
    let number = |k: usize| typed(&text[k]).map_err(|()| "Type a number, such as 12.5");
    if form {
        return match number(1)? {
            None => Ok(json!({})),
            Some(most) if most > 0.0 => Ok(json!({ "plus": most })),
            Some(_) => Err("This has to be more than 0"),
        };
    }
    match (number(0)?, number(1)?, number(2)?) {
        (None, None, None) => Ok(json!({})),
        (None, ..) if !design => Err("Type the size it should have, too"),
        (Some(n), ..) if n < 0.0 => Err("A size is never less than 0"),
        // The hint in the field is what counts then.
        (n, plus, minus) => {
            let plus = plus.unwrap_or(0.1);
            let minus = minus.unwrap_or(plus);
            let mut all = json!({ "plus": plus, "minus": minus });
            // The program takes it from the design then.
            if let Some(n) = n {
                all["nominal"] = json!(n);
            }
            if -minus < plus { Ok(all) } else { Err("The tolerance leaves no room") }
        }
    }
}

/// A row that can be chosen, with a strip of colour for right or wrong.
fn row(ui: &mut Ui, chosen: bool, color: Option<Color32>, name: &str, about: &str, end: &str) -> egui::Response {
    let t = Tokens::get();
    let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 44.0));
    if chosen {
        ui.painter().rect_filled(rect, t.radius_sm, t.form_primary.gamma_multiply(0.18));
    }
    let row = list_row(ui, name, about, end);
    if let Some(color) = color {
        ui.painter().rect_filled(Rect::from_min_size(row.rect.min + vec2(0.0, 6.0), vec2(3.0, row.rect.height() - 12.0)), 1.5, color);
    }
    row
}

fn button(ui: &mut Ui, id: &str, label: &str, enabled: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    ui.add_enabled_ui(enabled, |ui| ui_kit::button_at(ui, id, rect, label, Button::Normal).clicked()).inner
}

/// A small word over the picture.
struct Label {
    at: Pos2,
    text: String,
    color: Option<Color32>,
    /// 0 for what is chosen. What comes first keeps its place.
    rank: usize,
}

/// Where each of these cards goes so that none lies on another: where it belongs, or a little
/// above or below. None where there is no room; but what is chosen is always told.
fn spread(cards: &[(Rect, usize)]) -> Vec<Option<Rect>> {
    let mut order: Vec<usize> = (0..cards.len()).collect();
    order.sort_by_key(|i| cards[*i].1);
    let mut out = vec![None; cards.len()];
    let mut taken: Vec<Rect> = Vec::new();
    for i in order {
        let (card, rank) = cards[i];
        let step = card.height() + 3.0;
        let free = [0.0, 1.0, -1.0, 2.0, -2.0, 3.0, -3.0].map(|k| card.translate(vec2(0.0, k * step))).into_iter().find(|c| !taken.iter().any(|t| t.expand(1.0).intersects(*c)));
        out[i] = free.or((rank == 0).then_some(card));
        taken.extend(out[i]);
    }
    out
}

fn write(p: &egui::Painter, labels: &[Label]) {
    let t = Tokens::view();
    let laid: Vec<_> = labels.iter().map(|l| p.layout_no_wrap(l.text.clone(), egui::FontId::proportional(t.font_small), t.text)).collect();
    let cards: Vec<(Rect, usize)> = labels.iter().zip(&laid).map(|(l, text)| (Align2::CENTER_CENTER.anchor_size(l.at, text.size() + vec2(12.0, 6.0)), l.rank)).collect();
    let places = spread(&cards);
    // From a card that had to move back to where it belongs.
    for (l, card) in labels.iter().zip(&places).filter_map(|(l, c)| Some((l, (*c)?))).filter(|(l, c)| !c.contains(l.at)) {
        p.line_segment([l.at, card.center()], Stroke::new(1.0, l.color.unwrap_or(t.border)));
    }
    for ((l, text), card) in labels.iter().zip(laid).zip(places) {
        let Some(card) = card else { continue };
        p.rect(card, t.radius_sm, t.overlay, Stroke::new(1.0, l.color.unwrap_or(t.border)), StrokeKind::Inside);
        p.galley(pos2(card.left() + 6.0, card.top() + 3.0), text, t.text);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// As the program tells it: a hole in a plate, and the plate.
    pub fn told() -> Value {
        json!({ "version": 3, "current": true, "shapes": [
            { "id": 1, "name": "Top", "kind": "plane", "at": [0, 0, 5], "facing": [0, 0, 1], "along": [1, 0, 0], "size_mm": [60, 40], "points": 900, "scatter_mm": 0.04, "flatness_mm": 0.3, "most_mm": 0.08 },
            { "id": 2, "name": "Bore", "kind": "cylinder", "at": [10, 0, 2], "axis": [0, 0, 1], "diameter_mm": 8.02, "length_mm": 6, "give_or_take_mm": 0.1, "seen_degrees": 120, "hollow": true, "points": 300, "scatter_mm": 0.05, "most_mm": 0.1 },
            { "id": 4, "name": "Gone", "kind": "sphere", "lost": "Nothing like it is there any more" },
        ], "dimensions": [
            { "id": 3, "name": "Diameter 1", "what": "diameter", "of": [2], "unit": "mm", "value": 8.02, "give_or_take": 0.1, "ends": [[6, 0, 2], [14, 0, 2]], "nominal": 8, "limits": [-0.3, 0.3], "off": 0.02, "verdict": "right" },
        ] })
    }

    #[test]
    fn reads_what_was_measured() {
        let now = Inspect::read(&told()).unwrap();
        assert_eq!((now.shapes.len(), now.dimensions.len(), now.current), (3, 1, true));
        assert_eq!((now.shapes[0].said(), now.shapes[1].said(), now.shapes[2].said()), ("60 × 40 mm".into(), "Ø 8.02 mm".into(), "not found".into()));
        assert_eq!((now.shapes[0].about(), now.shapes[1].about()), ("flat to 0.30 mm".into(), "±0.10 mm, 120° seen".into()));
        assert_eq!(now.shapes[1].full(), "Hole, ±0.10 mm, points scatter 0.05 mm, only 120° of it seen. 300 points");
        assert_eq!(now.dimensions[0].full(), "Within the tolerance, 8.00 ±0.30. Measured 8.02 ±0.10 mm");
        assert_eq!((now.dimensions[0].said(), now.dimensions[0].about()), ("8.02 mm".into(), "Right: 8.00 ±0.30".into()));
        assert!(Inspect::read(&Value::Null).is_none());
    }

    #[test]
    fn tells_what_the_design_says() {
        let mut v = told();
        v["design"] = json!(5);
        v["shapes"][0]["design"] = json!({ "face": "top", "body": "Plate", "aside_mm": -0.12, "leaning_degrees": 0.1 });
        v["shapes"][1]["design"] = json!({ "face": "side", "body": "Plate", "diameter_mm": 8, "off_mm": 0.02 });
        (v["dimensions"][0]["design"], v["dimensions"][0]["nominal"], v["dimensions"][0]["verdict"]) = (json!(8), Value::Null, Value::Null);
        let mut now = Inspect::read(&v).unwrap();
        // That little of the wall was seen matters more than the design.
        assert_eq!((now.shapes[0].about(), now.shapes[1].about(), now.dimensions[0].about()), ("-0.12 mm to design".into(), "±0.10 mm, 120° seen".into(), "Design 8.00, +0.02".into()));
        now.shapes[1].seen = Some(300.0);
        assert_eq!(now.shapes[1].about(), "Design 8.00, +0.02");
        assert!(now.shapes[1].full().ends_with("Ø 8.00 mm in the design, +0.02 mm off. Face of the design: side"), "{}", now.shapes[1].full());
        assert!(now.shapes[0].full().contains("Lies 0.12 mm from its place there"));
    }

    #[test]
    fn takes_what_is_typed() {
        let of = |a: [&str; 3]| a.map(str::to_string);
        assert_eq!(wanted(false, false, &of(["", "", ""])), Ok(json!({})));
        assert_eq!(wanted(false, false, &of(["8,5", "", ""])), Ok(json!({ "nominal": 8.5, "plus": 0.1, "minus": 0.1 })));
        assert_eq!(wanted(false, false, &of(["8", "0.3", "0"])), Ok(json!({ "nominal": 8.0, "plus": 0.3, "minus": 0.0 })));
        assert_eq!(wanted(true, false, &of(["", "0.2", ""])), Ok(json!({ "plus": 0.2 })));
        assert_eq!(wanted(false, true, &of(["", "0.2", ""])), Ok(json!({ "plus": 0.2, "minus": 0.2 })));
        assert_eq!(wanted(false, true, &of(["", "", ""])), Ok(json!({})));
        assert!(wanted(false, false, &of(["eight", "", ""])).is_err() && wanted(false, false, &of(["", "0.1", ""])).is_err() && wanted(false, false, &of(["8", "0", ""])).is_err() && wanted(true, false, &of(["", "0", ""])).is_err());
    }

    #[test]
    fn datums_are_not_deleted_as_unmeasured() {
        let now = Inspect::read(&told()).unwrap();
        // The bore has a dimension.
        assert_eq!(unused(&now, &[]), (vec![1, 4], 0));
        assert_eq!(unused(&now, &[(1, 0), (2, 0)]), (vec![4], 1));
    }

    #[test]
    fn datums_say_what_they_become() {
        let now = Inspect::read(&told()).unwrap();
        assert_eq!(line_up(&[(1, 0), (2, 3), (4, 0)], &now), json!({ "datums": [{ "shape": 1 }, { "shape": 2, "along": "z" }, { "shape": 4 }] }));
        assert_eq!(line_up(&[(1, 1)], &now), json!({ "datums": [{ "shape": 1, "face": "bottom" }] }));
        // And back, without those of shapes that are not there.
        let mut v = told();
        v["datums"] = json!([{ "shape": 1, "face": "bottom" }, { "shape": 9 }, { "shape": 2, "along": "z" }, { "shape": 4 }]);
        assert_eq!(Inspect::read(&v).unwrap().datums, [(1, 1), (2, 3), (4, 0)]);
    }

    #[test]
    fn datums_can_be_pressed_before_the_card_was_drawn() {
        let mut v = told();
        let (out, asked) = channel();
        let mut f = Features { kind: 0, chosen: Vec::new(), dimension: None, what: 0, typed: Default::default(), datums: Vec::new(), told: Vec::new(), done: None, waits: 0, newest: 0, pick: false, again: None, checked: None, out, back: channel().1 };
        let now = Inspect::read(&v).unwrap();
        for (id, ..) in DATUMS {
            let (can, why) = f.can(id, &now, false);
            assert!(!can && !why.is_empty(), "{id}");
        }
        f.chosen = vec![2];
        assert!(f.can("make datum", &now, false).0 && f.can("datums undo", &now, true).0);
        // Those that were kept with the scan count at once, and the next one goes behind them.
        v["datums"] = json!([{ "shape": 1, "face": "bottom" }]);
        let now = Inspect::read(&v).unwrap();
        assert!(f.can("datums line up", &now, false).0 && f.can("make datum", &now, false).0);
        f.press_datums("make datum", &now);
        assert_eq!(asked.recv().unwrap(), ("/shape/datums", json!({ "datums": [{ "shape": 1, "face": "bottom" }, { "shape": 2 }] })));
        assert_eq!(f.can("datums line up", &now, false), (false, "Still measuring"));
        f.waits = 0;
        f.press_datums("datums line up", &now);
        assert_eq!(asked.recv().unwrap().0, "/scan/align");
    }

    #[test]
    fn labels_do_not_lie_on_one_another() {
        let card = |x: f32, y: f32| Rect::from_center_size(pos2(x, y), vec2(60.0, 20.0));
        // Twelve at one spot, the last of them chosen, and one beside them.
        let mut cards = vec![(card(100.0, 100.0), 2); 12];
        cards[11].1 = 0;
        cards.push((card(200.0, 100.0), 2));
        let places = spread(&cards);
        assert_eq!((places[11], places[12]), (Some(cards[11].0), Some(cards[12].0)));
        let there: Vec<Rect> = places.iter().flatten().copied().collect();
        assert_eq!(there.len(), 8);
        for (i, a) in there.iter().enumerate() {
            assert!(there[i + 1..].iter().all(|b| !a.intersects(*b)), "{there:?}");
        }
        // Two that are chosen are both told, whatever is in the way.
        let chosen = spread(&vec![(card(0.0, 0.0), 0); 9]);
        assert!(chosen.iter().all(Option::is_some));
    }

    #[test]
    fn lines_lie_on_the_shape() {
        let now = Inspect::read(&told()).unwrap();
        let view = View::new();
        let (lines, _) = now.shapes[1].lines(&view);
        assert_eq!(lines.len(), 3);
        for c in lines[..2].iter().flatten() {
            assert!(((c[0] - 10.0).hypot(c[1]) - 4.01).abs() < 1e-6 && ((c[2] - 2.0).abs() - 3.0).abs() < 1e-6, "{c:?}");
        }
        let (plate, _) = now.shapes[0].lines(&view);
        assert!(plate[0].iter().all(|c| (c[0].abs() - 30.0).abs() < 1e-9 && (c[1].abs() - 20.0).abs() < 1e-9 && c[2] == 5.0));
    }
}
