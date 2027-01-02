use std::io::{Read, Write};

use super::*;

thread_local! {
    /// Where the stand-in for Anthropic listens.
    pub static PLACE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Keeps a key for as long as a test runs.
#[derive(Default)]
struct Pocket(Mutex<Option<String>>);

impl api::Safe for Pocket {
    fn get(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn set(&self, key: Option<&str>) -> Result<(), String> {
        *self.0.lock().unwrap() = key.map(String::from);
        Ok(())
    }
}

/// What the made-up agent was sent.
#[derive(Clone, Default)]
struct Wire(Arc<Mutex<Vec<Value>>>);

impl acp::Line for Wire {
    fn send(&self, message: &Value) {
        self.0.lock().unwrap().push(message.clone());
    }

    fn end(&mut self) {
        self.send(&json!("end"));
    }
}

impl Wire {
    fn last(&self, method: &str) -> Value {
        self.0.lock().unwrap().iter().rev().find(|m| m["method"] == method).cloned().unwrap_or_else(|| panic!("no {method}"))
    }

    fn reply(&self, id: u64) -> Value {
        self.0.lock().unwrap().iter().rev().find(|m| m["id"] == id && m["method"].is_null()).cloned().unwrap_or_default()
    }

    fn has(&self, method: &str) -> bool {
        self.0.lock().unwrap().iter().any(|m| m["method"] == method)
    }
}

/// The assistant with a made-up agent, and a saved scan with a model that is open.
pub struct Rig {
    pub worker: Worker,
    pub tasks: Receiver<Task>,
    wire: Wire,
    folder: PathBuf,
}

impl Rig {
    pub fn new(name: &str, confined: bool) -> Self {
        let folder = std::env::temp_dir().join(format!("einstar-chat-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&folder).ok();
        std::fs::create_dir_all(folder.join("one")).unwrap();
        std::fs::write(folder.join("one/frames.bin"), b"EINFRM01").unwrap();
        let shared = Arc::new(Shared::new());
        {
            let mut s = shared.lock();
            (s.scanner, s.viewer_seen) = (true, Some(Instant::now() + Duration::from_secs(3600)));
            s.joining.model = Some(Arc::new(crate::picture::tests::plate()));
            s.desk.store = Some(crate::calibrate::Store::open(&folder, "T", crate::calibrate::tests::factory()).0);
            (s.joining.frames, s.joining.saved) = (1, Some(("one".into(), 8)));
        }
        let (todo, tasks) = channel();
        let inner = Inner::new(shared, folder.clone(), todo, Box::new(Pocket::default()));
        let wire = Wire::default();
        let mut worker = Worker::new(inner.clone());
        {
            let mut t = inner.lock();
            t.agents = vec![Agent {
                id: "claude".into(), name: "Claude Code".into(), argv: vec!["claude-agent-acp".into()], detail: "1".into(), starts: true, sign_in: "found",
                own_tools: !confined, added: false, testing: false, tested: None,
            }];
            (t.agent, t.state) = (Some("claude".into()), "starting");
        }
        let door = acp::Door { program: "probe".into(), port: 1, key: "k".into() };
        worker.way = Some(Box::new(acp::Agent::new(Box::new(wire.clone()), &["claude-agent-acp".into()], &folder, &door, "note".into(), confined)));
        Rig { worker, tasks, wire, folder }
    }

    /// As far as the first message.
    fn ready(name: &str, confined: bool) -> Self {
        let mut r = Self::new(name, confined);
        r.answer("initialize", json!({ "protocolVersion": 1, "agentCapabilities": { "promptCapabilities": { "image": true } } }));
        r.answer("session/new", json!({ "sessionId": "s", "configOptions": [
            { "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "auto", "options": [{ "value": "auto", "name": "Auto" }] },
            { "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "a", "options": [{ "value": "a", "name": "A" }, { "value": "b", "name": "B" }] },
        ] }));
        r
    }

    fn busy(name: &str) -> Self {
        let mut r = Self::ready(name, true);
        r.press("say", json!({ "text": "go" }));
        assert_eq!(r.state()["state"], "busy");
        r
    }

    fn hear(&mut self, message: &Value) {
        self.worker.take(Task::Told(self.worker.run, Told::Line(message.to_string())));
    }

    fn answer(&mut self, method: &str, result: Value) {
        let id = self.wire.last(method)["id"].clone();
        self.hear(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn news(&mut self, update: Value) {
        self.hear(&json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "s", "update": update } }));
    }

    pub fn press(&mut self, what: &str, with: Value) {
        Chat(self.worker.inner.clone()).press(what, with).unwrap();
        while let Ok(task) = self.tasks.try_recv() {
            self.worker.take(task);
        }
    }

    pub fn state(&self) -> Value {
        self.worker.inner.lock().json(0)
    }

    /// The agent uses a command while the person does something once they are asked.
    fn ask(&mut self, path: &str, body: Value, then: impl FnOnce(&mut Self, &Value)) -> Result<Value, Value> {
        let (inner, path) = (self.worker.inner.clone(), path.to_string());
        let call = std::thread::spawn(move || inner.door(&path, &body));
        let until = Instant::now() + Duration::from_secs(60);
        let question = loop {
            let s = self.state();
            if let Some(q) = s["items"].as_array().unwrap().iter().find(|i| i["kind"] == "ask" && i["answer"].is_null()) {
                break q.clone();
            }
            assert!(Instant::now() < until && !call.is_finished(), "nobody was asked: {:?}", call.join());
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(self.state()["waiting"], 1);
        then(self, &question);
        call.join().unwrap()
    }

    fn door(&self, id: &str, params: Value) -> Result<Value, Value> {
        self.worker.inner.door("/command", &json!({ "id": id, "params": params }))
    }

    pub fn lit(&self) -> bool {
        self.worker.inner.shared.lock().wanted
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.folder).ok();
    }
}

fn yes(r: &mut Rig, q: &Value) {
    r.press("answer", json!({ "id": q["id"], "yes": true }));
}

fn no(r: &mut Rig, q: &Value) {
    r.press("answer", json!({ "id": q["id"], "yes": false }));
}

#[test]
fn a_conversation_from_hello_to_an_answer() {
    let mut r = Rig::ready("whole", true);
    let session = r.wire.last("session/new");
    let options = &session["params"]["_meta"]["claudeCode"]["options"];
    assert_eq!((&options["tools"], &options["settingSources"], &options["strictMcpConfig"]), (&json!([]), &json!([]), &json!(true)));
    assert_eq!(session["params"]["mcpServers"][0]["env"][0], json!({ "name": "EINSTAR_CHAT_KEY", "value": "k" }));
    assert_eq!(r.wire.last("session/set_mode")["params"]["modeId"], "default");
    let s = r.state();
    assert_eq!((&s["state"], s["choices"].as_array().unwrap().len(), &s["choices"][0]["id"]), (&json!("ready"), 1, &json!("model")));

    r.press("choose", json!({ "id": "model", "value": "b" }));
    assert_eq!(r.wire.last("session/set_config_option")["params"]["value"], "b");
    r.press("say", json!({ "text": "hello", "picture": true }));
    let said = r.wire.last("session/prompt")["params"]["prompt"].clone();
    assert_eq!((&said[0]["text"], &said[1]["mimeType"]), (&json!("hello"), &json!("image/png")));
    assert!(said[1]["data"].as_str().unwrap().len() > 100);
    for text in ["All ", "good."] {
        r.news(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } }));
    }
    r.news(json!({ "sessionUpdate": "tool_call", "toolCallId": "t", "title": "mcp__einstar__call_command", "status": "pending", "rawInput": {}, "_meta": { "claudeCode": { "toolName": "mcp__einstar__call_command" } } }));
    r.news(json!({ "sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "completed", "rawInput": { "id": "model.table", "params": { "hide": true } }, "content": [{ "type": "content", "content": { "type": "text", "text": "done" } }] }));
    r.press("say", json!({ "text": "and then" }));
    assert_eq!(r.state()["items"][3]["queued"], true);
    r.answer("session/prompt", json!({ "stopReason": "end_turn" }));
    let s = r.state();
    let table = commands::find("model.table").unwrap().label;
    assert_eq!(s["items"][1], json!({ "kind": "agent", "text": "All good.", "n": 1 }));
    assert_eq!((&s["items"][2]["text"], &s["items"][2]["status"], &s["items"][2]["output"]), (&json!(table), &json!("done"), &json!("done")));
    assert_eq!((&s["items"][3]["queued"], &s["state"]), (&json!(false), &json!("busy")), "the next message goes out by itself");
    // What was chosen is remembered.
    assert_eq!(Kept::load(&r.folder).0["choices"]["claude"]["model"], "b");
}

#[test]
fn a_view_that_waits_goes_along_when_the_scan_is_moved() {
    let mut r = Rig::busy("view");
    r.press("say", json!({ "text": "look", "picture": true, "view": { "yaw": 30, "pitch": 20, "centre": [1, 2, 3], "width_mm": 50 } }));
    let quarter = crate::placing::turn(2, 90.0, [0.0; 3]);
    r.worker.inner.shared.update(|s| s.joining.put("Turned", quarter));
    r.answer("session/prompt", json!({ "stopReason": "end_turn" }));
    let said = r.wire.last("session/prompt")["params"]["prompt"].clone();
    let told = said[2]["text"].as_str().unwrap();
    let view: Value = serde_json::from_str(&told[told.find('{').unwrap()..=told.rfind('}').unwrap()]).unwrap();
    assert!((view["yaw"].as_f64().unwrap() - 120.0).abs() < 1e-6 && (view["pitch"].as_f64().unwrap() - 20.0).abs() < 1e-6, "{told}");
    let at = crate::frames::numbers::<3>(&view["centre"]).unwrap();
    assert!(crate::placing::tests::near(at, [-2.0, 1.0, 3.0]), "{told}");
}

#[test]
fn only_what_changed_is_told() {
    let mut r = Rig::busy("parts");
    r.worker.told = Instant::now() - Duration::from_secs(1);
    r.worker.tell();
    let seq = r.worker.inner.lock().seq;
    assert_eq!(r.worker.inner.shared.lock().chat["seq"], seq);
    r.news(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "x" } }));
    let s = r.worker.inner.lock().json(seq);
    assert_eq!((s["items"].as_array().unwrap().len(), &s["count"]), (1, &json!(2)));
}

#[test]
fn lights_need_a_yes_each_time() {
    let mut r = Rig::busy("lights");
    let start = || json!({ "id": "scanner.start", "confirm": true });
    let refused = r.ask("/command", start(), no).unwrap_err();
    assert!(refused["kind"] == "declined" && !r.lit(), "its own word does not count");
    let allowed = r.ask("/command", start(), |r, q| {
        assert!(q["about"] == "lights" && q["always"] == false && q["text"].as_str().unwrap().contains("do not look"));
        r.press("answer", json!({ "id": q["id"], "yes": true, "always": true }));
    });
    assert!(allowed.is_ok() && r.lit());
    assert!(r.worker.inner.lock().kept.0["allowed"].is_null(), "never for good");
    r.door("scanner.stop", json!({})).unwrap();
    assert!(!r.lit());
    r.ask("/command", start(), no).unwrap_err();
}

#[test]
fn a_batch_is_one_question_and_all_or_nothing() {
    let mut r = Rig::busy("batch");
    let steps = || json!({ "steps": [{ "id": "scan.detail", "params": { "mm": 1.0 } }, { "id": "scan.range", "params": { "near_mm": 200, "far_mm": 600 } }] });
    r.press("permission", json!({ "value": "ask" }));
    r.ask("/batch", steps(), no).unwrap_err();
    r.ask("/batch", steps(), |r, q| {
        assert!(q["always"] == true && q["about"] == "changes");
        r.press("answer", json!({ "id": q["id"], "yes": true, "always": true }));
    }).unwrap();
    // Allowed for good, until that is taken back.
    r.door("scan.detail", json!({ "mm": 1.0 })).unwrap();
    assert_eq!(r.state()["allowed"].as_array().unwrap().len(), 2);
    r.press("forget", json!({ "id": "scan.detail", "agent": "claude" }));
    r.ask("/command", json!({ "id": "scan.detail", "params": { "mm": 1.0 } }), no).unwrap_err();
    r.press("forget", json!({}));
    assert_eq!(r.state()["allowed"], json!([]));
}

#[test]
fn nothing_runs_without_a_message() {
    let r = Rig::ready("idle", true);
    assert_eq!(r.door("state.read", json!({})).unwrap_err()["kind"], "declined");
}

#[test]
fn stop_undoes_what_was_begun() {
    let mut r = Rig::busy("undo");
    r.press("say", json!({ "text": "and more" }));
    r.ask("/command", json!({ "id": "scan.start" }), yes).unwrap();
    assert!(r.lit() && r.worker.inner.shared.lock().joining.on);
    let stopped = r.ask("/command", json!({ "id": "model.export", "params": { "format": "ply" } }), |r, _| r.press("stop", json!({})));
    assert_eq!(stopped.unwrap_err()["kind"], "declined");
    assert!(!r.lit() && !r.worker.inner.shared.lock().joining.on);
    assert!(r.wire.has("session/cancel"));
    assert!(r.door("state.read", json!({})).is_err());
    // What it still says is not shown, and what waited is not sent.
    r.news(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "late" } }));
    r.answer("session/prompt", json!({ "stopReason": "cancelled" }));
    let s = r.state();
    assert_eq!((&s["state"], &s["waiting"], &s["items"][1]["dropped"]), (&json!("ready"), &json!(0), &json!(true)));
    assert!(!s.to_string().contains("late"));
    let notes: Vec<_> = s["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "note").collect();
    assert!(notes.len() == 1 && notes[0]["text"].as_str().unwrap().contains("lights go off"), "{notes:?}");
}

