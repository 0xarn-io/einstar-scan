//! The assistant: a card where the person talks to an agent that works the program. It follows
//! SolidCraft's own (`crates/ui-egui/src/agent_chat/panel.rs`) and is drawn with the same kit.
//! The program finds and runs the agents and keeps the conversation; here is only what it looks
//! like and what was pressed.

use std::collections::HashMap;
use std::path::PathBuf;

use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, vec2, Align, CornerRadius, FontId, Id, Key, Layout, Modifiers, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder};
use serde_json::{json, Value};
use solidcraft_theme::{composite, contrast_ratio, Tokens};
use solidcraft_ui_kit::type_face::{semibold, RichTextExt as _};
use solidcraft_ui_kit::{self as ui_kit, AssistantEntryState, AssistantTone, AssistantToolState, BackingTooltipExt as _, Button};

use crate::camera::{self, M4};
use crate::markdown::{self, Block, Span};
use crate::status::{Status, Workspace};
use crate::themes::readable;

/// As long as a message may be, in letters.
const LONGEST: usize = 20_000;
/// So many steps in a row are shown one by one; more fold into one line once they are done.
const STEPS: usize = 4;
/// So many of the last parts are drawn, until earlier ones are asked for.
const LATEST: usize = 200;
/// How much of one answer is read for its layout; what comes after is plain. An endless one must
/// not hold up the window.
const LAID_OUT: usize = 16_000;
/// A question must have stood still for so long, in seconds, before it can be answered with yes:
/// a second click on the one before must not say yes to one nobody has read.
const READ: f64 = 0.7;
/// The fold of the agents that are not installed, beside those of the conversation.
const MISSING: (usize, bool) = (usize::MAX, false);
/// The fold of the agents one could talk to instead.
const OTHERS: (usize, bool) = (usize::MAX, true);
/// The agent that needs a key instead of a sign-in.
const KEYED: &str = "api";
/// As long as the person's own instructions may be, in bytes.
const INSTRUCTIONS: usize = 8000;
const ASKS: [(&str, &str, &str); 3] = [
    ("ask", "Ask first", "Asks before every change"),
    ("edits", "Make edits", "Changes settings freely, asks before lights, files and replacing"),
    ("all", "Do everything", "Asks only before deleting scans and projects, or opening to the network"),
];
/// Stands under "Do everything" wherever that is chosen.
const WARNING: &str = "The agent can switch the scanner's bright and infrared lights on, and overwrite, export and replace, without asking you. It asks only before it deletes a scan or a project, or lets others on the network send places. Use it only with an agent you trust.";
/// The same once a conversation needs the room.
const WARNED: &str = "Asks only before deleting a scan or a project, or letting others on the network send places: it switches the bright and infrared lights on, overwrites, exports and replaces by itself.";

/// What the person set about the card itself. Kept with the other preferences.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wishes {
    /// Its button is in the title bar.
    pub button: bool,
    /// The agent is started with the program.
    pub connect: bool,
    /// What it thinks is folded.
    pub folded: bool,
}

impl Default for Wishes {
    fn default() -> Self {
        Wishes { button: true, connect: false, folded: true }
    }
}

impl Wishes {
    pub fn write(&self) -> Value {
        json!({ "button": self.button, "connect": self.connect, "folded": self.folded })
    }

