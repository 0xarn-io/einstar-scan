//! Getting the mesh ready to be printed: the card with the answer whether it is, one line for
//! each thing a print needs, and what to press when one of them is not so.

use egui::Ui;
use serde_json::Value;
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, Button, Segments, StatusTone};

use crate::camera::V3;
use crate::edit::pair;
use crate::status::count;

/// What the program found when the mesh was last looked at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Print {
    /// It can be printed.
    pub ready: bool,
    rows: Vec<Row>,
    size: [f64; 3],
    volume: Option<f64>,
    /// What making it printable did, in lines to read.
    done: Vec<String>,
    /// Where it is too thin.
    pub thin: Vec<Thin>,
    /// What it was held against.
    of: (Option<String>, Numbers),
}

/// The thinnest wall, the narrowest gap and the opening a hollow needs, in mm.
type Numbers = [Option<f64>; 3];
const KEYS: [&str; 3] = ["wall_mm", "gap_mm", "opening_mm"];

/// A way of printing, with the numbers that are usual for it. They are the program's own.
#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    id: String,
    name: String,
    usual: Numbers,
}

impl Process {
    pub fn list(v: &Value) -> Vec<Self> {
        let one = |v: &Value| Some(Process { id: v["id"].as_str()?.into(), name: v["name"].as_str()?.into(), usual: KEYS.map(|k| v[k].as_f64()) });
        v.as_array().into_iter().flatten().filter_map(one).collect()
    }
}

/// One such place: how thick it is, and how large.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thin {
    pub at: V3,
    pub mm: f64,
    pub mm2: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    id: String,
    /// None: not known yet, or only good to know.
    ok: Option<bool>,
    say: String,
}

impl Print {
    pub fn read(v: &Value) -> Option<Self> {
        let check = v["check"].as_object()?;
        let number = |k: &str| check.get(k).and_then(Value::as_f64);
        let rows = check.get("list")?.as_array()?.iter().map(|r| Row { id: r["id"].as_str().unwrap_or_default().into(), ok: r["ok"].as_bool(), say: r["say"].as_str().unwrap_or_default().into() });
        Some(Print {
            ready: check.get("ready").is_some_and(|r| *r == true),
            rows: rows.collect(),
            size: std::array::from_fn(|k| check.get("size_mm").and_then(|s| s[k].as_f64()).unwrap_or(0.0)),
            volume: number("volume_cm3"),
            done: told(&v["done"]),
            thin: check.get("spots").and_then(Value::as_array).into_iter().flatten().filter_map(|s| Some(Thin { at: [s["at"][0].as_f64()?, s["at"][1].as_f64()?, s["at"][2].as_f64()?], mm: s["mm"].as_f64()?, mm2: s["mm2"].as_f64()? })).collect(),
            of: (check.get("for").and_then(Value::as_str).map(str::to_string), KEYS.map(number)),
        })
    }

    /// Nothing is in the way but thin places. A person has to judge those; no press mends them.
    fn only_thin(&self) -> bool {
        !self.ready && self.rows.iter().all(|r| r.ok != Some(false) || r.id == "walls")
    }
}

/// What someone wants to know after a mesh was made printable.
fn told(done: &Value) -> Vec<String> {
    let number = |k: &str| done[k].as_f64().unwrap_or(0.0);
    if !done.is_object() {
        return Vec::new();
    }
    let mut all = vec![format!("{:.0} % of the surface was not scanned and is made up.", number("made_up_share") * 100.0)];
    if let Some(moved) = done["moved_mm"][1].as_f64() {
        all.push(format!("What was scanned moved by {moved:.2} mm at most, but for the last 5 %."));
    }
    if number("lost_share") >= 0.005 {
        all.push(format!("{:.1} % of what was scanned is not in it any more, as it was too thin or loose.", number("lost_share") * 100.0));
    }
    for (key, one, more) in [("others", "1 loose part was left out.", "loose parts were left out."), ("hollows", "1 hollow inside was filled.", "hollows inside were filled.")] {
        match done[key].as_u64().unwrap_or(0) {
            0 => {}
            1 => all.push(one.into()),
            n => all.push(format!("{} {more}", count(n))),
        }
    }
    all
}

