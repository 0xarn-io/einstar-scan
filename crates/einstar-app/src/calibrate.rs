//! Checking and making calibrations: the card with its steps, and the drawing that leads the
//! person round the board. What to do and most of what to say comes from the program, and is
//! the same as on its web page.

use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};
use serde_json::Value;
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, type_face, Button, StatusTone};

use crate::camera::{add, cross, dot, unit, V3};
use crate::status::day;
use crate::themes::{in_view, readable};

const ORANGE: Color32 = Color32::from_rgb(255, 180, 84);
const GREEN: Color32 = Color32::from_rgb(127, 220, 154);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Idle,
    /// Pictures of whatever is there are being taken.
    Look,
    /// The person is led round the board.
    Guide,
    Work,
    Done,
}

/// All there is to show, as the program tells it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Desk {
    pub scanner: bool,
    pub step: Step,
    share: f64,
    problem: Option<String>,
    pub guide: Option<Guide>,
    found: Option<Verdict>,
    /// The one in use; None for the scanner's own.
    used: Option<usize>,
    made: Vec<Made>,
}

/// What a check or a calibration gave.
#[derive(Clone, Debug, PartialEq)]
struct Verdict {
    title: String,
    text: String,
    tone: Tone,
    /// There is a new calibration to take, and it is worth it.
    offer: bool,
    worth: bool,
    /// It was made with the board.
    board: bool,
    numbers: Vec<[String; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tone {
    Good,
    Fair,
    Bad,
    Unclear,
}

#[derive(Clone, Debug, PartialEq)]
struct Made {
    name: String,
    about: String,
    /// The scanner has not been calibrated anew since.
    fits: bool,
}

/// The space round the board, in mm from its middle: x to its right, y to its lower edge, z
/// into the table.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Guide {
    hint: String,
    pub hold: bool,
    sees: bool,
    pub taken: usize,
    enough: bool,
    size: [f64; 2],
    /// Middle and radius of the dots.
    points: Vec<[f64; 3]>,
    /// Half the angle of a place, the share of its distance it is deep, and how close to the
    /// middle the scanner must point.
    limits: [f64; 3],
    places: Vec<Place>,
    here: Option<usize>,
    /// Where the scanner is, and which way its right, its lower side and its view go.
    scanner: Option<(V3, [V3; 3])>,
    /// Where the board's dots are in the left picture, as shares of it.
    pub dots: Vec<[f32; 2]>,
}

#[derive(Clone, Debug, PartialEq)]
struct Place {
    toward: V3,
    away: f64,
    done: bool,
    next: bool,
}

fn list<const N: usize>(v: &Value) -> [f64; N] {
    std::array::from_fn(|k| v[k].as_f64().unwrap_or(0.0))
}

impl Desk {
    pub fn read(v: &Value) -> Self {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let step = match v["step"].as_str() {
            Some("look") => Step::Look,
            Some("guide") => Step::Guide,
            Some("work") => Step::Work,
            Some("done") => Step::Done,
            _ => Step::Idle,
        };
        let made = v["made"].as_array().into_iter().flatten().map(|m| Made {
            name: format!("{} {}", if m["about"]["board"] == true { "Board," } else { "Corrected" }, day(&text(&m["at"]))),
            about: match m["about"]["rows_after_px"].as_f64() {
                _ if m["fits"] != true => "Made before the scanner was last calibrated".into(),
                Some(px) => format!("Rows {px} px apart"),
                None => String::new(),
            },
            fits: m["fits"] == true,
        });
        Desk {
            scanner: v["scanner"] == true,
            step,
            share: v["share"].as_f64().unwrap_or(0.0),
            problem: v["problem"].as_str().map(str::to_string),
            guide: v["guide"].is_object().then(|| Guide::read(&v["guide"])),
            found: if v["outcome"].is_object() { Some(outcome(&v["outcome"])) } else { v["found"].is_object().then(|| found(&v["found"])) },
            used: v["used"].as_u64().map(|n| n as usize),
            made: made.collect(),
        }
    }

    /// The name of the calibration in use.
    pub fn in_use(&self) -> String {
        match self.used.and_then(|n| self.made.get(n)) {
            Some(made) => made.name.clone(),
            None if self.scanner => "The scanner's own".into(),
            None => "The scanner is not connected".into(),
        }
    }

