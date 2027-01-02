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
    /// Those of them that are seen to their end.
    whole: Vec<String>,
    /// What has a line around it.
    framed: Vec<Rect>,
    /// Round marks: where, how large and in which colour.
    discs: Vec<egui::epaint::CircleShape>,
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
        let mut stage = Stage { ctx, chat: Chat::default(), wishes: Wishes::default(), page: false, size: vec2(320.0, 820.0), time: 0.0, sent: Vec::new(), texts: Vec::new(), whole: Vec::new(), framed: Vec::new(), discs: Vec::new() };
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
        self.whole.clear();
        self.framed.clear();
        self.discs.clear();
        for shape in &out.shapes {
            if let egui::Shape::Rect(r) = &shape.shape
                && r.stroke.width > 0.0
            {
                self.framed.push(r.rect);
            }
            if let egui::Shape::Circle(c) = &shape.shape {
                self.discs.push(*c);
            }
            let mut here = Vec::new();
            texts(&shape.shape, &mut here);
            self.whole.extend(here.iter().filter(|t| shape.clip_rect.contains_rect(t.1)).map(|t| t.0.clone()));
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
    assert!(!s.shows("Claude with an API key"));
    s.press("Other agents");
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
    for what in ["bright and infrared lights", "overwrites", "exports", "replaces", "Asks only before deleting"] {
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
    assert!(s.shows("Asks only before deleting scans and projects") && s.shows(WARNING), "{}", s.all());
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

fn open(scan: Value, workspace: &str) -> Status {
    Status::read(&json!({ "phase": "off", "workspace": workspace, "scan": scan }))
}

#[test]
fn good_first_questions_fit_what_is_open() {
    let size = json!({ "version": 1, "corners": 9, "triangles": 0 });
    let points = open(json!({ "start": 1, "frames": 9, "model": size }), "processing");
    let mesh = json!({ "settings": {}, "detail_mm": 1, "triangles": 9, "current": true, "shown": true });
    let meshed = open(json!({ "start": 1, "frames": 9, "model": size, "mesh": mesh }), "processing");
    let mut s = Stage::new(&base());
    assert!(s.shows("What shall we scan?") && !s.shows("Make it ready for printing"), "{}", s.all());
    s.chat.follow(&meshed);
    s.settle();
    assert!(s.shows("What is wrong with this mesh?") && !s.shows("make a mesh"), "{}", s.all());
    s.chat.follow(&points);
    s.settle();
    s.write("something else");
    s.press("Clean it up and make a mesh");
    assert_eq!(s.sent(), one("say", json!({ "text": "Clean it up and make a mesh", "picture": false })));
    assert_eq!(s.chat.draft, "something else", "what was being written stays");
    s.press("Measure the hole I am looking at");
    assert_eq!(s.sent()[0].1["picture"], true);
}

#[test]
fn what_to_begin_with_is_in_sight_in_a_low_window() {
    let size = json!({ "version": 1, "corners": 9, "triangles": 0 });
    let mut s = Stage::new(&base());
    // The card in a window of 1280 x 720.
    s.size = vec2(288.0, 440.0);
    s.chat.follow(&open(json!({ "start": 1, "frames": 9, "model": size }), "processing"));
    s.settle();
    for start in s.chat.starts {
        assert!(s.whole.iter().any(|w| w == start.0), "{}: {:?}", start.0, s.whole);
    }
    // While there is something to decide, the list stands open.
    for other in [json!({ "agent": null }), json!({ "agent": "api" }), json!({ "state": "failed", "why": "It did not start" })] {
        s.take(&with(other));
        assert!(s.shows("Agent") && s.shows("Refresh") && !s.shows("Other agents"), "{}", s.all());
    }
}

#[test]
fn what_one_said_stands_out_in_every_theme() {
    for id in ["1-bit", "1-bit-dark"] {
        let mut s = Stage::new(&talking("ready", json!([HELLO()])));
        crate::themes::wear(id, &[], None);
        s.settle();
        let (_, at) = s.texts.iter().find(|t| t.0 == "Scan the cup").unwrap().clone();
        assert!(s.framed.iter().any(|f| f.contains_rect(at) && f.height() < 80.0), "{id}: {:?}", s.framed);
        // And so does the mark above the introduction, which covers the kit's own.
        s.take(&base());
        let t = Tokens::get();
        let large: Vec<_> = s.discs.iter().filter(|d| d.radius > 15.0).collect();
        assert!(large.len() == 2 && large[0].center == large[1].center && large[0].radius == large[1].radius, "{id}: {large:?}");
        assert!(contrast_ratio(large[1].fill, t.panel) > 3.0, "{id}: {large:?}");
    }
}

#[test]
fn a_place_in_an_answer_can_be_pressed() {
    let text = "There is a gap at [the left foot](view:1, 2, 3.5, 40, 90, -10), and [no place](view:1,x).";
    let mut s = Stage::new(&base());
    s.chat.follow(&open(json!({ "start": 7, "frames": 9 }), "processing"));
    s.take(&talking("ready", json!([HELLO(), { "n": 1, "kind": "agent", "text": text }])));
    let (_, whole) = s.texts.iter().find(|t| t.0.contains("the left foot")).unwrap().clone();
    assert!(!s.shows("view:"), "{}", s.all());
    s.at(whole.left_top() + vec2(3.0, 6.0));
    assert_eq!(s.chat.go, None, "the words before it are no link");
    let mut at = whole.left_top() + vec2(3.0, 6.0);
    while s.chat.go.is_none() && at.y < whole.bottom() {
        at.x += 12.0;
        if at.x > whole.right() {
            at = pos2(whole.left() + 3.0, at.y + 8.0);
        }
        s.at(at);
    }
    assert_eq!(s.chat.go, Some(Place { at: [1.0, 2.0, 3.5], width: 40.0, from: Some([90.0, -10.0]), scan: 7 }));
}

#[test]
fn a_place_in_an_answer_goes_along_when_the_scan_is_moved() {
    let mut s = Stage::new(&base());
    let quarter = json!([0, 1, 0, 0, -1, 0, 0, 0, 0, 0, 1, 0, 100, 0, 0, 1]);
    let still = json!([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
    s.chat.follow(&open(json!({ "start": 7, "frames": 9, "position": { "place": still } }), "processing"));
    s.take(&talking("ready", json!([HELLO(), { "n": 1, "kind": "agent", "text": "[here](view:1,2,3.5,40,30,-10)" }])));
    s.chat.follow(&open(json!({ "start": 7, "frames": 9, "position": { "place": quarter, "placed": true } }), "processing"));
    let (_, whole) = s.texts.iter().find(|t| t.0.contains("here")).unwrap().clone();
    s.at(whole.left_top() + vec2(3.0, 6.0));
    let go = s.chat.go.unwrap();
    assert!((go.at, go.width, go.scan) == ([98.0, 1.0, 3.5], 40.0, 7), "{go:?}");
    assert!(go.from.is_some_and(|f| (f[0] - 120.0).abs() < 1e-9 && (f[1] + 10.0).abs() < 1e-9), "{go:?}");
}

#[test]
fn a_step_can_be_taken_back() {
    let step = |undo: u64, undone: bool| json!([HELLO(), { "n": 1, "kind": "tool", "text": "Delete Small Pieces", "status": "done", "input": null, "output": "", "undo": undo, "undone": undone }]);
    let mut s = Stage::new(&talking("busy", step(1, false)));
    assert!(!s.shows("Undo"), "not while it works: {}", s.all());
    s.take(&talking("ready", step(1, false)));
    s.press("Undo");
    assert_eq!(s.sent(), one("undo", json!({ "n": 1 })));
    s.take(&talking("ready", step(0, true)));
    assert!(!s.shows("Undo") && s.shows("Taken back"), "{}", s.all());
}

#[test]
fn the_introduction_begins_at_its_top() {
    let mut s = Stage::new(&base());
    s.size.y = 250.0;
    s.settle();
    assert!(s.shows("Other agents") && !s.shows("This conversation goes to"), "the agents come first: {}", s.all());
    // What is said after that stands at its end.
    let long: String = (0..80).map(|n| format!("Line {n}\n\n")).collect();
    s.take(&talking("busy", json!([HELLO(), { "n": 1, "kind": "agent", "text": long }])));
    assert!(s.shows("Line 79") && s.shows("Say what comes next"), "{}", s.all());
}

#[test]
fn what_a_step_wrote_can_be_shown() {
    let step = json!({ "n": 1, "kind": "tool", "text": "Save Model", "status": "done", "input": null, "output": "", "made": "C:/scans/cup.stl" });
    let mut s = Stage::new(&talking("ready", json!([HELLO(), step])));
    s.press("Show");
    assert_eq!(s.chat.show, Some("C:/scans/cup.stl".into()));
}

#[test]
fn a_table_is_not_cut_in_a_narrow_panel() {
    let text = "| Hole | Diameter | What to do |\n|---|---|---|\n| left | 8.02 mm | nothing, it is as it should be |\n| right | 7.1 mm | scan it once more from the other side |\n\n- one long point of a list that needs more than a line here\n\n```\na long line of code that is wider than the whole panel is\n```";
    for width in [240.0, 320.0, 600.0] {
        let mut s = Stage::new(&base());
        s.size.x = width;
        s.take(&talking("ready", json!([HELLO(), { "n": 1, "kind": "agent", "text": text }])));
        assert!(s.shows("8.02 mm") && s.shows("other side"), "{}", s.all());
        for (text, place) in &s.texts {
            assert!(place.right() <= width + 0.5, "{text:?} ends at {} of {width}", place.right());
        }
    }
}

#[test]
fn the_agent_writes_what_a_part_is_for_its_pack() {
    let user = |n: u64, queued: bool| json!({ "n": n, "kind": "user", "text": "Describe this part for the pack.", "picture": true, "queued": queued, "for": "pack" });
    let answer = json!({ "n": 1, "kind": "agent", "text": "It holds a phone: [the pins](view:1,2,3) fit it." });
    let mut s = Stage::new(&talking("ready", json!([])));
    s.chat.packs = true;
    s.chat.model = true;
    assert!(s.chat.help() == Help::Ready("Claude Code".into(), false));
    let mut sent = Vec::new();
    let mut tell = |what: &str, with: Value| { sent.push((what.to_string(), with)); true };
    s.chat.describe("glue bar", &mut tell);
    assert!(s.chat.help() == Help::Works);
    assert!(sent[0].0 == "say" && sent[0].1["for"] == "pack" && sent[0].1["picture"] == true && sent[0].1["text"].as_str().unwrap().ends_with("glue bar"), "{sent:?}");
    // It waits, is being answered, and is done.
    for (state, items) in [("ready", json!([user(0, true)])), ("busy", json!([user(0, false)])), ("busy", json!([user(0, false), answer]))] {
        s.chat.take(&talking(state, items));
        assert!(s.chat.described.is_none() && s.chat.help() == Help::Works);
    }
    let mut done = talking("ready", json!([user(0, false), answer]));
    done["packs"] = json!(true);
    s.take(&done);
    assert_eq!(s.chat.described.take(), Some(Ok("It holds a phone: the pins fit it.".into())));
    // After some back and forth in the panel the newest answer can go there, too.
    done["items"] = json!([user(0, false), answer, { "n": 2, "kind": "user", "text": "It is a charger" }, { "n": 3, "kind": "agent", "text": "It charges a phone." }]);
    done["count"] = json!(4);
    s.take(&done);
    s.press("Use It for the Pack");
    assert_eq!(s.chat.to_pack.take().as_deref(), Some("It charges a phone."));
    // One that was stopped is not offered, but the one before it still is.
    done["items"] = json!([{ "n": 4, "kind": "user", "text": "Describe it again", "for": "pack" }, { "n": 5, "kind": "agent", "text": "It ch" }, { "n": 6, "kind": "note", "text": "Stopped." }]);
    done["count"] = json!(7);
    s.take(&done);
    s.press("Use It for the Pack");
    assert_eq!(s.chat.to_pack.as_deref(), Some("It charges a phone."));
}

#[test]
fn why_no_agent_can_describe_a_part_is_said() {
    let help = |v: Value| Stage::new(&with(v)).chat.help();
    let no = |h: Help, says: &str| assert!(matches!(&h, Help::No(why) if why.contains(says)), "{h:?}");
    no(help(json!({ "agent": null, "default": null })), "Choose an agent in the Assistant panel first");
    // The program proposes one, but the person did not choose it.
    no(help(json!({ "default": null })), "Choose an agent");
    no(help(json!({ "state": "busy" })), "busy");
    no(help(json!({ "state": "auth", "why": "Not signed in" })), "not ready");
    // One that was used before is started by it.
    assert!(help(json!({})) == Help::Ready("Claude Code".into(), false));
    // It says so when nothing comes, and hears nothing after Stop.
    let asks = json!([{ "n": 0, "kind": "user", "text": "Describe", "for": "pack" }, { "n": 1, "kind": "note", "text": "Overloaded.", "error": true }]);
    let mut s = Stage::new(&talking("ready", json!([])));
    s.chat.describe("", &mut |_, _| true);
    s.chat.take(&talking("ready", asks.clone()));
    assert_eq!(s.chat.described.take(), Some(Err("Overloaded.".into())));
    let mut s = Stage::new(&talking("ready", json!([])));
    s.chat.describe("", &mut |_, _| true);
    let mut stopped = false;
    s.chat.leave_description(&mut |what, _| { stopped = what == "stop"; true });
    s.chat.take(&talking("ready", asks));
    assert!(stopped && s.chat.described.is_none());
}
