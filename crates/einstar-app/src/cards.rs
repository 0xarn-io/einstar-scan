//! The tools of the tab "Mesh" that work on the mesh. Each has one name, a button in the toolbar, and a card of its own
//! that shows only what belongs to it. A new tool gets a row in `CARDS`, its settings and its
//! button in `own`, and what it sends in `rework` or `edit`.

use egui::{vec2, Rect, Sense, Ui};
use serde_json::json;
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, Segments, StatusTone};

use crate::edit::{area, pair, Edit, Press, Tools, AREA, FOLLOW};
use crate::split::BUTTONS;
use crate::status::count;

/// What a tool works on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum On {
    /// What is chosen, or the whole mesh.
    Part,
    /// The same, but only whole pieces.
    Pieces,
    /// Only what is chosen.
    Chosen,
    /// The whole mesh, whatever is chosen.
    Whole,
    /// It is there to choose.
    Chooses,
    /// What it works on needs no word.
    Itself,
}

pub struct Card {
    /// Also of its button.
    pub id: &'static str,
    /// Its group in the toolbar.
    pub group: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub tip: &'static str,
    /// The line that says what to do.
    says: &'static str,
    pub on: On,
}

const fn card(id: &'static str, group: &'static str, [name, icon]: [&'static str; 2], on: On, says: &'static str, tip: &'static str) -> Card {
    Card { id, group, name, icon, tip, says, on }
}

/// As they stand in the toolbar. The first is in hand at the beginning.
pub static CARDS: [Card; 21] = [
    card("loose", "Clean Up", ["Remove Loose Bits", "loose"], On::Itself, "Takes the small bits out of the mesh that float beside the object.", "Takes away all small pieces that float beside the object"),
    card("pieces", "Clean Up", ["Pieces", "pieces"], On::Chooses, "", "Lists the pieces that do not hang together, with their size, to save one as a file or to keep only one"),
    card("with brush", "Choose", ["Paint", "edit"], On::Chooses, "Paint over the mesh to choose. Hold Ctrl to take away from it.", "Paint over the mesh to choose"),
    card("with lasso", "Choose", ["Draw Around", "lasso"], On::Chooses, "Draw around what you want to choose of the mesh. Hold Ctrl to take away from it.", "Draw around what you want to choose"),
    card("with area", "Choose", ["Area", "area"], On::Chooses, "", "Press a place to choose all around it that is alike"),
    card("with piece", "Choose", ["Loose Piece", "piece"], On::Chooses, "Press a loose piece of the mesh to choose all of it. Hold Ctrl to take it away.", "Press a loose piece to choose all of it"),
    card("repair_all", "Repair", ["Repair All", "repair_all"], On::Whole, "Mends bad spots, closes tiny holes and takes small loose bits away.", "Finds what is wrong with the mesh and mends it in one step: bad spots, tiny holes and small loose bits. Says what is left"),
    card("find", "Repair", ["Find Problems", "gaps"], On::Itself, "Marks every hole, bad spot and loose bit on the mesh.", "Marks every hole, bad spot and loose bit on the mesh. Press again to hide the marks"),
    card("bridge", "Repair", ["Bridge", "bridge"], On::Itself, "", "Lays a strip across a long hole, which leaves two smaller ones"),
    card("smooth", "Surface", ["Smooth", "smooth"], On::Part, "Evens out ripples and noise.", "Evens out ripples and noise on what is chosen, or on the whole mesh when nothing is"),
    card("fewer", "Surface", ["Fewer Triangles", "fewer"], On::Part, "Leaves few triangles on flat places, more where it is curved.", "Few triangles on flat places, more where it is curved: on what is chosen, or on the whole mesh"),
    card("more", "Surface", ["More Triangles", "more"], On::Part, "Divides each triangle into about four. The surface stays where it is.", "Divides each triangle into about four, and the surface stays where it is: on what is chosen, or on the whole mesh"),
    card("flatten", "Surface", ["Flatten", "flatten"], On::Chosen, "Makes one place flat.", "Makes what is chosen flat"),
    card("spikes", "Surface", ["Remove Spikes", "spikes"], On::Part, "Takes back single points that stick out like needles.", "Takes back single points that stick out like needles: on what is chosen, or on the whole mesh"),
    card("even", "Surface", ["Even Triangles", "even"], On::Part, "Makes all triangles about the same size. The shape and its sharp edges stay.", "Makes all triangles about the same size. The shape and its sharp edges stay: on what is chosen, or on the whole mesh"),
    card("sharpen", "Surface", ["Sharpen Edge", "sharpen"], On::Chosen, "Makes a rounded edge sharp again. Choose the rounding all along it first.", "Makes a rounded edge sharp again: choose the rounding all along it first. The surfaces beside it go on until they meet"),
    card("thicken", "Shape", ["Thicken", "thicken"], On::Pieces, "Makes an open surface solid. What was measured stays the outside.", "Makes an open surface solid, with a wall. What was measured stays the outside"),
    card("hollow", "Shape", ["Hollow", "hollow"], On::Pieces, "Leaves only a wall of a closed mesh.", "Leaves only a wall of a closed mesh"),
    card("push", "Shape", ["Push", "push"], On::Part, "Moves the surface out or in, everywhere as far.", "Moves the surface out or in, everywhere as far: room for something that has to fit"),
    card("scale", "Shape", ["Scale", "scale"], On::Whole, "Makes the mesh larger or smaller. The scanned points keep their size.", "Makes the whole mesh larger or smaller, for example for a material that shrinks"),
    card("turn_over", "Shape", ["Turn Over", "turn_over"], On::Part, "Lets the surface face the other way, where it came out inside out.", "Lets the surface face the other way, where it came out inside out"),
];

pub fn of(id: &str) -> Option<&'static Card> {
    CARDS.iter().find(|c| c.id == id)
}