/// What is set on the card.
pub struct Settings {
    foot: usize,
    /// How it will be printed, one of the program's list.
    how: usize,
    /// Numbers of one's own in place of the usual ones.
    own: Option<Numbers>,
}

/// What becomes of the lower side: the program's name and ours.
const FOOT: [(&str, &str); 3] = [("auto", "As scanned"), ("flat", "Flat"), ("none", "Round")];

impl Default for Settings {
    fn default() -> Self {
        Settings { foot: 0, how: 0, own: None }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Press {
    Make,
    Check,
}

impl Settings {
    /// What the program is asked for then.
    pub fn ask(&self, press: Press, ways: &[Process]) -> (&'static str, Value) {
        let mut with = serde_json::json!({});
        if let Some(way) = ways.get(self.how) {
            with["for"] = way.id.clone().into();
            // One's own numbers go before the usual ones.
            for (key, mm) in KEYS.iter().zip(self.own.unwrap_or_default()) {
                if let Some(mm) = mm {
                    with[key] = mm.into();
                }
            }
        }
        match press {
            Press::Make => {
                with["foot"] = FOOT[self.foot.min(2)].0.into();
                ("/edit/printable", with)
            }
            Press::Check => ("/edit/check", with),
        }
    }

    fn numbers(&self, ways: &[Process]) -> Numbers {
        self.own.or(ways.get(self.how).map(|w| w.usual)).unwrap_or_default()
    }

    /// Whether what was found was held against what is set now.
    fn same(&self, print: &Print, ways: &[Process]) -> bool {
        ways.get(self.how).is_none_or(|way| {
            let near = |(a, b): (Option<f64>, Option<f64>)| a.zip(b).map_or(a == b, |(a, b)| (a - b).abs() < 1e-6);
            print.of.0.as_ref() == Some(&way.id) && print.of.1.into_iter().zip(self.numbers(ways)).all(near)
        })
    }

    /// How it will be printed, and the numbers that go with it.
    fn choose(&mut self, ui: &mut Ui, ways: &[Process]) {
        let Some(way) = ways.get(self.how) else { return };
        let mut names: Vec<&str> = ways.iter().map(|w| &w.name[..]).collect();
        names.push("My own numbers");
        let mut at = if self.own.is_some() { ways.len() } else { self.how };
        let was = at;
        let tip = "How it will be printed. Each way has its own usual numbers";
        ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Printed with", |ui| ui_kit::dropdown(ui, "printed with", &mut at, &names)));
        let usual = way.usual;
        if at != was {
            (self.how, self.own) = if at == ways.len() { (self.how, Some(usual)) } else { (at, None) };
        }
        let mut now = self.numbers(ways);
        let before = now;
        let rows = [
            ("Thinnest wall", "Thinner places are told and marked"),
            ("Narrowest gap", "Gaps and holes narrower than this may close up in the print"),
            ("Opening", "A closed hollow needs openings so wide, or what it is printed from stays inside"),
        ];
        for ((label, tip), mm) in rows.into_iter().zip(&mut now) {
            if let Some(mm) = mm {
                ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, label, |ui| ui_kit::number_field(ui, mm, if label == "Opening" { 0.1 } else { 0.05 }..=50.0, 0.1, " mm")));
            }
        }
        if now != before {
            self.own = Some(now);
        }
        let way = &ways[self.how].name;
        let line = match self.own {
            Some(_) => format!("Your own numbers, for {way}."),
            None => "These are guides. Look up what your printer and material can do.".into(),
        };
        ui_kit::status_line(ui, &line, StatusTone::Dim);
    }
}

