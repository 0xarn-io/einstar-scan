//! The themes to choose from in Preferences. The files in `themes/` are SolidCraft's built-in ones
//! (MIT OR Apache-2.0, see `vendor/solidcraft/README.md`), unchanged, and its kit reads them. What
//! is drawn by this program in colours of its own goes through [`readable`], so that it shows on
//! the ground of each of them.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::OnceLock;

use egui::{Color32, Ui};
use serde_json::Value;
use solidcraft_theme::{composite, contrast_ratio, ColorVision, Custom, Tokens};
use solidcraft_ui_kit::theme_accent::{AccentSwatch, ACCENT};
use solidcraft_ui_kit::theme_files::{self, OptionDef, OptionKind, OptionValue, ThemeFile};
use solidcraft_ui_kit::theme_options::{self, Provider};
use solidcraft_ui_kit::{self as ui_kit, icons, AccentCustomView, AccentView, ThemeOptionRow, ThemeOptionsText};
use solidcraft_ui_text::tr_by_id;

/// What was chosen of a theme's own options, such as its accent.
pub type Chosen = BTreeMap<String, OptionValue>;

macro_rules! files {
    ($($id:literal)*) => { &[$(($id, include_str!(concat!("../themes/", $id, ".json")))),*] };
}

/// In the order of their names, as the kit wants them.
const FILES: &[(&str, &str)] = files!(
    "1-bit" "1-bit-dark" "akari" "amber-phosphor" "blueprint" "catppuccin-mocha" "cga" "clay" "clay-dark" "cupertino" "graphite" "green-phosphor" "gruvbox-dark"
    "gruvbox-light" "high-contrast" "nord" "nosferatu" "okibi" "one-dark" "onyx" "platinum-9" "solarized-dark" "solarized-light" "solidcraft-95" "tokyo-night"
);

/// SolidCraft's icons have a colour for each kind of work; of those ours have these.
const RAMPS: [(&str, &str); 3] = [("sketch", "go"), ("construction", "warm"), ("constraint", "danger")];

/// Leaves only the icon colours that our icons have, under our names for them.
fn own_icons(v: &mut Value) {
    match v {
        Value::Object(all) => {
            for (key, v) in all.iter_mut() {
                match v {
                    Value::Object(colours) if key == "icon_palette" => {
                        *colours = std::mem::take(colours)
                            .into_iter()
                            .filter_map(|(name, colour)| {
                                let own = RAMPS.iter().find(|r| r.0 == name).map(|r| r.1.to_string());
                                let same = name == "solid" || icons::installed().data().role_names.contains(&name.as_str());
                                own.or(same.then_some(name)).map(|name| (name, colour))
                            })
                            .collect();
                    }
                    v => own_icons(v),
                }
            }
        }
        Value::Array(all) => all.iter_mut().for_each(own_icons),
        _ => {}
    }
}

/// Hands the themes to the kit; the icons have to be there already. Later calls change nothing.
pub fn install() {
    static READ: OnceLock<Vec<(&str, &str)>> = OnceLock::new();
    theme_files::install_builtin(READ.get_or_init(|| {
        FILES
            .iter()
            .map(|(id, text)| match serde_json::from_str(text) {
                Ok(mut theme) => {
                    own_icons(&mut theme);
                    (*id, &*theme.to_string().leak())
                }
                // The kit says what is wrong with it.
                Err(_) => (*id, *text),
            })
            .collect()
    }));
}

/// The theme of this name; also Dark and Light, which are no files.
fn named(id: &str) -> Option<&'static ThemeFile> {
    theme_files::find(id, &[]).or_else(|| theme_files::mode_file(id))
}

/// A theme's colours with what was chosen of it. Preferences asks for those of all themes at each
/// picture, so they are kept.
pub fn tokens(file: &ThemeFile, chosen: &Chosen) -> Tokens {
    type Kept = BTreeMap<String, (ColorVision, Chosen, Tokens)>;
    thread_local!(static KEPT: RefCell<Kept> = RefCell::default());
    let sight = solidcraft_theme::vision();
    KEPT.with_borrow_mut(|kept| match kept.get(&file.id) {
        Some((s, c, t)) if *s == sight && c == chosen => *t,
        _ => {
            let t = theme_files::resolve_with(file, chosen);
            kept.insert(file.id.clone(), (sight, chosen.clone(), t));
            t
        }
    })
}