    /// What is not there stays as it is.
    pub fn read(&mut self, v: &Value) {
        for (key, now) in [("button", &mut self.button), ("connect", &mut self.connect), ("folded", &mut self.folded)] {
            *now = v[key].as_bool().unwrap_or(*now);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Off,
    Starting,
    Ready,
    Busy,
    Auth,
    Ended,
    Failed,
}

impl State {
    fn read(word: &str) -> State {
        match word {
            "starting" => State::Starting,
            "ready" => State::Ready,
            "busy" => State::Busy,
            "auth" => State::Auth,
            "ended" => State::Ended,
            "failed" => State::Failed,
            _ => State::Off,
        }
    }

    fn label(self) -> (&'static str, AssistantTone) {
        match self {
            State::Off => ("Not connected", AssistantTone::Neutral),
            State::Starting => ("Starting…", AssistantTone::Working),
            State::Ready => ("Ready", AssistantTone::Success),
            State::Busy => ("Working…", AssistantTone::Working),
            State::Auth => ("Sign-in needed", AssistantTone::Warning),
            State::Ended => ("Stopped", AssistantTone::Error),
            State::Failed => ("No connection", AssistantTone::Error),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Kind {
    User,
    Agent,
    Thought,
    Tool,
    Ask,
    #[default]
    Note,
}

/// A place on the scan that an answer names, to look at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub at: [f64; 3],
    /// How many mm fit across.
    pub width: f64,
    /// Degrees to the right of the front, and up; None: from where one looks now.
    pub from: Option<[f64; 2]>,
    /// The scan it was said about.
    pub scan: u64,
}

impl Place {
    /// Of a link such as `view:12,-3,40.5,60,90,20`, of which the first three have to be there.
    fn read(url: &str) -> Option<Place> {
        let numbers: Vec<f64> = url.strip_prefix("view:")?.split(',').map(|n| n.parse().ok().filter(|n: &f64| n.abs() < 1e6)).collect::<Option<_>>()?;
        let at = numbers.get(..3)?.try_into().ok()?;
        let width = numbers.get(3).copied().filter(|w| *w >= 1.0).unwrap_or(60.0);
        Some(Place { at, width, from: numbers.get(4..6).map(|a| [a[0], a[1]]), scan: 0 })
    }
}

impl Place {
    /// The same place of a scan that stood there when it was named and was moved since.
    fn moved(self, then: Option<M4>, now: Option<M4>) -> Place {
        match (then, now) {
            (Some(then), Some(now)) if then != now => {
                let by = camera::multiply(&now, &camera::undone(&then));
                Place { at: camera::place(&by, self.at), from: self.from.map(|from| camera::looking_along(&by, from)), ..self }
            }
            _ => self,
        }
    }
}

/// What one could ask for next, and whether the picture of the view goes along.
type Start = (&'static str, bool);

const PACK: Start = ("Make a pack for another agent", false);

/// What is sent for it: its photos may show more than the person thinks of.
const PACK_TEXT: &str = "Make a pack of this scan for another agent. First tell me that it holds photos cropped to the object, in which what stood right behind it can show, and offer to leave them out.";

/// Good first questions about what is open.
fn starts(s: &Status) -> &'static [Start] {
    const LOOK: Start = ("Measure the hole I am looking at", true);
    let scan = &s.scan;
    if scan.model.is_none() {
        &[]
    } else if s.running() {
        &[("What is still missing?", false), ("Is the distance good?", false), ("Why does it lose its place?", false)]
    } else if s.workspace == Workspace::Inspection && scan.comparing.as_ref().is_some_and(|c| c.found.is_some()) {
        &[("Where is it off the most?", false), ("Is the scan good enough to tell?", false), LOOK]
    } else if s.shown() {
        &[("What do you see here?", true), ("How large is it?", false), LOOK, PACK]
    } else if s.finished() {
        &[("What is wrong with this mesh?", false), ("Make it ready for printing", false), LOOK, PACK]
    } else {
        &[("What is wrong with this scan?", false), ("Clean it up and make a mesh", false), ("Make it ready for printing", false), LOOK]
    }
}

/// One part of the conversation.
#[derive(Debug, Default)]
struct Item {
    kind: Kind,
    text: String,
    /// What an agent said, ready to be laid out.
    blocks: Vec<Block>,
    /// Of a step: waiting, running, done or failed.
    status: String,
    input: Option<String>,
    output: Option<String>,
    /// Of a question.
    id: u64,
    /// The small print under it.
    detail: Option<String>,
    /// What a yes does: `lights`, `replaces`, `files`, `changes`, or `own` for a tool of the agent.
    about: String,
    always: bool,
    answer: Option<String>,
    error: bool,
    queued: bool,
    /// It was never sent: everything was stopped before.
    dropped: bool,
    picture: bool,
    /// It asks what the part is, for its pack.
    pack: bool,
    /// Of a step: how many changes go when this one is taken back now; 0 if it cannot be.
    undo: u64,
    undone: bool,
    /// Of a step: the file or folder it wrote.
    made: Option<PathBuf>,
    /// The scan that was open when it was said, and where a person had put it.
    scan: u64,
    stood: Option<M4>,
}

impl Item {
    fn read(v: &Value) -> Item {
        let text = |key: &str| v[key].as_str().map(str::to_string);
        let kind = match v["kind"].as_str() {
            Some("user") => Kind::User,
            Some("agent") => Kind::Agent,
            Some("thought") => Kind::Thought,
            Some("tool") => Kind::Tool,
            Some("ask") => Kind::Ask,
            _ => Kind::Note,
        };
        let said = text("text").unwrap_or_default();
        Item {
            kind,
            blocks: if kind == Kind::Agent { laid_out(&said) } else { Vec::new() },
            text: said,
            status: text("status").unwrap_or_default(),
            input: text("input"),
            output: text("output"),
            id: v["id"].as_u64().unwrap_or(0),
            detail: text("detail"),
            about: words(&v["about"]),
            always: v["always"] == true,
            answer: text("answer"),
            error: v["error"] == true,
            queued: v["queued"] == true,
            dropped: v["dropped"] == true,
            picture: v["picture"] == true,
            pack: v["for"] == "pack",
            undo: v["undo"].as_u64().unwrap_or(0),
            undone: v["undone"] == true,
            made: v["made"].as_str().map(PathBuf::from),
            scan: 0,
            stood: None,
        }
    }

    fn open_question(&self) -> bool {
        self.kind == Kind::Ask && self.answer.is_none()
    }
}

struct Agent {
    id: String,
    name: String,
    /// Its version, or why it does not start.
    detail: String,
    starts: bool,
    /// `found`, `key`, `none` or `unknown`.
    login: String,
    /// It has a shell or files of its own, which this program cannot hold back.
    own_tools: bool,
    /// What it may do without asking; empty: as all others.
    permission: String,
    /// The person added it.
    added: bool,
    testing: bool,
    tested: Option<String>,
}

impl Agent {
    fn read(a: &Value) -> Agent {
        Agent {
            id: words(&a["id"]),
            name: words(&a["name"]),
            detail: words(&a["detail"]),
            starts: a["starts"] != false,
            login: words(&a["login"]),
            own_tools: a["own_tools"] == true,
            permission: words(&a["permission"]),
            added: a["added"] == true,
            testing: a["testing"] == true,
            tested: a["tested"].as_str().map(str::to_string),
        }
    }
}

/// A way to sign in: with a command for a terminal, or done by the agent itself.
struct Login {
    id: String,
    name: String,
    command: Option<String>,
}

/// Something the chosen agent lets one choose, such as its model.
struct Choice {
    id: String,
    name: String,
    value: String,
    /// Value, name and what it is about.
    options: Vec<[String; 3]>,
}

impl Choice {
    /// What is chosen now, by its name.
    fn now(&self) -> &str {
        self.options.iter().find(|o| o[0] == self.value).map_or(&self.value, |o| &o[1]).trim_end_matches(" (recommended)")
    }

    /// As it stands on its button: some values alone do not say what is off, and with the usual
    /// one the name is enough.
    fn label(&self) -> String {
        match self.now() {
            "Default" => self.name.clone(),
            now @ ("On" | "Off") => format!("{}: {now}", self.name),
            now => now.to_string(),
        }
    }

    fn full(&self) -> String {
        format!("{}: {}", self.name, self.now())
    }

    /// Its rows in an open menu, which may be wider than the button it belongs to.
    fn pick(&self, ui: &mut Ui, chosen: &mut Option<(String, String)>) {
        let widest = self.options.iter().map(|o| wide(ui, &o[1])).fold(wide(ui, &self.name), f32::max) + Tokens::get().space_24;
        let width = widest.clamp(ui.available_width(), ui.available_width().max(280.0));
        ui.set_max_width(width);
        ui.set_min_width(width);
        for [value, name, about] in &self.options {
            let row = ui_kit::list_picker(ui, value, name, *value == self.value);
            if if about.is_empty() { row } else { row.on_hover_text(about) }.clicked() {
                *chosen = Some((self.id.clone(), value.clone()));
            }
        }
    }
}

/// How wide this is on a button.
fn wide(ui: &Ui, text: &str) -> f32 {
    let t = Tokens::get();
    ui.painter().layout_no_wrap(text.into(), FontId::proportional(t.font_label), t.text).size().x
}

/// An open question on the screen.
struct Standing {
    /// Where it is drawn, and since when.
    top: f32,
    since: f64,
    /// Since when its beginning is on the screen.
    begins: Option<f64>,
    /// Its beginning was seen, and its text to the end.
    begun: bool,
    whole: bool,
}

#[derive(Default)]
pub struct Chat {
    /// This program has an assistant.
    pub there: bool,
    pub open: bool,
    pub width: f32,
    talk: Option<u64>,
    state: State,
    why: Option<String>,
    looking: bool,
    agents: Vec<Agent>,
    /// Agents that are not installed: name and how to get them.
    missing: Vec<[String; 2]>,
    agent: Option<String>,
    login: Option<String>,
    logins: Vec<Login>,
    /// The agent it begins with.
    usual: Option<String>,
    /// What it never asks for again: what, its name, and for which agent.
    allowed: Vec<[String; 3]>,
    /// The person's own instructions: as the program has them, and as they are being written.
    instructions: String,
    writing: String,
    /// The instructions that were sent last, until the program has them.
    sent: Option<String>,
    /// Its page in Preferences was drawn.
    paged: bool,
    /// The agent that is being added, its name and its command, once that was asked for.
    adding: Option<[String; 2]>,
    /// The key being typed. Gone once it was sent.
    key: String,
    /// Its settings are wanted.
    pub wants: bool,
    /// From where the 3D view is seen, for the picture that goes along.
    pub view: Value,
    /// There is a model to take a picture of.
    pub model: bool,
    /// What one could begin with, and the scan that is open, and where a person has put it.
    starts: &'static [Start],
    scan: u64,
    stood: Option<M4>,
    /// The place in an answer that was pressed.
    pub go: Option<Place>,
    /// The part is being described for its pack: its message is at this place or after it.
    describing: Option<usize>,
    /// What came of that: the text, or why there is none.
    pub described: Option<Result<String, String>>,
    /// An answer that is to go into the question before a pack.
    pub to_pack: Option<String>,
    /// The file or folder that was asked to be shown.
    pub show: Option<PathBuf>,
    /// Whether the program can make a pack for an agent.
    packs: bool,
    choices: Vec<Choice>,
    permission: String,
    privacy: String,
    /// A message may be sent while it works, and waits.
    queues: bool,
    items: Vec<Item>,
    /// The message that is being written, and whether a picture of the 3D view goes with it.
    draft: String,
    picture: bool,
    /// Which steps and thoughts were folded or unfolded by hand.
    folds: HashMap<(usize, bool), bool>,
    /// The question whether the conversation may go is open; with the agent to talk to then, if
    /// it is for another one.
    clearing: Option<Option<String>>,
    standing: HashMap<u64, Standing>,
    /// How many parts are drawn, above the usual.
    earlier: usize,
    /// Enter was pressed in the message box.
    enter: bool,
    /// The last click was in this card.
    pub touched: bool,
    /// How high the part with the message box was.
    foot: f32,
    /// Agents were looked for since the program started, and which there are is known.
    looked: bool,
    known: bool,
    /// What the person set about it.
    pub wishes: Wishes,
    /// It was seen to whether the agent is to start with the program.
    begun: bool,
    /// A question has come that may be out of sight.
    jump: bool,
    /// How full the conversation is, and how much the agent can keep in mind.
    used: Option<[u64; 2]>,
}

/// Whether the agent can say what a part is before it is packed.
#[derive(Debug, PartialEq)]
pub enum Help {
    /// There is no assistant.
    None,
    /// Why not now.
    No(String),
    /// Who would, and whether that costs the person's own money.
    Ready(String, bool),
    Works,
}

/// An answer without the links to places, which mean nothing outside the panel.
fn unlinked(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some((before, after)) = rest.split_once("](view:") {
        let Some((start, (_, end))) = before.rfind('[').zip(after.split_once(')')) else { break };
        out.push_str(&before[..start]);
        out.push_str(&before[start + 1..]);
        rest = end;
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// What the panel has the program do: true if it did.
type Tell<'a> = &'a mut dyn FnMut(&str, Value) -> bool;

fn words(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn list<'a>(v: &'a Value) -> impl Iterator<Item = &'a Value> {
    v.as_array().into_iter().flatten()
}

fn laid_out(said: &str) -> Vec<Block> {
    let end = said.char_indices().nth(LAID_OUT).map_or(said.len(), |(end, _)| end);
    let mut blocks = markdown::parse(&said[..end]);
    if end < said.len() {
        blocks.push(Block::Paragraph(vec![Span::Text(said[end..].into())]));
    }
    blocks
}

fn input_id() -> Id {
    Id::unique("assistant message")
}

impl Chat {
    /// Takes what the program says: everything about it, and the parts that are new or changed.
    pub fn take(&mut self, v: &Value) {
        let first = !std::mem::replace(&mut self.there, v.is_object());
        if !self.there {
            self.open = false;
            return;
        }
        // Whether it was open when the program last ended.
        if first {
            self.open = v["panel"]["open"] == true;
            self.width = v["panel"]["width"].as_f64().map_or(320.0, |w| w.clamp(240.0, 1200.0) as f32);
        }
        let talk = v["talk"].as_u64();
        if self.talk != talk {
            (self.talk, self.clearing, self.earlier) = (talk, None, 0);
            if self.describing.take().is_some() {
                self.described = Some(Err("The conversation was ended".into()));
            }
            self.items.clear();
            self.folds.clear();
            self.standing.clear();
        }
        self.state = State::read(v["state"].as_str().unwrap_or_default());
        self.why = v["why"].as_str().map(str::to_string);
        // Looking can be over before the window hears that it began.
        self.known |= v["looking"] != true && (self.looking || list(&v["missing"]).next().is_some());
        self.looking = v["looking"] == true;
        self.agents = list(&v["agents"]).map(Agent::read).collect();
        self.missing = list(&v["missing"]).map(|a| [words(&a["name"]), words(&a["install"])]).collect();
        self.packs = v["packs"] == true;
        self.agent = v["agent"].as_str().map(str::to_string);
        self.login = v["login"].as_str().map(str::to_string);
        self.logins = list(&v["logins"]).map(|l| Login { id: words(&l["id"]), name: words(&l["name"]), command: l["command"].as_str().map(str::to_string) }).collect();
        self.usual = v["default"].as_str().map(str::to_string);
        self.allowed = list(&v["allowed"]).map(|a| [words(&a["id"]), words(&a["name"]), words(&a["agent"])]).collect();
        // What is being written stays when something else changed.
        let instructions = words(&v["instructions"]);
        if self.writing == self.instructions {
            self.writing.clone_from(&instructions);
        }
        self.instructions = instructions;
        if self.writing == self.instructions {
            self.sent = None;
        }
        self.choices = list(&v["choices"])
            .map(|c| Choice {
                id: words(&c["id"]),
                name: words(&c["name"]),
                value: words(&c["value"]),
                options: list(&c["options"]).map(|o| [words(&o["value"]), words(&o["name"]), words(&o["about"])]).collect(),
            })
            .collect();
        self.permission = words(&v["permission"]);
        self.privacy = words(&v["privacy"]);
        self.queues = v["queue"] == true;
        self.used = v["used"]["tokens"].as_u64().zip(v["used"]["of"].as_u64()).map(|(n, of)| [n, of]);
        for item in list(&v["items"]) {
            // One that is further on than it can be would only waste memory.
            let Some(n) = item["n"].as_u64().map(|n| n as usize).filter(|n| *n <= self.items.len() + 1000) else { continue };
            if n >= self.items.len() {
                self.items.resize_with(n + 1, Item::default);
            }
            let mut item = Item::read(item);
            // What is written on belongs to the scan it was begun on.
            (item.scan, item.stood) = if self.items[n].text.is_empty() { (self.scan, self.stood) } else { (self.items[n].scan, self.items[n].stood) };
            self.jump |= item.open_question() && !self.items[n].open_question();
            // Another question in its place has to be read first.
            if self.items[n].text != item.text {
                self.standing.remove(&item.id);
            }
            self.items[n] = item;
        }
        if let Some(count) = v["count"].as_u64() {
            self.items.truncate(count as usize);
        }
        if let Some(done) = self.describing.and_then(|from| self.description(from)) {
            (self.describing, self.described) = (None, Some(done));
        }
    }

    /// What came of the message that is at `from` or after it, once it is answered.
    fn description(&self, from: usize) -> Option<Result<String, String>> {
        let n = from + self.items.iter().skip(from).position(|i| i.pack)?;
        if self.items[n].dropped {
            return Some(Err("It was stopped".into()));
        }
        match self.state {
            State::Auth | State::Ended | State::Failed => return Some(Err(self.why.clone().unwrap_or_else(|| "The agent could not answer".into()))),
            State::Ready if !self.items[n].queued => {}
            _ => return None,
        }
        let after = || self.items[n + 1..].iter().take_while(|i| i.kind != Kind::User);
        if let Some(note) = after().find(|i| i.kind == Kind::Note && i.error) {
            return Some(Err(note.text.clone()));
        }
        // What it said before it tried something was not the answer yet.
        let tried = after().collect::<Vec<_>>().iter().rposition(|i| matches!(i.kind, Kind::Tool | Kind::Ask)).map_or(0, |k| k + 1);
        let said: Vec<String> = after().skip(tried).filter(|i| i.kind == Kind::Agent).map(|i| unlinked(&i.text)).collect();
        let said = said.join("\n\n");
        Some(if said.is_empty() { Err("The agent said nothing".into()) } else { Ok(said) })
    }

    pub fn help(&self) -> Help {
        let Some(a) = self.chosen().filter(|a| self.state != State::Off || Some(&a.id) == self.usual.as_ref()) else {
            return match self {
                Chat { there: false, .. } => Help::None,
                Chat { looking: true, .. } => Help::No("Looking for agents…".into()),
                _ => Help::No("Choose an agent in the Assistant panel first".into()),
            };
        };
        match self.state {
            _ if self.describing.is_some() => Help::Works,
            State::Busy | State::Starting => Help::No("The Assistant is busy with something else".into()),
            _ if self.state == State::Ready || self.settled() => Help::Ready(a.name.clone(), a.id == KEYED),
            _ => Help::No(format!("{} is not ready: see to it in the Assistant panel first", a.name)),
        }
    }

    /// Has the agents looked for, if that was not done yet.
    pub fn look(&mut self, tell: Tell<'_>) {
        if self.there && !std::mem::replace(&mut self.looked, true) {
            tell("look", json!({}));
        }
    }

    /// Asks the agent what this part is, as a message like any other. `typed` is what the person
    /// wrote about it already.
    pub fn describe(&mut self, typed: &str, tell: Tell<'_>) {
        if !matches!(self.help(), Help::Ready(..)) {
            return;
        }
        let text = if typed.is_empty() { "Describe this part for the pack.".to_string() } else { format!("Describe this part for the pack. I wrote about it:\n\n{typed}") };
        let mut with = json!({ "text": text, "picture": self.model, "for": "pack" });
        if self.model && self.view.is_object() {
            with["view"] = self.view.clone();
        }
        self.described = None;
        if tell("say", with) {
            self.describing = Some(self.items.len());
        }
    }

    /// Stops that; what was said stays in the panel.
    pub fn leave_description(&mut self, tell: Tell<'_>) {
        if self.describing.take().is_some() {
            tell("stop", json!({}));
        }
    }

    /// What is open now.
    pub fn follow(&mut self, s: &Status) {
        (self.model, self.starts, self.scan, self.stood) = (s.scan.model.is_some(), starts(s), s.scan.start, s.scan.stands.place);
    }

    /// The one that is talked to, if it is there.
    fn chosen(&self) -> Option<&Agent> {
        self.agents.iter().find(|a| Some(&a.id) == self.agent.as_ref())
    }

    /// What it may do without asking: agents may have a level of their own.
    fn level(&self) -> &str {
        self.chosen().map(|a| a.permission.as_str()).filter(|p| !p.is_empty()).unwrap_or(&self.permission)
    }

    /// Starts the agent with the program, if that is wished for. Never another one than was
    /// used last: nothing may reach an agent the person did not choose.
    pub fn begin(&mut self, tell: Tell<'_>) {
        if !self.there || self.begun {
            return;
        }
        if !self.wishes.connect {
            self.begun = true;
            return;
        }
        if !std::mem::replace(&mut self.looked, true) {
            tell("look", json!({}));
        }
        if self.known {
            self.begun = true;
            if self.state == State::Off && self.agent.is_some() && self.agent == self.usual && self.chosen().is_some_and(|a| a.starts && a.login != "none") {
                tell("start", json!({}));
            }
        }
    }

    fn waiting(&self) -> usize {
        self.items.iter().filter(|i| i.open_question()).count()
    }

    /// What its button in the title bar shows.
    pub fn sign(&self) -> AssistantEntryState {
        match (self.waiting(), self.state) {
            (0, State::Busy | State::Starting) => AssistantEntryState::Busy,
            (0, State::Ready) => AssistantEntryState::Ready,
            (0, State::Auth) => AssistantEntryState::NeedsAuth,
            (0, State::Ended | State::Failed) => AssistantEntryState::Stopped,
            (0, State::Off) => AssistantEntryState::Quiet,
            (n, _) => AssistantEntryState::Waiting(n),
        }
    }

    /// Opens or closes the card.
    pub fn toggle(&mut self, ctx: &egui::Context, tell: Tell<'_>) {
        self.open = !self.open;
        self.remember(tell);
        if self.open {
            self.touched = true;
            ctx.memory_mut(|m| m.request_focus(input_id()));
        } else {
            ctx.memory_mut(|m| m.surrender_focus(input_id()));
        }
    }

    /// The panel was made wider or narrower.
    pub fn resized(&mut self, width: f32, tell: Tell<'_>) {
        if self.there && (self.width - width).abs() >= 1.0 {
            self.width = width;
            self.remember(tell);
        }
    }

    /// Has the program keep how the card is left.
    fn remember(&mut self, tell: Tell<'_>) {
        tell("panel", json!({ "open": self.open, "width": self.width.round() }));
    }

    /// Takes the keys that are meant for the message box, before anything else sees them. `free`:
    /// nothing lies over the card.
    pub fn keys(&mut self, ctx: &egui::Context, free: bool, tell: Tell<'_>) {
        self.enter = false;
        if !self.open {
            return;
        }
        if !ctx.memory(|m| m.has_focus(input_id())) {
            // Esc stops it also after a click beside the box.
            let here = free && self.touched && self.state == State::Busy && ctx.memory(|m| m.focused().is_none());
            if here && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                tell("stop", json!({}));
            }
            return;
        }
        // Whoever leaves the box with Esc may type on: that is not for the window's keys.
        self.touched = true;
        let (enter, escape) = ctx.input_mut(|i| {
            let before = i.events.len();
            i.events.retain(|e| !matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, modifiers, .. } if !modifiers.shift && !modifiers.alt));
            (i.events.len() != before, i.consume_key(Modifiers::NONE, Key::Escape))
        });
        // Sent once the box has taken in what was typed before it.
        self.enter = enter;
        if escape {
            match self.state {
                State::Busy => {
                    tell("stop", json!({}));
                }
                _ => ctx.memory_mut(|m| m.surrender_focus(input_id())),
            }
        }
    }

    /// Whether there is a message and someone to send it to.
    fn can_say(&self) -> bool {
        let heard = match self.state {
            State::Ready => true,
            // The first message starts the agent.
            State::Off | State::Ended | State::Failed => self.agent.is_some(),
            State::Busy | State::Starting => self.queues,
            _ => false,
        };
        heard && !self.draft.trim().is_empty()
    }

    fn say(&mut self, tell: Tell<'_>) {
        // What could not be sent stays to be sent again.
        let mut with = json!({ "text": self.draft.trim(), "picture": self.picture && self.model });
        if self.picture && self.model && self.view.is_object() {
            with["view"] = self.view.clone();
        }
        if self.can_say() && tell("say", with) {
            self.draft.clear();
        }
    }

    /// Something was said in this conversation.
    pub fn some(&self) -> bool {
        !self.items.is_empty()
    }

    /// Asks whether to begin a new one.
    pub fn clear(&mut self) {
        self.clearing = Some(None);
    }

    pub fn panel(&mut self, ui: &mut Ui, tell: Tell<'_>) {
        ui.spacing_mut().item_spacing.y = Tokens::get().space_6;
        // The way with a key is always in the list, so a list that is not empty says nothing.
        if !std::mem::replace(&mut self.looked, true) && !self.looking {
            tell("look", json!({}));
        }
        self.agent_row(ui, tell);
        if let Some(other) = self.clearing.clone() {
            let name = other.as_ref().and_then(|id| self.agents.iter().find(|a| a.id == *id)).map(|a| a.name.as_str());
            let ask = name.map_or("Begin a new conversation? This one goes away.".to_string(), |name| format!("Talk to {name}? This conversation goes away."));
            ui_kit::assistant_banner(ui, AssistantTone::Neutral, |ui| {
                ui.add(egui::Label::new(ask).wrap());
                ui.horizontal(|ui| {
                    if ui_kit::primary_button(ui, "New conversation").clicked() {
                        let done = match &other {
                            Some(id) => tell("agent", json!({ "id": id })),
                            None => tell("new", json!({})),
                        };
                        if done {
                            self.clearing = None;
                        }
                    }
                    if ui_kit::button(ui, "Keep it", Button::Normal).clicked() {
                        self.clearing = None;
                    }
                });
            });
        }
        // The message box is at the bottom and grows upwards; the conversation takes the rest.
        let room = ui.available_rect_before_wrap();
        let split = (room.bottom() - self.foot).clamp(room.top(), room.bottom());
        let mut foot = ui.new_child(UiBuilder::new().id_salt("foot").max_rect(Rect::from_min_max(pos2(room.left(), split), room.max)).layout(Layout::top_down(Align::Min)));
        self.composer(&mut foot, room.height(), tell);
        let needs = foot.min_rect().height().ceil() + Tokens::get().space_6;
        if (needs - self.foot).abs() > 0.5 {
            self.foot = needs;
            ui.ctx().request_discard("the message box changed its height");
        }
        // What is scrolled away ends at a line, not in the middle of nowhere.
        if !self.items.is_empty() {
            let t = Tokens::get();
            ui.painter().hline(room.x_range(), room.top(), Stroke::new(1.0, t.border));
        }
        let above = Rect::from_min_max(pos2(room.left(), room.top() + 1.0), pos2(room.right(), split));
        let mut above = ui.new_child(UiBuilder::new().id_salt("conversation").max_rect(above).layout(Layout::top_down(Align::Min)));
        above.set_clip_rect(ui.clip_rect().intersect(above.max_rect()));
        // The introduction begins at its top; what is said stands at its end.
        let talks = !self.items.is_empty();
        ScrollArea::vertical().id_salt(("conversation", talks)).auto_shrink([false, false]).stick_to_bottom(talks).show(&mut above, |ui| {
            ui.spacing_mut().item_spacing.y = Tokens::get().space_8;
            // Beside the scroll bar.
            ui.set_width(ui.available_width() - Tokens::get().space_4);
            self.conversation(ui, tell);
        });
    }

    /// Who one talks to, how that is going, and what else can be chosen about it.
    fn agent_row(&mut self, ui: &mut Ui, tell: Tell<'_>) {
        let name = self.chosen().map_or(if self.looking { "Looking for agents…" } else { "No agent" }, |a| &a.name);
        let waiting = self.waiting() > 0;
        let (label, mut tone) = if waiting { ("Waiting for you", AssistantTone::Warning) } else { self.state.label() };
        let t = Tokens::get();
        // In a theme of two colours this one cannot be read.
        if matches!(tone, AssistantTone::Working) && readable(t.selected_ink, composite(t.accent_soft, t.panel), 2.5) != t.selected_ink {
            tone = AssistantTone::Neutral;
        }
        let (mut picked, mut look, mut settings) = (None, false, false);
        ui.horizontal(|ui| {
            let badge = ui.painter().layout_no_wrap(label.into(), FontId::proportional(Tokens::get().font_caption), egui::Color32::WHITE).size().x + 20.0;
            ui_kit::bounded_dropdown_menu(ui, "assistant agent", name, (ui.available_width() - badge).max(90.0), |ui| {
                for a in &self.agents {
                    if ui_kit::list_picker(ui, &a.id, &a.name, Some(&a.id) == self.agent.as_ref()).on_hover_text(&a.detail).clicked() {
                        picked = Some(a.id.clone());
                    }
                }
                look = ui_kit::list_picker(ui, "look", "Look for agents again", false).clicked();
                settings = ui_kit::list_picker(ui, "settings", "Assistant settings…", false).clicked();
            })
            .backing_on_hover_text("Who you talk to");
            let badge = ui_kit::assistant_badge(ui, label, tone);
            if let Some([n, of]) = self.used.filter(|u| u[1] > 0) {
                badge.on_hover_text(format!("This conversation fills {} % of what the agent can keep in mind", (100.0 * n as f64 / of as f64).ceil()));
            }
        });
        self.wants |= settings;
        if let Some(id) = picked {
            self.talk_to(id, tell);
        }
        if self.state == State::Off && self.chosen().is_some() && ui_kit::button(ui, "Connect", Button::Normal).backing_on_hover_text("Starts the agent. Your first message does that too").clicked() {
            tell("start", json!({}));
        }
        if look {
            tell("look", json!({}));
        }
        let mut chosen = None;
        let all: Vec<_> = self.choices.iter().filter(|c| c.options.len() > 1).collect();
        // One row for all of them: the conversation needs the room. The model and the effort come
        // first; what is changed less often shares the last menu.
        let (first, rest) = all.split_at(all.len().min(2));
        if !all.is_empty() {
            ui.horizontal(|ui| {
                let t = Tokens::get();
                // What is switched on is not hidden.
                let on: Vec<_> = rest.iter().filter(|c| c.now() == "On").map(|c| c.name.as_str()).collect();
                let more = if on.is_empty() { "More".to_string() } else { on.join(", ") };
                let (whole, gap) = (ui.available_width(), ui.spacing().item_spacing.x);
                let last = if rest.is_empty() { 0.0 } else { (wide(ui, &more) + 34.0).min(whole / 3.0) + gap };
                let width = (whole - last - gap * (first.len() - 1) as f32) / first.len() as f32;
                for c in first {
                    ui_kit::bounded_dropdown_menu(ui, ("assistant choice", &c.id), &c.label(), width, |ui| c.pick(ui, &mut chosen)).backing_on_hover_text(c.full());
                }
                if !rest.is_empty() {
                    let all = rest.iter().map(|c| c.full()).collect::<Vec<_>>().join("\n");
                    ui_kit::bounded_dropdown_menu(ui, "assistant more choices", &more, last - gap, |ui| {
                        for c in rest {
                            ui.push_id(&c.id, |ui| {
                                ui.label(RichText::new(&c.name).size(t.font_small).color(t.text_dim));
                                c.pick(ui, &mut chosen);
                            });
                        }
                    })
                    .backing_on_hover_text(all);
                }
            });
        }
        if let Some((id, value)) = chosen {
            tell("choose", json!({ "id": id, "value": value }));
        }
    }

    /// Another agent, if it is one; asks first if that ends a conversation.
    fn talk_to(&mut self, id: String, tell: Tell<'_>) {
        if Some(&id) == self.agent.as_ref() {
            if matches!(self.state, State::Off | State::Ended | State::Failed) {
                tell("start", json!({}));
            }
            return;
        }
        if self.items.is_empty() {
            tell("agent", json!({ "id": id }));
        } else {
            self.clearing = Some(Some(id));
        }
    }

    /// The agent that is chosen can be talked to, as far as one can tell.
    fn settled(&self) -> bool {
        self.state == State::Off && self.why.is_none() && self.chosen().is_some_and(|a| a.starts && a.login != "none")
    }

    /// Before anything was said: which agents there are, as in SolidCraft's panel. Folded once one
    /// is chosen, as what to begin with needs the room; the list above has them, too.
    fn agents(&mut self, ui: &mut Ui, tell: Tell<'_>) {
        if self.settled() {
            let open = self.folds.get(&OTHERS).copied().unwrap_or(false);
            if fold(ui, open, "Other agents", Tokens::get().text_dim) {
                self.folds.insert(OTHERS, !open);
            }
            if !open {
                return;
            }
        }
        ui.horizontal(|ui| {
            ui.label("Agent");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui_kit::button(ui, "Refresh", Button::Normal).backing_on_hover_text("Looks for agents on this computer again").clicked() {
                    tell("look", json!({}));
                }
                if ui_kit::button(ui, "Add agent…", Button::Normal).clicked() {
                    self.adding.get_or_insert_default();
                    self.wants = true;
                }
            });
        });
        let mut picked = None;
        for a in &self.agents {
            if ui_kit::list_picker(ui, &a.id, &a.name, Some(&a.id) == self.agent.as_ref()).on_hover_text(&a.detail).clicked() {
                picked = Some(a.id.clone());
            }
        }
        if self.looking {
            ui.label(RichText::new("Looking for agents on this computer…").color(Tokens::get().text_dim));
        } else if self.known && self.agents.iter().all(|a| a.id == KEYED) {
            // The way with a key is always there.
            let none = "No agent was found on this computer. Install one of those below and sign in to it, or use an API key of your own.";
            ui_kit::assistant_banner(ui, AssistantTone::Neutral, |ui| ui.add(egui::Label::new(none).wrap()));
            self.folds.entry(MISSING).or_insert(true);
        }
        if let Some(id) = picked {
            self.talk_to(id, tell);
        }
        self.not_installed(ui);
    }

