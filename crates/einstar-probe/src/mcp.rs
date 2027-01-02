//! The server AI agents connect to, in the Model Context Protocol: JSON-RPC 2.0, one message
//! per line on standard input and output, or one per request to `/mcp` of the live view.
//!
//! It offers a few tools that reach every command, as SolidCraft's does: finding commands,
//! calling one or several, the state, pictures, waiting, and the skill that explains it all.

use std::collections::HashSet;
use std::io::{BufRead, Read, Write};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{json, Value};

use crate::client::{Remote, Viewer};
use crate::commands::{self, check};

/// Newest first; the first is offered to a client that wants one we do not know.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const LONGEST: u64 = 4 << 20;
/// How often a client that asked for it hears how a wait is going.
const PROGRESS: Duration = Duration::from_secs(3);
/// Time for a wait to reach the live view.
const BEGUN: Duration = Duration::from_millis(50);

const FILES: [(&str, &str); 4] = [
    ("SKILL.md", include_str!("../../../skills/einstar-scanning/SKILL.md")),
    ("references/commands.md", include_str!("../../../skills/einstar-scanning/references/commands.md")),
    ("references/judging.md", include_str!("../../../skills/einstar-scanning/references/judging.md")),
    ("references/shell.md", include_str!("../../../skills/einstar-scanning/references/shell.md")),
];

const INSTRUCTIONS: &str = "These tools drive the program of an Einstar handheld 3D scanner. A person holds the scanner; you run the program, watch how the scan goes and tell them what to do. Lengths are millimetres; the model stands upright with z up and the table at height 0, unless somebody has moved it since (scan.position tells). Every place you give or get is where it is as the scan is shown now.\n\
Start: read skill_reference {} once, then state {}.\n\
Commands: find_commands {\"query\": words} gives ids and parameters; call_command {\"id\", \"params\"} runs one; batch runs several settings, all or none. Work that takes a while is only begun: use wait, never ask for the state again and again.\n\
Safety: commands marked lights switch bright and infrared light on. Tell the person first, then give confirm: true. Commands marked overwrites change a saved scan for good: make a copy with scan.copy first unless the person says otherwise. Call scanner.stop when the scan is done. As a last resort the lights go off by themselves when nobody has the page of the live view open and you disconnect or have begun no call for 5 minutes, waiting included.\n\
Judge a scan from numbers (call_command model.check) and from screenshot, not from hope, and say plainly what is missing.";

fn tool(name: &str, title: &str, doc: &str, takes: Value, reads: bool) -> Value {
    json!({
        "name": name, "title": title, "description": doc, "inputSchema": takes,
        "annotations": { "title": title, "readOnlyHint": reads, "destructiveHint": !reads, "idempotentHint": reads, "openWorldHint": false },
    })
}

/// The parameters of a command, as those of a tool.
fn taken(id: &str) -> Value {
    commands::find(id).map(|c| (c.takes)()).unwrap_or_default()
}

