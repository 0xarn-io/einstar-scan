//! An agent as a program without a window. It starts helpers of its own, which have to end with
//! it: first its input is closed, which tells an agent to end, then Windows ends all that is
//! left. That also happens when this program ends in any way.
//!
//! Adapted from SolidCraft (`crates/ui-egui/src/agent_chat/process.rs`), Copyright (c) 2026 the
//! SolidCraft contributors, MIT OR Apache-2.0; see `vendor/solidcraft`.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

/// Longest line read from an agent. Pictures are in them.
const LONGEST: usize = 32 << 20;
/// So many of its last error lines are kept to explain why it ended.
const LAST_WORDS: usize = 20;
/// Time to end by itself.
const GRACE: Duration = Duration::from_millis(1200);

/// Agents that are being ended; the program waits for them before it ends itself.
static ENDING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

pub enum Told {
    Line(String),
    /// What an agent said that is no program.
    Event(super::Event),
    /// It ended; its last error output.
    Ended(String),
}

/// Holds a program and everything it starts; what is left of them ends with it.
struct Cage(isize);

#[repr(C)]
#[derive(Default)]
struct Limits {
    times: [i64; 2],
    flags: u32,
    sizes: [usize; 2],
    count: u32,
    affinity: usize,
    classes: [u32; 2],
    traffic: [u64; 6],
    memory: [usize; 4],
}

unsafe extern "system" {
    fn CreateJobObjectW(security: *const u8, name: *const u16) -> isize;
    fn SetInformationJobObject(job: isize, kind: i32, info: *const Limits, size: u32) -> i32;
    fn AssignProcessToJobObject(job: isize, process: isize) -> i32;
    fn CloseHandle(handle: isize) -> i32;
}

impl Cage {
    /// None if Windows does not want to; then only the program itself can be ended.
    fn around(child: &Child) -> Option<Cage> {
        use std::os::windows::io::AsRawHandle;
        const EXTENDED_LIMITS: i32 = 9;
        const END_WITH_HANDLE: u32 = 0x2000;
        let limits = Limits { flags: END_WITH_HANDLE, ..Limits::default() };
        // SAFETY: the handles are ours and open, and the limits have the layout Windows wants.
        unsafe {
            let cage = Cage(Some(CreateJobObjectW(std::ptr::null(), std::ptr::null())).filter(|h| *h != 0)?);
            let set = SetInformationJobObject(cage.0, EXTENDED_LIMITS, &limits, size_of::<Limits>() as u32) != 0;
            (set && AssignProcessToJobObject(cage.0, child.as_raw_handle() as isize) != 0).then_some(cage)
        }
    }
}

impl Drop for Cage {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

pub struct Process {
    child: Option<(Child, Option<Cage>)>,
    input: Option<Sender<String>>,
}

/// No black window flashes up.
pub fn hidden(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(NO_WINDOW);
}

fn end_all(mut child: Child, cage: Option<Cage>) {
    let until = Instant::now() + GRACE;
    let mut ended = false;
    while !ended && Instant::now() < until {
        ended = !matches!(child.try_wait(), Ok(None));
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(cage);
    child.kill().ok();
    child.wait().ok();
}

/// Waits until all agents that were told to end have ended.
pub fn settle() {
    let ending = std::mem::take(&mut *ENDING.lock().unwrap_or_else(PoisonError::into_inner));
    ending.into_iter().for_each(|e| { e.join().ok(); });
}

impl Process {
    pub fn start(argv: &[String], folder: &Path, told: impl Fn(Told) + Send + Sync + 'static) -> Result<Process, String> {
        let (program, args) = argv.split_first().ok_or("There is no command to start")?;
        let mut command = super::agents::command_for(Path::new(program));
        command.args(args).current_dir(folder).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // An agent that was started by another one behaves differently; this one was not.
        ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT", "CLAUDE_CODE_SESSION_ID"].into_iter().for_each(|n| {
            command.env_remove(n);
        });
        hidden(&mut command);
        let mut child = command.spawn().map_err(|e| format!("{program}: {e}"))?;
        let cage = Cage::around(&child);
        let (Some(mut stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
            return Err("It cannot be talked to".into());
        };
        let (input, lines) = channel::<String>();
        std::thread::spawn(move || {
            for line in lines {
                if writeln!(stdin, "{line}").and_then(|()| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let last = Arc::new(Mutex::new(VecDeque::new()));
        let words = last.clone();
        let errors = std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut w = words.lock().unwrap_or_else(PoisonError::into_inner);
                if w.len() == LAST_WORDS {
                    w.pop_front();
                }
                w.push_back(super::acp::cut(&line, 400));
            }
        });
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                match (&mut reader).take(LONGEST as u64).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if line.ends_with(b"\n") => told(Told::Line(String::from_utf8_lossy(&line).into_owned())),
                    // Too long, or cut off by its end: the rest of it makes no sense either.
                    Ok(_) => {
                        if reader.read_until(b'\n', &mut Vec::new()).is_err() {
                            break;
                        }
                    }
                }
            }
            // Its last words may still be on the way; a helper that lives on may keep them open.
            let until = Instant::now() + Duration::from_millis(500);
            while !errors.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            let w = last.lock().unwrap_or_else(PoisonError::into_inner);
            told(Told::Ended(w.iter().cloned().collect::<Vec<_>>().join("\n")));
        });
        Ok(Process { child: Some((child, cage)), input: Some(input) })
    }

    pub fn send(&self, message: &Value) {
        if let Some(input) = &self.input {
            input.send(message.to_string()).ok();
        }
    }

    /// Ends it and everything it started, without waiting for that.
    pub fn end(&mut self) {
        self.input = None;
        if let Some((child, cage)) = self.child.take() {
            let mut ending = ENDING.lock().unwrap_or_else(PoisonError::into_inner);
            ending.retain(|e| !e.is_finished());
            ending.push(std::thread::spawn(move || end_all(child, cage)));
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agent can end before its helpers do; they end with it all the same.
    #[test]
    fn nothing_it_started_is_left() {
        let folder = std::env::temp_dir().join(format!("einstar-process-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let held = folder.join("held.txt");
        let argv = ["cmd", "/c", "start /b ping -n 600 127.0.0.1 > held.txt & ping -n 2 127.0.0.1 > nul"].map(String::from);
        let (told, ended) = channel();
        let mut process = Process::start(&argv, &folder, move |t| { told.send(t).ok(); }).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let until = Instant::now() + Duration::from_secs(60);
        while !held.exists() || std::fs::remove_file(&held).is_ok() {
            assert!(Instant::now() < until, "the helper does not run");
            std::thread::sleep(Duration::from_millis(20));
        }
        process.end();
        settle();
        let until = Instant::now() + Duration::from_secs(60);
        while std::fs::remove_file(&held).is_err() {
            assert!(Instant::now() < until, "the helper still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(ended);
        std::fs::remove_dir_all(&folder).ok();
    }
}
