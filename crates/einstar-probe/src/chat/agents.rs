//! Which agents there are on this computer. Each one found is asked for its version and nothing
//! else; whether it is signed in is guessed from whether its own file for that exists. The file
//! is not read.
//!
//! Adapted from SolidCraft (`crates/ui-egui/src/agent_chat/discover.rs`), Copyright (c) 2026 the
//! SolidCraft contributors, MIT OR Apache-2.0; see `vendor/solidcraft`.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Known {
    pub id: &'static str,
    pub name: &'static str,
    /// Names of its program, the best first.
    programs: &'static [&'static str],
    args: &'static [&'static str],
    pub install: &'static str,
    /// Where it keeps its sign-in, in the person's folder.
    sign_in: Option<&'static str>,
    /// A variable that moves that folder, and the name of the file there.
    moved: Option<(&'static str, &'static str)>,
    keys: &'static [&'static str],
    /// Its maker gave it up: used when it is there, but nobody is told to install it.
    retired: bool,
    /// `--version` gives its version.
    tells: bool,
}

const USUAL: Known = Known { id: "", name: "", programs: &[], args: &[], install: "", sign_in: None, moved: None, keys: &[], retired: false, tells: true };

pub const KNOWN: [Known; 10] = [
    Known {
        id: "claude", name: "Claude Code", programs: &["claude-agent-acp", "claude-code-acp"],
        install: "npm install -g @agentclientprotocol/claude-agent-acp",
        sign_in: Some(".claude/.credentials.json"), moved: Some(("CLAUDE_CONFIG_DIR", ".credentials.json")), keys: &["ANTHROPIC_API_KEY"], ..USUAL
    },
    Known {
        id: "codex", name: "Codex", programs: &["codex-acp"], install: "npm install -g @agentclientprotocol/codex-acp",
        sign_in: Some(".codex/auth.json"), moved: Some(("CODEX_HOME", "auth.json")), keys: &["OPENAI_API_KEY", "CODEX_API_KEY"], ..USUAL
    },
    Known {
        id: "antigravity", name: "Google Antigravity", programs: &["agy_acp_server", "agy"],
        install: "see agentclientprotocol.com/registry for the Antigravity server",
        sign_in: Some(".gemini/antigravity-acp/acp_token.json"), keys: &["GEMINI_API_KEY"], tells: false, ..USUAL
    },
    Known {
        id: "gemini", name: "Gemini CLI", programs: &["gemini"], args: &["--acp"], install: "npm install -g @google/gemini-cli",
        sign_in: Some(".gemini/oauth_creds.json"), keys: &["GEMINI_API_KEY", "GOOGLE_API_KEY"], retired: true, ..USUAL
    },
    Known {
        id: "opencode", name: "OpenCode", programs: &["opencode"], args: &["acp"], install: "npm install -g opencode-ai",
        sign_in: Some(".local/share/opencode/auth.json"), ..USUAL
    },
    Known {
        id: "grok", name: "XAI Grok", programs: &["grok"], args: &["agent", "stdio"], install: "see docs.x.ai/build/overview, then run: grok login",
        sign_in: Some(".grok/auth.json"), keys: &["XAI_API_KEY"], ..USUAL
    },
    Known { id: "copilot", name: "GitHub Copilot CLI", programs: &["copilot"], args: &["--acp"], install: "npm install -g @github/copilot", keys: &["GH_TOKEN", "GITHUB_TOKEN"], ..USUAL },
    Known {
        id: "qwen", name: "Qwen Code", programs: &["qwen"], args: &["--acp"], install: "npm install -g @qwen-code/qwen-code",
        sign_in: Some(".qwen/oauth_creds.json"), keys: &["DASHSCOPE_API_KEY"], ..USUAL
    },
    Known { id: "goose", name: "goose", programs: &["goose"], args: &["acp"], install: "see block.github.io/goose", ..USUAL },
    Known { id: "vibe", name: "Mistral Vibe", programs: &["vibe-acp"], install: "uv tool install mistral-vibe", keys: &["MISTRAL_API_KEY"], ..USUAL },
];

pub struct Found {
    pub id: &'static str,
    pub name: &'static str,
    pub argv: Vec<String>,
    pub version: Option<String>,
    /// Why it does not start.
    pub problem: Option<String>,
    pub sign_in: &'static str,
}

type Var<'a> = &'a dyn Fn(&str) -> Option<OsString>;

fn home(var: Var) -> Option<PathBuf> {
    var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// PATH and the usual places: a program started from an icon may not know all of them.
fn folders(var: Var) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = var("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = home(var) {
        all.extend([".local/bin", ".volta/bin", ".bun/bin", ".cargo/bin", ".grok/bin", "bin"].map(|d| home.join(d)));
    }
    if cfg!(windows) {
        all.extend(var("APPDATA").map(|d| PathBuf::from(d).join("npm")));
        all.extend(["ProgramFiles", "ProgramFiles(x86)"].into_iter().filter_map(var).map(|d| PathBuf::from(d).join("nodejs")));
        all.extend(var("NVM_SYMLINK").map(PathBuf::from));
    } else {
        all.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    }
    let mut seen = std::collections::HashSet::new();
    all.retain(|d| d.is_absolute() && seen.insert(d.clone()));
    all
}

/// npm puts a script for other systems beside the one Windows can start.
fn program(name: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    let ends: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };
    folders.iter().flat_map(|d| ends.iter().map(move |e| d.join(format!("{name}{e}")))).find(|p| p.is_file())
}