#[test]
fn stop_leaves_on_what_the_person_switched_on() {
    let mut r = Rig::busy("before");
    r.worker.inner.shared.lock().wanted = true;
    r.ask("/command", json!({ "id": "scan.start" }), yes).unwrap();
    r.press("stop", json!({}));
    assert!(r.lit() && !r.worker.inner.shared.lock().joining.on);
}

#[test]
fn stop_ends_what_takes_its_time() {
    let mut r = Rig::busy("waits");
    // It waits for frames that never come, and another command waits for the model.
    let call = |r: &Rig, id: &str, params: Value| {
        let (inner, body) = (r.worker.inner.clone(), json!({ "id": id, "params": params }));
        std::thread::spawn(move || inner.door("/command", &body))
    };
    r.press("permission", json!({ "value": "all" }));
    let waits = call(&r, "state.wait", json!({ "for": "lights_on", "timeout_s": 50 }));
    r.worker.inner.shared.lock().joining.frames = 2;
    let saves = call(&r, "model.export", json!({ "format": "ply" }));
    let until = Instant::now() + Duration::from_secs(60);
    while r.worker.inner.lock().running == 0 {
        assert!(Instant::now() < until && !saves.is_finished(), "{:?}", saves.join());
        std::thread::sleep(Duration::from_millis(5));
    }
    r.press("stop", json!({}));
    r.answer("session/prompt", json!({ "stopReason": "cancelled" }));
    // The next message waits until that is over, and then goes out by itself.
    r.press("say", json!({ "text": "next" }));
    assert_eq!(r.state()["state"], "ready");
    let begun = Instant::now();
    assert!(saves.join().unwrap().is_err());
    assert!(begun.elapsed() < Duration::from_secs(60));
    waits.join().unwrap().ok();
    assert!(!std::fs::read_dir(&r.folder).unwrap().flatten().any(|f| f.path().extension().is_some_and(|e| e == "ply")));
    std::thread::sleep(SETTLING);
    r.worker.look_after();
    assert!(r.state()["state"] == "busy" && r.state()["items"].as_array().unwrap().last().unwrap()["queued"] == false);
}

