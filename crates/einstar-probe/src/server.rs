//! The web server behind the live view. It listens on 127.0.0.1 and refuses requests made
//! through other sites. Everything the page can do, a script can do as well.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::coach::Hint;
use crate::commands::{self, Env, Kind, Refusal};
use crate::export;
use crate::inspect::Kept;
use crate::live::{Shared, State, DEPTH, VIEWS};
use crate::make::Make;
use crate::parts::{Model, Part};
use crate::refine::between;
use crate::said::Said;

/// Longest text sent along with a request: an outline of `Cut::MOST_POINTS` points.
pub const LONGEST: usize = 64 * 1024;

/// The gaps, for the window. They were looked for in the scan, and count as well for the mesh made
/// of it, which lies in the same place: the window shows them on what it draws.
fn thin_json(j: &crate::live::Joining, thin: &crate::thin::Thin) -> Value {
    let mut out = thin.json();
    if let (Some(mesh), true) = (j.the_mesh(), j.model.as_ref().is_some_and(|m| m.version == thin.version)) {
        out["version"] = json!(mesh.version);
    }
    out
}

pub fn state_json(s: &State) -> Value {
    let j = &s.joining;
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "process": std::process::id(),
        "seq": s.seq,
        "scanner": s.scanner,
        "phase": s.phase,
        "workspace": s.workspace().name(),
        "color": s.color,
        // As the scanner confirmed it; null when that failed, and it may be on.
        "floodlight": s.floodlight,
        "message": s.message.as_ref().map(|m| &m.text),
        "message_mark": s.message.as_ref().map(|m| m.mark.name()),
        "ir_exposure_us": s.exposure,
        "brightness": s.brightness,
        "sounds": s.sounds,
        "tilt_deg": s.tilt_deg,
        "depth_on": s.engine,
        // Another number when there are other scans or projects, or they are called otherwise.
        "listed": s.listed,
        // What was seen long ago is not in view.
        "seen": s.seen.filter(|_| s.phase == "on" && s.views[DEPTH].fps() > 0.0).map(|n| json!({ "stickers": n.stickers, "tags": n.tags, "known": n.known })),
        "scan": {
            "unavailable": j.unavailable,
            "on": j.on,
            "frames": j.frames,
            "problem": j.problem,
            "resting": j.resting(),
            "object": j.object.zip(j.model.as_ref()).map(|((at, reach), m)| json!({ "at_mm": m.level.apply(at).map(round), "reach_mm": round(reach) })),
            "hint": j.hint.map(Hint::json),
            "checking": j.checking,
            "thin": j.thin.as_ref().filter(|_| j.checking).map(|t| thin_json(j, t)),
            "spacing_mm": j.spacing,
            "next_spacing_mm": j.next_spacing,
            "range_mm": j.range,
            "markers": j.markers.json(),
            // What new scans begin with.
            "usual": { "detail_mm": s.usual.spacing, "range_mm": s.usual.range, "points": s.usual.points, "markers": s.markers.json() },
            "result": if j.finish.points { "points" } else { "surface" },
            "table": j.table,
            "no_table": j.finish.no_table,
            "holes": j.finish.holes.name(),
            "cuts": j.finish.cuts.len(),
            // Whether and how a person has moved it, and what can be undone of that.
            "position": j.finish.placing.told(),
            // The kinds of files there can be now.
            "saves": j.model.as_ref().filter(|m| m.corners > 0).map_or(Vec::new(), |m| commands::KINDS.into_iter().filter(|k| m.triangles > 0 || j.mesh_current() || !matches!(*k, "stl" | "3mf")).collect()),
            // The project that is open, by its folder; null when the scan is on its own.
            "project": j.project,
            // The other scans of it that are shown, too.
            "others": s.others.json(),
            // Null when all of it is on the disk.
            "unwritten": j.unwritten,
            // The mesh is nowhere but here, as the disk did not take it.
            "mesh_unsaved": commands::only_here(j),
            "saved": j.saved.as_ref().map(|(name, bytes)| json!({ "name": name, "bytes": bytes })),
            "job": j.job.as_ref().or(j.baking.as_ref().map(|b| &b.1)).map(|job| json!({ "what": job.what, "share": round(job.share) })),
            "refined": j.report.map(|r| json!({
                "frames": r.frames, "found": r.found,
                "apart_before_mm": round(between(r.before)), "apart_mm": round(between(r.after)),
                "together_before": round(r.before.1), "together": round(r.after.1),
            })),
            // Null while no other scan is being added.
            "adding": j.adding.as_ref().map(|a| a.json()),
            // Null while nothing is compared.
            "compare": j.comparing.as_ref().map(|c| c.json(c.current(j))),
            // The small pieces that are marked; null while none are.
            "stray": j.stray.as_ref().filter(|_| j.stray_now()).map(|f| f.count()),
            // Null while nothing was measured on the scan.
            "inspect": Kept::json(&j.inspect, j),
            "start": j.start,
            "model": s.drawn().map(|m| json!({ "version": m.version, "corners": m.corners, "triangles": m.triangles })),
            "make": j.unavailable.is_none().then(|| j.made.as_ref().map_or_else(Make::default, |m| m.make.clone()).json()),
            "mesh": j.made.as_ref().map(|m| m.json(j.mesh_current(), j.show_mesh && j.mesh_current())),
            // Why the mesh that was edited, or its edits, could not be read. Making it anew loses them.
            "unread": j.editing.trouble,
            // How many edits the mesh there is has, also when it is out of date: making it anew loses them.
            "edits": j.editing.done(),
            "edit": j.made.as_ref().filter(|_| j.mesh_current()).map(|m| { let mut v = j.editing.json(); v["print"] = j.editing.print(Some(m)); v["processes"] = crate::dfm::processes(); v["walls"] = j.editing.walls(Some(m)).map_or(Value::Null, |w| w.1.clone()); v }),
        },
        "chat": s.chat,
        "view": s.view,
        // Whether something fixed to the scanner says where it is.
        "outside": s.outside.json(),
        "fps": s.views.each_ref().map(|v| (v.fps() * 10.0).round() / 10.0),
    })
}