    /// Agents one could install, folded.
    fn not_installed(&mut self, ui: &mut Ui) {
        if self.missing.is_empty() {
            return;
        }
        let open = self.folds.get(&MISSING).copied().unwrap_or(false);
        if fold(ui, open, "Not installed", Tokens::get().text_dim) {
            self.folds.insert(MISSING, !open);
        }
        if open {
            for [name, install] in &self.missing {
                ui.label(RichText::new(name).semibold());
                to_copy(ui, install);
            }
        }
    }

    fn conversation(&mut self, ui: &mut Ui, tell: Tell<'_>) {
        if self.items.is_empty() {
            if matches!(self.state, State::Off | State::Failed | State::Ended) {
                self.agents(ui, tell);
            }
            if let Some(start) = self.welcome(ui) {
                let (text, look) = if start == PACK { (PACK_TEXT, false) } else { start };
                // What was being written stays. What cannot be sent yet stands in the box, if that is free.
                let (draft, picture) = (std::mem::replace(&mut self.draft, text.into()), self.picture);
                self.picture |= look;
                self.say(tell);
                if self.draft.is_empty() || !draft.trim().is_empty() {
                    (self.draft, self.picture) = (draft, picture);
                }
                ui.memory_mut(|m| m.request_focus(input_id()));
            }
        }
        let (mut answer, mut n, mut go) = (None, self.from(), None);
        // The newest answer about what the part is can go to its pack, also after some back and forth.
        let asked = self.items.iter().position(|i| i.pack).filter(|_| self.packs && self.state == State::Ready && self.describing.is_none());
        // One that was stopped or failed has a note behind it.
        let whole = |n: usize| self.items[n].kind == Kind::Agent && self.items[n].scan == self.scan && self.items.get(n + 1).is_none_or(|i| i.kind != Kind::Note);
        let usable = asked.and_then(|k| (k..self.items.len()).rev().find(|n| whole(*n)));
        if n > 0 && ui_kit::button(ui, "Show earlier", Button::Small).clicked() {
            self.earlier += LATEST;
        }
        while n < self.items.len() {
            let item = &self.items[n];
            match item.kind {
                Kind::User => {
                    let bubble = ui.push_id(n, |ui| {
                        ui_kit::assistant_bubble(ui, |ui| {
                            ui.add(egui::Label::new(&item.text).selectable(true).wrap());
                            if item.picture || item.queued || item.dropped {
                                let more = if item.dropped { "Not sent" } else if item.queued { "Waits until it is done" } else { "With a picture of the view" };
                                ui.label(RichText::new(more).size(Tokens::get().font_small).color(Tokens::get().text_dim));
                            }
                        })
                    });
                    let t = Tokens::get();
                    if as_card(&t) {
                        // In a theme of two colours the bubble is as the card.
                        ui.painter().rect_stroke(bubble.inner.response.rect, CornerRadius::same(t.radius_xl), Stroke::new(1.0, readable(t.border, t.panel, 2.5)), StrokeKind::Inside);
                    }
                }
                Kind::Agent => {
                    let mut pressed = None;
                    ui.push_id(n, |ui| ui_kit::assistant_prose(ui, |ui| said(ui, &item.blocks, &mut pressed)));
                    go = pressed.map(|p| Place { scan: item.scan, ..p.moved(item.stood, self.stood) }).or(go);
                    if usable == Some(n) && ui_kit::button(ui, "Use It for the Pack", Button::Small).backing_on_hover_text("Puts this text into the question before a pack. Nothing is packed yet").clicked() {
                        self.to_pack = Some(unlinked(&item.text));
                    }
                }
                Kind::Thought => {
                    let t = Tokens::get();
                    let open = self.folds.get(&(n, false)).copied().unwrap_or(!self.wishes.folded);
                    if fold(ui, open, "Thinking", t.text_dim) {
                        self.folds.insert((n, false), !open);
                    }
                    if open {
                        ui.add(egui::Label::new(RichText::new(&item.text).italics().size(t.font_caption).color(t.text_dim)).selectable(true).wrap());
                    }
                }
                Kind::Tool => {
                    let run = self.items[n..].iter().take_while(|i| i.kind == Kind::Tool).count();
                    self.steps(ui, n, run, tell);
                    n += run;
                    continue;
                }
                Kind::Ask => {
                    // By the question, not by its place: a press that began on one question must
                    // not end on another.
                    let (now, top) = (ui.input(|i| i.time), ui.cursor().top());
                    let was = self.standing.entry(item.id).or_insert(Standing { top, since: now, begins: None, begun: false, whole: false });
                    if item.open_question() && (was.top - top).abs() > 1.0 {
                        (was.top, was.since) = (top, now);
                    }
                    let left = was.since + READ - now;
                    if item.open_question() && left > 0.0 {
                        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
                    }
                    if let Some(given) = ui.push_id(("question", item.id), |ui| ask(ui, item, left <= 0.0, was)).inner {
                        answer = Some((n, item.id, given));
                    }
                }
                Kind::Note if item.text.is_empty() => {}
                Kind::Note => {
                    let t = Tokens::get();
                    let (tone, ink) = if item.error { (AssistantTone::Error, t.error) } else { (AssistantTone::Neutral, t.text_dim) };
                    ui_kit::assistant_banner(ui, tone, |ui| ui.add(egui::Label::new(RichText::new(&item.text).color(ink)).selectable(true).wrap()));
                }
            }
            n += 1;
        }
        self.go = go.or(self.go);
        if let Some((n, id, [yes, always])) = answer {
            if tell("answer", json!({ "id": id, "yes": yes, "always": always })) {
                // Until the program says so itself: it is answered once.
                self.items[n].answer = Some(if yes { "yes" } else { "no" }.into());
            }
            ui.memory_mut(|m| m.request_focus(input_id()));
        }
        let last = self.items.last();
        let quiet = last.is_none_or(|i| !i.open_question() && !(i.kind == Kind::Tool && i.status == "running"));
        if self.state == State::Busy && quiet {
            let t = Tokens::get();
            ui.horizontal(|ui| {
                status(ui, AssistantToolState::Running);
                ui.label(RichText::new("Thinking…").size(t.font_small).color(t.text_dim));
            });
        }
        self.trouble(ui, tell);
        // Off the message box.
        ui.add_space(Tokens::get().space_2);
        if std::mem::take(&mut self.jump) {
            ui.scroll_to_cursor(Some(Align::BOTTOM));
        }
    }

