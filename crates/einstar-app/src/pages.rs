//! The pages of Preferences about turning the 3D view: what stands in its corner, and the 3D
//! mouse. What can be set there is SolidCraft's choice, in the kit's parts and our own words.

use egui::{vec2, Sense, Ui};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::space_mouse::{buttons, Problem, Stage, MAX_DEAD_ZONE_SHARE};
use solidcraft_ui_kit::{self as ui_kit, BackingTooltipExt as _, Button, Column, PictureChoice, PictureChoiceSize, SettingsBadgeTone, Slider, Text};

use crate::navigator::{axes_figure, solid_figure, Settings, CORNERS};
use crate::spacemouse::{self, button_name, reassign, Cap, Job, JOBS, MOTIONS, ROWS, SAME, SPEEDS};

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
        if set.solid {
            ui_kit::settings_section(ui, "solid", "Solid", |ui| {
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
        }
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

/// What to do with the cap for each step of setting it right.
const STEPS: [&str; 12] = [
    "Slide the cap to the right, hold it, then let go.",
    "Slide the cap to the left, hold it, then let go.",
    "Pull the cap towards you, hold it, then let go.",
    "Push the cap away from you, hold it, then let go.",
    "Press the cap down, hold it, then let go.",
    "Lift the cap, hold it, then let go.",
    "Tilt the cap towards you, hold it, then let go.",
    "Tilt the cap away from you, hold it, then let go.",
    "Tilt the cap to the left, hold it, then let go.",
    "Tilt the cap to the right, hold it, then let go.",
    "Twist the cap clockwise, hold it, then let go.",
    "Twist the cap anticlockwise, hold it, then let go.",
];

/// Draws the page of the 3D mouse.
pub fn mouse3d(ui: &mut Ui, labels: f32, set: &mut spacemouse::Settings, cap: &mut Cap) {
    ui_kit::settings_page(ui, |ui| {
        ui_kit::settings_heading(ui, "SpaceMouse", "Move and turn the 3D view with the cap of a 3D mouse.");
        ui_kit::settings_section(ui, "mouse3d", "SpaceMouse", |ui| {
            let (name, badge, tone) = match &cap.device {
                _ if !set.on => ("The SpaceMouse is not used", "Off", SettingsBadgeTone::Neutral),
                Some((_, name)) => (name.as_str(), "Connected", SettingsBadgeTone::Success),
                None if cap.shut => ("There is a SpaceMouse, but it cannot be read", "Not readable", SettingsBadgeTone::Warning),
                None => ("No SpaceMouse found. It is noticed by itself when you connect it", "Not connected", SettingsBadgeTone::Neutral),
            };
            ui.horizontal(|ui| {
                ui_kit::settings_state_badge(ui, badge, tone);
                ui_kit::text(ui, name, Text::Note("mouse3d_name"));
            });
            ui_kit::checkbox(ui, "Use the SpaceMouse", &mut set.on);
            ui.add_enabled_ui(set.on, |ui| {
                ui_kit::settings_form(ui, labels, |ui| {
                    ui_kit::settings_row_help(ui, "Speed", "How far the view goes for the same push", |ui| {
                        ui_kit::slider(ui, &mut set.speed, SPEEDS, Slider { step: Some(0.05), format: |v| format!("{v:.2}×"), ..Default::default() })
                    });
                    ui_kit::settings_row_help(ui, "The cap moves", "What you see goes the way you push. Or you move yourself that way, and what you see goes the other way", |ui| {
                        let mut at = usize::from(set.camera);
                        if ui_kit::settings_segments(ui, "The cap moves", &mut at, &["What you see", "You"]) {
                            set.camera = at == 1;
                        }
                    });
                    ui_kit::settings_row_help(ui, "Turns about", "The middle of the view, or the part of the scan that is in the middle when you begin to turn", |ui| {
                        let mut at = usize::from(set.traced);
                        if ui_kit::settings_segments(ui, "Turns about", &mut at, &["The view", "The scan"]) {
                            set.traced = at == 1;
                        }
                    });
                });
                ui_kit::checkbox(ui, "Keep the horizon level", &mut set.level);
                ui_kit::checkbox(ui, "Move without turning", &mut set.no_turn);
            });
            ui_kit::settings_short_note(ui, "It moves the view while this window is in front. Home makes a leaning view level again.");
        });
        ui_kit::settings_section(ui, "mouse3d_axes", "Axes", |ui| axes(ui, set, cap));
        ui_kit::settings_section(ui, "mouse3d_buttons", "Buttons", |ui| cap_buttons(ui, labels, set, cap));
        ui_kit::settings_section(ui, "mouse3d_right", "Set it right", |ui| set_right(ui, labels, set, cap));
    });
}

fn axes(ui: &mut Ui, set: &mut spacemouse::Settings, cap: &Cap) {
    let t = Tokens::get();
    let names = ["The view goes", "Now", "Other way", "Speed", "When you"];
    let columns = [
        Column::new(names[0], 1.4).flex(),
        Column::new(names[1], 1.0).flex(),
        Column::new(names[2], 0.6).flex(),
        Column::new(names[3], 0.0).min_content_width(t.space_24 * 2.0 + t.space_16),
        Column::new(names[4], 1.6).flex(),
    ];
    let on = set.on;
    ui_kit::table_fitted(ui, "mouse3d_axes", &columns, "", |ui, table| {
        // The kit's own headings are too faint in one of the themes.
        table.headers(ui, |ui, k| {
            let name = egui::RichText::new(names[k]).font(ui_kit::type_face::semibold(t.font_small)).color(t.text);
            ui.add(egui::Label::new(name).truncate());
            true
        });
        for (row, name) in ROWS.into_iter().enumerate() {
            let (value, rest) = cap.meter(set, row);
            ui.push_id(("mouse3d", row), |ui| {
                table.row(ui, name, false, |cells| {
                    cells.cell(|ui| ui_kit::text(ui, name, Text::Cell));
                    cells.cell(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), t.space_14), Sense::hover());
                        ui_kit::live_axis_bar_in(ui, rect, if on { value } else { 0.0 }, rest);
                    });
                    cells.cell(|ui| ui_kit::named_control(ui, name, |ui| ui.add_enabled_ui(on, |ui| ui_kit::checkbox(ui, "", &mut set.back[row]))));
                    cells.cell(|ui| ui_kit::named_control(ui, name, |ui| ui.add_enabled_ui(on, |ui| ui_kit::settings_axis_gain(ui, &mut set.gain[row]))));
                    cells.cell(|ui| {
                        ui_kit::named_control(ui, name, |ui| {
                            ui.add_enabled_ui(on, |ui| {
                                let mut from = set.source[row];
                                ui_kit::dropdown(ui, &format!("mouse3d source {row}"), &mut from, &MOTIONS);
                                if from != set.source[row] {
                                    reassign(&mut set.source, row, from);
                                }
                            })
                        })
                    });
                });
            });
        }
    });
    ui_kit::settings_short_note(ui, "Two motions change places when you choose one that is taken.");
    ui.add_enabled_ui(on && set.source != SAME, |ui| {
        if ui_kit::button(ui, "Each motion to its own axis", Button::Normal).clicked() {
            set.source = SAME;
        }
    });
}