pub fn tools() -> Vec<Value> {
    let object = |entries: Value, required: &[&str]| json!({ "type": "object", "properties": entries, "required": required, "additionalProperties": false });
    let mut picture = taken("model.picture");
    picture["properties"]["of"] = json!({ "type": "string", "enum": ["model", "left", "right", "color", "depth"], "description": "The model, or what a camera sees now; the rest goes with model only" });
    picture["required"] = json!(["of"]);
    let confirm = json!({ "type": "boolean", "description": "Needed for what switches lights on or replaces something for good; say so to the person first" });
    vec![
        tool("find_commands", "Find commands", "Finds commands by words and gives their parameters, what they can do (mark) and when they need confirm. Without a query it lists all, without parameters.",
            object(json!({ "query": { "type": "string", "description": "Words, such as fill holes" }, "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "5 unless given" } }), &[]), true),
        tool("call_command", "Run a command", "Runs one command after checking its parameters. A refusal says what is wrong and changes nothing.",
            object(json!({ "id": { "type": "string", "description": "Such as scan.detail" }, "params": { "type": "object" }, "confirm": confirm }), &["id"]), false),
        tool("batch", "Run several commands", "Runs several quick commands, such as settings, in turn: all of them or, when one is refused, none.",
            object(json!({ "steps": { "type": "array", "minItems": 1, "maxItems": 100, "items": { "type": "object", "properties": { "id": { "type": "string" }, "params": { "type": "object" } }, "required": ["id"] } }, "confirm": confirm }), &["steps"]), false),
        tool("state", "State", "What the scanner and the scan are doing now.", object(json!({}), &[]), true),
        tool("screenshot", "Picture", "A picture of the model from any side, to scale, or of what a camera sees now.", picture, true),
        tool("wait", "Wait", "Waits until the scan is ready (opened, refined, built), has so many joined frames, or the lights are on or off. Ends early when that cannot happen or when the scanner is lost for some seconds, so that you can tell the person.", taken("state.wait"), true),
        tool("skill_reference", "How to scan", "Explains how to run a scan with a person, judge it, clean it up and save it. Read SKILL.md first.",
            object(json!({ "file": { "type": "string", "enum": FILES.map(|f| f.0), "description": "SKILL.md unless given" } }), &[]), true),
    ]
}

/// What the tools are called.
pub fn names() -> Vec<String> {
    tools().iter().filter_map(|t| t["name"].as_str().map(String::from)).collect()
}

/// The commands that fit the words best, the best first.
pub fn found(all: &[Value], query: &str, limit: usize) -> Value {
    if query.trim().is_empty() {
        let short: Vec<_> = all.iter().map(|c| json!({ "id": c["id"], "doc": c["doc"], "mark": c["mark"], "confirm": c["confirm"] })).collect();
        return json!({ "commands": short });
    }
    // "holes" finds hole, and "hole" holes.
    let words: Vec<String> =
        query.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).map(|w| if w.len() > 3 { w.trim_end_matches('s') } else { w }.to_string()).collect();
    let of = |v: &Value| v.as_str().unwrap_or_default().to_lowercase();
    let texts: Vec<[String; 4]> = all.iter().map(|c| [of(&c["id"]), of(&c["label"]), of(&c["doc"]), c["params"]["properties"].to_string().to_lowercase()]).collect();
    // A word few commands have says more than one that many have: "stl" more than "save" or "file".
    let rare: Vec<usize> = words.iter().map(|w| all.len() / texts.iter().filter(|t| t.iter().any(|s| s.contains(w.as_str()))).count().max(1)).collect();
    let mut ranked: Vec<(usize, &Value)> = all
        .iter()
        .zip(&texts)
        .map(|(c, [id, label, doc, params])| {
            let score = words.iter().zip(&rare).map(|(w, rare)| {
                let said = 6 * usize::from(id.contains(w.as_str())) + 4 * usize::from(label.contains(w.as_str())) + 2 * usize::from(doc.contains(w.as_str()));
                // A setting can be named like something else, as "light" smoothing.
                rare.max(&1) * if said > 0 { said } else { usize::from(params.contains(w.as_str())) }
            });
            (score.sum(), c)
        })
        .filter(|r| r.0 > 0)
        .collect();
    ranked.sort_by_key(|r| std::cmp::Reverse(r.0));
    let total = ranked.len();
    let matches: Vec<_> = ranked.into_iter().take(limit).map(|(_, c)| json!({ "id": c["id"], "doc": c["doc"], "mark": c["mark"], "confirm": c["confirm"], "batch": c["batch"], "params": c["params"] })).collect();
    let mut v = json!({ "matches": matches, "total": total });
    if total == 0 {
        v["ids"] = all.iter().map(|c| c["id"].clone()).collect();
    }
    v
}

/// Runs a tool. An error is one of the protocol, for a wrong tool or wrong arguments.
fn call(viewer: &dyn Viewer, name: &str, args: &Value) -> Result<Value, String> {
    let defs = tools();
    let Some(def) = defs.iter().find(|d| d["name"] == name) else {
        let names: Vec<_> = defs.iter().filter_map(|d| d["name"].as_str()).collect();
        return Err(format!("there is no tool {name}; there are {}. Commands such as scan.start go through call_command", names.join(", ")));
    };
    check(&def["inputSchema"], args, "").map_err(|e| format!("{name}: {e}"))?;
    let command = |id: &str, params: Value| viewer.ask("/command", &json!({ "id": id, "params": params }));
    let answer = match name {
        "find_commands" => viewer.ask("/commands", &json!({})).map(|all| {
            found(all.as_array().map(Vec::as_slice).unwrap_or_default(), args["query"].as_str().unwrap_or_default(), args["limit"].as_u64().unwrap_or(5) as usize)
        }),
        "call_command" => viewer.ask("/command", args),
        "batch" => viewer.ask("/batch", args),
        "state" => command("state.read", json!({})),
        "wait" => command("state.wait", args.clone()),
        "screenshot" => {
            let mut params = args.clone();
            match params.as_object_mut().and_then(|p| p.remove("of")) {
                Some(of) if of != "model" => {
                    if params != json!({}) {
                        return Err("screenshot: with a camera, give only of".into());
                    }
                    command("camera.picture", json!({ "camera": of }))
                }
                _ => command("model.picture", params),
            }
        }
        _ => {
            let file = args["file"].as_str().unwrap_or("SKILL.md");
            let text = FILES.iter().find(|f| f.0 == file).map_or("", |f| f.1);
            return Ok(json!({ "content": [{ "type": "text", "text": text }] }));
        }
    };
    let (mut v, failed) = match answer {
        Ok(v) => (v, false),
        Err(e) => (e, true),
    };
    let images = v.as_object_mut().and_then(|o| o.remove("images"));
    let mut content = vec![json!({ "type": "text", "text": v.to_string() })];
    content.extend(images.iter().filter_map(Value::as_array).flatten().map(|i| json!({ "type": "image", "mimeType": i["mime"], "data": i["data"] })));
    Ok(json!({ "content": content, "isError": failed }))
}

fn failure(id: &Value, code: i64, why: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": why } })
}

/// One message in, at most one out.
pub fn handle(viewer: &dyn Viewer, message: &Value) -> Option<Value> {
    if !message.is_object() {
        return Some(failure(&Value::Null, -32600, "a message must be a JSON object"));
    }
    let id = message.get("id")?;
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        return Some(failure(&Value::Null, -32600, "id must be a string or a whole number"));
    }
    let params = &message["params"];
    let result = match message["method"].as_str() {
        Some("initialize") => {
            let version = VERSIONS.into_iter().find(|v| params["protocolVersion"] == *v).unwrap_or(VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version, "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "einstar-probe", "title": "Einstar scanner", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        Some("ping") => Ok(json!({})),
        Some("tools/list") => Ok(json!({ "tools": tools() })),
        Some("tools/call") => {
            let empty = json!({});
            let args = params.get("arguments").filter(|a| !a.is_null()).unwrap_or(&empty);
            call(viewer, params["name"].as_str().unwrap_or_default(), args).map_err(|e| (-32602, e))
        }
        Some(other) => Err((-32601, format!("there is no method {other}"))),
        // An answer to something; nothing was asked.
        None if message.get("result").is_some() || message.get("error").is_some() => return None,
        None => Err((-32600, "method is missing".into())),
    };
    Some(match result {
        Ok(v) => json!({ "jsonrpc": "2.0", "id": id, "result": v }),
        Err((code, why)) => failure(id, code, &why),
    })
}

fn write(message: &Value) {
    // Whole lines only, also from several threads. A client that is gone is noticed on input.
    let mut out = std::io::stdout().lock();
    let _unused = writeln!(out, "{message}").and_then(|()| out.flush());
}

/// Serves an agent on standard input and output until it goes away. Everything is done in
/// turn, except that waiting does not hold up what comes after it.
pub fn serve(viewer: &Arc<Remote>) -> bool {
    let mut input = std::io::stdin().lock();
    let waits: Arc<Mutex<HashSet<String>>> = Arc::default();
    let held = |w: &Mutex<HashSet<String>>, change: &dyn Fn(&mut HashSet<String>) -> bool| change(&mut w.lock().unwrap_or_else(PoisonError::into_inner));
    loop {
        let mut line = Vec::new();
        match input.by_ref().take(LONGEST).read_until(b'\n', &mut line) {
            Ok(0) => return true,
            Err(_) => return false,
            Ok(_) if line.len() as u64 == LONGEST && !line.ends_with(b"\n") => {
                write(&failure(&Value::Null, -32600, "the message is too long"));
                return false;
            }
            Ok(_) => {}
        }
        let text = line.trim_ascii();
        if text.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_slice(text) {
            Ok(v) => v,
            Err(e) => {
                write(&failure(&Value::Null, -32700, &format!("not JSON: {e}")));
                continue;
            }
        };
        if message["method"] == "notifications/cancelled" {
            held(&waits, &|w| w.remove(&message["params"]["requestId"].to_string()));
            continue;
        }
        let waiting = message["method"] == "tools/call"
            && (message["params"]["name"] == "wait" || message["params"]["arguments"]["id"] == "state.wait")
            && message.get("id").is_some();
        if !waiting {
            if let Some(answer) = handle(viewer.as_ref(), &message) {
                write(&answer);
            }
            continue;
        }
        let id = message["id"].clone();
        let key = id.to_string();
        held(&waits, &|w| w.insert(key.clone()));
        let (viewer, waits) = (viewer.clone(), waits.clone());
        std::thread::spawn(move || {
            let wanted = |w: &HashSet<String>| w.contains(&key);
            let (done, ended) = std::sync::mpsc::sync_channel(1);
            let (asked, message) = (viewer.clone(), message);
            let token = message["params"]["_meta"]["progressToken"].clone();
            std::thread::spawn(move || done.send(handle(asked.as_ref(), &message)));
            let mut step = 0;
            let answer = loop {
                match ended.recv_timeout(PROGRESS) {
                    Ok(answer) => break answer,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break None,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
                step += 1;
                let on = wanted(&waits.lock().unwrap_or_else(PoisonError::into_inner));
                if on && (token.is_string() || token.is_number()) {
                    let state = viewer.look("/command", &json!({ "id": "state.read" })).unwrap_or_default();
                    let scan = &state["scan"];
                    let text = match scan["job"]["what"].as_str() {
                        Some(what) => format!("{what}, {:.0}%", scan["job"]["share"].as_f64().unwrap_or(0.0) * 100.0),
                        None => format!("{} frames joined", scan["frames"]),
                    };
                    write(&json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": { "progressToken": token, "progress": step, "message": text } }));
                }
            };
            // One that was cancelled gets no answer.
            if waits.lock().unwrap_or_else(PoisonError::into_inner).remove(&key) {
                write(&answer.unwrap_or_else(|| failure(&id, -32603, "waiting failed")));
            }
        });
        // It should have begun before what comes next, which may be what ends it.
        std::thread::sleep(BEGUN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Knows the commands but has no scanner.
    struct Listed;

    impl Viewer for Listed {
        fn ask(&self, path: &str, body: &Value) -> Result<Value, Value> {
            let shared = crate::live::Shared::new();
            let env = commands::Env { shared: &shared, scans: std::path::Path::new("no such folder"), off: &commands::never };
            commands::ask(&env, path, body).unwrap().map_err(|e| e.json())
        }
    }

    fn ask(method: &str, params: Value) -> Value {
        handle(&Listed, &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).unwrap()
    }

    fn told(name: &str, args: Value) -> (bool, Value) {
        let v = ask("tools/call", json!({ "name": name, "arguments": args }));
        let text = v["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{v}")).to_string();
        (v["result"]["isError"] == true, serde_json::from_str(&text).unwrap_or(json!(text)))
    }

    #[test]
    fn speaks_the_protocol() {
        assert_eq!(ask("initialize", json!({ "protocolVersion": "2025-03-26" }))["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(ask("initialize", json!({ "protocolVersion": "1999" }))["result"]["protocolVersion"], VERSIONS[0]);
        assert_eq!(ask("nonsense", json!({}))["error"]["code"], -32601);
        assert_eq!(ask("tools/call", json!({ "name": "scan.start" }))["error"]["code"], -32602);
        assert!(ask("tools/call", json!({ "name": "state", "arguments": { "x": 1 } }))["error"]["message"].as_str().unwrap().contains("x is not known"));
        assert!(handle(&Listed, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
        for t in ask("tools/list", json!({}))["result"]["tools"].as_array().unwrap() {
            assert!(t["inputSchema"]["type"] == "object" && t["description"].as_str().unwrap().len() > 20, "{t}");
        }
    }

    #[test]
    fn finds_commands_by_words() {
        let mut wrong: Vec<String> = Vec::new();
        for (words, id) in [("fill holes", "model.holes"), ("save as stl file", "model.export"), ("distance between points", "model.measure"), ("undo cut", "model.uncut"), ("turn off lights", "scanner.stop"), ("turn the lights on", "scanner.start"), ("hide the table", "model.table"), ("smooth", "model.mesh"), ("fewer triangles", "model.mesh"), ("watertight for printing", "model.mesh")] {
            let (_, v) = told("find_commands", json!({ "query": words }));
            assert!(v["matches"].as_array().unwrap().iter().any(|m| m["id"] == id), "{words}: {v}");
        }
        // As people ask, with words that many commands have. One of the first three has to be right.
        for (words, id) in [
            ("make a CAD model from the scan", "model.pack"),
            ("reverse engineering", "model.pack"),
            ("give the scan to another agent with photos", "model.pack"),
            ("open in solidcraft", "model.to_solidcraft"),
            ("diameter of a hole", "shape.fit"),
            ("how far is the part from its design", "compare.open"),
            ("remove the table from the scan", "model.table"),
            ("save as 3mf for printing", "model.export"),
            ("join two scans of the same object", "scan.join"),
            ("delete small floating pieces", "model.delete_stray"),
            ("make the walls thicker", "mesh.thicken"),
            ("print tags to put around the object", "tags.sheet"),
            ("what did I miss, which places need more scanning", "scan.advice"),
            ("close a hole in the mesh", "mesh.fill"),
            ("cross-section as dxf", "model.save_section"),
            ("go back to the factory calibration", "calibration.use"),
            ("rename a scan", "scan.rename"),
            ("undo the last edit of the mesh", "mesh.undo"),
        ] {
            let (_, v) = told("find_commands", json!({ "query": words }));
            let first: Vec<_> = v["matches"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_string()).collect();
            if !first.iter().take(3).any(|m| m == id) {
                wrong.push(format!("{words}: {id} is not in {first:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert_eq!(told("find_commands", json!({})).1["commands"].as_array().unwrap().len(), commands::COMMANDS.len());
    }

    #[test]
    fn tells_refusals() {
        let (failed, v) = told("call_command", json!({ "id": "scan.detail", "params": { "mm": 9 } }));
        assert!(failed && v["kind"] == "bad" && v["error"].as_str().unwrap().contains("from 0.2 to 3"), "{v}");
        let (failed, v) = told("call_command", json!({ "id": "scan.start" }));
        assert!(failed && v["kind"] == "unconfirmed", "{v}");
        assert!(!told("skill_reference", json!({})).0);
    }

    /// The skill must not speak of commands that are not there, nor leave any out.
    #[test]
    fn the_skill_names_the_commands_there_are() {
        let families = ["state", "scanner", "scan", "model", "camera", "calibration", "compare", "shape", "dimension"];
        for (file, text) in FILES {
            for word in text.split(|c: char| !(c.is_alphanumeric() || c == '.' || c == '_')) {
                let word = word.trim_matches('.');
                if word.split_once('.').is_some_and(|(family, name)| families.contains(&family) && !["json", "ply", "stl", "obj", "asc", "glb", "3mf", "png", "pdf", "csv"].contains(&name)) {
                    assert!(commands::find(word).is_ok(), "{file} speaks of {word}");
                }
            }
        }
        let list = FILES[1].1;
        for c in commands::COMMANDS {
            assert!(list.contains(&format!("`{}`", c.id)), "{} is missing in the skill", c.id);
        }
    }
}