    /// The first part that is drawn: not in the middle of a run of steps, and never after a
    /// question that waits.
    fn from(&self) -> usize {
        let mut from = self.items.len().saturating_sub(LATEST + self.earlier);
        if let Some(asks) = self.items.iter().position(Item::open_question) {
            from = from.min(asks);
        }
        while from > 0 && self.items[from].kind == Kind::Tool && self.items[from - 1].kind == Kind::Tool {
            from -= 1;
        }
        from
    }

    /// Why it is not there, and what to do about that.
    fn trouble(&mut self, ui: &mut Ui, tell: Tell<'_>) {
        // What goes on from here may go to another agent than before.
        if !self.items.is_empty() && !self.privacy.is_empty() && matches!(self.state, State::Off | State::Auth | State::Ended | State::Failed) {
            let t = Tokens::get();
            ui.add(egui::Label::new(RichText::new(&self.privacy).size(t.font_small).color(t.text_dim)).wrap());
        }
        if let (State::Off, Some(why)) = (self.state, &self.why) {
            ui_kit::assistant_banner(ui, AssistantTone::Neutral, |ui| ui.add(egui::Label::new(why).selectable(true).wrap()));
        }
        if !matches!(self.state, State::Auth | State::Ended | State::Failed) {
            return;
        }
        // One that works with a key is not signed in to.
        let keyed = self.state == State::Auth && self.agent.as_deref() == Some(KEYED);
        let tone = if self.state == State::Auth { AssistantTone::Warning } else { AssistantTone::Error };
        ui_kit::assistant_banner(ui, tone, |ui| {
            let otherwise = match self.state {
                State::Auth if keyed => "This agent needs an API key.",
                State::Auth => "The agent asks you to sign in. You do that with the agent itself; this program never sees your password.",
                State::Ended => "The agent has ended.",
                _ => "The agent could not be started.",
            };
            ui.add(egui::Label::new(self.why.as_deref().unwrap_or(otherwise)).selectable(true).wrap());
            if let Some(login) = self.login.as_ref().filter(|_| self.state == State::Auth) {
                ui.add(egui::Label::new(RichText::new("Run this in a terminal:").color(Tokens::get().text_dim)).wrap());
                to_copy(ui, login);
            }
            for login in self.logins.iter().filter(|l| self.state == State::Auth && self.login.as_ref() != l.command.as_ref()) {
                match &login.command {
                    Some(command) => to_copy(ui, command),
                    None => {
                        if ui_kit::button(ui, &login.name, Button::Normal).clicked() {
                            tell("login", json!({ "id": login.id }));
                        }
                    }
                }
            }
            if keyed {
                self.wants |= ui_kit::primary_button(ui, "Set the key…").clicked();
                return;
            }
            let again = if self.state == State::Auth { "I have signed in" } else { "Try again" };
            if ui_kit::primary_button(ui, again).clicked() {
                tell("start", json!({}));
            }
        });
    }

