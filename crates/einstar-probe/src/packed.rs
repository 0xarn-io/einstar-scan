//! One file that holds a whole project, or a scan that is in none: to keep, to pass on, and to
//! open on another computer. It is an ordinary ZIP with an ending of its own.
//!
//! Work goes on in the folder in `scans`, as frames are added there while scanning. Saving packs
//! that folder, opening unpacks the file into a new one. Files come from anyone: their names are
//! never used as paths, only the parts this program knows are taken, and what they say about
//! themselves is not believed without looking.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io::{BufReader, BufWriter, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::{app, frames, history, inspect, make, project};

/// What the files end in. Said in one place only, which the window needs, too.
pub use einstar_app::ENDING;
/// The first entry is called so and holds `KIND`, not compressed: then the file can be told by
/// its first bytes, as EPUB and OpenDocument do it.
const FIRST: &str = "mimetype";
const KIND: &str = "application/x-escan-project";
const MANIFEST: &str = "manifest.json";
const FORMAT: &str = "escan-project";
/// As versions 0.6.7 and 0.6.8 wrote it. Read for good.
const FORMAT_BEFORE: &str = "einstar-scan-project";
/// Of the layout written here, and the oldest program version of it that can read that.
const VERSION: u64 = 1;
const NEEDS: u64 = 1;
/// The parts of a scan in the file, with how hard they are compressed. Frames and pictures are
/// compressed in themselves already and would only take longer.
const PARTS: [(&str, Option<i64>); 7] =
    [(project::TITLE, Some(6)), (frames::NOTES, Some(6)), (inspect::FILE, Some(6)), (make::FILE, Some(1)), (history::FILE, Some(1)), (app::PICTURE, None), (frames::FRAMES, None)];
/// Texts are read as a whole, which takes many times their size; a larger one is not ours.
const TEXT: u64 = 4 << 20;
/// Of the notes of a scan, which are read when it is opened.
const LONGEST_NOTES: u64 = 32 << 20;
/// Meshes are read as a whole, too. Up to this size anything goes; above, nothing real gets
/// smaller than a hundredth, but a small file made to fill the memory does.
const LARGE: u64 = 64 << 20;
const DAMAGED: &str = "The project was not saved, as the file could not be opened again. A mesh or another part of a scan is damaged; make its mesh again";
/// Read and written at once.
const SOME: usize = 8 << 20;

pub const TAKEN: &str = "There is a file with this name already";
const CHANGED: &str = "The scan was changed while it was being saved. Save it once more";
const STOPPED: &str = "This was stopped, and nothing of it was kept";
const BROKEN: &str = "This file is damaged or was cut off. Nothing of it was opened";
const NOT_OURS: &str = "This is not a project saved by Einstar Scan";

/// How large a part of a scan may be.
fn most(part: &str) -> u64 {
    match part {
        frames::NOTES => LONGEST_NOTES,
        project::TITLE | inspect::FILE => TEXT,
        _ => u64::MAX,
    }
}

/// What is packed: something small as it is now, or a file that is read while packing.
enum Part {
    Ready(Vec<u8>),
    File(PathBuf, u64),
}

impl Part {
    fn text(v: &Value) -> Self {
        Part::Ready(format!("{v:#}\n").into_bytes())
    }
}

/// Knows afterwards whether reading went wrong, and not writing.
struct Heard<R>(R, bool);

impl<R: Read> Read for Heard<R> {
    fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
        let read = self.0.read(to);
        self.1 |= read.is_err();
        read
    }
}

/// Tells how far it is, and whether to go on.
struct Work<'a> {
    done: u64,
    all: u64,
    go: &'a mut dyn FnMut(f64) -> bool,
}

impl Work<'_> {
    /// Passes on exactly `bytes`; None when it was stopped.
    fn pass(&mut self, from: &mut dyn Read, to: &mut dyn Write, bytes: u64) -> std::io::Result<Option<()>> {
        let mut some = vec![0; SOME.min(bytes as usize + 1)];
        let mut left = bytes;
        loop {
            if !(self.go)((self.done as f64 / self.all.max(1) as f64).min(1.0)) {
                return Ok(None);
            }
            // At the end once more, which has the check sum looked at.
            let want = some.len().min(left.max(1) as usize);
            let n = from.read(&mut some[..want])?;
            if n as u64 > left {
                return Err(std::io::Error::new(ErrorKind::InvalidData, "more than it says"));
            }
            if n == 0 {
                return if left == 0 { Ok(Some(())) } else { Err(ErrorKind::UnexpectedEof.into()) };
            }
            to.write_all(&some[..n])?;
            left -= n as u64;
            self.done += n as u64;
        }
    }
}

fn is_scan(dir: &Path) -> bool {
    dir.join(frames::FRAMES).is_file()
}