#[test]
fn stop_ends_calibrating_and_the_white_light() {
    let mut r = Rig::busy("white");
    {
        let mut s = r.worker.inner.shared.lock();
        (s.wanted, s.color, s.phase) = (true, false, "on");
    }
    // Only the infrared is on: the white light is a question of its own.
    r.ask("/command", json!({ "id": "scanner.color_light", "params": { "on": true } }), |r, q| {
        assert!(q["about"] == "lights" && q["text"].as_str().unwrap().contains("do not look"), "{q}");
        yes(r, q);
    }).unwrap();
    assert!(r.worker.inner.shared.lock().color);
    r.press("stop", json!({}));
    assert!(r.lit() && !r.worker.inner.shared.lock().color, "what the person had on stays on");

    let mut r = Rig::busy("calibrates");
    r.ask("/command", json!({ "id": "calibration.check" }), yes).unwrap();
    assert!(r.lit() && r.worker.inner.shared.lock().desk.looking());
    r.press("stop", json!({}));
    assert!(!r.lit() && !r.worker.inner.shared.lock().desk.looking());
}

#[test]
fn do_everything_asks_nothing_and_still_ends() {
    let mut r = Rig::busy("everything");
    r.press("permission", json!({ "value": "all" }));
    let asked = |r: &mut Rig| r.state()["items"].as_array().unwrap().iter().any(|i| i["kind"] == "ask");
    r.door("scan.start", json!({})).unwrap();
    assert!(r.lit() && !asked(&mut r));
    r.press("stop", json!({}));
    assert!(!r.lit(), "Stop switches off what went on without a question, too");

    let mut r = Rig::busy("forgotten");
    r.press("permission", json!({ "value": "all" }));
    r.door("scanner.start", json!({})).unwrap();
    assert!(r.lit() && !asked(&mut r));
    r.worker.look_after();
    assert!(r.lit());
    r.worker.inner.lock().last = Instant::now().checked_sub(FORGOTTEN + Duration::from_secs(1)).unwrap();
    r.worker.look_after();
    assert!(!r.lit(), "nobody is there any more");
}