    /// Before anything was said. Returns what was chosen to begin with.
    fn welcome(&self, ui: &mut Ui) -> Option<Start> {
        let t = Tokens::get();
        let mut chosen = None;
        if self.starts.is_empty() {
            ui.add_space(t.space_16);
        }
        let (title, about) = match self.starts {
            [] => ("What shall we scan?", "Ask how to scan something, or have it done: it can start and pause the scan, hide the table, make the mesh and save it. You see everything it does."),
            _ => ("What shall we do with it?", "Ask about what is open, or have it done. You see everything it does."),
        };
        let size = t.control_height + t.space_16;
        let disc = Rect::from_center_size(pos2(ui.max_rect().center().x, ui.cursor().top() + size / 2.0), vec2(size, size));
        ui_kit::assistant_empty(ui, title, about, |ui| {
            if as_card(&t) {
                // The kit's own mark does not show in this theme.
                ui.painter().circle_filled(disc.center(), size / 2.0, t.accent);
                ui_kit::icons::paint_ink(ui.painter(), disc.shrink(t.space_8), "assistant", readable(t.selected_ink, t.accent, 2.5));
            }
            for start in self.starts.iter().filter(|s| self.packs || **s != PACK) {
                let row = ui_kit::button(ui, start.0, Button::Normal);
                if if start.1 { row.backing_on_hover_text("A picture of your view goes along") } else { row }.clicked() {
                    chosen = Some(*start);
                }
            }
            if !self.privacy.is_empty() {
                ui.add(egui::Label::new(RichText::new(&self.privacy).size(t.font_small).color(t.text_dim)).wrap());
            }
        });
        chosen
    }

    /// What it did in the program, a line for each step.
    fn steps(&mut self, ui: &mut Ui, first: usize, count: usize, tell: Tell<'_>) {
        let t = Tokens::get();
        let run = &self.items[first..first + count];
        let busy = self.state == State::Busy && first + count == self.items.len();
        let asks = self.waiting() > 0;
        let mut open = true;
        if count > STEPS {
            open = self.folds.get(&(first, true)).copied().unwrap_or(busy);
        }
        // Not while it works on what it did.
        let still = self.state != State::Busy;
        let (mut toggled, mut back, mut show) = (Vec::new(), None, None);
        ui_kit::assistant_tool_frame(ui, false, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if count > STEPS {
                let failed = run.iter().filter(|i| i.status == "failed").count();
                let mut label = format!("{count} steps");
                if failed > 0 {
                    label = format!("{label}, {failed} did not work");
                }
                if fold(ui, open, &label, t.text) {
                    toggled.push(((first, true), !open));
                }
            }
            for (k, item) in run.iter().enumerate() {
                // What went wrong, is still to be done, can be taken back or wrote a file is not hidden.
                if !open && item.undo == 0 && item.made.is_none() && matches!(item.status.as_str(), "done" | "running") {
                    continue;
                }
                let n = first + k;
                let unfolded = self.folds.get(&(n, false)).copied().unwrap_or(false);
                match ui.push_id(n, |ui| step(ui, item, unfolded, asks, still)).inner {
                    Some(Press::Fold) => toggled.push(((n, false), !unfolded)),
                    Some(Press::Undo) => back = Some(n),
                    Some(Press::Show) => show.clone_from(&item.made),
                    None => {}
                }
            }
        });
        self.folds.extend(toggled);
        if show.is_some() {
            self.show = show;
        }
        if let Some(n) = back {
            tell("undo", json!({ "n": n }));
        }
    }

    /// The message box, and what belongs to it.
    fn composer(&mut self, ui: &mut Ui, room: f32, tell: Tell<'_>) {
        let t = Tokens::get();
        let busy = self.state == State::Busy;
        let focused = ui.memory(|m| m.has_focus(input_id()));
        let (mut send, mut stop) = (false, false);
        let field = ui_kit::assistant_composer(ui, focused, |ui| {
            let (button, gap) = (t.control_height + t.space_2, ui.spacing().item_spacing.x);
            // Of two buttons, the one that stops comes last.
            let buttons = if busy && self.queues { 2.0 * button + gap } else { button };
            let (start, whole) = (ui.cursor().min, ui.available_width());
            let highest = (room * 0.4).clamp(48.0, 160.0);
            let text = Rect::from_min_size(start, vec2((whole - buttons - gap).max(40.0), highest));
            let hint = match self.state {
                State::Busy | State::Starting if self.queues => "Say what comes next",
                State::Busy => "It is working…",
                _ => "Ask or tell it something",
            };
            let typed = ui.scope_builder(UiBuilder::new().max_rect(text).layout(Layout::top_down(Align::Min)), |ui| {
                ScrollArea::vertical().id_salt("message").max_height(highest).min_scrolled_height(0.0).auto_shrink([false, true]).stick_to_bottom(true).show(ui, |ui| {
                    ui_kit::assistant_input(ui, input_id(), &mut self.draft, hint);
                    // Esc is for what the agent does, not for leaving the box.
                    let keep = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, escape: true, ..Default::default() };
                    ui.memory_mut(|m| m.set_focus_lock_filter(input_id(), keep));
                });
            });
            shorten(&mut self.draft, LONGEST);
            let high = typed.response.rect.height().clamp(button, highest);
            let at = Rect::from_min_max(pos2(start.x + whole - buttons, start.y + high - button), pos2(start.x + whole, start.y + high));
            ui.scope_builder(UiBuilder::new().max_rect(at).layout(Layout::right_to_left(Align::Center)), |ui| {
                if busy {
                    stop = ui_kit::assistant_send(ui, true, true, "Stop it now (Esc)").clicked();
                }
                if !busy || self.queues {
                    send = ui_kit::assistant_send(ui, self.can_say(), false, if busy { "Send when it is done (Enter)" } else { "Send (Enter; Shift+Enter for a new line)" }).clicked();
                }
            });
            ui.advance_cursor_after_rect(Rect::from_min_size(start, vec2(whole, high)));
        });
        if self.draft.len() > LONGEST - 4 {
            ui.label(RichText::new("A message can be about 20,000 letters long; what came after is cut off").size(t.font_small).color(t.text_dim));
        }
        if std::mem::take(&mut self.enter) || send {
            self.say(tell);
        }
        let edge = readable(t.form_primary, t.panel, 2.5);
        if focused && edge != t.form_primary {
            // The kit's own border does not show in this theme.
            ui.painter().rect_stroke(field.response.rect, CornerRadius::same(t.radius_xl.saturating_sub(1)), Stroke::new(1.0, edge), StrokeKind::Inside);
        }
        if stop {
            tell("stop", json!({}));
        }
        // One types on after any of these: the letters must not go to the keys of the window.
        let mut back = send || stop;
        ui.horizontal(|ui| {
            // Without a model no picture goes along, whatever was ticked; the tick comes back with one.
            let mut none = false;
            let wish = if self.model { &mut self.picture } else { &mut none };
            back |= ui.add_enabled_ui(self.model, |ui| ui_kit::checkbox(ui, "Attach view", wish)).inner
                .backing_on_hover_text("Sends a picture of the 3D view with your message")
                .backing_on_disabled_hover_text("Nothing to take a picture of yet: scan something or open a scan")
                .clicked();
            let (own, level) = (self.chosen().filter(|a| !a.permission.is_empty()), self.level());
            let (_, name, about) = ASKS.iter().find(|a| a.0 == level).unwrap_or(&ASKS[0]);
            let mut chosen = None;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui_kit::compact_dropdown_menu(ui, "assistant permission", name, |ui| chosen = levels(ui, level))
                .backing_on_hover_text(*about);
            });
            match (chosen, own) {
                (Some(id), Some(agent)) => tell("agent_permission", json!({ "id": agent.id, "value": id })),
                (Some(id), None) => tell("permission", json!({ "value": id })),
                _ => false,
            };
        });
        if self.level() == "all" {
            let text = if self.items.is_empty() { WARNING } else { WARNED };
            ui.add(egui::Label::new(RichText::new(text).size(t.font_small).color(t.error)).wrap()).on_hover_text(WARNING);
        }
        if back {
            ui.memory_mut(|m| m.request_focus(input_id()));
        }
    }
}

/// Its page in Preferences. What is changed there counts at once: the program keeps it itself.
impl Chat {
    /// What brings every permission back to the usual one: also those of single agents, and what is
    /// always allowed.
    pub fn usual_permissions(&self) -> Vec<(String, Value)> {
        let own = self.agents.iter().filter(|a| !a.permission.is_empty()).map(|a| ("agent_permission".to_string(), json!({ "id": a.id, "value": null })));
        let allowed = (!self.allowed.is_empty()).then(|| ("forget".to_string(), json!({})));
        [("permission".to_string(), json!({ "value": "edits" }))].into_iter().chain(own).chain(allowed).collect()
    }

    pub fn settings(&mut self, ui: &mut Ui, wishes: &mut Wishes, tell: Tell<'_>) {
        // While something is searched for, it is also drawn once unseen.
        self.paged |= ui.is_enabled();
        ui_kit::settings_heading(ui, "Assistant", "An agent on this computer that you talk to, and that works the program for you. Agents, permissions, the key and your instructions count at once: Cancel does not take those back.");
        ui_kit::settings_section(ui, "availability", "Availability", |ui| {
            ui_kit::checkbox(ui, "Assistant button in the title bar", &mut wishes.button).backing_on_hover_text("Ctrl+Shift+A opens and closes the assistant without it, too");
        });
        self.permissions(ui, tell);
        self.agent_cards(ui, tell);
        ui_kit::settings_section(ui, "instructions", "Your own instructions", |ui| {
            let typing = crate::brief::lines(ui, "Your own instructions", seen_id(ui, "assistant instructions"), &mut self.writing, 5).has_focus();
            shorten(&mut self.writing, INSTRUCTIONS);
            ui_kit::settings_short_note(ui, "Told to the agent at the start of every conversation, such as the language to answer in.");
            if typing {
                // Or the letters would go to the search.
                ui_kit::settings_search::note_key_sink(ui.ctx());
            } else if ui.is_enabled() {
                self.instruct(tell);
            }
        });
        ui_kit::settings_section(ui, "panel", "Panel", |ui| {
            ui_kit::checkbox(ui, "Fold what the agent thinks", &mut wishes.folded);
            ui_kit::checkbox(ui, "Connect the last agent at start", &mut wishes.connect).backing_on_hover_text("Starts the agent with the program, so that the first answer comes sooner. Nothing is sent before you write");
        });
        if !self.privacy.is_empty() {
            ui_kit::settings_section(ui, "privacy", "Where it goes", |ui| {
                ui.add(egui::Label::new(&self.privacy).selectable(true).wrap());
            });
        }
    }

    fn permissions(&mut self, ui: &mut Ui, tell: Tell<'_>) {
        ui_kit::settings_section(ui, "permissions", "Permissions", |ui| {
            let choices = ASKS.map(|(key, title, summary)| {
                let all = key == "all";
                ui_kit::SettingsChoice { key, icon: all.then_some("warning"), title, summary, detail: if all { WARNING } else { "" } }
            });
            let mut at = ASKS.iter().position(|a| a.0 == self.permission).unwrap_or(0);
            if ui_kit::settings_choices(ui, &choices, &mut at) {
                tell("permission", json!({ "value": ASKS[at].0 }));
            }
            // Also before it is chosen, more quietly.
            let warning = if self.permission == "all" { ui_kit::Text::Report("permissions_warning", true) } else { ui_kit::Text::Hint("permissions_warning") };
            ui_kit::text(ui, &if self.permission == "all" { WARNING.to_string() } else { format!("“Do everything”: {WARNING}") }, warning);
            ui_kit::text(ui, "This is about the commands of this program. An agent with tools of its own, such as a shell, follows its own settings for those.", ui_kit::Text::Hint("permissions_scope"));
        });
        ui_kit::settings_section_count(ui, "allowed", "Always allowed", Some(&self.allowed.len().to_string()), |ui| {
            if self.allowed.is_empty() {
                ui_kit::text(ui, "Nothing yet. What you answer with “Yes, always” is listed here.", ui_kit::Text::Hint("allowed_none"));
            }
            for [id, name, agent] in &self.allowed {
                ui.horizontal(|ui| {
                    if ui_kit::button(ui, "Ask again", Button::Small).clicked() {
                        tell("forget", json!({ "id": id, "agent": agent }));
                    }
                    let whose = self.agents.iter().find(|a| a.id == *agent).map_or(agent.as_str(), |a| &a.name);
                    ui.label(format!("{name} ({whose})"));
                });
            }
            if self.allowed.len() > 1 && ui_kit::button(ui, "Ask again for all", Button::Normal).clicked() {
                tell("forget", json!({}));
            }
        });
    }

