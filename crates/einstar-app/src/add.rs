//! The card that adds another scan of the same object to this one, for an object that was turned
//! over and scanned again. The program finds how the two fit. Where it cannot tell, the person
//! chooses between the ways it found, or presses the same places on both.

use egui::{Sense, Ui};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Segments, StatusTone};

use crate::camera::V3;
use crate::status::{day, scan_title, size, Adding};
use crate::window::list_row;

/// So many places are needed on each.
pub const NEEDED: usize = 3;
/// More do not make it better.
pub const MOST: usize = 8;

/// The places pressed on this scan and on the other.
pub type Places = [Vec<V3>; 2];

pub enum Press {
    /// This one of the saved scans.
    Scan(String),
    Look(&'static str),
    LookWay(usize),
    Way(usize),
    Points,
    Undo,
    Stop,
}

/// What the program wants for the pressed places: a pair of points in each row.
pub fn pairs(places: &Places) -> Vec<[f64; 6]> {
    places[0].iter().zip(&places[1]).map(|(a, b)| [a[0], a[1], a[2], b[0], b[1], b[2]]).collect()
}

/// What is still missing, or None if they can be sent.
fn missing(places: &Places) -> Option<String> {
    let [this, other] = [places[0].len(), places[1].len()];
    if this < NEEDED || other < NEEDED {
        return Some(format!("At least {NEEDED} on each. This scan has {this}, the other {other}."));
    }
    (this != other).then(|| format!("This scan has {this} and the other {other}. They need the same number."))
}

/// The saved scans to choose from, while nothing is being added yet.
pub fn choose(ui: &mut Ui, scans: &[(String, u64)], this: Option<&str>) -> Option<Press> {
    let t = Tokens::get();
    ui_kit::status_line(ui, "For an object you turned over and scanned again. Both scans stay as they are; a new one is made of the two.", StatusTone::Dim);
    ui.add_space(t.space_6);
    ui_kit::section_heading(ui, "The other scan");
    let others: Vec<_> = scans.iter().filter(|s| Some(s.0.as_str()) != this).collect();
    if others.is_empty() {
        ui_kit::status_line(ui, "There is no other scan yet. Press New Scan in Scanning, scan the other side, then come back here.", StatusTone::Dim);
    }
    ui.spacing_mut().item_spacing.y = 2.0;
    let mut press = None;
    for (name, bytes) in others {
        let (title, mut about) = scan_title(name);
        // A project has copies, which are called like the scans they were made of.
        if let (true, Some((project, _))) = (about.is_empty(), name.rsplit_once('/')) {
            about = format!("In {project}");
        }
        if list_row(ui, &title, &about, &size(*bytes as f64)).clicked() {
            press = Some(Press::Scan(name.clone()));
        }
    }
    press
}

/// What the program asks. `shown`: what it asks about is on the screen already.
pub fn panel(ui: &mut Ui, adding: &Adding, places: &Places, shown: bool) -> Option<Press> {
    let t = Tokens::get();
    let mut press = None;
    if let Some(why) = &adding.why {
        ui_kit::status_line(ui, why, StatusTone::Dim);
        ui.add_space(t.space_6);
    }
    let button = |ui: &mut Ui, id: &str, label: &str, on: bool, kind| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::hover());
        ui.add_enabled_ui(on, |ui| ui_kit::button_at(ui, id, rect, label, kind).clicked()).inner
    };
    if adding.points {
        let mut look = adding.look;
        ui_kit::row(ui, "Show", |ui| ui_kit::segmented(ui, &mut look, if adding.putting { &["Grey", "Blue"] } else { &["This", "Other"] }, Segments::default()));
        if look != adding.look {
            press = Some(Press::Look(["this", "other"][look.min(1)]));
        }
        ui_kit::status_line(ui, "Press the same places on both, in the same order. Corners and holes far from each other are best.", StatusTone::Dim);
        let missing = missing(places);
        ui_kit::status_line(ui, missing.as_deref().unwrap_or(if places[0].len() < MOST { "Ready. More places make it surer." } else { "Ready. These are as many as can be used." }), StatusTone::Dim);
        ui.add_space(t.space_6);
        if button(ui, "fit places", "Put them together", missing.is_none(), ui_kit::Button::Primary) {
            press = Some(Press::Points);
        }
        if button(ui, "undo place", "Take the last place back", shown && !places[adding.look.min(1)].is_empty(), ui_kit::Button::Normal) {
            press = Some(Press::Undo);
        }
        if !adding.ways.is_empty() && button(ui, "to ways", "Back to the ways it fits", true, ui_kit::Button::Normal) {
            press = Some(Press::LookWay(0));
        }
        return press;
    }
    let names: Vec<String> = (1..=adding.ways.len()).map(|k| k.to_string()).collect();
    let mut look = adding.look;
    if names.len() > 1 {
        ui_kit::row(ui, "Show way", |ui| ui_kit::segmented(ui, &mut look, &names.iter().map(String::as_str).collect::<Vec<_>>(), Segments::default()));
        if look != adding.look {
            press = Some(Press::LookWay(look));
        }
    }
    if let Some(way) = adding.ways.get(adding.look) {
        ui_kit::value_row(ui, "Overlap", &way.overlap.map_or("–".into(), |v| format!("{:.0} %", v * 100.0))).backing_on_hover_text("So much of the smaller scan lies on the other");
        ui_kit::value_row(ui, "Apart", &way.apart.map_or("–".into(), |v| format!("{v:.2} mm"))).backing_on_hover_text("How far the two are from each other where they lie on each other");
    }
    // Without the project it is in.
    let day = |name: &str| day(name.rsplit('/').next().unwrap_or(name));
    ui_kit::status_line(ui, &format!("Grey is {}, blue is {}.", if adding.putting { day(&adding.first) } else { "this scan".into() }, day(&adding.other)), StatusTone::Dim);
    ui.add_space(t.space_6);
    if button(ui, "right way", "This one is right", shown && !adding.ways.is_empty(), ui_kit::Button::Primary) {
        press = Some(Press::Way(adding.look));
    }
    if button(ui, "by hand", "Not right: mark places by hand", true, ui_kit::Button::Normal) {
        press = Some(Press::Look("this"));
    }
    press
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_places_only_in_pairs() {
        let p = |n: usize| (0..n).map(|k| [k as f64, 0.0, 1.0]).collect::<Vec<V3>>();
        assert!(missing(&[p(2), p(3)]).is_some_and(|m| m.contains("This scan has 2")));
        assert!(missing(&[p(4), p(3)]).is_some_and(|m| m.contains("same")));
        assert!(missing(&[p(3), p(3)]).is_none());
        assert_eq!(pairs(&[p(3), p(3)])[2], [2.0, 0.0, 1.0, 2.0, 0.0, 1.0]);
    }
}
