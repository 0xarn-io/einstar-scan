//! The assistant's card in each of its states: what stands there and what a press sends. Drawn
//! without a graphics card.

use super::*;

/// A card of the usual width, and what it sent.
struct Stage {
    ctx: egui::Context,
    chat: Chat,
    wishes: Wishes,
    /// The card, or its page in Preferences.
    page: bool,
    size: egui::Vec2,
    time: f64,
    sent: Vec<(String, Value)>,
    /// Each text that is drawn, and where.
    texts: Vec<(String, Rect)>,
}

fn base() -> Value {
    json!({
        "seq": 1, "talk": 1, "state": "off", "why": null, "looking": false, "agent": "claude", "default": "claude", "login": null, "logins": [], "choices": [],
        "agents": [
            { "id": "claude", "name": "Claude Code", "detail": "0.119.0", "starts": true, "login": "found", "own_tools": false, "permission": null, "added": false, "testing": false, "tested": null },
            { "id": "api", "name": "Claude with an API key", "detail": "No key is set", "starts": true, "login": "none", "own_tools": false, "permission": null, "added": false, "testing": false, "tested": null },
        ],
        "missing": [{ "id": "codex", "name": "Codex", "install": "npm install -g codex-acp" }],
        "permission": "edits", "allowed": [], "instructions": "", "privacy": "This conversation goes to Claude Code under your own account.", "queue": true, "used": null,
        "panel": { "open": true, "width": 320 }, "count": 0, "items": [],
    })
}

fn with(changes: Value) -> Value {
    let mut v = base();
    for (key, value) in changes.as_object().unwrap() {
        v[key] = value.clone();
    }
    v
}

fn texts(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
        egui::Shape::Vec(all) => all.iter().for_each(|s| texts(s, out)),
        _ => {}
    }
}

impl Stage {
    fn new(state: &Value) -> Self {
        let ctx = egui::Context::default();
        crate::look::install();
        crate::look::fonts(&ctx);
        let mut stage = Stage { ctx, chat: Chat::default(), wishes: Wishes::default(), page: false, size: vec2(320.0, 820.0), time: 0.0, sent: Vec::new(), texts: Vec::new() };
        stage.take(state);
        stage
    }

    fn page(state: &Value) -> Self {
        let mut stage = Self::new(state);
        (stage.page, stage.size) = (true, vec2(700.0, 3000.0));
        stage.settle();
        stage
    }

    fn take(&mut self, state: &Value) {
        self.chat.take(state);
        self.settle();
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.1;
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), self.size)), time: Some(self.time), events, ..Default::default() };
        let Stage { ctx, chat, wishes, page, sent, .. } = self;
        let mut tell = |what: &str, with: Value| {
            sent.push((what.into(), with));
            true
        };
        let out = ctx.run_ui(input, |ui| {
            if *page {
                chat.settings(ui, wishes, &mut tell);
            } else {
                chat.keys(&ui.ctx().clone(), true, &mut tell);
                chat.panel(ui, &mut tell);
            }
        });
        self.texts.clear();
        for shape in &out.shapes {
            let mut here = Vec::new();
            texts(&shape.shape, &mut here);
            // What is scrolled away is not there.
            self.texts.extend(here.into_iter().filter(|t| shape.clip_rect.intersects(t.1)));
        }
    }

    /// Long enough that a question counts as read.
    fn settle(&mut self) {
        (0..12).for_each(|_| self.frame(Vec::new()));
    }

    fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|t| t.0.contains(text))
    }

    fn all(&self) -> String {
        self.texts.iter().map(|t| t.0.as_str()).collect::<Vec<_>>().join(" | ")
    }

    fn at(&mut self, place: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton { pos: place, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.frame(vec![egui::Event::PointerMoved(place)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.frame(Vec::new());
    }

    /// Presses what has this written on it.
    fn press(&mut self, text: &str) {
        let Some(place) = self.texts.iter().rev().find(|t| t.0 == text).map(|t| t.1.center()) else { panic!("no {text:?} in {}", self.all()) };
        self.at(place);
    }

    fn sent(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.sent).into_iter().filter(|s| s.0 != "look").collect()
    }

    fn write(&mut self, text: &str) {
        self.ctx.memory_mut(|m| m.request_focus(input_id()));
        self.frame(Vec::new());
        self.frame(vec![egui::Event::Text(text.into())]);
        self.frame(Vec::new());
    }

    fn wheel(&mut self, by: f32) {
        let place = pos2(150.0, (self.size.y - self.chat.foot) * 0.7);
        self.frame(vec![egui::Event::PointerMoved(place), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, by), modifiers: Modifiers::NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown }]);
        self.settle();
    }

    fn key(&mut self, key: Key) {
        self.frame(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        self.frame(Vec::new());
    }
}