/// Shows the card. `print` is what the last look at this mesh found.
pub fn panel(ui: &mut Ui, settings: &mut Settings, ways: &[Process], print: Option<&Print>) -> Option<Press> {
    let t = Tokens::get();
    settings.choose(ui, ways);
    let tip = "As scanned: flat where it stood on the table. Flat: always with a level face below. Round: closed like any other hole";
    ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Lower side", |ui| ui_kit::segmented(ui, &mut settings.foot, &FOOT.map(|f| f.1), Segments::default())));
    let make = ("make printable", "Make printable", true, Button::Primary, "Makes one closed body of the mesh. Undo brings the mesh back as it was");
    let check = ("check print", "Check", true, Button::Normal, "Looks whether the mesh can be printed as it is, and changes nothing");
    // Above what was found, which can be longer than the card.
    let press = pair(ui, [make, check]).map(|k| if k == 0 { Press::Make } else { Press::Check });
    ui.add_space(t.space_6);
    let (text, tone) = match print {
        None => ("Not checked yet.", StatusTone::Dim),
        Some(p) if !settings.same(p, ways) => ("This was checked for other numbers. Press Check again.", StatusTone::Warning),
        Some(p) if p.ready => ("Can be printed.", StatusTone::Dim),
        Some(p) if p.only_thin() => ("Can be printed, but look at the thin places first. They are marked.", StatusTone::Warning),
        Some(_) => ("Cannot be printed yet.", StatusTone::Warning),
    };
    crate::themes::status_line(ui, text, tone);
    if let Some(print) = print {
        ui.add_space(t.space_6);
        ui_kit::section_heading(ui, "What a print needs");
        for row in &print.rows {
            if row.ok == Some(false) && row.id == "walls" {
                crate::themes::status_line(ui, &format!("To look at: {}. Make the object larger when you print it, or take a smaller number if your printer can do it.", row.say), StatusTone::Warning);
            } else if row.ok == Some(false) && row.id == "hollow" {
                crate::themes::status_line(ui, &format!("Not yet: {}. Make printable would fill it, also one made with Hollow.", row.say), StatusTone::Error);
            } else if row.ok == Some(false) {
                crate::themes::status_line(ui, &format!("Not yet: {}. Press Make printable.", row.say), StatusTone::Error);
            } else {
                ui_kit::status_line(ui, &row.say, StatusTone::Dim);
            }
        }
        let [x, y, z] = print.size;
        ui_kit::value_row(ui, "Size", &format!("{x:.1} × {y:.1} × {z:.1} mm"));
        if let Some(volume) = print.volume {
            ui_kit::value_row(ui, "Volume", &format!("{volume:.1} cm³"));
        }
        if !print.done.is_empty() {
            ui.add_space(t.space_6);
            ui_kit::section_heading(ui, "What was made");
            for line in &print.done {
                ui_kit::status_line(ui, line, StatusTone::Dim);
            }
        }
    }
    press
}

