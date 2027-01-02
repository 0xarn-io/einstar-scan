//! The tools that work the surface of the mesh anew: their part of the card "Edit mesh" and of
//! the toolbar. A new one gets a row in `TOOLS`, what it sends in `ask`, and its settings in `panel`.

use egui::Ui;
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, StatusTone};

use crate::edit::{pair, Edit};

/// A tool as the toolbar shows it: what the window calls it, its name, its icon and its tip.
pub struct Tool {
    pub id: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub tip: &'static str,
}

pub const TOOLS: [Tool; 11] = [
    Tool { id: "smooth", name: "Smooth", icon: "smooth", tip: "Evens out ripples and noise on what is chosen, or on the whole mesh when nothing is" },
    Tool { id: "fewer", name: "Fewer Triangles", icon: "fewer", tip: "Few triangles on flat places, more where it is curved: on what is chosen, or on the whole mesh" },
    Tool { id: "more", name: "More Triangles", icon: "more", tip: "Divides each triangle into about four, and the surface stays where it is: on what is chosen, or on the whole mesh" },
    Tool { id: "flatten", name: "Flatten", icon: "flatten", tip: "Makes what is chosen flat" },
    Tool { id: "spikes", name: "Remove Spikes", icon: "spikes", tip: "Takes back single points that stick out like needles: on what is chosen, or on the whole mesh" },
    Tool { id: "even", name: "Even Triangles", icon: "even", tip: "Makes all triangles about the same size. The shape and its sharp edges stay: on what is chosen, or on the whole mesh" },
    Tool { id: "thicken", name: "Thicken", icon: "thicken", tip: "Makes an open surface solid, with a wall as thick as set in the card. What was measured stays the outside" },
    Tool { id: "hollow", name: "Hollow", icon: "hollow", tip: "Leaves only a wall of a closed mesh, as thick as set in the card" },
    Tool { id: "turn_over", name: "Turn Over", icon: "turn_over", tip: "Lets the surface face the other way, where it came out inside out" },
    Tool { id: "sharpen", name: "Sharpen Edge", icon: "sharpen", tip: "Makes a rounded edge sharp again: choose the rounding all along it first. The surfaces beside it go on until they meet" },
    Tool { id: "repair_all", name: "Repair All", icon: "repair_all", tip: "Finds what is wrong with the mesh and mends it in one step: bad spots, tiny holes and small loose bits. Says what is left" },
];

/// These make another body of the whole mesh. They are for a tab of their own, "Shape", and only
/// in the card until it is there.
pub const BODY: [&str; 3] = ["thicken", "hollow", "turn_over"];

pub fn tip(id: &str) -> Option<&'static str> {
    TOOLS.iter().find(|t| t.id == id).map(|t| t.tip)
}

