//! The way through the API, against a small stand-in for Anthropic. No real key is used.

use std::io::{BufRead, Read, Write};

use super::tests::{Rig, PLACE};
use super::*;

/// What a key looks like; it opens nothing.
const KEY: &str = "sk-ant-not-a-real-key-000000";

/// The heads and bodies of the requests that came.
type Heard = Arc<Mutex<Vec<(String, Value)>>>;

/// Answers each message with the next of these: an error with its status, or a stream.
fn anthropic(replies: Vec<(u16, String)>) -> Heard {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    PLACE.set(Some(format!("http://{}", listener.local_addr().unwrap())));
    let (heard, replies) = (Heard::default(), Arc::new(Mutex::new(VecDeque::from(replies))));
    let all = heard.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (heard, replies) = (all.clone(), replies.clone());
            std::thread::spawn(move || {
                let mut input = BufReader::new(stream.try_clone().unwrap());
                let (mut head, mut long) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    if input.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        long = n.trim().parse().unwrap();
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                    head += &line;
                }
                let mut body = vec![0; long];
                input.read_exact(&mut body).unwrap();
                let models = head.starts_with("GET /v1/models");
                heard.lock().unwrap().push((head.clone(), serde_json::from_slice(&body).unwrap_or_default()));
                let good = head.to_lowercase().contains(&format!("bearer {KEY}"));
                let (status, kind, text) = if !good {
                    (401, "application/json", failure("authentication_error", "invalid x-api-key"))
                } else if models {
                    let model = |id: &str, name: &str| json!({ "type": "model", "id": id, "display_name": name, "created_at": "2026-01-01T00:00:00Z", "deprecated_at": null, "retires_at": null, "lifecycle": "active", "line": "opus", "max_input_tokens": 1000000, "max_tokens": 128000, "capabilities": null });
                    (200, "application/json", json!({ "data": [model("claude-sonnet-5-6", "Claude Sonnet 5.6"), model("claude-opus-5-6", "Claude Opus 5.6")], "has_more": false, "first_id": "a", "last_id": "b" }).to_string())
                } else {
                    match replies.lock().unwrap().pop_front() {
                        Some((200, text)) => (200, "text/event-stream", text),
                        Some((status, text)) => (status, "application/json", text),
                        None => (500, "application/json", failure("api_error", "nothing left")),
                    }
                };
                let (mut out, hangs) = (stream, text.ends_with("HANG"));
                let text = text.trim_end_matches("HANG");
                let long = if hangs { String::new() } else { format!("Content-Length: {}\r\n", text.len()) };
                out.write_all(format!("HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\n{long}x-should-retry: false\r\nConnection: close\r\n\r\n{text}").as_bytes()).unwrap();
                if hangs {
                    std::thread::sleep(Duration::from_secs(600));
                }
                // Whoever asked hangs up first, so that nothing on its way to them is lost.
                out.shutdown(std::net::Shutdown::Write).ok();
                out.set_read_timeout(Some(Duration::from_secs(10))).ok();
                while out.read(&mut [0; 256]).is_ok_and(|n| n > 0) {}
            });
        }
    });
    heard
}

fn failure(kind: &str, why: &str) -> String {
    json!({ "type": "error", "error": { "type": kind, "message": why }, "request_id": "req_1" }).to_string()
}

fn events(all: &[Value]) -> String {
    all.iter().map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap())).collect()
}

fn usage() -> Value {
    json!({ "input_tokens": 10, "output_tokens": 5, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 100, "cache_creation": null, "inference_geo": null, "output_tokens_details": null, "server_tool_use": null, "service_tier": "standard" })
}