/// An image as last taken.
pub struct Image {
    pub view: usize,
    pub frame: u32,
    pub width: usize,
    pub height: usize,
    pub data: Arc<Vec<u8>>,
    pub geometry: Value,
}

/// Waits for something newer than `after`, then gives the state and all newer images.
/// Without `watching`, being asked does not keep the lights on.
pub fn news(shared: &Shared, after: u64, watching: bool) -> (Value, Vec<Image>) {
    let deadline = Instant::now() + Duration::from_millis(500);
    let seen = |s: &mut State| {
        if watching {
            s.viewer_seen = Some(Instant::now());
        }
    };
    let mut state = shared.lock();
    seen(&mut state);
    while state.seq <= after {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        state = shared.wait(state, left);
    }
    seen(&mut state);
    let newer = state.views.iter().enumerate().filter(|(_, v)| v.seq > after && !v.data.is_empty());
    let images = newer.map(|(view, v)| Image { view, frame: v.frame, width: v.width, height: v.height, data: v.data.clone(), geometry: v.geometry.clone() });
    (state_json(&state), images.collect())
}

/// The same for the page: a 4-byte little-endian length, that many bytes of JSON, then the
/// image data.
fn next(shared: &Shared, after: u64) -> Vec<u8> {
    let (mut head, images) = news(shared, after, true);
    let described = images.iter().map(|i| {
        json!({ "name": VIEWS[i.view], "frame": i.frame, "width": i.width, "height": i.height, "bytes": i.data.len(), "geometry": i.geometry })
    });
    head["images"] = described.collect();
    let head = head.to_string();
    let mut body = (head.len() as u32).to_le_bytes().to_vec();
    body.extend(head.as_bytes());
    images.iter().for_each(|i| body.extend(i.data.iter()));
    body
}

/// Most corners and triangles, in bytes, that one answer about the parts holds, unless a
/// single part is bigger.
const HELPING: usize = 16 << 20;

/// The JSON, then data: a 4-byte little-endian length, that many bytes of JSON, padded so
/// that what follows lines up, then the data.
fn pack(head: &Value, room: usize, data: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut head = head.to_string();
    while head.len() % 4 != 0 {
        head.push(' ');
    }
    let mut body = Vec::with_capacity(4 + head.len() + room);
    body.extend((head.len() as u32).to_le_bytes());
    body.extend(head.as_bytes());
    data(&mut body);
    body
}

/// The whole model at once: corners, 16 bytes each, and triangles, 12 bytes each.
fn pack_model(m: &Model) -> Vec<u8> {
    let mesh = m.mesh();
    let head = json!({
        "version": m.version, "spacing": m.spacing, "level": m.level.columns(),
        "corners": mesh.corners.len(), "triangles": mesh.triangles.len(), "bounds": m.bounds,
    });
    pack(&head, 16 * mesh.corners.len() + 12 * mesh.triangles.len(), |body| {
        mesh.corners.iter().flatten().chain(mesh.triangles.iter().flatten()).for_each(|v| body.extend(v.to_le_bytes()));
    })
}