/// What to ask before the mesh is saved for printing, and the buttons for it: look first or
/// make it printable, and save it all the same. None when it is ready. No press when it is left to the person.
pub fn before_saving(settings: &Settings, ways: &[Process], print: Option<&Print>) -> Option<(String, [&'static str; 2], Option<Press>)> {
    match print {
        Some(p) if !settings.same(p, ways) => Some(("This mesh was checked for other numbers. Check it again first?".into(), ["Check", "Save anyway"], Some(Press::Check))),
        Some(p) if p.ready => None,
        None => Some(("This mesh has not been checked for printing. Check it first?".into(), ["Check", "Save anyway"], Some(Press::Check))),
        Some(p) if p.only_thin() => {
            let say = p.rows.iter().find(|r| r.ok == Some(false)).map_or("", |r| &r.say[..]);
            Some((format!("It may be too thin. {say}. It is marked on the mesh."), ["Look first", "Save anyway"], None))
        }
        Some(p) => {
            let wrong: Vec<&str> = p.rows.iter().filter(|r| r.ok == Some(false)).map(|r| &r.say[..]).collect();
            Some((format!("This mesh cannot be printed yet. {}.", wrong.join(". ")), ["Make printable", "Save anyway"], Some(Press::Make)))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn what_was_found_is_read_and_told() {
        assert!(Print::read(&Value::Null).is_none());
        let check = json!({ "ready": false, "list": [{ "id": "closed", "ok": false, "say": "Open: 1 hole, 60 mm of open edge" }, { "id": "foot", "ok": null, "say": "No flat face" }], "wall_mm": 0.8, "size_mm": [1, 2.5, 3], "volume_cm3": null, "spots": [{}] });
        let print = Print::read(&json!({ "check": check })).unwrap();
        assert!(!print.ready && print.rows.len() == 2 && print.rows[0].ok == Some(false) && print.rows[1].ok.is_none());
        assert_eq!((print.size, print.volume, print.done.len()), ([1.0, 2.5, 3.0], None, 0));
        let before_saving = |print: Option<&Print>| before_saving(&Settings::default(), &[], print);
        let (text, buttons, press) = before_saving(Some(&print)).unwrap();
        assert_eq!((&text[..], buttons[0], press), ("This mesh cannot be printed yet. Open: 1 hole, 60 mm of open edge.", "Make printable", Some(Press::Make)));
        assert_eq!(before_saving(None).unwrap().2, Some(Press::Check));
        assert!(before_saving(Some(&Print { ready: true, ..print })).is_none());
        let walls = json!({ "ready": false, "list": [{ "id": "closed", "ok": true, "say": "Closed" }, { "id": "walls", "ok": false, "say": "Thin" }], "spots": [{ "at": [1, 2, 3], "mm": 0.4, "mm2": 4 }] });
        let print = Print::read(&json!({ "check": walls })).unwrap();
        assert_eq!(print.thin, [Thin { at: [1.0, 2.0, 3.0], mm: 0.4, mm2: 4.0 }]);
        let (text, _, press) = before_saving(Some(&print)).unwrap();
        assert!(text == "It may be too thin. Thin. It is marked on the mesh." && press.is_none(), "{text}");
        let done = json!({ "made_up_share": 0.214, "moved_mm": [0.004, 0.021], "lost_share": 0.0, "others": 1, "hollows": 3 });
        let print = Print::read(&json!({ "check": check, "done": done })).unwrap();
        assert_eq!(print.done, ["21 % of the surface was not scanned and is made up.", "What was scanned moved by 0.02 mm at most, but for the last 5 %.", "1 loose part was left out.", "3 hollows inside were filled."]);
    }

    #[test]
    fn the_program_is_asked_for_what_is_set() {
        let ways = Process::list(&json!([{ "id": "filament", "name": "F", "wall_mm": 0.8, "gap_mm": 2, "opening_mm": null }, { "id": "resin", "name": "R", "wall_mm": 0.4, "gap_mm": 0.5, "opening_mm": 2.5 }]));
        let mut settings = Settings { foot: 1, how: 1, own: None };
        assert_eq!(settings.ask(Press::Make, &ways), ("/edit/printable", json!({ "for": "resin", "foot": "flat" })));
        let found = Print::read(&json!({ "check": { "ready": true, "list": [], "for": "resin", "wall_mm": 0.4, "gap_mm": 0.5, "opening_mm": 2.5 } })).unwrap();
        assert!(settings.same(&found, &ways) && before_saving(&settings, &ways, Some(&found)).is_none());
        settings.own = Some([Some(1.2), Some(0.5), Some(2.5)]);
        assert_eq!(settings.ask(Press::Check, &ways), ("/edit/check", json!({ "for": "resin", "wall_mm": 1.2, "gap_mm": 0.5, "opening_mm": 2.5 })));
        assert_eq!(before_saving(&settings, &ways, Some(&found)).unwrap().2, Some(Press::Check), "what was found no longer holds");
        settings = Settings::default();
        assert!(!settings.same(&found, &ways));
        assert_eq!(settings.ask(Press::Check, &[]), ("/edit/check", json!({})));
    }
}
