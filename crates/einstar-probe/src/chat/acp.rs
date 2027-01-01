//! The agents a person has on this computer, spoken to in the Agent Client Protocol
//! (<https://agentclientprotocol.com>), version 1: JSON-RPC 2.0, one message per line on the
//! agent's standard input and output.
//!
//! Adapted from SolidCraft (`crates/ui-egui/src/agent_chat/acp.rs` and `acp_client.rs`),
//! Copyright (c) 2026 the SolidCraft contributors, MIT OR Apache-2.0; see `vendor/solidcraft`.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::process::{Process, Told};
use super::{Choice, Event, Part, Status, Way, LONGEST_TEXT, TOOLS};

const AUTH_REQUIRED: i64 = -32000;
const METHOD_NOT_FOUND: i64 = -32601;
/// An agent that does not stop within this time is ended.
const STOPPING: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(5) };
/// Claude Code's own tools. The list of those it may have is empty, which alone switches all of
/// them off; this is a second guard.
const OFF: [&str; 14] = ["Bash", "BashOutput", "KillShell", "PowerShell", "Read", "Glob", "Grep", "Write", "Edit", "MultiEdit", "NotebookEdit", "WebFetch", "WebSearch", "Task"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Asked {
    Hello,
    Session,
    Message,
    SignIn,
    /// Another model, for example.
    Choice,
    /// Nothing depends on the answer.
    Other,
}

/// How the agent reaches the commands: a program it starts itself.
pub struct Door {
    pub program: String,
    pub port: u16,
    pub key: String,
}

impl Door {
    fn json(&self) -> Value {
        json!({
            "name": TOOLS, "command": self.program, "args": ["--mcp", "--port", self.port.to_string()],
            "env": [{ "name": crate::client::KEY, "value": self.key }],
        })
    }
}

/// The agent as a program, or what stands for it in tests.
pub trait Line: Send {
    fn send(&self, message: &Value);
    fn end(&mut self);
}

impl Line for Process {
    fn send(&self, message: &Value) {
        Process::send(self, message);
    }

    fn end(&mut self) {
        Process::end(self);
    }
}

pub struct Agent {
    line: Box<dyn Line>,
    argv: Vec<String>,
    folder: String,
    door: Value,
    note: String,
    /// It is Claude Code's adapter, whose own tools can be switched off.
    confined: bool,
    hello: Value,
    session: Option<String>,
    number: u64,
    open: HashMap<u64, Asked>,
    /// What was chosen, by the number of the message that said so.
    choosing: HashMap<u64, String>,
    /// Questions of the agent: our number, its number, and what yes, always and no are called.
    questions: HashMap<u64, (Value, Options)>,
    stopping: Option<Instant>,
}

#[derive(Clone, Default)]
struct Options {
    yes: Option<String>,
    always: Option<String>,
    no: Option<String>,
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

/// At most so many bytes, whole letters.
pub fn cut(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_string();
    }
    let end = (0..=most).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
    format!("{}…", &text[..end])
}

/// Claude Code's adapter, by the name of its program.
pub fn is_claude(argv: &[String]) -> bool {
    argv.first().is_some_and(|p| {
        let name = p.rsplit(['/', '\\']).next().unwrap_or(p);
        let name = name.split_once('.').map_or(name, |n| n.0);
        matches!(name, "claude-agent-acp" | "claude-code-acp")
    })
}

/// One of our own tools, in one of the two ways the agents write them. Anything else is a tool
/// of the agent.
pub fn ours(title: &str) -> Option<&str> {
    let name = title.strip_prefix("mcp__").and_then(|t| t.strip_prefix(TOOLS)?.strip_prefix("__")).or_else(|| title.strip_prefix(TOOLS)?.strip_prefix(": "))?;
    crate::mcp::names().into_iter().find(|n| *n == name).map(|_| name)
}

impl Agent {
    /// Starts it and says hello. What it says comes to `told`.
    pub fn start(argv: &[String], folder: &Path, door: &Door, note: String, confined: bool, told: impl Fn(Told) + Send + Sync + 'static) -> Result<Agent, String> {
        let process = Process::start(argv, folder, told)?;
        Ok(Self::new(Box::new(process), argv, folder, door, note, confined))
    }

    pub fn new(line: Box<dyn Line>, argv: &[String], folder: &Path, door: &Door, note: String, confined: bool) -> Agent {
        let mut agent = Agent {
            line,
            argv: argv.to_vec(),
            folder: folder.to_string_lossy().into_owned(),
            door: door.json(),
            note,
            confined,
            hello: Value::Null,
            session: None,
            number: 0,
            open: HashMap::new(),
            choosing: HashMap::new(),
            questions: HashMap::new(),
            stopping: None,
        };
        agent.ask(Asked::Hello, "initialize", json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false,
                "auth": { "terminal": true }, "_meta": { "terminal-auth": true },
            },
            "clientInfo": { "name": "einstar-scan", "title": einstar_app::NAME, "version": env!("CARGO_PKG_VERSION") },
        }));
        agent
    }

    fn ask(&mut self, what: Asked, method: &str, params: Value) {
        self.number += 1;
        self.open.insert(self.number, what);
        self.line.send(&json!({ "jsonrpc": "2.0", "id": self.number, "method": method, "params": params }));
    }

    fn reply(&self, id: &Value, result: Value) {
        self.line.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn open_session(&mut self) {
        let mut params = json!({
            "cwd": self.folder, "mcpServers": [self.door],
            "_meta": {
                "systemPrompt": { "append": self.note },
                // Read by Claude Code's adapter only. Nothing but our tools: none of its own, no
                // other servers and connectors of the person, and not their settings either, as
                // hooks in those run programs.
                "claudeCode": { "options": {
                    "tools": [], "disallowedTools": OFF, "strictMcpConfig": true, "settingSources": [],
                    "allowDangerouslySkipPermissions": false,
                } },
            },
        });
        if self.hello.pointer("/agentCapabilities/sessionCapabilities/systemPrompt").is_some_and(|v| !v.is_null()) {
            params["systemPrompt"] = json!({ "mode": "append", "content": [{ "type": "text", "text": self.note }] });
        }
        if self.hello.pointer("/agentCapabilities/_meta/antigravity/systemPrompt/append") == Some(&json!(true)) {
            params["_meta"]["antigravity"] = json!({ "systemPrompt": { "append": self.note } });
        }
        self.ask(Asked::Session, "session/new", params);
    }

    /// The ways to sign in that the agent offers: its name for each, and the command for a
    /// terminal if it is not one the agent can do itself.
    fn sign_ins(&self) -> Vec<(String, String, Option<String>)> {
        let words = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(text).collect() };
        let methods = self.hello["authMethods"].as_array().into_iter().flatten().take(16);
        methods
            .filter_map(|m| {
                let id = text(&m["id"])?;
                let command = match m["type"].as_str() {
                    Some("terminal") => {
                        let own = &m["_meta"]["terminal-auth"];
                        let (program, args) = match text(&own["command"]) {
                            Some(program) => (program, words(&own["args"])),
                            None => (self.argv.first()?.clone(), self.argv[1..].iter().cloned().chain(words(&m["args"])).collect()),
                        };
                        Some(command_line(&program, &args))
                    }
                    Some("env_var") => return None,
                    _ => None,
                };
                Some((id.clone(), text(&m["name"]).unwrap_or(id).trim().to_string(), command))
            })
            .collect()
    }

    fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// Something went wrong: does it need a sign-in?
    fn failed(&mut self, what: Asked, code: i64, why: &str, out: &mut Vec<Event>) {
        if what == Asked::Message {
            self.stopping = None;
        }
        if code == AUTH_REQUIRED || why.to_lowercase().contains("authentication") {
            self.session = None;
            out.push(Event::SignIn(self.sign_ins()));
        } else if what == Asked::Message {
            out.push(Event::Done { why: Some(why.to_string()) });
        } else if what != Asked::Other {
            out.push(Event::Failed(why.to_string()));
        }
    }

    fn answered(&mut self, what: Asked, v: &Value, out: &mut Vec<Event>) {
        match what {
            Asked::Hello => {
                self.hello = v.clone();
                self.open_session();
            }
            Asked::SignIn => self.open_session(),
            Asked::Session => {
                let Some(id) = text(&v["sessionId"]) else {
                    return out.push(Event::Failed("It did not open a conversation".into()));
                };
                self.session = Some(id.clone());
                // It would judge by itself what may run, and then ask nobody. Here each command is
                // judged by the program.
                if self.confined {
                    self.ask(Asked::Other, "session/set_mode", json!({ "sessionId": id, "modeId": "default" }));
                }
                out.push(Event::Choices(self.choices(v)));
                let pictures = self.hello.pointer("/agentCapabilities/promptCapabilities/image") == Some(&json!(true));
                out.push(Event::Ready { pictures });
            }
            Asked::Message => {
                self.stopping = None;
                let why = match v["stopReason"].as_str() {
                    Some("max_tokens") => Some("The answer got too long and was cut off".into()),
                    Some("max_turn_requests") => Some("It did as much as it may in one go. Write again to let it go on".into()),
                    Some("refusal") => Some("The agent declined to go on with this".into()),
                    _ => None,
                };
                out.push(Event::Done { why });
            }
            Asked::Choice | Asked::Other => {}
        }
    }

    /// What the agent lets one choose, such as its model.
    fn choices(&self, v: &Value) -> Vec<Choice> {
        let option = |o: &Value, id: &str| Some((text(&o[id])?, text(&o["name"]).or_else(|| text(&o[id]))?, text(&o["description"]).unwrap_or_default()));
        let select = |o: &Value| {
            let mut options = Vec::new();
            for entry in o["options"].as_array().into_iter().flatten().take(128) {
                match entry["options"].as_array() {
                    Some(group) => options.extend(group.iter().take(128).filter_map(|e| option(e, "value"))),
                    None => options.extend(option(entry, "value")),
                }
            }
            let category = o["category"].as_str().unwrap_or_default();
            // Its modes are about its own tools, and it has none here.
            let shown = o["type"] == "select" && !options.is_empty() && !(self.confined && (category == "mode" || o["id"] == "mode"));
            shown.then(|| Some(Choice { id: text(&o["id"])?, name: text(&o["name"])?, value: text(&o["currentValue"])?, options })).flatten()
        };
        if let Some(all) = v["configOptions"].as_array() {
            return all.iter().take(16).filter_map(select).collect();
        }
        let old = |list: &str, current: &str, each: &str, key: &str, id: &str, name: &str| {
            let options: Vec<_> = v[list][each].as_array()?.iter().take(200).filter_map(|o| option(o, key)).collect();
            (!options.is_empty()).then(|| Choice { id: id.into(), name: name.into(), value: text(&v[list][current]).unwrap_or_default(), options })
        };
        let models = old("models", "currentModelId", "availableModels", "modelId", "old:model", "Model");
        let modes = old("modes", "currentModeId", "availableModes", "id", "old:mode", "Mode").filter(|_| !self.confined);
        models.into_iter().chain(modes).collect()
    }

    fn news(&mut self, u: &Value, out: &mut Vec<Event>) {
        match u["sessionUpdate"].as_str() {
            Some(kind @ ("agent_message_chunk" | "agent_thought_chunk")) => {
                if let Some(text) = u["content"]["text"].as_str() {
                    out.push(Event::Text { thought: kind == "agent_thought_chunk", text: text.into() });
                }
            }
            Some("tool_call" | "tool_call_update") => {
                let Some(id) = text(&u["toolCallId"]) else { return };
                let named = u.pointer("/_meta/claudeCode/toolName").and_then(Value::as_str);
                // Only the first word of a tool has to say which it is.
                let named = named.or_else(|| u["title"].as_str().filter(|_| self.confined && u["sessionUpdate"] == "tool_call"));
                // Its settings forbid this. If it happens all the same they no longer work.
                if self.confined && named.is_some_and(|n| ours(n).is_none()) {
                    return out.push(Event::Escaped(named.unwrap_or_default().into()));
                }
                let status = match u["status"].as_str() {
                    Some("pending" | "in_progress") => Some(Status::Running),
                    Some("completed") => Some(Status::Done),
                    Some("failed") => Some(Status::Failed),
                    _ => None,
                };
                let said: Vec<_> = u["content"].as_array().into_iter().flatten().take(16).filter_map(|c| {
                    let c = if c["type"] == "content" { &c["content"] } else { c };
                    match c["type"].as_str() {
                        Some("text") => text(&c["text"]),
                        Some("image") => Some("(a picture)".into()),
                        Some("diff") => Some(format!("(changes {})", c["path"].as_str().unwrap_or("a file"))),
                        _ => None,
                    }
                }).collect();
                let output = (!said.is_empty()).then(|| cut(&said.join("\n"), LONGEST_TEXT));
                let input = Some(&u["rawInput"]).filter(|v| v.as_object().is_some_and(|o| !o.is_empty())).cloned();
                out.push(Event::Tool { id, title: named.map(str::to_string).or_else(|| text(&u["title"])), status, input, output });
            }
            Some("config_option_update") => out.push(Event::Choices(self.choices(u))),
            Some("usage_update") => {
                if let (Some(used), Some(of)) = (u["used"].as_u64(), u["size"].as_u64()) {
                    out.push(Event::Used(used, of));
                }
            }
            _ => {}
        }
    }

    fn question(&mut self, id: &Value, params: &Value, out: &mut Vec<Event>) {
        let call = &params["toolCall"];
        let title = call.pointer("/_meta/claudeCode/toolName").and_then(Value::as_str).or(call["title"].as_str()).unwrap_or("something").to_string();
        let of = |kind: &str| params["options"].as_array().into_iter().flatten().find(|o| o["kind"] == kind).and_then(|o| text(&o["optionId"]));
        let options = Options { yes: of("allow_once"), always: of("allow_always"), no: of("reject_once") };
        let plain = matches!(call["kind"].as_str(), None | Some("other"));
        if plain && ours(&title).is_some() {
            // Our gate asks the person where that is needed, and knows better what for.
            return self.settle(id, options.yes.or(options.always));
        }
        if self.confined {
            return self.settle(id, options.no);
        }
        self.number += 1;
        let always = options.always.is_some();
        self.questions.insert(self.number, (id.clone(), options));
        let detail = Some(&call["rawInput"]).filter(|v| v.is_object()).map(|v| cut(&v.to_string(), 600));
        out.push(Event::Asks { key: self.number, title: cut(&title, 300), detail, always });
    }

    fn settle(&self, id: &Value, option: Option<String>) {
        let outcome = option.map_or(json!({ "outcome": "cancelled" }), |o| json!({ "outcome": "selected", "optionId": o }));
        self.reply(id, json!({ "outcome": outcome }));
    }
}