/// The parts that changed after `stamp`, oldest first and only so many at once: `more` tells
/// whether to ask again. All of them when the asker has parts of another `epoch`. After the
/// JSON, for each part in `parts`, come its corners, 16 bytes each, and its triangles, 6
/// bytes each, padded to 4: first all of them, then a coarser and an even coarser choice.
/// A part without corners is gone.
fn pack_parts(m: &Model, epoch: u64, stamp: u64) -> Vec<u8> {
    let new = m.since(if epoch == m.epoch { stamp } else { 0 });
    let all = |p: &Part| p.triangles.len() + p.coarser[0].len() + p.coarser[1].len();
    let size = |p: &Part| 16 * p.corners.len() + (6 * all(p)).next_multiple_of(4);
    let (mut room, mut n) = (0, 0);
    while n < new.len() && (n == 0 || room + size(&new[n]) <= HELPING) {
        room += size(&new[n]);
        n += 1;
    }
    let now = &new[..n];
    let head = json!({
        "version": m.version, "epoch": m.epoch, "spacing": m.spacing, "level": m.level.columns(), "bounds": m.bounds,
        "corners": m.corners, "triangles": m.triangles,
        "stamp": now.last().or(m.parts.last()).map_or(0, |p| p.stamp), "more": n < new.len(),
        "parts": now.iter().map(|p| json!({ "key": p.key, "stamp": p.stamp, "corners": p.corners.len(), "triangles": p.triangles.len(), "coarser": p.coarser.each_ref().map(Vec::len), "fewer": p.fewer, "span": p.span })).collect::<Vec<_>>(),
    });
    pack(&head, room, |body| {
        for p in now {
            p.corners.iter().flatten().for_each(|v| body.extend(v.to_le_bytes()));
            p.triangles.iter().chain(p.coarser.iter().flatten()).flatten().for_each(|v| body.extend(v.to_le_bytes()));
            body.resize(body.len().next_multiple_of(4), 0);
        }
    })
}

pub struct Request {
    method: String,
    pub path: String,
    host: String,
    pub origin: Option<String>,
    /// What the assistant's tools show to be let in.
    pub key: Option<String>,
    /// The browser says that another site is behind this.
    foreign: bool,
    pub body: Vec<u8>,
}

impl Request {
    pub fn method(&self) -> &str {
        &self.method
    }

    /// Asked for by a page served from this port of this computer, or by a program on it.
    pub fn from_own_page(&self, port: u16) -> bool {
        allowed(self, port)
    }
}

pub fn read_request(input: &mut impl BufRead) -> Option<Request> {
    // The head is a few hundred bytes; anything longer is not from our page.
    let mut head = input.by_ref().take(16 * 1024);
    let mut line = String::new();
    head.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
    let mut request = Request { method, path, host: String::new(), origin: None, key: None, foreign: false, body: Vec::new() };
    let mut length = 0;
    loop {
        let mut line = String::new();
        if head.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else { continue };
        match name.to_ascii_lowercase().as_str() {
            "host" => request.host = value.trim().to_string(),
            "origin" => request.origin = Some(value.trim().to_string()),
            "x-einstar-key" => request.key = Some(value.trim().to_string()),
            "sec-fetch-site" => request.foreign = !matches!(value.trim(), "same-origin" | "none"),
            "content-length" => length = value.trim().parse().ok().filter(|&n| n <= LONGEST)?,
            // Not something our page sends; the next request could not be told from this one.
            "transfer-encoding" => return None,
            _ => {}
        }
    }
    request.body = vec![0; length];
    input.read_exact(&mut request.body).ok()?;
    Some(request)
}

/// Only pages served from here may see the images or switch the lights on.
fn allowed(r: &Request, port: u16) -> bool {
    let ours = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    // A link to the page itself may be anywhere.
    let foreign = r.foreign && !(r.method == "GET" && r.path == "/");
    !foreign && ours.contains(&r.host) && r.origin.as_ref().is_none_or(|o| *o == format!("http://{}", r.host))
}

/// Undoes the %20 kind of writing.
fn decoded(text: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        rest = after;
        if *first == b'%' {
            out.push(u8::from_str_radix(std::str::from_utf8(rest.get(..2)?).ok()?, 16).ok()?);
            rest = &rest[2..];
        } else {
            out.push(*first);
        }
    }
    String::from_utf8(out).ok()
}

struct Answer {
    status: &'static str,
    kind: &'static str,
    /// Name to save it under.
    file: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    fn ok(kind: &'static str, body: Vec<u8>) -> Self {
        Answer { status: "200 OK", kind, file: None, body }
    }

    fn done() -> Self {
        Answer { status: "204 No Content", ..Self::ok("text/plain", Vec::new()) }
    }

    fn no(status: &'static str, why: &str) -> Self {
        Answer { status, ..Self::ok("text/plain; charset=utf-8", why.into()) }
    }

    /// What was asked for, or why not.
    fn result(self) -> Result<Vec<u8>, String> {
        if self.status.starts_with('2') { Ok(self.body) } else { Err(String::from_utf8_lossy(&self.body).into_owned()) }
    }

    fn send(&self, out: &mut TcpStream) -> std::io::Result<()> {
        let file = self.file.as_ref().map(|f| format!("Content-Disposition: attachment; filename=\"{f}\"\r\n")).unwrap_or_default();
        let head = format!(
            "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: SAMEORIGIN\r\n{file}\r\n",
            self.status,
            self.kind,
            self.body.len()
        );
        out.write_all(head.as_bytes())?;
        out.write_all(&self.body)
    }
}