/// A whole answer: a thought, a text, and the tools it wants.
fn reply(text: &str, tools: &[(&str, Value)], stop: &str) -> (u16, String) {
    let mut all = vec![json!({ "type": "message_start", "message": { "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-6", "content": [], "stop_reason": null, "stop_sequence": null, "stop_details": null, "container": null, "usage": usage() } })];
    let mut blocks = vec![
        (json!({ "type": "thinking", "thinking": "", "signature": "" }), vec![json!({ "type": "thinking_delta", "thinking": "Let me see" }), json!({ "type": "signature_delta", "signature": "c2ln" })]),
        (json!({ "type": "text", "text": "", "citations": null }), vec![json!({ "type": "text_delta", "text": text })]),
    ];
    for (i, (name, input)) in tools.iter().enumerate() {
        blocks.push((json!({ "type": "tool_use", "id": format!("toolu_{i}"), "name": name, "input": {} }), vec![json!({ "type": "input_json_delta", "partial_json": input.to_string() })]));
    }
    for (i, (start, deltas)) in blocks.into_iter().enumerate() {
        all.push(json!({ "type": "content_block_start", "index": i, "content_block": start }));
        all.extend(deltas.into_iter().map(|d| json!({ "type": "content_block_delta", "index": i, "delta": d })));
        all.push(json!({ "type": "content_block_stop", "index": i }));
    }
    all.push(json!({ "type": "message_delta", "delta": { "stop_reason": stop, "stop_sequence": null, "stop_details": null, "container": null }, "usage": usage() }));
    all.push(json!({ "type": "message_stop" }));
    (200, events(&all))
}

/// Works off what happens until this is so.
fn until(r: &mut Rig, what: &str, good: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let s = r.state();
        if good(&s) {
            return s;
        }
        assert!(Instant::now() < end, "{what}: {s:#}");
        if let Ok(task) = r.tasks.recv_timeout(Duration::from_millis(20)) {
            r.worker.take(task);
        }
        r.worker.look_after();
    }
}

fn with_key(name: &str) -> Rig {
    let mut r = Rig::new(name, true);
    r.press("key", json!({ "value": format!("  {KEY}\n") }));
    r.press("agent", json!({ "id": "api" }));
    until(&mut r, "ready", |s| s["state"] == "ready");
    r
}

#[test]
fn a_conversation_with_tools_and_a_yes() {
    let heard = anthropic(vec![
        reply("I switch the lights on.", &[("state", json!({})), ("call_command", json!({ "id": "scanner.start", "confirm": true })), ("screenshot", json!({ "of": "model" }))], "tool_use"),
        reply("They are on.", &[], "end_turn"),
        reply("Fine.", &[], "end_turn"),
    ]);
    let mut r = with_key("api1");
    let s = r.state();
    assert_eq!((&s["choices"][0]["value"], s["choices"][0]["options"].as_array().unwrap().len()), (&json!("claude-opus-5-6"), 2));
    assert!(s["privacy"].as_str().unwrap().contains("your API key") && s["privacy"].as_str().unwrap().contains("nothing else on your computer"));
    assert!(api::MODEL == "claude-opus-5-6" && ["Opus 5.6", "30 days", "apart from any Claude subscription"].iter().all(|t| s["privacy"].as_str().unwrap().contains(t)));
    r.press("say", json!({ "text": "lights", "picture": true }));
    let s = until(&mut r, "asked", |s| s["waiting"] == 1);
    assert!(!r.lit());
    let q = s["items"].as_array().unwrap().iter().find(|i| i["kind"] == "ask").unwrap();
    r.press("answer", json!({ "id": q["id"], "yes": true }));
    let s = until(&mut r, "done", |s| s["state"] == "ready");
    assert!(r.lit() && s["used"] == json!({ "tokens": 115, "of": 1000000 }), "{}", s["used"]);
    // The question comes from another thread than the lines around it, so its place is chance.
    let (asks, kinds): (Vec<_>, Vec<_>) = s["items"].as_array().unwrap().iter().map(|i| i["kind"].as_str().unwrap()).partition(|k| *k == "ask");
    assert_eq!((asks.len(), kinds), (1, vec!["user", "thought", "agent", "tool", "tool", "tool", "thought", "agent"]));
    r.press("choose", json!({ "id": "model", "value": "claude-sonnet-5-6" }));
    r.press("say", json!({ "text": "thanks" }));
    until(&mut r, "second", |s| s["state"] == "ready" && s["count"] == 12);

    let heard = heard.lock().unwrap();
    let asked: Vec<_> = heard.iter().filter(|h| h.0.starts_with("POST /v1/messages")).map(|h| &h.1).collect();
    assert_eq!(asked.len(), 3);
    assert!(asked[0]["stream"] == true && asked[0]["tools"].as_array().unwrap().len() == 7 && asked[0]["system"].is_string() | asked[0]["system"].is_array());
    assert_eq!((&asked[0]["thinking"]["type"], &asked[0]["output_config"]["effort"], &asked[0]["cache_control"]["type"]), (&json!("adaptive"), &json!("medium"), &json!("ephemeral")));
    assert_eq!(asked[0]["messages"][0]["content"][1]["source"]["media_type"], "image/png");
    // Nothing that was said before is changed, and the thoughts go back as they came.
    for two in asked.windows(2) {
        let (a, b) = (two[0]["messages"].as_array().unwrap(), two[1]["messages"].as_array().unwrap());
        assert!(b.len() == a.len() + 2 && b.starts_with(a) && two[0]["system"] == two[1]["system"] && two[0]["tools"] == two[1]["tools"]);
    }
    let (said, got) = (&asked[1]["messages"][1]["content"], asked[1]["messages"][2]["content"].as_array().unwrap());
    assert_eq!((&said[0]["thinking"], &said[0]["signature"]), (&json!("Let me see"), &json!("c2ln")));
    assert_eq!(got.iter().map(|g| &g["tool_use_id"]).collect::<Vec<_>>(), ["toolu_0", "toolu_1", "toolu_2"]);
    assert_eq!(got[2]["content"][1]["type"], "image");
    assert_eq!(asked[2]["model"], "claude-sonnet-5-6");
    drop(heard);
    // The key is nowhere but in its safe.
    assert!(!r.state().to_string().contains(KEY) && !r.worker.inner.shared.lock().chat.to_string().contains(KEY));
    assert!(!std::fs::read_to_string(r.worker.inner.scans.join(FILE)).unwrap().contains(KEY));
}

