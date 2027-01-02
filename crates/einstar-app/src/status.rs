//! What the scanner program says about itself, and what follows from it for the window: which
//! buttons can be pressed and what the texts say. The same rules as on the web page.

use serde_json::{Map, Value};

use crate::outside;
use crate::pictures::{thin, Thin};
use crate::report::{self, Mark};

/// The order pictures come in.
pub const RIGHT: usize = 0;
pub const LEFT: usize = 1;
pub const COLOR: usize = 2;
pub const DEPTH: usize = 3;
/// Frames in 3 seconds.
pub const TAKE_BACK: u64 = 33;

/// What the window is for now: the scanner, the way from the points to a finished mesh, or looking
/// at the result and measuring it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Workspace {
    #[default]
    Scanning,
    Processing,
    Inspection,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub workspace: Workspace,
    pub scanner: bool,
    /// Of the program.
    pub version: String,
    pub phase: String,
    /// Whether scanning makes sounds; None if this program makes none.
    pub sounds: Option<bool>,
    pub ask: Ask,
    pub color: bool,
    pub message: Option<String>,
    /// How that is meant; see `meant`.
    pub mark: Option<Mark>,
    /// A phone or a tracker on the scanner.
    pub outside: Option<outside::Told>,
    pub exposure_us: f64,
    pub brightness: i64,
    /// What computes the depth.
    pub engine: String,
    pub fps: [f64; 4],
    /// How many stickers and tags are in view, if they were looked for.
    pub seen: Option<[u64; 2]>,
    /// Another number when there are other scans or projects, or they are called otherwise.
    pub listed: u64,
    pub scan: Scan,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usual {
    pub detail: f64,
    pub range: [f64; 2],
    pub points: bool,
    pub markers: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scan {
    /// Why this computer cannot scan.
    pub unavailable: Option<String>,
    pub on: bool,
    pub frames: u64,
    pub problem: Option<String>,
    /// What the person who scans should do now, such as going closer.
    pub hint: Option<String>,
    pub spacing: f64,
    pub next_spacing: f64,
    pub range: [f64; 2],
    /// The kinds of stickers and tags that are looked for.
    pub markers: Vec<String>,
    /// What new scans begin with.
    pub usual: Usual,
    pub points: bool,
    pub table: bool,
    pub no_table: bool,
    /// Where a person put it.
    pub stands: crate::place::Stands,
    pub holes: String,
    pub cuts: u64,
    /// The project that is open, by its folder.
    pub project: Option<String>,
    /// Counts the changes to the scans that are shown beside it.
    pub others: u64,
    /// How many those are.
    pub beside: usize,
    /// Those that cannot be shown, and why.
    pub left_out: Vec<(String, String)>,
    /// Name and size on disk.
    pub saved: Option<(String, f64)>,
    /// What to say as long as the disk does not take all of it.
    pub unwritten: Option<String>,
    /// Its mesh is nowhere but in the program, as the disk did not take it.
    pub mesh_unsaved: bool,
    pub job: Option<(String, f64)>,
    /// The shapes and dimensions measured on it.
    pub inspect: Option<crate::features::Inspect>,
    pub refined: Option<Refined>,
    pub start: u64,
    pub model: Option<Size>,
    /// What the next mesh would be made with; None if this program makes none.
    pub make: Option<Map<String, Value>>,
    pub mesh: Option<Mesh>,
    /// What was done to the mesh, and what is chosen of it.
    pub edit: Option<crate::edit::Edit>,
    /// Why the mesh that was edited, or its edits, could not be read.
    pub unread: Option<String>,
    /// How many edits the mesh there is has, also when it is out of date and `edit` is not told.
    pub edits: u64,
    /// The small pieces of the points that are marked.
    pub stray: Option<crate::edit::Stray>,
    /// The scanner lies still, so the scan waits by itself.
    pub resting: bool,
    /// About where the object is, as the scan is shown, and how far it reaches from there.
    pub object: Option<([f64; 3], f64)>,
    /// Where the scan should be better was asked for, and is shown as soon as it is found.
    pub checking: bool,
    /// Whether the program can make one scan of this one and another.
    pub adds: bool,
    /// The other scan is being added, and the person has to say how.
    pub adding: Option<Adding>,
    /// Whether the program can compare the scan with a model of how it should be.
    pub compares: bool,
    pub comparing: Option<Comparing>,
    /// The kinds of file the model can be saved as now; None if the program does not tell.
    pub saves: Option<Vec<String>>,
    pub thin: Option<Thin>,
}

/// The mesh that was made of the scan.
#[derive(Clone, Debug, PartialEq)]
pub struct Mesh {
    pub settings: Map<String, Value>,
    pub detail: f64,
    pub triangles: u64,
    /// The scan is still as it was then.
    pub current: bool,
    /// It is what one sees.
    pub shown: bool,
    /// Within how many mm half and 95 of 100 of the scanned points are.
    pub apart: Option<[f64; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Refined {
    pub found: u64,
    pub before: f64,
    pub after: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub version: u64,
    pub corners: u64,
    pub triangles: u64,
}

/// What a person can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Start,
    Connect,
    Scan,
    New,
    Back,
    Refine,
    Cut,
    /// Finding small pieces of the points, and deleting them.
    Stray,
    /// Moving and turning the scan.
    Position,
    Uncut,
    Measure,
    Gaps,
    Mesh,
    Edit,
    Add,
    Table,
    Holes,
    Open,
    ToExstar,
    Save,
    SaveStl,
}

/// How an agent asked to show the model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    /// Tells one time from the next; 0 before the first.
    pub count: u64,
    /// Degrees to the right of the front, and up.
    pub yaw: f64,
    pub pitch: f64,
    pub centre: Option<[f64; 3]>,
    pub width: f64,
}

impl Status {
    /// How the message is meant. The program says it with each one.
    pub fn meant(&self) -> Mark {
        self.mark.unwrap_or(Mark::Bad)
    }

    pub fn read(v: &Value) -> Self {
        let text = |v: &Value| v.as_str().map(str::to_string);
        let number = |v: &Value| v.as_f64().unwrap_or(0.0);
        let count = |v: &Value| v.as_u64().unwrap_or(0);
        let yes = |v: &Value| v.as_bool().unwrap_or(false);
        let s = &v["scan"];
        Status {
            workspace: match v["workspace"].as_str() {
                Some("processing") => Workspace::Processing,
                Some("inspection") => Workspace::Inspection,
                _ => Workspace::Scanning,
            },
            scanner: yes(&v["scanner"]),
            version: text(&v["version"]).unwrap_or_default(),
            phase: text(&v["phase"]).unwrap_or_default(),
            sounds: v["sounds"].as_bool(),
            ask: Ask {
                count: count(&v["view"]["count"]),
                yaw: number(&v["view"]["yaw"]),
                pitch: number(&v["view"]["pitch"]),
                centre: v["view"]["centre"].as_array().filter(|c| c.len() == 3).map(|c| [0, 1, 2].map(|k| number(&c[k]))),
                width: v["view"]["width_mm"].as_f64().unwrap_or(100.0),
            },
            color: yes(&v["color"]),
            message: text(&v["message"]),
            mark: Some(report::read_mark(&v["message_mark"])).filter(|m| *m != Mark::Unknown),
            outside: outside::Told::read(&v["outside"]),
            exposure_us: number(&v["ir_exposure_us"]),
            brightness: v["brightness"].as_i64().unwrap_or(0),
            engine: text(&v["depth_on"]).unwrap_or_default(),
            fps: std::array::from_fn(|i| number(&v["fps"][i])),
            seen: v["seen"].is_object().then(|| [count(&v["seen"]["stickers"]), count(&v["seen"]["tags"])]),
            listed: count(&v["listed"]),
            scan: Scan {
                unavailable: text(&s["unavailable"]),
                on: yes(&s["on"]),
                frames: count(&s["frames"]),
                problem: text(&s["problem"]),
                hint: text(&s["hint"]["say"]),
                spacing: number(&s["spacing_mm"]),
                next_spacing: number(&s["next_spacing_mm"]),
                range: [number(&s["range_mm"][0]), number(&s["range_mm"][1])],
                markers: s["markers"].as_array().into_iter().flatten().filter_map(text).collect(),
                usual: Usual {
                    detail: number(&s["usual"]["detail_mm"]),
                    range: [number(&s["usual"]["range_mm"][0]), number(&s["usual"]["range_mm"][1])],
                    points: yes(&s["usual"]["points"]),
                    markers: s["usual"]["markers"].as_array().into_iter().flatten().filter_map(text).collect(),
                },
                points: s["result"] == "points",
                table: yes(&s["table"]),
                no_table: yes(&s["no_table"]),
                stands: crate::place::Stands::read(&s["position"]),
                holes: text(&s["holes"]).unwrap_or_default(),
                cuts: count(&s["cuts"]),
                project: text(&s["project"]),
                others: count(&s["others"]["version"]),
                beside: s["others"]["scans"].as_array().map_or(0, Vec::len),
                left_out: s["others"]["trouble"].as_array().into_iter().flatten().filter_map(|t| Some((t["name"].as_str()?.into(), t["why"].as_str()?.into()))).collect(),
                unwritten: text(&s["unwritten"]),
                mesh_unsaved: yes(&s["mesh_unsaved"]),
                saved: text(&s["saved"]["name"]).map(|name| (name, number(&s["saved"]["bytes"]))),
                job: text(&s["job"]["what"]).map(|what| (what, number(&s["job"]["share"]))),
                refined: s["refined"].is_object().then(|| Refined {
                    found: count(&s["refined"]["found"]),
                    before: number(&s["refined"]["apart_before_mm"]),
                    after: number(&s["refined"]["apart_mm"]),
                }),
                start: count(&s["start"]),
                model: s["model"].is_object().then(|| Size {
                    version: count(&s["model"]["version"]),
                    corners: count(&s["model"]["corners"]),
                    triangles: count(&s["model"]["triangles"]),
                }),
                resting: yes(&s["resting"]),
                object: serde_json::from_value(s["object"]["at_mm"].clone()).ok().zip(s["object"]["reach_mm"].as_f64()),
                checking: yes(&s["checking"]),
                saves: s["saves"].as_array().map(|a| a.iter().filter_map(text).collect()),
                thin: thin(&s["thin"]),
                adds: s.get("adding").is_some(),
                adding: adding(&s["adding"]),
                compares: s.get("compare").is_some(),
                comparing: comparing(&s["compare"]),
                make: s["make"].as_object().cloned(),
                edit: crate::edit::Edit::read(&s["edit"]),
                unread: text(&s["unread"]),
                edits: s["edits"].as_u64().unwrap_or(0),
                stray: crate::edit::Stray::read(&s["stray"]),
                inspect: crate::features::Inspect::read(&s["inspect"]),
                mesh: s["mesh"].as_object().map(|m| Mesh {
                    settings: m.get("settings").and_then(Value::as_object).cloned().unwrap_or_default(),
                    detail: number(&s["mesh"]["detail_mm"]),
                    triangles: count(&s["mesh"]["triangles"]),
                    current: yes(&s["mesh"]["current"]),
                    shown: yes(&s["mesh"]["shown"]),
                    apart: s["mesh"]["apart_mm"]["half"].as_f64().zip(s["mesh"]["apart_mm"]["most"].as_f64()).map(|(half, most)| [half, most]),
                }),
            },
        }
    }

    pub fn running(&self) -> bool {
        self.phase == "on" || self.phase == "starting"
    }

    /// Whether this picture is of now.
    pub fn shows(&self, view: usize) -> bool {
        self.running() && (view != COLOR || self.color)
    }

    /// What there is to say about stickers and tags in view.
    pub fn in_view(&self) -> String {
        let count = |n: u64, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        match self.seen {
            _ if self.phase != "on" => String::new(),
            Some([0, 0]) => "No stickers or tags in view".into(),
            Some([stickers, 0]) => format!("{} in view", count(stickers, "sticker")),
            Some([0, tags]) => format!("{} in view", count(tags, "tag")),
            Some([stickers, tags]) => format!("{}, {} in view", count(tags, "tag"), count(stickers, "sticker")),
            None if self.scan.markers.is_empty() => "No stickers or tags are ticked".into(),
            None => String::new(),
        }
    }

    /// There is a scan, begun or opened.
    pub fn some(&self) -> bool {
        self.scan.frames > 0 || self.scan.model.is_some()
    }

    /// The model is one that EXStar made. There are no frames to it, so it stays as it is.
    pub fn shown(&self) -> bool {
        self.scan.model.is_some() && self.scan.frames == 0 && !self.scan.on
    }

    pub fn scanning(&self) -> bool {
        self.workspace == Workspace::Scanning
    }

    /// There is a surface to save: the one that is drawn, or the mesh beside the points.
    pub fn surface(&self) -> bool {
        self.scan.model.is_some_and(|m| m.triangles > 0) || self.scan.mesh.as_ref().is_some_and(|m| m.current)
    }

    /// What is drawn is a finished mesh: the one that was made, or one of EXStar.
    pub fn finished(&self) -> bool {
        self.shown() || self.scan.mesh.as_ref().is_some_and(|m| m.current && m.shown)
    }

    /// What is being worked on for a while, and the share of it that is done.
    pub fn job(&self) -> Option<&(String, f64)> {
        self.scan.job.as_ref().or_else(|| self.scan.edit.as_ref()?.long.as_ref())
    }

    pub fn can(&self, what: Do) -> bool {
        let s = &self.scan;
        let (busy, saved) = (s.job.is_some(), s.saved.is_some());
        let model = s.model.filter(|m| m.corners > 0);
        // What is drawn then is not the scan.
        if s.adding.is_some() && !matches!(what, Do::Start | Do::Measure | Do::Add) && !(what == Do::Scan && s.on) {
            return false;
        }
        match what {
            Do::Add => s.adds && !busy && !s.on && saved && s.frames > 0,
            Do::Start => self.scanner && self.phase != "stopping",
            Do::Connect => !self.scanner && self.phase == "off" && !busy,
            Do::Scan => self.scanner && self.phase != "stopping" && s.unavailable.is_none() && !busy,
            Do::New => self.some() || busy,
            Do::Back => !busy && saved && s.frames > TAKE_BACK,
            Do::Refine => !busy && saved && s.frames >= 3,
            Do::Cut => model.is_some() && !self.shown(),
            Do::Position => model.is_some() && !self.shown() && !busy && !s.on && s.adding.is_none(),
            Do::Stray => model.is_some() && !self.shown() && !busy && !s.on,
            Do::Gaps => s.frames > 0 && !busy && (!s.on || s.resting),
            Do::Measure | Do::Save => model.is_some(),
            Do::Uncut => s.cuts > 0,
            Do::Mesh => !busy && !s.on && s.make.is_some() && s.frames > 0,
            Do::Edit => !busy && !s.on && s.edit.as_ref().is_some_and(|e| e.long.is_none()) && s.mesh.as_ref().is_some_and(|m| m.current),
            Do::Table => (s.table || s.no_table) && !self.shown(),
            Do::Holes => !s.points && !self.shown(),
            Do::Open => !busy && !s.on,
            Do::ToExstar => !busy && !s.on && saved && s.frames > 0,
            Do::SaveStl => model.is_some() && self.surface(),
        }
    }

    pub fn lights(&self) -> &'static str {
        match self.phase.as_str() {
            "off" if !self.scanner => "No scanner",
            "off" => "Lights off",
            "starting" => "Starting",
            "on" => "Lights on",
            "stopping" => "Turning lights off",
            "unknown" => "Lights may still be on",
            _ => "Connecting",
        }
    }

    /// There is a scan that is nowhere but in the program.
    pub fn unsaved(&self) -> bool {
        self.some() && self.scan.saved.is_none() && !self.shown()
    }

    /// What is lost when this scan is left, if anything.
    pub fn loses(&self) -> Option<&'static str> {
        let s = &self.scan;
        match () {
            () if self.unsaved() && s.frames > 0 => Some("This scan is not saved. It will be lost."),
            () if s.unwritten.is_some() => Some("The last part of this scan is not saved yet, as the disk does not take it. It will be lost."),
            () if s.mesh_unsaved => Some("The mesh of this scan is not saved, as the disk does not take it. It will be lost."),
            () => None,
        }
    }

    /// What ends when the program does, if that is worth a question. `shared`: others use it too.
    pub fn at_stake(&self, shared: bool) -> Vec<String> {
        let s = &self.scan;
        let mut all = Vec::new();
        if self.unsaved() {
            all.push("This scan is not saved. It will be lost.".into());
        } else if let Some(what) = self.loses() {
            all.push(what.into());
        } else if s.on && s.frames == 0 {
            all.push("A scan is about to begin. It stops.".into());
        } else if s.on {
            all.push(format!("A scan is running. It stops; its {} frames are saved.", s.frames));
        }
        if let Some((what, _)) = self.job() {
            all.push(format!("\u{201c}{what}\u{201d} is not finished. It will have to start again."));
        }
        if shared {
            all.push("The web page or an agent is using the program too. It will stop for them.".into());
        }
        all
    }

    pub fn scan_label(&self) -> &'static str {
        if self.scan.on {
            "Pause"
        } else if self.some() && !self.shown() {
            "Continue"
        } else {
            "Scan"
        }
    }

    /// Where the scan should be better, while that is of the model one sees.
    pub fn thin(&self) -> Option<&Thin> {
        let s = &self.scan;
        s.thin.as_ref().filter(|t| self.scanning() && s.checking && (!s.on || s.resting) && s.model.is_some_and(|m| m.version == t.version))
    }

    /// Frames are being joined but the last one did not fit.
    pub fn lost(&self) -> bool {
        self.scan.on && self.scan.problem.is_some()
    }

    /// How the scan goes on, in one line.
    pub fn progress(&self) -> String {
        let s = &self.scan;
        if let (true, Some(problem)) = (s.on, &s.problem) {
            return problem.clone();
        }
        if s.job.is_some() {
            return String::new();
        }
        if s.on && s.resting {
            return "Waiting: pick up the scanner to go on".into();
        }
        if self.shown() {
            return "The finished model of an EXStar project".into();
        }
        if let (true, true, Some(hint)) = (s.on, self.some(), &s.hint) {
            return hint.clone();
        }
        let later = if self.some() && s.next_spacing != s.spacing { format!(" · shown with {} mm detail, {} mm with the next scan or Refine", s.spacing, s.next_spacing) } else { String::new() };
        let yet = if s.unwritten.is_some() { ", the last part not yet" } else if s.mesh_unsaved { ", its mesh not yet" } else { "" };
        let saved = s.saved.as_ref().map(|(_, bytes)| format!(" · {} saved{yet}", size(*bytes))).unwrap_or_default();
        match (s.on, self.some()) {
            (true, false) => "Point the scanner at the object".into(),
            (true, true) => format!("Scanning · {} frames joined{saved}{later}", s.frames),
            (false, true) if s.adding.is_some() => "Adding another scan to this one".into(),
            (false, true) => match s.refined {
                Some(r) => {
                    let found = if r.found > 0 { format!(" · {} lost frames found", r.found) } else { String::new() };
                    format!("Refined · surfaces {:.2} mm apart, before {:.2}{found}{later}", r.after, r.before)
                }
                // The points are all there; the surface is the next step.
                None if s.points && s.make.is_some() && s.mesh.is_none() && later.is_empty() => format!("Paused · {} frames joined{saved} · Make Mesh in Processing makes the surface", s.frames),
                None => format!("Paused · {} frames joined{saved}{later}", s.frames),
            },
            (false, false) => String::new(),
        }
    }

    pub fn exposure(&self) -> String {
        if self.phase != "on" || self.exposure_us == 0.0 {
            return "–".into();
        }
        let more = match self.brightness {
            0 => String::new(),
            b if b > 0 => format!(" (+{b})"),
            b => format!(" (−{})", -b),
        };
        format!("{:.1} ms{more}", self.exposure_us / 1000.0)
    }

    /// The graphics card's name without its maker.
    pub fn engine_short(&self) -> &str {
        let name = ["NVIDIA GeForce ", "AMD Radeon ", "Intel(R) "].iter().find_map(|maker| self.engine.strip_prefix(maker)).unwrap_or(&self.engine);
        name.split(" (").next().unwrap_or(name)
    }
}