    /// The scanner or the program is at work for this.
    pub fn busy(&self) -> bool {
        matches!(self.step, Step::Look | Step::Guide | Step::Work)
    }
}

impl Guide {
    fn read(g: &Value) -> Self {
        let all = |v: &Value| v.as_array().cloned().unwrap_or_default();
        let s = &g["scanner"];
        Guide {
            hint: g["hint"].as_str().unwrap_or_default().to_string(),
            hold: g["hold"] == true,
            sees: g["sees"] == true,
            taken: g["taken"].as_u64().unwrap_or(0) as usize,
            enough: g["enough"] == true,
            size: list(&g["board"]["size"]),
            points: all(&g["board"]["points"]).iter().map(list).collect(),
            limits: ["angle_deg", "share", "aim_mm"].map(|k| g["limits"][k].as_f64().unwrap_or(0.0)),
            places: all(&g["places"]).iter().map(|p| Place { toward: list(&p["toward"]), away: p["away"].as_f64().unwrap_or(0.0), done: p["done"] == true, next: p["next"] == true }).collect(),
            here: g["here"].as_u64().map(|n| n as usize),
            scanner: s.is_object().then(|| (list(&s["at"]), std::array::from_fn(|k| list(&s["axes"][k])))),
            dots: all(&g["dots"]).iter().map(|d| list::<2>(d)).map(|[x, y]| [(x / 1280.0) as f32, (y / 1024.0) as f32]).collect(),
        }
    }
}

/// The words round the numbers are those of the web page.
fn found(f: &Value) -> Verdict {
    let number = |k: &str| f[k].as_f64();
    let (taken, offer) = (f["taken"] == true, f["correction"] == true);
    let verdict = f["verdict"].as_str().unwrap_or_default();
    let mut numbers = Vec::new();
    let mut say = |name: &str, value: String, what: &str| numbers.push([name.to_string(), value, what.to_string()]);
    if let Some(after) = number("rows_after_px") {
        let before = number("rows_px").map_or("Too far apart to match".to_string(), |v| format!("{v} px"));
        let value = if offer { format!("{before}, corrected {after} px") } else if taken { format!("{after} px") } else { before };
        say("The two infrared pictures", value, "How far their rows are apart. Up to 0.45 is good.");
    }
    if let Some(mm) = number("color_mm") {
        say("Colour beside the shape", format!("{mm} mm"), "At 300 mm distance. Up to 1 mm is good.");
    }
    if let Some(mm) = number("flat_mm") {
        say("Flat things", format!("flat to {mm} mm"), "At 300 mm distance. Only means something when a table or wall was in view.");
    }
    if matches!(verdict, "good" | "shifted") {
        let value = match (f["distance_corrected"] == true, taken) {
            (true, true) => "corrected",
            (true, false) => "off, can be corrected",
            _ => "nothing wrong seen",
        };
        say("Distances", value.into(), "At 300 mm distance, errors up to about 2 mm can stay unseen without a board.");
    }
    let tone = match verdict {
        _ if taken || f["fine"] == true => Tone::Good,
        "good" => Tone::Good,
        "shifted" => Tone::Fair,
        "board" => Tone::Bad,
        _ => Tone::Unclear,
    };
    Verdict { title: f["title"].as_str().unwrap_or_default().into(), text: f["text"].as_str().unwrap_or_default().into(), tone, offer, worth: true, board: false, numbers }
}

fn outcome(o: &Value) -> Verdict {
    let pair = |key: &str, unit: &str| match (o["before"][key].as_f64(), o["after"][key].as_f64()) {
        (Some(a), Some(b)) => format!("{a} → {b} {unit}"),
        _ => "not seen".to_string(),
    };
    let numbers = [
        ("The two infrared pictures", pair("rows_px", "px"), "How far their rows are apart on the board, before and with the new calibration. Less is better."),
        ("Between dots of the board", pair("distance_mm", "mm"), "How far off measured distances are."),
        ("Colour beside the shape", pair("color_mm", "mm"), "At 300 mm distance."),
        ("What changes", format!("up to {} mm", o["change_mm"][1].as_f64().unwrap_or(0.0)), "In distances of 300 mm."),
    ];
    Verdict {
        title: o["title"].as_str().unwrap_or_default().into(),
        text: o["text"].as_str().unwrap_or_default().into(),
        tone: if o["kind"] == "worse" { Tone::Fair } else { Tone::Good },
        offer: o["correction"] == true,
        worth: o["kind"] != "same",
        board: true,
        numbers: numbers.map(|(name, value, what)| [name.to_string(), value, what.to_string()]).into(),
    }
}

/// What was pressed on the card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    /// Something below /calibrate/ with its query.
    Send(&'static str, &'static str),
    /// One of the calibrations made here, by its number.
    Use(usize),
    /// The sheet with the dots, as a file to print.
    Sheet,
    Leave,
}