fn one(what: &str, with: Value) -> Vec<(String, Value)> {
    vec![(what.into(), with)]
}

fn talking(state: &str, items: Value) -> Value {
    with(json!({ "state": state, "count": items.as_array().unwrap().len(), "items": items }))
}

fn question(about: &str, always: bool) -> Value {
    json!({ "n": 1, "kind": "ask", "id": 7, "text": "Claude Code wants to do “Scan”.", "detail": "frames: 40", "about": about, "always": always, "answer": null })
}

const HELLO: fn() -> Value = || json!({ "n": 0, "kind": "user", "text": "Scan the cup", "picture": false, "queued": false });

#[test]
fn no_agent_was_found() {
    let only_key = json!([base()["agents"][1]]);
    let mut s = Stage::new(&with(json!({ "agents": only_key, "agent": "api", "default": null, "looking": true, "missing": [] })));
    assert!(s.shows("Looking for agents on this computer") && !s.shows("No agent was found"), "{}", s.all());
    s.take(&with(json!({ "agents": only_key, "agent": "api", "default": null })));
    assert!(s.shows("No agent was found on this computer") && s.shows("npm install -g codex-acp"), "how to get one stands there: {}", s.all());
    s.press("Refresh");
    assert_eq!(s.sent.last().unwrap().0, "look");
}

#[test]
fn says_where_things_go_before_anything_is_sent() {
    let mut s = Stage::new(&base());
    assert!(s.shows("This conversation goes to Claude Code") && s.shows("Not connected"), "{}", s.all());
    assert!(s.sent().is_empty(), "opening the card starts nobody");
    s.press("Claude with an API key");
    assert_eq!(s.sent(), one("agent", json!({ "id": "api" })));
    s.press("Connect");
    assert_eq!(s.sent(), one("start", json!({})));
    s.write("Scan the cup");
    s.key(Key::Enter);
    assert_eq!(s.sent(), one("say", json!({ "text": "Scan the cup", "picture": false })), "the first message starts the agent, without a picture nobody asked for");
}

#[test]
fn another_agent_asks_before_the_conversation_goes() {
    let mut s = Stage::new(&talking("ready", json!([HELLO()])));
    s.press("Claude Code");
    s.press("Claude with an API key");
    assert!(s.sent().is_empty() && s.shows("This conversation goes away."), "{}", s.all());
    s.press("Keep it");
    assert!(s.sent().is_empty() && !s.shows("This conversation goes away."));
    s.chat.clearing = Some(None);
    s.settle();
    s.press("New conversation");
    assert_eq!(s.sent(), one("new", json!({})));
}

