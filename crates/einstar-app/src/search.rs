//! The command search (Ctrl+K): every button, tab, page of settings and command by a few words, in
//! SolidCraft's field and sheet. What fits best is the program's to say, as for its other callers.

use std::sync::mpsc::{channel, Receiver, Sender};

use solidcraft_ui_kit::{CommandSearch, MenuItem, SearchFieldGeometry};

use super::*;
use crate::{keys, themes};

/// Opens the search. The other keys are in `Window::keys`.
pub const KEY: &str = "Ctrl+K";

/// Which command of the program a button stands for: what is said of that one counts as well.
const SAME: [(&str, &str); 73] = [
    ("start", "scanner.start"),
    ("scan", "scan.start"),
    ("back", "scan.back"),
    ("gaps", "scan.check"),
    ("new", "scan.new"),
    ("open", "scan.open"),
    ("ticks", "markers.tick"),
    ("calibrate", "calibration.guide"),
    ("print board", "calibration.sheet"),
    ("refine", "scan.refine"),
    ("add", "scan.join"),
    ("place", "scan.place"),
    ("cut", "model.cut"),
    ("stray", "model.stray"),
    ("uncut", "model.uncut"),
    ("table", "model.table"),
    ("make mesh", "model.mesh"),
    ("mesh delete", "mesh.delete"),
    ("erase", "mesh.erase"),
    ("find", "mesh.problems"),
    ("bridge", "mesh.bridge"),
    ("mesh undo", "mesh.undo"),
    ("mesh redo", "mesh.redo"),
    ("loose", "mesh.remove_loose"),
    ("pieces", "mesh.pieces"),
    ("with brush", "mesh.select"),
    ("with lasso", "mesh.select"),
    ("with area", "mesh.select"),
    ("with piece", "mesh.select"),
    ("measure", "model.measure"),
    ("save cut", "model.save_section"),
    ("compare model", "compare.open"),
    ("compare colours", "compare.look"),
    ("compare report", "compare.report"),
    ("compare close", "compare.close"),
    ("fit plane", "shape.fit"),
    ("fit cylinder", "shape.fit"),
    ("fit sphere", "shape.fit"),
    ("fit cone", "shape.fit"),
    ("save table", "dimension.export"),
    ("from exstar", "exstar.open"),
    ("show exstar", "exstar.show"),
    ("to exstar", "exstar.save"),
    ("join all", "scan.join_all"),
    ("centre", "scan.centre"),
    ("position", "scan.move"),
    ("axes", "scan.axes"),
    ("square", "scan.square"),
    ("position reset", "scan.position_reset"),
    ("noise", "model.stray"),
    ("report", "model.report"),
    ("pack agent", "model.pack"),
    ("pack cad", "model.pack"),
    ("pack agent bare", "model.pack"),
    ("pack cad bare", "model.pack"),
    ("settle", "scan.settle"),
    ("undo places", "project.undo"),
    ("find shapes", "shape.find"),
    ("open file", "project.open_file"),
    ("save file", "project.save_file"),
    ("box", "model.cut"),
    ("below", "model.cut"),
    ("dfm make", "mesh.make_printable"),
    ("dfm check", "mesh.check_print"),
    ("dfm flat", "mesh.cut_flat"),
    ("dfm walls", "mesh.show_walls"),
    ("save table pdf", "dimension.export"),
    ("save part", "mesh.save_chosen"),
    ("keep part", "mesh.keep"),
    ("make datum", "shape.datums"),
    ("datums line up", "scan.align"),
    ("datums design", "compare.datums"),
    ("datums undo", "scan.position_undo"),
];