fn cap_buttons(ui: &mut Ui, labels: f32, set: &mut spacemouse::Settings, cap: &Cap) {
    let Some(((ids, _), key)) = cap.device.as_ref().zip(cap.key()) else {
        ui_kit::settings_short_note(ui, "Connect a SpaceMouse to choose what its buttons do.");
        return;
    };
    ui_kit::settings_short_note(ui, "Press a button of the SpaceMouse to find it here, then choose what it does.");
    let jobs = set.jobs_of(&key, *ids);
    // As they lie on the device, where that is known; then those that were pressed or given something to do.
    let mut numbers = buttons::measured(ids.0, ids.1);
    for n in jobs.keys().copied().chain(cap.pressed.iter()) {
        if !numbers.contains(&n) {
            numbers.push(n);
        }
    }
    ui_kit::settings_form(ui, labels, |ui| {
        for n in numbers {
            let now = jobs.get(&n).copied().unwrap_or(Job::Nothing);
            let name = button_name(*ids, n);
            // The one that was pressed last is pointed out.
            let label = if cap.last == Some(n) { format!("› {name}") } else { name };
            ui_kit::row(ui, &label, |ui| {
                let mut at = JOBS.iter().position(|j| j.0 == now).unwrap_or(0);
                ui_kit::dropdown(ui, &format!("mouse3d button {n}"), &mut at, &JOBS.map(|j| j.2));
                if JOBS[at.min(JOBS.len() - 1)].0 != now {
                    set.set_job(&key, *ids, n, JOBS[at].0);
                }
            });
        }
    });
    ui.add_enabled_ui(set.jobs.contains_key(&key), |ui| {
        if ui_kit::button(ui, "Buttons as in the beginning", Button::Normal).clicked() {
            set.jobs.remove(&key);
        }
    });
}