/// What is chosen on the mesh, for the parts of the model where that changed after a stamp. After
/// the JSON, for each of them, come its triangles, 6 bytes each, padded to 4: numbers of the
/// corners of that part.
fn chosen(shared: &Shared, query: &str) -> Answer {
    let asked = |name: &str| query.split('&').find_map(|q| q.strip_prefix(name)?.strip_prefix('=')?.parse::<u64>().ok()).unwrap_or(0);
    let all = shared.lock().joining.editing.chosen.clone().unwrap_or_default();
    let after = if asked("epoch") == all.epoch { asked("after") } else { 0 };
    let new = &all.patches[all.patches.partition_point(|p| p.stamp <= after)..];
    let parts: Vec<_> = new.iter().map(|p| json!({ "key": p.key, "of": p.of, "stamp": p.stamp, "triangles": p.triangles.len() })).collect();
    let head = json!({ "version": all.version, "epoch": all.epoch, "parts": parts });
    Answer::ok("application/octet-stream", pack(&head, 0, |body| {
        for p in new {
            p.triangles.iter().flatten().for_each(|i| body.extend(i.to_le_bytes()));
            // What comes before the data is a multiple of 4 as well.
            body.resize(body.len().next_multiple_of(4), 0);
        }
    }))
}

/// The model as a file, or for the page.
fn model(shared: &Shared, scans: &Path, path: &str, query: &str) -> Answer {
    // Files get everything; the page takes what there is.
    let model = match path.split_once('.') {
        // The points, though there is a mesh.
        Some((_, "ply")) if query == "points" => shared.model(),
        Some((_, kind)) => shared.filed(kind),
        None => shared.lock().drawn().cloned(),
    };
    let name = shared.lock().joining.saved.as_ref().map_or("scan".to_string(), |s| s.0.replace('/', " - "));
    let Some(m) = model else { return Answer::no("404 Not Found", "no model yet") };
    let body = match path {
        "/model/parts" => {
            let asked = |name: &str| query.split('&').find_map(|q| q.strip_prefix(name)?.strip_prefix('=')?.parse().ok()).unwrap_or(0);
            return Answer::ok("application/octet-stream", pack_parts(&m, asked("epoch"), asked("after")));
        }
        "/model" => return Answer::ok("application/octet-stream", pack_model(&m)),
        "/model.stl" if m.triangles == 0 => return Answer::no("409 Conflict", "points alone have no triangles for STL: make a mesh first, or use /model.ply"),
        "/model.stl" => m.mesh().stl(m.spacing, &m.level),
        "/model.3mf" if m.triangles == 0 => return Answer::no("409 Conflict", "a point cloud has no triangles for 3MF; use /model.ply"),
        "/model.glb" | "/model.3mf" => match export::filed(shared, scans, &m, &path["/model.".len()..], None, &name, &commands::never) {
            Ok((mut files, told)) => {
                if let Some(why) = told["without_photos"].as_str() {
                    shared.update(|s| s.message = Some(Said::look(format!("The file has no photos in it. {why}"))));
                }
                files.remove(0).1
            }
            Err(e) => return Answer::no("409 Conflict", &e),
        },
        "/model.obj" => m.mesh().obj(m.spacing, &m.level),
        "/model.asc" => m.mesh().asc(m.spacing, &m.level),
        // Without faces, as programs take it for a surface otherwise.
        _ if query == "points" && m.triangles > 0 => crate::mesh::Mesh { corners: m.mesh().corners.clone(), triangles: Vec::new() }.ply(m.spacing, &m.level),
        _ => m.mesh().ply(m.spacing, &m.level),
    };
    Answer { file: Some(format!("{name}{}", &path["/model".len()..])), ..Answer::ok("application/octet-stream", body) }
}

/// The model as a file of one kind, one of `commands::KINDS`. A GLB has the photos of the scan
/// on it if there are any, which takes some seconds. "points" is a PLY of the scanned points,
/// whatever is shown.
pub fn file(shared: &Shared, scans: &Path, kind: &str) -> Result<Vec<u8>, String> {
    let (kind, query) = if kind == "points" { ("ply", "points") } else { (kind, "") };
    // The mesh may be out of date since the window asked where to.
    if matches!(kind, "ply" | "obj" | "glb") && query.is_empty() && shared.filed(kind).is_some_and(|m| m.triangles == 0) {
        return Err("There is no surface of the scan as it is now. Make the mesh first".into());
    }
    model(shared, scans, &format!("/model.{kind}"), query).result()
}

/// Does what the page asks for with the same words.
pub fn page(shared: &Shared, scans: &Path, path: &str, query: &str, body: &[u8]) -> Result<(), String> {
    change(shared, scans, path, query, body).ok_or("not found")?.result().map(|_| ())
}

fn refused(e: &Refusal) -> Answer {
    let status = match e.kind {
        Kind::Missing => "404 Not Found",
        Kind::Bad => "400 Bad Request",
        Kind::Conflict => "409 Conflict",
        Kind::Unsure => "428 Precondition Required",
    };
    Answer::no(status, &e.why)
}