/// Other words one may look for.
const WORDS: [(&str, &str); 97] = [
    ("start", "lights lamp on off connect"),
    ("scan", "record capture pause continue"),
    ("gaps", "holes missing coverage"),
    ("ticks", "markers targets dots"),
    ("calibrate", "accuracy check board"),
    ("refine", "optimise optimize align better"),
    ("add", "merge join combine align other side turn over"),
    ("place", "align position register"),
    ("cut", "trim crop remove delete lasso rectangle circle polygon"),
    ("stray", "noise floating points clean dust islands"),
    ("uncut", "restore bring back"),
    ("table", "ground floor base"),
    ("make mesh", "surface watertight closed holes triangles 3d print"),
    ("find", "holes hole fill close gaps repair bad spots loose bits"),
    ("bridge", "holes hole gap"),
    ("erase", "bump sticker remove"),
    ("loose", "edit floating islands dust small pieces clean stray noise delete"),
    ("pieces", "split separate parts bodies loose list islands save keep only"),
    ("with brush", "edit brush select choose"),
    ("with lasso", "edit outline lasso select choose rectangle circle polygon"),
    ("with area", "select choose flat face edge color colour"),
    ("with piece", "select choose island part"),
    ("repair_all", "fix heal mend holes clean"),
    ("push", "offset grow shrink fit clearance out in"),
    ("scale", "resize size percent shrink larger smaller"),
    ("smooth", "edit noise ripples soften"),
    ("fewer", "reduce decimate simplify"),
    ("more", "subdivide refine"),
    ("flatten", "plane flat"),
    ("spikes", "needles noise"),
    ("even", "remesh regular"),
    ("thicken", "solid wall offset shell"),
    ("hollow", "shell wall 3d print"),
    ("turn_over", "flip invert normals inside out"),
    ("sharpen", "corner crease edges"),
    ("measure", "distance length size volume dimensions ruler"),
    ("across x", "section slice cross-section cut plane"),
    ("across y", "section slice cross-section cut plane"),
    ("across z", "section slice cross-section cut plane"),
    ("save cut", "section outline drawing dxf export"),
    ("fit plane", "face flat feature"),
    ("fit cylinder", "hole bore shaft diameter radius axis centre center feature"),
    ("fit sphere", "ball diameter radius centre center middle feature"),
    ("fit cone", "countersink taper angle feature"),
    ("save table", "csv excel dimensions export"),
    ("compare model", "deviation difference reference nominal stl step cad"),
    ("compare colours", "deviation difference colors heat map"),
    ("compare report", "pdf deviation export"),
    ("view home", "reset view"),
    ("view fit", "centre center middle zoom fit everything whole"),
    ("view top", "above plan z"),
    ("view front", "y"),
    ("view side", "right x"),
    ("view held", "scanner follow"),
    ("colour plain", "color grey gray shape"),
    ("colour camera", "color texture photo"),
    ("colour quality", "color heat map"),
    ("colour distance", "color reach far near"),
    ("finish", "automatic everything wizard one press mesh"),
    ("report", "quality good judge coverage"),
    ("join all", "merge combine several one scan"),
    ("centre", "center middle origin zero ground height floor position"),
    ("position", "rotate rotation translate shift turn angle degrees drag handle gizmo arrows rings coordinates"),
    ("axes", "axis x y z origin zero level orient up front lie flat"),
    ("square", "straighten align axis axes rotate level orient"),
    ("position reset", "origin zero undo original level"),
    ("noise", "floating points outliers specks dust clean stray"),
    ("settle", "align register together project"),
    ("find shapes", "automatic holes planes posts features"),
    ("parallel", "orthographic perspective isometric"),
    ("missing", "coverage holes gaps seen little not scanned overlay"),
    ("open file", "project pack load import"),
    ("save file", "project pack backup copy send"),
    ("news", "whats new changes changelog versions updates release notes help"),
    ("solidcraft", "step cad design export"),
    ("stl", "export 3d print printer slicer"),
    ("3mf", "export 3d print printer slicer"),
    ("box", "crop trim inside outside room around"),
    ("below", "crop trim height floor bottom ground"),
    ("dfm make", "3d print watertight closed solid fdm resin sls"),
    ("dfm check", "3d print wall thickness fdm resin sls"),
    ("dfm walls", "thickness thin thick weak 3d print"),
    ("dfm flat", "foot base bottom stand level plane trim 3d print"),
    ("dfm 3mf", "export 3d print printer slicer"),
    ("dfm stl", "export 3d print printer slicer"),
    ("save part", "export separate piece"),
    ("keep part", "isolate delete others rest"),
    ("make datum", "reference drawing zero"),
    ("datums line up", "align datum axes drawing reference zero level"),
    ("datums design", "align datum compare step cad"),
    ("datums undo", "align datum back"),
    ("mesh.scale", "resize size bigger smaller shrink percent"),
    ("prefs:page:Appearance", "theme themes dark light colours colors background size scale accent"),
    ("prefs:page:Keys", "shortcuts keyboard mouse wheel"),
    ("prefs:page:Navigation", "axes cube solid corner view"),
    ("prefs:page:Tracker", "add-on addon imu android arcore network lost place outside"),
    ("prefs:page:Files", "folder where scans are saved"),
];

/// Words that many things have, and the one that is mostly meant by them alone.
const FIRST: [(&str, &str); 10] = [
    ("print", "dfm make"),
    ("3d print", "dfm make"),
    ("thin", "dfm walls"),
    ("thickness", "dfm walls"),
    ("wall thickness", "dfm walls"),
    ("crop", "box"),
    ("pieces", "pieces"),
    ("align", "datums line up"),
    ("floor", "table"),
    ("ground", "table"),
];