/// The card's content.
pub fn panel(ui: &mut Ui, desk: &Desk, saving: bool) -> Option<Press> {
    let t = Tokens::get();
    let (mut press, busy) = (None, desk.busy());
    if !busy && ui_kit::text_button(ui, "‹ Back", true).clicked() {
        press = Some(Press::Leave);
    }
    let found = desk.found.as_ref().filter(|_| !busy);
    let color = match found.map(|f| f.tone) {
        Some(Tone::Good) => t.agent_ok,
        Some(Tone::Fair) => t.warning,
        Some(Tone::Bad) => t.error,
        None if busy => t.form_primary,
        _ => t.icon.gamma_multiply(0.6),
    };
    let (title, text) = match (desk.step, &desk.guide, found) {
        (Step::Look, ..) => ("Taking pictures".to_string(), "Move the scanner slowly over things with edges and patterns, 30 to 50 cm away. A table with a few things on it is best."),
        (Step::Work, ..) => ("Working it out".into(), "The lights are off; you can put the scanner down. This takes a few seconds."),
        (Step::Guide, Some(g), _) => (
            format!("{} of {} pictures", g.taken, g.places.len()),
            "Lay the board on the table with its dots up. Bring the scanner into the orange shape, point it at the middle and hold still: the picture is taken by itself, with a beep. Drag the drawing to turn it.",
        ),
        (.., Some(f)) => (f.title.clone(), f.text.as_str()),
        _ => (
            "How good is it?".into(),
            match &desk.problem {
                Some(problem) => problem.as_str(),
                None if desk.scanner => "No board needed. Point the scanner at a table with a few things on it, from 30 to 50 cm away, and press Check.",
                None => "There is no scanner. Plug it in and press Connect.",
            },
        ),
    };
    ui.horizontal_top(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(12.0, 18.0), Sense::hover());
        ui.painter().circle_filled(dot.center(), 5.0, readable(color, t.panel, 3.0));
        ui.add(egui::Label::new(RichText::new(title).font(type_face::semibold(t.font_heading)).color(t.text)).wrap());
    });
    ui_kit::status_line(ui, text, StatusTone::Dim);
    if busy {
        let share = desk.guide.as_ref().map_or(desk.share, |g| g.taken as f64 / g.places.len().max(1) as f64);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
        let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), 5.0));
        ui.painter().rect_filled(bar, 2.5, t.border);
        // How long the board's pictures take is not known: something moves meanwhile.
        let (from, to) = if desk.step == Step::Work && share == 0.0 {
            ui.ctx().request_repaint();
            let at = (ui.input(|i| i.time) * 0.7) % 1.3;
            (at - 0.3, at)
        } else {
            (0.0, share)
        };
        let [from, to] = [from, to].map(|k| bar.left() + bar.width() * k.clamp(0.0, 1.0) as f32);
        ui.painter().rect_filled(Rect::from_x_y_ranges(from..=to, bar.y_range()), 2.5, readable(t.form_primary, t.border, 2.0));
    }
    for [name, value, what] in found.iter().flat_map(|f| &f.numbers) {
        ui.add_space(4.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        for (text, font, color) in [(name, FontId::proportional(t.font_small), t.text_dim), (value, type_face::medium(t.font_label), t.text), (what, FontId::proportional(t.font_small), t.text_dim)] {
            ui.add(egui::Label::new(RichText::new(text).font(font).color(color)).wrap());
        }
    }
    ui.spacing_mut().item_spacing.y = t.form_gap_y;
    ui.add_space(4.0);
    let mut wide = |ui: &mut Ui, label: &str, first: bool, enabled: bool, does: Press| {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        ui.add_enabled_ui(enabled, |ui| {
            if ui_kit::button_at(ui, label, rect, label, if first { Button::Primary } else { Button::Normal }).clicked() {
                press = Some(does);
            }
        });
    };
    let new = found.filter(|f| f.offer);
    if let Some(f) = new {
        wide(ui, if f.board { "Use the new one" } else { "Use the correction" }, f.worth, true, Press::Send("use", "new"));
        if f.board {
            wide(ui, "Keep the old one", !f.worth, true, Press::Send("stop", ""));
        }
    }
    if busy {
        if desk.guide.as_ref().is_some_and(|g| g.enough) {
            wide(ui, "Finish with these", false, true, Press::Send("finish", ""));
        }
        wide(ui, "Stop", false, true, Press::Send("stop", ""));
        return press;
    }
    if !new.is_some_and(|f| f.board) {
        wide(ui, if found.is_some() { "Check again" } else { "Check" }, new.is_none(), desk.scanner, Press::Send("check", ""));
    }
    if desk.scanner {
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "With the board");
        ui_kit::status_line(ui, "For when the check says so, or for the best the scanner can do. It leads you round the board and takes 15 pictures by itself.", StatusTone::Dim);
        wide(ui, "I have the scanner's board", false, true, Press::Send("board", ""));
        wide(ui, "I printed the sheet", false, true, Press::Send("board", "printed"));
        wide(ui, "Save the sheet to print…", false, !saving, Press::Sheet);
        ui_kit::status_line(ui, "The scanner's own board is more exact than a printed sheet.", StatusTone::Dim);
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "Calibration in use");
        let mut line = |ui: &mut Ui, name: &str, about: &str, used: bool, fits: bool, does: Press| {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
            let p = ui.painter().with_clip_rect(rect);
            p.rect_stroke(rect, t.radius_md, Stroke::new(1.0, if used { readable(t.form_primary, t.panel, 2.5) } else { t.border }), StrokeKind::Inside);
            p.text(rect.left_top() + vec2(8.0, 5.0), Align2::LEFT_TOP, name, FontId::proportional(t.font_label), t.text);
            p.text(rect.left_top() + vec2(8.0, 23.0), Align2::LEFT_TOP, about, FontId::proportional(t.font_small), t.text_dim);
            let end = Rect::from_min_max(pos2(rect.right() - 54.0, rect.top() + 7.0), rect.max - vec2(7.0, 7.0));
            if used {
                p.rect_filled(end, 0.0, t.panel);
                p.text(end.right_center(), Align2::RIGHT_CENTER, "In use", type_face::medium(t.font_small), readable(t.form_primary, t.panel, 4.5));
            } else if fits && ui_kit::button_at(ui, name, end, "Use", Button::Normal).clicked() {
                press = Some(does);
            }
        };
        for (n, m) in desk.made.iter().enumerate().rev() {
            line(ui, &m.name, &m.about, desk.used == Some(n), m.fits, Press::Use(n));
        }
        line(ui, "The scanner's own", "Never changed from here", desk.used.is_none(), true, Press::Send("use", "factory"));
    }
    press
}