/// One button as wide as the card.
pub fn wide(ui: &mut Ui, (id, label, on, kind, tip): (&str, &str, bool, Button, &str)) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let button = ui.add_enabled_ui(on, |ui| ui_kit::button_at(ui, id, Rect::from_min_size(rect.min, rect.size()), label, kind)).inner;
    button.backing_on_hover_text(tip).clicked()
}

fn dim(ui: &mut Ui, text: &str) {
    ui_kit::status_line(ui, text, StatusTone::Dim);
}

/// What the tool in hand asks for, and on what it works.
pub fn says(tools: &Tools, edit: &Edit) -> String {
    let card = tools.card();
    let some = edit.chosen > 0;
    let what = match card.id {
        "with area" => match tools.area {
            1 => "Press the mesh to choose all up to where the surface turns sharply. Hold Ctrl to take it away.",
            2 => "Press the mesh to choose what has the colour there. Hold Ctrl to take it away.",
            _ => "Press a flat place of the mesh to choose all of it. Hold Ctrl to take it away.",
        },
        "bridge" if tools.begun.is_some() => "Now press the mesh at the other side of the hole.",
        "bridge" => "Lays a strip across a long hole. Press the mesh at the edge of it.",
        "find" if edit.problems.as_ref().is_some_and(|p| p.count != [0; 3]) => "Found on the mesh:",
        "push" if tools.does() > 0 => "Paint over the mesh. It moves out when you let go, or in while you hold Ctrl.",
        _ if tools.does() > 0 => "Paint over the mesh. It changes when you let go.",
        _ => card.says,
    };
    let on = match card.on {
        _ if tools.does() > 0 => "",
        On::Part if some => " Works on the chosen part of the mesh.",
        On::Pieces if some => " Works on the chosen part of the mesh, which has to be whole pieces.",
        On::Part | On::Pieces => " Works on the whole mesh, as nothing is chosen.",
        On::Whole => " Works on the whole mesh.",
        On::Chosen if some => " Works on the chosen part of the mesh.",
        On::Chosen => " Nothing of the mesh is chosen yet: use Paint, Draw Around or Area.",
        On::Chooses | On::Itself => "",
    };
    format!("{what}{on}")
}

/// Shows the card of the tool in hand: what to do, its settings, its button, what came of it, and
/// for a tool that chooses what is chosen.
pub fn panel(ui: &mut Ui, tools: &mut Tools, edit: &Edit) -> Option<Press> {
    let (card, some) = (tools.card(), edit.chosen > 0);
    let text = says(tools, edit);
    if !text.is_empty() {
        dim(ui, &text);
    }
    let mut press = own(ui, tools, edit);
    if press.as_ref().is_some_and(Press::works) {
        tools.applied = Some(Applied { card: card.id, done: edit.done, note: edit.note.as_ref().map_or(0, |n| n.0), seen: false });
    }
    press = press.or(outcome(ui, tools, edit));
    if card.id == "loose" {
        ui.add_space(Tokens::get().space_6);
        dim(ui, "To cut the surroundings away, use Keep Box, Cut or Small Pieces under Points before you make the mesh.");
    }
    if card.on == On::Chooses && some {
        press = press.or(chosen(ui, edit, card.id == "pieces"));
    }
    press
}