#[test]
fn stop_ends_an_answer_and_a_question() {
    let begun = reply("I am", &[], "end_turn").1;
    let cut = begun.split("event: content_block_stop").nth(1).map(|_| begun.find("Let me see").unwrap()).unwrap();
    let half = format!("{}HANG", &begun[..begun[cut..].find("\n\n").unwrap() + cut + 2]);
    let heard = anthropic(vec![(200, half), reply("Lights.", &[("call_command", json!({ "id": "scanner.start" })), ("state", json!({}))], "tool_use"), reply("All right.", &[], "end_turn")]);
    let mut r = with_key("api2");
    r.press("say", json!({ "text": "one" }));
    until(&mut r, "begun", |s| s["count"] == 2);
    // Long before the answer that hangs would end.
    r.press("stop", json!({}));
    until(&mut r, "stopped", |s| s["state"] == "ready");
    r.press("say", json!({ "text": "two" }));
    until(&mut r, "asked", |s| s["waiting"] == 1);
    r.press("stop", json!({}));
    until(&mut r, "stopped again", |s| s["state"] == "ready");
    assert!(!r.lit());
    r.press("say", json!({ "text": "three" }));
    until(&mut r, "answered", |s| s["items"].as_array().unwrap().last().unwrap()["text"] == "All right." && s["state"] == "ready");
    let heard = heard.lock().unwrap();
    let last = &heard.last().unwrap().1["messages"];
    // Every tool it asked for has an answer, or Anthropic would not take the rest.
    let answers = last.as_array().unwrap().iter().flat_map(|m| m["content"].as_array().cloned().unwrap_or_default()).filter(|c| c["type"] == "tool_result" && c["is_error"] == true).count();
    assert_eq!(answers, 2, "{last:#}");
}

