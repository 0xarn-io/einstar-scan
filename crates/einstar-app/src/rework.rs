//! The tools that work the surface of the mesh anew: what each sends, and its settings in the card.

use egui::Ui;
use serde_json::{json, Value};
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _};

/// What is sent to the program.
pub type Ask = (&'static str, Value);

/// What was set on the cards.
pub struct Rework {
    /// Ripples up to this wide go.
    ripples: f64,
    edges: bool,
    /// So many of a hundred triangles stay.
    keep: f64,
    /// How thick a wall is.
    wall: f64,
    /// How far the surface is pushed.
    pub push: f64,
    /// How large it becomes, of a hundred.
    scale: f64,
    /// Repair All closes holes up to this long around, and takes loose bits under this size away.
    holes: f64,
    loose: f64,
}

impl Default for Rework {
    fn default() -> Self {
        Rework { ripples: 3.0, edges: true, keep: 50.0, wall: 2.0, push: 0.2, scale: 100.0, holes: 10.0, loose: 5.0 }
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
            "repair_all" => ("/edit/repair_all", json!({ "holes_mm": self.holes, "loose_mm": self.loose })),
            "turn_over" => ("/edit/turn_over", json!({})),
            "scale" => ("/edit/scale", json!({ "percent": self.scale })),
            _ => return None,
        })
    }

    /// The settings of the tool with this name.
    pub fn settings(&mut self, ui: &mut Ui, id: &str) {
        let mut number = |[label, tip]: [&str; 2], value: &mut f64, range: std::ops::RangeInclusive<f64>, step: f64, unit: &str| {
            ui_kit::with_row_label_tooltip(ui, tip, |ui| ui_kit::row(ui, label, |ui| _ = ui_kit::number_field(ui, value, range, step, unit)));
        };
        match id {
            "smooth" => {
                number(["Ripples up to", "What goes up and down within this width is evened out. What is larger stays"], &mut self.ripples, 0.5..=50.0, 0.5, " mm");
                ui_kit::checkbox(ui, "Keep edges sharp", &mut self.edges).backing_on_hover_text("Otherwise edges are rounded as well");
            }
            "fewer" => number(["Keep", "How many of a hundred triangles are left"], &mut self.keep, 1.0..=95.0, 5.0, " %"),
            "thicken" | "hollow" => number(["Wall", "How thick the wall is"], &mut self.wall, 0.2..=100.0, 0.5, " mm"),
            "repair_all" => {
                number(["Holes up to", "Holes up to this long around are closed. Larger ones may be where the scan ends"], &mut self.holes, 0.0..=1000.0, 5.0, " mm");
                number(["Loose bits under", "Pieces smaller than this across go. The largest piece always stays"], &mut self.loose, 0.0..=1000.0, 0.5, " mm");
            }
            "scale" => number(["Scale to", "Of the size it has now"], &mut self.scale, 1.0..=10_000.0, 1.0, " %"),
            _ => {}
        }
    }

    /// Whether it would change anything as it is set.
    pub fn ready(&self, id: &str) -> bool {
        id != "scale" || self.scale != 100.0
    }

    /// It was pressed.
    pub fn asked(&mut self, id: &str) {
        if id == "scale" {
            // A second press does not do it again by mistake.
            self.scale = 100.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::CARDS;

    #[test]
    fn every_tool_for_the_surface_does_something() {
        let asks = |id: &str| Rework::default().ask(id);
        for c in CARDS.iter().filter(|c| ["Surface", "Shape"].contains(&c.group) && c.id != "push" || c.id == "repair_all") {
            assert!(asks(c.id).is_some_and(|a| a.0.strip_prefix("/edit/") == Some(c.id)), "{}", c.id);
        }
        assert!(asks("push_out").is_some() && asks("push_in").is_some() && asks("moon").is_none());
        let mut scaled = Rework { scale: 102.0, ..Rework::default() };
        assert!(scaled.ready("scale"));
        scaled.asked("scale");
        assert!(!scaled.ready("scale") && scaled.ready("smooth"));
    }
}
