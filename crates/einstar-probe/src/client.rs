//! Commands from outside the viewer: for scripts in a shell, with JSON in and out, and for
//! the agent server in `mcp`. Both talk to the viewer that is running, or to one that this
//! program runs itself without a window of its own (`--headless`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::commands::{self, Mark, LONGEST_WAIT};
use crate::{picture, server};

/// The lights go off when an agent has not asked for anything for this long.
const FORGOTTEN: Duration = Duration::from_secs(300);
/// A viewer needs a moment to start.
const STARTING: Duration = Duration::from_secs(30);
/// The variable with the key that lets an agent of the assistant in.
pub const KEY: &str = "EINSTAR_CHAT_KEY";
/// More than the biggest picture.
const LONGEST: usize = 64 << 20;

/// Something that answers what `commands::ask` knows. An error has `error` and `kind`.
pub trait Viewer: Sync {
    fn ask(&self, path: &str, body: &Value) -> Result<Value, Value>;
}

/// A viewer reached through its port. While an agent uses the scanner through it, it counts
/// as someone who watches.
pub struct Remote {
    port: u16,
    /// It stays to watch; a single call does not.
    stays: bool,
    /// Until when a viewer that does not answer may still be starting.
    starting: Option<Instant>,
    /// When the last call was begun, once the lights were asked for and until they are off.
    watching: Mutex<Option<Instant>>,
    /// Goes along with every request, as one line of its head.
    key: String,
}

fn error(kind: &str, why: String) -> Value {
    json!({ "error": why, "kind": kind })
}