#[test]
fn what_goes_wrong_is_said() {
    anthropic(vec![(400, failure("invalid_request_error", "too odd")), (529, failure("overloaded_error", "busy")), reply("", &[], "refusal"), (401, failure("authentication_error", "invalid x-api-key"))]);
    let mut r = with_key("api3");
    for (n, part) in ["too odd", "Try again", "declined"].into_iter().enumerate() {
        r.press("say", json!({ "text": format!("{n}") }));
        let s = until(&mut r, part, |s| s["state"] == "ready" && s["items"].as_array().unwrap().last().is_some_and(|i| i["kind"] == "note"));
        let last = s["items"].as_array().unwrap().last().unwrap().clone();
        assert!(last["error"] == true && last["text"].as_str().unwrap().contains(part), "{last}");
    }
    r.press("say", json!({ "text": "x" }));
    let s = until(&mut r, "the key is refused", |s| s["state"] == "auth");
    assert!(s["why"].as_str().unwrap().contains("did not accept"));
}

#[test]
fn a_key_is_asked_for_and_can_be_removed() {
    anthropic(vec![reply("Hello.", &[], "end_turn")]);
    let mut r = Rig::new("api4", true);
    let chat = Chat(r.worker.inner.clone());
    assert!(chat.press("key", json!({ "value": "hello" })).is_err() && chat.press("key", json!({ "value": format!("{KEY} {KEY}") })).is_err());
    r.press("key", json!({ "value": null }));
    r.press("agent", json!({ "id": "api" }));
    assert!(r.state()["state"] == "auth" && r.state()["why"].as_str().unwrap().contains("No API key"));
    r.press("say", json!({ "text": "hello" }));
    assert!(r.state()["items"][0]["queued"] == true);
    // A wrong one is said to be wrong, and the message goes out once it is right.
    r.press("key", json!({ "value": "sk-ant-another-key-11111111" }));
    until(&mut r, "wrong", |s| s["state"] == "auth" && s["why"].as_str().unwrap().contains("did not accept"));
    r.press("test", json!({ "id": "api" }));
    let tested = |s: &Value| s["agents"].as_array().unwrap().iter().find(|a| a["id"] == "api").unwrap()["tested"].clone();
    let s = until(&mut r, "tested", |s| !tested(s).is_null());
    assert!(tested(&s).as_str().unwrap().contains("did not accept"));
    r.press("key", json!({ "value": KEY }));
    let s = until(&mut r, "answered", |s| s["items"].as_array().unwrap().last().unwrap()["text"] == "Hello.");
    assert_eq!(s["agents"][1]["login"], "key");
    r.press("key", json!({ "value": null }));
    assert!(r.state()["state"] == "auth" && r.state()["agents"][1]["login"] == "none");
}

/// An entry in the real Credential Manager of this computer, under a name that only this test uses. It is
/// gone at the end, also when the test fails. One whose run was killed is cleared by the next run.
struct Entry {
    safe: api::Windows,
    /// One run at a time: several at once make Windows lose what they write.
    _turn: std::fs::File,
}

impl Entry {
    fn turn() -> std::fs::File {
        let turn = std::fs::File::create(std::env::temp_dir().join("einstar-scan-key-test.lock")).unwrap();
        turn.lock().unwrap();
        turn
    }

    fn new() -> Self {
        let entry = Entry { safe: api::Windows("Einstar Scan test"), _turn: Self::turn() };
        api::Safe::set(&entry.safe, None).unwrap();
        entry
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Err(e) = api::Safe::set(&self.safe, None) {
            eprintln!("Anthropic API key.Einstar Scan test is still in the Credential Manager: {e}");
        }
    }
}

#[test]
fn windows_keeps_a_key() {
    use api::Safe;
    let entry = Entry::new();
    entry.safe.set(Some(KEY)).unwrap();
    assert_eq!(entry.safe.get(), Ok(Some(KEY.into())));
    entry.safe.set(None).unwrap();
    assert_eq!(entry.safe.get(), Ok(None));
    drop(entry);
    // A test that fails half way leaves nothing either.
    let failed = std::panic::catch_unwind(|| {
        let entry = Entry::new();
        entry.safe.set(Some(KEY)).unwrap();
        std::panic::resume_unwind(Box::new("half way"));
    });
    let _turn = Entry::turn();
    assert!(failed.is_err());
    assert_eq!(api::Windows("Einstar Scan test").get(), Ok(None));
}
