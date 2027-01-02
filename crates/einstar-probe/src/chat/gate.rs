//! What an agent in the chat may do by itself and what the person is asked first. It goes by the
//! marks every command has, so a new command is judged without being named here. The agent's own
//! word counts for nothing: `confirm` is not looked at.

use serde_json::Value;

use crate::commands::{Command, Mark};

/// How much the person lets the agent do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    /// Asks before every change.
    Ask,
    /// Changes settings freely; asks before lights, files, and replacing.
    Edits,
    /// Never asks, the lights included, but for deleting. Stop and the 5 minutes without anybody hold all the same.
    All,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Ask => "ask",
            Level::Edits => "edits",
            Level::All => "all",
        }
    }

    pub fn of(name: &str) -> Option<Level> {
        [Level::Ask, Level::Edits, Level::All].into_iter().find(|l| l.name() == name)
    }
}

/// Why the person is asked. The last is the most serious.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub enum About {
    Changes,
    Files,
    Replaces,
    Lights,
}

impl About {
    pub fn name(self) -> &'static str {
        match self {
            About::Changes => "changes",
            About::Files => "files",
            About::Replaces => "replaces",
            About::Lights => "lights",
        }
    }
}

/// Switching off and stopping never wait for anybody.
const ENDS: [&str; 4] = ["scanner.stop", "scan.pause", "scan.cancel", "calibration.stop"];

/// That scans and projects go is asked about whatever the person allowed. What goes from a mesh
/// can be undone.
fn deletes(command: &Command) -> bool {
    command.id.ends_with(".delete") && command.mark == Mark::Overwrites
}

/// That others on the network can send something is asked about whatever the person allowed.
fn opens(command: &Command, params: &Value) -> bool {
    command.id == "outside.use" && command.unsure(params)
}

/// Which lights are on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lit {
    pub on: bool,
    /// The white light as well, or it comes on with the others.
    pub white: bool,
}

impl Lit {
    /// This switches nothing on that is not on already.
    fn has(self, command: &Command) -> bool {
        self.on && (self.white || ["scanner.start", "scan.start"].contains(&command.id))
    }
}

/// What the person has to say yes to before this runs.
/// `always`: the person has allowed this command for good.
pub fn asks(command: &Command, params: &Value, level: Level, always: bool) -> Option<About> {
    if level == Level::All && !deletes(command) && !opens(command, params) || command.mark == Mark::Reads || ENDS.contains(&command.id) {
        return None;
    }
    let about = match command.mark {
        // Everything is measured with it from then on.
        _ if command.id == "calibration.use" => About::Replaces,
        Mark::Lights if command.unsure(params) => About::Lights,
        // Switches a light off.
        Mark::Lights => return None,
        _ if command.unsure(params) => About::Replaces,
        Mark::Files => About::Files,
        _ => About::Changes,
    };
    let asked = match about {
        About::Lights | About::Replaces => true,
        About::Files => !always,
        About::Changes => level == Level::Ask && !always,
    };
    asked.then_some(about)
}

/// The whole question for some commands that run together, or None if nothing has to be asked.
pub struct Question {
    pub about: About,
    pub text: String,
    /// What exactly, in small print.
    pub detail: Option<String>,
    /// The commands that "always" would stand for; empty when that is not offered.
    pub always: Vec<&'static str>,
}

/// The settings as a person reads them.
fn settings(command: &Command, params: &Value) -> String {
    let takes = (command.takes)();
    let said = params.as_object().into_iter().flatten().filter(|(_, v)| !v.is_null()).map(|(name, v)| {
        let title = takes["properties"][name]["title"].as_str().map_or_else(|| name.replace('_', " "), str::to_string);
        format!("{title}: {}", super::acp::cut(&v.as_str().map_or_else(|| v.to_string(), str::to_string), 300))
    });
    said.collect::<Vec<_>>().join(", ")
}