impl Remote {
    /// `own` when this program is just starting the viewer itself, for this job.
    pub fn new(port: u16, own: bool, job: &Job) -> Arc<Self> {
        // Only the agent server is ever given one.
        let key = std::env::var(KEY).ok().filter(|k| matches!(job, Job::Mcp) && k.bytes().all(|b| b.is_ascii_alphanumeric()));
        let key = key.map_or(String::new(), |k| format!("X-Einstar-Key: {k}\r\n"));
        let remote = Arc::new(Remote { port, stays: !matches!(job, Job::Call { .. }), starting: own.then(|| Instant::now() + STARTING), watching: Mutex::default(), key });
        let kept = Arc::downgrade(&remote);
        std::thread::spawn(move || {
            while let Some(remote) = kept.upgrade() {
                remote.keep();
                drop(remote);
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        remote
    }

    fn watching(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        self.watching.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the viewer that someone still watches, until the scanner is stopped by anyone.
    /// When this program ends, however that happens, the lights go off a moment later.
    fn keep(&self) {
        let last = *self.watching();
        let Some(called) = last else { return };
        let on = called.elapsed() < FORGOTTEN && self.watch();
        let mut w = self.watching();
        // Unless something new was asked for meanwhile.
        if !on && *w == last {
            *w = None;
        }
    }

    /// Counts as someone who watches for a moment. False once the scanner is not meant to run.
    fn watch(&self) -> bool {
        let answer = self.send("/watch", "", Duration::from_secs(2));
        answer.ok().and_then(|(_, body)| serde_json::from_slice::<Value>(&body).ok()).is_none_or(|v| v["wanted"] != false)
    }

    fn send(&self, path: &str, body: &str, patience: Duration) -> Result<(u16, Vec<u8>), Value> {
        let at = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let mut out = loop {
            match TcpStream::connect_timeout(&at, Duration::from_secs(2)) {
                Ok(stream) => break stream,
                Err(_) if self.starting.is_some_and(|t| Instant::now() < t) => std::thread::sleep(Duration::from_millis(100)),
                Err(_) => {
                    return Err(error("unreachable", format!("no live view is running at 127.0.0.1:{}. Start it with einstar-probe --live, or connect with --headless to work on saved scans without it. Nothing was done", self.port)));
                }
            }
        };
        let lost = |e: std::io::Error| error("unreachable", format!("the live view did not answer ({e}). It may have done it or not; read the state before trying again"));
        // Looking at the state alone does not count as using the viewer.
        let method = if path == "/state" { "GET" } else { "POST" };
        let talk = |out: &mut TcpStream| -> std::io::Result<(u16, Vec<u8>)> {
            out.set_nodelay(true)?;
            out.set_read_timeout(Some(patience))?;
            write!(out, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{}\r\n{body}", self.port, body.len(), self.key)?;
            let bad = || std::io::Error::other("not a live view");
            let mut input = BufReader::new(out);
            let mut line = String::new();
            input.by_ref().take(1000).read_line(&mut line)?;
            let status = line.split(' ').nth(1).and_then(|s| s.parse().ok()).ok_or_else(bad)?;
            let mut length = 0;
            loop {
                line.clear();
                if input.by_ref().take(10_000).read_line(&mut line)? == 0 {
                    return Err(bad());
                }
                match line.trim_end().split_once(':') {
                    Some((name, value)) if name.eq_ignore_ascii_case("content-length") => length = value.trim().parse().ok().filter(|&n| n <= LONGEST).ok_or_else(bad)?,
                    None => break,
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            input.read_exact(&mut body)?;
            Ok((status, body))
        };
        talk(&mut out).map_err(lost)
    }
}

/// The process of the live view that runs on a port, if one does.
pub fn process(port: u16) -> Option<u32> {
    let remote = Remote { port, stays: false, starting: None, watching: Mutex::default(), key: String::new() };
    let (_, body) = remote.send("/state", "", Duration::from_secs(2)).ok()?;
    let answer: Value = serde_json::from_slice(&body).ok()?;
    answer["process"].as_u64()?.try_into().ok()
}

/// Passes a project file on to the program that runs on a port, whose window opens it.
pub fn hand(port: u16, file: &std::path::Path) -> Result<(), String> {
    let remote = Remote { port, stays: false, starting: None, watching: Mutex::default(), key: String::new() };
    let name: String = file.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
    match remote.send(&format!("/given?{name}"), "", Duration::from_secs(5)) {
        Ok((200 | 204, _)) => Ok(()),
        Ok((404, _)) => Err("The program that is running is an older one and cannot open project files. Close it, then open the file again".into()),
        Ok((_, why)) => Err(String::from_utf8_lossy(&why).into_owned()),
        Err(e) => Err(e["error"].as_str().unwrap_or("The running program did not answer").into()),
    }
}

/// The commands a request would run, and whether they were confirmed.
fn asked<'a>(path: &str, body: &'a Value) -> Vec<&'a str> {
    match path {
        "/command" => body["id"].as_str().into_iter().collect(),
        "/batch" => body["steps"].as_array().into_iter().flatten().filter_map(|s| s["id"].as_str()).collect(),
        _ => Vec::new(),
    }
}

impl Viewer for Remote {
    fn ask(&self, path: &str, body: &Value) -> Result<Value, Value> {
        let ids = asked(path, body);
        let lights = self.stays && body["confirm"] == true && ids.iter().any(|id| commands::find(id).is_ok_and(|c| c.mark == Mark::Lights));
        // Only its beginning counts: whoever began a long wait may be gone before it ends.
        if let Some(last) = self.watching().as_mut() {
            *last = Instant::now();
        }
        if lights {
            self.watch();
        }
        let answer = self.look(path, body);
        if lights && answer.is_ok() {
            *self.watching() = Some(Instant::now());
        }
        answer
    }
}

impl Remote {
    /// Asks without counting as a call of the agent.
    pub fn look(&self, path: &str, body: &Value) -> Result<Value, Value> {
        let text = body.to_string();
        if text.len() > server::LONGEST {
            return Err(error("bad", format!("this is too long; the limit is {} characters", server::LONGEST)));
        }
        let (status, body) = self.send(path, &text, Duration::from_secs_f64(LONGEST_WAIT + 60.0))?;
        match serde_json::from_slice(&body) {
            Ok(v) if status == 200 => Ok(v),
            Ok(v) => Err(v),
            Err(_) if status == 404 => Err(error("unreachable", format!("the live view at 127.0.0.1:{} is too old for this; close it and start it again", self.port))),
            Err(_) => Err(error("unreachable", format!("the live view answered {status}: {}", String::from_utf8_lossy(&body)))),
        }
    }
}

/// One request of a script: `{"id", "params", "confirm"}` or `{"steps", "confirm"}`. With
/// `out`, a picture goes into that file.
fn one(viewer: &dyn Viewer, mut line: Value) -> Result<Value, Value> {
    let out = line.as_object_mut().and_then(|l| l.remove("out"));
    let out = match &out {
        None => None,
        Some(file) => {
            let file = file.as_str().and_then(|f| std::path::absolute(f).ok()).ok_or_else(|| error("bad", "out must be a file name".into()))?;
            let file = commands::target(&file.to_string_lossy(), "png").map_err(|e| error(e.kind.name(), format!("out: {}", e.told())))?;
            if file.exists() {
                return Err(error("conflict", format!("{} is there already; give another name", file.display())));
            }
            Some(file)
        }
    };
    let mut v = viewer.ask(if line["steps"].is_null() { "/command" } else { "/batch" }, &line)?;
    if let Some(file) = out {
        let data = v["images"][0]["data"].as_str().and_then(picture::from_base64).ok_or_else(|| error("bad", "out goes with a command that gives a picture".into()))?;
        std::fs::File::create_new(&file).and_then(|mut f| f.write_all(&data)).map_err(|e| error("conflict", format!("{}: {e}", file.display())))?;
        v["images"] = json!(null);
        v["file"] = json!(file);
    }
    Ok(v)
}

/// What to do for a script or an agent, from the command line.
pub enum Job {
    /// The agent server on standard input and output.
    Mcp,
    /// One JSON request per line in, one JSON answer per line out.
    Shell,
    /// A single command.
    Call { id: String, with: Vec<String>, confirm: bool, out: Option<String> },
}

/// Parameters from the command line: JSON as a whole, `-` for JSON from standard input, or
/// `name=value`, where a value that is not JSON is text.
fn parameters(with: &[String]) -> Result<Value, String> {
    let mut all = json!({});
    for text in with {
        let part = if text == "-" {
            let mut read = String::new();
            std::io::stdin().read_to_string(&mut read).map_err(|e| e.to_string())?;
            serde_json::from_str(&read).map_err(|e| format!("not JSON: {e}"))?
        } else if text.starts_with('{') {
            serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?
        } else {
            let (name, value) = text.split_once('=').ok_or_else(|| format!("{text}: give name=value or JSON"))?;
            json!({ name: serde_json::from_str(value).unwrap_or_else(|_| json!(value)) })
        };
        let Value::Object(part) = part else { return Err("the parameters must be a JSON object".into()) };
        all.as_object_mut().expect("made above").extend(part);
    }
    Ok(all)
}

/// Does the job. Returns whether it went well.
pub fn run(job: &Job, viewer: &Arc<Remote>) -> bool {
    match job {
        Job::Mcp => crate::mcp::serve(viewer),
        Job::Shell => {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { return false };
                // PowerShell puts a mark in front of what it pipes.
                let line = line.trim_start_matches('\u{feff}').trim();
                if line.is_empty() {
                    continue;
                }
                let answer = match serde_json::from_str::<Value>(line) {
                    Ok(v) if v.is_object() => one(viewer.as_ref(), v),
                    Ok(_) => Err(error("bad", "each line must be a JSON object".into())),
                    Err(e) => Err(error("bad", format!("not JSON: {e}"))),
                };
                let answer = match answer {
                    Ok(v) => json!({ "ok": true, "result": v }),
                    Err(e) => json!({ "ok": false, "error": e["error"], "kind": e["kind"] }),
                };
                if writeln!(std::io::stdout(), "{answer}").is_err() {
                    return false;
                }
            }
            true
        }
        Job::Call { id, with, confirm, out } => {
            let answer = parameters(with).map_err(|e| error("bad", e)).and_then(|params| {
                let mut line = json!({ "id": id, "params": params, "confirm": confirm });
                if let Some(out) = out {
                    line["out"] = json!(out);
                }
                one(viewer.as_ref(), line)
            });
            let (Ok(v) | Err(v)) = &answer;
            println!("{v:#}");
            answer.is_ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_wait_does_not_keep_the_lights_on() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(crate::live::Shared::new());
        shared.lock().wanted = true;
        let served = shared.clone();
        std::thread::spawn(move || server::run(&served, std::path::Path::new("no such folder"), &listener));
        let remote = Remote::new(port, true, &Job::Shell);
        let before = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        *remote.watching() = Some(before);
        remote.look("/command", &json!({ "id": "state.read" })).unwrap();
        assert_eq!(*remote.watching(), Some(before));
        remote.ask("/command", &json!({ "id": "state.wait", "params": { "for": "lights_on", "timeout_s": 0.6 } })).unwrap();
        assert!(remote.watching().unwrap().elapsed() >= Duration::from_millis(600));
        // Forgotten: the next beat ends it, and so does a scanner that is not meant to run.
        *remote.watching() = Instant::now().checked_sub(FORGOTTEN);
        remote.keep();
        assert!(remote.watching().is_none());
        *remote.watching() = Some(Instant::now());
        remote.keep();
        assert!(remote.watching().is_some());
        shared.lock().wanted = false;
        remote.keep();
        assert!(remote.watching().is_none());
    }

    #[test]
    fn parameters_come_as_words_or_json() {
        let read = |with: &[&str]| parameters(&with.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(read(&["mm=0.5", "name=2026-01-02 03-04-05", "on=true"]).unwrap(), json!({ "mm": 0.5, "name": "2026-01-02 03-04-05", "on": true }));
        assert_eq!(read(&["{\"a\":[1,2]}", "b=x"]).unwrap(), json!({ "a": [1, 2], "b": "x" }));
        assert!(read(&["mm"]).is_err() && read(&["{oops"]).is_err());
    }
}
