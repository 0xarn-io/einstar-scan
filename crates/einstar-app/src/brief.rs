//! What the person says about the part before it is packed for an agent. The program cannot know
//! what it is for, and an agent would have to guess.

use egui::{vec2, CursorIcon, FontId, Id, Response, ScrollArea, Sense, StrokeKind, Ui, UiBuilder};
use solidcraft_ui_kit::{self as ui_kit, AssistantToolState, BackingTooltipExt as _, Button};
use solidcraft_theme::Tokens;

use crate::chat::{self, Help};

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
    /// The end of the text as the assistant wrote it. Its next answer takes the place of this one,
    /// unless the person has changed it.
    answer: String,
    /// What is to be said about its help, such as why there is none.
    note: Option<String>,
    /// What the person wants of the assistant.
    pub wish: Option<Wish>,
    /// What was to be packed the last time it was asked.
    last: Option<(bool, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wish {
    Write,
    Stop,
}

/// A field for a few lines. They begin at its top, where the kit's own field puts them in its
/// middle, and more than there is room for can be scrolled.
pub fn lines(ui: &mut Ui, label: &str, id: Id, text: &mut String, rows: usize) -> Response {
    let t = Tokens::get();
    let (rect, back) = ui.allocate_exact_size(vec2(ui.available_width(), t.control_height * rows as f32), Sense::click());
    let back = back.on_hover_cursor(CursorIcon::Text);
    let edge = if ui.memory(|m| m.has_focus(id)) { ui.visuals().selection.stroke } else { ui.style().interact(&back).bg_stroke };
    ui.painter().rect(rect, t.control_radius, t.input_fill(), edge, StrokeKind::Inside);
    t.input_bevel(ui, &back);
    let mut inside = rect.shrink2(vec2(t.form_inset, t.space_6));
    // The kit puts a single line into the middle of a row: that row begins higher, so that the
    // line stands where the first of several does.
    let high = ui.painter().layout(text.clone(), FontId::proportional(t.font_label), t.form_ink, inside.width()).size().y;
    inside.min.y -= ((t.control_height + t.space_2 - high) / 2.0).max(0.0);
    let mut inner = ui.new_child(UiBuilder::new().id_salt(id).max_rect(inside));
    inner.set_clip_rect(ui.clip_rect().intersect(rect.shrink(t.space_2)));
    let typed = ScrollArea::vertical().id_salt("lines").auto_shrink([false, false]).show(&mut inner, |ui| ui_kit::assistant_input(ui, id, text, "")).inner;
    typed.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::MultilineTextInput, ui.is_enabled(), label);
        info.current_text_value = Some(text.clone());
        info
    });
    // Below the last line, too.
    if back.clicked() {
        typed.request_focus();
    }
    typed
}

impl Brief {
    pub fn ask(&mut self, of: Option<String>, cad: bool, photos: bool) {
        self.follow(of);
        (self.asked, self.fresh, self.note) = (Some((cad, photos)), true, None);
        self.last = self.asked;
    }

    /// What the person wrote, without an answer that still stands there as it came.
    pub fn typed(&self) -> &str {
        let text = self.text.trim();
        if self.answer.is_empty() { text } else { text.strip_suffix(self.answer.as_str()).unwrap_or(text).trim_end() }
    }

    /// Puts what the assistant wrote after what the person did, or says why it wrote nothing.
    pub fn take(&mut self, answer: Result<String, String>) {
        let answer = match answer {
            Ok(answer) => answer,
            Err(why) => return self.note = Some(format!("{}. Nothing was changed here.", why.trim_end_matches('.'))),
        };
        let typed = self.typed().to_string();
        let before = if typed.is_empty() { typed } else { typed + "\n\n" };
        let whole = answer.trim();
        self.answer = whole.chars().take(MOST.saturating_sub(before.chars().count())).collect::<String>().trim_end().into();
        self.note = Some(if self.answer == whole { "Read it, and change what is not right." } else { "Read it, and change what is not right. Its end was cut off: 4000 characters is the most." }.into());
        self.text = before + &self.answer;
    }

