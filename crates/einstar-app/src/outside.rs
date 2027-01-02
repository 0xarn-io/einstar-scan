//! The page of Preferences for a phone or a tracker that is fixed to the scanner. What is set here
//! counts at once. The program keeps the first switch itself; the one for the network is never kept.

use egui::Ui;
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, StatusTone};

use crate::{edit, themes};

const GUIDE: &str = "https://github.com/0xarn-io/einstar-scan/blob/main/docs/addon.md";

/// How it stands, as the program tells.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Told {
    pub on: bool,
    pub network: bool,
    /// Places per second.
    pub rate: u64,
    pub say: String,
    /// Who sends them.
    pub from: Option<String>,
}

impl Told {
    pub fn read(v: &Value) -> Option<Told> {
        let text = |v: &Value| v.as_str().map(str::to_string);
        Some(Told { on: v["on"].as_bool()?, network: v["network"] == true, rate: v["rate"].as_u64().unwrap_or(0), say: text(&v["say"]).unwrap_or_default(), from: text(&v["from"]) })
    }
}

#[derive(Default)]
pub struct Page {
    pub told: Option<Told>,
    /// Whether the network may be opened is being asked.
    asking: bool,
    /// Commands to run.
    pub asks: Vec<(&'static str, Value)>,
}

impl Page {
    /// Both switches each time: what is not given goes off.
    fn switch(&mut self, on: bool, network: bool) {
        self.asking = false;
        self.asks.push(("outside.use", json!({ "on": on, "network": on && network })));
    }

    /// Nobody is asked any more once the page is left.
    pub fn left(&mut self) {
        self.asking = false;
    }