/// One of the ways in which two scans fit, as far as it is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Way {
    pub overlap: Option<f64>,
    pub apart: Option<f64>,
}

/// What the program asks while another scan is added to this one.
#[derive(Clone, Debug, PartialEq)]
pub struct Adding {
    pub other: String,
    /// It needs the same places on both; otherwise one of the ways.
    pub points: bool,
    /// Only its place in the project is looked for, against this one.
    pub putting: bool,
    pub first: String,
    pub why: Option<String>,
    pub ways: Vec<Way>,
    /// What is drawn: the number of the way, or 0 for this scan and 1 for the other.
    pub look: usize,
}

fn adding(v: &Value) -> Option<Adding> {
    let ways = v["ways"].as_array().into_iter().flatten().map(|w| Way { overlap: w["overlap"].as_f64(), apart: w["apart_mm"].as_f64() });
    Some(Adding {
        other: v["other"].as_str()?.into(),
        first: v["first"].as_str().unwrap_or_default().into(),
        putting: v["putting"] == true,
        points: v["step"] == "points",
        why: v["why"].as_str().map(str::to_string),
        ways: ways.collect(),
        look: if v["look"] == "other" { 1 } else { v["look"].as_u64().unwrap_or(0) as usize },
    })
}

/// What is drawn of a comparison.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Look {
    Way(usize),
    Scan,
    Reference,
    #[default]
    Distance,
}