/// Puts a theme on. Returns whether it is a dark one.
pub fn wear(id: &str, chosen: Option<&Chosen>) -> bool {
    let none = Chosen::new();
    let chosen = chosen.unwrap_or(&none);
    let file = named(id);
    let dark = file.is_none_or(|f| f.base.is_dark());
    solidcraft_theme::set_custom(file.map(|f| Custom { dark, tokens: tokens(f, chosen) }));
    icons::set_theme_palette(file.and_then(|f| theme_files::resolve_icon_palette(f, chosen)).map(|p| (dark, p)));
    solidcraft_theme::set_dark(dark);
    dark
}

/// The colour itself where it shows on this ground, otherwise as much lighter or darker as it
/// takes. 4.5 is enough for small letters, 3 for large ones, lines and dots.
pub fn readable(color: Color32, ground: Color32, enough: f64) -> Color32 {
    // Cards let a little of the 3D view through.
    let ground = composite(ground, Tokens::view().viewport_top);
    let end = if contrast_ratio(Color32::WHITE, ground) >= contrast_ratio(Color32::BLACK, ground) { Color32::WHITE } else { Color32::BLACK };
    (0..10).map(|k| color.lerp_to_gamma(end, k as f32 / 10.0)).find(|c| contrast_ratio(*c, ground) >= enough).unwrap_or(end)
}

/// The same for what is drawn into the 3D view.
pub fn in_view(color: Color32) -> Color32 {
    readable(color, Tokens::view().viewport_top, 3.0)
}

/// Of the options all programs know, this one has only the panels' opacity: nothing is blurred,
/// and there are no tabs with colours of their own.
const PROVIDERS: &[Provider] = {
    const ALL: &[Provider] = theme_options::PROVIDERS;
    &[Provider { id: ALL[1].id, availability: ALL[1].availability, apply: ALL[1].apply }]
};

fn said(text: &BTreeMap<String, String>, otherwise: &str) -> String {
    text.get("en").map_or(otherwise, String::as_str).to_string()
}

/// The accent's colours to choose from, as they look on this theme. From SolidCraft
/// (`crates/ui-egui/src/prefs.rs`).
fn accent(file: &ThemeFile, option: &OptionDef, t: &Tokens) -> Option<AccentView> {
    let OptionKind::Accent(spec) = &option.kind else { return None };
    let dark = file.base.is_dark();
    let floor = spec.floors().1;
    let limits = spec.custom_limits(dark);
    let band = limits.map_or(if dark { (0.66, 0.84) } else { (0.42, 0.60) }, |l| l.lightness);
    let swatches = spec.swatch_list().into_iter().map(|swatch| match swatch {
        AccentSwatch::Plain(c) if c == "own" => t.accent.to_opaque(),
        AccentSwatch::Plain(c) | AccentSwatch::Full { colour: c, .. } => theme_files::parse_color(&c).unwrap_or(t.accent).to_opaque(),
        AccentSwatch::Hue { hue, vividness } => solidcraft_theme::solve_accent(hue, vividness, band, t.panel, floor),
    });
    let custom = limits.map(|l| AccentCustomView {
        hue: l.hue,
        vividness: l.vividness,
        band,
        surface: t.panel,
        floor,
        default: (l.default.hue, l.default.vividness),
        tip: tr_by_id("prefs.accent_custom").into(),
        vibrancy: tr_by_id("prefs.accent_vibrancy").into(),
    });
    Some(AccentView { swatches: swatches.collect(), custom })
}