    /// Asks with an answer from the assistant's panel in it.
    pub fn ask_with(&mut self, of: Option<String>, answer: String) {
        let (cad, photos) = self.last.unwrap_or((false, true));
        self.ask(of, cad, photos);
        self.take(Ok(answer));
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
    /// `help`: whether the assistant can write it.
    pub fn question(&mut self, ctx: &egui::Context, ready: bool, help: &Help) -> Option<(bool, bool)> {
        let (cad, photos) = self.asked?;
        let heading = if cad { "Pack for CAD" } else { "Pack for an agent" };
        let id = Id::unique("what the part is for");
        let window = ui_kit::Confirm::new(Id::unique("brief"), "pack", heading).actions("Pack", "Cancel", None).selected(ui_kit::Action::Ok);
        let (closed, action) = window.show(ctx, ready, |ui| {
            let t = Tokens::get();
            let say = |ui: &mut egui::Ui, text: &str, color| _ = ui.add(egui::Label::new(egui::RichText::new(text).size(t.font_label).color(color)).wrap());
            say(ui, "What is it for, and which sizes have to fit something else?", t.form_ink);
            lines(ui, "What is it for, and which sizes have to fit something else?", id, &mut self.text, 5);
            if let Some((end, _)) = self.text.char_indices().nth(MOST) {
                self.text.truncate(end);
            }
            ui.horizontal_wrapped(|ui| match help {
                Help::None => {}
                Help::No(why) => {
                    ui.add_enabled_ui(false, |ui| ui_kit::button(ui, ASK, Button::Normal)).inner.backing_on_disabled_hover_text(why);
                    say(ui, why, t.text_dim);
                }
                Help::Ready(who, costs) => {
                    let costs = if *costs { " Anthropic bills your key for it." } else { "" };
                    let tip = format!("Sends a picture of the scan as you see it, its sizes and what you wrote here to {who}, which writes a text for you. It is put after yours, and nothing is packed yet.{costs}");
                    if ui_kit::button(ui, ASK, Button::Normal).backing_on_hover_text(tip).clicked() {
                        (self.wish, self.note) = (Some(Wish::Write), None);
                    }
                }
                Help::Works => {
                    chat::status(ui, AssistantToolState::Running);
                    say(ui, "The Assistant is writing…", t.text_dim);
                    if ui_kit::button(ui, "Stop", Button::Normal).clicked() {
                        self.wish = Some(Wish::Stop);
                    }
                }
            });
            if let Some(note) = &self.note {
                say(ui, note, t.form_ink);
            }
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

const ASK: &str = "Ask the Assistant";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_comes_after_what_was_typed_and_takes_the_place_of_the_last() {
        let mut brief = Brief { text: "phone charger ".into(), ..Default::default() };
        brief.take(Ok("It holds a phone. ".into()));
        assert!(brief.text() == "phone charger\n\nIt holds a phone." && brief.typed() == "phone charger");
        brief.take(Ok("It charges a phone.".into()));
        assert_eq!(brief.text(), "phone charger\n\nIt charges a phone.");
        // Nothing is lost when there is none, or when the person has changed it.
        brief.take(Err("It was stopped".into()));
        assert!(brief.text().ends_with("It charges a phone.") && brief.note.as_ref().unwrap().starts_with("It was stopped. "));
        brief.text.push_str(" The pins matter.");
        brief.take(Ok("It is a charger.".into()));
        assert_eq!(brief.text(), "phone charger\n\nIt charges a phone. The pins matter.\n\nIt is a charger.");
        brief.take(Ok("é".repeat(5000)));
        assert!(brief.text().chars().count() == MOST && brief.note.as_ref().unwrap().contains("cut off"));
        // From the panel, with the question closed.
        let mut brief = Brief::default();
        brief.ask_with(Some("one".into()), "A lid.".into());
        assert!(brief.asked == Some((false, true)) && brief.text() == "A lid.");
    }

    #[test]
    fn what_is_typed_begins_at_the_top_of_the_field() {
        let ctx = egui::Context::default();
        crate::look::install();
        crate::look::fonts(&ctx);
        let mut begins = |mut text: String| {
            let mut out = None;
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 300.0))), ..Default::default() };
                out = Some(ctx.run_ui(input, |ui| _ = lines(ui, "What", Id::unique("x"), &mut text, 5)));
            }
            let shapes = out.unwrap().shapes;
            let words = shapes.iter().find_map(|s| match &s.shape { egui::Shape::Text(t) if !t.galley.is_empty() => Some(t.pos), _ => None }).unwrap();
            let field = shapes.iter().find_map(|s| match &s.shape { egui::Shape::Rect(r) => Some(r.rect), _ => None }).unwrap();
            assert!(field.height() > 100.0);
            words - field.min
        };
        let (one, more) = (begins("phone charger".into()), begins("phone charger\nand glue bar".into()));
        assert!((4.0..=12.0).contains(&one.x) && (2.0..=10.0).contains(&one.y) && (one - more).length() < 1.1, "{one} {more}");
    }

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