/// The drawing of the space round the board, and from where it is looked at.
pub struct Room {
    /// Follows where the scanner is held at the beginning, and then the mouse.
    turn: Option<f64>,
    tip: f64,
    /// The scanner, a little behind so that it moves smoothly.
    scanner: Option<(V3, [V3; 3])>,
    /// When each place was done.
    since: Vec<Option<f64>>,
}

impl Default for Room {
    fn default() -> Self {
        Room { turn: None, tip: 0.62, scanner: None, since: Vec::new() }
    }
}

/// How the space round the board gets onto the screen.
struct Look {
    right: V3,
    ahead: V3,
    down: V3,
    middle: Pos2,
    zoom: f64,
}

/// What is looked at, and from how far.
const CENTRE: V3 = [0.0, 0.0, -235.0];
const FAR: f64 = 1500.0;

impl Look {
    fn new(turn: f64, tip: f64, room: Rect) -> Self {
        let ((s, c), (st, ct)) = (turn.sin_cos(), tip.sin_cos());
        let (right, ahead) = ([c, -s, 0.0], [-s * ct, -c * ct, st]);
        Look { right, ahead, down: cross(ahead, right), middle: room.center(), zoom: f64::from(room.width() / 560.0).min(f64::from(room.height() / 660.0)) * FAR }
    }

    fn eye(&self) -> V3 {
        add(CENTRE, self.ahead, -FAR)
    }

    fn deep(&self, p: V3) -> f64 {
        dot(add(p, CENTRE, -1.0), self.ahead) + FAR
    }

    fn see(&self, p: V3) -> Pos2 {
        let (q, k) = (add(p, CENTRE, -1.0), self.zoom / self.deep(p));
        self.middle + vec2((dot(q, self.right) * k) as f32, (dot(q, self.down) * k) as f32)
    }

    fn all(&self, points: &[V3]) -> Vec<Pos2> {
        points.iter().map(|p| self.see(*p)).collect()
    }
}

fn scaled(v: V3, k: f64) -> V3 {
    v.map(|x| x * k)
}

fn ring(middle: V3, a: V3, b: V3, n: usize) -> Vec<V3> {
    (0..n).map(|i| (i as f64 / n as f64 * std::f64::consts::TAU).sin_cos()).map(|(s, c)| add(add(middle, a, c), b, s)).collect()
}

/// The line round some points on the screen.
fn outline(mut points: Vec<Pos2>) -> Vec<Pos2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    let half = |points: &mut dyn Iterator<Item = &Pos2>| {
        let mut out: Vec<Pos2> = Vec::new();
        for p in points {
            while let [.., a, b] = out[..]
                && (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x) <= 0.0
            {
                out.pop();
            }
            out.push(*p);
        }
        out.pop();
        out
    };
    let mut all = half(&mut points.iter());
    all.extend(half(&mut points.iter().rev()));
    all
}

