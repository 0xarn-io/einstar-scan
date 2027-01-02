//! Keeps every depth image of a scan on disk, so that the scan can be opened again,
//! taken back a few seconds, or refined afterwards.
//!
//! A scan is a folder with two files. `frames.bin` only ever grows: the 8 bytes `MAGIC`,
//! then one block per frame: `FRAM`, a 4-byte little-endian length, that many bytes of
//! JSON, then the parts the JSON lists. A program that stops in the middle of a block
//! loses that block only. `scan.json` holds what was decided afterwards: better places,
//! frames taken back, and what to leave out of the model.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use serde_json::{json, Value};

use crate::calibration::Camera;
use crate::{history, inspect, make};
use crate::markers::Ticked;
use crate::project;
use crate::refine::{spread, STOPPED};
use crate::stickers::Sticker;
use crate::track::Pose;

pub const MAGIC: &[u8; 8] = b"EINFRM01";
const BLOCK: &[u8; 4] = b"FRAM";
pub const FRAMES: &str = "frames.bin";
pub const NOTES: &str = "scan.json";
/// Frames that may wait for the disk.
const WAITING: usize = 32;
/// After this what the disk refused is written once more.
pub const AGAIN: Duration = Duration::from_secs(3);
/// Parts longer than this are not ours; a damaged length must not fill the memory.
const LONGEST: u64 = 64 << 20;

/// One depth image and what was known about it when it was taken.
#[derive(Clone)]
pub struct Frame {
    pub id: u32,
    /// Counts how often the scan started over by itself; only the last run counts.
    pub run: u32,
    /// Where the scanner was, if the image could be joined.
    pub pose: Option<Pose>,
    pub lens: [f64; 3],
    /// Colour camera at its full size, relative to the depth image's view.
    pub camera: Camera,
    pub size: (usize, usize),
    /// Tenths of a millimetre, 0 where unknown.
    pub depth: Vec<u16>,
    /// Three bytes per pixel.
    pub color: Option<Vec<u8>>,
    /// The stickers and tags that infrared pictures showed, as seen from here. They are only kept
    /// when there is no colour picture to find them in.
    pub stickers: Vec<Sticker>,
}

fn sticker_json(s: &Sticker) -> Value {
    json!({ "at": s.at, "facing": s.facing, "radius": s.radius, "code": s.code })
}

fn sticker_from(v: &Value) -> Option<Sticker> {
    let code = if v["code"].is_null() { None } else { Some(u16::try_from(v["code"].as_u64()?).ok()?) };
    Some(Sticker { at: numbers(&v["at"])?, facing: numbers(&v["facing"])?, radius: v["radius"].as_f64()?, code })
}

pub fn pose_json(p: &Pose) -> Value {
    json!(p.r.iter().flatten().chain(&p.t).collect::<Vec<_>>())
}

pub fn numbers<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let list: Vec<f64> = v.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
    list.try_into().ok()
}

pub fn pose_from(v: &Value) -> Option<Pose> {
    let n = numbers::<12>(v)?;
    Some(Pose { r: std::array::from_fn(|i| std::array::from_fn(|j| n[i * 3 + j])), t: [n[9], n[10], n[11]] })
}

fn camera_json(c: &Camera) -> Value {
    json!({ "lens": [c.fx, c.fy, c.cx, c.cy], "distortion": c.dist, "place": pose_json(&Pose { r: c.r, t: c.t }) })
}

fn camera_from(v: &Value) -> Option<Camera> {
    let [fx, fy, cx, cy] = numbers(&v["lens"])?;
    let place = pose_from(&v["place"])?;
    Some(Camera { fx, fy, cx, cy, dist: numbers(&v["distortion"])?, r: place.r, t: place.t })
}

fn squeeze(data: &[u8]) -> Vec<u8> {
    let mut out = DeflateEncoder::new(Vec::with_capacity(data.len() / 2), Compression::fast());
    out.write_all(data).and_then(|()| out.finish()).expect("writing to memory")
}

fn unsqueeze(data: &[u8], length: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(length);
    DeflateDecoder::new(data).take(length as u64 + 1).read_to_end(&mut out).map_err(|e| format!("damaged frame: {e}"))?;
    if out.len() != length {
        return Err("damaged frame: wrong size".into());
    }
    Ok(out)
}

/// Neighbouring depths are alike, so differences pack much smaller than the depths.
fn pack_depth(depth: &[u16]) -> Vec<u8> {
    let mut before = 0;
    let steps: Vec<u16> = depth.iter().map(|&z| z.wrapping_sub(std::mem::replace(&mut before, z))).collect();
    let halves = steps.iter().map(|s| s.to_le_bytes()[0]).chain(steps.iter().map(|s| s.to_le_bytes()[1]));
    squeeze(&halves.collect::<Vec<u8>>())
}

fn unpack_depth(data: &[u8], pixels: usize) -> Result<Vec<u16>, String> {
    let bytes = unsqueeze(data, pixels * 2)?;
    let (low, high) = bytes.split_at(pixels);
    let mut z = 0u16;
    Ok(low.iter().zip(high).map(|(&a, &b)| {
        z = z.wrapping_add(u16::from_le_bytes([a, b]));
        z
    }).collect())
}

fn pack_color(rgb: &[u8]) -> Vec<u8> {
    squeeze(&(0..rgb.len()).map(|i| rgb[i].wrapping_sub(if i < 3 { 0 } else { rgb[i - 3] })).collect::<Vec<u8>>())
}

fn unpack_color(data: &[u8], length: usize) -> Result<Vec<u8>, String> {
    let mut rgb = unsqueeze(data, length)?;
    (3..rgb.len()).for_each(|i| rgb[i] = rgb[i].wrapping_add(rgb[i - 3]));
    Ok(rgb)
}

fn block(f: &Frame) -> Vec<u8> {
    let depth = pack_depth(&f.depth);
    let color = f.color.as_deref().map(pack_color).unwrap_or_default();
    let mut head = json!({
        "id": f.id, "run": f.run, "pose": f.pose.as_ref().map(pose_json), "lens": f.lens, "camera": camera_json(&f.camera),
        "size": [f.size.0, f.size.1], "color_bytes": f.color.as_ref().map(Vec::len), "parts": [depth.len(), color.len()],
    });
    if !f.stickers.is_empty() {
        head["stickers"] = f.stickers.iter().map(sticker_json).collect();
    }
    let head = head.to_string();
    let mut out = Vec::with_capacity(8 + head.len() + depth.len() + color.len());
    out.extend(BLOCK);
    out.extend((head.len() as u32).to_le_bytes());
    out.extend(head.as_bytes());
    out.extend(depth);
    out.extend(color);
    out
}