#[test]
fn a_model_can_be_chosen() {
    let models = json!([{ "id": "model", "name": "Model", "value": "opus", "options": [{ "value": "opus", "name": "Opus 5.6", "about": "" }, { "value": "haiku", "name": "Haiku 5.5", "about": "" }] }]);
    let mut s = Stage::new(&with(json!({ "state": "ready", "choices": models })));
    s.press("Opus 5.6");
    s.press("Haiku 5.5");
    assert_eq!(s.sent(), one("choose", json!({ "id": "model", "value": "haiku" })));
    let fast = json!([{ "id": "fast", "name": "Fast mode", "value": "off", "options": [{ "value": "off", "name": "Off", "about": "" }, { "value": "on", "name": "On", "about": "" }] }]);
    let s = Stage::new(&with(json!({ "state": "ready", "choices": fast })));
    assert!(s.shows("Fast mode: Off"), "{}", s.all());
}

/// What Claude Code lets one choose.
fn four_choices(fast: &str) -> Value {
    let on_off = json!([{ "value": "off", "name": "Off", "about": "" }, { "value": "on", "name": "On", "about": "" }]);
    json!([
        { "id": "model", "name": "Model", "value": "default", "options": [{ "value": "default", "name": "Default (recommended)", "about": "" }, { "value": "opus", "name": "Opus 5.6 with a long context", "about": "" }] },
        { "id": "effort", "name": "Effort", "value": "default", "options": [{ "value": "default", "name": "Default", "about": "" }, { "value": "high", "name": "High", "about": "" }] },
        { "id": "fast", "name": "Fast mode", "value": fast, "options": on_off },
        { "id": "ultra", "name": "Ultracode", "value": "off", "options": on_off }
    ])
}

/// One row, however many there are; what is on can be read without opening anything.
#[test]
fn many_choices_take_one_row() {
    let mut s = Stage::new(&with(json!({ "state": "ready", "choices": four_choices("off") })));
    let top = |s: &Stage, text: &str| s.texts.iter().find(|t| t.0 == text).unwrap_or_else(|| panic!("no {text} in {}", s.all())).1.center().y;
    let row = ["Model", "Effort", "More"].map(|text| top(&s, text));
    assert!(row.iter().all(|y| (y - row[0]).abs() < 3.0) && !s.shows("Ultracode"), "{row:?}");
    s.press("More");
    assert!(s.shows("Fast mode") && s.shows("Ultracode"), "{}", s.all());
    s.press("On");
    assert_eq!(s.sent(), one("choose", json!({ "id": "ultra", "value": "on" })), "the last On in the menu");
    let s = Stage::new(&with(json!({ "state": "ready", "choices": four_choices("on") })));
    assert!(s.shows("Fast mode") && !s.shows("More"), "{}", s.all());
}

#[test]
fn a_question_is_answered_in_the_card() {
    for (pressed, with) in [("Yes", json!({ "id": 7, "yes": true, "always": false })), ("No", json!({ "id": 7, "yes": false, "always": false }))] {
        let mut s = Stage::new(&talking("busy", json!([HELLO(), question("lights", false)])));
        assert!(s.shows("Waiting for you") && s.shows("The scanner's lights go on") && s.shows("frames: 40") && !s.shows("Yes, always"), "{}", s.all());
        s.press(pressed);
        assert_eq!(s.sent(), one("answer", with));
        assert!(s.shows(if pressed == "Yes" { "You said yes" } else { "You said no" }), "{}", s.all());
    }
    let mut s = Stage::new(&talking("busy", json!([HELLO(), question("changes", true)])));
    s.press("Yes, always");
    assert_eq!(s.sent(), one("answer", json!({ "id": 7, "yes": true, "always": true })));
}

/// The box does not promise a picture when there is nothing to take one of.
#[test]
fn the_view_is_attached_only_with_a_model() {
    let mut s = Stage::new(&talking("ready", json!([HELLO()])));
    for (model, ticked) in [(false, false), (true, true), (false, true)] {
        s.chat.model = model;
        s.settle();
        if !(ticked && !model) {
            s.press("Attach view");
        }
        assert_eq!(s.chat.picture, ticked, "with a model: {model}");
    }
    s.press("Attach view");
    assert!(s.chat.picture, "the tick waits for the next model");
}