    pub fn usual(&mut self) {
        if self.told.as_ref().is_some_and(|t| t.on) {
            self.switch(false, false);
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, labels: f32) {
        let told = self.told.clone().unwrap_or_default();
        self.asking &= told.on && !told.network;
        let note = |ui: &mut Ui, text: &str| themes::status_line(ui, text, StatusTone::Dim);
        ui_kit::settings_page(ui, |ui| {
            ui_kit::settings_heading(ui, "Phone or tracker", "Something fixed to the scanner that knows roughly where it is. What you switch here counts at once.");
            ui_kit::settings_section(ui, "addon", "On the scanner", |ui| {
                let mut on = told.on;
                if ui_kit::checkbox(ui, "Phone or tracker on the scanner", &mut on).changed() {
                    self.switch(on, false);
                }
                note(ui, "Helps to find the place again after it was lost. It only says where to look; what the scanner sees still decides. Not yet tried with a real phone.");
                note(ui, "While it is on, port 8327 is open for programs on this computer and for a phone on its USB cable. It stays on, also after a restart, until you switch it off.");
                let link = themes::readable(ui.visuals().hyperlink_color, Tokens::get().panel, 4.5);
                ui.hyperlink_to(egui::RichText::new("How to set it up, step by step").color(link), GUIDE).on_hover_text(GUIDE);
                if told.on {
                    ui_kit::settings_form(ui, labels, |ui| {
                        ui_kit::value_row(ui, "Now", if told.say.is_empty() { "Starting\u{2026}" } else { &told.say });
                        if told.rate > 0 {
                            ui_kit::value_row(ui, "Places", &format!("{} a second", told.rate));
                        }
                    });
                    if ui_kit::button(ui, "Forget how it sits", Button::Normal).backing_on_hover_text("For when it was moved on its holder. How it sits is found out anew with the next scan").clicked() {
                        self.asks.push(("outside.forget", json!({})));
                    }
                }
            });
            ui_kit::settings_section(ui, "network", "Network", |ui| {
                ui.add_enabled_ui(told.on, |ui| {
                    // Ticked only once it is open, not while that is being asked.
                    let mut network = told.network;
                    if ui_kit::checkbox(ui, "Also from the network", &mut network).changed() {
                        match network {
                            true => self.asking = !self.asking,
                            false => self.switch(true, false),
                        }
                    }
                });
                note(ui, "Only for a tracker or a program on another computer. Not needed for a phone on the cable. It goes off by itself when the program is closed, or when the switch above is switched off.");
                if told.network {
                    themes::status_line(ui, "Anybody on the same network can send places now, without a password.", StatusTone::Warning);
                    ui_kit::settings_form(ui, labels, |ui| ui_kit::value_row(ui, "Who sends", told.from.as_deref().unwrap_or("Nobody")));
                }
                if self.asking {
                    themes::status_line(ui, "Anybody on the same network can then send places, without a password. They can stop the help, and while the scan has lost its place they can lead it to a wrong spot. Only for a network you trust.", StatusTone::Warning);
                    match edit::pair(ui, [("network no", "Cancel", true, Button::Primary, ""), ("network yes", "Allow", true, Button::DangerOutlined, "Until the program is closed")]) {
                        Some(0) => self.asking = false,
                        Some(_) => self.switch(true, true),
                        None => {}
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Event, PointerButton, Pos2, Rect};

    fn words(shape: &egui::Shape, out: &mut Vec<(String, Pos2)>) {
        match shape {
            egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect().center())),
            egui::Shape::Vec(all) => all.iter().for_each(|s| words(s, out)),
            _ => {}
        }
    }

    /// Draws the page, and presses the words that are given. What is there after that.
    fn press(ctx: &egui::Context, page: &mut Page, on: Option<&str>) -> Vec<(String, Pos2)> {
        let frame = |page: &mut Page, events: Vec<Event>| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 900.0))), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| page.draw(ui, 150.0));
            let mut seen = Vec::new();
            out.shapes.iter().for_each(|s| words(&s.shape, &mut seen));
            seen
        };
        let seen = (0..3).map(|_| frame(page, vec![])).last().unwrap();
        let Some(on) = on else { return seen };
        let at = seen.iter().find(|w| w.0 == on).unwrap_or_else(|| panic!("no {on} in {seen:?}")).1 + vec2(1.0, 0.0);
        let button = |pressed| Event::PointerButton { pos: pos2(at.x, at.y), button: PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(page, vec![Event::PointerMoved(at)]);
        frame(page, vec![button(true)]);
        frame(page, vec![button(false)]);
        frame(page, vec![])
    }

    #[test]
    fn the_network_is_opened_only_after_a_question() {
        crate::look::install();
        let ctx = egui::Context::default();
        crate::look::fonts(&ctx);
        let mut page = Page { told: Told::read(&json!({ "on": false, "network": false, "rate": 0, "say": "" })), ..Default::default() };
        // Off: nothing can be asked of the network.
        press(&ctx, &mut page, Some("Also from the network"));
        assert!(page.asks.is_empty() && !page.asking);
        press(&ctx, &mut page, Some("Phone or tracker on the scanner"));
        assert_eq!(std::mem::take(&mut page.asks), [("outside.use", json!({ "on": true, "network": false }))]);
        page.told.as_mut().unwrap().on = true;
        for (answer, asked) in [("Cancel", vec![]), ("Allow", vec![("outside.use", json!({ "on": true, "network": true }))])] {
            let seen = press(&ctx, &mut page, Some("Also from the network"));
            assert!(page.asks.is_empty() && seen.iter().any(|w| w.0.contains("without a password")), "{seen:?}");
            press(&ctx, &mut page, Some(answer));
            assert_eq!(std::mem::take(&mut page.asks), asked, "{answer}");
            assert!(!page.asking);
        }
        // Who sends is told while it is open.
        (page.told.as_mut().unwrap().network, page.told.as_mut().unwrap().from) = (true, Some("10.0.0.7".into()));
        assert!(press(&ctx, &mut page, None).iter().any(|w| w.0 == "10.0.0.7"));
        press(&ctx, &mut page, Some("Also from the network"));
        assert_eq!(std::mem::take(&mut page.asks), [("outside.use", json!({ "on": true, "network": false }))]);
        page.usual();
        assert_eq!(page.asks, [("outside.use", json!({ "on": false, "network": false }))]);
    }
}