/// What was decided about a scan after its frames were taken.
#[derive(Clone, Default)]
pub struct Notes {
    /// Grid spacing in mm the model was last built with.
    pub spacing: Option<f64>,
    /// The finer spacing that was wanted, when there was no room for it. It is tried again with
    /// the next opening: other programs may have had the graphics card's memory.
    pub wanted: Option<f64>,
    /// Since then frames were added, which may lie beyond the finer grid.
    pub further: bool,
    /// Distances from the scanner that are used, in mm.
    pub range: Option<[f64; 2]>,
    /// The kinds of stickers and tags that were looked for.
    pub markers: Option<Ticked>,
    /// From the space the places are in to the levelled space, and whether there is a
    /// table at height 0 there.
    pub level: Option<(Pose, bool)>,
    /// Better places than the ones in the frames, by frame, for as many as there were then.
    pub poses: Vec<Option<Pose>>,
    /// Frames taken back.
    pub dropped: Vec<usize>,
    /// What the page wants left out or filled in, as `Finish` in `mesh` writes it.
    pub finish: Value,
    /// All that the file held, also what only a newer version knows.
    pub read: Value,
}

impl Notes {
    /// From the space the places are in to where files and the window have the scan.
    pub fn stands(&self) -> Pose {
        let level = self.level.map(|l| l.0).unwrap_or_default();
        crate::placing::Placing::from_json(&self.finish["placing"]).now().after(&level)
    }
}

/// A place in the notes. A newer version may say more after its numbers.
fn place_from(v: &Value) -> Option<Pose> {
    pose_from(&json!(v.as_array()?.get(..12)?))
}

/// The place `p` where the file held `was`: with what else it said, and as it was when it is the same.
fn place_json(was: &Value, p: Option<&Pose>) -> Value {
    let (before, mut now) = (place_from(was).map(|p| pose_json(&p)), p.map(pose_json));
    if before == now {
        return was.clone();
    }
    if let (Some(now), Some(more)) = (now.as_mut().and_then(Value::as_array_mut), was.as_array().and_then(|w| w.get(12..))) {
        now.extend_from_slice(more);
    }
    json!(now)
}

/// Whether `was` says all that `now` does.
fn holds(was: &Value, now: &Value) -> bool {
    match (was, now) {
        (Value::Object(was), Value::Object(now)) => now.iter().all(|(name, v)| was.get(name).is_some_and(|w| holds(w, v))),
        _ => was == now,
    }
}

/// `now` with the named things that only `was` has, at every depth. In a list, such as that of
/// the cuts, things have no names of their own: one stays whole when nothing about it is new.
/// They keep their order, so each is looked for after the one before.
fn over(was: &Value, now: Value) -> Value {
    match (was, now) {
        (Value::Object(was), Value::Object(now)) => {
            let mut all = was.clone();
            for (name, v) in now {
                let v = over(&was.get(&name).cloned().unwrap_or_default(), v);
                all.insert(name, v);
            }
            Value::Object(all)
        }
        (Value::Array(was), Value::Array(now)) => {
            let mut from = 0;
            let mut whole = |v: Value| match was[from..].iter().position(|w| holds(w, &v)) {
                Some(i) => {
                    from += i + 1;
                    was[from - 1].clone()
                }
                None => v,
            };
            Value::Array(now.into_iter().map(|v| if v.is_object() { whole(v) } else { v }).collect())
        }
        (_, now) => now,
    }
}

impl Notes {
    /// The spacing to build the model with.
    pub fn detail(&self) -> f64 {
        self.wanted.or(self.spacing).unwrap_or(1.0)
    }

    /// Without a file there are none yet. A file that cannot be read is an error: taking it
    /// for empty would lose what it says with the next save.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join(NOTES);
        let text = match std::fs::read(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Notes::default()),
            other => other.map_err(|e| format!("{}: {e}", path.display()))?,
        };
        let read = || -> Option<Notes> {
            let v: Value = serde_json::from_slice(&text).ok()?;
            Some(Notes {
                spacing: v["spacing_mm"].as_f64().filter(|s| (0.1..=10.0).contains(s)),
                wanted: v["wanted_mm"].as_f64().filter(|s| (0.1..=10.0).contains(s)),
                // 0.5.3 did not write it. Then the far parts must not get lost.
                further: v["wanted_mm"].is_f64() && v["further"] != false,
                range: numbers(&v["range_mm"]),
                markers: Ticked::from_json(&v["markers"]),
                level: place_from(&v["level"]).map(|l| (l, v["table"] == true)),
                poses: v["poses"].as_array()?.iter().map(place_from).collect(),
                dropped: v["dropped"].as_array()?.iter().filter_map(|i| i.as_u64().map(|i| i as usize)).collect(),
                finish: v["finish"].clone(),
                read: v,
            })
        };
        read().ok_or_else(|| format!("{} is damaged; without that file the scan opens as it was first scanned", path.display()))
    }

    /// What the file is to hold. What a newer version wrote that this one does not know stays.
    fn json(&self) -> Value {
        let was = &self.read;
        let markers = if Ticked::from_json(&was["markers"]) == self.markers { was["markers"].clone() } else { json!(self.markers.as_ref().map(|now| {
            let unknown = |id: &&Value| Ticked::from_json(&json!([id])).is_some_and(|t| t.none());
            now.json().as_array().into_iter().flatten().chain(was["markers"].as_array().into_iter().flatten().filter(unknown)).cloned().collect::<Vec<_>>()
        })) };
        // Beside a finer detail, no word on `further` means that it does: 0.5.3 did not write it.
        let further = (self.wanted.is_some() && !self.further).then_some(false);
        let known = json!({
            "spacing_mm": self.spacing, "wanted_mm": self.wanted, "further": further, "range_mm": self.range, "level": place_json(&was["level"], self.level.as_ref().map(|l| &l.0)),
            "table": self.level.is_some_and(|l| l.1), "poses": self.poses.iter().enumerate().map(|(i, p)| place_json(&was["poses"][i], p.as_ref())).collect::<Vec<_>>(),
            "dropped": self.dropped, "finish": self.finish, "markers": markers,
        });
        over(was, known)
    }

    /// Forgets what the file said about the places of frames from `count` on: new ones will take their numbers.
    pub fn forget_from(&mut self, count: usize) {
        if let Some(Value::Array(poses)) = self.read.get_mut("poses") {
            poses.truncate(count);
        }
    }

    /// For a scan that starts over: nothing but what only a newer version knows, apart from places.
    pub fn over_again(mut self) -> Notes {
        self.forget_from(0);
        if let Some(v) = self.read.get_mut("level") {
            v.take();
        }
        Notes { read: self.read, ..Notes::default() }
    }

    /// Whether there is anything to save since this was read.
    pub fn changed(&self) -> bool {
        self.json().as_object().is_some_and(|now| now.iter().any(|(name, v)| self.read[name] != *v))
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let v = self.json();
        // The old file stays whole until the new one is.
        let (file, new) = (dir.join(NOTES), dir.join("scan.json.new"));
        let write = || {
            room(dir)?;
            let mut out = File::create(&new)?;
            out.write_all(v.to_string().as_bytes())?;
            // Else a power cut can leave the new name with nothing in it.
            out.sync_all()?;
            drop(out);
            std::fs::rename(&new, &file)
        };
        let done = write();
        failed(dir, NOTES, done.as_ref().err().map(reason));
        done.map_err(|e| format!("{}: {e}", file.display()))
    }
}