/// What the person refused or stopped did not go wrong, and is not shown as if it had.
#[test]
fn a_step_the_person_ended_is_no_failure() {
    for (status, shows) in [("refused", "Not done"), ("stopped", "Stopped"), ("failed", "Did not work")] {
        let s = Stage::new(&talking("ready", json!([HELLO(), { "n": 1, "kind": "tool", "text": "Start", "status": status, "input": null, "output": null }])));
        assert!(s.shows(shows) && (status == "failed") == s.shows("Did not work"), "{}", s.all());
    }
}

#[test]
fn a_question_nobody_can_have_read_takes_no_yes() {
    let mut s = Stage::new(&talking("busy", json!([HELLO()])));
    s.chat.take(&talking("busy", json!([HELLO(), question("lights", false)])));
    s.frame(Vec::new());
    s.press("Yes");
    assert!(s.sent().is_empty(), "a second click on something before is no yes");
}

/// With little room, both its beginning and its end must have been on the screen.
#[test]
fn a_question_in_a_low_card_is_read_from_its_beginning() {
    let (talk, asks) = (talking("busy", json!([HELLO()])), talking("busy", json!([HELLO(), question("lights", false)])));
    let mut s = Stage::new(&talk);
    s.size.y = 200.0;
    s.settle();
    s.take(&asks);
    s.settle();
    assert!(!s.chat.standing[&7].begun && s.shows("Scroll to read all of it first"), "only its end is there: {}", s.all());
    s.press("Yes");
    assert!(s.sent().is_empty());
    s.wheel(300.0);
    s.wheel(-300.0);
    s.settle();
    assert!(s.chat.standing[&7].begun && s.chat.standing[&7].whole);
    s.press("Yes");
    assert_eq!(s.sent(), one("answer", json!({ "id": 7, "yes": true, "always": false })));
}

#[test]
fn says_where_it_goes_before_a_conversation_goes_on() {
    for (state, shown) in [("off", true), ("ended", true), ("failed", true), ("ready", false)] {
        let s = Stage::new(&talking(state, json!([HELLO()])));
        assert_eq!(s.shows("This conversation goes to Claude Code"), shown, "{state}: {}", s.all());
    }
}

/// Whoever leaves the box with Esc and types on must not start a scan with the next space.
#[test]
fn typing_on_beside_the_box_is_not_for_the_window() {
    let mut s = Stage::new(&talking("ready", json!([HELLO()])));
    assert!(!s.chat.touched);
    s.write("hide the");
    s.key(Key::Escape);
    assert!(s.chat.touched && !s.ctx.memory(|m| m.has_focus(input_id())));
    let ctx = egui::Context::default();
    let mut c = Chat::default();
    c.toggle(&ctx, &mut |_, _| true);
    assert!(c.open && c.touched);
}

#[test]
fn usual_permissions_are_also_those_of_single_agents() {
    let mut v = with(json!({ "permission": "all", "allowed": [{ "id": "model.mesh", "name": "Make mesh", "agent": "claude" }] }));
    v["agents"][0]["permission"] = json!("all");
    let s = Stage::new(&v);
    let wanted = [("permission", json!({ "value": "edits" })), ("agent_permission", json!({ "id": "claude", "value": null })), ("forget", json!({}))];
    assert_eq!(s.chat.usual_permissions(), wanted.map(|(what, with)| (what.to_string(), with)));
}

#[test]
fn a_question_comes_into_sight() {
    let long: String = (0..80).map(|n| format!("Line {n}\n\n")).collect();
    let said = json!({ "n": 1, "kind": "agent", "text": long });
    let mut s = Stage::new(&talking("busy", json!([HELLO(), said])));
    // Read further up.
    (0..6).for_each(|_| s.wheel(300.0));
    s.settle();
    assert!(!s.shows("Line 79"), "{}", s.all());
    let mut ask = question("lights", false);
    ask["n"] = json!(2);
    s.take(&talking("busy", json!([HELLO(), said, ask])));
    s.settle();
    assert!(s.shows("The scanner's lights go on"), "{}", s.all());
}