/// A command as one types it in PowerShell.
fn command_line(program: &str, args: &[String]) -> String {
    let quoted = |w: &str| if w.contains([' ', '\'', '&', '(', ';']) { format!("'{}'", w.replace('\'', "''")) } else { w.to_string() };
    let first = quoted(program);
    let first = if first.starts_with('\'') { format!("& {first}") } else { first };
    std::iter::once(first).chain(args.iter().map(|a| quoted(a))).collect::<Vec<_>>().join(" ")
}

impl Way for Agent {
    fn line(&mut self, line: &str) -> Vec<Event> {
        let mut out = Vec::new();
        let Ok(m) = serde_json::from_str::<Value>(line.trim()) else { return out };
        let id = &m["id"];
        match m["method"].as_str() {
            None => {
                let Some((number, what)) = id.as_u64().and_then(|id| Some((id, self.open.remove(&id)?))) else { return out };
                let chosen = self.choosing.remove(&number);
                match m.get("error") {
                    Some(e) if what == Asked::Choice => out.push(Event::NotChosen { id: chosen.unwrap_or_default(), why: e["message"].as_str().unwrap_or("no reason given").into() }),
                    Some(e) => self.failed(what, e["code"].as_i64().unwrap_or(0), e["message"].as_str().unwrap_or("It failed"), &mut out),
                    None => self.answered(what, &m["result"], &mut out),
                }
            }
            Some("session/request_permission") if !id.is_null() => self.question(id, &m["params"], &mut out),
            Some(other) if !id.is_null() => self.line.send(&json!({
                "jsonrpc": "2.0", "id": id, "error": { "code": METHOD_NOT_FOUND, "message": format!("there is no {other} here") },
            })),
            Some("session/update") if self.session().is_some_and(|s| m["params"]["sessionId"] == s) => self.news(&m["params"]["update"], &mut out),
            Some(_) => {}
        }
        out
    }