    fn agent_cards(&mut self, ui: &mut Ui, tell: Tell<'_>) {
        ui_kit::settings_section_count(ui, "agents", "Agents", Some(&self.agents.len().to_string()), |ui| {
            for a in &self.agents {
                let usual = self.usual.as_ref() == Some(&a.id);
                ui.push_id(&a.id, |ui| ui_kit::settings_card(ui, |ui| ui.vertical(|ui| agent_card(ui, a, usual, &mut self.key, tell))));
            }
            if self.looking {
                ui.label("Looking for agents on this computer…");
            } else if self.agents.is_empty() {
                ui.label("None was found on this computer.");
            }
            let mut add = false;
            ui.horizontal(|ui| {
                if ui_kit::button(ui, "Add agent…", Button::Normal).clicked() {
                    self.adding.get_or_insert_default();
                }
                if ui_kit::button(ui, "Refresh", Button::Normal).backing_on_hover_text("Looks for agents on this computer again").clicked() {
                    tell("look", json!({}));
                }
            });
            if let Some([name, command]) = &mut self.adding {
                ui_kit::settings_form(ui, 90.0, |ui| {
                    ui_kit::row(ui, "Name", |ui| ui_kit::text_field(ui, name, "My agent"));
                    ui_kit::row(ui, "Command", |ui| ui_kit::text_field(ui, command, "my-agent --acp"));
                });
                ui_kit::settings_short_note(ui, "The command that starts an agent that speaks the Agent Client Protocol (ACP). It runs as you, so add only one you trust.");
                let ready = !name.trim().is_empty() && !command.trim().is_empty();
                let mut leave = false;
                ui.horizontal(|ui| {
                    add = ui.add_enabled_ui(ready, |ui| ui_kit::button(ui, "Add", Button::Normal).clicked()).inner;
                    leave = ui_kit::button(ui, "Do not add", Button::Ghost).clicked();
                });
                if leave || add && tell("add", json!({ "name": name.trim(), "command": command.trim() })) {
                    self.adding = None;
                }
            }
            self.not_installed(ui);
        });
    }

    /// Has the program keep the person's own instructions, once for each change.
    pub fn instruct(&mut self, tell: Tell<'_>) {
        if self.writing != self.instructions && self.sent.as_ref() != Some(&self.writing) {
            self.sent = Some(self.writing.clone());
            tell("instructions", json!({ "text": self.writing }));
        }
    }

    /// Asked in every frame. Once its page is not shown any more, a key that was typed but not
    /// sent does not stay, nor does a half added agent; the instructions count.
    pub fn settings_left(&mut self, ctx: &egui::Context, tell: Tell<'_>) {
        if std::mem::take(&mut self.paged) {
            return;
        }
        forget_key(ctx, &mut self.key);
        self.adding = None;
        self.instruct(tell);
    }

    /// The questions are out of sight, or something lies over them: reading begins anew.
    pub fn unread(&mut self, now: f64) {
        self.standing.values_mut().for_each(|s| s.since = now);
    }
}

const KEY: &str = "assistant key";

fn key_id() -> Id {
    Id::unique((KEY, true))
}

/// The id of a field in Preferences. The page is also drawn once unseen while something is searched
/// for; with the same id, that one would take the keyboard from the field one types in.
fn seen_id(ui: &Ui, name: &str) -> Id {
    Id::unique((name, ui.is_enabled()))
}

/// Neither the field nor what it remembers for undoing keeps it.
fn forget_key(ctx: &egui::Context, key: &mut String) {
    key.clear();
    ctx.data_mut(|d| {
        d.remove::<egui::text_edit::TextEditState>(key_id());
        // What the field's right-click menu took from the clipboard (`CLIP` in the kit's text_menu.rs).
        d.remove::<Option<String>>(key_id().with("sc_text_menu_clip"));
    });
}

/// No more bytes than this, without cutting a letter in two.
fn shorten(text: &mut String, most: usize) {
    if text.len() > most {
        text.truncate(text.floor_char_boundary(most));
    }
}

/// One agent: whether the program begins with it, whether it works, and what it may do.
fn agent_card(ui: &mut Ui, a: &Agent, usual: bool, key: &mut String, tell: Tell<'_>) {
    let t = Tokens::get();
    ui.label(RichText::new(&a.name).semibold().size(t.font_label).color(t.form_ink));
    ui.horizontal(|ui| {
        if ui_kit::button(ui, if usual { "Default" } else { "Make default" }, if usual { Button::SmallSelected } else { Button::Small }).clicked() && !usual {
            tell("default", json!({ "id": a.id }));
        }
        if ui.add_enabled_ui(!a.testing, |ui| ui_kit::button(ui, if a.testing { "Testing…" } else { "Test" }, Button::Small).backing_on_hover_text("Starts it for a moment, to see whether it answers").clicked()).inner {
            tell("test", json!({ "id": a.id }));
        }
        if a.added && ui_kit::button(ui, "Remove", Button::Small).clicked() {
            tell("remove", json!({ "id": a.id }));
        }
        match a.login.as_str() {
            "found" => ui_kit::settings_badge(ui, "signed in", false),
            "key" => ui_kit::settings_badge(ui, "a key is set", false),
            "none" => ui_kit::settings_badge(ui, if a.id == KEYED { "no key" } else { "not signed in" }, true),
            _ => {}
        }
        if !a.starts {
            ui_kit::settings_badge(ui, "does not start", true);
        }
    });
    for text in [Some(&a.detail), a.tested.as_ref()].into_iter().flatten().filter(|text| !text.is_empty()) {
        ui.add(egui::Label::new(RichText::new(text).size(t.font_small).color(t.form_dim)).selectable(true).wrap());
    }
    ui_kit::settings_form(ui, 90.0, |ui| {
        if a.id == KEYED {
            ui_kit::row(ui, "API key", |ui| {
                if a.login == "key" {
                    if ui_kit::button(ui, "Remove the key", Button::Normal).clicked() {
                        tell("key", json!({ "value": null }));
                    }
                    return;
                }
                let field = ui_kit::settings_control_width(ui, 220.0, |ui| ui_kit::password_field(ui, seen_id(ui, KEY), key, "sk-ant-…"));
                // Enter sets it, and does not close the window.
                let enter = field.lost_focus() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                let typed = !key.trim().is_empty();
                if ui.add_enabled_ui(typed, |ui| ui_kit::button(ui, "Set", Button::Normal).clicked()).inner || enter && typed {
                    tell("key", json!({ "value": key.trim() }));
                    forget_key(ui.ctx(), key);
                }
            });
        }
        ui_kit::row(ui, "Permissions", |ui| {
            let now = ASKS.iter().find(|p| p.0 == a.permission);
            let mut chosen = None;
            ui_kit::settings_control_width(ui, 220.0, |ui| {
                ui_kit::dropdown_menu(ui, "its permission", now.map_or("Same as above", |p| p.1), |ui| {
                    if ui_kit::list_picker(ui, "same", "Same as above", now.is_none()).clicked() {
                        chosen = Some(Value::Null);
                    }
                    if let Some(id) = levels(ui, &a.permission) {
                        chosen = Some(json!(id));
                    }
                })
            });
            if let Some(value) = chosen {
                tell("agent_permission", json!({ "id": a.id, "value": value }));
            }
        });
    });
    if a.permission == "all" {
        ui_kit::text(ui, WARNING, ui_kit::Text::Report("permission_warning", true));
    }
    if a.own_tools {
        ui.add(egui::Label::new(RichText::new("It also has tools of its own, such as a shell and your files. Those follow its own settings, not these.").size(t.font_small).color(t.warning)).wrap());
    }
}

/// What an agent may do without asking, to choose from. What the last one means stands there
/// before it is chosen.
fn levels(ui: &mut Ui, now: &str) -> Option<&'static str> {
    let t = Tokens::get();
    let mut chosen = None;
    ui.set_max_width(190.0);
    for (id, name, about) in ASKS {
        if ui_kit::list_picker(ui, id, name, id == now).on_hover_text(about).clicked() {
            chosen = Some(id);
        }
    }
    ui.with_layout(Layout::top_down(Align::Min), |ui| {
        ui.add(egui::Label::new(RichText::new(WARNED).size(t.font_small).color(t.text_dim)).wrap());
    });
    chosen
}

/// Whether what is softly coloured looks as the card does, as in a theme of two colours.
fn as_card(t: &Tokens) -> bool {
    contrast_ratio(composite(t.accent_soft, t.panel), t.panel) < 1.05
}

/// A line that folds what is under it. True if it was pressed.
fn fold(ui: &mut Ui, open: bool, label: &str, ink: egui::Color32) -> bool {
    let t = Tokens::get();
    let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), t.control_height), Sense::click());
    ui_kit::disclosure(ui.painter(), pos2(rect.left() + t.space_8, rect.center().y), open, t.text_dim);
    ui.painter().text(pos2(rect.left() + t.space_16 + t.space_4, rect.center().y), egui::Align2::LEFT_CENTER, label, FontId::proportional(t.font_caption), ink);
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// A command to run elsewhere, with a button that copies it.
fn to_copy(ui: &mut Ui, command: &str) {
    let t = Tokens::get();
    ui_kit::assistant_tool_detail(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(command).monospace().size(t.font_small)).selectable(true).wrap());
        if ui_kit::button(ui, "Copy", Button::Small).clicked() {
            ui.ctx().copy_text(command.to_string());
        }
    });
}

/// How a step goes. The ring that turns shows in every theme.
pub fn status(ui: &mut Ui, state: AssistantToolState) {
    let (t, turns) = (Tokens::get(), matches!(state, AssistantToolState::Running));
    let rect = ui_kit::assistant_tool_status(ui, state).rect;
    let color = readable(t.form_primary, t.panel, 2.5);
    if turns && color != t.form_primary {
        // As the kit draws it.
        let (phase, radius) = (ui.input(|i| i.time) as f32 * t.space_3, (rect.width() - t.space_4) / 2.0);
        let points = (0..=24).map(|k| rect.center() + egui::Vec2::angled(phase + k as f32 / 24.0 * std::f32::consts::TAU * 0.75) * radius).collect();
        ui.painter().add(egui::Shape::line(points, Stroke::new(t.space_2, color)));
    }
}

/// What was pressed at a step: its details are to open or close, it is to be taken back, or what
/// it wrote is to be shown.
enum Press {
    Fold,
    Undo,
    Show,
}