/// What is asked for a value of a command.
#[derive(Clone, Copy)]
enum Kind {
    Number(f64, f64),
    Whole(f64, f64),
    Flag,
    Text,
    /// What the program calls them, and what they are called here.
    Choice(&'static [(&'static str, &'static str)]),
}

/// A command that has no button of its own.
struct Alone {
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    about: &'static str,
    path: &'static str,
    /// Names, labels and kinds of what is asked first.
    asks: &'static [(&'static str, &'static str, Kind)],
}

static ALONE: [Alone; 12] = [
    Alone { id: "scanner.brightness", label: "Brightness", icon: "lamp", about: "Of the infrared pictures the depth comes from. More for dark things, less for shiny ones", path: "Scanner", asks: &[("steps", "Brightness, 0 is usual", Kind::Whole(-3.0, 3.0))] },
    Alone { id: "scanner.color_light", label: "Colour Light", icon: "camera", about: "White light and the colour camera. Without it the scan has no colours", path: "Scanner", asks: &[("on", "Colour light on", Kind::Flag)] },
    Alone { id: "scan.detail", label: "Detail", icon: "sliders", about: "Finer detail fills up sooner. Used by the next new scan, and by Refine", path: "Scan", asks: &[("mm", "Detail, mm", Kind::Number(0.2, 3.0))] },
    Alone { id: "scan.range", label: "Nearest and Farthest", icon: "reach", about: "What is closer to the scanner or farther from it is not used", path: "Scan", asks: &[("near_mm", "Nearest, mm", Kind::Number(0.0, 1000.0)), ("far_mm", "Farthest, mm", Kind::Number(0.0, 1000.0))] },
    Alone { id: "scan.sounds", label: "Sounds While Scanning", icon: "scan", about: "They tell you without looking whether the scan goes on or is lost", path: "Scan", asks: &[("on", "Sounds on", Kind::Flag)] },
    Alone { id: "scan.copy", label: "Copy the Scan", icon: "folder", about: "Keeps a copy of the open scan under another name, such as before refining it", path: "Scan", asks: &[("to", "Name of the copy", Kind::Text)] },
    Alone { id: "scan.rename", label: "Rename the Scan", icon: "folder", about: "Gives the open scan another name", path: "Scan", asks: &[("title", "Name", Kind::Text)] },
    Alone { id: "project.new", label: "New Project", icon: "folder", about: "Makes an empty project and opens it. New scans go into it", path: "Project", asks: &[("title", "Name", Kind::Text)] },
    Alone { id: "project.close", label: "Close the Project", icon: "close", about: "Leaves the open project and its scan, which stay saved", path: "Project", asks: &[] },
    Alone { id: "scan.cancel", label: "Cancel the Work", icon: "stop", about: "Stops what is being worked on. What is saved stays as it was", path: "Scan", asks: &[] },
    Alone { id: "model.holes", label: "Holes in the Quick Surface", icon: "gaps", about: "Which holes of the quick surface are filled. A mesh has its own setting", path: "Points", asks: &[("fill", "Fill", Kind::Choice(&[("keep", "None"), ("small", "Small ones"), ("all", "All")]))] },
    Alone { id: "model.delete_stray", label: "Delete Small Pieces", icon: "delete", about: "Deletes the small pieces of the points that are marked. Undo Cut brings them back", path: "Points", asks: &[] },
];

/// The commands this page knows by name, each with the values it asks for. For a test of the
/// program, which has the list they must be in.
pub fn known() -> Vec<(&'static str, Vec<&'static str>)> {
    let same = SAME.iter().map(|s| (s.1, Vec::new()));
    same.chain(ALONE.iter().map(|a| (a.id, a.asks.iter().map(|f| f.0).collect()))).collect()
}

/// One line of the search.
#[derive(Clone)]
pub struct Entry {
    pub id: String,
    pub label: String,
    pub icon: String,
    /// Where it is, or why it cannot be pressed.
    pub path: String,
    pub key: String,
    pub can: bool,
    tip: String,
    group: String,
    /// The tab it lives in.
    pub home: Option<(Workspace, &'static str)>,
}

/// Something is pressed once its tab is open.
struct Way {
    entry: Entry,
    /// The tab was opened.
    there: bool,
    until: f64,
}

/// The values of a command are being asked for.
struct Question {
    of: &'static Alone,
    values: Vec<String>,
    /// It was not drawn yet.
    fresh: bool,
}

pub struct Search {
    pub open: bool,
    text: String,
    at: usize,
    focus: bool,
    /// Where the closed field is.
    pub slot: Option<Rect>,
    /// What the program says of its commands, once the search was opened.
    commands: Vec<Value>,
    /// The ids that fit the words, the best first, and for which words.
    fits: Option<(String, Vec<String>)>,
    /// The ids chosen last, the newest first.
    recent: Vec<String>,
    way: Option<Way>,
    question: Option<Question>,
    done: (Sender<Result<&'static str, String>>, Receiver<Result<&'static str, String>>),
}

impl Default for Search {
    fn default() -> Self {
        Search { open: false, text: String::new(), at: 0, focus: false, slot: None, commands: Vec::new(), fits: None, recent: Vec::new(), way: None, question: None, done: channel() }
    }
}

impl Search {
    pub fn asks(&self) -> bool {
        self.question.is_some()
    }

    /// Whether the keys are its own.
    pub fn busy(&self) -> bool {
        self.open || self.asks()
    }
}

/// Words long enough to look for.
fn said(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|w| w.len() > 1)
}

/// Whether this is the name of it, or how a name of several words begins. Then it comes first.
fn named(label: &str, text: &str) -> bool {
    let (label, text) = (label.to_lowercase(), text.to_lowercase());
    label == text || text.contains(' ') && label.starts_with(&text)
}

/// The value as the program takes it; None while it is none.
fn value(kind: Kind, text: &str) -> Option<Value> {
    match kind {
        Kind::Number(low, high) | Kind::Whole(low, high) => {
            let v: f64 = text.trim().replace(',', ".").parse().ok()?;
            let whole = matches!(kind, Kind::Whole(..));
            ((low..=high).contains(&v) && (!whole || v.fract() == 0.0)).then(|| if whole { json!(v as i64) } else { json!(v) })
        }
        Kind::Flag => Some(json!(text == "on")),
        Kind::Text => Some(text.trim()).filter(|t| !t.is_empty()).map(|t| json!(t)),
        Kind::Choice(all) => all.iter().find(|c| c.0 == text).map(|c| json!(c.0)),
    }
}

impl Window {
    /// Opens the search, or closes it.
    pub(super) fn toggle_search(&mut self) {
        let s = &mut self.search;
        s.open = !s.open;
        if s.open {
            (s.text, s.at, s.focus, s.fits) = (String::new(), 0, true, None);
            if s.commands.is_empty() {
                s.commands = self.host.commands();
            }
        }
    }