struct Entry {
    at: u64,
    /// Null where the file is damaged; that frame belongs to no run and is never used.
    head: Value,
    parts: [u64; 2],
}

/// The frames of a scan on disk.
pub struct Recording {
    pub dir: PathBuf,
    entries: Vec<Entry>,
    /// Where the last whole block ends.
    end: u64,
}

impl Recording {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let path = dir.join(FRAMES);
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        let file = File::open(&path).map_err(err)?;
        let length = file.metadata().map_err(err)?.len();
        let mut file = BufReader::new(file);
        let mut magic = [0; 8];
        file.read_exact(&mut magic).map_err(err)?;
        if &magic != MAGIC {
            return Err(format!("{}: not a file with scan frames", path.display()));
        }
        let mut entries = Vec::new();
        let mut end = 8;
        let mut tries = 0;
        loop {
            file.seek(SeekFrom::Start(end)).map_err(err)?;
            let found = match Self::entry(&mut file, end, length).map_err(err)? {
                Some(found) => found,
                // Damaged here, or the last block was cut short.
                None => match Self::after_damage(&mut file, end + 1, length, &mut tries).map_err(err)? {
                    Some(found) => {
                        // Keeps the count, so that the notes still belong to the right frames.
                        entries.push(Entry { at: end, head: Value::Null, parts: [0; 2] });
                        found
                    }
                    None => break,
                },
            };
            entries.push(found.0);
            end = found.1;
        }
        Ok(Recording { dir: dir.into(), entries, end })
    }

    /// The next whole block from `at` on. `tries` counts the marks that stood before none: by
    /// chance there is hardly ever one, but a file can be made of them and would take for ever.
    fn after_damage(file: &mut BufReader<File>, mut at: u64, length: u64, tries: &mut usize) -> std::io::Result<Option<(Entry, u64)>> {
        let mut part = Vec::new();
        while at < length {
            file.seek(SeekFrom::Start(at))?;
            part.clear();
            file.by_ref().take(1 << 20).read_to_end(&mut part)?;
            for k in (0..part.len().saturating_sub(3)).filter(|&k| &part[k..k + 4] == BLOCK) {
                file.seek(SeekFrom::Start(at + k as u64))?;
                if let Some(found) = Self::entry(file, at + k as u64, length)? {
                    return Ok(Some(found));
                }
                *tries += 1;
                if *tries > 10_000 {
                    return Err(std::io::Error::new(ErrorKind::InvalidData, "too much of it is damaged"));
                }
            }
            // The mark can lie across two parts.
            at += part.len().saturating_sub(3).max(1) as u64;
        }
        Ok(None)
    }

    /// The block at `at`; none if there is no whole one.
    fn entry(file: &mut impl Read, at: u64, length: u64) -> std::io::Result<Option<(Entry, u64)>> {
        let mut read = |size: usize| {
            let mut data = vec![0; size];
            match file.read_exact(&mut data) {
                Ok(()) => Ok(Some(data)),
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(None),
                Err(e) => Err(e),
            }
        };
        let Some(start) = read(8)? else { return Ok(None) };
        let size = u64::from(u32::from_le_bytes(start[4..].try_into().unwrap()));
        if &start[..4] != BLOCK || size > 1 << 20 {
            return Ok(None);
        }
        let Some(head) = read(size as usize)? else { return Ok(None) };
        let Ok(head) = serde_json::from_slice::<Value>(&head) else { return Ok(None) };
        let [Some(a), Some(b)] = [0, 1].map(|k| head["parts"][k].as_u64().filter(|&p| p <= LONGEST)) else { return Ok(None) };
        let data = at + 8 + size;
        let next = data + a + b;
        Ok((next <= length).then_some((Entry { at: data, head, parts: [a, b] }, next)))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Where each frame was taken from, as far as known. Frames of earlier runs do not
    /// belong to the model, and neither do those taken back.
    pub fn poses(&self, notes: &Notes) -> Vec<Option<Pose>> {
        let run = |e: &Entry| e.head["run"].as_u64();
        let last = self.entries.last().and_then(run);
        let mut poses: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| if run(e) != last { None } else { notes.poses.get(i).copied().unwrap_or_else(|| pose_from(&e.head["pose"])) })
            .collect();
        for &i in &notes.dropped {
            if let Some(p) = poses.get_mut(i) {
                *p = None;
            }
        }
        poses
    }

    /// Whether a frame may be used at all.
    pub fn usable(&self, i: usize, notes: &Notes) -> bool {
        self.entries.last().is_some_and(|l| l.head["run"] == self.entries[i].head["run"]) && !notes.dropped.contains(&i)
    }

    /// The camera's number of a frame.
    pub fn id(&self, i: usize) -> Result<u32, String> {
        self.entries[i].head["id"].as_u64().map(|id| id as u32).ok_or_else(|| format!("{}: frame {i} is damaged", self.dir.display()))
    }

    pub fn has_color(&self, i: usize) -> bool {
        self.entries[i].head["color_bytes"].is_u64()
    }

    pub fn read(&self, i: usize) -> Result<Frame, String> {
        let e = &self.entries[i];
        let path = self.dir.join(FRAMES);
        let mut data = vec![0; (e.parts[0] + e.parts[1]) as usize];
        File::open(&path)
            .and_then(|mut f| f.seek(SeekFrom::Start(e.at)).and_then(|_| f.read_exact(&mut data)))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let bad = || format!("{}: frame {i} is damaged", path.display());
        let h = &e.head;
        let [w, height] = numbers::<2>(&h["size"]).ok_or_else(bad)?.map(|v| v as usize);
        // What works on them looks some pixels to each side.
        if w.min(height) < 16 || w.checked_mul(height).is_none_or(|n| n > 1 << 24) {
            return Err(bad());
        }
        let (depth, color) = data.split_at(e.parts[0] as usize);
        let color = match h["color_bytes"].as_u64().filter(|&n| n <= LONGEST) {
            Some(n) => Some(unpack_color(color, n as usize)?),
            None => None,
        };
        Ok(Frame {
            id: h["id"].as_u64().ok_or_else(bad)? as u32,
            run: h["run"].as_u64().ok_or_else(bad)? as u32,
            pose: pose_from(&h["pose"]),
            lens: numbers(&h["lens"]).ok_or_else(bad)?,
            camera: camera_from(&h["camera"]).ok_or_else(bad)?,
            size: (w, height),
            depth: unpack_depth(depth, w * height)?,
            color,
            stickers: h["stickers"].as_array().into_iter().flatten().filter_map(sticker_from).collect(),
        })
    }

    pub fn last_run(&self) -> u32 {
        self.entries.last().and_then(|e| e.head["run"].as_u64()).unwrap_or(0) as u32
    }
}