fn last(dir: &Path) -> String {
    dir.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// What a person calls the project or scan in this folder.
pub fn called(dir: &Path) -> String {
    if is_scan(dir) { project::title(dir).unwrap_or_else(|| last(dir)) } else { project::called(dir) }
}

/// A name no other file has.
fn new_id() -> String {
    // Each is seeded by the system anew. Nothing secret hangs on it.
    (0..2).map(|k| format!("{:016x}", RandomState::new().hash_one((k, SystemTime::now(), std::process::id())))).collect()
}

/// The time in UTC, as in 2027-01-02T03:04:05Z.
fn stamp(seconds: u64) -> String {
    let (days, s) = ((seconds / 86_400) as i64, seconds % 86_400);
    // Days since 1 March of the year 0, so that a leap day is the last of its year.
    let z = days + 719_468;
    let (era, of_era) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let day = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let (d, m) = (day - (153 * month + 2) / 5 + 1, if month < 10 { month + 3 } else { month - 9 });
    format!("{:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", year + era * 400 + i64::from(m < 3), s / 3600, s / 60 % 60, s % 60)
}

/// Notes in the folder that it is in the file with this id.
fn remember(dir: &Path, id: &str) -> Result<(), String> {
    let add = |v: &mut Value| {
        let mut all = v["saves"].as_array().cloned().unwrap_or_default();
        all.push(id.into());
        // One saved over and over does not need them all.
        v["saves"] = all.split_off(all.len().saturating_sub(100)).into();
    };
    if is_scan(dir) {
        let mut v = project::about(dir).unwrap_or_else(|| json!({}));
        add(&mut v);
        project::put(&dir.join(project::TITLE), &v)
    } else {
        project::change(dir, add)
    }
}

/// The project or scan here that was saved to the file with this id, or came out of it.
pub fn known(scans: &Path, id: &str) -> Option<PathBuf> {
    if id.is_empty() {
        return None;
    }
    let has = |v: Option<Value>| v.is_some_and(|v| v["saves"].as_array().is_some_and(|all| all.iter().any(|s| s == id)));
    let projects: Vec<PathBuf> = project::list(scans).into_iter().map(|p| scans.join(p)).collect();
    if let Some(dir) = projects.iter().find(|dir| has(project::read(dir).ok())) {
        return Some(dir.clone());
    }
    std::iter::once(scans.to_path_buf()).chain(projects).flat_map(|dir| frames::list(&dir).into_iter().map(move |s| dir.join(s.0))).find(|scan| has(project::about(scan)))
}

/// What a file says, without what is only true on this computer.
fn without(mut v: Value, keys: &[&str]) -> Value {
    if let Some(v) = v.as_object_mut() {
        keys.iter().for_each(|k| _ = v.remove(*k));
    }
    v
}

fn failed(what: &str, e: &std::io::Error) -> String {
    match e.kind() {
        // Sticks are often made so that no file can be larger.
        ErrorKind::FileTooLarge => format!("{what}: this disk takes no files of this size. One with FAT32 ends at 4 GB"),
        _ => format!("{what}: {}", frames::reason(e)),
    }
}

const NOT_SAVED: &str = "The project could not be saved";
const NOT_OPENED: &str = "The project could not be opened";

/// What was packed.
#[derive(Debug)]
pub struct Saved {
    pub scans: usize,
    pub bytes: u64,
}

/// Why something cannot be read: what the disk said, or words for it.
trait Why {
    fn why(self) -> String;
}

impl Why for std::io::Error {
    fn why(self) -> String {
        frames::reason(&self)
    }
}

impl Why for &str {
    fn why(self) -> String {
        self.into()
    }
}

/// A part of a scan that cannot be read: nothing is saved without it.
fn unreadable(path: &Path, e: impl Why) -> String {
    format!("The project was not saved, as a part of it could not be read: {}: {}", path.display(), e.why())
}

/// What lies in the project like a scan but is not listed as one, as when its frames are gone. A scan
/// that was only begun has no more than `frames.part`.
fn all_listed(dir: &Path, scans: &[PathBuf]) -> Result<(), String> {
    for e in std::fs::read_dir(dir).map_err(|e| unreadable(dir, e))? {
        let scan = e.map_err(|e| unreadable(dir, e))?.path();
        if last(&scan).starts_with('.') || !scan.is_dir() || scans.contains(&scan) {
            continue;
        }
        for e in std::fs::read_dir(&scan).map_err(|e| unreadable(&scan, e))? {
            let name = e.map_err(|e| unreadable(&scan, e))?.file_name();
            // A picture of that name may be anybody's.
            if PARTS.iter().any(|(part, _)| name == *part && *part != app::PICTURE) {
                return Err(unreadable(&scan.join(frames::FRAMES), "it is missing, or the folder has a name that cannot be used. Put it back, or move the folder out of the project"));
            }
        }
    }
    Ok(())
}

/// Packs the project or the scan in `dir` into `file`, with all that belongs to it or not at all. What was there under this name stays whole until
/// the new file is, and is only replaced when `overwrite` says so. Unless all goes well nothing
/// is left behind. `go` is told the share that is done, and stops it by saying no.
pub fn save(dir: &Path, file: &Path, overwrite: bool, go: &mut dyn FnMut(f64) -> bool) -> Result<Saved, String> {
    let wrong = |e: std::io::Error| failed(NOT_SAVED, &e);
    frames::settled().map_err(wrong)?;
    let alone = is_scan(dir);
    let scans: Vec<PathBuf> = if alone { vec![dir.into()] } else { project::scans_in(dir).into_iter().map(|e| dir.join(e.folder)).collect() };
    if !alone {
        all_listed(dir, &scans)?;
    }
    if scans.is_empty() {
        return Err("There is no scan in this project yet".into());
    }
    let open = if alone { dir.to_path_buf() } else { project::latest(dir).unwrap_or_else(|| scans[0].clone()) };
    let id = new_id();

    let mut parts = Vec::new();
    let mut about = Vec::new();
    // Cuts and edits can go on meanwhile. What is small is taken as it is now, and meshes must stay.
    let mut stay = Vec::new();
    // Only what is not there may be left out. What cannot be read must not be missing unnoticed.
    let now = |path: &Path| match path.metadata().and_then(|m| Ok((m.len(), m.modified()?))) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    };
    for scan in &scans {
        if !good(&last(scan)) {
            return Err(format!("The folder \u{201c}{}\u{201d} has a name that cannot be in such a file. Give it a shorter or simpler one", last(scan)));
        }
        if let Err(why) = frames::whole(scan) {
            return Err(format!("The project was not saved. {why}"));
        }
        let size = |name: &str| now(&scan.join(name)).map(|m| m.map(|m| m.0)).map_err(|e| unreadable(&scan.join(name), e));
        let first = parts.len();
        for (name, level) in PARTS {
            let path = format!("scans/{}/{name}", last(scan));
            if name == project::TITLE {
                // Where it was copied from is nobody else's business.
                let file = scan.join(name);
                let v = match std::fs::read(&file) {
                    Err(e) if e.kind() == ErrorKind::NotFound => json!({}),
                    Err(e) => return Err(unreadable(&file, e)),
                    Ok(text) => serde_json::from_slice(&text).ok().filter(Value::is_object).ok_or_else(|| unreadable(&file, "it is damaged. Give the scan its name again"))?,
                };
                let v = without(v, &["from", "from_bytes", "saves"]);
                if v.as_object().is_some_and(|v| !v.is_empty()) {
                    parts.push((path, level, Part::text(&v)));
                }
            } else if [make::FILE, history::FILE].contains(&name) {
                let file = scan.join(name);
                let was = now(&file).map_err(|e| unreadable(&file, e))?;
                if let Some((bytes, _)) = was {
                    parts.push((path, level, Part::File(file.clone(), bytes)));
                }
                stay.push((file, was));
            } else if let Some(bytes) = size(name)? {
                if bytes > most(name) {
                    return Err(format!("{} is too large to be opened again", scan.join(name).display()));
                }
                let file = scan.join(name);
                if name == frames::FRAMES {
                    // Nobody could open it, and the others with it.
                    let mut start = [0; 8];
                    File::open(&file).and_then(|mut f| f.read_exact(&mut start)).map_err(|e| unreadable(&file, e))?;
                    if &start != frames::MAGIC {
                        return Err(unreadable(&file, "it is damaged at its beginning. Delete this scan, or move it out of the project"));
                    }
                    stay.push((file.clone(), now(&file).map_err(|e| unreadable(&file, e))?));
                }
                // Frames are only ever added at the end.
                parts.push((path, level, if name == frames::FRAMES { Part::File(file, bytes) } else { Part::Ready(std::fs::read(&file).map_err(|e| unreadable(&file, e))?) }));
            }
        }
        // By these whoever opens it can tell that nothing was lost on the way.
        let has: Vec<&str> = parts[first..].iter().filter_map(|p| p.0.rsplit('/').next()).collect();
        about.push(json!({ "folder": last(scan), "title": project::title(scan), "bytes": size(frames::FRAMES)?, "mesh": size(make::FILE)?, "parts": has }));
    }
    if !alone {
        parts.insert(0, (project::FILE.into(), Some(6), Part::text(&without(project::read(dir)?, &["saves"]))));
    }
    if let Ok(picture) = std::fs::read(open.join(app::PICTURE)) {
        parts.insert(0, ("preview.png".into(), None, Part::Ready(picture)));
    }
    let made = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let manifest = json!({
        "format": FORMAT, "version": VERSION, "needs": NEEDS, "id": id, "program": format!("Einstar Scan {}", env!("CARGO_PKG_VERSION")), "made": stamp(made),
        "kind": if alone { "scan" } else { "project" }, "title": called(dir), "open": last(&open), "scans": about,
    });
    parts.insert(0, (MANIFEST.into(), Some(6), Part::text(&manifest)));

    let all = parts.iter().map(|p| match &p.2 { Part::File(_, bytes) => *bytes, Part::Ready(_) => 0 }).sum();
    let folder = file.parent().ok_or(NOT_SAVED)?;
    if let Some(free) = project::room(folder).filter(|free| *free < all) {
        return Err(format!("There is not enough room on the disk. The file takes up to {} MB, and {} MB are free", all.div_ceil(1_000_000), free / 1_000_000));
    }
    let mut part = file.as_os_str().to_owned();
    // A name of its own: whatever is there already is somebody's.
    part.push(format!(".{}.part", &id[..8]));
    let part = PathBuf::from(part);
    let out = frames::alone(OpenOptions::new().write(true).create_new(true)).open(&part).map_err(wrong)?;
    let mut work = Work { done: 0, all, go };
    let packed = pack(out, &parts, &mut work);
    // Closing the file of the frames can give it another time. They are only ever added at the end.
    type Seen = Option<(u64, SystemTime)>;
    let changed = |file: &Path, was: Seen, is: Seen| if file.ends_with(frames::FRAMES) { was.map(|w| w.0) != is.map(|i| i.0) } else { was != is };
    // The last frame may have been on its way when scanning was paused.
    let late = frames::settled().is_err() || scans.iter().any(|s| frames::lacking(s).is_some());
    let packed = match packed {
        // Also when it ended too soon because of that.
        done if done.as_ref().err().is_none_or(|e| e != STOPPED) && (late || stay.iter().any(|(file, was)| now(file).map_or(true, |is| changed(file, *was, is)))) => Err(CHANGED.into()),
        done => done,
    };
    // What could not be opened again is no copy of anything, and that must not be found out later.
    let opens = || Packed::read(&part).map(drop).map_err(|e| if e == BROKEN { DAMAGED.into() } else { e });
    let done = packed.and_then(|()| opens()).and_then(|()| {
        let moved = if overwrite { std::fs::rename(&part, file) } else { project::only_move(&part, file) };
        moved.map_err(|e| if e.kind() == ErrorKind::AlreadyExists { TAKEN.into() } else { wrong(e) })
    });
    if let Err(e) = done {
        _ = std::fs::remove_file(&part);
        return Err(e);
    }
    // The file is good without it; only opening it here makes a second one then.
    let _one = project::alone();
    if let Err(e) = remember(dir, &id) {
        eprintln!("{e}");
    }
    Ok(Saved { scans: scans.len(), bytes: file.metadata().map_or(0, |m| m.len()) })
}