    /// The closed field in the title bar, ending at `end`. Gives where it begins.
    pub(super) fn search_field(&mut self, ui: &mut Ui, bar: Rect, end: f32, least: f32) -> f32 {
        let height = app_bar::control_size(ui.ctx(), Control::Icon { icon: "zoom", size: 16.0, enabled: true }).y;
        let wide = CommandSearch::closed_width(ui.ctx(), Some(KEY));
        // Without room for the words it is only the glass.
        let width = if end - wide > least { wide } else { CommandSearch::compact_width(height) };
        let rect = Rect::from_min_size(pos2(end - width, bar.center().y - height / 2.0), vec2(width, height));
        self.search.slot = Some(rect);
        if !self.search.open {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                let geometry = SearchFieldGeometry { height, radius: CommandSearch::field_radius(0.0, true), progress: 0.0 };
                CommandSearch::field(ui, &mut String::new(), false, false, false, geometry, Some(KEY), 1);
            });
            let over = ui.interact(rect, Id::unique("search field"), Sense::click()).backing_on_hover_text("Find a button or a command by a few words (Ctrl+K)");
            if over.clicked() {
                self.toggle_search();
            }
        }
        rect.left()
    }

    /// Looks at things as they will be once that tab is open.
    fn as_in<R>(&mut self, home: (Workspace, &'static str), look: impl FnOnce(&Self) -> R) -> R {
        if home.0 == self.status.workspace && home.1 == self.tabs.now(home.0) {
            return look(self);
        }
        let (status, editing) = (self.status.clone(), self.editing);
        self.status.workspace = home.0;
        self.editing = false;
        // The tabs for the points and the mesh show what they are for.
        if let Some(mesh) = self.status.scan.mesh.as_mut().filter(|m| m.current) {
            match home.1 {
                "points" => mesh.shown = false,
                "mesh" | "dfm" => mesh.shown = true,
                _ => {}
            }
        }
        let seen = look(self);
        (self.status, self.editing) = (status, editing);
        seen
    }

    /// Everything that can be looked for, and whether it can be pressed now.
    pub(super) fn entries(&mut self, ctx: &egui::Context) -> Vec<Entry> {
        let painter = ctx.layer_painter(egui::LayerId::background());
        let entry = |id: &str, label: &str, icon: &str, path: &str, (can, tip): (bool, &str)| Entry {
            id: id.into(),
            label: label.into(),
            icon: icon.into(),
            path: if can || tip.is_empty() { path.into() } else { format!("{path}: {tip}") },
            key: keys::of(id),
            can,
            tip: if can { tip.into() } else { String::new() },
            home: None,
            // Some buttons are named only by what stands under them.
            group: path.split_once(", ").map_or(String::new(), |p| p.1.into()),
        };
        let now = self.status.workspace;
        let mut all: Vec<Entry> = Vec::new();
        // The workspace that is open comes first, as some buttons are in all of them.
        let places = [now, Workspace::Scanning, Workspace::Processing, Workspace::Inspection];
        for (k, place) in places.into_iter().enumerate().filter(|(k, p)| *k == 0 || *p != now) {
            let p = &PLACES[place as usize];
            let (open, why) = if k == 0 { (true, "") } else { self.command(p.id) };
            for (tab, name) in p.tabs {
                let (tab, home) = (*tab, (place, *tab));
                let found = self.as_in(home, |w| {
                    let uncut = w.uncut();
                    let mut found = Vec::new();
                    for group in w.groups(&painter, tab, &uncut) {
                        for b in &group.buttons {
                            let path = format!("{} › {name}, {}", p.name, group.label);
                            match b.id {
                                // These only open a menu; what is in it counts.
                                "save as" => {}
                                "background" | "print tags" | "pack" => {
                                    let before = match b.id {
                                        "background" => "Background: ",
                                        "pack" => "Pack: ",
                                        _ => "Tag Sheet: ",
                                    };
                                    let (can, why) = w.command(b.id);
                                    found.extend(w.offers(b.id, before).iter().map(|i| entry(&i.id, &i.label, b.icon, &path, (can && i.enabled, why))));
                                }
                                _ => found.push(entry(b.id, b.label, b.icon, &path, w.command(b.id))),
                            }
                        }
                    }
                    // Buttons that are only in the card of a tool.
                    if tab == "mesh" {
                        found.extend(split::BUTTONS.iter().map(|b| entry(b.0, b.1, b.2, &format!("{} › {name}, Pieces", p.name), w.command(b.0))));
                    }
                    if tab == "features" {
                        found.extend(features::DATUMS.iter().map(|d| entry(d.0, d.1, d.2, &format!("{} › {name}, Datums", p.name), w.command(d.0))));
                    }
                    found.push(entry(&format!("tab {} {tab}", p.id), &format!("{name} tab"), p.icon, p.name, (true, "")));
                    found
                });
                for mut e in found {
                    if all.iter().any(|a| a.id == e.id) {
                        continue;
                    }
                    if !open {
                        (e.path, e.can, e.tip) = (format!("{} › {name}: {why}", p.name), false, String::new());
                    }
                    e.home = Some(home);
                    all.push(e);
                }
            }
        }
        let has = |all: &[Entry], id: &str| all.iter().any(|a| a.id == id);
        // What is only in the File menu, with the way to it. Alone a line says more than under its menu.
        for top in self.file_menu() {
            let (menu, lines) = if top.children.is_empty() { (None, vec![top]) } else { (Some(top.label), top.children) };
            for item in lines.iter().filter(|i| !i.is_sep()) {
                if has(&all, &item.id) {
                    continue;
                }
                let short = item.label.trim_end_matches('…');
                let label = match (&*item.id, menu.as_deref()) {
                    ("open", _) => "Open a Saved Scan".to_string(),
                    ("open file", _) => "Open a Project File".to_string(),
                    ("from exstar", _) => "Open an EXStar Project".to_string(),
                    ("show exstar", _) => "Show EXStar's Model".to_string(),
                    ("solidcraft", _) => "Open in SolidCraft".to_string(),
                    ("pack agent", _) => "Pack for an Agent".to_string(),
                    ("pack cad", _) => "Pack for CAD".to_string(),
                    ("to exstar", _) => "Save a project for EXStar".to_string(),
                    (_, Some("Save mesh as")) => format!("Save as {short}"),
                    (_, Some(menu)) => format!("{menu} {short}"),
                    (_, None) => short.to_string(),
                };
                let place = short.split(',').next().unwrap_or(short);
                let path = menu.as_ref().map_or(format!("File › {place}"), |m| format!("File › {m} › {place}"));
                let mut e = entry(&item.id, &label, &item.icon, &path, self.command(&item.id));
                if item.shortcut == "Ctrl+S" {
                    e.key = keys::of("save");
                }
                all.push(e);
            }
        }
        if self.chat.there && !has(&all, "assistant") {
            all.push(entry("assistant", "Assistant", "assistant", "Title bar", self.command("assistant")));
        }
        for p in &PLACES {
            if p.id != PLACES[now as usize].id {
                all.push(entry(p.id, &format!("{} workspace", p.name), p.icon, "Workspaces", self.command(p.id)));
            }
        }
        for (handle, label, icon) in prefs::pages(self.chat.there) {
            all.push(entry(handle, &label, icon, "Preferences", (true, "")));
        }
        for a in ALONE.iter().filter(|a| a.id != "scan.sounds" || self.status.sounds.is_some()) {
            let (can, why) = self.alone(a.id);
            all.push(entry(a.id, a.label, a.icon, a.path, (can, if can { a.about } else { why })));
        }
        all
    }

    /// Whether a command without a button can be given now, or why not.
    fn alone(&self, id: &str) -> (bool, &'static str) {
        let s = &self.status.scan;
        match id {
            "scan.cancel" => (self.status.job().is_some(), "Nothing is being worked on"),
            "project.close" if s.project.is_none() => (false, "No project is open"),
            "scan.copy" | "scan.rename" if s.saved.is_none() => (false, "Open a scan first, or make one"),
            "model.delete_stray" if s.stray.is_none() => (false, "Mark them with Small Pieces first"),
            "model.holes" if !self.status.can(Do::Holes) => (false, "Points alone have no holes to fill"),
            _ if s.on => (false, "Pause the scan first"),
            _ if s.job.is_some() => (false, "Wait until the work on the scan is done, or cancel it"),
            _ => (true, ""),
        }
    }

    /// The ids that fit what was typed, the best first.
    fn fitting(&mut self, all: &[Entry]) -> Vec<String> {
        let text = self.search.text.trim().to_string();
        if let Some((_, ids)) = self.search.fits.as_ref().filter(|f| f.0 == text) {
            return ids.clone();
        }
        let list: Vec<Value> = all
            .iter()
            .map(|e| {
                let same = SAME.iter().find(|s| s.0 == e.id).map(|s| s.1.to_string()).or_else(|| cards::of(&e.id).map(|c| format!("mesh.{}", c.id)));
                let of = self.search.commands.iter().find(|c| c["id"] == *same.as_deref().unwrap_or(&e.id));
                let words = WORDS.iter().filter(|w| w.0 == e.id).map(|w| w.1);
                let doc: Vec<&str> = [&*e.tip, &*e.group, of.and_then(|c| c["doc"].as_str()).unwrap_or_default()].into_iter().chain(words).collect();
                json!({ "id": e.id, "label": e.label, "doc": doc.join(" "), "params": of.map_or(Value::Null, |c| c["params"].clone()) })
            })
            .collect();
        let mut ids = self.host.found(&list, &text);
        ids.sort_by_key(|id| !all.iter().any(|e| e.id == *id && named(&e.label, &text)));
        let plain = text.to_lowercase();
        if let Some((_, first)) = FIRST.iter().find(|f| f.0 == plain && all.iter().any(|e| e.id == f.1)) {
            ids.retain(|id| id != first);
            ids.insert(0, first.to_string());
        }
        self.search.fits = Some((text, ids.clone()));
        ids
    }

    /// The open search and the question for what a command needs. Before all else, as the keys
    /// are its own while it is there.
    pub(super) fn searching(&mut self, ctx: &egui::Context, now: f64) {
        self.go_on(ctx, now);
        while let Ok(done) = self.search.done.1.try_recv() {
            self.notice = Some(match done {
                Ok(label) => (format!("{label}: done"), now + 4.0, false),
                Err(why) => (why, now + 10.0, true),
            });
        }
        let held = self.asking.is_some() || self.tree.asks() || self.packs.asks() || self.brief.asks() || self.prefs.open() || self.about || self.versions.is_some() || self.search.asks();
        if held {
            self.search.open = false;
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
            self.toggle_search();
        }
        let was = self.search.busy();
        self.ask_values(ctx, now);
        let chosen = self.sheet_of_search(ctx);
        if was {
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_))));
        }
        if let Some(entry) = chosen {
            self.press_found(ctx, entry, now);
        }
    }

    fn sheet_of_search(&mut self, ctx: &egui::Context) -> Option<Entry> {
        use egui::Key;
        let t = Tokens::get();
        let progress = ctx.animate_bool_with_time_and_easing(Id::unique("search opens"), self.search.open, ctx.global_style().animation_time.clamp(0.0, 0.12), egui::emath::easing::cubic_out);
        if !self.search.open {
            return None;
        }
        let screen = ctx.content_rect();
        // In a slow frame the press that opened it is still there, and is not one beside it.
        let opened = self.search.focus;
        let all = self.entries(ctx);
        let (up, down, enter, tab, esc) = ctx.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter), i.key_pressed(Key::Tab), i.key_pressed(Key::Escape)));
        let width = CommandSearch::width().min(screen.width() - t.space_8);
        let height = t.control_height + t.space_12;
        let slot = self.search.slot.unwrap_or(Rect::from_center_size(screen.center_top() + vec2(0.0, BAR / 2.0), vec2(width, height)));
        let size = egui::lerp(slot.size()..=vec2(width, height), progress);
        let left = (slot.right() - size.x).max(screen.left() + t.space_4);
        let at = pos2(left, slot.top());
        let room = (screen.bottom() - at.y - size.y - t.space_8).max(t.space_24 * 4.0);
        let mut picked = None;
        let shown = Container::new(ctx, Surface::Popup).area(Id::unique("search")).fixed_pos(at).order(egui::Order::Foreground).fade_in(false).constrain(false).show(ctx, |ui| {
            ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_size(at, vec2(size.x, room + size.y))), |ui| {
                ui.set_width(size.x);
                ui_kit::scope(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let geometry = SearchFieldGeometry { height: size.y, radius: CommandSearch::field_radius(progress, true), progress };
                    let focus = std::mem::take(&mut self.search.focus);
                    if CommandSearch::field(ui, &mut self.search.text, false, focus, true, geometry, Some(KEY), 100).changed() {
                        self.search.at = 0;
                    }
                    // In two colours the kit's marks are those of the card.
                    let rim = |ui: &egui::Ui, r: Rect, radius: f32| ui.painter().rect_stroke(r, radius, egui::Stroke::new(1.0, t.form_ink), egui::StrokeKind::Inside);
                    if themes::lost(t.form_primary) {
                        rim(ui, Rect::from_min_size(at, size), CommandSearch::field_radius(progress, true));
                    }
                    let typed = if themes::lost(t.selected_ink) { String::new() } else { self.search.text.clone() };
                    let asked = said(&self.search.text);
                    let recent: Vec<&Entry> = if asked { Vec::new() } else { self.search.recent.iter().filter_map(|id| all.iter().find(|e| e.id == *id)).collect() };
                    let fits: Vec<&Entry> = if asked {
                        let ids = self.fitting(&all);
                        ids.iter().filter_map(|id| all.iter().find(|e| e.id == *id)).collect()
                    } else {
                        all.iter().filter(|e| !recent.iter().any(|r| r.id == e.id)).collect()
                    };
                    let rows: Vec<&Entry> = recent.iter().chain(&fits).copied().collect();
                    if (up || down) && !rows.is_empty() {
                        let step = if down { 1 } else { rows.len() - 1 };
                        for _ in 0..rows.len() {
                            self.search.at = (self.search.at + step) % rows.len();
                            if rows[self.search.at].can {
                                break;
                            }
                        }
                    }
                    if !rows.get(self.search.at).is_some_and(|e| e.can) {
                        self.search.at = rows.iter().position(|e| e.can).unwrap_or(0);
                    }
                    ui.add_space(t.space_6 * progress);
                    CommandSearch::sheet(ui, size.x, progress, false, |ui| {
                        // The bar says that there is more, also before one scrolls.
                        ui.spacing_mut().scroll.dormant_handle_opacity = 0.5;
                        egui::ScrollArea::vertical().max_height((room - t.control_height * 3.0).clamp(t.control_height, 460.0)).show(ui, |ui| {
                            for (k, e) in rows.iter().enumerate() {
                                if k == 0 && !recent.is_empty() {
                                    CommandSearch::heading(ui, "search.recent", recent.len());
                                }
                                if k == recent.len() {
                                    CommandSearch::heading(ui, "search.commands", fits.len());
                                }
                                let mut item = MenuItem::new(&e.id, &e.label, e.icon.as_str());
                                (item.enabled, item.highlighted, item.shortcut) = (e.can, e.can && k == self.search.at, &e.key);
                                let row = item.search_row(ui, &typed, &e.path, None);
                                if e.can && (item.highlighted || row.hovered()) && themes::lost(t.accent_soft) {
                                    rim(ui, row.rect, f32::from(t.radius_sm));
                                }
                                if item.highlighted && (up || down) {
                                    ui.scroll_to_rect(row.rect, None);
                                }
                                let row = if !e.can { row.on_hover_text(e.path.as_str()) } else if e.tip.is_empty() { row } else { row.backing_on_hover_text(e.tip.as_str()) };
                                if row.clicked() {
                                    picked = Some((*e).clone());
                                }
                            }
                            if rows.is_empty() {
                                ui.add_space(t.space_12);
                                ui.vertical_centered(|ui| ui_kit::text(ui, "Nothing fits these words", ui_kit::Text::Heading("search_no_match")));
                                ui.add_space(t.space_8);
                            }
                        });
                    });
                    let marked = rows.get(self.search.at).filter(|e| e.can);
                    if enter && picked.is_none() {
                        picked = marked.map(|e| (*e).clone());
                        // Enter takes the keyboard from the field.
                        self.search.focus = picked.is_none();
                    }
                    if let Some(e) = marked.filter(|_| tab) {
                        self.search.text = e.label.clone();
                        self.search.focus = true;
                    }
                });
            });
        });
        let outside = !opened && ctx.input(|i| i.pointer.any_pressed()) && !shown.response.contains_pointer();
        if esc || outside || picked.is_some() {
            self.search.open = false;
            ctx.memory_mut(|m| m.surrender_focus(Id::unique("sc_sbox_text")));
            ctx.request_repaint();
        }
        picked
    }

    /// One of the lines was chosen: it is pressed, in its tab.
    pub(super) fn press_found(&mut self, ctx: &egui::Context, entry: Entry, now: f64) {
        self.search.recent.retain(|id| *id != entry.id);
        self.search.recent.insert(0, entry.id.clone());
        self.search.recent.truncate(5);
        if let Some(of) = ALONE.iter().find(|a| a.id == entry.id) {
            let values = of.asks.iter().map(|f| self.value_now(of.id, f.0)).collect();
            self.search.question = Some(Question { of, values, fresh: true });
            if of.asks.is_empty() {
                self.run_alone(ctx, now);
            }
            return;
        }
        if entry.id.starts_with("prefs:page:") {
            return self.prefs.open_page(&self.status, &entry.id);
        }
        if entry.home.is_none() {
            return self.act(ctx, &entry.id);
        }
        // The page one begins with lies over all that has a tab.
        if self.first.open && self.leave_first(&entry.id) {
            return;
        }
        self.search.way = Some(Way { entry, there: false, until: now + 4.0 });
        self.go_on(ctx, now);
    }

    /// Opens the tab something lives in, then presses it.
    fn go_on(&mut self, ctx: &egui::Context, now: f64) {
        let Some(mut way) = self.search.way.take() else { return };
        let Some((place, tab)) = way.entry.home else { return };
        if self.status.workspace != place {
            if !way.there {
                self.send(now, "/workspace", PLACES[place as usize].id);
                way.there = true;
            }
            if now < way.until {
                self.search.way = Some(way);
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            return;
        }
        if self.tabs.now(place) != tab {
            self.open_tab(ctx, tab);
        }
        if way.entry.id.starts_with("tab ") {
            return;
        }
        match self.command(&way.entry.id) {
            (true, _) => self.act(ctx, &way.entry.id),
            // The points or the mesh are still to be shown.
            (false, _) if now < way.until => {
                way.there = true;
                self.search.way = Some(way);
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            (false, why) => self.notice = Some((why.into(), now + 6.0, true)),
        }
    }

    /// What a value is as things are.
    fn value_now(&self, id: &str, name: &str) -> String {
        let s = &self.status;
        let on = |on: bool| if on { "on" } else { "off" }.to_string();
        match (id, name) {
            ("scanner.brightness", _) => s.brightness.to_string(),
            ("scanner.color_light", _) => on(s.color),
            ("scan.detail", _) => s.scan.next_spacing.to_string(),
            ("scan.range", "near_mm") => s.scan.range[0].to_string(),
            ("scan.range", _) => s.scan.range[1].to_string(),
            ("scan.sounds", _) => on(s.sounds == Some(true)),
            ("scan.rename", _) => s.scan.saved.as_ref().map_or(String::new(), |n| self.tree.title(&n.0)),
            ("model.holes", _) => s.scan.holes.clone(),
            _ => String::new(),
        }
    }

    /// Asks for the values of a command.
    fn ask_values(&mut self, ctx: &egui::Context, now: f64) {
        let Some(q) = &mut self.search.question else { return };
        let (of, mut fresh) = (q.of, std::mem::take(&mut q.fresh));
        let valid = of.asks.iter().zip(&q.values).all(|(f, v)| value(f.2, v).is_some());
        let window = ui_kit::Confirm::new(Id::unique("command question"), of.icon, of.label).actions("OK", "Cancel", None);
        let (closed, action) = window.show(ctx, valid, |ui| {
            let t = Tokens::get();
            ui.add(egui::Label::new(egui::RichText::new(of.about).size(t.font_label).color(t.text_dim)).wrap());
            ui.add_space(t.space_8);
            for ((name, label, kind), v) in of.asks.iter().zip(&mut q.values) {
                match *kind {
                    Kind::Flag => {
                        let mut on = v == "on";
                        ui_kit::checkbox(ui, label, &mut on);
                        *v = if on { "on" } else { "off" }.into();
                    }
                    Kind::Choice(all) => _ = ui_kit::row(ui, label, |ui| {
                        let mut at = all.iter().position(|c| c.0 == *v).unwrap_or(0);
                        let names: Vec<&str> = all.iter().map(|c| c.1).collect();
                        ui_kit::dropdown(ui, name, &mut at, &names);
                        *v = all[at.min(all.len() - 1)].0.into();
                    }),
                    _ => _ = ui_kit::row(ui, label, |ui| ui.push_id(*name, |ui| {
                        // One types at once; without it letters would press the buttons.
                        let field = ui_kit::text_field_reserving(ui, v, "", 0.0).1;
                        if std::mem::take(&mut fresh) {
                            field.request_focus();
                        }
                    })),
                }
                if let Kind::Number(low, high) | Kind::Whole(low, high) = *kind
                    && value(*kind, v).is_none()
                {
                    ui.add(egui::Label::new(egui::RichText::new(format!("A number from {low} to {high}")).size(t.font_small).color(t.form_error)));
                }
            }
        });
        match action {
            ui_kit::Action::Ok if valid => self.run_alone(ctx, now),
            ui_kit::Action::Cancel => self.search.question = None,
            _ if closed => self.search.question = None,
            _ => {}
        }
    }

    /// Gives the command whose values were asked for.
    fn run_alone(&mut self, ctx: &egui::Context, now: f64) {
        let Some(Question { of, values, .. }) = self.search.question.take() else { return };
        // These are kept for the next time, as when they are set in the window.
        let page = match of.id {
            "scanner.brightness" => "/brightness",
            "scanner.color_light" => "/color",
            "scan.detail" => "/detail",
            "scan.range" => "/range",
            "scan.sounds" => "/sounds",
            _ => "",
        };
        let plain: Vec<String> = of.asks.iter().zip(&values).filter_map(|(f, v)| value(f.2, v).map(|known| if matches!(f.2, Kind::Flag) { v.clone() } else { known.to_string() })).collect();
        if !page.is_empty() {
            return self.send(now, page, &plain.join("-"));
        }
        let mut with: serde_json::Map<String, Value> = of.asks.iter().zip(&values).filter_map(|(f, v)| Some((f.0.to_string(), value(f.2, v)?))).collect();
        if let ("scan.copy" | "scan.rename", Some((name, _))) = (of.id, &self.status.scan.saved) {
            with.insert("name".into(), json!(name));
        }
        let (host, out, ctx) = (self.host.clone(), self.search.done.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _unused = out.send(host.command(of.id, &Value::Object(with)).map(|_| of.label));
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_typed_comes_first() {
        for (label, text, first) in [("Make One Scan", "make one", true), ("Make Mesh", "make one", false), ("Cut", "cut", true), ("Scanning", "scan", false)] {
            assert_eq!(named(label, text), first, "{label}, {text}");
        }
    }

    #[test]
    fn words_are_given_once() {
        let once = |ids: Vec<&str>| ids.iter().enumerate().find(|(k, id)| ids[..*k].contains(id)).map(|(_, id)| id.to_string());
        assert_eq!(once(SAME.iter().map(|s| s.0).collect()), None);
        assert_eq!(once(WORDS.iter().map(|w| w.0).collect()), None);
        assert_eq!(once(FIRST.iter().map(|f| f.0).collect()), None);
    }

    #[test]
    fn values_are_what_the_program_takes() {
        assert_eq!(value(Kind::Number(0.2, 3.0), "0,5"), Some(json!(0.5)));
        assert_eq!(value(Kind::Whole(-3.0, 3.0), "-2"), Some(json!(-2)));
        assert_eq!((value(Kind::Whole(-3.0, 3.0), "1.5"), value(Kind::Number(0.2, 3.0), "9"), value(Kind::Text, " ")), (None, None, None));
        assert!(said("st") && !said("s ") && !said(""));
    }
}