/// Which scans are not on the disk as they were here, by folder, and why. Apart for the frames and
/// for the notes, which are written anew with each change, so that the next one can make it good.
static FAILED: Mutex<BTreeMap<(PathBuf, &str), String>> = Mutex::new(BTreeMap::new());

/// Remembers that `file` of this scan could not be written, or that it is right again.
pub fn failed(dir: &Path, file: &'static str, why: Option<String>) {
    let key = (std::path::absolute(dir).unwrap_or_else(|_| dir.into()), file);
    let mut all = FAILED.lock().unwrap_or_else(PoisonError::into_inner);
    match why {
        Some(why) => _ = all.insert(key, why),
        None => _ = all.remove(&key),
    }
}

const FULL: &str = "the disk is full";
const ANOTHER: &str = "its file on the disk is not as it was left";

/// Why the disk refused something, in our words where a person can do something about it. Windows says
/// it in its own language, which stands behind that in brackets.
pub fn reason(e: &std::io::Error) -> String {
    let ours = match (e.kind(), e.raw_os_error().filter(|_| cfg!(windows))) {
        (ErrorKind::StorageFull | ErrorKind::QuotaExceeded, _) => return FULL.into(),
        (_, Some(32 | 33)) => "another program has it open",
        (ErrorKind::PermissionDenied, _) => "Windows does not allow it, maybe as another program uses it",
        (_, Some(206)) => "its path is too long",
        (_, Some(21 | 55 | 433 | 1167)) => "the disk is not there any more",
        _ => return e.to_string(),
    };
    format!("{ours} ({e})")
}

/// Tests put a file called so into the folder of a scan to fill its disk.
#[cfg(test)]
pub const NO_ROOM: &str = "no room";

fn room(_dir: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if _dir.join(NO_ROOM).exists() {
        return Err(ErrorKind::StorageFull.into());
    }
    Ok(())
}

fn put(_dir: &Path, file: &mut File, block: &[u8]) -> std::io::Result<()> {
    // A disk fills up in the middle of something.
    #[cfg(test)]
    if let Err(e) = room(_dir) {
        file.write_all(&block[..block.len() / 2])?;
        return Err(e);
    }
    file.write_all(block)
}

/// What to tell who works on this scan as long as not all of it is on the disk. It is written again
/// by itself until that works.
pub fn unwritten(dir: &Path) -> Option<String> {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.into());
    let all = FAILED.lock().unwrap_or_else(PoisonError::into_inner);
    let (why, frames) = all.get(&(dir.clone(), FRAMES)).map(|why| (why, true)).or_else(|| Some((all.get(&(dir, NOTES))?, false)))?;
    // What to do comes early: it is read from a distance, with the scanner in the hand.
    Some(match (why == FULL, frames) {
        // Trying again does not help there.
        _ if why == ANOTHER => format!("The scan cannot be saved any more, as {ANOTHER}, so scanning is paused. Save its model, then leave the scan with New Scan"),
        (true, true) => "The disk is full, so scanning is paused. Free some space: the last moments are then saved by themselves, and you can scan on. Do not close the program before that".into(),
        (true, false) => "The disk is full. Free some space: your last change is then saved by itself. Do not close the program before that".into(),
        (false, true) => format!("The scan cannot be saved ({why}), so scanning is paused. It tries again by itself. Do not close the program"),
        (false, false) => format!("Your last change cannot be saved ({why}). It tries again by itself. Do not close the program"),
    })
}

/// Why what is in the folder of this scan is not all of it.
pub fn lacking(dir: &Path) -> Option<String> {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.into());
    let all = FAILED.lock().unwrap_or_else(PoisonError::into_inner);
    let why = |file| all.get(&(dir.clone(), file));
    why(FRAMES).map(|e| format!("its last frames are not on the disk ({e})")).or_else(|| why(NOTES).map(|e| format!("its last cuts or changes are not on the disk ({e})")))
}

/// For those who read a scan from its folder and take that for all of it.
pub fn whole(dir: &Path) -> Result<(), String> {
    let name = || project::title(dir).unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned());
    lacking(dir).map_or(Ok(()), |why| Err(format!("The scan \u{201c}{}\u{201d} is not whole on the disk, as {why}. {REMEDY}", name())))
}

/// What helps when a scan is not whole on the disk.
const REMEDY: &str = "If the disk is full, free some space. Try again in a moment. If that does not help, save its model, leave the scan with New Scan, and open it again to go on with what was kept";

/// The folder is gone with all that is in it, and what gets its name is another one.
pub fn forget(dir: &Path) {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.into());
    FAILED.lock().unwrap_or_else(PoisonError::into_inner).retain(|key, _| !key.0.starts_with(&dir));
}

/// Frames that still wait for the disk, of all scans.
static QUEUED: AtomicUsize = AtomicUsize::new(0);

