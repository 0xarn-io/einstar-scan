//! The three workspaces as the toolbar shows them: what each is for, which tabs it has, and which
//! of them is open.

use solidcraft_theme::AccentRamp;

use crate::status::{Status, Workspace};

pub struct Place {
    /// Also what the window does when it is chosen.
    pub id: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub about: &'static str,
    /// Their ids and names.
    pub tabs: &'static [(&'static str, &'static str)],
    pub ramp: AccentRamp,
}

/// In the order of `Workspace`.
pub const PLACES: [Place; 3] = [
    Place { id: "scanning", name: "Scanning", icon: "scan", about: "Capture the object with the scanner", tabs: &[("scan", "Scan"), ("setup", "Setup"), ("view", "View")], ramp: AccentRamp::Main },
    Place { id: "processing", name: "Processing", icon: "mesh", about: "From the points to a finished mesh", tabs: &[("points", "Points"), ("mesh", "Mesh"), ("edit", "Edit"), ("dfm", "DFM"), ("view", "View")], ramp: AccentRamp::Surface },
    Place { id: "inspection", name: "Inspection", icon: "measure", about: "Look at the result, measure it and compare it with a model", tabs: &[("measure", "Measure"), ("features", "Features"), ("compare", "Compare"), ("view", "View")], ramp: AccentRamp::Render },
];

/// Which tab is open in each workspace.
#[derive(Default)]
pub struct Tabs([usize; 3]);

impl Tabs {
    pub fn now(&self, place: Workspace) -> &'static str {
        PLACES[place as usize].tabs[self.0[place as usize]].0
    }

    /// Opens the tab with that id, if the workspace has it.
    pub fn open(&mut self, place: Workspace, id: &str) {
        if let Some(at) = PLACES[place as usize].tabs.iter().position(|t| t.0 == id) {
            self.0[place as usize] = at;
        }
    }

    /// The tabs follow what is done: that for the mesh is open while the mesh is shown.
    /// That for editing stays while one edits: the mesh may come up only after it, and after some presses more than once.
    pub fn follow(&mut self, was: &Status, now: &Status, editing: bool) {
        let here = Workspace::Processing;
        let entered = now.workspace == here && was.workspace != here;
        if entered || was.finished() != now.finished() && self.now(here) != "view" {
            match now.finished() {
                // These two bring the mesh up themselves.
                true if !entered && ["edit", "dfm"].contains(&self.now(here)) => {}
                true => self.open(here, "mesh"),
                // One may have come to make it.
                false if entered => {}
                false => self.open(here, "points"),
            }
        }
        if now.scan.adding.is_some() && was.scan.adding.is_none() {
            self.open(here, "points");
        }
        // Begun by an agent or from the tree, too. One that only went along with the scan is no news.
        let moved = was.scan.stands != now.scan.stands;
        if now.scan.comparing.as_ref().is_some_and(|c| was.scan.comparing.as_ref().is_none_or(|w| w.id != c.id && !moved)) {
            self.open(Workspace::Inspection, "compare");
        }
        if now.scan.on && !was.scan.on {
            self.open(Workspace::Scanning, "scan");
        }
        if editing && !entered && now.scan.adding.is_none() {
            self.open(here, "edit");
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;

    fn state(place: &str, mesh: bool, more: Value) -> Status {
        let made = json!({ "settings": {}, "detail_mm": 0.5, "corners": 7, "triangles": 9, "current": true, "shown": mesh, "apart_mm": { "half": 0, "most": 0, "worst": 0 } });
        let mut scan = json!({ "frames": 12, "model": { "version": 1, "corners": 7, "triangles": 9 }, "mesh": if mesh { made } else { Value::Null } });
        scan.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Status::read(&json!({ "workspace": place, "scan": scan }))
    }

    #[test]
    fn the_tab_for_the_mesh_opens_with_the_mesh() {
        let (points, mesh) = (state("processing", false, json!({})), state("processing", true, json!({})));
        assert!(mesh.finished() && !points.finished());
        let mut tabs = Tabs::default();
        assert_eq!(tabs.now(Workspace::Processing), "points");
        tabs.follow(&points, &mesh, false);
        assert_eq!(tabs.now(Workspace::Processing), "mesh");
        // Nothing new: what was chosen by hand stays.
        tabs.open(Workspace::Processing, "points");
        tabs.follow(&mesh, &mesh, false);
        assert_eq!(tabs.now(Workspace::Processing), "points");
        tabs.open(Workspace::Processing, "view");
        tabs.follow(&mesh, &points, false);
        assert_eq!(tabs.now(Workspace::Processing), "view");
        // Back from looking at it.
        tabs.follow(&state("inspection", true, json!({})), &mesh, false);
        assert_eq!(tabs.now(Workspace::Processing), "mesh");
    }

    #[test]
    fn what_works_on_the_mesh_stays_open_when_it_comes_up() {
        let (points, mesh) = (state("processing", false, json!({})), state("processing", true, json!({})));
        for tab in ["edit", "dfm"] {
            let mut tabs = Tabs::default();
            tabs.open(Workspace::Processing, tab);
            tabs.follow(&points, &mesh, false);
            assert_eq!(tabs.now(Workspace::Processing), tab);
            tabs.follow(&mesh, &points, false);
            assert_eq!(tabs.now(Workspace::Processing), "points");
        }
    }

    #[test]
    fn the_tab_for_editing_stays_while_one_edits() {
        // Points, then Edit, pressed before the first answer came: the points come up, and then the mesh.
        let (points, mesh) = (state("processing", false, json!({})), state("processing", true, json!({})));
        let mut tabs = Tabs::default();
        tabs.open(Workspace::Processing, "edit");
        for (was, now) in [(&mesh, &points), (&points, &mesh)] {
            tabs.follow(was, now, true);
            assert_eq!(tabs.now(Workspace::Processing), "edit");
        }
    }

    #[test]
    fn a_comparison_opens_its_tab_but_not_when_the_scan_is_moved() {
        let with = |id: u64, placed: bool| state("inspection", true, json!({ "compare": { "id": id, "current": true, "shown": true, "look": "distance" }, "position": { "placed": placed, "undo": placed.then_some("Moved") } }));
        let mut tabs = Tabs::default();
        tabs.open(Workspace::Inspection, "features");
        tabs.follow(&with(5, false), &with(6, true), false);
        assert_eq!(tabs.now(Workspace::Inspection), "features");
        tabs.follow(&with(6, true), &with(7, true), false);
        assert_eq!(tabs.now(Workspace::Inspection), "compare");
        tabs.open(Workspace::Inspection, "features");
        tabs.follow(&state("inspection", true, json!({})), &with(5, true), false);
        assert_eq!(tabs.now(Workspace::Inspection), "compare");
    }

    #[test]
    fn scanning_opens_its_own_tab() {
        let mut tabs = Tabs::default();
        tabs.open(Workspace::Scanning, "setup");
        tabs.open(Workspace::Scanning, "mesh");
        assert_eq!(tabs.now(Workspace::Scanning), "setup");
        tabs.follow(&state("scanning", false, json!({})), &state("scanning", false, json!({ "on": true })), false);
        assert_eq!(tabs.now(Workspace::Scanning), "scan");
    }
}
