//! What the person set for good, and the Preferences window to do it in. The window and its
//! Appearance page are SolidCraft's, from its kit; the other pages are ours and made of the same
//! parts. The program keeps what was set, and the window has it do so again at the next start.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use egui::Ui;
use serde_json::{json, Map, Value};
use solidcraft_theme::ViewBackground;
use solidcraft_ui_kit::prefs_appearance::{self, AppearanceSettings};
use solidcraft_ui_kit::prefs_appearance_page::{self, AppearanceHost};
use solidcraft_ui_kit::prefs_appearance_themes::{self, ThemeAction};
use solidcraft_ui_kit::prefs_window::{self, HostPage, Labels, Options, Page};
use solidcraft_ui_kit::{self as ui_kit, theme_files, BackingTooltipExt as _, Button, Icon, Slider};

use crate::chat::{Chat, Wishes};
use crate::status::Status;
use crate::{make, navigator, outside, pages, spacemouse, stickers, themes, Marker, ENDING};

/// Where the labels of a page begin their fields.
const LABELS: f32 = 150.0;
const DETAILS: [f64; 3] = [0.5, 1.0, 2.0];
/// What Ctrl+S can save, and its name.
pub const KINDS: [(&str, &str); 6] = [("ply", "PLY, with colours"), ("stl", "STL, for 3D printing"), ("3mf", "3MF, for 3D printing"), ("obj", "OBJ, with colours"), ("glb", "GLB, with photos"), ("asc", "ASC, points as text")];

/// Everything that can be set.
#[derive(Clone, Debug, PartialEq)]
pub struct Values {
    look: AppearanceSettings,
    /// What was chosen of each theme's options, such as its accent.
    options: BTreeMap<String, themes::Chosen>,
    /// Themes from files.
    imported: Vec<theme_files::ThemeFile>,
    /// The 3D view: as the theme, dark, light, or in the colour below.
    view: usize,
    behind: [u8; 3],
    grid: bool,
    parallel: bool,
    /// While scanning, what was not scanned well enough is marked.
    lacking: bool,
    wheel_back: bool,
    reopen: bool,
    /// Windows opens project files with this program.
    open_files: bool,
    save_as: String,
    /// These four are of new scans; an open one has its own.
    detail: f64,
    points: bool,
    range: [f64; 2],
    sounds: Option<bool>,
    color: bool,
    brightness: i64,
    /// Which stickers and tags are looked for. The program keeps these itself.
    markers: Vec<String>,
    mesh: make::Settings,
    navigator: navigator::Settings,
    /// The assistant's card.
    pub chat: Wishes,
    mouse3d: spacemouse::Settings,
}

impl Default for Values {
    fn default() -> Self {
        Values {
            look: AppearanceSettings::default(),
            options: BTreeMap::new(),
            imported: Vec::new(),
            view: 0,
            behind: [96, 108, 124],
            grid: true,
            parallel: false,
            lacking: true,
            wheel_back: false,
            reopen: false,
            open_files: true,
            save_as: "ply".into(),
            detail: 0.5,
            range: [0.0, 1000.0],
            points: true,
            sounds: None,
            color: true,
            brightness: 0,
            markers: Vec::new(),
            mesh: Map::new(),
            navigator: navigator::Settings::default(),
            chat: Wishes::default(),
            mouse3d: spacemouse::Settings::default(),
        }
    }
}

impl Values {
    /// What the program does now, whoever asked for it.
    fn take(&mut self, s: &Status) {
        (self.sounds, self.color, self.brightness) = (s.sounds, s.color, s.brightness);
        (self.detail, self.range, self.points) = (s.scan.usual.detail, s.scan.usual.range, s.scan.usual.points);
        self.markers.clone_from(&s.scan.usual.markers);
    }

    /// What the program did by itself, or for someone else, when the window was opened is no
    /// wish of the person: unless it was changed there, it is as `before` again.
    fn settle(mut self, [before, taken]: &[Values; 2]) -> Values {
        macro_rules! settle {
            ($($what:ident)*) => { $(if self.$what == taken.$what { self.$what.clone_from(&before.$what); })* };
        }
        settle!(sounds color brightness detail range points markers);
        self
    }

    /// What is otherwise than in a program nothing was set in, so that better ways of a later
    /// one still arrive.
    fn write(&self, born: &Values) -> Map<String, Value> {
        let look = serde_json::to_value(&self.look).unwrap_or_default();
        let all = |v: &Values, look: Value| {
            json!({ "look": look, "theme_options": v.options, "themes": v.imported, "view": v.view, "behind": v.behind, "grid": v.grid, "parallel": v.parallel, "missing": v.lacking, "wheel_back": v.wheel_back, "reopen": v.reopen, "open_files": v.open_files, "save_as": v.save_as, "detail_mm": v.detail, "range_mm": v.range,
                "points": v.points, "sounds": v.sounds, "color": v.color, "brightness": v.brightness, "mesh": v.mesh, "navigator": v.navigator.write(), "assistant": v.chat.write(), "mouse3d": v.mouse3d.write() })
        };
        let usual = all(born, serde_json::to_value(&born.look).unwrap_or_default());
        let Value::Object(mut now) = all(self, look) else { return Map::new() };
        now.retain(|key, v| usual[key] != *v);
        now
    }

    /// Takes over what was written. What is not there, or makes no sense, stays as it is.
    fn read(&mut self, v: &Value) {
        if let Ok(look) = serde_json::from_value(v["look"].clone()) {
            self.look = look;
        }
        // One that makes no sense does not take the others with it.
        for (theme, chosen) in v["theme_options"].as_object().into_iter().flatten() {
            let chosen = chosen.as_object().into_iter().flatten().filter_map(|(name, v)| Some((name.clone(), serde_json::from_value(v.clone()).ok()?)));
            self.options.insert(theme.clone(), chosen.collect());
        }
        self.options.retain(|_, chosen| !chosen.is_empty());
        if let Some(themes) = v["themes"].as_array() {
            self.imported = themes.iter().filter_map(|theme| serde_json::from_value(theme.clone()).ok()).collect();
        }
        let flag = |key: &str, now: &mut bool| *now = v[key].as_bool().unwrap_or(*now);
        flag("grid", &mut self.grid);
        flag("parallel", &mut self.parallel);
        flag("missing", &mut self.lacking);
        flag("wheel_back", &mut self.wheel_back);
        flag("reopen", &mut self.reopen);
        flag("open_files", &mut self.open_files);
        flag("points", &mut self.points);
        flag("color", &mut self.color);
        if let Some(sounds) = &mut self.sounds {
            flag("sounds", sounds);
        }
        self.chat.read(&v["assistant"]);
        self.view = v["view"].as_u64().filter(|n| *n < 4).map_or(self.view, |n| n as usize);
        self.behind = serde_json::from_value(v["behind"].clone()).unwrap_or(self.behind);
        if let Some(kind) = v["save_as"].as_str().filter(|k| KINDS.iter().any(|kind| kind.0 == *k)) {
            self.save_as = kind.into();
        }
        self.detail = v["detail_mm"].as_f64().unwrap_or(self.detail);
        if let (Some(near), Some(far)) = (v["range_mm"][0].as_f64(), v["range_mm"][1].as_f64()) {
            self.range = [near, far];
        }
        self.brightness = v["brightness"].as_i64().unwrap_or(self.brightness);
        if let Some(mesh) = v["mesh"].as_object() {
            self.mesh.clone_from(mesh);
        }
        self.navigator.read(&v["navigator"]);
        self.mouse3d.read(&v["mouse3d"]);
    }