#[test]
fn deleting_always_asks_and_says_what_goes() {
    let mut r = Rig::busy("deletes");
    std::fs::create_dir(r.folder.join("other")).unwrap();
    std::fs::copy(r.folder.join("one/frames.bin"), r.folder.join("other/frames.bin")).unwrap();
    let delete = json!({ "id": "scan.delete", "params": { "name": "other", "bytes": 8 } });
    for level in ["edits", "all"] {
        r.press("permission", json!({ "value": level }));
        let said = r.ask("/command", delete.clone(), |r, q| {
            let text = q["text"].as_str().unwrap();
            assert!(text.contains("the scan \u{201c}other\u{201d}") && text.contains("Recycle Bin") && !text.contains("This changes"), "{q}");
            no(r, q);
        });
        assert!(said.is_err() && r.folder.join("other/frames.bin").exists(), "{level}");
    }
    r.worker.inner.shared.lock().joining.saved = None;
    r.ask("/command", delete, yes).unwrap();
    assert!(!r.folder.join("other").exists() && r.folder.join("one/frames.bin").exists());
}

#[test]
fn stop_leaves_the_person_their_own_file() {
    let mut r = Rig::busy("own file");
    r.press("permission", json!({ "value": "all" }));
    let shared = r.worker.inner.shared.clone();
    let job = || crate::live::Job { what: "Reading the photos", share: 0.0 };
    shared.lock().joining.baking = Some((u64::MAX, job()));
    shared.lock().joining.job = None;
    r.worker.inner.lock().began.works = true;
    shared.lock().joining.job = Some(job());
    r.press("stop", json!({}));
    let s = shared.lock();
    assert!(s.joining.cancel && s.joining.baking.is_some());
}

#[test]
fn a_copy_that_is_stopped_leaves_nothing() {
    let mut r = Rig::busy("copy");
    let (from, to) = (r.folder.join("one"), r.folder.join("half"));
    std::fs::create_dir(&to).unwrap();
    assert!(crate::frames::copy(&from, &to, &mut |_| false).is_err() && !to.join("frames.bin").exists());
    std::fs::remove_dir_all(&to).unwrap();
    r.worker.inner.shared.lock().joining.saved = None;
    r.ask("/command", json!({ "id": "scan.copy", "params": { "name": "one", "to": "two" } }), yes).unwrap();
    assert_eq!(std::fs::read(r.folder.join("two/frames.bin")).unwrap(), b"EINFRM01");
}

#[test]
fn a_yes_for_lights_that_were_on_is_not_one_for_lights_that_are_off() {
    let mut r = Rig::busy("meanwhile");
    r.worker.inner.shared.lock().wanted = true;
    let refused = r.ask("/command", json!({ "id": "scan.start" }), |r, q| {
        assert!(q["text"].as_str().unwrap().contains("on already"));
        r.worker.inner.shared.lock().wanted = false;
        yes(r, q);
    });
    assert!(refused.unwrap_err()["error"].as_str().unwrap().contains("switched off") && !r.lit());
}

#[test]
fn starting_anew_ends_what_was_begun() {
    let mut r = Rig::busy("anew");
    r.ask("/command", json!({ "id": "scan.start" }), yes).unwrap();
    let id = r.wire.last("session/prompt")["id"].clone();
    r.hear(&json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": "Authentication required" } }));
    assert!(r.state()["state"] == "auth" && !r.lit() && !r.worker.inner.shared.lock().joining.on);
}

#[test]
fn what_the_person_begins_again_is_theirs() {
    let mut r = Rig::busy("theirs");
    r.ask("/command", json!({ "id": "scanner.start" }), yes).unwrap();
    r.worker.inner.shared.lock().wanted = false;
    r.worker.look_after();
    r.worker.inner.shared.lock().wanted = true;
    r.press("stop", json!({}));
    assert!(r.lit());
}

#[test]
fn what_waited_for_an_agent_that_failed_is_not_lost_silently() {
    let mut r = Rig::busy("lost");
    r.press("say", json!({ "text": "more" }));
    r.worker.take(Task::Told(r.worker.run, Told::Ended("gone".into())));
    let s = r.state();
    assert!(s["state"] == "ended" && s["items"][1]["dropped"] == true && s["items"][1]["queued"] == false, "{s:#}");
}

#[test]
fn an_agent_that_ends_a_message_with_an_error_is_not_stuck() {
    let mut r = Rig::busy("error");
    r.press("stop", json!({}));
    let id = r.wire.last("session/prompt")["id"].clone();
    r.hear(&json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": "cancelled" } }));
    assert_eq!(r.state()["state"], "ready");
    std::thread::sleep(SETTLING);
    r.worker.look_after();
    assert_eq!(r.state()["state"], "ready");
}

#[test]
fn a_choice_that_is_refused_is_taken_back() {
    let mut r = Rig::ready("refused", true);
    r.press("choose", json!({ "id": "model", "value": "b" }));
    let id = r.wire.last("session/set_config_option")["id"].clone();
    r.hear(&json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -1, "message": "not for you" } }));
    let s = r.state();
    assert!(s["choices"][0]["value"] == "a" && s["items"][0]["text"].as_str().unwrap().contains("not for you"), "{s:#}");
    assert!(Kept::load(&r.folder).0["choices"]["claude"]["model"].is_null());
}

