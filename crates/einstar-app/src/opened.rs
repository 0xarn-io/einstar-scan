//! The projects that are open, and scans in none, as tabs in the title bar. The program works on
//! one of them at a time; choosing another tab has it open that. The tabs follow what it does.

use egui::{Id, Rect, Ui};
use serde_json::{json, Value};
use solidcraft_ui_kit::app_bar::{self, DocTab, TabAction, TabHandles, TabStrip, ViewText};
use solidcraft_ui_kit::Item;

const HANDLES: TabHandles<'static> = TabHandles {
    tab: "tabs:tab:",
    close: "tabs:close:",
    more: "tabs:more",
    new: "tabs:new",
    rename: "tabs:rename",
    menu_row: "tabs:menu:",
    more_row: "tabs:list:",
    view: "tabs:view:",
    view_close: "tabs:view close:",
    view_new: "tabs:view new",
    view_more: "tabs:view more",
    switcher: "tabs:switcher",
    view_collapse: "tabs:views",
    file_drop: "tabs:drop",
};

#[derive(Clone, Debug, PartialEq)]
pub enum Tab {
    Project(String),
    /// A scan in no project.
    Scan(String),
}

impl Tab {
    /// As it is kept for the next start: no folder's name ends like the one of a project here.
    fn kept(&self) -> String {
        match self {
            Tab::Project(name) => format!("{name}/"),
            Tab::Scan(name) => name.clone(),
        }
    }

    fn read(kept: &str) -> Self {
        kept.strip_suffix('/').map_or_else(|| Tab::Scan(kept.into()), |name| Tab::Project(name.into()))
    }

    /// Opens it.
    fn open(&self) -> (&'static str, Value) {
        match self {
            Tab::Project(name) => ("project.open", json!({ "project": name })),
            Tab::Scan(name) => ("scan.open", json!({ "name": name })),
        }
    }
}

#[derive(Default)]
pub struct Opened {
    all: Vec<Tab>,
    /// The one that is open. None: a new scan, which is nothing yet.
    at: Option<usize>,
    /// Goes as soon as something else is open.
    closing: Option<Tab>,
}

impl Opened {
    /// Those from the last time, as `keep` gave them.
    pub fn read(&mut self, kept: &Value) {
        self.all = kept.as_array().into_iter().flatten().filter_map(Value::as_str).map(Tab::read).collect();
    }

    pub fn keep(&self) -> Value {
        self.all.iter().map(Tab::kept).collect()
    }

    /// Follows what the program has open. `there`: whether there still is such a project or
    /// scan; None as long as that is not known.
    pub fn follow(&mut self, project: Option<&str>, scan: Option<&str>, there: impl Fn(&Tab) -> Option<bool>) {
        let now = project.map(|p| Tab::Project(p.into())).or(scan.map(|s| Tab::Scan(s.into())));
        if self.closing.is_some() && self.closing != now {
            let gone = self.closing.take();
            self.all.retain(|t| Some(t) != gone.as_ref());
        }
        self.all.retain(|t| now.as_ref() == Some(t) || there(t) != Some(false));
        if let Some(now) = &now
            && !self.all.contains(now)
        {
            self.all.push(now.clone());
        }
        self.at = now.and_then(|now| self.all.iter().position(|t| *t == now));
    }

    /// What has to be done to close a tab. Another one is opened when it is the one that is open.
    fn close(&mut self, which: usize) -> Option<(&'static str, Value)> {
        if self.at != Some(which) {
            self.all.remove(which);
            self.at = self.at.map(|at| if at > which { at - 1 } else { at });
            return None;
        }
        let tab = self.all[which].clone();
        let next = self.all.get(which + 1).or(which.checked_sub(1).map(|k| &self.all[k]));
        let step = next.map_or_else(
            || match &tab {
                Tab::Project(_) => ("project.close", json!({})),
                Tab::Scan(_) => ("scan.new", json!({})),
            },
            Tab::open,
        );
        self.closing = Some(tab);
        Some(step)
    }

    /// That was not done, so nothing is closed.
    pub fn refused(&mut self) {
        self.closing = None;
    }