fn pack(out: File, parts: &[(String, Option<i64>, Part)], work: &mut Work) -> Result<(), String> {
    let wrong = |e: std::io::Error| failed(NOT_SAVED, &e);
    let mut zip = ZipWriter::new(BufWriter::with_capacity(1 << 20, out));
    let plain = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file(FIRST, plain).map_err(|e| wrong(e.into()))?;
    zip.write_all(KIND.as_bytes()).map_err(wrong)?;
    for (name, level, part) in parts {
        let how = if level.is_some() { plain.compression_method(CompressionMethod::Deflated).compression_level(*level) } else { plain };
        // Compressing can make a thing a little larger.
        let large = matches!(part, Part::File(_, bytes) if *bytes > 4_000_000_000);
        zip.start_file(name.as_str(), how.large_file(large)).map_err(|e| wrong(e.into()))?;
        match part {
            Part::Ready(data) => zip.write_all(data).map_err(wrong)?,
            Part::File(path, bytes) => {
                // No more than was there at the start: a scan may go on.
                let mut from = Heard(File::open(path).map_err(|e| unreadable(path, e))?.take(*bytes), false);
                let done = work.pass(&mut from, &mut zip, *bytes);
                done.map_err(|e| if from.1 || e.kind() == ErrorKind::UnexpectedEof { unreadable(path, e) } else { wrong(e) })?.ok_or(STOPPED)?;
            }
        }
    }
    let out = zip.finish().map_err(|e| wrong(e.into()))?.into_inner().map_err(|e| wrong(e.into_error()))?;
    // On the disk before it takes the place of another one.
    out.sync_all().map_err(wrong)
}

/// A scan in a file: where its parts are in the ZIP and how large they are.
type Inside = BTreeMap<&'static str, (usize, u64)>;

/// A file with a project, looked into but not unpacked.
pub struct Packed {
    zip: ZipArchive<BufReader<File>>,
    pub id: String,
    pub title: String,
    /// Otherwise a scan that is in none.
    pub project: bool,
    /// The version of its layout, and the program that wrote it, and when.
    pub version: u64,
    pub program: String,
    pub made: String,
    /// The scan that was open last.
    open: String,
    /// By folder, in the order of the file.
    scans: Vec<(String, Inside)>,
    about: Option<usize>,
    /// How many things are in it that this version does not know.
    pub unknown: usize,
}

/// A text a person wrote, from somewhere else.
fn tidy(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(100).collect::<String>().trim().into()
}