/// What is sent to the program.
pub type Ask = (&'static str, Value);

/// What was set on the card.
pub struct Rework {
    /// Ripples up to this wide go.
    ripples: f64,
    edges: bool,
    /// So many of a hundred triangles stay.
    keep: f64,
    /// How thick a wall is.
    wall: f64,
    /// How far the surface is pushed.
    push: f64,
    /// How large it becomes, of a hundred.
    scale: f64,
}

impl Default for Rework {
    fn default() -> Self {
        Rework { ripples: 3.0, edges: true, keep: 50.0, wall: 2.0, push: 0.2, scale: 100.0 }
    }
}

impl Rework {
    /// What the tool with this name does, as it is set now.
    pub fn ask(&self, id: &str) -> Option<Ask> {
        Some(match id {
            "smooth" => ("/edit/smooth", json!({ "mm": self.ripples, "keep_edges": self.edges })),
            "fewer" => ("/edit/fewer", json!({ "keep_percent": self.keep })),
            "more" => ("/edit/more", json!({})),
            "flatten" => ("/edit/flatten", json!({})),
            "spikes" => ("/edit/spikes", json!({})),
            "even" => ("/edit/even", json!({})),
            "thicken" => ("/edit/thicken", json!({ "mm": self.wall })),
            "hollow" => ("/edit/hollow", json!({ "mm": self.wall })),
            "push_out" => ("/edit/push", json!({ "mm": self.push })),
            "push_in" => ("/edit/push", json!({ "mm": -self.push })),
            "sharpen" => ("/edit/sharpen", json!({})),
            "repair_all" => ("/edit/repair_all", json!({})),
            "turn_over" => ("/edit/turn_over", json!({})),
            "scale" => ("/edit/scale", json!({ "percent": self.scale })),
            _ => return None,
        })
    }

    pub fn panel(&mut self, ui: &mut Ui, edit: &Edit) -> Option<Ask> {
        let t = Tokens::get();
        let mut pressed = None;
        ui_kit::section_heading(ui, "Surface");
        ui_kit::status_line(ui, if edit.chosen > 0 { "Works on what is chosen." } else { "Works on the whole mesh, as nothing is chosen." }, StatusTone::Dim);
        if ui_kit::button(ui, "Repair all", Button::Normal).backing_on_hover_text(TOOLS[10].tip).clicked() {
            pressed = Some("repair_all");
        }
        let about = "What goes up and down within this width is evened out. What is larger stays";
        ui_kit::with_row_label_tooltip(ui, about, |ui| ui_kit::row(ui, "Ripples up to", |ui| ui_kit::number_field(ui, &mut self.ripples, 0.5..=50.0, 0.5, " mm")));
        ui_kit::checkbox(ui, "Keep edges sharp", &mut self.edges).backing_on_hover_text("Otherwise edges are rounded as well");
        if let Some(k) = pair(ui, [("smooth", "Smooth", true, Button::Normal, TOOLS[0].tip), ("flatten", "Flatten", edit.chosen > 0, Button::Normal, TOOLS[3].tip)]) {
            pressed = Some(["smooth", "flatten"][k]);
        }
        ui.add_space(t.space_6);
        let about = "How many of a hundred triangles are left when you press Fewer triangles";
        ui_kit::with_row_label_tooltip(ui, about, |ui| ui_kit::row(ui, "Keep", |ui| ui_kit::number_field(ui, &mut self.keep, 1.0..=95.0, 5.0, " %")));
        match pair(ui, [("fewer", "Fewer triangles", true, Button::Normal, TOOLS[1].tip), ("more", "More triangles", true, Button::Normal, TOOLS[2].tip)]) {
            Some(0) => pressed = Some("fewer"),
            Some(_) => pressed = Some("more"),
            None => {}
        }
        if let Some(k) = pair(ui, [("even", "Even triangles", true, Button::Normal, TOOLS[5].tip), ("spikes", "Remove spikes", true, Button::Normal, TOOLS[4].tip)]) {
            pressed = Some(["even", "spikes"][k]);
        }
        ui.add_space(t.space_6);
        ui_kit::with_row_label_tooltip(ui, "How thick the wall is that Thicken and Hollow make", |ui| ui_kit::row(ui, "Wall", |ui| ui_kit::number_field(ui, &mut self.wall, 0.2..=100.0, 0.5, " mm")));
        if let Some(k) = pair(ui, [("thicken", "Thicken", true, Button::Normal, TOOLS[6].tip), ("hollow", "Hollow", true, Button::Normal, TOOLS[7].tip)]) {
            pressed = Some(["thicken", "hollow"][k]);
        }
        ui_kit::row(ui, "Push by", |ui| ui_kit::number_field(ui, &mut self.push, 0.02..=100.0, 0.1, " mm"));
        let (out, into) = ("Moves the surface out, everywhere as far", "Moves the surface in, everywhere as far: room for something that has to fit");
        if let Some(k) = pair(ui, [("push out", "Push out", true, Button::Normal, out), ("push in", "Push in", true, Button::Normal, into)]) {
            pressed = Some(["push_out", "push_in"][k]);
        }
        if let Some(k) = pair(ui, [("sharpen", "Sharpen edge", edit.chosen > 0, Button::Normal, TOOLS[9].tip), ("turn over", "Turn over", true, Button::Normal, TOOLS[8].tip)]) {
            pressed = Some(["sharpen", "turn_over"][k]);
        }
        let about = "Makes the whole mesh so much larger or smaller, for example for a material that shrinks. The scanned points keep their size";
        ui_kit::with_row_label_tooltip(ui, about, |ui| ui_kit::row(ui, "Scale to", |ui| {
            let field = ui_kit::number_field(ui, &mut self.scale, 1.0..=10_000.0, 1.0, " %");
            if ui.add_enabled_ui(self.scale != 100.0, |ui| ui_kit::button(ui, "Scale", Button::Small).clicked()).inner {
                pressed = Some("scale");
            }
            field
        }));
        let ask = pressed.and_then(|id| self.ask(id));
        if pressed == Some("scale") {
            // A second press does not do it again by mistake.
            self.scale = 100.0;
        }
        ask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_does_something_and_has_an_icon() {
        for t in TOOLS {
            assert!(Rework::default().ask(t.id).is_some_and(|a| a.0.strip_prefix("/edit/") == Some(t.id)), "{}", t.id);
            assert!(crate::look::has_icon(t.icon), "{}", t.icon);
        }
        assert!(Rework::default().ask("push_out").is_some() && Rework::default().ask("scale").is_some() && Rework::default().ask("moon").is_none());
    }
}