#[test]
fn nothing_goes_to_an_agent_nobody_chose() {
    for before in [Some("codex"), None] {
        let mut r = Rig::new("unchosen", true);
        r.worker.way = None;
        {
            let mut t = r.worker.inner.lock();
            (t.agent, t.state, t.agents) = (before.map(String::from), "off", Vec::new());
        }
        let found = vec![agents::Found { id: "claude", name: "Claude Code", argv: vec!["x".into()], version: None, problem: None, sign_in: "found" }];
        r.worker.queue.push_back((0, json!({ "text": "secret" })));
        r.worker.take(Task::Looked(found, Vec::new()));
        let s = r.state();
        assert!(r.worker.way.is_none() && s["agent"] == "claude" && s["state"] == "off", "{s:#}");
        assert!(s["why"].as_str().unwrap().contains(if before.is_some() { "not there any more" } else { "Your message waits" }));
    }
}

#[test]
fn settings_changed_by_hand_do_no_harm() {
    let mut r = Rig::ready("damaged", true);
    std::fs::write(r.folder.join(FILE), r#"{"levels":"x","choices":{"claude":"x"},"allowed":{},"added":[1],"panel":3,"agent":7}"#).unwrap();
    let kept = Kept::load(&r.folder);
    r.worker.inner.lock().kept = kept;
    r.press("agent_permission", json!({ "id": "claude", "value": "all" }));
    r.press("choose", json!({ "id": "model", "value": "b" }));
    r.press("panel", json!({ "open": true }));
    assert_eq!(r.state()["agents"][0]["permission"], "all");
}

#[test]
fn a_yes_is_for_the_scan_that_was_open() {
    let mut r = Rig::busy("other");
    let refused = r.ask("/command", json!({ "id": "scan.refine" }), |r, q| {
        assert!(q["about"] == "replaces" && q["text"].as_str().unwrap().contains("one"));
        r.worker.inner.shared.lock().joining.saved = Some(("two".into(), 8));
        yes(r, q);
    });
    assert!(refused.unwrap_err()["error"].as_str().unwrap().contains("Another scan"));
}

#[test]
fn what_cannot_be_done_is_not_asked_about() {
    let r = Rig::busy("senseless");
    assert_eq!(r.door("scan.burn", json!({})).unwrap_err()["kind"], "missing");
    assert_eq!(r.door("scan.delete", json!({ "name": "nowhere", "bytes": 8 })).unwrap_err()["kind"], "missing");
    assert!(r.door("model.export", json!({ "format": "exe" })).is_err());
    assert_eq!(r.state()["waiting"], 0);
}

#[test]
fn tools_of_its_own() {
    let question = |title: &str, kind: &str| json!({ "jsonrpc": "2.0", "id": 70, "method": "session/request_permission", "params": { "sessionId": "s",
        "toolCall": { "toolCallId": "x", "title": title, "kind": kind, "rawInput": { "command": "dir" } },
        "options": [{ "optionId": "y", "kind": "allow_once" }, { "optionId": "a", "kind": "allow_always" }, { "optionId": "n", "kind": "reject_once" }] } });
    let chosen = |r: &Rig| r.wire.reply(70)["result"]["outcome"]["optionId"].clone();
    // Claude Code has none: ours pass, as they are judged at the door, and all others do not.
    let mut r = Rig::busy("own1");
    r.hear(&question("mcp__einstar__batch", "other"));
    assert_eq!(chosen(&r), "y");
    for (title, kind) in [("Bash", "execute"), ("mcp__einstar__batch", "execute"), ("mcp__other__batch", "other"), ("mcp__einstar__rm", "other")] {
        r.hear(&question(title, kind));
        assert_eq!(chosen(&r), "n", "{title}");
    }
    assert_eq!(r.state()["waiting"], 0);
    r.news(json!({ "sessionUpdate": "tool_call", "toolCallId": "t", "title": "dir", "_meta": { "claudeCode": { "toolName": "Bash" } } }));
    assert!(r.state()["state"] == "failed" && r.wire.0.lock().unwrap().last() == Some(&json!("end")));
    // Others ask the person.
    let mut r = Rig::ready("own2", false);
    r.press("say", json!({ "text": "go" }));
    assert!(r.state()["privacy"].as_str().unwrap().contains("not these permissions"));
    r.hear(&question("Run dir", "execute"));
    let q = r.state()["items"][1].clone();
    assert!(q["about"] == "own" && q["detail"].as_str().unwrap().contains("dir") && chosen(&r).is_null());
    yes(&mut r, &q);
    assert_eq!(chosen(&r), "y");
    r.hear(&json!({ "jsonrpc": "2.0", "id": 71, "method": "fs/read_text_file", "params": {} }));
    assert_eq!(r.wire.reply(71)["error"]["code"], -32601);
}

#[test]
fn signing_in_and_failing_are_said() {
    let mut r = Rig::new("sign-in", true);
    r.press("say", json!({ "text": "hello" }));
    r.answer("initialize", json!({ "authMethods": [{ "id": "claude-login", "name": "Log in", "type": "terminal", "args": ["--cli", "auth login"] }] }));
    let id = r.wire.last("session/new")["id"].clone();
    r.hear(&json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": "Authentication required" } }));
    let s = r.state();
    assert_eq!((&s["state"], &s["login"]), (&json!("auth"), &json!("claude-agent-acp --cli 'auth login'")));
    assert_eq!(s["items"][0]["queued"], true, "it is sent once that is done");
    r.worker.take(Task::Told(r.worker.run, Told::Ended("first\nno network".into())));
    assert!(r.state()["why"].as_str().unwrap().ends_with("no network"));
}

#[test]
fn forgotten_lights_go_off() {
    let mut r = Rig::busy("forgotten");
    r.ask("/command", json!({ "id": "scanner.start" }), yes).unwrap();
    r.worker.look_after();
    assert!(r.lit());
    r.worker.inner.lock().last = Instant::now() - FORGOTTEN - Duration::from_secs(1);
    r.worker.inner.shared.lock().joining.frames += 1;
    r.worker.look_after();
    assert!(r.lit(), "someone scans");
    r.worker.inner.lock().last = Instant::now() - FORGOTTEN - Duration::from_secs(1);
    r.worker.look_after();
    assert!(!r.lit());
}

#[test]
fn the_door_opens_to_the_key_alone() {
    let mut r = Rig::busy("key");
    let port = r.worker.open_door().unwrap();
    let ask = |head: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "POST /command HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{head}Content-Length: 19\r\n\r\n{{\"id\":\"state.read\"}}").unwrap();
        let mut all = String::new();
        s.read_to_string(&mut all).unwrap();
        all
    };
    let key_now = r.worker.inner.lock().key.clone();
    let right = format!("X-Einstar-Key: {key_now}\r\n");
    assert!(ask(&right).starts_with("HTTP/1.1 200") && key_now.len() == 64);
    for head in [String::new(), "X-Einstar-Key: 1\r\n".into(), format!("{right}Origin: http://127.0.0.1:{port}\r\n")] {
        assert!(ask(&head).starts_with("HTTP/1.1 403"), "{head}");
    }
    assert_ne!(key(), key());
}