/// The options of the theme that is on. Returns what was chosen, if that changed.
pub fn options(ui: &mut Ui, id: &str, chosen: Option<&Chosen>) -> Option<Chosen> {
    let file = named(id)?;
    let plain = theme_files::resolve_plain(file);
    let rows: Vec<ThemeOptionRow> = theme_options::offered(file, PROVIDERS)
        .into_iter()
        .map(|option| {
            let known = match option.id.as_str() {
                "opacity" => Some(("prefs.theme_option_opacity", "prefs.theme_option_opacity_help")),
                ACCENT if option.label.is_empty() => Some(("prefs.theme_option_accent", "prefs.theme_option_accent_help")),
                _ => None,
            };
            ThemeOptionRow {
                accent: accent(file, option, &plain),
                definition: option,
                blur: false,
                label: known.map_or_else(|| said(&option.label, &option.id), |k| tr_by_id(k.0).into()),
                help: known.map_or_else(|| said(&option.help, ""), |k| tr_by_id(k.1).into()),
                choices: match &option.kind {
                    OptionKind::Choice { values, .. } => values.iter().map(|v| said(&v.label, &v.id)).collect(),
                    _ => Vec::new(),
                },
                reason: None,
            }
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    let none = Chosen::new();
    let before = theme_files::effective_values(file, chosen.unwrap_or(&none)).0;
    let mut now = before.clone();
    let text = ThemeOptionsText {
        count: |n| if n == 1 { "1 option".into() } else { format!("{n} options") },
        more: |n| format!("More · {n}"),
        reset: tr_by_id("prefs.theme_options_reset"),
        blur_off: "",
        blur_cost: "",
    };
    let reset = ui_kit::settings_card(ui, |ui| ui_kit::theme_options_list(ui, id, &file.name, &rows, &mut now, &text)).inner;
    if reset {
        return Some(Chosen::new());
    }
    (now != before).then(|| {
        let mut all = chosen.cloned().unwrap_or_default();
        all.extend(now.into_iter().filter(|(key, v)| before.get(key) != Some(v)));
        all
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use egui::{Pos2, Rect, Shape};

    /// All there are to choose from.
    pub fn all() -> impl Iterator<Item = &'static str> {
        ["dark", "light"].into_iter().chain(FILES.iter().map(|f| f.0))
    }

    /// What was drawn so far: where, and in which colour.
    type Fills = Vec<(Rect, Color32)>;

    fn look(shape: &Shape, clip: Rect, fills: &mut Fills, lost: &mut Vec<String>, enough: f64) {
        match shape {
            Shape::Vec(all) => all.iter().for_each(|s| look(s, clip, fills, lost, enough)),
            // Shadows are soft.
            Shape::Rect(r) if r.blur_width == 0.0 && r.brush.is_none() => fills.push((r.rect.intersect(clip), r.fill)),
            Shape::Circle(c) => fills.push((Rect::from_center_size(c.center, egui::Vec2::splat(c.radius * 1.4)).intersect(clip), c.fill)),
            Shape::Text(text) => {
                for row in &text.galley.rows {
                    let at: Rect = row.rect().translate(text.pos.to_vec2());
                    let words = row.text();
                    if words.trim().is_empty() || !clip.contains(at.center()) {
                        continue;
                    }
                    let ground = fills.iter().filter(|f| f.0.contains(at.center())).fold(Tokens::view().viewport_top, |below, f| composite(f.1, below));
                    let first = row.visuals.mesh.vertices.first().map_or(Color32::PLACEHOLDER, |v| v.color);
                    let color = text.override_text_color.unwrap_or(if first == Color32::PLACEHOLDER { text.fallback_color } else { first });
                    let seen = composite(color.gamma_multiply(text.opacity_factor), ground);
                    let clear = contrast_ratio(seen, ground);
                    if clear < enough {
                        lost.push(format!("\"{words}\" {clear:.1} ({seen:?} on {ground:?})"));
                    }
                }
            }
            _ => {}
        }
    }

    /// The words that can hardly be told from what is behind them.
    pub fn vanished(drawn: &egui::FullOutput, enough: f64) -> Vec<String> {
        let (mut fills, mut lost) = (Vec::new(), Vec::new());
        drawn.shapes.iter().for_each(|s| look(&s.shape, s.clip_rect, &mut fills, &mut lost, enough));
        lost
    }

    /// All words that can be seen.
    pub fn words(drawn: &egui::FullOutput) -> Vec<String> {
        // More than there can be, so that each is told of.
        vanished(drawn, 22.0).iter().filter_map(|what| Some(what.strip_prefix('"')?.rsplit_once("\" ")?.0.to_string())).collect()
    }

    #[test]
    fn every_theme_is_there() {
        crate::look::install();
        let mut files: Vec<String> =
            std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/themes")).unwrap().map(|f| f.unwrap().path().file_stem().unwrap().to_str().unwrap().into()).collect();
        files.sort();
        assert_eq!(files, FILES.iter().map(|f| f.0.to_string()).collect::<Vec<_>>());
        assert_eq!(theme_files::builtin().len(), FILES.len(), "one that cannot be read leaves none");
        // Their icon colours arrive at ours.
        for (id, _) in FILES {
            let icons = theme_files::resolve_icon_palette(named(id).unwrap(), &Chosen::new()).unwrap_or_else(|| panic!("{id}"));
            assert!(icons.accents[..4].iter().all(Option::is_some), "{id}: {:?}", icons.accents);
        }
    }

    #[test]
    fn what_finds_lost_words_finds_them() {
        crate::look::install();
        let ctx = egui::Context::default();
        crate::look::fonts(&ctx);
        let drawn = ctx.run_ui(egui::RawInput::default(), |ui| {
            let p = ui.painter();
            p.rect_filled(Rect::from_min_size(Pos2::ZERO, egui::vec2(300.0, 300.0)), 0.0, Color32::WHITE);
            for (y, words, color) in [(20.0, "seen", Color32::BLACK), (60.0, "lost", Color32::from_gray(230))] {
                p.text(egui::pos2(20.0, y), egui::Align2::LEFT_TOP, words, egui::FontId::proportional(14.0), color);
            }
        });
        let lost = vanished(&drawn, 3.0);
        assert!(lost.len() == 1 && lost[0].contains("lost"), "{lost:?}");
    }

    /// The cards our own code draws: the calibration, its guide, the mesh and the stickers.
    #[test]
    fn our_own_cards_keep_their_words() {
        use serde_json::json;
        crate::look::install();
        let ctx = egui::Context::default();
        crate::look::fonts(&ctx);
        let kinds: Vec<crate::Marker> =
            ["dot-3", "36h11"].map(|id| crate::Marker { id: id.into(), name: format!("{id} mm"), about: "On the table".into(), usual: true }).into();
        let found = json!({ "verdict": "shifted", "title": "A little off", "text": "x", "correction": true, "taken": false, "rows_px": 1.12, "rows_after_px": 0.11, "color_mm": 0.4 });
        let made = json!([{ "at": "2026-12-31 20-45-14", "about": { "board": true, "rows_after_px": 0.1 }, "fits": true }]);
        let desks = [
            json!({ "scanner": true }),
            json!({ "scanner": true, "step": "work", "share": 0.5 }),
            json!({ "scanner": true, "step": "done", "found": found, "used": 0, "made": made }),
        ]
        .map(|v| crate::calibrate::Desk::read(&v));
        let mut lost = Vec::new();
        for id in all() {
            wear(id, None);
            for time in 0..3 {
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1400.0, 1400.0))), time: Some(f64::from(time)), ..Default::default() };
                let drawn = ctx.run_ui(input, |ui| {
                    let t = Tokens::get();
                    ui.painter().rect_filled(ui.max_rect(), 0.0, t.panel.to_opaque());
                    ui.horizontal_top(|ui| {
                        for (at, desk) in desks.iter().enumerate() {
                            ui.push_id(at, |ui| ui.vertical(|ui| {
                                ui.set_width(300.0);
                                crate::calibrate::panel(ui, desk, false);
                            }));
                        }
                        ui.vertical(|ui| {
                            ui.set_width(300.0);
                            crate::make::panel(ui, &mut Default::default(), None, 1.0, true, None);
                            crate::stickers::chosen(ui, &kinds, &[]);
                            crate::stickers::tiles(ui, &kinds, &["dot-3".into()]);
                        });
                    });
                });
                if time == 2 {
                    lost.extend(vanished(&drawn, 2.5).into_iter().map(|what| format!("{id}: {what}")));
                }
            }
        }
        assert!(lost.is_empty(), "{} words vanish:\n{}", lost.len(), lost.join("\n"));
    }

    /// The colours that stay the same in all themes, because they mean something.
    #[test]
    fn our_own_colours_show_everywhere() {
        crate::look::install();
        let ours = [[110, 172, 235], [255, 107, 94], [240, 180, 90], [120, 214, 150], [196, 168, 255], [255, 180, 84], [127, 220, 154], [120, 130, 146]].map(|[r, g, b]| Color32::from_rgb(r, g, b));
        for id in all() {
            wear(id, None);
            for view in [None, Some(true), Some(false)] {
                solidcraft_theme::set_viewport_dark(view);
                let (t, v) = (Tokens::get(), Tokens::view());
                for color in ours {
                    assert!(contrast_ratio(in_view(color), v.viewport_top) >= 3.0, "{id} {view:?} {color:?}");
                }
                for (ground, colors) in [(t.app_bar, [t.text_dim, t.app_bar_text]), (t.overlay, [t.error, t.warning]), (t.field, [t.text_dim, t.text])] {
                    let under = composite(ground, v.viewport_top);
                    assert!(colors.iter().all(|c| contrast_ratio(readable(*c, ground, 4.5), under) >= 4.5), "{id} {view:?}");
                }
            }
        }
        solidcraft_theme::set_viewport_dark(None);
        // In the theme most use nothing looks otherwise than before.
        wear("dark", None);
        assert!(ours[..7].iter().all(|c| in_view(*c) == *c));
    }
}