#[test]
fn stop_is_there_while_it_works() {
    let step = json!({ "n": 1, "kind": "tool", "text": "Wait for 40 frames", "status": "running", "input": null, "output": null });
    let mut s = Stage::new(&talking("busy", json!([HELLO(), step])));
    assert!(s.shows("Working…") && s.shows("Wait for 40 frames"), "{}", s.all());
    // The round button at the lower right, with nothing written on it.
    let foot = s.size.y - s.chat.foot;
    let button = Tokens::get().control_height;
    s.at(pos2(s.size.x - button, foot + button));
    assert_eq!(s.sent(), one("stop", json!({})), "{}", s.all());
    s.write("and then");
    s.key(Key::Escape);
    assert_eq!(s.sent(), one("stop", json!({})));
    // Also after a press beside the box, and while a question waits in a low card.
    s.at(pos2(150.0, 300.0));
    s.ctx.memory_mut(|m| m.surrender_focus(input_id()));
    s.key(Key::Escape);
    assert_eq!(s.sent(), one("stop", json!({})));
    let mut low = Stage::new(&talking("busy", json!([HELLO(), step, question("lights", false)])));
    low.size.y = 220.0;
    low.settle();
    low.at(pos2(low.size.x - button, low.size.y - low.chat.foot + button));
    assert_eq!(low.sent(), one("stop", json!({})), "{}", low.all());
    s.ctx.memory_mut(|m| m.request_focus(input_id()));
    // What is written while it works waits.
    s.key(Key::Enter);
    assert_eq!(s.sent(), one("say", json!({ "text": "and then", "picture": false })));
    let dropped = json!({ "n": 2, "kind": "user", "text": "and then", "dropped": true });
    let note = json!({ "n": 3, "kind": "note", "text": "Stopped. The lights go off; what was scanned is kept.", "error": false });
    s.take(&talking("ready", json!([HELLO(), step, dropped, note])));
    assert!(s.shows("Stopped. The lights go off") && s.shows("Not sent") && s.shows("Ready"), "{}", s.all());
}

#[test]
fn an_agent_that_fails_says_why() {
    for (state, badge) in [("failed", "No connection"), ("ended", "Stopped")] {
        let mut s = Stage::new(&with(json!({ "state": state, "why": "The agent reported a problem: out of cheese" })));
        assert!(s.shows("out of cheese") && s.shows(badge), "{}", s.all());
        s.press("Try again");
        assert_eq!(s.sent(), one("start", json!({})));
    }
    let mut s = Stage::new(&with(json!({ "state": "auth", "why": "Claude Code is not signed in.", "login": "claude /login", "logins": [{ "id": "l", "name": "Claude", "command": "claude /login" }] })));
    assert!(s.shows("Sign-in needed") && s.shows("claude /login"), "{}", s.all());
    s.press("I have signed in");
    assert_eq!(s.sent(), one("start", json!({})));
}

