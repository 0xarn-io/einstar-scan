//! What the person says about the part before it is packed for an agent. The program cannot know
//! what it is for, and an agent would have to guess.

use egui::Id;
use solidcraft_ui_kit as ui_kit;
use solidcraft_theme::Tokens;

/// The program takes no more.
const MOST: usize = 4000;

/// What is asked, and what was said.
#[derive(Default)]
pub struct Brief {
    /// What is to be packed, while it is asked: for CAD or not, and with photos or not.
    asked: Option<(bool, bool)>,
    /// It was only just asked, and the field has to get the keys.
    fresh: bool,
    /// The scan it is about. It stays while that is open, for the next pack.
    of: Option<String>,
    text: String,
}

impl Brief {
    pub fn ask(&mut self, of: Option<String>, cad: bool, photos: bool) {
        self.follow(of);
        (self.asked, self.fresh) = (Some((cad, photos)), true);
    }

    /// What was said about one scan is not for another.
    pub fn follow(&mut self, of: Option<String>) {
        // A new scan gets its name once it is saved.
        if self.of.is_some() && self.of != of {
            *self = Brief::default();
        }
        self.of = of;
    }

    pub fn asks(&self) -> bool {
        self.asked.is_some()
    }

    pub fn text(&self) -> &str {
        self.text.trim()
    }

    /// Asks for it. Tells what to pack once that is answered; `ready` is whether it can be now.
    pub fn question(&mut self, ctx: &egui::Context, ready: bool) -> Option<(bool, bool)> {
        let (cad, photos) = self.asked?;
        let heading = if cad { "Pack for CAD" } else { "Pack for an agent" };
        let id = Id::unique("what the part is for");
        let window = ui_kit::Confirm::new(Id::unique("brief"), "pack", heading).actions("Pack", "Cancel", None).selected(ui_kit::Action::Ok);
        let (closed, action) = window.show(ctx, ready, |ui| {
            let t = Tokens::get();
            let say = |ui: &mut egui::Ui, text: &str, color| _ = ui.add(egui::Label::new(egui::RichText::new(text).size(t.font_label).color(color)).wrap());
            say(ui, "What is it for, and which sizes have to fit something else?", t.form_ink);
            ui_kit::text_area(ui, "What is it for, and which sizes have to fit something else?", id, &mut self.text, 4, MOST);
            say(ui, "The agent reads this first. Also say what touched it and was cut away. You can leave it empty.", t.text_dim);
            say(ui, if photos { "Photos go in too, cropped to the object." } else { "No photos go in." }, t.text_dim);
        });
        if std::mem::take(&mut self.fresh) {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        match action {
            ui_kit::Action::Ok => self.asked.take(),
            ui_kit::Action::None if !closed => None,
            _ => {
                self.asked = None;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_said_stays_with_its_scan() {
        let mut brief = Brief::default();
        let name = |n: &str| Some(n.to_string());
        brief.ask(None, false, true);
        brief.text = " A lid ".into();
        // Saved meanwhile.
        brief.follow(name("one"));
        assert!(brief.asks() && brief.text() == "A lid");
        brief.asked = None;
        brief.ask(name("one"), true, false);
        assert!(brief.asked == Some((true, false)) && brief.text() == "A lid");
        brief.follow(name("two"));
        assert!(!brief.asks() && brief.text().is_empty());
    }
}