/// A soft shadow on the table under something.
fn shadow(p: &Painter, look: &Look, [x, y]: [f64; 2], size: f64, strength: f32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(look.see([x, y, 0.0]), Color32::from_black_alpha((strength * 255.0) as u8));
    for at in look.all(&ring([x, y, 0.0], [size, 0.0, 0.0], [0.0, size, 0.0], 40)) {
        mesh.colored_vertex(at, Color32::TRANSPARENT);
    }
    (1..=40).for_each(|i| mesh.add_triangle(0, i, i % 40 + 1));
    p.add(Shape::mesh(mesh));
}

impl Room {
    /// Draws it all, leaves room for the words above, and turns with the mouse.
    pub fn show(&mut self, ui: &mut Ui, whole: Rect, free: Rect, g: &Guide, now: f64) {
        let t = Tokens::view();
        let response = ui.interact(whole, egui::Id::unique("room round the board"), Sense::drag()).on_hover_cursor(egui::CursorIcon::Grab);
        if response.dragged() {
            let by = response.drag_delta();
            self.turn = Some(self.turn.unwrap_or(0.0) + f64::from(by.x) * 0.008);
            self.tip = (self.tip + f64::from(by.y) * 0.006).clamp(0.1, 1.5);
        }
        let p = ui.painter().with_clip_rect(whole);
        p.rect_filled(whole, 0.0, t.viewport_top);
        if let Some((at, axes)) = g.scanner {
            let k = 1.0 - (-13.0 * f64::from(ui.input(|i| i.stable_dt)).min(0.1)).exp();
            self.scanner = Some(match self.scanner {
                Some((was, ways)) => (add(was, add(at, was, -1.0), k), std::array::from_fn(|i| unit(add(ways[i], add(axes[i], ways[i], -1.0), k)))),
                None => (at, axes),
            });
            // The lower side of the scanner is where the person stands.
            self.turn.get_or_insert(axes[1][0].atan2(axes[1][1]));
        }

        // The words are read from where one stands with the scanner.
        let hint = p.layout(g.hint.clone(), type_face::semibold(32.0), if g.hold { in_view(GREEN) } else { t.text }, (free.width() - 40.0).max(100.0));
        let below = free.top() + 16.0 + hint.size().y;
        let look = Look::new(self.turn.unwrap_or(0.0), self.tip, Rect::from_min_max(pos2(free.left(), below), free.max));
        let seen = g.scanner.is_some() && self.scanner.is_some();
        self.board(&p, &look, g, seen);
        self.places(&p, &look, g, seen, now);
        p.galley(pos2(free.center().x - hint.size().x / 2.0, free.top() + 12.0), hint, t.text);
        ui.ctx().request_repaint();
    }

    /// The plate on the table with its dots, and where the scanner points.
    fn board(&self, p: &Painter, look: &Look, g: &Guide, seen: bool) {
        let [w, h] = g.size.map(|v| v / 2.0);
        let corners = [[-w, -h], [w, -h], [w, h], [-w, h]];
        shadow(p, look, [0.0, 0.0], 210.0, 0.4);
        for (i, [x, y]) in corners.into_iter().enumerate() {
            let [u, v] = corners[(i + 1) % 4];
            // Only the sides that face the eye.
            if dot([(x + u) / w, (y + v) / h, 0.0], add(look.eye(), [x, y, 0.0], -1.0)) > 0.0 {
                p.add(Shape::convex_polygon(look.all(&[[x, y, 0.0], [u, v, 0.0], [u, v, 7.0], [x, y, 7.0]]), Color32::from_rgb(141, 149, 163), Stroke::NONE));
            }
        }
        p.add(Shape::convex_polygon(look.all(&corners.map(|[x, y]| [x, y, 0.0])), Color32::from_rgb(223, 227, 234), Stroke::NONE));
        let flat = |x: f64, y: f64, r: f64| look.all(&ring([x, y, 0.0], [r, 0.0, 0.0], [0.0, r, 0.0], 24));
        for [x, y, r] in &g.points {
            p.add(Shape::convex_polygon(flat(*x, *y, 2.0 * r), Color32::from_rgb(58, 65, 78), Stroke::NONE));
            p.add(Shape::convex_polygon(flat(*x, *y, *r), Color32::WHITE, Stroke::NONE));
        }
        if let Some(hit) = self.hit().filter(|_| seen) {
            let color = if hit[0].hypot(hit[1]) < g.limits[2] { Color32::from_rgb(47, 138, 80) } else { Color32::from_rgb(194, 106, 18) };
            p.add(Shape::closed_line(flat(0.0, 0.0, g.limits[2]), Stroke::new(2.0, color)));
            p.add(Shape::convex_polygon(flat(hit[0], hit[1], 7.0), color, Stroke::NONE));
        }
        if let Some((at, _)) = self.scanner {
            shadow(p, look, [at[0], at[1]], 95.0, if seen { 0.32 } else { 0.12 });
        }
    }