/// A tool was used: how many edits there were and which note was the last.
pub struct Applied {
    card: &'static str,
    done: u64,
    note: u64,
    /// The edit came.
    seen: bool,
}

/// What came of the button of this card, and the way back.
fn outcome(ui: &mut Ui, tools: &mut Tools, edit: &Edit) -> Option<Press> {
    let now = tools.applied.as_mut().filter(|a| a.card == tools.card)?;
    if edit.busy {
        dim(ui, "Working…");
        return None;
    }
    let more = edit.done > now.done;
    if now.seen && !more {
        // It was taken back.
        tools.applied = None;
        return None;
    }
    now.seen |= more;
    let told = edit.note.as_ref().filter(|n| n.0 != now.note).map(|n| n.1.as_str());
    if let Some(told) = told.or(more.then_some("Done.")) {
        dim(ui, told);
    }
    (more && wide(ui, ("step back", "Undo", true, Button::Normal, "Takes it back (Ctrl+Z)"))).then_some(Press::Undo)
}

/// What is chosen, and the few things one does with it.
fn chosen(ui: &mut Ui, edit: &Edit, pieces: bool) -> Option<Press> {
    let t = Tokens::get();
    let mut press = None;
    ui.add_space(t.space_6);
    ui_kit::section_heading(ui, "Chosen");
    dim(ui, &format!("{} {}, {}", count(edit.chosen), if edit.chosen == 1 { "triangle" } else { "triangles" }, area(edit.area)));
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = t.space_6;
        if pieces {
            let save = ("save part", "Save Chosen…", true, Button::Normal, BUTTONS[0].3);
            let keep = ("keep part", BUTTONS[1].1, true, Button::Normal, BUTTONS[1].3);
            if let Some(k) = pair(ui, [save, keep]) {
                press = Some(if k == 0 { Press::SavePart } else { Press::Rework(("/edit/keep", json!({}))) });
            }
        }
        let delete = ("delete", "Delete", true, Button::Primary, "Takes what is chosen out of the mesh, which leaves a hole (Del)");
        let erase = ("erase", "Erase and Fill", true, Button::Normal, "Takes what is chosen away and lets the surface around it go on there: for a bump, a sticker or a scar");
        if let Some(k) = pair(ui, [delete, erase]) {
            press = Some(if k == 0 { Press::Delete } else { Press::Erase });
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(t.space_4, t.space_4);
            for (to, label, tip) in [
                ("grow", "More", "One row of triangles more all around"),
                ("shrink", "Less", "One row of triangles less all around"),
                ("piece", "Whole Piece", "All of each piece that something is chosen of"),
                ("invert", "The Others", "All that is not chosen now, in place of what is"),
                ("clear", "None", "Nothing is chosen any more"),
            ] {
                if ui_kit::button(ui, label, Button::Small).backing_on_hover_text(tip).clicked() {
                    press = Some(Press::Change(to));
                }
            }
        });
    });
    press
}

fn mm(ui: &mut Ui, [label, tip]: [&str; 2], value: &mut f64, range: std::ops::RangeInclusive<f64>, step: f64) {
    ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, label, |ui| ui_kit::number_field(ui, value, range, step, " mm")));
}