/// Whether a folder may be called so here. The names of others do not lead anywhere else.
fn good(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 150 && !project::own(name) && !name.starts_with('.') && !name.ends_with(['.', ' ']) && !crate::commands::device(name) && !name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
}

/// What went wrong while reading: a file that is broken, or a disk.
fn unread(e: &std::io::Error) -> String {
    match e.kind() {
        ErrorKind::InvalidData | ErrorKind::InvalidInput | ErrorKind::UnexpectedEof | ErrorKind::Other => BROKEN.into(),
        _ => failed(NOT_OPENED, e),
    }
}

impl Packed {
    /// Looks what is in a file.
    pub fn read(file: &Path) -> Result<Self, String> {
        let mut source = File::open(file).map_err(|e| failed(NOT_OPENED, &e))?;
        let mut first = Vec::new();
        Read::by_ref(&mut source).take(4).read_to_end(&mut first).map_err(|e| unread(&e))?;
        if first != b"PK\x03\x04" {
            return Err(if first.is_empty() { BROKEN } else { NOT_OURS }.into());
        }
        let mut zip = ZipArchive::new(BufReader::new(source)).map_err(|_| BROKEN)?;
        let Ok(at) = zip.by_name(MANIFEST).map(|e| e.encrypted()) else { return Err(NOT_OURS.into()) };
        if at {
            return Err("This file is locked with a password".into());
        }
        let v = text(&mut zip, MANIFEST)?;
        if v["format"] != FORMAT && v["format"] != FORMAT_BEFORE {
            return Err(NOT_OURS.into());
        }
        let program = tidy(v["program"].as_str().unwrap_or_default());
        let (Some(version), Some(needs)) = (v["version"].as_u64(), v["needs"].as_u64()) else { return Err(BROKEN.into()) };
        if needs > VERSION {
            let by = if program.is_empty() { String::new() } else { format!(" ({program})") };
            return Err(format!("This file was saved by a newer version of the program{by}. Update this one to open it"));
        }

        let (mut about, mut unknown) = (None, 0);
        let mut scans: Vec<(String, Inside)> = Vec::new();
        for i in 0..zip.len() {
            let entry = zip.by_index_raw(i).map_err(|_| BROKEN)?;
            let name = entry.name().map_err(|_| BROKEN)?.into_owned();
            let known = match name.split('/').collect::<Vec<_>>()[..] {
                _ if entry.is_dir() => continue,
                [FIRST | MANIFEST | "preview.png"] => continue,
                [project::FILE] => {
                    if about.replace(i).is_some() {
                        return Err(BROKEN.into());
                    }
                    continue;
                }
                ["scans", folder, part] => PARTS.iter().find(|p| p.0 == part).map(|p| (folder, p.0)),
                _ => None,
            };
            let Some((folder, part)) = known else {
                unknown += 1;
                continue;
            };
            if !good(folder) {
                return Err("A scan in this file has a name that cannot be used here".into());
            }
            if entry.encrypted() {
                return Err("This file is locked with a password".into());
            }
            let at = scans.iter().position(|s| s.0 == folder).unwrap_or_else(|| {
                scans.push((folder.into(), Inside::new()));
                scans.len() - 1
            });
            let filling = [make::FILE, history::FILE].contains(&part) && entry.size() > LARGE && entry.size() / 100 > entry.compressed_size();
            if filling || entry.size() > most(part) || scans[at].1.insert(part, (i, entry.size())).is_some() {
                return Err(BROKEN.into());
            }
        }
        // What it says it has must be there.
        for s in v["scans"].as_array().ok_or(BROKEN)? {
            let folder = s["folder"].as_str().ok_or(BROKEN)?;
            let mut want = vec![frames::FRAMES];
            want.extend(s["mesh"].is_number().then_some(make::FILE));
            // Also what only a newer version knows.
            want.extend(s["parts"].as_array().into_iter().flatten().filter_map(Value::as_str));
            if let Some(part) = want.into_iter().find(|part| zip.index_for_name(&format!("scans/{folder}/{part}")).is_none()) {
                return Err(format!("This file is not whole: \u{201c}{}\u{201d} of the scan \u{201c}{}\u{201d} is missing in it. Nothing of it was opened", tidy(part), tidy(folder)));
            }
        }
        scans.retain(|s| s.1.contains_key(frames::FRAMES));
        if scans.is_empty() {
            return Err("There is no scan in this file".into());
        }
        let text = |key: &str| tidy(v[key].as_str().unwrap_or_default());
        // Someone may have changed it there, with a tool for ZIP files.
        let own = match about {
            Some(i) => text_at(&mut zip, i)?["title"].as_str().map(tidy),
            None => None,
        };
        let title = own.or(Some(text("title"))).filter(|t| !t.is_empty()).unwrap_or_else(|| file.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        Ok(Packed { id: text("id"), title, project: about.is_some() || scans.len() > 1, version, program, made: text("made"), open: v["open"].as_str().unwrap_or_default().into(), scans, about, unknown, zip })
    }

    /// How much room it takes when it is unpacked.
    pub fn bytes(&self) -> u64 {
        self.scans.iter().flat_map(|s| s.1.values()).fold(0, |all, p| all.saturating_add(p.1))
    }

    /// The scans in it: folder, title, size of the frames and of the mesh.
    pub fn scans(&mut self) -> Result<Vec<Value>, String> {
        let list: Vec<_> = self.scans.iter().map(|(folder, parts)| (folder.clone(), parts.clone())).collect();
        list.into_iter()
            .map(|(folder, parts)| {
                let size = |name: &str| parts.get(name).map(|p| p.1);
                let title = self.title_of(&parts)?;
                Ok(json!({ "name": folder, "title": title, "bytes": size(frames::FRAMES), "mesh": size(make::FILE) }))
            })
            .collect()
    }

    fn title_of(&mut self, parts: &Inside) -> Result<Option<String>, String> {
        let Some((i, _)) = parts.get(project::TITLE) else { return Ok(None) };
        let v = text_at(&mut self.zip, *i)?;
        Ok(v["title"].as_str().map(tidy).filter(|t| !t.is_empty()))
    }

    /// Unpacks it into a new folder in `scans`, which is there as a whole or not at all. Returns
    /// that folder. `go` is told the share that is done, and stops it by saying no.
    pub fn unpack(&mut self, scans: &Path, go: &mut dyn FnMut(f64) -> bool) -> Result<PathBuf, String> {
        let name = if self.project { project::plain(&self.title) } else { self.scans[0].0.clone() };
        let wrong = |e: std::io::Error| failed(NOT_OPENED, &e);
        std::fs::create_dir_all(scans).map_err(wrong)?;
        let part = {
            let _one = project::alone();
            let part = project::free(scans, &format!("{}{name}", project::COPYING))?;
            std::fs::create_dir(&part).map_err(wrong)?;
            part
        };
        let mut work = Work { done: 0, all: self.bytes(), go };
        let done = self.fill(&part, &mut work).and_then(|()| {
            if !self.id.is_empty() {
                remember(&part, &self.id)?;
            }
            let _one = project::alone();
            let to = project::free(scans, &name)?;
            project::rename(&part, &to).map(|()| to)
        });
        // Made just now, and only by this.
        done.inspect_err(|_| _ = std::fs::remove_dir_all(&part))
    }

    fn fill(&mut self, into: &Path, work: &mut Work) -> Result<(), String> {
        let wrong = |e: std::io::Error| failed(NOT_OPENED, &e);
        let mut scans = self.scans.clone();
        if self.project {
            let mut v = match self.about {
                Some(i) => text_at(&mut self.zip, i)?,
                None => json!({}),
            };
            // A name in it that is not one of these scans could lead to another computer.
            let here = |v: &Value| v.as_str().is_some_and(|n| scans.iter().any(|s| s.0 == n));
            let mut list: Vec<Value> = v["scans"].as_array().cloned().unwrap_or_default();
            list.retain(|s| here(&s["folder"]));
            for s in list.iter_mut().filter(|s| s["place"].is_object() && !here(&s["place"]["to"])) {
                s["place"]["to"] = Value::Null;
            }
            let mut hidden: Vec<Value> = v["hidden"].as_array().cloned().unwrap_or_default();
            hidden.retain(here);
            (v["scans"], v["hidden"], v["title"], v["saves"]) = (list.into(), hidden.into(), json!(self.title), json!([]));
            project::put(&into.join(project::FILE), &v)?;
        }
        // The one that was open is written last, as the one to open is told by that.
        scans.sort_by_key(|s| s.0 == self.open);
        for (folder, parts) in &scans {
            let dir = if self.project { into.join(folder) } else { into.into() };
            if self.project {
                // Two that differ only in large and small letters are one to Windows.
                std::fs::create_dir(&dir).map_err(|e| if e.kind() == ErrorKind::AlreadyExists { BROKEN.into() } else { wrong(e) })?;
            }
            if let Some(title) = self.title_of(parts)? {
                project::put(&dir.join(project::TITLE), &json!({ "title": title }))?;
            }
            for name in [frames::FRAMES, make::FILE, history::FILE, app::PICTURE, frames::NOTES, inspect::FILE] {
                let Some(&(i, bytes)) = parts.get(name) else { continue };
                let mut from = self.zip.by_index(i).map_err(|_| BROKEN)?;
                let mut to = File::create_new(dir.join(name)).map_err(wrong)?;
                if name == frames::FRAMES {
                    let mut magic = [0; 8];
                    from.read_exact(&mut magic).map_err(|e| unread(&e))?;
                    if &magic != frames::MAGIC {
                        return Err(BROKEN.into());
                    }
                    to.write_all(&magic).map_err(wrong)?;
                    work.pass(&mut from, &mut Disk(&mut to), bytes - 8)
                } else {
                    work.pass(&mut from, &mut Disk(&mut to), bytes)
                }
                .map_err(|e| Disk::told(&e))?
                .ok_or(STOPPED)?;
                to.sync_all().map_err(wrong)?;
            }
        }
        Ok(())
    }
}

/// Keeps what goes wrong with writing apart from what goes wrong with reading.
struct Disk<'a>(&'a mut File);