    /// What new scans are to begin with, if that is otherwise than in `was`.
    fn usual(&self, was: &Values) -> Option<Value> {
        let all = |v: &Values| json!({ "detail_mm": v.detail, "range_mm": v.range, "points": v.points, "markers": v.markers });
        Some(all(self)).filter(|now| *now != all(was))
    }

    /// What to ask of the program to get here from `was`.
    fn asks(&self, was: &Values) -> Vec<(&'static str, String)> {
        let on = |on: bool| if on { "on" } else { "off" }.to_string();
        let mut asks = Vec::new();
        if let Some(sounds) = self.sounds.filter(|_| self.sounds != was.sounds) {
            asks.push(("/sounds", on(sounds)));
        }
        if self.color != was.color {
            asks.push(("/color", on(self.color)));
        }
        if self.brightness != was.brightness {
            asks.push(("/brightness", self.brightness.to_string()));
        }
        asks
    }
}

/// What to ask of the program.
#[derive(Debug, Default, PartialEq)]
pub struct Asks {
    /// Addresses and what to send there.
    pub sent: Vec<(&'static str, String)>,
    pub usual: Option<Value>,
}

/// Something to do that is not a setting.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// To tell this, or why something did not work.
    Tell(Result<Option<String>, String>),
    Folder,
    Calibrate,
    /// The scan that is open becomes the body in the corner.
    UseScan,
}

/// What came of a file dialog.
enum Arrived {
    /// The text of a theme file.
    Theme(String),
    Said(Result<Option<String>, String>),
}