/// Waits until the frames taken so far are on disk, but not forever.
pub fn settled() -> std::io::Result<()> {
    let begun = Instant::now();
    while QUEUED.load(Ordering::SeqCst) > 0 {
        if begun.elapsed() > Duration::from_secs(5) {
            return Err(std::io::Error::other("the last frames are still being written"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

enum Order {
    Keep(Box<Frame>, Waited),
    /// Answer once everything before is on disk.
    Settle(SyncSender<()>),
}

/// One of the frames in `QUEUED`, which counts until this is dropped.
struct Waited;

impl Drop for Waited {
    fn drop(&mut self) {
        QUEUED.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What the writing thread works with.
struct Writer {
    dir: PathBuf,
    file: File,
    /// Where the last whole block ends, and whether the file ends there, too.
    end: u64,
    ready: bool,
    /// Blocks that are not on the disk yet, the oldest first. Scanning pauses as soon as the disk
    /// refuses one, so these are never many.
    held: VecDeque<Vec<u8>>,
    /// Whether the last try failed, and when the next one is due.
    refused: bool,
    next: Instant,
    written: Arc<AtomicU64>,
}

impl Writer {
    fn write(&mut self) -> std::io::Result<()> {
        while let Some(block) = self.held.front() {
            // Only when there is something new, a block that was cut short makes way for it.
            if !self.ready {
                self.file.set_len(self.end)?;
                self.file.seek(SeekFrom::Start(self.end))?;
                self.ready = true;
            }
            if let Err(e) = put(&self.dir, &mut self.file, block) {
                self.ready = false;
                return Err(e);
            }
            self.end += block.len() as u64;
            self.written.store(self.end, Ordering::Relaxed);
            self.held.pop_front();
        }
        Ok(())
    }

    /// A disk that was unplugged and is back takes nothing through the file as it was opened before.
    /// While that one is still good, Windows does not open it a second time; then `e` is what is wrong.
    fn again(&mut self, e: std::io::Error) -> std::io::Result<()> {
        let Ok(file) = alone(OpenOptions::new().write(true)).open(self.dir.join(FRAMES)) else { return Err(e) };
        // At most a part of the block that was refused may be there as well. With less, there would be a
        // gap, and more is somebody else's.
        let most = self.end + self.held.front().map_or(0, |b| b.len() as u64);
        if !(self.end..=most).contains(&file.metadata()?.len()) {
            return Err(std::io::Error::other(ANOTHER));
        }
        (self.file, self.ready) = (file, false);
        self.write()
    }

    /// Writes what is held, and lets everybody know whether that worked.
    fn go(&mut self) {
        let done = self.write().or_else(|e| if reason(&e) == FULL { Err(e) } else { self.again(e) });
        self.next = Instant::now() + AGAIN;
        if done.is_err() || self.refused {
            failed(&self.dir, FRAMES, done.as_ref().err().map(reason));
        }
        self.refused = done.is_err();
    }
}

/// Writes frames on a thread of its own, so that tracking does not wait for the disk. What the disk
/// refuses is kept and written later; `unwritten` tells of it meanwhile.
pub struct Recorder {
    pub dir: PathBuf,
    orders: Option<SyncSender<Order>>,
    writer: Option<JoinHandle<()>>,
    written: Arc<AtomicU64>,
}

impl Recorder {
    /// A new folder in `scans`, named after the time.
    pub fn create(scans: &Path) -> Result<Self, String> {
        let (dir, file) = fresh(scans, &time_name(), FRAMES)?;
        Ok(Self::on(dir, file, 8))
    }

    /// Goes on with a scan that was opened.
    pub fn resume(recording: &Recording) -> Result<Self, String> {
        let path = recording.dir.join(FRAMES);
        let file = alone(OpenOptions::new().write(true)).open(&path).map_err(|e| format!("{}: {e} (is it open in another program?)", path.display()))?;
        Ok(Self::on(recording.dir.clone(), file, recording.end))
    }

    fn on(dir: PathBuf, file: File, size: u64) -> Self {
        let (orders, inbox) = sync_channel(WAITING);
        let written = Arc::new(AtomicU64::new(size));
        let mut w = Writer { dir: dir.clone(), file, end: size, ready: false, held: VecDeque::new(), refused: false, next: Instant::now(), written: written.clone() };
        let writer = std::thread::spawn(move || loop {
            let order = if w.held.is_empty() { inbox.recv().map_err(|_| RecvTimeoutError::Disconnected) } else { inbox.recv_timeout(w.next.saturating_duration_since(Instant::now())) };
            match order {
                // It counts as waiting until it is on the disk or known not to be.
                Ok(Order::Keep(frame, _waited)) => {
                    w.held.push_back(block(&frame));
                    // Behind one that was refused it waits for the next try.
                    if w.held.len() == 1 || Instant::now() >= w.next {
                        w.go();
                    }
                }
                Ok(Order::Settle(done)) => {
                    w.go();
                    done.send(()).ok();
                }
                Err(RecvTimeoutError::Timeout) => w.go(),
                Err(RecvTimeoutError::Disconnected) => return w.go(),
            }
        });
        Recorder { dir, orders: Some(orders), writer: Some(writer), written }
    }

    /// Takes it in any case. Whether it came to the disk shows later.
    pub fn keep(&self, frame: Frame) -> Result<(), String> {
        let orders = self.orders.as_ref().expect("only taken when dropped");
        QUEUED.fetch_add(1, Ordering::SeqCst);
        orders.send(Order::Keep(Box::new(frame), Waited)).map_err(|_| "the writer stopped".into())
    }

    /// Waits until everything is on disk, or was refused once more.
    pub fn settle(&self) {
        let (done, wait) = sync_channel(1);
        if self.orders.as_ref().is_some_and(|o| o.send(Order::Settle(done)).is_ok()) {
            wait.recv().ok();
        }
    }

    pub fn bytes(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.orders = None;
        if let Some(writer) = self.writer.take() {
            writer.join().ok();
        }
    }
}

/// A new folder in `scans` with a `file` for frames that has none yet.
fn fresh(scans: &Path, name: &str, file: &str) -> Result<(PathBuf, File), String> {
    let dir = (1..100)
        .map(|n| scans.join(if n == 1 { name.to_string() } else { format!("{name} ({n})") }))
        .find(|d| !d.exists())
        .ok_or("no free folder name")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(file);
    let wrong = |e| format!("{}: {e}", path.display());
    let mut made = alone(OpenOptions::new().write(true).create_new(true)).open(&path).map_err(wrong)?;
    if let Err(e) = made.write_all(MAGIC) {
        drop(made);
        // With nothing in it, it would look like a scan that is damaged.
        discard(&dir);
        return Err(wrong(e));
    }
    Ok((dir, made))
}

/// Only called like a scan once it is one, in case the program is ended meanwhile.
const UNFINISHED: &str = "frames.part";

/// Writes a whole scan into a new folder called `name`, from `n` frames that are made on
/// all cores; `make` may leave some out. `notes` says how they belong together. Unless
/// all goes well, nothing stays behind.
pub fn write(
    scans: &Path,
    name: &str,
    n: usize,
    make: impl Fn(usize) -> Result<Option<Frame>, String> + Sync,
    notes: impl FnOnce(&Recording) -> Result<Notes, String>,
    progress: &mut dyn FnMut(f64) -> bool,
) -> Result<PathBuf, String> {
    const PART: usize = 64;
    let (dir, mut file) = fresh(scans, name, UNFINISHED)?;
    let mut fill = || {
        for from in (0..n).step_by(PART) {
            if !progress(from as f64 / n as f64) {
                return Err(STOPPED.to_string());
            }
            for block in spread(PART.min(n - from), |k| Ok::<_, String>(make(from + k)?.map(|f| block(&f)))) {
                if let Some(block) = block? {
                    file.write_all(&block).map_err(|e| format!("{}: {e}", dir.display()))?;
                }
            }
        }
        file.sync_all().map_err(|e| format!("{}: {e}", dir.display()))
    };
    let filled = fill();
    drop(file);
    let done = filled.and_then(|()| {
        std::fs::rename(dir.join(UNFINISHED), dir.join(FRAMES)).map_err(|e| format!("{}: {e}", dir.display()))?;
        notes(&Recording::open(&dir)?)?.save(&dir)
    });
    if let Err(e) = done {
        discard(&dir);
        return Err(e);
    }
    Ok(dir)
}

/// Takes a scan that `write` has just made away again.
pub fn discard(dir: &Path) {
    // Only what was made here: something else may have been put there meanwhile.
    for file in [UNFINISHED, FRAMES, NOTES, "scan.json.new", "mesh.bin", "mesh.bin.new", project::TITLE, history::FILE].into_iter().chain(inspect::FILES) {
        _ = std::fs::remove_file(dir.join(file));
    }
    _ = std::fs::remove_dir(dir);
    forget(dir);
}

/// No other program may write to the file at the same time, or the two would destroy it.
pub fn alone(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const READ: u32 = 1;
        options.share_mode(READ);
    }
    options
}

/// The scans in a folder, newest first: name and size.
pub fn list(scans: &Path) -> Vec<(String, u64)> {
    let mut found: Vec<_> = std::fs::read_dir(scans)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path().join(FRAMES).metadata().ok()?.len())))
        // Those that are being deleted are called so.
        .filter(|(name, _)| !name.starts_with('.'))
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found
}

/// The folder of a scan called `name`. Names come from the page, so nothing but a scan
/// that is really there is accepted. One in a project has that before it, as in `Bike/one`.
pub fn find(scans: &Path, name: &str) -> Option<PathBuf> {
    let (folder, name) = match name.split_once('/') {
        Some((project, name)) => (project::find(scans, project)?, name),
        None => (scans.to_path_buf(), name),
    };
    list(&folder).into_iter().any(|(n, _)| n == name).then(|| folder.join(name))
}

/// Copies the frames and notes of a scan into an empty folder. It counts as a scan only
/// when it is whole. Returns the bytes copied.
/// `go` is told the share that is done, and stops it by saying no.
pub fn copy(from: &Path, to: &Path, go: &mut dyn FnMut(f64) -> bool) -> std::io::Result<u64> {
    settled()?;
    whole(from).map_err(std::io::Error::other)?;
    for file in [NOTES, make::FILE, history::FILE, inspect::FILE] {
        if from.join(file).exists() {
            std::fs::copy(from.join(file), to.join(file))?;
            OpenOptions::new().write(true).open(to.join(file))?.sync_all()?;
        }
    }
    let part = to.join("frames.bin.part");
    let (mut old, mut new) = (File::open(from.join(FRAMES))?, File::create(&part)?);
    let (all, mut bytes) = (old.metadata()?.len().max(1), 0);
    let mut some = vec![0; 8 << 20];
    loop {
        if !go((bytes as f64 / all as f64).min(1.0)) {
            return Err(ErrorKind::Interrupted.into());
        }
        let n = old.read(&mut some)?;
        if n == 0 {
            break;
        }
        new.write_all(&some[..n])?;
        bytes += n as u64;
    }
    // The original may be deleted next.
    new.sync_all()?;
    new.set_modified(old.metadata()?.modified()?)?;
    drop(new);
    std::fs::rename(&part, to.join(FRAMES)).map(|()| bytes)
}

/// The local time as a folder name.
#[cfg(windows)]
pub fn time_name() -> String {
    unsafe extern "system" {
        fn GetLocalTime(time: *mut [u16; 8]);
    }
    let mut t = [0u16; 8];
    // SAFETY: SYSTEMTIME is eight 16-bit numbers.
    unsafe { GetLocalTime(&mut t) };
    let [year, month, _, day, hour, minute, second, _] = t;
    format!("{year:04}-{month:02}-{day:02} {hour:02}-{minute:02}-{second:02}")
}

#[cfg(not(windows))]
pub fn time_name() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    format!("scan {}", now.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(id: u32, run: u32, pose: Option<Pose>) -> Frame {
        let size = (40, 30);
        Frame {
            id,
            run,
            pose,
            lens: [500.5, 20.25, 15.125],
            camera: Camera { fx: 1.0, fy: 2.0, cx: 3.0, cy: 4.0, dist: [0.1, 0.2, 0.3, 0.4, 0.5], r: Pose::default().r, t: [7.0, 8.0, 9.0] },
            size,
            depth: (0..size.0 * size.1).map(|i| if i % 7 == 0 { 0 } else { 3000 + (i as u16 * 31) % 900 }).collect(),
            color: (id % 2 == 0).then(|| (0..300u32).map(|i| (i * i % 251) as u8).collect()),
            stickers: Vec::new(),
        }
    }

    #[test]
    fn stickers_from_infrared_pictures_are_saved_with_their_frame() {
        let scans = std::env::temp_dir().join(format!("einstar-lit-{}", std::process::id()));
        let dot = Sticker { at: [1.25, -20.5, 300.125], facing: [0.0, 0.6, -0.8], radius: 3.0, code: None };
        let recorder = Recorder::create(&scans).unwrap();
        recorder.keep(Frame { stickers: vec![dot, Sticker { radius: 0.0, code: Some(4 * 311 + 2), ..dot }], ..frame(1, 0, None) }).unwrap();
        recorder.keep(frame(3, 0, None)).unwrap();
        let dir = recorder.dir.clone();
        drop(recorder);
        let recording = Recording::open(&dir).unwrap();
        let back = recording.read(0).unwrap().stickers;
        assert!(back.len() == 2 && back[0].at == dot.at && back[0].facing == dot.facing && back[0].radius == 3.0);
        assert_eq!([back[0].code, back[1].code], [None, Some(4 * 311 + 2)]);
        assert!(recording.read(1).unwrap().stickers.is_empty());
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn notes_come_back_to_the_last_digit() {
        let dir = std::env::temp_dir().join(format!("einstar-digits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Many of these are another number after a quick reading.
        let n = |i: usize| (i as f64 * 0.7).sin() * 1967.9899660922085;
        let pose = |i: usize| Pose { r: std::array::from_fn(|j| std::array::from_fn(|k| n(i * 12 + j * 3 + k) / 2000.0)), t: std::array::from_fn(|k| n(i * 12 + 9 + k)) };
        let notes = Notes { spacing: Some(0.1 + 0.2), level: Some((pose(0), false)), poses: (0..200).map(|i| (i % 7 > 0).then(|| pose(i))).collect(), ..Notes::default() };
        notes.save(&dir).unwrap();
        let bytes = std::fs::read(dir.join(NOTES)).unwrap();
        let back = Notes::load(&dir).unwrap();
        let same = |a: &Option<Pose>, b: &Option<Pose>| a.map(|p| (p.r, p.t)) == b.map(|p| (p.r, p.t));
        assert!(back.poses.iter().zip(&notes.poses).all(|(a, b)| same(a, b)) && back.spacing == notes.spacing && !back.changed());
        back.save(&dir).unwrap();
        assert!(std::fs::read(dir.join(NOTES)).unwrap() == bytes);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn notes_keep_what_only_a_newer_version_knows() {
        let dir = std::env::temp_dir().join(format!("einstar-newer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let place = |x: f64| vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, x, 0.0, 0.0];
        // After the numbers of a place it says more; one it says in a way of its own.
        let more = |x: f64| json!(place(x).into_iter().map(Value::from).chain([json!({ "sure": 0.5 })]).collect::<Vec<_>>());
        let cut = |x: f64| json!({ "view": [x], "outline": [[1.0, 2.0]], "depth": 3.0 });
        let file = json!({
            "spacing_mm": 1.0, "wanted_mm": 0.5, "range_mm": [0.0, 1000.0], "level": place(0.0), "table": true, "dropped": [], "markers": ["dots-6", "dots-99"],
            "poses": [more(1.0), more(2.0), { "way": 1 }, null, place(5.0)], "glue": { "a": [1, 2] },
            "finish": { "no_table": false, "holes": "keep", "points": false, "cuts": [cut(1.0), cut(2.0)], "shine": 7 },
        });
        std::fs::write(dir.join(NOTES), file.to_string()).unwrap();
        let mut notes = Notes::load(&dir).unwrap();
        assert!(!notes.changed() && notes.poses.iter().map(Option::is_some).eq([true, true, false, false, true]));
        // The detail that was wanted is back. One place, the kinds that are looked for, and a cut less.
        notes.wanted = None;
        notes.poses[1] = Some(Pose { t: [9.0, 0.0, 0.0], ..Pose::default() });
        notes.markers.as_mut().unwrap().set("tags-20", true);
        notes.finish = json!({ "no_table": true, "holes": "keep", "points": false, "cuts": [{ "view": [2.0], "outline": [[1.0, 2.0]] }] });
        assert!(notes.changed());
        notes.save(&dir).unwrap();
        let mut wanted = file.clone();
        wanted["poses"][1] = more(9.0);
        (wanted["wanted_mm"], wanted["further"]) = (Value::Null, Value::Null);
        (wanted["finish"]["no_table"], wanted["finish"]["cuts"]) = (json!(true), json!([cut(2.0)]));
        let mut now: Value = serde_json::from_slice(&std::fs::read(dir.join(NOTES)).unwrap()).unwrap();
        let markers = now["markers"].take();
        assert!(["dots-6", "tags-20", "dots-99"].iter().all(|id| markers.as_array().unwrap().contains(&json!(id))) && markers.as_array().unwrap().len() == 3, "{markers}");
        wanted["markers"].take();
        assert_eq!(now, wanted);

        // The level says more, and two cuts are alike but for that. A kind that is no longer looked for, a place that is none
        // any more, and cuts that are gone do not come back.
        let mut file = file;
        (file["level"], file["finish"]["cuts"]) = (more(0.0), json!([cut(1.0), { "view": [1.0], "outline": [[1.0, 2.0]] }]));
        std::fs::write(dir.join(NOTES), file.to_string()).unwrap();
        let mut notes = Notes::load(&dir).unwrap();
        assert!(!notes.changed() && notes.level.is_some());
        notes.level = Some((Pose { t: [4.0, 0.0, 0.0], ..Pose::default() }, true));
        notes.markers.as_mut().unwrap().set("dots-6", false);
        notes.poses[0] = None;
        notes.finish = json!({ "no_table": false, "holes": "keep", "points": false, "cuts": [] });
        let now = notes.json();
        assert_eq!((&now["level"], &now["markers"], &now["poses"][0], &now["finish"]["cuts"], &now["finish"]["shine"]), (&more(4.0), &json!(["dots-99"]), &Value::Null, &json!([]), &json!(7)));

        // Frames that are gone take along what was said about them, also when new ones come.
        notes.poses.truncate(1);
        assert!(notes.changed());
        notes.forget_from(1);
        notes.poses.extend([None, Some(Pose::default())]);
        assert_eq!(notes.json()["poses"], json!([null, null, place(0.0)]));
        let again = notes.over_again().json();
        assert_eq!((&again["glue"], &again["level"], &again["poses"]), (&file["glue"], &Value::Null, &json!([])));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn says_why_in_our_own_words() {
        let why = |e: std::io::Error| reason(&e);
        assert_eq!((why(ErrorKind::StorageFull.into()).as_str(), why(std::io::Error::other("as it is")).as_str()), (FULL, "as it is"));
        #[cfg(windows)]
        for (code, ours) in [(112, FULL), (32, "another program has it open ("), (5, "Windows does not allow it, maybe as another program uses it ("), (206, "its path is too long ("), (1167, "the disk is not there any more (")] {
            let said = why(std::io::Error::from_raw_os_error(code));
            assert!(said.starts_with(ours) && (code == 112 || said.ends_with(&format!("(os error {code}))"))), "{said}");
        }
    }

    #[test]
    fn damage_costs_only_the_damaged_frame() {
        let scans = std::env::temp_dir().join(format!("einstar-damage-{}", std::process::id()));
        let recorder = Recorder::create(&scans).unwrap();
        let dir = recorder.dir.clone();
        let place = Some(Pose::default());
        (0..20).for_each(|i| recorder.keep(frame(i, 0, place)).unwrap());
        recorder.settle();
        // While it is being written, others may look but not write.
        let seen = Recording::open(&dir).unwrap();
        assert!(seen.len() == 20 && Recorder::resume(&seen).is_err());
        drop(recorder);

        let path = dir.join(FRAMES);
        let mut data = std::fs::read(&path).unwrap();
        data[seen.entries[5].at as usize - 3] = b'#';
        std::fs::write(&path, &data).unwrap();
        let r = Recording::open(&dir).unwrap();
        let known: Vec<bool> = r.poses(&Notes::default()).iter().map(Option::is_some).collect();
        assert_eq!((r.len(), known.iter().filter(|k| !**k).count(), known[5]), (20, 1, false));
        assert!(r.read(5).is_err() && r.read(6).unwrap().id == 6 && !r.usable(5, &Notes::default()));
        // Just opening changes nothing on disk.
        drop(Recorder::resume(&r).unwrap());
        assert!(std::fs::read(&path).unwrap() == data);

        // What the disk refuses is known without another frame, and is written once there is room.
        let (r, full) = (Recording::open(&dir).unwrap(), dir.join(NO_ROOM));
        let recorder = Recorder::resume(&r).unwrap();
        std::fs::write(&full, "").unwrap();
        (20..23).for_each(|i| recorder.keep(frame(i, 1, place)).unwrap());
        recorder.settle();
        assert!(settled().is_ok() && unwritten(&dir).unwrap().starts_with("The disk is full, so scanning is paused") && whole(&dir).is_err());
        // Half a block is there, which must not stay between the others.
        assert!(path.metadata().unwrap().len() > recorder.bytes());
        std::fs::remove_file(&full).unwrap();
        recorder.settle();
        assert!(whole(&dir).is_ok() && unwritten(&dir).is_none());
        recorder.keep(frame(23, 1, place)).unwrap();
        // The last try is made when it ends.
        std::fs::write(&full, "").unwrap();
        recorder.keep(frame(24, 1, place)).unwrap();
        recorder.settle();
        std::fs::remove_file(&full).unwrap();
        let bytes = recorder.bytes();
        drop(recorder);
        let r = Recording::open(&dir).unwrap();
        assert!(whole(&dir).is_ok() && r.len() == 25 && (20..25).all(|i| r.read(i).unwrap().id == i as u32) && path.metadata().unwrap().len() > bytes);
        std::fs::write(&path, &data).unwrap();

        // One that can never write leaves what is there as it is, and that is not forgotten.
        assert!(lacking(&dir).is_none());
        let held = alone(OpenOptions::new().read(true)).open(&path).unwrap();
        let cannot = Recorder::on(dir.clone(), File::open(&path).unwrap(), 8);
        cannot.keep(frame(0, 0, None)).unwrap();
        cannot.settle();
        drop(cannot);
        assert!(lacking(&dir).is_some_and(|why| why.contains("last frames")) && std::fs::read(&path).unwrap() == data);
        // One whose disk went away opens its file again once that is back.
        forget(&dir);
        let before = Recording::open(&dir).unwrap().len();
        let back = Recorder::on(dir.clone(), File::open(&path).unwrap(), data.len() as u64);
        back.keep(frame(99, 0, None)).unwrap();
        back.settle();
        assert!(whole(&dir).is_err() && std::fs::read(&path).unwrap() == data);
        drop(held);
        back.settle();
        assert!(whole(&dir).is_ok() && Recording::open(&dir).unwrap().len() == before + 1);
        drop(back);
        // When somebody else wrote to it meanwhile, or something is missing, it is left as it is.
        for other in [[&data[..], &[7; 9_000_000]].concat(), data[..data.len() - 1].to_vec()] {
            std::fs::write(&path, &other).unwrap();
            let back = Recorder::on(dir.clone(), File::open(&path).unwrap(), data.len() as u64);
            back.keep(frame(99, 0, None)).unwrap();
            drop(back);
            assert!(unwritten(&dir).is_some_and(|m| m.contains(ANOTHER) && !m.contains("by itself")) && std::fs::read(&path).unwrap() == other);
            forget(&dir);
        }
        std::fs::write(&path, &data).unwrap();
        failed(&dir, FRAMES, Some(FULL.into()));
        // A copy would look whole. What gets this name once the scan is gone is another one.
        let other = scans.join("copy");
        std::fs::create_dir(&other).unwrap();
        assert!(copy(&dir, &other, &mut |_| true).unwrap_err().to_string().contains("last frames") && other.read_dir().unwrap().next().is_none());
        forget(&scans.join("another"));
        assert!(whole(&dir).is_err());
        forget(&scans);
        assert!(whole(&dir).is_ok() && copy(&dir, &other, &mut |_| true).is_ok());
        // Made of marks alone, each of which has to be looked at.
        std::fs::write(&path, [&MAGIC[..], &b"FRAM\0\0\0\0".repeat(20_000)].concat()).unwrap();
        assert!(Recording::open(&dir).is_err_and(|e| e.contains("too much")));
        std::fs::write(dir.join(NOTES), "").unwrap();
        assert!(Notes::load(&dir).is_err());
        std::fs::remove_dir_all(&scans).unwrap();
    }

    #[test]
    fn frames_come_back_as_they_were() {
        let scans = std::env::temp_dir().join(format!("einstar-frames-{}", std::process::id()));
        let place = Pose { t: [1.5, -2.0, 0.1], ..Pose::default() };
        let recorder = Recorder::create(&scans).unwrap();
        let dir = recorder.dir.clone();
        recorder.keep(frame(1, 0, Some(place))).unwrap();
        recorder.keep(frame(2, 1, Some(place))).unwrap();
        recorder.keep(frame(3, 1, None)).unwrap();
        recorder.settle();
        assert_eq!(recorder.bytes(), dir.join(FRAMES).metadata().unwrap().len());
        drop(recorder);

        let r = Recording::open(&dir).unwrap();
        assert_eq!((r.len(), r.last_run()), (3, 1));
        for (i, id) in [(0, 1), (1, 2), (2, 3)] {
            let (a, b) = (r.read(i).unwrap(), frame(id, 0, None));
            assert!(a.id == id && a.depth == b.depth && a.color == b.color && a.lens == b.lens && a.camera.dist == b.camera.dist && a.camera.t == b.camera.t);
        }
        // Only the last run counts, and what was taken back does not.
        let known = |notes: &Notes| r.poses(notes).iter().map(Option::is_some).collect::<Vec<_>>();
        assert_eq!(known(&Notes::default()), [false, true, false]);
        let notes = Notes { spacing: Some(0.5), wanted: Some(0.25), further: true, range: Some([200.0, 400.0]), level: Some((place, true)), poses: vec![None, Some(place), Some(place)], dropped: vec![1], finish: json!({ "a": 1 }), markers: Some(Ticked::all()), ..Notes::default() };
        notes.save(&dir).unwrap();
        assert!(Notes::load(&dir).is_ok() && Notes::load(&scans).unwrap().poses.is_empty());
        let notes = Notes::load(&dir).unwrap();
        assert!(notes.further);
        // 0.5.3 did not say, and scans from before had no finer detail to go back to.
        for (text, further) in [(r#"{"poses":[],"dropped":[],"wanted_mm":0.25}"#, true), (r#"{"poses":[],"dropped":[],"wanted_mm":0.25,"further":false}"#, false), (r#"{"poses":[],"dropped":[],"wanted_mm":null}"#, false)] {
            let other = scans.join("other");
            std::fs::create_dir_all(&other).unwrap();
            std::fs::write(other.join(NOTES), text).unwrap();
            assert_eq!(Notes::load(&other).unwrap().further, further, "{text}");
            std::fs::remove_dir_all(&other).unwrap();
        }
        assert_eq!((known(&notes), notes.spacing, notes.detail(), &notes.finish), (vec![false, false, true], Some(0.5), 0.25, &json!({ "a": 1 })));
        assert_eq!(notes.markers, Some(Ticked::all()));
        assert_eq!((notes.range, notes.level.map(|l| (l.0.t, l.1))), (Some([200.0, 400.0]), Some((place.t, true))));
        assert!(!r.usable(0, &notes) && !r.usable(1, &notes) && r.usable(2, &notes));

        // A torn last block is left out, and writing goes on in its place.
        let path = dir.join(FRAMES);
        let whole = std::fs::read(&path).unwrap();
        std::fs::write(&path, &whole[..whole.len() - 5]).unwrap();
        let r = Recording::open(&dir).unwrap();
        assert_eq!(r.len(), 2);
        let recorder = Recorder::resume(&r).unwrap();
        recorder.keep(frame(4, 1, None)).unwrap();
        drop(recorder);
        let r = Recording::open(&dir).unwrap();
        assert_eq!((r.len(), r.read(2).unwrap().id), (3, 4));

        let name = dir.file_name().unwrap().to_str().unwrap();
        assert_eq!(find(&scans, name), Some(dir.clone()));
        assert!(find(&scans, "..").is_none() && find(&scans, "").is_none() && find(&scans, "C:\\").is_none());
        std::fs::remove_dir_all(&scans).unwrap();
    }
}