    /// Where the scanner's view meets the table.
    fn hit(&self) -> Option<V3> {
        let (at, [.., ahead]) = self.scanner?;
        (ahead[2] > 0.05).then(|| add(at, ahead, -at[2] / ahead[2]))
    }

    /// The places to hold the scanner at, and the scanner between them.
    fn places(&mut self, p: &Painter, look: &Look, g: &Guide, seen: bool, now: f64) {
        // Rays on which the places lie, so that they read as ways to go out.
        for (i, place) in g.places.iter().enumerate() {
            if g.places[..i].iter().any(|o| o.toward == place.toward) {
                continue;
            }
            let aways = || g.places.iter().filter(|o| o.toward == place.toward).map(|o| o.away);
            let ends = [aways().fold(f64::MAX, f64::min), aways().fold(0.0, f64::max)].map(|d| look.see(scaled(place.toward, d)));
            p.line_segment(ends, Stroke::new(1.0, in_view(Tokens::view().text_dim).gamma_multiply(0.3)));
        }
        self.since.resize(g.places.len(), None);
        let goal = g.here.or_else(|| g.places.iter().position(|q| q.next)).filter(|k| *k < g.places.len());
        // From far to near; the scanner is one of them.
        let mut order: Vec<(f64, Option<usize>)> = g.places.iter().enumerate().map(|(i, q)| (look.deep(scaled(q.toward, q.away)), Some(i))).collect();
        order.extend(self.scanner.map(|(at, _)| (look.deep(at), None)));
        order.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (deep, what) in order {
            let Some(i) = what else {
                self.body(p, look, g, seen);
                continue;
            };
            let place = &g.places[i];
            if Some(i) == goal {
                space(p, look, g, place);
                continue;
            }
            let at = look.see(scaled(place.toward, place.away));
            let size = (look.zoom / deep) as f32;
            if !place.done {
                self.since[i] = None;
                p.circle_filled(at, 4.0 * size, in_view(Color32::from_rgb(120, 130, 146)));
                continue;
            }
            // A tick lands with a little swing when its picture has just been taken.
            let age = ((now - *self.since[i].get_or_insert(now)) / 0.45).min(1.0) as f32;
            let r = 11.0 * size * (1.0 + 1.2 * (1.0 - age).powi(4));
            p.circle_filled(at, r, Color32::from_rgb(79, 176, 109));
            p.line(vec![at + vec2(-0.42, 0.04) * r, at + vec2(-0.1, 0.36) * r, at + vec2(0.45, -0.32) * r], Stroke::new((r * 0.24).max(1.5), Color32::WHITE));
        }
        // The way to go, on top of everything.
        if let (Some((at, _)), Some(k), true) = (self.scanner, goal, seen && !g.hold) {
            let (a, b) = (look.see(at), look.see(scaled(g.places[k].toward, g.places[k].away)));
            let (long, way) = ((b - a).length(), (b - a).normalized());
            if long > 26.0 {
                let mut on = ((now * 36.0) % 12.0) as f32;
                let orange = in_view(ORANGE);
                // Never endless, however wrong a place is.
                while on < long.min(4000.0) - 15.0 {
                    p.circle_filled(a + way * on, 2.0, orange);
                    on += 12.0;
                }
                let (tail, side) = (b - way * 15.0, Vec2::new(-way.y, way.x) * 9.0);
                p.add(Shape::convex_polygon(vec![b, tail + side, tail - side], orange, Stroke::NONE));
            }
        }
    }