impl Arrived {
    fn of(path: &Path) -> Self {
        use std::io::Read;
        let mut text = String::new();
        let read = std::fs::File::open(path).and_then(|f| f.take(theme_files::MAX_BYTES as u64 + 1).read_to_string(&mut text));
        read.map_or_else(|e| Arrived::Said(Err(format!("Could not read {}: {e}", path.display()))), |_| Arrived::Theme(text))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Opening {
    #[default]
    No,
    Asked,
    Working,
}

/// What the pages tell besides the settings.
#[derive(Default)]
pub struct Facts {
    pub markers: Vec<Marker>,
    pub folder: String,
    pub calibration: String,
    /// The detail of the scan that is open.
    pub spacing: f64,
    /// Why Windows does not open project files with this program, if something is in the way.
    pub no_files: Option<&'static str>,
}

#[derive(Default)]
pub struct Prefs {
    window: prefs_window::State<Values>,
    pub now: Values,
    /// As the program was before anything was set.
    born: Values,
    /// What the program was last asked for.
    asked: Values,
    /// What it was last given to keep.
    kept: Value,
    /// The name of the scan that was open last.
    last: Option<String>,
    /// How the panels are arranged, if not as in the beginning.
    pub panels: Option<Value>,
    /// The version whose news were read last.
    pub news: Option<String>,
    /// How one prints, if it was ever set.
    pub print: Option<Value>,
    /// What was open beside it.
    pub tabs: Value,
    /// The scan to open again, until that was asked for.
    pub again: Option<String>,
    started: bool,
    /// That scan is being opened by itself. If the program ends over it, it is not tried again.
    opening: Opening,
    /// While the window is open: as it was set before, and what the program did then.
    before: Option<[Values; 2]>,
    /// The mesh that new ones begin with was set.
    pub mesh_set: bool,
    pub facts: Facts,
    /// The 3D mouse that is there.
    pub cap: spacemouse::Cap,
    ask: Option<Ask>,
    /// What the file dialogs for themes gave.
    arrived: Arc<Mutex<Vec<Arrived>>>,
    /// An imported theme is for the night, where there is one for it.
    night: bool,
    /// The theme on the clipboard was asked for.
    pasting: bool,
    /// The assistant, while the window is drawn, and what was pressed on its page.
    pub chat: Chat,
    pub told: Vec<(String, Value)>,
    /// A phone or a tracker on the scanner. None of it is kept here.
    pub outside: outside::Page,
    /// The theme that is on.
    worn: Option<(String, AppearanceSettings, BTreeMap<String, themes::Chosen>, Vec<theme_files::ThemeFile>, usize, Option<[u8; 3]>)>,
    /// What the system's own frame of the window was last told to look like.
    framed: Option<egui::SystemTheme>,
}

impl prefs_window::Host for Prefs {
    type Snapshot = Values;

    fn window(&mut self) -> &mut prefs_window::State<Values> {
        &mut self.window
    }

    fn window_ref(&self) -> &prefs_window::State<Values> {
        &self.window
    }

    fn take_snapshot(&self) -> Values {
        self.now.clone()
    }

    fn matches(&self, snapshot: &Values) -> bool {
        self.now == *snapshot
    }

    fn restore(&mut self, snapshot: &Values) -> Result<(), String> {
        self.now = snapshot.clone();
        Ok(())
    }

    fn confirm(&mut self) -> Result<(), String> {
        if self.now.range[0] < self.now.range[1] { Ok(()) } else { Err("Scanning: the nearest distance must be smaller than the farthest".into()) }
    }
}

impl AppearanceHost for Prefs {
    fn appearance(&self) -> AppearanceSettings {
        self.now.look.clone()
    }

    fn set_appearance(&mut self, settings: AppearanceSettings) {
        self.now.look = settings;
    }

    // The letters are part of the program.
    fn offers(&self, key: &str) -> bool {
        key != "ui_font"
    }

    fn theme_tokens(&self, file: &theme_files::ThemeFile) -> solidcraft_theme::Tokens {
        themes::tokens(file, self.now.options.get(&file.id).unwrap_or(&themes::Chosen::new()))
    }

    fn custom_themes(&self) -> &[theme_files::ThemeFile] {
        &self.now.imported
    }

    fn theme_files_offered(&self) -> bool {
        true
    }

    fn theme_browser_drawn(&mut self, _import: Option<egui::Rect>, night: Option<bool>) {
        self.night = night.unwrap_or(self.night);
    }

    fn theme_action(&mut self, ui: &mut Ui, action: ThemeAction, theme: Option<String>) {
        let id = theme.unwrap_or_else(|| self.theme(ui.ctx()));
        match action {
            ThemeAction::Import => self.pick(ui.ctx(), || {
                let path = rfd::FileDialog::new().set_title("Import a theme file").add_filter("Theme file", &["json"]).pick_file()?;
                Some(Arrived::of(&path))
            }),
            ThemeAction::Export => {
                let (name, text) = themes::write(&id, &self.now.imported);
                self.pick(ui.ctx(), move || {
                    let path = rfd::FileDialog::new().set_file_name(format!("{name}.json")).add_filter("Theme file", &["json"]).save_file()?;
                    let done = std::fs::write(&path, text).map_err(|e| format!("Could not save {}: {e}", path.display()));
                    Some(Arrived::Said(done.map(|()| Some(format!("Saved {}", path.display())))))
                });
            }
            ThemeAction::Paste => {
                self.pasting = true;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            ThemeAction::Remove => {
                self.now.imported.retain(|t| t.id != id);
                self.now.options.remove(&id);
                // Where it was on, what one begins with comes back.
                let (look, usual) = (&mut self.now.look, AppearanceSettings::default());
                for (now, usual) in [(&mut look.theme, usual.theme), (&mut look.theme_day, usual.theme_day), (&mut look.theme_night, usual.theme_night)] {
                    if *now == id {
                        *now = usual;
                    }
                }
            }
        }
    }

    fn has_theme_options(&self) -> bool {
        true
    }

    fn theme_rows(&mut self, ui: &mut Ui) {
        let id = self.theme(ui.ctx());
        if let Some(chosen) = themes::options(ui, &id, &self.now.imported, self.now.options.get(&id)) {
            if chosen.is_empty() { self.now.options.remove(&id) } else { self.now.options.insert(id, chosen) };
        }
    }

    fn has_view_rows(&self) -> bool {
        true
    }

    fn view_rows(&mut self, ui: &mut Ui) {
        ui_kit::settings_row_help(ui, "Background", "What is behind the model, whatever the rest of the window is", |ui| {
            ui_kit::settings_segments(ui, "Background", &mut self.now.view, &["As the theme", "Dark", "Light", "Own colour"]);
            if self.now.view == 3 {
                ui_kit::color_field(ui, &mut self.now.behind);
            }
        });
        ui_kit::checkbox(ui, "Show the table's grid", &mut self.now.grid);
        ui_kit::checkbox(ui, "Without perspective, as in a drawing", &mut self.now.parallel);
    }
}

const fn page(icon: &'static str, label: &'static str, group: Option<&'static str>, handle: &'static str, draw: fn(&mut Ui, &mut Prefs), defaults: fn(&mut Prefs)) -> Page<Prefs> {
    Page::Host(HostPage { icon: Icon::Kit(icon), label, group, handle, scroll: true, draw, defaults })
}

const APPEARANCE: &str = "prefs:page:Appearance";

const PAGES: &[Page<Prefs>] = &[
    page("home", "einstar.general", None, "prefs:page:General", general, |p| p.now.reopen = p.born.reopen),
    page("eye", "prefs.structure.appearance", Some("einstar.look"), APPEARANCE, prefs_appearance_page::appearance_page::<Prefs>, |p| {
        prefs_appearance_page::appearance_defaults(p);
        (p.now.view, p.now.behind, p.now.grid, p.now.parallel) = (p.born.view, p.born.behind, p.born.grid, p.born.parallel);
        p.now.options.clear();
    }),
    page("scan", "einstar.scanning", Some("einstar.scan"), "prefs:page:Scanning", scanning, |p| {
        let b = p.born.clone();
        (p.now.detail, p.now.range, p.now.points, p.now.sounds, p.now.lacking) = (b.detail, b.range, b.points, b.sounds, b.lacking);
    }),
    page("target", "einstar.markers", None, "prefs:page:Markers", markers, |p| p.now.markers = p.facts.markers.iter().filter(|k| k.usual).map(|k| k.id.clone()).collect()),
    page("mesh", "einstar.mesh", None, "prefs:page:Mesh", mesh, |p| p.now.mesh = p.born.mesh.clone()),
    page("lamp", "einstar.light", Some("einstar.scanner"), "prefs:page:Light", light, |p| (p.now.color, p.now.brightness) = (p.born.color, p.born.brightness)),
    page("phone", "einstar.outside", None, TRACKER, |ui, p| p.outside.draw(ui, LABELS), |p| p.outside.usual()),
    page("keys", "einstar.keys", Some("prefs.input"), "prefs:page:Keys", keys, |p| p.now.wheel_back = p.born.wheel_back),
    page("axes", "einstar.navigation", None, "prefs:page:Navigation", navigation, |p| {
        // The scan that was kept for it stays, to choose it again.
        p.now.navigator = navigator::Settings { body: p.now.navigator.body.clone(), ..p.born.navigator.clone() };
    }),
    // What was set for a device stays.
    page("puck", "einstar.mouse3d", None, "prefs:page:SpaceMouse", mouse3d, |p| p.now.mouse3d = p.now.mouse3d.restored()),
    page("folder", "einstar.files", Some("einstar.keep"), "prefs:page:Files", files, |p| (p.now.save_as, p.now.open_files) = (p.born.save_as.clone(), p.born.open_files)),
    // Last, as it is left out while the program has no assistant.
    page("assistant", "einstar.assistant", Some("einstar.extend"), ASSISTANT, assistant, |p| {
        p.now.chat = p.born.chat;
        p.told.extend(p.chat.usual_permissions());
    }),
];
const TRACKER: &str = "prefs:page:Tracker";
const ASSISTANT: &str = "prefs:page:Assistant";

fn assistant(ui: &mut Ui, p: &mut Prefs) {
    let Prefs { chat, told, now, .. } = p;
    ui_kit::settings_page(ui, |ui| {
        chat.settings(ui, &mut now.chat, &mut |what, with| {
            told.push((what.into(), with));
            true
        });
    });
}

fn general(ui: &mut Ui, p: &mut Prefs) {
    ui_kit::settings_page(ui, |ui| {
        ui_kit::settings_heading(ui, "General", "How the program starts.");
        ui_kit::settings_section(ui, "start", "When the program starts", |ui| {
            ui_kit::checkbox(ui, "Open the last scan again", &mut p.now.reopen);
            ui_kit::settings_short_note(ui, "What you set here or in the window is kept for the next time.");
        });
    });
}

fn scanning(ui: &mut Ui, p: &mut Prefs) {
    ui_kit::settings_page(ui, |ui| {
        ui_kit::settings_heading(ui, "Scanning", "What a new scan begins with. A scan that is open keeps its own.");
        ui_kit::settings_section(ui, "scanning", "Scan", |ui| {
            ui_kit::settings_form(ui, LABELS, |ui| {
                ui_kit::settings_row_help(ui, "Detail, mm", "Finer detail fills up sooner, so the object must be smaller", |ui| {
                    let mut at = DETAILS.iter().position(|d| *d == p.now.detail).unwrap_or(usize::MAX);
                    if ui_kit::settings_segments(ui, "Detail, mm", &mut at, &["0.5", "1", "2"]) && at < DETAILS.len() {
                        p.now.detail = DETAILS[at];
                    }
                });
                for (k, label, help) in [(0, "Nearest, mm", "What is closer to the scanner than this is not used"), (1, "Farthest, mm", "What is farther from the scanner than this is not used")] {
                    ui_kit::settings_row_help(ui, label, help, |ui| ui_kit::settings_number(ui, &mut p.now.range[k], 0.0..=1000.0, 5.0));
                }
                ui_kit::settings_row_help(ui, "Show as", "The points alone, or a quick surface. For the scan that is open there is a switch in Processing", |ui| {
                    let mut at = usize::from(!p.now.points);
                    if ui_kit::settings_segments(ui, "Show as", &mut at, &["Points", "Surface"]) {
                        p.now.points = at == 0;
                    }
                });
            });
            ui_kit::checkbox(ui, "Mark what is missing, while scanning", &mut p.now.lacking);
        });
        if p.now.sounds.is_some() {
            ui_kit::settings_section(ui, "sounds", "Sounds", |ui| {
                if let Some(sounds) = &mut p.now.sounds {
                    ui_kit::checkbox(ui, "Sounds while scanning", sounds);
                }
                ui_kit::settings_short_note(ui, "They tell you without looking whether the scan goes on or is lost.");
            });
        }
    });
}

fn markers(ui: &mut Ui, p: &mut Prefs) {
    ui_kit::settings_page(ui, |ui| {
        ui_kit::settings_heading(ui, "Stickers and tags", "Which kinds a new scan looks for. A scan that is open keeps its own; change those in Scanning.");
        if let Some((id, on)) = stickers::tiles(ui, &p.facts.markers, &p.now.markers) {
            p.now.markers.retain(|m| *m != id);
            if on {
                p.now.markers.push(id);
                p.now.markers.sort();
            }
        }
    });
}

fn mesh(ui: &mut Ui, p: &mut Prefs) {
    ui_kit::settings_page(ui, |ui| {
        ui_kit::settings_heading(ui, "Mesh", "What Make Mesh begins with. You can still change it each time.");
        ui_kit::settings_section(ui, "mesh", "New meshes", |ui| ui_kit::settings_form(ui, LABELS, |ui| make::choices(ui, &mut p.now.mesh, p.facts.spacing)));
    });
}

fn light(ui: &mut Ui, p: &mut Prefs) {
    ui_kit::settings_page(ui, |ui| {
        ui_kit::settings_heading(ui, "Light and calibration", "How the scanner sees the object, and how exactly it measures.");
        ui_kit::settings_section(ui, "light", "Light", |ui| {
            ui_kit::checkbox(ui, "Colour light", &mut p.now.color);
            ui_kit::settings_short_note(ui, "White light and the colour camera. Without it the scan has no colours.");
            ui_kit::settings_form(ui, LABELS, |ui| {
                ui_kit::settings_row_help(ui, "Brightness", "Of the infrared pictures the depth comes from. More for dark things, less for shiny ones", |ui| {
                    ui_kit::slider(ui, &mut p.now.brightness, -3..=3, Slider { step: Some(1.0), format: |v| format!("{v:+.0}"), integer: true, ..Default::default() })
                });
            });
        });
        ui_kit::settings_section(ui, "calibration", "Calibration", |ui| {
            ui_kit::settings_form(ui, LABELS, |ui| ui_kit::value_row(ui, "In use", &p.facts.calibration));
            if ui_kit::button(ui, "Check or calibrate…", Button::Normal).clicked() {
                p.ask = Some(Ask::Calibrate);
            }
        });
    });
}

fn keys(ui: &mut Ui, p: &mut Prefs) {
    ui_kit::settings_page(ui, |ui| {
        ui_kit::settings_heading(ui, "Mouse and keys", "How the view is moved, and every key there is, by where it works. The search at the top finds them, too.");
        for (key, title, rows) in crate::keys::ALL {
            ui_kit::settings_section(ui, key, title, |ui| {
                let rows: Vec<_> = rows.iter().map(|r| (r.1, r.2)).collect();
                ui_kit::settings_bindings(ui, &rows);
                if key == "mouse" {
                    ui_kit::checkbox(ui, "Turn the wheel the other way to zoom in", &mut p.now.wheel_back);
                }
            });
        }
    });
}

fn navigation(ui: &mut Ui, p: &mut Prefs) {
    if pages::navigation(ui, LABELS, &mut p.now.navigator) {
        p.ask = Some(Ask::UseScan);
    }
}

fn mouse3d(ui: &mut Ui, p: &mut Prefs) {
    pages::mouse3d(ui, LABELS, &mut p.now.mouse3d, &mut p.cap);
}

fn files(ui: &mut Ui, p: &mut Prefs) {
    ui_kit::settings_page(ui, |ui| {
        ui_kit::settings_heading(ui, "Files", "Where scans are kept, and what is saved.");
        ui_kit::settings_section(ui, "kept", "Scans", |ui| {
            ui.add(egui::Label::new(format!("Every scan is kept in {}", p.facts.folder)).selectable(true).wrap());
            if ui_kit::button(ui, "Show the folder", Button::Normal).clicked() {
                p.ask = Some(Ask::Folder);
            }
        });
        ui_kit::settings_section(ui, "files", "Project files", |ui| {
            ui_kit::checkbox(ui, &format!("Open .{ENDING} files with this program"), &mut p.now.open_files).backing_on_hover_text("A double click on such a file in Windows opens it here. For your user account only");
            if let Some(why) = p.facts.no_files {
                ui.add(egui::Label::new(why).wrap());
            }
        });
        ui_kit::settings_section(ui, "save", "Saving the model", |ui| {
            ui_kit::settings_form(ui, LABELS, |ui| {
                ui_kit::settings_row_help(ui, "Save as", "What Ctrl+S and the button beside the File menu save", |ui| {
                    let mut at = KINDS.iter().position(|k| k.0 == p.now.save_as).unwrap_or(0);
                    ui_kit::dropdown(ui, "save as", &mut at, &KINDS.map(|k| k.1));
                    p.now.save_as = KINDS[at.min(KINDS.len() - 1)].0.into();
                });
            });
        });
    });
}

/// The pages there are: how each is opened, its name and its icon.
pub fn pages(assistant: bool) -> Vec<(&'static str, String, &'static str)> {
    let host = |p: &Page<Prefs>| if let Page::Host(HostPage { icon: Icon::Kit(icon), label, handle, .. }) = p { Some((*handle, solidcraft_ui_text::tr_by_id(label).to_string(), *icon)) } else { None };
    PAGES.iter().filter_map(host).filter(|p| assistant || p.0 != ASSISTANT).collect()
}

impl Prefs {
    /// What the program kept from the last time.
    pub fn read(&mut self, kept: Value) {
        self.now.read(&kept);
        self.last = kept["last"].as_str().map(str::to_string);
        self.panels = kept.get("panels").cloned();
        self.news = kept["news"].as_str().map(str::to_string);
        self.print = kept.get("print").cloned();
        self.tabs = if self.now.reopen { kept["tabs"].clone() } else { Value::Null };
        self.again = self.last.clone().filter(|_| self.now.reopen && kept["opening"] != true);
        self.kept = kept;
    }

    /// Follows what the program tells. The first time it is asked for what was kept: that is
    /// returned.
    pub fn follow(&mut self, s: &Status) -> Asks {
        if let Some((name, _)) = &s.scan.saved {
            self.last = Some(name.clone());
        }
        self.opening = match (self.opening, s.scan.job.is_some()) {
            (Opening::Asked, true) => Opening::Working,
            // It is open, or cannot be opened.
            (Opening::Working, false) => Opening::No,
            (Opening::Asked, false) if s.scan.saved.is_some() => Opening::No,
            (as_before, _) => as_before,
        };
        if std::mem::replace(&mut self.started, true) {
            return Asks::default();
        }
        self.born.take(s);
        self.born.mesh = s.scan.make.clone().unwrap_or_default();
        let mut now = self.born.clone();
        now.read(&self.kept);
        // A program that makes none, as without a graphics card, knows nothing about them.
        if s.scan.make.is_some() {
            now.mesh = self.own_mesh(now.mesh);
        }
        self.now = now;
        self.asked = self.now.clone();
        Asks { sent: self.now.asks(&self.born), usual: self.now.usual(&self.born) }
    }

    /// The last scan is being opened by itself.
    pub fn opens(&mut self) {
        self.opening = Opening::Asked;
    }

    /// Only settings the program knows, and all of those.
    fn own_mesh(&self, set: make::Settings) -> make::Settings {
        let mut own: make::Settings = self.born.mesh.iter().map(|(key, usual)| (key.clone(), set.get(key).unwrap_or(usual).clone())).collect();
        // Chosen before the program had a name for it.
        if own.contains_key("type") && !set.contains_key("type") && let Some(kind) = make::kind(&set) {
            make::set_kind(&mut own, kind);
        }
        own
    }

    /// Something was set beside the 3D view: it counts from now on.
    pub fn note(&mut self, path: &str, query: &str) {
        let on = query == "on";
        let v = &mut self.now;
        match path {
            "/detail" => v.detail = query.parse().unwrap_or(v.detail),
            "/range" => {
                if let Some((Ok(near), Ok(far))) = query.split_once('-').map(|(a, b)| (a.parse(), b.parse())) {
                    v.range = [near, far];
                }
            }
            "/sounds" => v.sounds = Some(on),
            "/color" => v.color = on,
            "/brightness" => v.brightness = query.parse().unwrap_or(v.brightness),
            "/marker" => {
                if let Some((kind, how)) = query.split_once('=') {
                    v.markers.retain(|m| m != kind);
                    if how == "on" {
                        v.markers.push(kind.into());
                        v.markers.sort();
                    }
                }
            }
            _ => return,
        }
        self.asked = self.now.clone();
    }

    /// What the next mesh of a scan without one begins with.
    pub fn mesh(&self) -> &make::Settings {
        &self.now.mesh
    }

    pub fn open(&self) -> bool {
        self.window.open
    }

    /// Opens the window with what the program does now, or closes it without a change.
    pub fn toggle(&mut self, s: &Status) {
        if self.window.open {
            return prefs_window::close(self, true);
        }
        let before = self.now.clone();
        self.now.take(s);
        self.asked = self.now.clone();
        self.before = Some([before, self.now.clone()]);
        let page = self.window.section;
        self.window.open_at(page, PAGES.len());
    }

    /// Opens it at the page with that handle.
    pub fn open_page(&mut self, s: &Status, wanted: &str) {
        if !self.window.open {
            self.toggle(s);
        }
        if let Some(at) = PAGES.iter().position(|p| matches!(p, Page::Host(p) if p.handle == wanted)) {
            self.window.open_at(at, PAGES.len());
        }
    }

    /// Asks for a file without holding up the window.
    fn pick(&self, ctx: &egui::Context, ask: impl FnOnce() -> Option<Arrived> + Send + 'static) {
        let (arrived, ctx) = (self.arrived.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Some(what) = ask() {
                arrived.lock().unwrap_or_else(|e| e.into_inner()).push(what);
                ctx.request_repaint();
            }
        });
    }

    /// Takes themes that were chosen, pasted or dropped, and puts them on.
    fn take_themes(&mut self, ctx: &egui::Context) {
        let mut all = std::mem::take(&mut *self.arrived.lock().unwrap_or_else(|e| e.into_inner()));
        if self.window.open && PAGES.get(self.window.section).is_some_and(|p| matches!(p, Page::Host(p) if p.handle == APPEARANCE)) {
            let pasting = std::mem::take(&mut self.pasting);
            ctx.input_mut(|i| {
                all.extend(i.raw.dropped_files.drain(..).map(|f| Arrived::of(f.path())));
                i.events.retain(|e| match e {
                    egui::Event::Paste(text) if pasting || themes::is_theme(text) => {
                        all.push(Arrived::Theme(text.clone()));
                        false
                    }
                    _ => true,
                });
            });
        }
        for what in all {
            let text = match what {
                Arrived::Theme(text) => text,
                Arrived::Said(said) => {
                    self.ask = Some(Ask::Tell(said));
                    continue;
                }
            };
            match themes::read(&text).and_then(|theme| theme_files::add(&mut self.now.imported, theme)) {
                Ok(id) => prefs_appearance_themes::choose(self, self.night, &id),
                Err(why) => self.ask = Some(Ask::Tell(Err(format!("This theme cannot be imported. {why}")))),
            }
        }
    }

    /// Opens it where the assistant is set up.
    pub fn show_assistant(&mut self, s: &Status) {
        self.open_page(s, ASSISTANT);
    }

    /// Draws the window. Returns what to ask of the program, as what is set there shows at once.
    pub fn show(&mut self, ctx: &egui::Context) -> (Asks, Option<Ask>) {
        // The keys for larger and smaller work without the window, too.
        prefs_appearance::zoom_shortcuts(ctx, &mut self.now.look.ui_scale);
        let options = Options {
            id: egui::Id::unique("preferences"),
            prefix: "prefs",
            labels: Labels { title: "Preferences", icon: "settings", ok: "OK", cancel: "Cancel", apply: "Apply", restore_defaults_hint: "Sets this page as it was in the beginning" },
            sidebar_footer: None,
            above_page: None,
        };
        self.take_themes(ctx);
        let pages = if self.chat.there { PAGES } else { &PAGES[..PAGES.len() - 1] };
        self.window.section = self.window.section.min(pages.len() - 1);
        prefs_window::show(ctx, self, pages, &options, |_| ());
        if !self.window.open || !matches!(pages.get(self.window.section), Some(Page::Host(p)) if p.handle == TRACKER) {
            self.outside.left();
        }
        let mut ask = self.ask.take();
        // That leaves the window, which has to agree with what is set.
        if ask == Some(Ask::Calibrate) && prefs_window::press(self, PAGES, prefs_window::Button::Ok).is_err() {
            ask = None;
        }
        // A distance counts once it is typed, not with each of its digits.
        let mut now = self.now.clone();
        let typing = self.window.open && (ctx.memory(|m| m.focused().is_some()) || ctx.input(|i| i.pointer.any_down()));
        if typing || now.range[0] >= now.range[1] {
            now.range = self.asked.range;
        }
        let asks = Asks { sent: now.asks(&self.asked), usual: now.usual(&self.asked) };
        self.asked = now;
        if !self.window.open
            && let Some(before) = self.before.take()
        {
            self.mesh_set = self.now.mesh != before[0].mesh;
            self.now = std::mem::take(&mut self.now).settle(&before);
            self.asked = self.now.clone();
        }
        (asks, ask)
    }

    /// What the program is to keep, if that changed. Not what is only being tried out.
    pub fn to_keep(&mut self) -> Option<&Value> {
        if !self.started {
            return None;
        }
        // While the window is open only what was applied.
        let mut now = match &self.before {
            Some(before) => self.window.snapshot().unwrap_or(&before[1]).clone().settle(before).write(&self.born),
            None => self.now.write(&self.born),
        };
        // One that makes none may do so next time.
        if self.born.sounds.is_none() && self.kept["sounds"].is_boolean() {
            now.insert("sounds".into(), self.kept["sounds"].clone());
        }
        if self.opening != Opening::No {
            now.insert("opening".into(), json!(true));
        }
        if let Some(last) = &self.last {
            now.insert("last".into(), json!(last));
        }
        if let Some(panels) = &self.panels {
            now.insert("panels".into(), panels.clone());
        }
        if let Some(print) = &self.print {
            now.insert("print".into(), print.clone());
        }
        if let Some(news) = &self.news {
            now.insert("news".into(), json!(news));
        }
        if self.now.reopen && self.tabs.as_array().is_some_and(|t| !t.is_empty()) {
            now.insert("tabs".into(), self.tabs.clone());
        }
        let now = Value::Object(now);
        if now == self.kept || self.kept.is_null() && now == json!({}) {
            return None;
        }
        self.kept = now;
        Some(&self.kept)
    }

    /// The name of the theme to have on now.
    fn theme(&self, ctx: &egui::Context) -> String {
        let dark = AppearanceHost::system_dark(self, ctx);
        prefs_appearance_themes::active_id(&self.now.look, &self.now.imported, dark).to_string()
    }

    /// Puts the theme and the size on that are set.
    pub fn wear(&mut self, ctx: &egui::Context) {
        let look = &self.now.look;
        prefs_appearance::apply_ui_scale(ctx, look.ui_scale);
        let id = self.theme(ctx);
        let now = (id, AppearanceSettings { ui_scale: 1.0, ..look.clone() }, self.now.options.clone(), self.now.imported.clone(), self.now.view, (self.now.view == 3).then_some(self.now.behind));
        if self.worn.as_ref() == Some(&now) {
            return;
        }
        let dark = themes::wear(&now.0, &now.3, now.2.get(&now.0));
        // Windows tells of its own change only to a window that follows it.
        prefs_appearance_themes::sync_window_theme(ctx, look.follows_system(), dark, &mut self.framed);
        solidcraft_theme::set_viewport_dark([None, Some(true), Some(false), Some(themes::is_dark(self.now.behind))][self.now.view]);
        solidcraft_theme::set_viewport_background(now.5.map(ViewBackground::flat));
        solidcraft_theme::set_vision(look.color_vision);
        solidcraft_theme::apply(ctx);
        self.worn = Some(now);
    }

    /// The program has told what it does by itself.
    pub fn started(&self) -> bool {
        self.started
    }

    pub fn grid(&self) -> bool {
        self.now.grid
    }

    /// 1, or −1 when the wheel is to zoom the other way.
    pub fn wheel(&self) -> f64 {
        if self.now.wheel_back { -1.0 } else { 1.0 }
    }

    pub fn parallel(&self) -> bool {
        self.now.parallel
    }

    pub fn lacking(&self) -> bool {
        self.now.lacking
    }

    pub fn flip_lacking(&mut self) {
        self.now.lacking = !self.now.lacking;
    }

    pub fn flip_parallel(&mut self) {
        self.now.parallel = !self.now.parallel;
    }

    pub fn flip_grid(&mut self) {
        self.now.grid = !self.now.grid;
    }

    /// Behind the model: as the theme, dark, or light.
    pub fn background(&mut self) -> &mut usize {
        &mut self.now.view
    }

    pub fn background_now(&self) -> usize {
        self.now.view
    }

    pub fn navigator_now(&self) -> &navigator::Settings {
        &self.now.navigator
    }

    pub fn navigator(&mut self) -> &mut navigator::Settings {
        &mut self.now.navigator
    }

    /// What is set for the 3D mouse, and the one that is there.
    pub fn mouse3d(&mut self) -> (&mut spacemouse::Settings, &mut spacemouse::Cap) {
        (&mut self.now.mouse3d, &mut self.cap)
    }

    pub fn save_as(&self) -> &str {
        &self.now.save_as
    }
}

/// The colours of the 3D view: behind everything, of the fine and the coarse lines, and of the
/// scanner, also while it is lost.
pub fn paper() -> [[f32; 3]; 5] {
    let t = solidcraft_theme::Tokens::view();
    let [scanner, lost] = [egui::Color32::from_rgb(110, 171, 235), egui::Color32::from_rgb(255, 107, 94)].map(themes::in_view);
    // No theme's lines are made for a colour of one's own.
    let own = solidcraft_theme::viewport_background().is_some();
    let [fine, coarse] = [(t.grid, 1.25), (t.grid_major, 1.7)].map(|(line, enough)| if own { themes::readable(t.viewport_top, t.viewport_top, enough) } else { line });
    [t.viewport_top, fine, coarse, scanner, lost].map(|c| [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds() -> Vec<Marker> {
        ["a", "b"].map(|id| Marker { id: id.into(), name: id.into(), about: String::new(), usual: id == "a" }).into()
    }

    /// A program nothing was set in.
    fn fresh() -> Status {
        let mut s = Status { color: true, sounds: Some(true), ..Default::default() };
        s.scan.usual = crate::status::Usual { detail: 1.0, range: [0.0, 1000.0], points: true, markers: vec!["a".into()] };
        s.scan.make = json!({ "detail_mm": null, "holes": "small" }).as_object().cloned();
        s
    }

    #[test]
    fn asks_again_for_what_was_set() {
        let mut p = Prefs::default();
        p.read(Value::Null);
        assert_eq!(p.follow(&fresh()), Asks::default());
        assert_eq!(p.to_keep(), None, "nothing was set");
        p.note("/range", "200-600");
        p.note("/marker", "a=off");
        p.note("/marker", "b=on");
        assert_eq!(p.now.markers, ["b"]);
        // For the open scan only.
        p.note("/holes", "all");
        p.note("/result", "surface");
        p.now.mesh.insert("detail_mm".into(), json!(0.5));
        p.now.points = false;
        let kept = p.to_keep().unwrap().clone();
        assert_eq!(kept, json!({ "range_mm": [200.0, 600.0], "points": false, "mesh": { "detail_mm": 0.5, "holes": "small" } }));
        assert_eq!(p.to_keep(), None, "once is enough");

        let mut p = Prefs::default();
        // One setting a later program does not know.
        let mut kept = kept;
        kept["mesh"]["shine"] = json!(1);
        p.read(kept);
        let asks = p.follow(&fresh());
        assert_eq!(asks, Asks { sent: vec![], usual: Some(json!({ "detail_mm": 1.0, "range_mm": [200.0, 600.0], "points": false, "markers": ["a"] })) });
        assert_eq!(Value::Object(p.now.mesh.clone()), json!({ "detail_mm": 0.5, "holes": "small" }));
        assert_eq!(p.follow(&fresh()), Asks::default(), "only at the start");
    }

    #[test]
    fn a_type_of_mesh_is_kept_from_before_it_had_a_name() {
        let mut p = Prefs::default();
        p.read(json!({ "mesh": { "holes": "small", "closed": true, "smooth": "off" } }));
        let mut now = fresh();
        now.scan.make = json!({ "type": "clean", "smooth": "light" }).as_object().cloned();
        p.follow(&now);
        assert_eq!(Value::Object(p.now.mesh.clone()), json!({ "type": "watertight", "smooth": "off" }));
    }

    #[test]
    fn leaves_what_makes_no_sense() {
        let mut p = Prefs::default();
        p.read(json!({ "view": 9, "save_as": "exe", "range_mm": "far", "look": 5, "grid": "yes", "last": "b", "reopen": true }));
        p.follow(&fresh());
        assert_eq!(p.now, Values { reopen: true, ..p.born.clone() });
        assert_eq!(p.again.as_deref(), Some("b"));
    }

    #[test]
    fn keeps_wishes_and_nothing_else() {
        let ctx = egui::Context::default();
        crate::look::install();
        crate::look::fonts(&ctx);
        let show = |p: &mut Prefs| {
            let mut asks = Asks::default();
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| asks = p.show(&ui.ctx().clone()).0);
            asks
        };
        let mut p = Prefs::default();
        p.read(json!({ "range_mm": [200.0, 600.0] }));
        p.follow(&fresh());
        // Somebody else made it darker and finer meanwhile. The window shows that, but it is no wish.
        let mut other = fresh();
        (other.brightness, other.scan.usual.detail) = (-2, 0.5);
        p.toggle(&other);
        assert_eq!((p.now.brightness, p.now.detail), (-2, 0.5));
        show(&mut p);
        p.now.color = false;
        assert_eq!(p.to_keep(), None, "not before it is applied");
        assert_eq!(show(&mut p).sent, [("/color", "off".to_string())]);
        prefs_window::press(&mut p, PAGES, prefs_window::Button::Apply).unwrap();
        // The window is still open.
        assert_eq!(p.to_keep(), Some(&json!({ "range_mm": [200.0, 600.0], "color": false })));
        p.now.brightness = 3;
        prefs_window::press(&mut p, PAGES, prefs_window::Button::Ok).unwrap();
        assert_eq!(show(&mut p).sent, [("/brightness", "3".to_string())]);
        assert_eq!(p.to_keep(), Some(&json!({ "range_mm": [200.0, 600.0], "color": false, "brightness": 3 })));
        // A program without a graphics card and without sounds loses nothing of theirs.
        let kept = json!({ "mesh": { "detail_mm": 0.5 }, "sounds": false });
        let (mut p, mut poor) = (Prefs::default(), fresh());
        p.read(kept);
        (poor.sounds, poor.scan.make) = (None, None);
        p.follow(&poor);
        assert_eq!(p.to_keep(), None);
    }

    #[test]
    fn a_scan_that_ends_the_program_is_not_opened_again() {
        let mut p = Prefs::default();
        p.read(json!({ "reopen": true, "last": "b" }));
        p.follow(&fresh());
        assert_eq!(p.again.take().as_deref(), Some("b"));
        p.opens();
        let kept = p.to_keep().unwrap().clone();
        let mut after = Prefs::default();
        after.read(kept);
        assert_eq!(after.again, None);
        // It went well: the next time it may be.
        let mut open = fresh();
        open.scan.saved = Some(("b".into(), 1.0));
        p.follow(&open);
        assert_eq!(p.to_keep(), Some(&json!({ "reopen": true, "last": "b" })));
    }

    #[test]
    fn cancel_puts_everything_back() {
        let mut p = Prefs::default();
        p.read(Value::Null);
        p.follow(&fresh());
        p.toggle(&fresh());
        prefs_window::hold(&mut p);
        p.now.brightness = 2;
        p.now.look.theme = "light".into();
        assert_eq!(p.now.asks(&p.asked), [("/brightness", "2".to_string())]);
        p.asked = p.now.clone();
        // Closing it with its key is a Cancel.
        p.toggle(&fresh());
        assert!(!p.open());
        assert_eq!(p.now.asks(&p.asked), [("/brightness", "0".to_string())]);
        assert_eq!(p.to_keep(), None);
        // Not the panels: those are moved without this window.
        p.toggle(&fresh());
        p.panels = Some(json!({ "layout": 1 }));
        p.toggle(&fresh());
        assert_eq!(p.to_keep(), Some(&json!({ "panels": { "layout": 1 } })));
        let mut next = Prefs::default();
        next.read(json!({ "panels": { "layout": 1 } }));
        assert_eq!(next.panels, p.panels);
        next.read(json!({ "print": { "for": "resin" } }));
        next.follow(&fresh());
        next.last = None;
        assert_eq!(next.to_keep(), None);
        assert_eq!(next.kept["print"]["for"], "resin");
        // A range that is none is not taken.
        p.now.range = [500.0, 100.0];
        assert!(prefs_window::Host::confirm(&mut p).is_err());
    }

    #[test]
    fn every_page_draws_in_every_theme() {
        crate::look::install();
        let ctx = egui::Context::default();
        crate::look::fonts(&ctx);
        let mut p = Prefs { facts: Facts { markers: kinds(), folder: "D:/scans".into(), calibration: "The scanner's own".into(), spacing: 1.0, no_files: Some("Not from here") }, ..Default::default() };
        p.read(Value::Null);
        p.follow(&fresh());
        p.toggle(&fresh());
        // So that all there is to set can be read.
        p.now.navigator.solid = true;
        p.cap.device = Some(((0x256f, 0xc63a), "made up".into()));
        p.outside.told = outside::Told::read(&json!({ "on": true, "network": true, "rate": 30, "say": "Helps to find the place", "from": "this computer" }));
        let (mut lost, mut seen) = (Vec::new(), std::collections::BTreeSet::new());
        for theme in themes::tests::all().chain(["system"]) {
            p.now.look.theme = theme.into();
            for page in 0..PAGES.len() {
                p.window.section = page;
                // It takes the kit some pictures until all is in its place.
                for at in 0..10 {
                    // From the fourth on it goes down the page, two pictures for each step.
                    let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -500.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() };
                    let events = if at > 3 && at % 2 == 0 { vec![egui::Event::PointerMoved(egui::pos2(600.0, 1200.0)), wheel] } else { vec![] };
                    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 2400.0));
                    let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(at)), events, ..Default::default() };
                    let drawn = ctx.run_ui(input, |ui| {
                        p.wear(&ui.ctx().clone());
                        let (asks, ask) = p.show(&ui.ctx().clone());
                        assert!(asks == Asks::default() && ask.is_none());
                    });
                    if at > 2 && at % 2 == 1 {
                        // What SolidCraft's kit draws itself stays as it is there: the chosen page's name, a little faint
                        // in some themes, and in those of few colours the note on the chosen theme's card and the sample
                        // "OK" below the size, which are lost.
                        let t = solidcraft_theme::Tokens::get();
                        let pair = format!("({:?} on {:?})", t.form_primary, t.selected_bg);
                        let kits = |what: &String| {
                            what.contains("\" 2.") && what.ends_with(&pair) || page == 1 && (what.starts_with("\"Built in") || what.starts_with("\"OK\""))
                        };
                        seen.extend(themes::tests::words(&drawn).into_iter().filter(|_| page == 1));
                        lost.extend(themes::tests::vanished(&drawn, 3.0).into_iter().filter(|what| !kits(what)).map(|what| format!("{theme}, page {page}: {what}")));
                    }
                }
            }
        }
        // It came down to the last rows.
        assert!(seen.iter().any(|w| w == "Show the table's grid"), "{seen:?}");
        assert!(lost.is_empty(), "{} words vanish:\n{}", lost.len(), lost.join("\n"));
    }

    #[test]
    fn the_page_of_the_3d_mouse_draws_without_one_and_while_it_is_set_right() {
        crate::look::install();
        let ctx = egui::Context::default();
        crate::look::fonts(&ctx);
        let mut p = Prefs::default();
        p.read(Value::Null);
        p.follow(&fresh());
        p.open_page(&fresh(), "prefs:page:SpaceMouse");
        for there in [false, true] {
            if there {
                p.cap.device = Some(((0x046d, 0xc62b), "made up".into()));
                p.cap.calibrate();
            }
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 2400.0))), ..Default::default() };
                let drawn = ctx.run_ui(input, |ui| {
                    p.wear(&ui.ctx().clone());
                    p.show(&ui.ctx().clone());
                });
                assert!(!drawn.shapes.is_empty());
            }
        }
    }

    #[test]
    fn a_theme_from_a_file_is_put_on_kept_and_taken_away() {
        crate::look::install();
        let ctx = egui::Context::default();
        crate::look::fonts(&ctx);
        let mut p = Prefs::default();
        p.read(Value::Null);
        p.follow(&fresh());
        p.toggle(&fresh());
        p.window.section = 1;
        let text = themes::write("nord", &[]).1.replace("\"Nord\"", "\"Mine\"");
        let mut ask = None;
        for event in [egui::Event::Paste(text), egui::Event::Paste("{ \"format\": \"solidcraft-theme/1\" }".into())] {
            let _drawn = ctx.run_ui(egui::RawInput { events: vec![event], ..Default::default() }, |ui| ask = p.show(&ui.ctx().clone()).1);
        }
        assert!(matches!(ask, Some(Ask::Tell(Err(_)))), "{ask:?}");
        let id = p.now.look.theme.clone();
        assert_eq!(p.now.imported.iter().map(|t| (t.id.as_str(), t.name.as_str())).collect::<Vec<_>>(), [(id.as_str(), "Mine")]);
        prefs_window::press(&mut p, PAGES, prefs_window::Button::Ok).unwrap();
        let _drawn = ctx.run_ui(Default::default(), |ui| _ = p.show(&ui.ctx().clone()));
        let kept = p.to_keep().unwrap().clone();
        let mut p = Prefs::default();
        p.read(kept);
        p.follow(&fresh());
        p.wear(&ctx);
        assert_eq!(solidcraft_theme::Tokens::get().panel, egui::Color32::from_rgb(0x2e, 0x34, 0x40));
        let _drawn = ctx.run_ui(Default::default(), |ui| p.theme_action(ui, ThemeAction::Remove, Some(id.clone())));
        assert!(p.now.imported.is_empty() && p.now.look == AppearanceSettings::default());
    }

    #[test]
    fn a_colour_of_ones_own_is_behind_the_model() {
        crate::look::install();
        let ctx = egui::Context::default();
        let mut p = Prefs::default();
        p.read(json!({ "view": 3, "behind": [10, 20, 30] }));
        p.follow(&fresh());
        for behind in [[10, 20, 30], [255, 255, 255], [128, 128, 128], [200, 40, 40], [0, 90, 255]] {
            p.now.behind = behind;
            p.wear(&ctx);
            let [ground, lines @ ..] = paper().map(|c| c.map(|v| (v * 255.0).round() as u8)).map(|[r, g, b]| egui::Color32::from_rgb(r, g, b));
            assert_eq!(ground, egui::Color32::from_rgb(behind[0], behind[1], behind[2]));
            for (line, enough) in lines.iter().zip([1.2, 1.6, 2.9, 2.9]) {
                assert!(solidcraft_theme::contrast_ratio(*line, ground) >= enough, "{line:?} on {behind:?}");
            }
        }
        assert_eq!(p.to_keep().unwrap()["behind"], json!([0, 90, 255]));
        p.now.view = 0;
        p.wear(&ctx);
        assert_eq!(solidcraft_theme::viewport_background(), None);
    }

    #[test]
    fn a_theme_and_its_accent_are_kept() {
        crate::look::install();
        let ctx = egui::Context::default();
        let mut p = Prefs::default();
        p.read(Value::Null);
        p.follow(&fresh());
        p.now.look.theme = "nord".into();
        p.wear(&ctx);
        let (panel, accent) = (solidcraft_theme::Tokens::get().panel, solidcraft_theme::Tokens::get().accent);
        assert_eq!(panel, egui::Color32::from_rgb(0x2e, 0x34, 0x40));
        let chosen = serde_json::from_value(json!({ "accent": { "hue": 20.5, "vividness": 70.0 } })).unwrap();
        p.now.options.insert("nord".into(), chosen);
        let kept = p.to_keep().unwrap().clone();
        assert_eq!(kept["theme_options"], json!({ "nord": { "accent": { "hue": 20.5, "vividness": 70.0 } } }));
        let mut p = Prefs::default();
        p.read(kept);
        p.follow(&fresh());
        assert_eq!(p.to_keep(), None);
        p.wear(&ctx);
        let t = solidcraft_theme::Tokens::get();
        assert!(t.panel == panel && t.accent != accent);
        // What cannot be read leaves the others.
        let mut p = Prefs::default();
        p.read(json!({ "theme_options": { "nord": { "accent": [1], "clear": true }, "onyx": 3, "okibi": { "accent": "own" } } }));
        assert_eq!(p.now.options.iter().map(|(id, o)| (id.as_str(), o.len())).collect::<Vec<_>>(), [("nord", 1), ("okibi", 1)]);
        // One that is there no more, as with an older program.
        p.now.look.theme = "gone".into();
        p.wear(&ctx);
        assert!(solidcraft_theme::is_dark());
    }
}