    /// Draws them, and what is open but saved nowhere as `fresh` says, from `x0` to `x1`. Returns the program's command that was asked for.
    pub fn show(&mut self, ui: &mut Ui, bar: Rect, x0: f32, x1: f32, fresh: [&str; 2], title: impl Fn(&Tab) -> String) -> Option<(&'static str, Value)> {
        let mut names: Vec<(String, &str)> = self.all.iter().map(|t| (title(t), if matches!(t, Tab::Project(_)) { "A project" } else { "A scan in no project" })).collect();
        if self.at.is_none() {
            names.push((fresh[0].into(), fresh[1]));
        }
        let tabs = names.iter().map(|(name, place)| DocTab { name, list_name: name, dirty: false, place, security: None, views: &[], collapsed: false, agent: None, agent_tip: "" }).collect();
        let at = self.at.unwrap_or(self.all.len());
        let menu = [Item::action("close", "Close", ""), Item::action("others", "Close the others", "").on_if(self.all.len() > 1)];
        let mut strip = TabStrip {
            tabs,
            selected: at,
            shown_selected: Some(at),
            pop_out: false,
            title_bar: false,
            double_click_renames: false,
            rename: None,
            menu: &menu,
            close_name: "Close",
            close_tip: "Closes the tab. Nothing is deleted",
            more_tip: "All that are open",
            new_tip: "New project",
            id: Id::unique("tabs"),
            handles: HANDLES,
            views_as_tabs: false,
            switcher_always: false,
            clear_view_tabs: false,
            view_text: ViewText::default(),
            view_menu: &[],
            view_right_row: "",
            view_rename_row: "",
            view_rename: None,
            plus_menu: &[],
            layout_menu: &[],
            view_layout: None,
            layout_current: "",
            layout_tip: "",
            layout_fill: "",
            layout_fill_heading: "",
            switcher_menu: &[],
            tear_off_below: 0.0,
        };
        let mut step = None;
        for action in app_bar::tabs(ui, &mut strip, bar, x0, x1) {
            match action {
                TabAction::Select(k) if k != at => step = self.all.get(k).map(Tab::open),
                TabAction::New => step = Some(("project.new", json!({}))),
                TabAction::Close(k) => step = self.pressed_close(k),
                TabAction::Menu { tab, id } if id == "close" => step = self.pressed_close(tab),
                TabAction::Menu { tab, id } if id == "others" && tab < self.all.len() => {
                    let stays = self.all[tab].clone();
                    if self.at == Some(tab) {
                        self.all = vec![stays];
                        self.at = Some(0);
                    } else {
                        // The one that is open goes when this one is.
                        let open = self.at.map(|k| self.all[k].clone());
                        self.all.retain(|t| *t == stays || Some(t) == open.as_ref());
                        self.at = open.as_ref().and_then(|o| self.all.iter().position(|t| t == o));
                        (self.closing, step) = (open, Some(stays.open()));
                    }
                }
                TabAction::Reorder { from, to } if from < self.all.len() => {
                    let open = self.at.map(|k| self.all[k].clone());
                    let tab = self.all.remove(from);
                    self.all.insert(to.min(self.all.len()), tab);
                    self.at = open.and_then(|o| self.all.iter().position(|t| *t == o));
                }
                _ => {}
            }
        }
        step
    }

    fn pressed_close(&mut self, which: usize) -> Option<(&'static str, Value)> {
        // The new scan is left for the last one that was open.
        if which < self.all.len() { self.close(which) } else { self.all.last().map(Tab::open) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(t: &Opened) -> Vec<String> {
        t.all.iter().map(Tab::kept).collect()
    }

    #[test]
    fn tabs_follow_what_is_open() {
        let mut t = Opened::default();
        let all = |_: &Tab| Some(true);
        t.follow(None, None, all);
        assert!(names(&t).is_empty() && t.at.is_none());
        t.follow(None, Some("a"), all);
        t.follow(Some("Bike"), Some("Bike/a"), all);
        t.follow(Some("Bike"), Some("Bike/b"), all);
        t.follow(Some("Car"), None, all);
        assert_eq!((names(&t), t.at), (vec!["a".to_string(), "Bike/".into(), "Car/".into()], Some(2)));
        // A new scan in no project is none of them yet.
        t.follow(None, None, all);
        assert_eq!((t.all.len(), t.at), (3, None));
        // Kept and read again; what was deleted meanwhile goes as soon as that is known.
        let mut next = Opened::default();
        next.read(&t.keep());
        next.follow(Some("Car"), None, |_| None);
        assert_eq!((names(&next), next.at), (names(&t), Some(2)));
        next.follow(Some("Car"), None, |t| Some(*t != Tab::Project("Bike".into())));
        assert_eq!((names(&next), next.at), (vec!["a".to_string(), "Car/".into()], Some(1)));
    }

    #[test]
    fn closing_a_tab_opens_the_next_one() {
        let mut t = Opened::default();
        let all = |_: &Tab| Some(true);
        t.read(&json!(["a", "Bike/", "Car/", 7]));
        t.follow(Some("Bike"), None, all);
        // One that is not open just goes.
        assert!(t.close(0).is_none() && t.at == Some(0));
        assert_eq!(t.close(0), Some(("project.open", json!({ "project": "Car" }))));
        // It stays until the other one is open, and when that is refused.
        t.follow(Some("Bike"), None, all);
        assert_eq!(names(&t), ["Bike/", "Car/"]);
        t.refused();
        t.follow(Some("Car"), None, all);
        assert_eq!((names(&t), t.at), (vec!["Bike/".to_string(), "Car/".into()], Some(1)));
        assert_eq!(t.close(1), Some(("project.open", json!({ "project": "Bike" }))));
        t.follow(Some("Bike"), None, all);
        assert_eq!(names(&t), ["Bike/"]);
        assert_eq!(t.close(0), Some(("project.close", json!({}))));
        t.follow(None, None, all);
        assert!(names(&t).is_empty() && t.at.is_none());
    }
}