#[derive(Debug)]
struct Unwritten(std::io::Error);

impl std::fmt::Display for Unwritten {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Unwritten {}

impl Write for Disk<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.write(data).map_err(|e| std::io::Error::other(Unwritten(e)))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Disk<'_> {
    fn told(e: &std::io::Error) -> String {
        match e.get_ref().and_then(|e| e.downcast_ref::<Unwritten>()) {
            Some(Unwritten(e)) => failed(NOT_OPENED, e),
            None => unread(e),
        }
    }
}

fn text(zip: &mut ZipArchive<BufReader<File>>, name: &str) -> Result<Value, String> {
    let i = zip.index_for_name(name).ok_or(BROKEN)?;
    text_at(zip, i)
}

/// An entry with JSON in it.
fn text_at(zip: &mut ZipArchive<BufReader<File>>, i: usize) -> Result<Value, String> {
    let mut text = Vec::new();
    let entry = zip.by_index(i).map_err(|_| BROKEN)?;
    if entry.size() > TEXT {
        return Err(BROKEN.into());
    }
    entry.take(TEXT).read_to_end(&mut text).map_err(|e| unread(&e))?;
    serde_json::from_slice(&text).ok().filter(Value::is_object).ok_or_else(|| BROKEN.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("einstar-packed-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(dir.join("scans")).unwrap();
        dir
    }

    /// Bytes that do not compress, as frames do not.
    fn noise(n: usize, seed: u32) -> Vec<u8> {
        let mut x = seed | 1;
        (0..n).map(|_| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x as u8 }).collect()
    }

    fn scan(parent: &Path, name: &str, seed: u32) -> PathBuf {
        let dir = parent.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        // More than is read at once.
        let frames = [&frames::MAGIC[..], &noise(SOME + 12_345, seed)].concat();
        for (file, data) in [(frames::FRAMES, frames), (frames::NOTES, br#"{ "poses": [], "dropped": [], "glue": 1 }"#.to_vec()), (inspect::FILE, br#"{ "format": 1, "next": 3, "shapes": [] }"#.to_vec()), (make::FILE, noise(300_000, seed + 6)), (history::FILE, noise(1000, seed + 2)), (app::PICTURE, noise(500, seed + 4)), ("look.bin", vec![1; 10])] {
            std::fs::write(dir.join(file), data).unwrap();
        }
        dir
    }

    /// A project with two scans, one against the other, and the second open last.
    fn bike(scans: &Path) -> PathBuf {
        let dir = project::create(scans, "Bike").unwrap();
        for (name, seed) in [("a", 1), ("b", 9)] {
            project::enter(&dir, &scan(&dir, name, seed));
        }
        project::put(&dir.join("b").join(project::TITLE), &json!({ "title": "Left: side", "from": "secret", "from_bytes": 8 })).unwrap();
        project::change(&dir, |v| {
            v["scans"][1]["place"] = json!({ "how": "shape", "to": "a", "overlap": 0.5 });
            v["hidden"] = json!(["a"]);
        })
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let notes = std::fs::read(dir.join("b/scan.json")).unwrap();
        std::fs::write(dir.join("b/scan.json"), notes).unwrap();
        dir
    }

    fn same(a: &Path, b: &Path) {
        for file in [frames::FRAMES, frames::NOTES, inspect::FILE, make::FILE, history::FILE, app::PICTURE] {
            assert!(std::fs::read(a.join(file)).unwrap() == std::fs::read(b.join(file)).unwrap(), "{file}");
        }
        assert!(!b.join("look.bin").exists());
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut all: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        all.sort();
        all
    }

    /// The same file with other entries: what `change` makes of each, and more.
    fn forged(from: &Path, to: &Path, change: impl Fn(&str, Vec<u8>) -> Option<(String, Vec<u8>)>, more: &[(&str, &[u8])]) {
        let mut old = ZipArchive::new(File::open(from).unwrap()).unwrap();
        let mut new = ZipWriter::new(File::create(to).unwrap());
        let plain = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for i in 0..old.len() {
            let mut entry = old.by_index(i).unwrap();
            let (name, mut data) = (entry.name().unwrap().into_owned(), Vec::new());
            entry.read_to_end(&mut data).unwrap();
            if let Some((name, data)) = change(&name, data) {
                new.start_file(name, plain).unwrap();
                new.write_all(&data).unwrap();
            }
        }
        for (name, data) in more {
            new.start_file(*name, plain).unwrap();
            new.write_all(data).unwrap();
        }
        new.finish().unwrap();
    }

    fn manifest(data: &[u8], key: &str, value: Value) -> Vec<u8> {
        let mut v: Value = serde_json::from_slice(data).unwrap();
        v[key] = value;
        v.to_string().into_bytes()
    }

    #[test]
    fn every_byte_comes_back() {
        let dir = folder("back");
        let (scans, file) = (dir.join("scans"), dir.join("bike.escan"));
        let bike = bike(&scans);
        let mut shares = Vec::new();
        let saved = save(&bike, &file, false, &mut |s| { shares.push(s); true }).unwrap();
        assert!(saved.scans == 2 && saved.bytes == file.metadata().unwrap().len() && shares.is_sorted() && *shares.last().unwrap() <= 1.0);
        assert_eq!(names(&dir), ["bike.escan", "scans"]);
        // Told by its first bytes.
        let start = std::fs::read(&file).unwrap()[..30 + FIRST.len() + KIND.len()].to_vec();
        assert!(start.starts_with(b"PK\x03\x04") && start.ends_with(format!("{FIRST}{KIND}").as_bytes()));
        assert!(save(&bike, &file, false, &mut |_| true).unwrap_err() == TAKEN && names(&dir).len() == 2);

        let mut packed = Packed::read(&file).unwrap();
        assert_eq!((packed.title.as_str(), packed.project, packed.version, packed.unknown, packed.open.as_str()), ("Bike", true, 1, 0, "b"));
        assert_eq!(packed.scans().unwrap()[1]["title"], "Left: side");
        assert_eq!(known(&scans, &packed.id), Some(bike.clone()));
        // On another computer.
        let other = dir.join("other");
        assert_eq!(known(&other, &packed.id), None);
        let new = packed.unpack(&other, &mut |_| true).unwrap();
        assert_eq!((new.clone(), names(&other), names(&new)), (other.join("Bike"), vec!["Bike".to_string()], vec!["a".to_string(), "b".into(), "project.json".into()]));
        ["a", "b"].iter().for_each(|n| same(&bike.join(n), &new.join(n)));
        let (was, now) = (project::read(&bike).unwrap(), project::read(&new).unwrap());
        assert_eq!((&was["scans"], &was["hidden"], &was["title"]), (&now["scans"], &now["hidden"], &now["title"]));
        // What is only true here does not go along.
        assert_eq!((project::about(&new.join("b")).unwrap(), project::about(&new.join("a"))), (json!({ "title": "Left: side" }), None));
        assert_eq!((project::latest(&new), known(&other, &packed.id)), (Some(new.join("b")), Some(new.clone())));
        // Once more beside it, and a scan alone, which stays one.
        assert_eq!(packed.unpack(&other, &mut |_| true).unwrap(), other.join("Bike (2)"));
        let one = dir.join("one.escan");
        save(&bike.join("b"), &one, false, &mut |_| true).unwrap();
        let mut packed = Packed::read(&one).unwrap();
        assert!(!packed.project && packed.title == "Left: side");
        let new = packed.unpack(&other, &mut |_| true).unwrap();
        same(&bike.join("b"), &new);
        assert_eq!((new, project::title(&other.join("b")).as_deref()), (other.join("b"), Some("Left: side")));
        assert_eq!(known(&scans, &packed.id), Some(bike.join("b")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_is_stopped_leaves_nothing() {
        let dir = folder("stop");
        let (scans, file, other) = (dir.join("scans"), dir.join("bike.escan"), dir.join("other"));
        let bike = bike(&scans);
        std::fs::write(&file, "old").unwrap();
        let mut left = 2;
        let mut some = |_: f64| { left -= 1; left > 0 };
        assert_eq!(save(&bike, &file, true, &mut some).unwrap_err(), STOPPED);
        assert!(names(&dir) == ["bike.escan", "scans"] && std::fs::read(&file).unwrap() == b"old" && project::read(&bike).unwrap()["saves"].is_null());
        save(&bike, &file, true, &mut |_| true).unwrap();
        let mut packed = Packed::read(&file).unwrap();
        for steps in [1, 2, 3] {
            let mut left = steps;
            assert_eq!(packed.unpack(&other, &mut |_| { left -= 1; left > 0 }).unwrap_err(), STOPPED);
            assert!(names(&other).is_empty());
        }
        // After a power cut in the middle, the next start clears it away, and nothing else.
        let half = other.join(format!("{}Bike", project::COPYING));
        std::fs::create_dir_all(half.join("a")).unwrap();
        std::fs::write(half.join("a/frames.bin"), "half").unwrap();
        std::fs::write(half.join(project::FILE), "{}").unwrap();
        let theirs = other.join(format!("{}mine", project::COPYING));
        std::fs::create_dir_all(theirs.join("a")).unwrap();
        std::fs::write(theirs.join("a/letter.txt"), "mine").unwrap();
        drop(project::recover(&other).unwrap());
        assert!(!half.exists() && theirs.join("a/letter.txt").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn work_that_goes_on_breaks_no_file() {
        let dir = folder("meanwhile");
        let (scans, file) = (dir.join("scans"), dir.join("bike.escan"));
        let bike = bike(&scans);
        let was = std::fs::read(bike.join("b/scan.json")).unwrap();
        // While the first scan is packed, something is cut from the second.
        let mut first = true;
        save(&bike, &file, false, &mut |_| {
            if std::mem::take(&mut first) {
                std::fs::write(bike.join("b/scan.json"), [&was[..], &[b' '; 500]].concat()).unwrap();
            }
            true
        })
        .unwrap();
        let new = Packed::read(&file).unwrap().unpack(&dir.join("other"), &mut |_| true).unwrap();
        assert!(std::fs::read(new.join("b/scan.json")).unwrap() == was && new.join("b/frames.bin").metadata().unwrap().len() == bike.join("b/frames.bin").metadata().unwrap().len());
        // A mesh and its edits belong together, and a last frame that came late would be missing: the older file stays.
        let old = std::fs::read(&file).unwrap();
        for name in ["b/mesh.bin", "a/edits.bin", "b/frames.bin"] {
            let e = save(&bike, &file, true, &mut |_| { std::fs::write(bike.join(name), name).unwrap(); true }).unwrap_err();
            assert!(e == CHANGED && std::fs::read(&file).unwrap() == old && names(&dir).len() == 3, "{name}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn what_cannot_be_read_lets_saving_fail() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = folder("unreadable");
        let bike = bike(&dir.join("scans"));
        let (file, new) = (dir.join("bike.escan"), dir.join("new.escan"));
        save(&bike, &file, false, &mut |_| true).unwrap();
        let old = std::fs::read(&file).unwrap();
        // The older file stays, and no new one is left.
        let fails = |names: &str| {
            for (file, overwrite) in [(&file, true), (&new, false)] {
                let e = save(&bike, file, overwrite, &mut |_| true).expect_err(names);
                assert!(e.contains("not saved") && e.contains(names), "{names}: {e}");
            }
            assert!(std::fs::read(&file).unwrap() == old && super::tests::names(&dir) == ["bike.escan", "scans"], "{names}");
        };
        for (part, _) in PARTS {
            // Nobody else may read it meanwhile.
            let held = OpenOptions::new().read(true).share_mode(0).open(bike.join("b").join(part)).unwrap();
            fails(part);
            drop(held);
        }
        let (frames, away) = (bike.join("b/frames.bin"), dir.join("scans/away"));
        std::fs::rename(&frames, &away).unwrap();
        fails("frames.bin");
        std::fs::rename(&away, &frames).unwrap();
        // What never came to the disk is missed, too, until the scan is opened as it is there.
        frames::failed(&bike.join("b"), frames::FRAMES, Some("full".into()));
        fails("last frames");
        frames::failed(&bike.join("b"), frames::FRAMES, None);
        std::fs::create_dir(bike.join("b/scan.json.new")).unwrap();
        assert!(frames::Notes::default().save(&bike.join("b")).is_err());
        fails("last cuts");
        std::fs::remove_dir(bike.join("b/scan.json.new")).unwrap();
        frames::Notes::default().save(&bike.join("b")).unwrap();
        // With a beginning like this it could not be opened again.
        let whole = std::fs::read(&frames).unwrap();
        for bad in [&b""[..], b"EINFRM0", &[&[0; 8][..], &whole[8..]].concat()] {
            std::fs::write(&frames, bad).unwrap();
            fails("frames.bin");
        }
        std::fs::write(&frames, whole).unwrap();
        // Somebody's own folder is not a scan.
        std::fs::create_dir(bike.join("mine")).unwrap();
        std::fs::write(bike.join("mine/picture.png"), "x").unwrap();
        save(&bike, &new, false, &mut |_| true).unwrap();
        std::fs::remove_file(&new).unwrap();
        std::fs::write(bike.join("b/title.json"), "{").unwrap();
        fails("title.json");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_with_the_names_before_opens() {
        let dir = folder("before");
        let (file, old, other) = (dir.join("new.escan"), dir.join("old.escan"), dir.join("other"));
        save(&bike(&dir.join("scans")), &file, false, &mut |_| true).unwrap();
        forged(&file, &old, |name, data| Some((name.to_string(), match name {
            FIRST => b"application/x-einstar-scan-project".to_vec(),
            MANIFEST => {
                assert_eq!(serde_json::from_slice::<Value>(&data).unwrap()["format"], "escan-project");
                manifest(&data, "format", json!("einstar-scan-project"))
            }
            _ => data,
        })), &[]);
        let made = Packed::read(&old).and_then(|mut p| p.unpack(&other, &mut |_| true)).unwrap();
        assert_eq!(project::scans_in(&made).len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Whoever has the program write a new file into the folder of a scan is told here: it goes into
    /// a project file (`PARTS`, and docs/format.md), or there is a reason why not.
    #[test]
    fn no_file_of_a_scan_is_forgotten() {
        // Made again from the others when it is missing, and frames that are still coming in.
        const LEFT: [&str; 2] = ["look.bin", "frames.part"];
        let whole = |name: &&&str| ![".new", ".bad", ".bin.part"].iter().any(|end| name.ends_with(end));
        for name in project::OURS.iter().filter(whole) {
            assert!(LEFT.contains(name) || PARTS.iter().any(|p| p.0 == *name), "{name} would be missing in a saved project");
        }
        assert!(PARTS.iter().all(|p| project::OURS.contains(&p.0)), "or a scan with it could not be deleted");
    }

    #[test]
    fn what_cannot_be_trusted_is_refused() {
        let dir = folder("trust");
        let (scans, file, bad, other) = (dir.join("scans"), dir.join("bike.escan"), dir.join("bad.escan"), dir.join("other"));
        let bike = bike(&scans);
        save(&bike, &file, false, &mut |_| true).unwrap();
        let whole = std::fs::read(&file).unwrap();
        let why = |what: &str| {
            let e = Packed::read(&bad).and_then(|mut p| p.unpack(&other, &mut |_| true)).expect_err(what);
            assert!(!other.exists() || names(&other).is_empty(), "{what}: nothing is left");
            e
        };
        for cut in [whole.len() / 2, whole.len() - 10, 100] {
            std::fs::write(&bad, &whole[..cut]).unwrap();
            assert_eq!(why("cut off"), BROKEN);
        }
        // One byte in the middle of what is in each part. Before that are its name and 30 bytes, which
        // say at 28 how much is between.
        let sizes: Vec<_> = {
            let mut zip = ZipArchive::new(File::open(&file).unwrap()).unwrap();
            (0..zip.len()).map(|i| zip.by_index_raw(i).map(|e| (e.name().unwrap().into_owned(), e.compressed_size() as usize)).unwrap()).collect()
        };
        for (name, size) in sizes.iter().filter(|s| s.0.starts_with("scans/")) {
            let at = whole.windows(name.len()).position(|w| w == name.as_bytes()).unwrap();
            let between = u16::from_le_bytes([whole[at - 2], whole[at - 1]]) as usize;
            let mut data = whole.clone();
            data[at + name.len() + between + size / 2] ^= 1;
            std::fs::write(&bad, &data).unwrap();
            assert_eq!(why(name), BROKEN);
        }
        for (data, says) in [(&b""[..], BROKEN), (b"PK\x03\x04", BROKEN), (b"solid thing", NOT_OURS)] {
            std::fs::write(&bad, data).unwrap();
            assert_eq!(why("not one"), says);
        }
        let keep = |name: &str, data: Vec<u8>| Some((name.to_string(), data));
        let with = |key: &'static str, value: Value| move |name: &str, data: Vec<u8>| Some((name.to_string(), if name == MANIFEST { manifest(&data, key, value.clone()) } else { data }));
        forged(&file, &bad, with("needs", json!(2)), &[]);
        assert!(why("newer").contains("newer version"));
        forged(&file, &bad, with("format", json!("other")), &[]);
        assert_eq!(why("another format"), NOT_OURS);
        forged(&file, &bad, |name, data| (name != "scans/a/frames.bin").then(|| (name.into(), data)), &[]);
        assert!(why("a scan is missing").contains("frames.bin"));
        for (part, _) in PARTS.iter().filter(|p| p.0 != frames::FRAMES && p.0 != project::TITLE) {
            forged(&file, &bad, |name, data| (name != format!("scans/b/{part}")).then(|| (name.into(), data)), &[]);
            let e = why(part);
            assert!(e.contains("not whole") && e.contains(part), "{e}");
        }
        forged(&file, &bad, |name, data| keep(&name.replace("scans/a/", "scans/../"), data), &[]);
        why("a way out");
        // Called like something of the program's own, it would be taken for that.
        for folder in ["..", "nul", "x:y", "a\\..\\..\\x", ".hidden", "frames.bin", "Project.json", "mesh.bin.new"] {
            forged(&file, &bad, keep, &[(&format!("scans/{folder}/frames.bin"), b"EINFRM01")]);
            // A name with a backslash may be read as a way, which leads nowhere known.
            match Packed::read(&bad) {
                Ok(p) => assert!(p.scans.len() == 2 && p.unknown == 1, "{folder}"),
                Err(e) => assert!(e.contains("cannot be used here"), "{folder}: {e}"),
            }
        }
        forged(&file, &bad, keep, &[("scans/A/frames.bin", b"EINFRM01")]);
        assert_eq!(why("the same folder twice"), BROKEN);

        // Endless texts, which pack to next to nothing.
        for name in [MANIFEST, project::FILE, "scans/b/title.json"] {
            forged(&file, &bad, |n, data| keep(n, if n == name { vec![b' '; TEXT as usize + 1] } else { data }), &[]);
            assert_eq!(why(name), BROKEN);
        }
        forged(&file, &bad, |n, data| keep(n, if n == "scans/a/scan.json" { vec![b' '; LONGEST_NOTES as usize + 1] } else { data }), &[]);
        assert_eq!(why("long notes"), BROKEN);
        // What could not be opened again is not saved, and what cannot be read is not left out.
        let (notes, was) = (scans.join("Bike/a/scan.json"), std::fs::read(scans.join("Bike/a/scan.json")).unwrap());
        std::fs::write(&notes, vec![b' '; LONGEST_NOTES as usize + 1]).unwrap();
        let again = || save(&scans.join("Bike"), &dir.join("no.escan"), false, &mut |_| true).unwrap_err();
        assert!(again().contains("too large"));
        std::fs::write(&notes, was).unwrap();
        // As a power cut can leave it.
        let (mesh, was) = (scans.join("Bike/a/mesh.bin"), std::fs::read(scans.join("Bike/a/mesh.bin")).ok());
        File::create(&mesh).unwrap().set_len(LARGE + 1).unwrap();
        assert_eq!(again(), DAMAGED);
        assert!(!names(&dir).iter().any(|n| n.starts_with("no.")), "nothing is left");
        match was {
            Some(was) => std::fs::write(&mesh, was).unwrap(),
            None => std::fs::remove_file(&mesh).unwrap(),
        }
        let (about, was) = (scans.join("Bike/project.json"), std::fs::read(scans.join("Bike/project.json")).unwrap());
        std::fs::write(&about, "{").unwrap();
        assert!(again().contains("damaged"));
        std::fs::write(&about, was).unwrap();

        // What a newer version added is left out; names that lead elsewhere are, too.
        let about = json!({ "title": "New\nname", "scans": [{ "folder": "//server/share/x", "place": {} }, { "folder": "b", "place": { "to": "../x" } }], "hidden": ["../y", "a"] });
        let change = |name: &str, data: Vec<u8>| Some((name.to_string(), match name {
            MANIFEST => manifest(&data, "version", json!(2)),
            project::FILE => about.to_string().into_bytes(),
            _ => data,
        }));
        forged(&file, &bad, change, &[("thoughts.json", b"{}"), ("scans/a/sound.bin", b"1"), ("../../evil.exe", b"1")]);
        let mut packed = Packed::read(&bad).unwrap();
        assert_eq!((packed.version, packed.unknown, packed.title.as_str()), (2, 3, "Newname"));
        let new = packed.unpack(&other, &mut |_| true).unwrap();
        let v = project::read(&new).unwrap();
        assert_eq!((&v["scans"], &v["hidden"]), (&json!([{ "folder": "b", "place": { "to": null } }]), &json!(["a"])));
        assert_eq!((names(&dir), names(&new.join("a")).len()), (vec!["bad.escan".to_string(), "bike.escan".into(), "other".into(), "scans".into()], 6));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_time_is_told_in_utc() {
        assert_eq!([0, 951_782_400, 1_709_251_199, 1_798_848_666].map(stamp), ["1970-01-01T00:00:00Z", "2000-02-29T00:00:00Z", "2024-02-29T23:59:59Z", "2027-01-02T00:11:06Z"]);
    }
}