    /// The scanner: a rounded bar about as big as the real one. It is bulged nowhere inwards, so
    /// whatever faces the eye can be drawn in any order.
    fn body(&self, p: &Painter, look: &Look, g: &Guide, seen: bool) {
        const SIDES: usize = 36;
        let Some((at, [ax, ay, az])) = self.scanner else { return };
        // Where it was last seen, while the board is out of view.
        let faded = |c: Color32| if seen { c } else { c.gamma_multiply(0.3) };
        if let Some(hit) = self.hit().filter(|_| seen) {
            p.line_segment([look.see(at), look.see(hit)], Stroke::new(2.0, Tokens::view().text.gamma_multiply(0.24)));
        }
        let round = |z: f64, share: f64| -> Vec<V3> {
            (0..SIDES)
                .map(|i| {
                    let (s, c) = (i as f64 / SIDES as f64 * std::f64::consts::TAU).sin_cos();
                    let bend = |v: f64| v.signum() * v.abs().powf(0.55);
                    add(add(add(at, ax, 108.0 * share * bend(c)), ay, (54.0 * share - 27.0) * bend(s)), az, z)
                })
                .collect()
        };
        let rings = [round(-46.0, 0.93), round(-38.0, 0.99), round(-8.0, 1.0), round(0.0, 0.95)];
        let light = unit(add(add([0.0, 0.0, -1.0], look.right, -0.5), look.ahead, -0.35));
        let centre = add(at, az, -23.0);
        let face = |points: &[V3], base: [f64; 3]| {
            let mut out = unit(cross(add(points[1], points[0], -1.0), add(points[2], points[0], -1.0)));
            if dot(out, add(points[0], centre, -1.0)) < 0.0 {
                out = scaled(out, -1.0);
            }
            if dot(out, add(look.eye(), points[0], -1.0)) <= 0.0 {
                return false;
            }
            let shade = 0.42 + 0.58 * dot(out, light).max(0.0);
            let [r, g, b] = base.map(|v| (v * shade) as u8);
            let color = faded(Color32::from_rgb(r, g, b));
            // Its edges stay sharp, so that no lines show between the many small ones.
            let mut mesh = egui::Mesh::default();
            look.all(points).into_iter().for_each(|q| mesh.colored_vertex(q, color));
            (2..points.len() as u32).for_each(|k| mesh.add_triangle(0, k - 1, k));
            p.add(Shape::mesh(mesh));
            true
        };
        for pair in rings.windows(2) {
            for i in 0..SIDES {
                let j = (i + 1) % SIDES;
                face(&[pair[0][i], pair[1][i], pair[1][j], pair[0][j]], [208.0, 214.0, 224.0]);
            }
        }
        let round = |x: f64, z: f64, r: f64, color: Color32| {
            let on = ring(add(add(at, ax, x), az, z), scaled(ax, r), scaled(ay, r), 24);
            p.add(Shape::convex_polygon(look.all(&on), faded(color), Stroke::NONE));
        };
        if face(&rings[0], [222.0, 227.0, 235.0]) {
            // Its back: three buttons, and the light that shows the same as on the real one.
            [-20.0, 0.0, 20.0].into_iter().for_each(|x| round(x, -46.0, 6.0, Color32::from_rgb(119, 128, 143)));
            round(46.0, -46.0, 5.0, if g.hold { Color32::from_rgb(53, 196, 106) } else if g.sees { Color32::from_rgb(63, 143, 240) } else { Color32::from_rgb(255, 90, 74) });
        }
        if face(&rings[3], [62.0, 70.0, 84.0]) {
            [-80.0, 0.0, 80.0].into_iter().for_each(|x| round(x, 0.0, 12.0, Color32::from_rgb(20, 24, 31)));
        }
    }
}

/// Exactly the space in which a picture counts, as one solid.
fn space(p: &Painter, look: &Look, g: &Guide, place: &Place) {
    let color = in_view(if g.hold { GREEN } else { ORANGE });
    let wide = g.limits[0].to_radians().tan();
    let a = unit(cross(place.toward, [0.0, 1.0, 0.0]));
    let b = cross(place.toward, a);
    let cut = |share: f64| {
        let d = place.away * share;
        look.all(&ring(scaled(place.toward, d), scaled(a, d * wide), scaled(b, d * wide), 40))
    };
    let outer = cut(1.0 + g.limits[1]);
    let shape = outline([outer.clone(), cut(1.0 - g.limits[1])].concat());
    let (top, bottom) = shape.iter().fold((f32::MAX, f32::MIN), |(a, b), q| (a.min(q.y), b.max(q.y)));
    let (strong, weak) = if g.hold { (0.5, 0.26) } else { (0.34, 0.1) };
    let mut fill = egui::Mesh::default();
    for q in &shape {
        fill.colored_vertex(*q, color.gamma_multiply(strong + (weak - strong) * (q.y - top) / (bottom - top).max(1.0)));
    }
    (2..shape.len() as u32).for_each(|k| fill.add_triangle(0, k - 1, k));
    p.add(Shape::mesh(fill));
    p.add(Shape::closed_line(shape, Stroke::new(2.5, color)));
    p.add(Shape::closed_line(outer, Stroke::new(1.25, color.gamma_multiply(0.7))));
}