/// With the folders that were searched, so that the agent finds what it needs itself.
pub fn command_for(what: &Path) -> Command {
    let all = folders(&|n| std::env::var_os(n));
    // A name without a folder, as a person types it.
    let what = if what.components().count() == 1 { program(&what.to_string_lossy(), &all).unwrap_or_else(|| what.to_path_buf()) } else { what.to_path_buf() };
    let script = cfg!(windows) && what.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    let mut command = if script {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(&what);
        c
    } else {
        Command::new(&what)
    };
    if let Ok(path) = std::env::join_paths(all) {
        command.env("PATH", path);
    }
    command
}

/// Its version, or why it does not start. Neither when it takes too long.
fn version(what: &Path) -> (Option<String>, Option<String>) {
    const PATIENCE: Duration = Duration::from_secs(5);
    let mut command = command_for(what);
    super::process::hidden(&mut command);
    let mut child = match command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => return (None, Some(e.to_string())),
    };
    let begun = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if begun.elapsed() < PATIENCE => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                child.kill().ok();
                child.wait().ok();
                return (None, None);
            }
        }
    };
    // A helper of it that lives on may keep this open for ever.
    let first = |pipe: Option<Box<dyn Read + Send>>| {
        let (read, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.map(|p| p.take(64 * 1024).read_to_end(&mut bytes));
            read.send(bytes)
        });
        String::from_utf8_lossy(&done.recv_timeout(Duration::from_secs(1)).unwrap_or_default()).lines().map(str::trim).find(|l| !l.is_empty()).map(|l| super::acp::cut(l, 300))
    };
    let said = first(child.stdout.take().map(|p| Box::new(p) as _));
    if status.success() {
        let number = |l: &str| l.split_whitespace().find(|w| w.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit())).unwrap_or(l).to_string();
        return (said.as_deref().map(number), None);
    }
    (None, first(child.stderr.take().map(|p| Box::new(p) as _)).or(said).or_else(|| Some(status.to_string())))
}

fn signed_in(k: &Known, var: Var) -> &'static str {
    let moved = k.moved.and_then(|(name, file)| Some(PathBuf::from(var(name).filter(|v| !v.is_empty())?).join(file)));
    let file = moved.or_else(|| Some(home(var)?.join(k.sign_in?)));
    if file.as_ref().is_some_and(|f| f.is_file()) {
        "found"
    } else if k.keys.iter().any(|v| var(v).is_some_and(|x| !x.is_empty())) {
        "key"
    } else if file.is_some() {
        "none"
    } else {
        "unknown"
    }
}

/// Looks for all of them, each on a thread of its own as some take a second to answer.
pub fn look() -> (Vec<Found>, Vec<&'static Known>) {
    let var: Var = &|n| std::env::var_os(n);
    let all = folders(var);
    let there: Vec<(&Known, PathBuf)> = KNOWN.iter().filter_map(|k| Some((k, k.programs.iter().find_map(|p| program(p, &all))?))).collect();
    let missing = KNOWN.iter().filter(|k| !k.retired && !there.iter().any(|t| t.0.id == k.id)).collect();
    let found = std::thread::scope(|s| {
        let asked: Vec<_> = there.iter().map(|(k, path)| s.spawn(move || if k.tells { version(path) } else { (None, None) })).collect();
        let answers = asked.into_iter().map(|a| a.join().unwrap_or_default());
        there.iter().zip(answers).map(|((k, path), (version, problem))| {
            let mut argv = vec![path.to_string_lossy().into_owned()];
            argv.extend(k.args.iter().map(|a| a.to_string()));
            if path.file_stem().is_some_and(|s| s == "agy") {
                argv.push("acp".into());
            }
            Found { id: k.id, name: k.name, argv, version, problem, sign_in: signed_in(k, var) }
        }).collect()
    });
    (found, missing)
}

/// A command as it was typed: spaces separate, quotes hold together. No shell sees it.
pub fn words(line: &str) -> Vec<String> {
    let (mut out, mut word, mut quote, mut begun) = (Vec::new(), String::new(), None, false);
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => (quote, begun) = (Some(c), true),
            None if c.is_whitespace() => {
                if begun {
                    out.push(std::mem::take(&mut word));
                }
                begun = false;
            }
            None => {
                word.push(c);
                begun = true;
            }
        }
    }
    if begun {
        out.push(word);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_commands_become_words() {
        assert_eq!(words(r#" "C:\Program Files\a.exe" --acp 'x y' "" "#), [r"C:\Program Files\a.exe", "--acp", "x y", ""]);
        assert!(words("  ").is_empty());
    }

    #[test]
    fn signed_in_is_told_from_files_and_variables_alone() {
        let folder = std::env::temp_dir().join(format!("einstar-agents-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (k, f) = (&KNOWN[0], folder.clone());
        let var = |key: bool| { let f = f.clone(); move |n: &str| match n { "CLAUDE_CONFIG_DIR" => Some(f.clone().into_os_string()), "ANTHROPIC_API_KEY" if key => Some("x".into()), _ => None } };
        assert_eq!((signed_in(k, &var(false)), signed_in(k, &var(true))), ("none", "key"));
        std::fs::write(folder.join(".credentials.json"), "not looked into").unwrap();
        assert_eq!(signed_in(k, &var(true)), "found");
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(signed_in(&KNOWN[9], &|_| None), "unknown");
    }
}