/// One step: how it went and what it was. `asks`: it stands still until a question is answered;
/// `still`: it can be taken back now.
fn step(ui: &mut Ui, item: &Item, open: bool, asks: bool, still: bool) -> Option<Press> {
    let t = Tokens::get();
    let (mark, more) = match item.status.as_str() {
        "done" if item.undone => (AssistantToolState::Pending, "Taken back"),
        "done" => (AssistantToolState::Done, ""),
        // What the person decided is no failure.
        "refused" => (AssistantToolState::Pending, "Not done"),
        "stopped" => (AssistantToolState::Pending, "Stopped"),
        "failed" => (AssistantToolState::Failed, "Did not work"),
        "running" if !asks => (AssistantToolState::Running, ""),
        _ => (AssistantToolState::Pending, "Waiting"),
    };
    let details = item.input.is_some() || item.output.is_some();
    let (mut pressed, mut undo, mut show) = (None, None, None);
    ui_kit::assistant_tool_row(ui, item.status == "failed", |ui| {
        let row = ui.allocate_ui_with_layout(vec2(ui.available_width(), t.control_height), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = t.space_6;
            ui.add_space(t.space_2);
            status(ui, mark);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if item.undo > 0 && still {
                    let more = item.undo - 1;
                    let tip = if more == 0 { "Takes this change back".into() } else { format!("Takes back this change and the {more} after it") };
                    undo = Some(ui_kit::button(ui, "Undo", Button::Small).backing_on_hover_text(tip));
                }
                if let Some(made) = &item.made {
                    show = Some(ui_kit::button(ui, "Show", Button::Small).backing_on_hover_text(format!("Shows it in its folder\n{}", made.display())));
                }
                if details {
                    let (rect, _) = ui.allocate_exact_size(vec2(t.space_14, t.space_14), Sense::hover());
                    ui_kit::disclosure(ui.painter(), rect.center(), open, t.text_dim);
                }
                if !more.is_empty() {
                    ui.label(RichText::new(more).size(t.font_small).color(t.text_dim));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&item.text).size(t.font_caption).color(t.text)).truncate().selectable(false));
                });
            });
        });
        if details {
            let mut place = row.response.rect;
            for button in [&undo, &show].into_iter().flatten() {
                place.max.x = place.max.x.min(button.rect.left());
            }
            let row = ui.interact(place, ui.scope_id().with("step"), Sense::click());
            row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &item.text));
            pressed = row.on_hover_cursor(egui::CursorIcon::PointingHand).clicked().then_some(Press::Fold);
        }
        if undo.is_some_and(|u| u.clicked()) {
            pressed = Some(Press::Undo);
        }
        if show.is_some_and(|s| s.clicked()) {
            pressed = Some(Press::Show);
        }
        if open {
            for (name, text) in [("What it asked for", &item.input), ("What came back", &item.output)] {
                let Some(text) = text else { continue };
                ui.label(RichText::new(name).size(t.font_small).color(t.text_dim));
                ui_kit::assistant_tool_detail(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ScrollArea::vertical().id_salt(name).max_height(160.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text).monospace().size(t.font_small)).selectable(true).wrap());
                    });
                });
            }
        }
    });
    pressed
}

/// A question before something is done. The answer: whether it may, and whether always. `read`:
/// it has been there long enough to be read. That its beginning and its end were seen is found out
/// here.
fn ask(ui: &mut Ui, item: &Item, read: bool, standing: &mut Standing) -> Option<[bool; 2]> {
    let (top, seen) = (ui.cursor().top(), ui.clip_rect());
    let t = Tokens::get();
    // For a moment at least: not while it only passes by.
    if standing.begun || top < seen.top() - 1.0 || top + t.control_height > seen.bottom() + 1.0 {
        standing.begins = None;
    } else {
        let now = ui.input(|i| i.time);
        let left = *standing.begins.get_or_insert(now) + READ / 2.0 - now;
        standing.begun = left <= 0.0;
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left.max(0.0)));
    }
    let mut given = None;
    let title = match item.about.as_str() {
        "lights" => "The scanner's lights go on. May it?",
        "replaces" => "Something is replaced or lost for good. May it?",
        "files" => "It writes to your disk. May it?",
        "own" => "It wants to use a tool of its own. May it?",
        _ => "May it do this?",
    };
    ui_kit::assistant_approval(ui, title, |ui| {
        // A long one scrolls by itself, so that its beginning is not out of sight. It takes what
        // the title and the buttons leave.
        let most = (seen.height() - 130.0).clamp(64.0, 240.0);
        let text = ScrollArea::vertical().id_salt("text").max_height(most).min_scrolled_height(most).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(&item.text).color(t.text)).selectable(true).wrap());
            if let Some(detail) = &item.detail {
                ui.add(egui::Label::new(RichText::new(detail).size(t.font_small).color(t.text_dim)).selectable(true).wrap());
            }
        });
        let end = text.inner_rect.bottom();
        standing.whole |= text.state.clamped_offset().y + text.inner_rect.height() >= text.content_size.y - 1.0 && end > seen.top() && end <= seen.bottom() + 1.0;
        match item.answer.as_deref() {
            None => {
                let all = standing.begun && standing.whole;
                if !all {
                    ui.label(RichText::new("Scroll to read all of it first").size(t.font_small).color(t.warning));
                }
                let read = read && all;
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled_ui(read, |ui| ui_kit::primary_button(ui, "Yes").clicked()).inner {
                        given = Some([true, false]);
                    }
                    if ui_kit::button(ui, "No", Button::Normal).clicked() {
                        given = Some([false, false]);
                    }
                    if item.always && ui.add_enabled_ui(read, |ui| ui_kit::button(ui, "Yes, always", Button::Normal).backing_on_hover_text("It does not ask for this again").clicked()).inner {
                        given = Some([true, true]);
                    }
                });
            }
            Some(answer) => {
                let text = match answer {
                    "yes" => "You said yes",
                    "no" => "You said no",
                    _ => "Not asked any more",
                };
                ui.label(RichText::new(text).color(t.text_dim));
            }
        }
    });
    given
}

/// A paragraph in the styles of its parts.
fn job(spans: &[Span], size: f32, color: egui::Color32, width: f32) -> LayoutJob {
    let t = Tokens::get();
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    for span in spans {
        let plain = TextFormat { font_id: FontId::proportional(size), color, ..Default::default() };
        match span {
            Span::Text(x) => job.append(x, 0.0, plain),
            Span::Bold(x) => job.append(x, 0.0, TextFormat { font_id: semibold(size), color: t.text, ..plain }),
            Span::Italic(x) => job.append(x, 0.0, TextFormat { italics: true, ..plain }),
            Span::Code(x) => job.append(x, 0.0, TextFormat { font_id: FontId::monospace(size - 1.0), background: t.field, ..plain }),
            Span::Link { label, .. } => job.append(label, 0.0, TextFormat { color: t.accent, underline: Stroke::new(1.0, t.accent), ..plain }),
        }
    }
    job
}

/// Where an address leads: its host.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    // What stands before an @ only looks like the host.
    let host = rest.split(['/', '\\', '?', '#']).next().unwrap_or(rest);
    host.rsplit('@').next().unwrap_or(host)
}

/// A paragraph, and its links under it, so that one sees where a link really leads.
fn paragraph(ui: &mut Ui, spans: &[Span], size: f32, color: egui::Color32, go: &mut Option<Place>) {
    passage(ui, spans, size, color, go);
    for span in spans {
        if let Span::Link { url, .. } = span
            && !url.starts_with("view:")
        {
            ui.hyperlink_to(RichText::new(format!("↗ {}", host(url))).size(size - 1.0), url).on_hover_text(url);
        }
    }
}

/// A text as wide as there is room, in which the places on the scan can be pressed.
fn passage(ui: &mut Ui, spans: &[Span], size: f32, color: egui::Color32, go: &mut Option<Place>) {
    let whole = job(spans, size, color, ui.available_width());
    let galley = spans.iter().any(|s| matches!(s, Span::Link { url, .. } if url.starts_with("view:"))).then(|| ui.painter().layout_job(whole.clone()));
    let corner = ui.add(egui::Label::new(whole).selectable(true).wrap()).rect.min;
    let (Some(galley), mut from) = (galley, 0) else { return };
    for (n, span) in spans.iter().enumerate() {
        let (Span::Text(text) | Span::Bold(text) | Span::Italic(text) | Span::Code(text) | Span::Link { label: text, .. }) = span;
        let to = from + text.chars().count();
        if let Span::Link { url, .. } = span
            && let Some(place) = Place::read(url)
        {
            // It may go over several lines.
            let mut lines: Vec<Rect> = Vec::new();
            for k in from..to {
                let [a, b] = [k, k + 1].map(|k| galley.pos_from_cursor(egui::text::CCursor::new(k)));
                match lines.last_mut() {
                    Some(line) if (line.top() - a.top()).abs() < 1.0 => line.max.x = line.max.x.max(if b.top() == a.top() { b.left() } else { a.right() }),
                    _ => lines.push(Rect::from_min_max(a.min, pos2(if b.top() == a.top() { b.left() } else { a.right() }, a.bottom()))),
                }
            }
            for (k, line) in lines.iter().enumerate() {
                let link = ui.interact(line.translate(corner.to_vec2()), ui.scope_id().with(("place", n, k)), Sense::click());
                link.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, text));
                if link.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Turns the view to this place").clicked() {
                    *go = Some(place);
                }
            }
        }
        from = to;
    }
}

/// A table in the width there is. Its cells wrap; where not even their longest words fit beside
/// each other, each row is told line by line instead.
fn table(ui: &mut Ui, n: usize, header: &[Vec<Span>], rows: &[Vec<Vec<Span>>], size: f32, go: &mut Option<Place>) {
    let t = Tokens::get();
    let gap = t.space_12;
    let room = ui.available_width() - gap * header.len().saturating_sub(1) as f32;
    // As wide as each column would like to be, and as it has to be.
    let mut wants = vec![[0.0_f32; 2]; header.len()];
    for row in std::iter::once(header).chain(rows.iter().map(Vec::as_slice)) {
        for (want, cell) in wants.iter_mut().zip(row) {
            let wide = |spans: &[Span]| ui.painter().layout_job(job(spans, size, t.text, f32::INFINITY)).size().x.ceil() + 1.0;
            let text = markdown::plain(cell);
            let longest = text.split_whitespace().max_by_key(|w| w.chars().count()).unwrap_or_default();
            // Bold letters are wider.
            *want = [want[0].max(wide(cell)), want[1].max(wide(&[Span::Bold(longest.into())]))];
        }
    }
    let [all, least] = [0, 1].map(|k| wants.iter().map(|w| w[k].max(w[1])).sum::<f32>());
    if least > room {
        for (k, row) in rows.iter().enumerate() {
            if k > 0 {
                ui.separator();
            }
            for (name, cell) in header.iter().zip(row).filter(|(_, cell)| !cell.is_empty()) {
                let name = markdown::plain(name);
                let mut line = if name.is_empty() { Vec::new() } else { vec![Span::Italic(format!("{name}: "))] };
                line.extend(cell.iter().cloned());
                passage(ui, &line, size, t.text, go);
            }
        }
        return;
    }
    // What is left over goes to those that want more.
    let share = ((room - least) / (all - least).max(1.0)).min(1.0);
    egui::Grid::new(("grid", n)).striped(true).spacing(vec2(gap, t.space_4)).min_col_width(0.0).show(ui, |ui| {
        for (r, row) in std::iter::once(header).chain(rows.iter().map(Vec::as_slice)).enumerate() {
            for (c, (cell, want)) in row.iter().zip(&wants).enumerate() {
                ui.push_id((r, c), |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(want[1] + (want[0] - want[1]).max(0.0) * share);
                        passage(ui, cell, size, t.text, go);
                    });
                });
            }
            ui.end_row();
        }
    });
}

