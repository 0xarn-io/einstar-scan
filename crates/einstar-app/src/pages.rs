//! The pages of Preferences about turning the 3D view: what stands in its corner. What
//! can be set there is SolidCraft's choice, in the kit's parts and our own words.

use egui::Ui;
use solidcraft_ui_kit::{self as ui_kit, Button, PictureChoice, PictureChoiceSize, Slider};

use crate::navigator::{axes_figure, solid_figure, Settings, CORNERS};

/// Draws the Navigation page. Whether the scan that is open is to become the body.
pub fn navigation(ui: &mut Ui, labels: f32, set: &mut Settings) -> bool {
    let mut use_scan = false;
    ui_kit::settings_page(ui, |ui| {
        ui_kit::settings_heading(ui, "Navigation", "What turns the 3D view from its corner, and how it goes to a view.");
        ui_kit::settings_section(ui, "navigator", "In the corner of the 3D view", |ui| {
            let options = [PictureChoice { key: "axes", label: "Axes", figure: axes_figure }, PictureChoice { key: "solid", label: "Solid", figure: solid_figure }];
            let size = PictureChoiceSize { width: 180.0, aspect: 1.55, caption: false };
            if let Some(at) = ui_kit::settings_picture_choices_sized(ui, "navigator", "In the corner", &options, usize::from(set.solid), true, size) {
                set.solid = at == 1;
            }
            ui_kit::settings_form(ui, labels, |ui| {
                ui_kit::settings_row_help(ui, "Corner", "Where it stands. A right click on it offers the same", |ui| {
                    let mut at = CORNERS.iter().position(|c| c.0 == set.corner).unwrap_or(0);
                    ui_kit::dropdown(ui, "navigator corner", &mut at, &CORNERS.map(|c| c.2));
                    set.corner = CORNERS[at.min(CORNERS.len() - 1)].0;
                });
            });
            ui_kit::checkbox(ui, "Show the Turn Around button", &mut set.turn_around);
            ui_kit::settings_short_note(ui, "Drag it to turn the view. Press an end of the axes, or a side of the solid, to look from there.");
        });
        ui_kit::settings_section(ui, "solid", "Solid", |ui| {
            ui.add_enabled_ui(set.solid, |ui| {
                ui_kit::settings_form(ui, labels, |ui| {
                    ui_kit::settings_row_help(ui, "Shape", "A cube, or a scan of your own in small", |ui| {
                        let mut at = usize::from(set.scan);
                        if set.body.is_none() {
                            ui_kit::settings_segments(ui, "Shape", &mut at, &["Cube"]);
                        } else if ui_kit::settings_segments(ui, "Shape", &mut at, &["Cube", "Scan"]) {
                            set.scan = at == 1;
                        }
                    });
                    if set.scan {
                        ui_kit::settings_row_help(ui, "Colours", "Those of the scan, or those of the theme", |ui| {
                            let mut at = usize::from(!set.own_colors);
                            if ui_kit::settings_segments(ui, "Colours", &mut at, &["Scan", "Theme"]) {
                                set.own_colors = at == 0;
                            }
                        });
                    }
                });
                use_scan = ui_kit::button(ui, "Use the scan that is open", Button::Normal).clicked();
                ui_kit::settings_short_note(ui, "A small copy is kept, so it stays when you open another scan. The scan needs a surface: points alone do not do.");
                ui_kit::checkbox(ui, "Show the arrows", &mut set.arrows);
                ui_kit::checkbox(ui, "Show the Home button", &mut set.home);
                ui.add_enabled_ui(set.arrows, |ui| {
                    ui_kit::checkbox(ui, "Straight arrows turn the other way", &mut set.back_arrows);
                    ui_kit::checkbox(ui, "Curved arrows turn the other way", &mut set.back_rolls);
                });
            });
        });
        ui_kit::settings_section(ui, "views", "Going to a view", |ui| {
            ui_kit::checkbox(ui, "Choosing a view also shows everything", &mut set.fit);
            ui_kit::checkbox(ui, "Turn smoothly to a view", &mut set.glide);
            ui.add_enabled_ui(set.glide, |ui| {
                ui_kit::settings_form(ui, labels, |ui| {
                    ui_kit::settings_row_help(ui, "Speed", "How fast the view turns to where you want it", |ui| {
                        ui_kit::slider(ui, &mut set.speed, 0.5..=3.0, Slider { step: Some(0.1), format: |v| format!("{v:.1}×"), ..Default::default() })
                    });
                });
            });
        });
    });
    use_scan
}