/// How far the scan is from the reference, in mm or as a share.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub within: f64,
    pub half: f64,
    pub most: f64,
    pub outside: f64,
    pub inside: f64,
    pub seen: f64,
    pub beyond: f64,
    /// The worst first: how far off, how many mm across, where, and the way it faces.
    pub places: Vec<(f64, f64, [f64; 3], [f64; 3])>,
    /// Also those that are not listed.
    pub count: usize,
}

/// The reference the scan is compared with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparing {
    pub id: u64,
    pub file: String,
    /// The scan is still as it was then.
    pub current: bool,
    /// It is what one sees, in Inspection.
    pub shown: bool,
    pub why: Option<String>,
    pub note: Option<String>,
    /// In so many ways it fits.
    pub ways: usize,
    pub look: Look,
    pub within: f64,
    /// Only once it is sure how the reference lies.
    pub found: Option<Found>,
}

impl Comparing {
    /// The way that is asked about.
    pub fn way(&self) -> Option<usize> {
        if let Look::Way(k) = self.look { Some(k).filter(|_| self.found.is_none()) } else { None }
    }

    /// Places have to be pressed on both.
    pub fn points(&self) -> bool {
        self.current && self.found.is_none() && self.way().is_none()
    }

    /// Which of the two is drawn for that: 0 for the scan.
    pub fn side(&self) -> usize {
        usize::from(self.look == Look::Reference)
    }