/// The page's own short ways to call commands. None for unknown paths. Whoever presses a
/// button there is sure about it.
fn change(shared: &Shared, scans: &Path, path: &str, query: &str, body: &[u8]) -> Option<Answer> {
    let number = |text: &str| json!(text.parse::<f64>().ok());
    // Windows copies paths with quotes around them.
    let given = |query: &str| decoded(query).unwrap_or_default().trim().trim_matches('"').to_string();
    // A page that is just being opened has not asked for images yet.
    let watched = || shared.update(|s| s.viewer_seen = Some(Instant::now()));
    if path == "/add" || path.starts_with("/add/") {
        let env = Env { shared, scans, off: &commands::never };
        return Some(commands::add(&env, path, &decoded(query).unwrap_or_default(), body).map_or_else(|e| refused(&e), |()| Answer::done()));
    }
    // From a second start of the program, which a double click on a project file is.
    if path == "/given" {
        return Some(crate::app::give(shared, given(query).into()).map_or_else(|why| Answer::no("400 Bad Request", why), |()| Answer::done()));
    }
    // The page asked already about a scan that was never saved. What is only waiting for the disk is not
    // given up with one press.
    let waits = { let s = shared.lock(); s.joining.unwritten.is_some() || commands::only_here(&s.joining) };
    let leaves = if !waits { json!({ "discard_unsaved": true }) } else { json!({}) };
    let also = |mut params: Value| {
        params.as_object_mut().zip(leaves.as_object().cloned()).into_iter().for_each(|(p, more)| p.extend(more));
        params
    };
    let (id, params) = match path {
        "/scan" => match query {
            "on" => {
                watched();
                ("scan.start", json!({}))
            }
            "off" => ("scan.pause", json!({})),
            "new" => ("scan.new", leaves),
            // Somebody was asked about that, too.
            "leave" => ("scan.new", json!({ "discard_unsaved": true })),
            _ => return Some(Answer::done()),
        },
        "/workspace" => ("window.workspace", json!({ "show": query })),
        "/result" => ("model.result", json!({ "as": query })),
        // With the settings as JSON; those left out are as usual.
        "/mesh" => match serde_json::from_slice(if body.is_empty() { b"{}" } else { body }) {
            Ok(Value::Object(settings)) => ("model.mesh", settings.into()),
            _ => return Some(Answer::no("400 Bad Request", "the settings of a mesh are a JSON object")),
        },
        // With what the command takes as JSON.
        _ if path.starts_with("/edit/") => {
            let id = match &path["/edit/".len()..] {
                "select" => "mesh.select",
                "change" => "mesh.change_selection",
                "delete" => "mesh.delete",
                "undo" => "mesh.undo",
                "redo" => "mesh.redo",
                "problems" => "mesh.problems",
                "repair" => "mesh.repair",
                "stray" => "mesh.stray",
                "erase" => "mesh.erase",
                "fill" => "mesh.fill",
                "bridge" => "mesh.bridge",
                "cut" => "mesh.cut_flat",
                "mirror" => "mesh.mirror",
                "printable" => "mesh.make_printable",
                "check" => "mesh.check_print",
                "walls" => "mesh.show_walls",
                other => commands::reworked(other)?,
            };
            (id, if body.is_empty() { json!({}) } else { serde_json::from_slice(body).unwrap_or_default() })
        }
        // With the same parameters as the commands.
        "/compare/open" | "/compare/place" | "/compare/datums" | "/compare/look" | "/compare/result" | "/compare/report" | "/compare/close" => {
            let Ok(sent @ Value::Object(_)) = serde_json::from_slice(if body.is_empty() { b"{}" } else { body }) else { return Some(Answer::no("400 Bad Request", "this takes a JSON object")) };
            let id = commands::COMMANDS.iter().map(|c| c.id).find(|id| id.strip_prefix("compare.") == path.strip_prefix("/compare/"))?;
            (id, sent)
        }
        "/shape/fit" | "/shape/list" | "/shape/find" | "/shape/to_design" | "/shape/rename" | "/shape/delete" | "/shape/datums" | "/scan/align" | "/scan/position_undo" | "/dimension/add" | "/dimension/change" | "/dimension/delete" => {
            let Ok(sent @ Value::Object(_)) = serde_json::from_slice(if body.is_empty() { b"{}" } else { body }) else { return Some(Answer::no("400 Bad Request", "this takes a JSON object")) };
            let id = commands::COMMANDS.iter().map(|c| c.id).find(|id| path.strip_prefix('/').is_some_and(|p| p.replace('/', ".") == *id))?;
            (id, sent)
        }
        "/detail" => ("scan.detail", json!({ "mm": number(query) })),
        "/range" => {
            let (near, far) = query.split_once('-').unwrap_or_default();
            ("scan.range", json!({ "near_mm": number(near), "far_mm": number(far) }))
        }
        "/marker" => {
            let (kind, on) = query.split_once('=').unwrap_or((query, ""));
            ("markers.tick", json!({ "kind": kind, "on": on == "on" }))
        }
        "/table" => match query {
            "keep" | "remove" => ("model.table", json!({ "hide": query == "remove" })),
            _ => return Some(Answer::no("400 Bad Request", "keep or remove")),
        },
        "/holes" => ("model.holes", json!({ "fill": query })),
        "/cut" => {
            let sent: Value = serde_json::from_slice(body).unwrap_or_default();
            let pairs: Vec<_> = sent["outline"].as_array().map(|a| a.chunks(2).map(|p| json!(p)).collect()).unwrap_or_default();
            // A box has sides, and a brush has strokes, and no outline.
            let mut params = if !sent["box"].is_null() { json!({ "box": sent["box"] }) } else if sent["strokes"].is_null() { json!({ "view": sent["view"], "outline": pairs }) } else { json!({ "strokes": sent["strokes"] }) };
            if sent["version"].is_u64() {
                params["version"] = sent["version"].clone();
            }
            for key in ["keep", "only_seen", "open"] {
                if !sent[key].is_null() {
                    params[key] = sent[key].clone();
                }
            }
            ("model.cut", params)
        }
        // With what the command takes as JSON.
        "/stray" => ("model.stray", if body.is_empty() { json!({}) } else { serde_json::from_slice(body).unwrap_or_default() }),
        "/stray/delete" => ("model.delete_stray", json!({})),
        "/uncut" => ("model.uncut", json!({ "all": query == "all" })),
        "/open" => ("scan.open", also(json!({ "name": decoded(query).unwrap_or_default() }))),
        // The path of a project of EXStar: its frames as a new scan, or the model made there.
        "/exstar/open" => ("exstar.open", also(json!({ "path": given(query) }))),
        "/exstar/show" => ("exstar.show", also(json!({ "path": given(query) }))),
        "/exstar/save" => ("exstar.save", json!({ "path": given(query) })),
        // What to save and where, as for the command.
        "/export" => ("model.export", serde_json::from_slice(body).unwrap_or_default()),
        "/refine" => ("scan.refine", json!({})),
        "/back" => ("scan.back", json!({ "frames": query.parse::<u64>().ok() })),
        "/cancel" => ("scan.cancel", json!({})),
        "/start" => {
            watched();
            ("scanner.start", json!({}))
        }
        "/brightness" => ("scanner.brightness", json!({ "steps": query.parse::<i64>().ok() })),
        "/color" => ("scanner.color_light", json!({ "on": query == "on" })),
        "/check" => ("scan.check", json!({ "on": query == "on" })),
        "/sounds" => ("scan.sounds", json!({ "on": query == "on" })),
        "/stop" => ("scanner.stop", json!({})),
        "/calibrate/check" => {
            watched();
            ("calibration.check", json!({}))
        }
        "/calibrate/board" => {
            watched();
            ("calibration.guide", json!({ "with": if query == "printed" { "sheet" } else { "board" } }))
        }
        "/calibrate/finish" => ("calibration.finish", json!({})),
        "/calibrate/stop" => ("calibration.stop", json!({})),
        "/calibrate/use" => ("calibration.use", match query.parse::<u64>() {
            Ok(n) => json!({ "which": "made", "number": n }),
            Err(_) => json!({ "which": query }),
        }),
        // An agent program does this for as long as its agent is at work.
        "/watch" => {
            watched();
            return Some(Answer::ok("application/json", json!({ "wanted": shared.lock().wanted }).to_string().into()));
        }
        _ => return None,
    };
    Some(commands::run(&Env { shared, scans, off: &commands::never }, id, &params, true).map_or_else(|e| refused(&e), |v| {
        // Otherwise a press would seem to do nothing.
        if v["spikes"] == 0 { Answer::no("409 Conflict", "Nothing there sticks out like a needle") } else { Answer::done() }
    }))
}