/// What an agent wrote, laid out. Adapted from SolidCraft's `agent_chat/markdown_view.rs`. `go`: the
/// place in it that was pressed.
fn said(ui: &mut Ui, blocks: &[Block], go: &mut Option<Place>) {
    let t = Tokens::get();
    let size = t.font_button;
    ui.spacing_mut().item_spacing.y = t.space_6;
    for (n, block) in blocks.iter().enumerate() {
        match block {
            Block::Paragraph(spans) => drop(ui.push_id(n, |ui| paragraph(ui, spans, size, t.text, go))),
            Block::Heading { spans, .. } => {
                ui.add(egui::Label::new(RichText::new(markdown::plain(spans)).size(t.font_heading).semibold().color(t.text)).selectable(true).wrap());
            }
            Block::Code { text, .. } => to_copy(ui, text),
            Block::List { ordered, start, items } => {
                for (i, item) in items.iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        let mark = if *ordered { format!("{}.", start.saturating_add(i as u64)) } else { "•".into() };
                        ui.label(RichText::new(mark).size(size).color(t.text_dim));
                        ui.push_id((n, i), |ui| ui.vertical(|ui| paragraph(ui, item, size, t.text, go)));
                    });
                }
            }
            Block::Quote(spans) => drop(ui.push_id(n, |ui| paragraph(ui, spans, size, t.text_dim, go))),
            Block::Table { header, rows, .. } => drop(ui.push_id(n, |ui| table(ui, n, header, rows, size, go))),
            Block::Pre(text) => {
                ui.add(egui::Label::new(RichText::new(text).monospace().size(t.font_small)).selectable(true).wrap());
            }
            Block::Rule => {
                ui.separator();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(log: &mut Vec<(String, Value)>) -> impl FnMut(&str, Value) -> bool + '_ {
        |what, with| {
            log.push((what.into(), with));
            true
        }
    }

    #[test]
    fn keeps_the_conversation_in_step_with_the_program() {
        let mut c = Chat::default();
        c.take(&json!({ "talk": 1, "state": "busy", "agents": [{ "id": "a", "name": "A" }], "agent": "a", "panel": { "open": true, "width": 300 }, "count": 2,
            "items": [{ "n": 0, "kind": "user", "text": "hello" }, { "n": 1, "kind": "agent", "text": "**Hi" }] }));
        assert!(c.there && c.open && c.width == 300.0);
        // Only what changed comes again.
        c.take(&json!({ "talk": 1, "state": "busy", "agents": [{ "id": "a", "name": "A" }], "agent": "a", "count": 3, "panel": { "open": false },
            "items": [{ "n": 1, "kind": "agent", "text": "**Hi**" }, { "n": 2, "kind": "ask", "id": 9, "text": "Lights on?" }] }));
        assert!(c.open, "the program only says how it was when it began");
        assert_eq!((c.items.len(), c.items[0].text.as_str(), c.waiting()), (3, "hello", 1));
        assert_eq!(c.items[1].blocks, vec![Block::Paragraph(vec![Span::Bold("Hi".into())])]);
        assert_eq!(c.sign(), AssistantEntryState::Waiting(1));
        // One that is far too far on is not believed.
        c.take(&json!({ "talk": 1, "items": [{ "n": 4_000_000_000u64, "kind": "note", "text": "x" }] }));
        assert_eq!(c.items.len(), 3);
        c.take(&json!({ "talk": 2, "state": "ready", "count": 0, "items": [] }));
        assert!(c.items.is_empty());
        c.take(&Value::Null);
        assert!(!c.there && !c.open);
    }

    #[test]
    fn keeps_a_message_that_could_not_be_sent() {
        let mut c = Chat { state: State::Ready, draft: " scan it ".into(), ..Default::default() };
        c.say(&mut |_, _| false);
        assert_eq!(c.draft, " scan it ");
        let mut log = Vec::new();
        c.say(&mut told(&mut log));
        assert!(c.draft.is_empty());
        assert_eq!(log, [("say".to_string(), json!({ "text": "scan it", "picture": false }))]);
        // Nobody listens, or not now.
        for state in [State::Off, State::Busy, State::Auth, State::Starting, State::Failed] {
            let mut c = Chat { state, draft: "x".into(), ..Default::default() };
            c.say(&mut |_, _| panic!("{state:?}"));
        }
        assert!(Chat { state: State::Off, agent: Some("a".into()), draft: "x".into(), ..Default::default() }.can_say());
        assert!(Chat { state: State::Busy, queues: true, draft: "x".into(), ..Default::default() }.can_say());
    }

    #[test]
    fn keeps_what_is_being_written_and_forgets_a_key() {
        let mut c = Chat::default();
        c.take(&json!({ "instructions": "Be short" }));
        assert_eq!(c.writing, "Be short");
        c.writing.push_str(" and kind");
        c.take(&json!({ "instructions": "Be short", "agents": [{ "id": "api", "name": "K", "login": "none" }] }));
        assert_eq!(c.writing, "Be short and kind");
        assert!(c.agents[0].starts);
        let (ctx, mut log) = (egui::Context::default(), Vec::new());
        (c.key, c.paged) = ("secret".into(), true);
        ctx.data_mut(|d| d.insert_persisted(key_id(), egui::text_edit::TextEditState::default()));
        // Nothing while the page is shown.
        c.settings_left(&ctx, &mut told(&mut log));
        assert!(c.key == "secret" && log.is_empty());
        c.settings_left(&ctx, &mut told(&mut log));
        c.settings_left(&ctx, &mut told(&mut log));
        assert!(c.key.is_empty() && ctx.data_mut(|d| d.get_persisted::<egui::text_edit::TextEditState>(key_id())).is_none());
        assert_eq!(log, [("instructions".to_string(), json!({ "text": "Be short and kind" }))], "once");
    }

    #[test]
    fn looks_for_agents_when_the_card_is_first_seen() {
        let (ctx, mut c) = (egui::Context::default(), Chat::default());
        crate::look::install();
        crate::look::fonts(&ctx);
        c.take(&json!({ "agents": [{ "id": "api", "name": "K", "login": "none" }] }));
        let mut log = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 900.0))), ..Default::default() };
            let _ = ctx.run_ui(input, |ui| c.panel(ui, &mut told(&mut log)));
        }
        assert_eq!(log.iter().filter(|l| l.0 == "look").count(), 1, "{log:?}");
    }

    #[test]
    fn a_page_that_is_also_drawn_unseen_can_be_typed_in() {
        let (ctx, mut c) = (egui::Context::default(), Chat::default());
        crate::look::install();
        crate::look::fonts(&ctx);
        c.take(&json!({ "agents": [{ "id": "api", "name": "K", "login": "none" }] }));
        let mut log = Vec::new();
        for (k, id) in [(0, key_id()), (1, Id::unique(("assistant instructions", true)))] {
            ctx.memory_mut(|m| m.request_focus(id));
            for (n, typed) in ["", "a", "b"].iter().enumerate() {
                let events = if typed.is_empty() { vec![] } else { vec![egui::Event::Text(typed.to_string())] };
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 3000.0))), time: Some((k * 3 + n) as f64 * 0.1), events, ..Default::default() };
                let _ = ctx.run_ui(input, |ui| {
                    ui.scope_builder(UiBuilder::new().disabled().invisible(), |ui| c.settings(ui, &mut Wishes::default(), &mut told(&mut log)));
                    c.settings(ui, &mut Wishes::default(), &mut told(&mut log));
                });
            }
        }
        assert_eq!((c.key.as_str(), c.writing.as_str()), ("ab", "ab"));
        assert!(log.is_empty(), "not sent while it is being written: {log:?}");
    }

    #[test]
    fn shows_where_a_link_leads() {
        assert_eq!(host("https://example.com/a?b#c"), "example.com");
        assert_eq!(host("http://localhost:8080/x"), "localhost:8080");
        assert_eq!(host("https://good.com@evil.com/"), "evil.com");
        assert_eq!(host("https://evil.com\\@good.com"), "evil.com");
    }

    /// Draws the card with these events, and returns what was pressed.
    fn frame(ctx: &egui::Context, c: &mut Chat, time: f64, events: Vec<egui::Event>) -> Vec<(String, Value)> {
        let mut log = Vec::new();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(320.0, 700.0))), time: Some(time), events, ..Default::default() };
        let _ = ctx.run_ui(input, |ui| {
            c.keys(&ui.ctx().clone(), true, &mut told(&mut log));
            c.panel(ui, &mut told(&mut log));
        });
        log
    }

    fn key(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    /// A card with a message box that has the focus.
    fn shown(state: &str, items: Value) -> (egui::Context, Chat) {
        let (ctx, mut c) = (egui::Context::default(), Chat::default());
        crate::look::install();
        crate::look::fonts(&ctx);
        let count = items.as_array().unwrap().len();
        c.take(&json!({ "talk": 1, "state": state, "agents": [{ "id": "a", "name": "A" }], "agent": "a", "count": count, "items": items }));
        c.open = true;
        ctx.memory_mut(|m| m.request_focus(input_id()));
        for k in 0..3 {
            frame(&ctx, &mut c, k as f64 * 0.01, vec![]);
        }
        (ctx, c)
    }

    #[test]
    fn enter_sends_all_that_was_typed_and_escape_stops() {
        let (ctx, mut c) = shown("ready", json!([]));
        (c.model, c.picture) = (true, true);
        let log = frame(&ctx, &mut c, 0.1, vec![egui::Event::Text("go".into()), key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(log, [("say".to_string(), json!({ "text": "go", "picture": true }))]);
        assert!(c.draft.is_empty());
        // Another line, not sent.
        assert!(frame(&ctx, &mut c, 0.2, vec![egui::Event::Text("a".into()), key(Key::Enter, Modifiers::SHIFT), egui::Event::Text("b".into())]).is_empty());
        assert_eq!(c.draft, "a\nb");
        let (ctx, mut c) = shown("busy", json!([]));
        assert_eq!(frame(&ctx, &mut c, 0.1, vec![key(Key::Escape, Modifiers::NONE)]), [("stop".to_string(), json!({}))]);
        assert!(ctx.memory(|m| m.has_focus(input_id())), "one can type on");
    }

    #[test]
    fn a_second_click_does_not_answer_the_next_question() {
        let (ctx, mut c) = shown("busy", json!([{ "n": 0, "kind": "ask", "id": 7, "text": "Lights on?" }]));
        // Where the yes is: the topmost place that answers, once the question has stood for a while.
        frame(&ctx, &mut c, 2.0, vec![]);
        let button = |down, at| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: down, modifiers: Modifiers::NONE };
        let click = |ctx: &egui::Context, c: &mut Chat, time: f64, at| {
            let mut log = frame(ctx, c, time, vec![egui::Event::PointerMoved(at)]);
            log.extend(frame(ctx, c, time + 0.01, vec![button(true, at)]));
            log.extend(frame(ctx, c, time + 0.02, vec![button(false, at)]));
            log
        };
        let (mut time, mut found) = (3.0, None);
        'all: for y in (40..300).step_by(8) {
            time += 1.0;
            let at = pos2(36.0, y as f32);
            if click(&ctx, &mut c, time, at).iter().any(|(what, with)| what == "answer" && with["yes"] == true && with["id"] == 7) {
                found = Some(at);
                break 'all;
            }
        }
        let at = found.expect("it can be answered");
        assert!(click(&ctx, &mut c, time + 1.0, at).is_empty(), "answered once");
        // The next one at the very same place: not before it could be read.
        c.take(&json!({ "talk": 1, "state": "busy", "agents": [{ "id": "a", "name": "A" }], "agent": "a", "count": 1, "items": [{ "n": 0, "kind": "ask", "id": 8, "text": "Replace it?" }] }));
        assert!(click(&ctx, &mut c, time + 2.0, at).is_empty());
        assert!(click(&ctx, &mut c, time + 2.3, at).is_empty());
        // Nor at once after something lay over it.
        c.unread(time + 3.9);
        assert!(click(&ctx, &mut c, time + 4.0, at).is_empty());
        assert_eq!(click(&ctx, &mut c, time + 6.0, at), [("answer".to_string(), json!({ "id": 8, "yes": true, "always": false }))]);
    }

    #[test]
    fn a_long_question_is_read_to_its_end_first() {
        for (words, whole) in [(5, true), (400, false)] {
            let (ctx, mut c) = shown("busy", json!([{ "n": 0, "kind": "ask", "id": 7, "about": "replaces", "text": "word ".repeat(words) }]));
            frame(&ctx, &mut c, 2.0, vec![]);
            assert_eq!(c.standing[&7].whole, whole);
        }
    }

    #[test]
    fn shortens_between_letters() {
        let mut text = "aéé".to_string();
        shorten(&mut text, 4);
        assert_eq!(text, "aé");
    }

    #[test]
    fn draws_the_latest_parts_and_every_open_question() {
        let mut c = Chat { items: (0..1000).map(|_| Item { kind: Kind::Agent, ..Default::default() }).collect(), ..Default::default() };
        assert_eq!(c.from(), 800);
        (790..810).for_each(|n| c.items[n].kind = Kind::Tool);
        assert_eq!(c.from(), 790);
        c.items[500] = Item { kind: Kind::Ask, ..Default::default() };
        assert_eq!(c.from(), 500);
        assert_eq!(laid_out(&"é".repeat(LAID_OUT + 5)).len(), 2);
    }
}

#[cfg(test)]
#[path = "chat_states.rs"]
mod states;