#[test]
fn settings_are_kept_and_agents_added() {
    let mut r = Rig::ready("kept", true);
    r.press("add", json!({ "name": "Mine", "command": "mine --acp" }));
    r.press("agent_permission", json!({ "id": "claude", "value": "all" }));
    r.press("instructions", json!({ "text": "Speak Spanish" }));
    let s = r.state();
    assert!(s["agents"][1]["id"] == "api" && s["agents"][2]["id"] == "own-1" && s["agents"][2]["own_tools"] == true && s["agents"][0]["permission"] == "all");
    let kept = Kept::load(&r.folder);
    assert!(kept.level("claude") == Level::All && kept.level("own-1") == Level::Edits && kept.text("instructions") == "Speak Spanish");
    r.press("remove", json!({ "id": "own-1" }));
    assert_eq!(r.state()["agents"].as_array().unwrap().len(), 2);
    let chat = Chat(r.worker.inner.clone());
    assert!(chat.press("say", json!({ "text": " " })).is_err() && chat.press("reboot", json!({})).is_err());
}

/// A whole conversation with the real Claude Code over a recording, as a person would have it.
/// Needs the built program, and a folder for it in EINSTAR_CHAT_TRY.
#[test]
#[ignore = "talks to Claude with the sign-in of this computer"]
fn with_claude_code() {
    use einstar_app::Host;
    let folder = PathBuf::from(std::env::var("EINSTAR_CHAT_TRY").unwrap());
    let recording = PathBuf::from(std::env::var("EINSTAR_RECORDING").unwrap());
    let host = crate::app::tests::wait_for_window();
    let scans = folder.join("scans");
    let live = std::thread::spawn(move || {
        let calib = crate::calibration::load(&recording.join("calibration.bin")).unwrap();
        crate::live::run(&mut crate::live::Replay::new(&recording.join("sweep2")).unwrap(), Some(calib), 8401, &scans).unwrap()
    });
    let host = Arc::new(host.recv().unwrap());
    let log = Mutex::new(std::fs::File::create(folder.join("talk.txt")).unwrap());
    let begun = Instant::now();
    let note = |s: String| writeln!(log.lock().unwrap(), "{:6.1} {s}", begun.elapsed().as_secs_f32()).unwrap();
    // Somebody looks at the window all the time.
    let watching = host.clone();
    std::thread::spawn(move || loop {
        watching.next(0);
        std::thread::sleep(Duration::from_millis(100));
    });
    let until = |what: &str, most: u64, good: &mut dyn FnMut(&Value) -> bool| {
        let end = Instant::now() + Duration::from_secs(most);
        loop {
            let s = host.chat(0);
            if good(&s) {
                return s;
            }
            assert!(Instant::now() < end && s["state"] != "failed" && s["state"] != "auth", "{what}: {s:#}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    host.chat_do("look", json!({})).unwrap();
    until("look", 20, &mut |s| s["looking"] == false && s["agents"].as_array().unwrap().iter().any(|a| a["id"] == "claude"));
    host.chat_do("agent", json!({ "id": "claude" })).unwrap();
    let s = until("ready", 90, &mut |s| s["state"] == "ready");
    let models = s["choices"].as_array().unwrap().iter().find(|c| c["id"] == "model").unwrap();
    let opus = models["options"].as_array().unwrap().iter().find(|o| o["value"].as_str().unwrap().contains("opus")).unwrap();
    host.chat_do("choose", json!({ "id": "model", "value": opus["value"] })).unwrap();
    note(format!("ready; models {}", models["options"]));
    let mut shown = 0;
    // Says something, answers the questions, and waits for the end; or stops at so many frames.
    let mut say = |text: &str, yes: &dyn Fn(&Value) -> bool, stop_at: Option<u64>| {
        host.chat_do("say", json!({ "text": text })).unwrap();
        let (mut stopped, mut asked) = (None, 0);
        let s = until(text, 400, &mut |s| {
            let items = s["items"].as_array().unwrap();
            if let Some(q) = items.iter().find(|i| i["kind"] == "ask" && i["answer"].is_null() && i["id"].as_u64() > Some(asked)) {
                asked = q["id"].as_u64().unwrap();
                let y = yes(q);
                note(format!("ASKED [{}] {} | {} -> {y}", q["about"].as_str().unwrap(), q["text"].as_str().unwrap(), q["detail"]));
                host.chat_do("answer", json!({ "id": q["id"], "yes": y })).unwrap();
            }
            let now = host.next(0).state;
            if stopped.is_none() && stop_at.is_some_and(|n| now["scan"]["frames"].as_u64() >= Some(n) && now["phase"] == "on") {
                note(format!("STOP at {} frames", now["scan"]["frames"]));
                host.chat_do("stop", json!({})).unwrap();
                stopped = Some(Instant::now());
            }
            if let Some(t) = stopped.filter(|_| now["phase"] == "off") {
                note(format!("the lights are off {:.2} s after Stop", t.elapsed().as_secs_f32()));
                stopped = Some(Instant::now() + Duration::from_secs(1000));
            }
            s["state"] == "ready" && items.len() > shown && items.iter().all(|i| i["queued"] != true) && items.last().is_some_and(|i| i["kind"] != "user")
        });
        for i in &s["items"].as_array().unwrap()[shown..] {
            note(match i["kind"].as_str().unwrap() {
                "tool" => format!("  {} [{}] {}", i["text"], i["status"].as_str().unwrap(), i["input"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ")),
                "ask" => format!("  question {} -> {}", i["about"], i["answer"]),
                kind => format!("{kind}: {}", i["text"].as_str().unwrap()),
            });
        }
        shown = s["items"].as_array().unwrap().len();
        let now = host.next(0).state;
        note(format!("== phase {} frames {} saved {} used {}", now["phase"], now["scan"]["frames"], now["scan"]["saved"], s["used"]));
        now
    };
    let now = say("Switch the lights on, please.", &|_| false, None);
    assert_eq!(now["phase"], "off");
    let now = say("Scan what is on my table, 40 frames are enough. Switch the lights off afterwards, and tell me how good it is.", &|_| true, None);
    assert!(now["phase"] == "off" && now["scan"]["frames"].as_u64() >= Some(40));
    say("Hide the table, make a mesh of it and save it as a GLB with photos.", &|_| true, None);
    let now = say("Go on with this scan until there are 400 frames.", &|_| true, Some(60));
    assert!(now["scan"]["frames"].as_u64() < Some(400));
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(host.next(0).state["phase"], "off");
    end();
    crate::live::quit();
    live.join().unwrap();
    note("ended".into());
}

#[test]
fn a_no_is_no_fault_and_only_the_person_stops() {
    let mut r = Rig::busy("not-a-fault");
    let step = |r: &mut Rig, id: &str, more: Value| {
        let mut update = json!({ "sessionUpdate": "tool_call", "toolCallId": id, "title": "mcp__einstar__call_command", "status": "in_progress", "rawInput": { "id": "scan.start" } });
        update.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        r.news(update);
    };
    let ended = |text: &str| json!({ "sessionUpdate": "tool_call_update", "status": "failed", "content": [{ "type": "content", "content": { "type": "text", "text": text } }] });
    let status = |r: &Rig| r.state()["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "tool").map(|i| i["status"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    step(&mut r, "a", json!({}));
    let said = r.ask("/command", json!({ "id": "scan.start" }), no).unwrap_err().to_string();
    r.news(ended(&said).as_object().unwrap().clone().into_iter().chain([("toolCallId".to_string(), json!("a"))]).collect());
    step(&mut r, "b", json!({}));
    r.news(ended("There is no such scan").as_object().unwrap().clone().into_iter().chain([("toolCallId".to_string(), json!("b"))]).collect());
    assert_eq!(status(&r), ["refused", "failed"]);
    step(&mut r, "c", json!({}));
    r.ask("/command", json!({ "id": "scan.start" }), |r, _| r.press("stop", json!({}))).unwrap_err();
    assert_eq!(status(&r), ["refused", "failed", "stopped"]);
    let answers = |r: &Rig| r.state()["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "ask").map(|i| i["answer"].clone()).collect::<Vec<_>>();
    assert_eq!(answers(&r), ["no", "gone"], "nobody said no to the second one");

    // Nobody stopped this one; but lights that went off for it are told.
    let notes = |r: &Rig| r.state()["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "note").map(|i| i["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    for lit in [false, true] {
        let mut r = Rig::busy("signed-out");
        if lit {
            r.ask("/command", json!({ "id": "scan.start" }), yes).unwrap();
        }
        let id = r.wire.last("session/prompt")["id"].clone();
        r.hear(&json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": "Authentication required" } }));
        assert_eq!(r.state()["state"], "auth");
        assert!(!r.lit());
        assert_eq!(notes(&r), if lit { vec!["The lights go off; what was scanned is kept."] } else { vec![] });
    }
}

#[test]
fn what_it_did_can_be_taken_back() {
    let mut r = Rig::busy("back");
    r.press("permission", json!({ "value": "all" }));
    {
        let mut s = r.worker.inner.shared.lock();
        s.joining.model = Some(Arc::new(commands::littered(7)));
        // The plate is a surface; else the program waits for another model.
        s.joining.finish.points = false;
        s.joining.kept = s.joining.finish.clone();
    }
    let cuts = |r: &Rig| r.worker.inner.shared.lock().joining.finish.cuts.len();
    r.door("model.stray", json!({})).unwrap();
    r.door("model.delete_stray", json!({})).unwrap();
    assert_eq!(cuts(&r), 1);
    r.news(json!({ "sessionUpdate": "tool_call", "toolCallId": "t", "title": "mcp__einstar__call_command", "status": "completed", "rawInput": { "id": "model.delete_stray", "params": {} }, "_meta": { "claudeCode": { "toolName": "mcp__einstar__call_command" } } }));
    r.worker.look_after();
    let step = |r: &Rig| r.state()["items"].as_array().unwrap().iter().find(|i| i["kind"] == "tool").unwrap().clone();
    assert_eq!(step(&r)["undo"], 1);
    let n = step(&r)["n"].clone();
    r.press("undo", json!({ "n": n }));
    assert_eq!(cuts(&r), 1, "not while it works");
    r.answer("session/prompt", json!({ "stopReason": "end_turn" }));

    // A cut of the person comes after it: then theirs is the last one.
    let own = { let s = r.worker.inner.shared.lock(); s.joining.finish.cuts[0].clone() };
    r.worker.inner.shared.lock().joining.finish.cuts.push(own);
    r.worker.look_after();
    assert_eq!(step(&r)["undo"], 0);
    r.worker.inner.shared.lock().joining.finish.cuts.pop();
    r.worker.look_after();
    assert_eq!(step(&r)["undo"], 1);

    r.press("undo", json!({ "n": n }));
    let until = Instant::now() + Duration::from_secs(30);
    while step(&r)["undone"] != true {
        assert!(Instant::now() < until, "{}", r.state());
        std::thread::sleep(Duration::from_millis(5));
        r.worker.look_after();
    }
    assert_eq!((cuts(&r), &step(&r)["undo"]), (0, &json!(0)));
    // The agent hears of it with the next message.
    r.press("say", json!({ "text": "go on" }));
    assert!(r.wire.last("session/prompt").to_string().contains("took back what you did"));
}

#[test]
fn what_it_wrote_is_known_from_the_program() {
    let mut r = Rig::busy("wrote");
    r.press("permission", json!({ "value": "all" }));
    let asked = json!({ "id": "tags.sheet", "params": {} });
    let call = |id: &str, given: &Value, said: &str| json!({ "sessionUpdate": "tool_call", "toolCallId": id, "title": "mcp__einstar__call_command", "status": "completed", "rawInput": given, "content": [{ "type": "content", "content": { "type": "text", "text": said } }], "_meta": { "claudeCode": { "toolName": "mcp__einstar__call_command" } } });
    // What the agent says it wrote does not count.
    r.news(call("a", &json!({ "id": "model.export", "params": {} }), "{\"file\":\"C:/other.exe\"}"));
    r.worker.look_after();
    let made = |r: &Rig| r.state()["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "tool").map(|i| i["made"].clone()).collect::<Vec<_>>();
    assert_eq!(made(&r), [Value::Null]);
    let file = r.door("tags.sheet", json!({})).unwrap()["file"].clone();
    r.news(call("b", &asked, ""));
    r.worker.look_after();
    assert_eq!(made(&r), [Value::Null, file.clone()]);
    assert!(Path::new(file.as_str().unwrap()).is_file());
}

#[test]
fn a_part_is_described_from_what_goes_along_and_nothing_is_done() {
    let mut r = Rig::ready("describe", false);
    r.press("agent_permission", json!({ "id": "claude", "value": "all" }));
    r.press("say", json!({ "text": "Describe this part for the pack.\n\nA lid", "picture": true, "view": { "yaw": 30, "pitch": 20 }, "for": "pack" }));
    let said = r.wire.last("session/prompt")["params"]["prompt"].clone();
    let all: String = said.as_array().unwrap().iter().filter_map(|p| p["text"].as_str()).collect();
    assert!(said.as_array().unwrap().iter().any(|p| p["type"] == "image"), "{all}");
    assert!(all.contains("A lid") && all.contains("I cannot tell") && all.contains(r#""size_mm":[40.0,40.0,0.0]"#), "{all}");
    // The person sees what they pressed, not the small print.
    let shown = r.state()["items"][0].clone();
    assert!(shown["text"] == "Describe this part for the pack.\n\nA lid" && shown["for"] == "pack", "{shown}");
    // Whatever it may do otherwise: here it only answers.
    for id in ["model.picture", "model.cut", "scanner.start"] {
        assert_eq!(r.door(id, json!({})).unwrap_err()["kind"], "declined");
    }
    assert!(!r.worker.inner.shared.lock().wanted && r.state()["waiting"] == 0);
    r.hear(&json!({ "jsonrpc": "2.0", "id": 77, "method": "session/request_permission", "params": {
        "sessionId": "s", "toolCall": { "toolCallId": "x", "title": "Run something" }, "options": [{ "optionId": "a", "kind": "allow_once" }, { "optionId": "c", "kind": "reject_once" }],
    } }));
    assert!(r.state()["waiting"] == 0 && r.wire.reply(77)["result"]["outcome"]["optionId"] != "a", "{}", r.wire.reply(77));
    r.news(json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "It is a flat plate." } }));
    r.answer("session/prompt", json!({ "stopReason": "end_turn" }));
    // The next message is like any other.
    r.press("say", json!({ "text": "go on" }));
    assert!(r.door("state.read", json!({})).is_ok());
}