    /// Why it is not sure, as a sentence before others.
    pub fn reason(&self) -> String {
        self.why.as_ref().map_or(String::new(), |w| format!("{w}. "))
    }
}

fn comparing(v: &Value) -> Option<Comparing> {
    let number = |v: &Value| v.as_f64().unwrap_or(0.0);
    let text = |v: &Value| v.as_str().map(str::to_string);
    let r = &v["result"];
    Some(Comparing {
        id: v["id"].as_u64()?,
        file: text(&v["file"]).unwrap_or_default(),
        current: v["current"] == true,
        shown: v["shown"] == true,
        why: text(&v["why"]),
        note: text(&v["note"]),
        ways: v["ways"].as_array().map_or(0, Vec::len),
        look: match v["look"].as_str() {
            Some("scan") => Look::Scan,
            Some("reference") => Look::Reference,
            _ => v["look"].as_u64().map_or(Look::Distance, |k| Look::Way(k as usize)),
        },
        within: number(&v["within_mm"]),
        found: r.is_object().then(|| Found {
            within: number(&r["within_share"]),
            half: number(&r["half_mm"]),
            most: number(&r["most_mm"]),
            outside: number(&r["outside_mm"]),
            inside: number(&r["inside_mm"]),
            seen: number(&r["seen_share"]),
            beyond: number(&r["beyond_share"]),
            places: r["places"].as_array().into_iter().flatten().filter_map(|p| Some((p["off_mm"].as_f64()?, p["across_mm"].as_f64()?, serde_json::from_value(p["at"].clone()).ok()?, serde_json::from_value(p["facing"].clone()).ok()?))).collect(),
            count: r["places_count"].as_u64().unwrap_or(0) as usize,
        }),
    })
}