/// Learns where the cap rests and how far each axis goes, in the page itself.
fn set_right(ui: &mut Ui, labels: f32, set: &mut spacemouse::Settings, cap: &mut Cap) {
    let Some(key) = cap.key().filter(|_| set.on) else {
        ui_kit::settings_short_note(ui, "Connect a SpaceMouse to set it right.");
        return;
    };
    let share = |ui: &mut Ui, share: &mut f32| {
        ui_kit::settings_form(ui, labels, |ui| {
            ui_kit::settings_row_help(ui, "Rest", "How far the cap moves before the view does. Raise it if the view creeps while you do not touch the cap", |ui| {
                ui_kit::slider(ui, share, 0.0..=MAX_DEAD_ZONE_SHARE, Slider { step: Some(0.01), format: |v| format!("{:.0} %", v * 100.0), ..Default::default() })
            });
        });
    };
    let Some((_, wizard)) = &mut cap.wizard else {
        if let Some(c) = set.calibrations.get_mut(&key) {
            ui_kit::settings_short_note(ui, "It was set right. That is kept for this SpaceMouse.");
            share(ui, &mut c.dead_zone_share);
        } else {
            ui_kit::settings_short_note(ui, "Only needed if the view creeps, or if an axis is weak or goes the wrong way.");
        }
        let (mut begin, mut forget) = (false, false);
        ui.horizontal(|ui| {
            begin = ui_kit::button(ui, "Set it right…", Button::Normal).backing_on_hover_text("Move the cap each way as you are told. The view stays still meanwhile").clicked();
            forget = set.calibrations.contains_key(&key) && ui_kit::button(ui, "Forget it", Button::Normal).clicked();
        });
        if begin {
            cap.calibrate();
        }
        if forget {
            set.calibrations.remove(&key);
        }
        return;
    };
    let (result, (step, steps)) = (wizard.result(), wizard.counter());
    let say = match (wizard.stage(), result) {
        (Stage::Choose | Stage::Rest, _) => "Take your hand off the cap and leave it still.".to_string(),
        (Stage::Touch, _) => "Rest your hand on the cap without pushing it.".into(),
        (Stage::Step(k), _) => STEPS.get(k).copied().unwrap_or_default().into(),
        (Stage::Done, Some(Ok(_))) => "Done. Keep it to use it from now on.".into(),
        (Stage::Done, Some(Err(Problem::NoResponse(axis)))) => format!("“{}” hardly moved. Begin again and push the cap farther.", MOTIONS.get(axis).copied().unwrap_or_default()),
        (Stage::Done, _) => "That did not work out. Begin again and push the cap farther.".into(),
    };
    ui_kit::text(ui, &say, Text::Report("mouse3d_step", false));
    ui_kit::progress(ui, "mouse3d_step", wizard.progress() as f32);
    ui_kit::text(ui, &if step == 0 { String::new() } else { format!("{step} of {steps}") }, Text::Note("mouse3d_count"));
    let [mut keep, mut back, mut skip, mut again, mut cancel] = [false; 5];
    ui.horizontal(|ui| {
        match result {
            Some(Ok(_)) => keep = ui_kit::button(ui, "Keep it", Button::Primary).clicked(),
            Some(Err(_)) => again = ui_kit::button(ui, "Begin again", Button::Normal).clicked(),
            None => {
                back = ui.add_enabled_ui(step > 0, |ui| ui_kit::button(ui, "Back", Button::Normal)).inner.clicked();
                skip = wizard.can_skip() && ui_kit::button(ui, "Leave this one out", Button::Normal).backing_on_hover_text("The SpaceMouse does not move this way").clicked();
            }
        }
        cancel = ui_kit::button(ui, "Stop", Button::Normal).clicked();
    });
    if back {
        wizard.back();
    }
    if skip {
        wizard.skip();
    }
    if again {
        wizard.choose(wizard.kind());
    }
    if let (true, Some(Ok(c))) = (keep, result) {
        set.calibrations.insert(key, c);
    }
    if keep || cancel {
        cap.wizard = None;
    }
}