pub fn question(who: &str, steps: &[(&'static Command, &Value)], level: Level, lit: Lit, always: &dyn Fn(&str) -> bool, scan: Option<&str>) -> Option<Question> {
    let asked: Vec<_> = steps.iter().filter_map(|(c, p)| Some((asks(c, p, level, always(c.id))?, *c))).collect();
    let about = asked.iter().map(|a| a.0).fold(None, |most: Option<About>, a| Some(most.map_or(a, |m| if a > m { a } else { m })))?;
    let names: Vec<_> = steps.iter().map(|(c, _)| format!("\u{201c}{}\u{201d}", c.label)).collect();
    let scan = scan.map_or("the scan that is open".into(), |s| format!("the scan {s}"));
    // All of it is said, the most serious first: a yes to the lights is not one to losing something.
    let some = |good: &dyn Fn(About, &Command) -> bool| asked.iter().any(|(a, c)| good(*a, c));
    let calibrates = |c: &Command| c.id == "calibration.use";
    let network = |c: &Command| c.id == "outside.use";
    let what = [
        (some(&|a, c| a == About::Lights && !lit.has(c)), "The scanner's lights go on: do not look into them.".to_string()),
        (some(&|a, _| a == About::Lights) && !some(&|a, c| a == About::Lights && !lit.has(c)), "The scanner's lights are on already.".into()),
        (some(&|a, c| a == About::Replaces && calibrates(c)), "Everything is measured with another calibration from now on.".into()),
        (some(&|a, c| a == About::Replaces && network(c)), "Anybody on the same network can then send places to the program, without a password.".into()),
        // What goes when something is deleted is said by whoever asks; it is not the open scan.
        (some(&|a, c| a == About::Replaces && !calibrates(c) && !deletes(c) && c.mark == Mark::Overwrites), format!("This changes {scan} for good.")),
        (some(&|a, c| a == About::Replaces && !calibrates(c) && !network(c) && c.mark != Mark::Overwrites), "This replaces or loses something, and there is no way back.".into()),
        (some(&|a, _| a == About::Files), "This writes to your disk.".into()),
    ];
    let what = what.into_iter().filter(|w| w.0).map(|w| w.1).collect::<Vec<_>>().join(" ");
    let detail: Vec<_> = steps.iter().map(|(c, p)| match (settings(c, p), steps.len()) {
        (s, 1) => s,
        (s, _) if s.is_empty() => c.label.into(),
        (s, _) => format!("{} ({s})", c.label),
    }).filter(|s| !s.is_empty()).collect();
    let free = about <= About::Files;
    Some(Question {
        about,
        text: format!("{who} wants to do {}. {what}", names.join(", ")).trim_end().to_string(),
        detail: (!detail.is_empty()).then(|| detail.join("\n")),
        always: if free { asked.iter().map(|a| a.1.id).collect() } else { Vec::new() },
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::commands::{find, COMMANDS};

    #[test]
    fn lights_and_replacing_always_ask_below_do_everything() {
        for c in COMMANDS {
            for level in [Level::Ask, Level::Edits] {
                // "Always allow" does not help either.
                let asked = asks(c, &json!({ "on": true }), level, true);
                match c.mark {
                    Mark::Lights => assert_eq!(asked, Some(About::Lights), "{}", c.id),
                    Mark::Overwrites => assert_eq!(asked, Some(About::Replaces), "{}", c.id),
                    _ if c.id == "calibration.use" => assert_eq!(asked, Some(About::Replaces)),
                    _ => assert_eq!(asked, None, "{}", c.id),
                }
            }
            let gone = ["scan.delete", "project.delete"].contains(&c.id).then_some(About::Replaces);
            assert_eq!(asks(c, &json!({ "on": true, "overwrite": true }), Level::All, true), gone, "{}", c.id);
        }
    }

    #[test]
    fn the_levels_differ_in_changes_and_files() {
        let asked = |id: &str, p: Value, level, always| asks(find(id).unwrap(), &p, level, always);
        let mesh = |level, always| asked("model.mesh", json!({}), level, always);
        assert_eq!((mesh(Level::Ask, false), mesh(Level::Ask, true), mesh(Level::Edits, false)), (Some(About::Changes), None, None));
        let save = |p: Value, level, always| asked("model.export", p, level, always);
        assert_eq!(save(json!({}), Level::Edits, false), Some(About::Files));
        assert_eq!(save(json!({}), Level::Edits, true), None);
        assert_eq!(save(json!({ "overwrite": true }), Level::Edits, true), Some(About::Replaces), "always is not for replacing");
        assert_eq!(save(json!({ "overwrite": true }), Level::All, false), None);
        assert_eq!(asked("scan.new", json!({ "discard_unsaved": true }), Level::Edits, false), Some(About::Replaces));
        for id in ENDS {
            assert_eq!(asked(id, json!({}), Level::Ask, false), None, "{id}");
        }
        assert_eq!(asked("scanner.color_light", json!({ "on": false }), Level::Ask, false), None);
        assert_eq!(asked("state.read", json!({}), Level::Ask, false), None);
    }

    #[test]
    fn a_question_says_what_happens() {
        let (start, table) = (find("scan.start").unwrap(), find("model.table").unwrap());
        let (none, hide) = (json!({}), json!({ "hide": true }));
        let q = question("Claude Code", &[(table, &hide), (start, &none)], Level::Edits, Lit::default(), &|_| false, None).unwrap();
        assert!(q.about == About::Lights && q.text.contains("lights go on") && q.always.is_empty(), "{}", q.text);
        assert!(q.detail.unwrap().contains("hide: true"));
        assert!(question("x", &[(table, &hide)], Level::Edits, Lit::default(), &|_| false, None).is_none());
        let q = question("x", &[(table, &hide)], Level::Ask, Lit::default(), &|_| false, None).unwrap();
        assert_eq!(q.always, ["model.table"]);
        let q = question("x", &[(find("scan.refine").unwrap(), &none)], Level::Edits, Lit::default(), &|_| true, Some("cup")).unwrap();
        assert!(q.text.contains("the scan cup for good"), "{}", q.text);
    }

    #[test]
    fn opening_the_network_is_always_asked_about() {
        let (addon, open, here) = (find("outside.use").unwrap(), json!({ "on": true, "network": true }), json!({ "on": true }));
        for level in [Level::Ask, Level::Edits, Level::All] {
            let q = question("x", &[(addon, &open)], level, Lit::default(), &|_| true, None).unwrap();
            assert!(q.text.contains("Anybody on the same network") && !q.text.contains("no way back") && q.always.is_empty(), "{}", q.text);
        }
        assert!(question("x", &[(addon, &here)], Level::Edits, Lit::default(), &|_| false, None).is_none());
        // Going back to this computer only, or off, waits for nobody.
        assert!(question("x", &[(addon, &json!({ "on": false, "network": true }))], Level::All, Lit::default(), &|_| false, None).is_none());
    }

    #[test]
    fn a_question_names_everything_that_happens() {
        let of = |id: &str| find(id).unwrap();
        let (none, new) = (json!({}), json!({ "discard_unsaved": true }));
        let all = [(of("model.export"), &none), (of("scan.new"), &new), (of("scan.refine"), &none), (of("calibration.use"), &none), (of("scan.start"), &none)];
        let q = question("x", &all, Level::Edits, Lit::default(), &|_| false, Some("cup")).unwrap();
        assert!(q.about == About::Lights && q.always.is_empty());
        let places: Vec<_> = ["lights go on", "another calibration", "the scan cup for good", "no way back", "to your disk"].iter().map(|p| q.text.find(p).unwrap_or_else(|| panic!("{p}: {}", q.text))).collect();
        assert!(places.is_sorted() && !q.text.contains("on already"), "{}", q.text);
        // Lights that are on already hide nothing either.
        let q = question("x", &all[2..], Level::Edits, Lit { on: true, white: true }, &|_| false, None).unwrap();
        assert!(q.text.contains("on already") && q.text.contains("for good") && !q.text.contains("go on:"), "{}", q.text);
    }
}