/// The settings and the button of the tool in hand.
fn own(ui: &mut Ui, tools: &mut Tools, edit: &Edit) -> Option<Press> {
    let card = tools.card();
    let small = ["Small is under", "Pieces smaller than this across go. The largest piece always stays"];
    let radius = ["Radius", "How far the brush reaches around the pointer. The keys [ and ] change it too"];
    let through = "Also what is behind. Otherwise only what you see";
    let follow = |ui: &mut Ui, tools: &mut Tools| {
        let tip = "Where a hole is closed, also by Erase and Fill: on with the curve of the surface around it, on with its slope, or straight across";
        ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Fill along", |ui| ui_kit::segmented(ui, &mut tools.follow, &FOLLOW.map(|f| f.1), Segments::default())));
    };
    match card.id {
        "loose" => {
            mm(ui, small, &mut tools.small, 0.1..=1000.0, 0.5);
            return wide(ui, ("remove loose", card.name, true, Button::Primary, card.tip)).then(|| Press::Rework(("/edit/remove_loose", json!({ "mm": tools.small }))));
        }
        "pieces" => return tools.split.list(ui, edit).map(|at| Press::Rework(("/edit/select", json!({ "by": "piece", "points": [at] })))),
        "with brush" => {
            mm(ui, radius, &mut tools.radius, 0.2..=200.0, 0.5);
            ui_kit::checkbox(ui, "Right through", &mut tools.through).backing_on_hover_text(through);
        }
        "with lasso" => _ = ui_kit::checkbox(ui, "Right through", &mut tools.through_outline).backing_on_hover_text(through),
        // A press on the mesh is all there is to it.
        "with piece" => {}
        "with area" => {
            ui_kit::row(ui, "What is", |ui| ui_kit::segmented(ui, &mut tools.area, &AREA.map(|a| a.1), Segments::default()));
            let (tip, of, most, unit) = match tools.area {
                0 => ("How much the surface may turn away from the place you press", &mut tools.degrees, 90.0, "°"),
                1 => ("It ends where the surface turns by more than this from one triangle to the next", &mut tools.bend, 90.0, "°"),
                _ => ("How much the colour may differ from the place you press", &mut tools.colour, 100.0, " %"),
            };
            ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, "Up to", |ui| ui_kit::number_field(ui, of, 1.0..=most, 1.0, unit)));
        }
        "find" => {
            let Some(found) = &edit.problems else {
                return wide(ui, ("find", card.name, true, Button::Primary, card.tip)).then_some(Press::Find(true));
            };
            dim(ui, &found.said());
            let any = found.count != [0; 3];
            if any {
                follow(ui, tools);
                mm(ui, ["Holes up to", "Longer holes stay open, as they may be where the scan ends. Press the mark of one to fill it all the same"], &mut tools.most, 1.0..=10_000.0, 5.0);
            }
            let hide = ("unfind", "Hide Marks", true, Button::Normal, "");
            let repair = ("repair", "Repair Marked", any, Button::Primary, "Fills the holes, makes bad spots anew and takes loose bits away, as one step");
            return pair(ui, [hide, repair]).map(|k| if k == 0 { Press::Find(false) } else { Press::Repair });
        }
        "bridge" => mm(ui, ["Width", "How wide the strip is"], &mut tools.wide, 0.2..=200.0, 0.5),
        "smooth" | "flatten" | "push" => {
            if card.id == "push" {
                mm(ui, ["Push by", "How far the surface moves"], &mut tools.rework.push, 0.02..=100.0, 0.1);
            }
            let does = tools.does();
            if does > 0 {
                mm(ui, radius, &mut tools.radius, 0.2..=200.0, 0.5);
            } else if card.id == "smooth" {
                tools.rework.settings(ui, card.id);
            }
            if let Some(brushes) = tools.brushes() {
                ui_kit::checkbox(ui, "Paint it on", brushes).backing_on_hover_text("Works only where you paint, each time you let go");
            }
            // As it was when this picture began; the tick counts from the next one on.
            if does > 0 {
                return None;
            }
            if card.id == "push" {
                let (out, into) = (("push out", "Push Out", true, Button::Primary, "Away from the inside"), ("push in", "Push In", true, Button::Normal, "Room for something that has to fit"));
                return pair(ui, [out, into]).and_then(|k| tools.rework.ask(["push_out", "push_in"][k])).map(Press::Rework);
            }
            return apply(ui, tools, edit, card);
        }
        _ => {
            tools.rework.settings(ui, card.id);
            return apply(ui, tools, edit, card);
        }
    }
    None
}

fn apply(ui: &mut Ui, tools: &mut Tools, edit: &Edit, card: &Card) -> Option<Press> {
    let can = (card.on != On::Chosen || edit.chosen > 0) && tools.rework.ready(card.id);
    if !wide(ui, ("apply", "Apply", can, Button::Primary, card.tip)) {
        return None;
    }
    let ask = tools.rework.ask(card.id).map(Press::Rework);
    tools.rework.asked(card.id);
    ask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_one_name_and_an_icon() {
        for (k, c) in CARDS.iter().enumerate() {
            assert!(crate::look::has_icon(c.icon), "{}", c.icon);
            assert!(CARDS[..k].iter().all(|other| other.id != c.id && other.name != c.name), "{}", c.name);
        }
        assert!(of("smooth").is_some_and(|c| c.name == "Smooth") && of("moon").is_none());
    }
}