impl crate::client::Viewer for Env<'_> {
    fn ask(&self, path: &str, body: &Value) -> Result<Value, Value> {
        let answer = commands::ask(self, path, body).unwrap_or(Ok(Value::Null));
        answer.map_err(|e| e.json())
    }
}

/// Any command by its name, with JSON both ways. None for unknown paths.
fn command(shared: &Shared, scans: &Path, path: &str, body: &[u8]) -> Option<Answer> {
    let sent: Value = if body.is_empty() { json!({}) } else { serde_json::from_slice(body).unwrap_or_default() };
    let answer = commands::ask(&Env { shared, scans, off: &commands::never }, path, &sent)?;
    let (status, body) = match answer {
        Ok(v) => ("200 OK", v),
        Err(e) => (refused(&e).status, e.json()),
    };
    Some(Answer { status, ..Answer::ok("application/json", body.to_string().into()) })
}

fn answer(shared: &Shared, scans: &Path, port: u16, request: &Request) -> Answer {
    if !allowed(request, port) {
        return Answer::no("403 Forbidden", "not allowed from here");
    }
    let (path, query) = request.path.split_once('?').unwrap_or((&request.path, ""));
    let known = match (request.method.as_str(), path) {
        ("GET", "/") => Some(Answer::ok("text/html; charset=utf-8", include_bytes!("live.html").to_vec())),
        ("GET", "/next") => {
            let after = query.strip_prefix("after=").and_then(|n| n.parse().ok()).unwrap_or(0);
            Some(Answer::ok("application/octet-stream", next(shared, after)))
        }
        ("GET", "/state") => Some(Answer::ok("application/json", state_json(&shared.lock()).to_string().into())),
        ("GET", "/scans") => commands::run(&Env { shared, scans, off: &commands::never }, "scan.list", &json!({}), true).ok().map(|v| Answer::ok("application/json", v.to_string().into())),
        ("GET", "/markers") => commands::run(&Env { shared, scans, off: &commands::never }, "markers.list", &json!({}), true).ok().map(|v| Answer::ok("application/json", v.to_string().into())),
        ("GET", "/model" | "/model/parts" | "/model.ply" | "/model.stl" | "/model.obj" | "/model.asc" | "/model.glb" | "/model.3mf") => Some(model(shared, scans, path, query)),
        ("GET", "/edit/chosen") => Some(chosen(shared, query)),
        ("GET", "/edit/problems") => {
            let editing = shared.lock().joining.editing.clone();
            Some(Answer::ok("application/json", editing.problems().to_string().into()))
        }
        ("GET", "/commands") => command(shared, scans, path, &[]),
        ("POST", "/mcp") => {
            let sent: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            // Without an answer there was nothing to answer.
            Some(crate::mcp::handle(&Env { shared, scans, off: &commands::never }, &sent).map_or(Answer { status: "202 Accepted", ..Answer::done() }, |v| Answer::ok("application/json", v.to_string().into())))
        }
        (_, "/mcp") => Some(Answer::no("405 Method Not Allowed", "send messages with POST")),
        ("POST", _) => command(shared, scans, path, &request.body).or_else(|| change(shared, scans, path, query, &request.body)),
        ("GET", "/calibrate") => Some(Answer::ok("text/html; charset=utf-8", include_bytes!("calibrate.html").to_vec())),
        ("GET", "/calibrate/board.svg") => Some(Answer::ok("image/svg+xml", crate::guide::sheet().into())),
        ("GET", "/calibrate/state") => Some(Answer::ok("application/json", shared.lock().desk.json().to_string().into())),
        _ => None,
    };
    known.unwrap_or_else(|| Answer::no("404 Not Found", "not found"))
}