/// The name of a scan, which is when it was begun, as people write it.
pub fn day(name: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let read = || {
        let (day, time) = name.split_once(' ')?;
        // The second one within a second has a number.
        let (time, more) = time.split_once(' ').map_or((time, String::new()), |(time, more)| (time, format!(" {more}")));
        let parts = |s: &str| s.split('-').map(|n| n.parse::<usize>().ok()).collect::<Option<Vec<_>>>();
        let ([year, month, day], [hour, minute, _]) = (parts(day)?.try_into().ok()?, parts(time)?.try_into().ok()?);
        let month = MONTHS.get(usize::checked_sub(month, 1)?)?;
        Some(format!("{day} {month} {year}, {hour:02}:{minute:02}{more}"))
    };
    read().unwrap_or_else(|| name.to_string())
}

/// How a saved scan is called in the list, and what else its name says: one taken over from
/// EXStar has the project and then its group.
pub fn scan_title(name: &str) -> (String, String) {
    // Its project comes first.
    let name = name.rsplit('/').next().unwrap_or_default();
    let Some((from, more)) = name.split_once(" (EXStar)") else { return (day(name), String::new()) };
    match from.split_once(" - ") {
        Some((project, group)) => (format!("{project}{more}"), format!("EXStar, {group}")),
        None => (format!("{from}{more}"), "EXStar".into()),
    }
}

