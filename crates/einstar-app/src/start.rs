//! What one sees when the program opens without a scan: begin one, open one, and the last ones
//! with a small picture. The page is SolidCraft's, from its kit; what is on it is ours.

use std::collections::HashMap;

use egui::{ColorImage, Ui};
use solidcraft_ui_kit::start_page::{self, Back, Body, Page, RailEntry, RailItem, Recent, Start, Tile, Tiles};
use solidcraft_ui_kit::{Icon, Item, PreviewImage, PreviewTextures};

use crate::status::{scan_title, size};

/// So many of the last scans are on the page; the others are in the list of all.
const LAST: usize = 12;
/// The size of their pictures.
pub const PICTURE: [u32; 2] = [480, 320];

#[derive(Clone, Debug, PartialEq)]
pub enum Press {
    /// One of the window's commands.
    Act(&'static str),
    Open(String),
    Folder(String),
    Leave,
}

/// What the page tells of the program.
pub struct Facts<'a> {
    /// The scan that is open, if one is.
    pub scan: Option<&'a str>,
    pub scanner: bool,
    /// How saving what is open as one file is called.
    pub save_file: &'static str,
    /// What went wrong.
    pub problem: Option<&'a str>,
    /// Whether a command can be used now.
    pub can: &'a dyn Fn(&str) -> bool,
    /// Something lies over the page, which Esc is for.
    pub covered: bool,
}

#[derive(Default)]
pub struct StartPage {
    pub open: bool,
    /// Which scan was open when it was shown: another one takes its place.
    pub begun: Option<u64>,
    /// Names and sizes of the last scans, newest first.
    scans: Vec<(String, u64)>,
    /// Their pictures; None for a scan without one.
    pictures: HashMap<String, Option<PreviewTextures>>,
}

impl StartPage {
    pub fn show(&mut self, scans: Vec<(String, u64)>) {
        (self.open, self.begun) = (true, None);
        self.scans = scans;
        // A scan may look otherwise now.
        self.pictures.clear();
    }

    /// Draws the page; `picture` reads the picture of a scan, `called` tells what a person calls it. Returns what was pressed.
    pub fn draw(&mut self, ui: &mut Ui, facts: &Facts, picture: impl Fn(&str) -> Option<ColorImage>, called: impl Fn(&str) -> String) -> Option<Press> {
        // One each time, so that the page is there at once.
        if let Some((name, _)) = self.scans.iter().take(LAST).find(|s| !self.pictures.contains_key(&s.0)) {
            let read = picture(name).map(|i| PreviewTextures::load(ui.ctx(), name, PreviewImage { picture: i, shadow: None }));
            self.pictures.insert(name.clone(), read);
            ui.ctx().request_repaint();
        }
        let can = facts.can;
        let entry = |id: &'static str, label: &'static str, shortcut: &'static str, enabled: bool| {
            RailItem::Entry(RailEntry { id: format!("start:{id}").into(), label: label.into(), shortcut: shortcut.into(), selected: false, enabled, chosen: Press::Act(id) })
        };
        let rail = vec![
            entry("fresh", "New scan", "", can("fresh")),
            entry("open", "Open a saved scan…", "Ctrl+O", can("open")),
            entry("open file", "Open a project file…", "", can("open file")),
            entry("save", "Save", "Ctrl+S", can("save")),
            entry("save file", facts.save_file, "", can("save file")),
            RailItem::Separator,
            entry("calibrate", "Calibration", "", can("calibrate")),
            entry("preferences", "Preferences", "Ctrl+,", true),
            entry("keys", "Mouse and keys", "", true),
            entry("about", "About", "", true),
        ];
        let tile = |id: &'static str, icon: &'static str, title: &'static str, hint: &'static str, primary: bool| Tile {
            id: format!("start:tile:{id}").into(),
            icon: Icon::Kit(icon),
            title: title.into(),
            hint: hint.into(),
            primary,
            chosen: Press::Act(id),
        };
        let first = match facts.scanner {
            true => tile("fresh", "scan", "New scan", "An empty space, ready to scan", true),
            false => tile("start", "scan", "Connect the scanner", "Plug it in and wait a few seconds first", true),
        };
        let tiles = [first, tile("open", "folder", "Open a saved scan", "Look at it, refine it or go on with it", false), tile("open file", "project", "Project file", "A whole project that was saved as one file", false), tile("from exstar", "open", "EXStar project", "Make a scan of its frames", false), tile("show exstar", "mesh", "EXStar model", "Look at, measure and save it", false)];
        let recent = self.scans.iter().take(LAST).map(|(name, bytes)| {
            let (title, about) = (called(name), scan_title(name).1);
            let art = self.pictures.get(name);
            Recent {
                title: title.into(),
                path: about.into(),
                when: size(*bytes as f64).into(),
                kind: if name.contains("(EXStar)") { "EXStar" } else if name.ends_with(" joined") { "Two scans" } else { "Scan" }.into(),
                security: None,
                thumbnail: art.and_then(|p| p.as_ref()).map(PreviewTextures::art),
                thumbnail_failed: art.is_some_and(Option::is_none),
                chosen: Press::Open(name.clone()),
                menu: vec![(Item::action("open", "Open", "folder"), Press::Open(name.clone())), (Item::action("folder", "Show in its folder", "open"), Press::Folder(name.clone()))],
            }
        });
        let page = Page {
            id: "start",
            name: "Start".into(),
            interactive: true,
            back: facts.scan.map(|name| Back { template: "Back to {name}".into(), document: called(name).into(), shortcut: "Esc".into(), chosen: Press::Leave, escape: !facts.covered }),
            rail,
            title: "Start".into(),
            hint: if facts.scanner { "The scanner is ready." } else { "No scanner is connected. Saved scans open without it." }.into(),
            error: facts.problem.map(Into::into),
            body: Body::Start(Box::new(Start {
                banner: None,
                actions_title: "Begin".into(),
                actions: Tiles { grid: "begin", tiles: tiles.into_iter().filter(|t| !matches!(t.chosen, Press::Act(id) if !can(id))).collect() },
                recent_title: "Last scans".into(),
                recent_empty: "No scans yet. Every scan is saved by itself and shows up here.".into(),
                recent: recent.collect(),
                samples_title: "".into(),
                samples: Vec::new(),
            })),
        };
        start_page::show(ui, page)
    }
}