/// When a page or an agent last asked for something. Not for the state alone: scripts only
/// look at it to see whether the scanner is free.
static USED: Mutex<Option<Instant>> = Mutex::new(None);

pub fn used(within: Duration) -> bool {
    USED.lock().unwrap().is_some_and(|t| t.elapsed() < within)
}

fn serve(shared: &Shared, scans: &Path, port: u16, mut out: TcpStream) -> std::io::Result<()> {
    out.set_nodelay(true)?;
    out.set_read_timeout(Some(Duration::from_secs(30)))?;
    out.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut input = BufReader::new(out.try_clone()?);
    while let Some(request) = read_request(&mut input) {
        let answer = answer(shared, scans, port, &request);
        if answer.status.starts_with("20") && request.path != "/state" {
            *USED.lock().unwrap() = Some(Instant::now());
        }
        answer.send(&mut out)?;
        // After a refusal the rest of what was sent cannot be trusted either.
        if answer.status.starts_with("403") {
            break;
        }
    }
    Ok(())
}

/// Answers requests for as long as the program runs.
pub fn run(shared: &Arc<Shared>, scans: &Path, listener: &TcpListener) {
    let Ok(port) = listener.local_addr().map(|a| a.port()) else { return };
    for connection in listener.incoming().flatten() {
        let (shared, scans) = (shared.clone(), scans.to_path_buf());
        // A page that goes away mid-answer is not an error.
        std::thread::spawn(move || serve(&shared, &scans, port, connection).ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(text: &str) -> Request {
        read_request(&mut text.as_bytes()).unwrap()
    }

    #[test]
    fn refuses_other_sites() {
        let allowed = |text| super::allowed(&request(text), 8317);
        assert!(allowed("POST /start HTTP/1.1\r\nHost: 127.0.0.1:8317\r\nOrigin: http://127.0.0.1:8317\r\n\r\n"));
        assert!(allowed("GET / HTTP/1.1\r\nhost: localhost:8317\r\n\r\n"));
        assert!(!allowed("POST /start HTTP/1.1\r\nHost: 127.0.0.1:8317\r\nOrigin: https://example.com\r\n\r\n"));
        assert!(!allowed("GET /next HTTP/1.1\r\nHost: example.com:8317\r\n\r\n"));
        assert!(!allowed("GET /next HTTP/1.1\r\nHost: 127.0.0.1:8317\r\nSec-Fetch-Site: cross-site\r\n\r\n"));
        assert!(allowed("GET / HTTP/1.1\r\nHost: 127.0.0.1:8317\r\nSec-Fetch-Site: cross-site\r\n\r\n"));
        assert!(allowed("GET /next HTTP/1.1\r\nHost: 127.0.0.1:8317\r\nSec-Fetch-Site: same-origin\r\n\r\n"));
        assert!(!allowed("GET / HTTP/1.1\r\nHost: 127.0.0.1:8318\r\n\r\n"));
        assert!(read_request(&mut "GET / HTTP/1.1\r\nHost: x".as_bytes()).is_none());
    }

    #[test]
    fn reads_what_is_sent_along() {
        let text = "POST /cut HTTP/1.1\r\nHost: x\r\nContent-Length: 3\r\n\r\nabcGET / HTTP/1.1\r\nHost: y\r\n\r\n";
        let mut input = text.as_bytes();
        let (first, second) = (read_request(&mut input).unwrap(), read_request(&mut input).unwrap());
        assert_eq!((&first.body[..], second.path.as_str(), second.host.as_str()), (&b"abc"[..], "/", "y"));
        assert!(read_request(&mut "POST /cut HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n".as_bytes()).is_none());
        assert!(read_request(&mut "POST /cut HTTP/1.1\r\nContent-Length: 5\r\n\r\nabc".as_bytes()).is_none());
    }

    #[test]
    fn decodes_names() {
        assert_eq!(decoded("2026-01-02%2003-04-05%20(2)").as_deref(), Some("2026-01-02 03-04-05 (2)"));
        assert!(decoded("a%2").is_none() && decoded("%zz").is_none() && decoded("%ff").is_none());
    }

    #[test]
    fn sends_only_newer_images() {
        let shared = Shared::new();
        shared.show(1, 7, (2, 1), vec![5, 6], Value::Null);
        let split = |body: Vec<u8>| {
            let n = u32::from_le_bytes(body[..4].try_into().unwrap()) as usize;
            (serde_json::from_slice::<Value>(&body[4..4 + n]).unwrap(), body[4 + n..].to_vec())
        };
        let (head, data) = split(next(&shared, 0));
        assert_eq!((head["images"][0]["name"].as_str(), data), (Some("left"), vec![5, 6]));
        let (head, data) = split(next(&shared, head["seq"].as_u64().unwrap()));
        assert_eq!((head["images"].as_array().unwrap().len(), data.len()), (0, 0));
    }

    #[test]
    fn refuses_nonsense() {
        let shared = Shared::new();
        let nowhere = Path::new("no such folder");
        let post = |path: &str, query: &str, body: &str| change(&shared, nowhere, path, query, body.as_bytes()).map(|a| a.status[..3].to_string());
        let view = vec!["1"; 16].join(",");
        shared.lock().joining.turned = 5;
        for (path, query, body, status) in [
            ("/range", "200-600", "", "204"),
            ("/range", "600-200", "", "400"),
            ("/range", "NaN-600", "", "400"),
            ("/marker", "dots-99=on", "", "400"),
            ("/marker", "dots-3=on", "", "204"),
            ("/detail", "9", "", "400"),
            ("/detail", "0.5", "", "204"),
            ("/brightness", "4", "", "400"),
            ("/brightness", "-2", "", "204"),
            ("/holes", "some", "", "400"),
            ("/holes", "small", "", "204"),
            ("/cut", "", "{}", "400"),
            ("/cut", "", &format!("{{\"view\":[{view}],\"outline\":[0,0,1,0,\"x\",1]}}"), "400"),
            ("/cut", "", &format!("{{\"view\":[{view}],\"outline\":[0,0,1,0,1,1],\"keep\":1}}"), "400"),
            ("/cut", "", &format!("{{\"view\":[{view}],\"outline\":[0,0,1,0,1,1],\"keep\":false}}"), "204"),
            ("/cut", "", "{\"strokes\":[{\"radius_mm\":2,\"line\":[[0,0]]}]}", "400"),
            ("/cut", "", "{\"strokes\":[{\"radius_mm\":2,\"line\":[[0,0,0],[5,0,0]]}],\"version\":null}", "204"),
            // Drawn on a model that has been turned since.
            ("/cut", "", &format!("{{\"view\":[{view}],\"outline\":[0,0,1,0,1,1],\"version\":4}}"), "409"),
            ("/open", "..%2Fsecret", "", "404"),
            ("/refine", "", "", "409"),
            ("/back", "0", "", "400"),
        ] {
            assert_eq!(post(path, query, body).as_deref(), Some(status), "{path}?{query} {body}");
        }
        assert!(post("/reboot", "", "").is_none());
        let s = shared.lock();
        assert_eq!((s.joining.range, s.joining.finish.cuts.len(), s.joining.next_spacing), ([200.0, 600.0], 2, 0.5));
    }
}