/// A short tone when a picture was taken, higher for the last one: the eyes are on the board then.
pub fn beep(last: bool) {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn Beep(hertz: u32, ms: u32) -> i32;
        }
        // It returns only when the tone is over.
        std::thread::spawn(move || unsafe { Beep(if last { 1320 } else { 880 }, 180) });
    }
    #[cfg(not(windows))]
    let _unused = last;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_what_was_found() {
        let found = json!({ "verdict": "shifted", "title": "A little off", "text": "x", "correction": true, "taken": false, "rows_px": 1.12, "rows_after_px": 0.11, "color_mm": 0.4, "flat_mm": null, "distance_corrected": false });
        let made = json!([{ "at": "2026-12-31 20-45-14", "about": { "board": true, "rows_after_px": 0.1 }, "fits": true }, { "at": "2026-12-30 20-45-14", "about": {}, "fits": false }]);
        let d = Desk::read(&json!({ "scanner": true, "step": "done", "share": 1.0, "problem": null, "guide": null, "outcome": null, "found": found, "used": 0, "made": made }));
        let f = d.found.clone().unwrap();
        assert!(!d.busy() && f.offer && !f.board && f.tone == Tone::Fair && d.used == Some(0));
        let values: Vec<&str> = f.numbers.iter().map(|n| n[1].as_str()).collect();
        assert_eq!(values, ["1.12 px, corrected 0.11 px", "0.4 mm", "nothing wrong seen"]);
        assert_eq!((d.made[0].name.as_str(), d.made[0].about.as_str(), d.made[0].fits), ("Board, 31 Dec 2026, 20:45", "Rows 0.1 px apart", true));
        // Off, but what every start of the scanner takes out by itself.
        let fine = Desk::read(&json!({ "step": "done", "found": { "verdict": "shifted", "correction": true, "taken": false, "fine": true } }));
        assert_eq!(fine.found.unwrap().tone, Tone::Good);
        assert!(!d.made[1].fits && d.made[1].name.starts_with("Corrected 30 Dec"));

        let side = |v: Value| json!({ "rows_px": 1.0, "distance_mm": 0.2, "color_mm": v });
        let outcome = json!({ "kind": "same", "title": "Nothing has changed", "text": "x", "correction": true, "before": side(json!(0.5)), "after": side(Value::Null), "change_mm": [0.1, 0.3] });
        let o = Desk::read(&json!({ "step": "done", "outcome": outcome, "found": null })).found.unwrap();
        assert!(o.offer && o.board && !o.worth && o.tone == Tone::Good);
        assert_eq!((o.numbers[0][1].as_str(), o.numbers[2][1].as_str(), o.numbers[3][1].as_str()), ("1 → 1 px", "not seen", "up to 0.3 mm"));
        assert_eq!(Desk::read(&Value::Null), Desk::default());
    }

    #[test]
    fn reads_where_to_go() {
        let guide = json!({
            "hint": "Hold still", "hold": true, "here": 1, "sees": true, "taken": 3, "enough": false,
            "board": { "size": [150.0, 230.0], "points": [[1.0, 2.0, 3.0]] }, "limits": { "angle_deg": 8.0, "share": 0.1, "aim_mm": 40.0 },
            "places": [{ "toward": [0.0, 0.0, -1.0], "away": 300.0, "done": true, "next": false }, { "toward": [0.0, 0.5, -0.8], "away": 400.0, "done": false, "next": true }],
            "scanner": { "at": [1.0, 2.0, -300.0], "axes": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], "away": 300 }, "dots": [[640.0, 512.0]],
        });
        let d = Desk::read(&json!({ "step": "guide", "guide": guide }));
        let g = d.guide.as_ref().unwrap();
        assert!(d.busy() && g.hold && g.places[0].done && g.places[1].next);
        assert_eq!((g.here, g.dots[0], g.scanner.unwrap().0), (Some(1), [0.5, 0.5], [1.0, 2.0, -300.0]));
    }

    #[test]
    fn looks_at_the_board_from_above_and_from_the_persons_side() {
        let look = Look::new(0.0, 0.62, Rect::from_min_size(Pos2::ZERO, vec2(560.0, 660.0)));
        assert!((look.see(CENTRE) - pos2(280.0, 330.0)).length() < 1e-3);
        // Its right is to the right, its lower edge nearer, and what is above the table higher.
        let middle = look.see([0.0; 3]);
        assert!(look.see([50.0, 0.0, 0.0]).x > middle.x && look.see([0.0, 50.0, 0.0]).y > middle.y && look.see([0.0, 0.0, -50.0]).y < middle.y);
        assert!(look.deep([0.0, 50.0, 0.0]) < look.deep([0.0; 3]));
    }

    #[test]
    fn goes_round_points() {
        let square = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0), (2.0, 2.0), (1.0, 3.0)].map(|(x, y)| pos2(x, y));
        let mut round = outline(square.to_vec());
        round.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        assert_eq!(round, [(0.0, 0.0), (0.0, 4.0), (4.0, 0.0), (4.0, 4.0)].map(|(x, y)| pos2(x, y)));
    }
}