    fn say(&mut self, parts: &[Part]) {
        let Some(session) = self.session.clone() else { return };
        let blocks: Vec<_> = parts.iter().map(|p| match p {
            Part::Text(t) => json!({ "type": "text", "text": t }),
            Part::Picture { mime, data } => json!({ "type": "image", "mimeType": mime, "data": data }),
        }).collect();
        self.ask(Asked::Message, "session/prompt", json!({ "sessionId": session, "prompt": blocks }));
    }

    fn stop(&mut self) {
        for (_, (id, _)) in std::mem::take(&mut self.questions) {
            self.settle(&id, None);
        }
        if let Some(session) = &self.session {
            self.line.send(&json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session } }));
            if self.open.values().any(|o| *o == Asked::Message) {
                self.stopping.get_or_insert_with(Instant::now);
            }
        }
    }

    fn stuck(&self) -> bool {
        self.stopping.is_some_and(|t| t.elapsed() > STOPPING)
    }

    fn answer(&mut self, key: u64, yes: bool, always: bool) {
        if let Some((id, o)) = self.questions.remove(&key) {
            let option = match (yes, always) {
                (true, true) => o.always.or(o.yes),
                (true, false) => o.yes,
                (false, _) => o.no,
            };
            self.settle(&id, option);
        }
    }

    fn choose(&mut self, id: &str, value: &str) {
        let Some(session) = self.session.clone() else { return };
        match id {
            "old:model" => self.ask(Asked::Choice, "session/set_model", json!({ "sessionId": session, "modelId": value })),
            "old:mode" => self.ask(Asked::Choice, "session/set_mode", json!({ "sessionId": session, "modeId": value })),
            _ => self.ask(Asked::Choice, "session/set_config_option", json!({ "sessionId": session, "configId": id, "value": value })),
        }
        self.choosing.insert(self.number, id.into());
    }

    fn sign_in(&mut self, method: &str) {
        self.ask(Asked::SignIn, "authenticate", json!({ "methodId": method }));
    }

    fn end(&mut self) {
        self.line.end();
    }
}