/// A big number as one says it.
pub fn count(n: u64) -> String {
    match n as f64 {
        n if n < 1e4 => format!("{n}"),
        n if n < 9.995e5 => format!("{:.0} thousand", n / 1e3),
        n => format!("{:.2} million", n / 1e6),
    }
}

pub fn size(bytes: f64) -> String {
    if bytes < 1e9 { format!("{:.0} MB", bytes / 1e6) } else { format!("{:.1} GB", bytes / 1e9) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state(scan: Value) -> Status {
        let mut all = json!({
            "unavailable": null, "on": false, "frames": 0, "problem": null, "spacing_mm": 1.0, "next_spacing_mm": 1.0, "range_mm": [0.0, 1000.0],
            "result": "surface", "table": false, "no_table": false, "holes": "keep", "cuts": 0, "saved": null, "job": null, "refined": null, "start": 0, "model": null,
        });
        scan.as_object().unwrap().iter().for_each(|(k, v)| all[k] = v.clone());
        Status::read(&json!({
            "seq": 3, "scanner": true, "phase": "on", "color": true, "message": null, "ir_exposure_us": 1520, "brightness": -2,
            "depth_on": "NVIDIA GeForce RTX 4080 (Vulkan)", "scan": all, "fps": [10.0, 10.0, 5.0, 9.5],
        }))
    }

    #[test]
    fn knows_a_finished_mesh() {
        // Older programs tell of no workspace.
        assert!(state(json!({})).scanning());
        assert_eq!(Status::read(&json!({ "workspace": "inspection", "scan": {} })).workspace, Workspace::Inspection);
        let model = json!({ "version": 4, "corners": 10, "triangles": 8 });
        let mesh = |current: bool, shown: bool| json!({ "frames": 9, "model": model, "mesh": { "current": current, "shown": shown, "triangles": 8, "detail_mm": 1.0, "settings": {} } });
        assert!(state(mesh(true, true)).finished());
        assert!(!state(mesh(false, false)).finished() && !state(json!({ "frames": 9, "model": model })).finished());
        // That of EXStar has no frames.
        assert!(state(json!({ "model": model })).finished());
    }

    #[test]
    fn says_how_the_scan_goes_on() {
        let saved = json!({ "name": "a", "bytes": 2_340_000_000u64 });
        for (scan, text) in [
            (json!({}), ""),
            (json!({ "on": true }), "Point the scanner at the object"),
            (json!({ "on": true, "problem": "Lost", "resting": true }), "Lost"),
            (json!({ "on": true, "frames": 12, "hint": { "name": "near", "say": "Too close: move back a little" } }), "Too close: move back a little"),
            (json!({ "on": true, "frames": 12, "resting": true }), "Waiting: pick up the scanner to go on"),
            (json!({ "on": true, "frames": 12, "saved": saved }), "Scanning · 12 frames joined · 2.3 GB saved"),
            (json!({ "frames": 12, "next_spacing_mm": 0.5 }), "Paused · 12 frames joined · shown with 1 mm detail, 0.5 mm with the next scan or Refine"),
            (json!({ "frames": 12, "result": "points", "make": { "holes": "small" } }), "Paused · 12 frames joined · Make Mesh in Processing makes the surface"),
            (json!({ "frames": 12, "refined": { "found": 4, "apart_before_mm": 0.31, "apart_mm": 0.1 } }), "Refined · surfaces 0.10 mm apart, before 0.31 · 4 lost frames found"),
            (json!({ "frames": 12, "job": { "what": "Refining", "share": 0.5 } }), ""),
        ] {
            assert_eq!(state(scan.clone()).progress(), text, "{scan}");
        }
        let s = state(json!({}));
        assert_eq!((s.exposure().as_str(), s.engine_short(), s.lights()), ("1.5 ms (−2)", "RTX 4080", "Lights on"));
    }

    #[test]
    fn says_which_scans_come_from_exstar() {
        for (name, title, about) in [
            ("2026-11-05 14-20-30", "5 Nov 2026, 14:20", ""),
            ("Finger - ProjectGroup_3 (EXStar) (2)", "Finger (2)", "EXStar, ProjectGroup_3"),
            ("Finger (EXStar)", "Finger", "EXStar"),
        ] {
            assert_eq!(scan_title(name), (title.to_string(), about.to_string()));
        }
    }

    #[test]
    fn asks_how_another_scan_fits() {
        let of = |adding: Value| state(json!({ "frames": 12, "saved": { "name": "a", "bytes": 5 }, "model": { "version": 1, "corners": 9, "triangles": 0 }, "adding": adding }));
        assert!(!state(json!({ "frames": 12, "saved": { "name": "a", "bytes": 5 } })).can(Do::Add) && of(Value::Null).can(Do::Add) && of(Value::Null).can(Do::Cut));
        let s = of(json!({ "other": "b", "step": "way", "why": "It looks the same turned round", "ways": [{ "overlap": 0.4, "apart_mm": 0.1 }, { "overlap": 0.3, "apart_mm": 0.2 }], "look": 1 }));
        assert!(s.can(Do::Add) && !s.can(Do::Cut) && !s.can(Do::Open) && !s.can(Do::Save));
        let a = s.scan.adding.unwrap();
        assert_eq!((a.points, a.look, a.ways[1]), (false, 1, Way { overlap: Some(0.3), apart: Some(0.2) }));
        let a = of(json!({ "other": "b", "step": "points", "look": "other" })).scan.adding.unwrap();
        assert_eq!((a.points, a.look, a.why), (true, 1, None));
    }

    #[test]
    fn looks_for_gaps_while_scanning_waits() {
        let can = |scan| state(scan).can(Do::Gaps);
        assert!(can(json!({ "frames": 12 })) && can(json!({ "frames": 12, "on": true, "resting": true })));
        assert!(!can(json!({})) && !can(json!({ "frames": 12, "on": true })) && !can(json!({ "frames": 12, "job": { "what": "x", "share": 0 } })));
    }

    #[test]
    fn shows_thin_places_only_on_their_model() {
        let thin = json!({ "version": 4, "advice": "Go on at the back", "spots": [{ "at": [1, 2, 3], "facing": [0, 0, 1], "radius_mm": 8, "edge": [[9, 2, 3], [1, 9, 3], [1, 2, 9]] }] });
        let of = |version: u64, on: bool| state(json!({ "frames": 12, "on": on, "checking": true, "thin": thin, "model": { "version": version, "corners": 9, "triangles": 0 } }));
        let s = of(4, false);
        assert_eq!(s.thin().map(|t| (t.advice.as_str(), t.spots[0].0.at[0], t.spots[0].1.len())), Some(("Go on at the back", [1.0, 2.0, 3.0], 3)));
        assert!(of(5, false).thin().is_none() && of(4, true).thin().is_none());
        // Nor unless someone asked.
        let mut unasked = of(4, false);
        unasked.scan.checking = false;
        assert!(unasked.thin().is_none());
    }

    #[test]
    fn reads_the_mesh_that_was_made() {
        let make = json!({ "detail_mm": 0.5, "holes": "all" });
        let s = state(json!({ "frames": 12, "make": make, "mesh": { "settings": make, "detail_mm": 0.5, "corners": 7, "triangles": 1_234_567, "current": true, "shown": false, "apart_mm": { "half": 0.0, "most": 0.05, "worst": 0.4 }, "seconds": 3.1 } }));
        let m = s.scan.mesh.as_ref().unwrap();
        assert_eq!((Some(&m.settings), m.detail, m.current, m.shown, m.apart), (s.scan.make.as_ref(), 0.5, true, false, Some([0.0, 0.05])));
        assert!(s.can(Do::Mesh) && !state(json!({ "frames": 12 })).can(Do::Mesh) && !state(json!({ "frames": 12, "make": make, "on": true })).can(Do::Mesh));
        assert_eq!([m.triangles, 999_600, 12_345, 9_000].map(count), ["1.23 million", "1.00 million", "12 thousand", "9000"]);
    }

    #[test]
    fn writes_when_a_scan_was_begun() {
        for (name, text) in [("2026-12-31 20-45-14", "31 Dec 2026, 20:45"), ("2026-01-02 03-04-05", "2 Jan 2026, 03:04"), ("2026-12-31 22-03-04 (2)", "31 Dec 2026, 22:03 (2)"), ("cup", "cup"), ("2026-13-01 01-01-01", "2026-13-01 01-01-01"), ("my-cup is blue", "my-cup is blue")] {
            assert_eq!(day(name), text);
        }
    }

    #[test]
    fn says_what_ends_with_the_program() {
        let saved = json!({ "name": "a", "bytes": 5 });
        for (scan, shared, starts) in [
            (json!({}), false, &[][..]),
            // Everything of a paused scan is on the disk.
            (json!({ "frames": 12, "saved": saved }), false, &[]),
            (json!({}), true, &["The web page"]),
            (json!({ "on": true }), false, &["A scan is about to begin"]),
            (json!({ "frames": 12, "on": true }), false, &["This scan is not saved"]),
            (json!({ "frames": 12, "saved": saved, "unwritten": "The disk is full" }), false, &["The last part of this scan"]),
            (json!({ "frames": 12, "saved": saved, "mesh_unsaved": true }), false, &["The mesh of this scan"]),
            (json!({ "frames": 12, "saved": saved, "on": true, "cuts": 1 }), true, &["A scan is running. It stops; its 12 frames", "The web page"]),
            (json!({ "frames": 12, "saved": saved, "job": { "what": "Refining", "share": 0.5 } }), false, &["\u{201c}Refining\u{201d}"]),
        ] {
            let all = state(scan.clone()).at_stake(shared);
            assert!(all.len() == starts.len() && all.iter().zip(starts).all(|(a, b)| a.starts_with(b)), "{scan}: {all:?}");
        }
    }

    #[test]
    fn counts_stickers_and_tags() {
        let on = |color, seen, markers: &[&str]| {
            let mut s = Status { phase: "on".into(), color, seen, ..Status::default() };
            s.scan.markers = markers.iter().map(|m| m.to_string()).collect();
            s
        };
        assert_eq!(on(true, Some([7, 1]), &["dots-6"]).in_view(), "1 tag, 7 stickers in view");
        assert_eq!(on(true, Some([1, 0]), &["dots-6"]).in_view(), "1 sticker in view");
        assert_eq!(on(true, Some([0, 0]), &["dots-6"]).in_view(), "No stickers or tags in view");
        assert_eq!(on(true, None, &["dots-6"]).in_view(), "");
        assert_eq!(on(true, None, &[]).in_view(), "No stickers or tags are ticked");
        // They are found without the colour light, too.
        assert_eq!(on(false, Some([0, 3]), &["tags-20"]).in_view(), "3 tags in view");
        assert_eq!(Status { phase: "off".into(), ..on(true, Some([7, 1]), &[]) }.in_view(), "");
        let read = Status::read(&json!({ "seen": { "stickers": 2, "tags": 3, "known": 1 }, "scan": { "markers": ["dots-6", "tags-20"] } }));
        assert_eq!((read.seen, read.scan.markers), (Some([2, 3]), vec!["dots-6".to_string(), "tags-20".to_string()]));
    }

    #[test]
    fn shows_no_old_pictures() {
        let shows = |phase: &str, color| {
            let s = Status { phase: phase.into(), color, ..Status::default() };
            [RIGHT, LEFT, COLOR, DEPTH].map(|k| s.shows(k))
        };
        assert_eq!(shows("on", true), [true; 4]);
        assert_eq!(shows("on", false), [true, true, false, true]);
        for phase in ["", "off", "stopping", "unknown"] {
            assert_eq!(shows(phase, true), [false; 4], "{phase}");
        }
    }

    #[test]
    fn looks_for_the_scanner_again() {
        let without = |scan| Status { scanner: false, phase: "off".into(), ..state(scan) };
        assert!(without(json!({})).can(Do::Connect) && !without(json!({})).can(Do::Start));
        assert!(!state(json!({})).can(Do::Connect));
        assert!(!without(json!({ "job": { "what": "x", "share": 0 } })).can(Do::Connect));
    }

    #[test]
    fn a_model_of_exstar_stays_as_it_is() {
        let s = state(json!({ "table": true, "model": { "version": 1, "corners": 9, "triangles": 3 } }));
        assert_eq!((s.scan_label(), s.progress().as_str(), s.at_stake(false).len()), ("Scan", "The finished model of an EXStar project", 0));
        assert!([Do::Cut, Do::Table, Do::Holes, Do::Refine, Do::ToExstar].iter().all(|d| !s.can(*d)));
        assert!([Do::Scan, Do::New, Do::Measure, Do::Save, Do::SaveStl, Do::Open].iter().all(|d| s.can(*d)));
        let saved = |on| state(json!({ "on": on, "frames": 9, "saved": { "name": "a", "bytes": 5 } }));
        assert!(saved(false).can(Do::ToExstar) && !saved(true).can(Do::ToExstar));
    }

    #[test]
    fn offers_only_what_can_be_done() {
        let all = [Do::Start, Do::Scan, Do::New, Do::Back, Do::Refine, Do::Cut, Do::Uncut, Do::Measure, Do::Table, Do::Holes, Do::Open, Do::Save, Do::SaveStl];
        let can = |scan| {
            let s = state(scan);
            all.into_iter().filter(|d| s.can(*d)).collect::<Vec<_>>()
        };
        assert_eq!(can(json!({})), [Do::Start, Do::Scan, Do::Holes, Do::Open]);
        let (saved, cloud) = (json!({ "name": "a", "bytes": 5 }), json!({ "version": 1, "corners": 9, "triangles": 0 }));
        assert_eq!(
            can(json!({ "frames": 40, "saved": saved, "model": cloud, "result": "points", "cuts": 1, "table": true })),
            [Do::Start, Do::Scan, Do::New, Do::Back, Do::Refine, Do::Cut, Do::Uncut, Do::Measure, Do::Table, Do::Open, Do::Save]
        );
        assert_eq!(can(json!({ "frames": 40, "saved": saved, "job": { "what": "x", "share": 0 } })), [Do::Start, Do::New, Do::Holes]);
    }

    #[test]
    fn reads_how_a_comparison_goes() {
        let of = |compare: Value| Status::read(&json!({ "workspace": "inspection", "scan": { "frames": 3, "compare": compare } })).scan;
        assert!(of(Value::Null).compares && of(Value::Null).comparing.is_none());
        let asks = of(json!({ "id": 7, "file": "a.stl", "current": true, "shown": true, "sure": false, "why": "It fits in more than one way", "step": "way", "look": 1, "ways": [{}, {}], "within_mm": 0.2, "result": null })).comparing.unwrap();
        assert!(asks.way() == Some(1) && !asks.points() && asks.ways == 2 && asks.reason() == "It fits in more than one way. ");
        let places = of(json!({ "id": 7, "file": "a.stl", "current": true, "shown": true, "step": "points", "look": "reference", "ways": [], "result": null })).comparing.unwrap();
        assert!(places.points() && places.side() == 1 && places.way().is_none());
        let done = of(json!({ "id": 7, "current": true, "shown": true, "step": "done", "look": "distance", "ways": [{}], "within_mm": 0.3, "result": { "within_share": 0.9, "inside_mm": -0.987, "places": [{ "off_mm": -0.987, "at": [1, 2, 3], "facing": [0, 0, 1], "across_mm": 14.2, "area_mm2": 90 }], "places_count": 1 } })).comparing.unwrap();
        assert!(!done.points() && done.way().is_none() && done.found.is_some_and(|f| f.inside == -0.987 && f.within == 0.9 && f.count == 1 && f.places == [(-0.987, 14.2, [1.0, 2.0, 3.0], [0.0, 0.0, 1.0])]) && done.within == 0.3);
    }
}