#[test]
fn a_key_that_is_missing_is_asked_for_in_preferences() {
    let state = with(json!({ "state": "auth", "agent": "api", "why": "No API key is set." }));
    let mut s = Stage::new(&state);
    assert!(s.shows("No API key is set."), "{}", s.all());
    s.press("Set the key…");
    assert!(s.chat.wants && s.sent().is_empty());
    let mut s = Stage::page(&state);
    s.ctx.memory_mut(|m| m.request_focus(key_id()));
    s.frame(Vec::new());
    s.frame(vec![egui::Event::Text("sk-ant-not-a-key".into())]);
    s.frame(Vec::new());
    assert!(!s.shows("sk-ant-not"), "it is never readable: {}", s.all());
    s.press("Set");
    assert_eq!(s.sent(), one("key", json!({ "value": "sk-ant-not-a-key" })));
    assert!(s.chat.key.is_empty());
    let menu = key_id().with("sc_text_menu_clip");
    s.ctx.data_mut(|d| d.insert_temp(menu, Some("sk-ant-not-a-key".to_string())));
    forget_key(&s.ctx, &mut s.chat.key);
    assert!(s.ctx.data(|d| d.get_temp::<Option<String>>(menu)).is_none(), "nor in what its right-click menu would paste");
    let mut set = state.clone();
    set["agents"][1]["login"] = json!("key");
    s.take(&set);
    assert!(s.shows("a key is set"), "{}", s.all());
    s.press("Remove the key");
    assert_eq!(s.sent(), one("key", json!({ "value": null })));
}

#[test]
fn do_everything_never_goes_without_its_warning() {
    let mut s = Stage::new(&talking("ready", json!([])));
    assert!(!s.shows("bright and infrared"));
    s.press("Make edits");
    assert!(s.shows(WARNED), "before it is chosen: {}", s.all());
    s.press("Do everything");
    assert_eq!(s.sent(), one("permission", json!({ "value": "all" })));
    s.take(&with(json!({ "permission": "all" })));
    for what in ["bright and infrared lights", "overwrite, export and replace"] {
        assert!(s.shows(what), "{}", s.all());
    }
    s.take(&with(json!({ "permission": "all", "count": 1, "items": [HELLO()] })));
    assert!(s.shows(WARNED), "{}", s.all());
    for what in ["bright and infrared lights", "overwrites", "exports", "replaces"] {
        assert!(WARNED.contains(what));
    }
    // Its own level goes before the general one.
    let mut own = base();
    own["agents"][0]["permission"] = json!("all");
    s.take(&own);
    assert!(s.shows("bright and infrared lights"));
    s.press("Do everything");
    s.press("Ask first");
    assert_eq!(s.sent(), one("agent_permission", json!({ "id": "claude", "value": "ask" })));
    let mut s = Stage::page(&base());
    assert!(s.shows("Never asks") && s.shows(WARNING), "{}", s.all());
    s.press("Same as above");
    assert!(s.shows(WARNED), "{}", s.all());
    s.press("Same as above");
    s.sent();
    s.press("Do everything");
    assert_eq!(s.sent(), one("permission", json!({ "value": "all" })));
    s.take(&with(json!({ "permission": "all" })));
    assert!(s.shows(WARNING), "{}", s.all());
}

#[test]
fn the_agent_starts_with_the_program_only_when_wished_for() {
    let mut log = Vec::new();
    let mut tell = |what: &str, _: Value| { log.push(what.to_string()); true };
    let (mut c, connect) = (Chat::default(), Wishes { connect: true, ..Default::default() });
    c.take(&base());
    c.begin(&mut tell);
    let fresh = || Chat { wishes: connect, ..Default::default() };
    // First it must be known who is there.
    c = fresh();
    c.take(&with(json!({ "missing": [], "agents": [base()["agents"][1]] })));
    c.begin(&mut tell);
    c.take(&base());
    c.begin(&mut tell);
    c.begin(&mut tell);
    // The one used last is gone, and another is only offered.
    c = fresh();
    c.take(&with(json!({ "default": "codex" })));
    c.begin(&mut tell);
    // Nobody is signed in there.
    c = fresh();
    c.take(&with(json!({ "agent": "api", "default": "api" })));
    c.begin(&mut tell);
    assert_eq!(log, ["look", "start", "look", "look"]);
}

#[test]
fn wishes_are_kept() {
    let (mut w, set) = (Wishes::default(), Wishes { button: false, connect: true, folded: false });
    w.read(&set.write());
    assert_eq!(w, set);
    w.read(&json!({ "connect": "x" }));
    assert_eq!(w, set);
}
