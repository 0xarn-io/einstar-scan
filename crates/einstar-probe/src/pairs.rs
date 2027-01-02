//! Keeps the two infrared pictures of every frame of a scan, for finding out afterwards why it has no
//! depth somewhere. Off unless `EINSTAR_KEEP_INFRARED` names a folder. There every scan gets a folder
//! of its own, outside of the one the scan is saved in, which the program moves, copies and deletes.

use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::thread::JoinHandle;

use serde_json::{json, Value};

use crate::calibrate;
use crate::calibration::{Calibration, Vec3};
use crate::capture::{HEIGHT, WIDTH};
use crate::frames::{numbers, pose_from, pose_json};
use crate::track::Pose;
use crate::{log, project};

const FOLDER: &str = "EINSTAR_KEEP_INFRARED";
/// Pictures that may wait for the disk, 2.6 MB for each frame. Those of more frames are left out, as
/// scanning does not wait for them.
const WAITING: usize = 12;
/// Room that stays free for the scan itself.
const SPARE: u64 = 4 << 30;

/// What a frame was seen with.
pub struct Seen {
    /// How far the right camera had turned, as `depth::Live` made up for it.
    pub tilt: Option<Vec3>,
    pub calibration: Calibration,
    /// What was set when its depth was ready. A picture from just before a change was taken with the one before.
    pub exposure: u32,
}

pub struct Pair {
    /// As the scanner sent them: the right one is upside down.
    pub right: Vec<u8>,
    pub left: Vec<u8>,
    pub seen: Seen,
}

/// The frame of the scan that a pair belongs to.
pub struct Of {
    pub id: u32,
    pub run: u32,
    pub pose: Option<Pose>,
}

struct Writer {
    orders: Option<SyncSender<(PathBuf, Pair, Of)>>,
    thread: Option<JoinHandle<()>>,
    missed: usize,
}

pub struct Keeper {
    folder: Option<PathBuf>,
    writer: Option<Writer>,
}

impl Keeper {
    pub fn new() -> Self {
        Self::at(std::env::var_os(FOLDER).filter(|f| !f.is_empty()).map(PathBuf::from))
    }

    pub fn at(folder: Option<PathBuf>) -> Self {
        Keeper { folder, writer: None }
    }

    pub fn wanted(&self) -> bool {
        self.folder.is_some()
    }

    /// Takes the pictures of a frame of the scan called `name`. Never waits: scanning goes on meanwhile.
    pub fn keep(&mut self, name: &str, pair: Pair, of: Of) {
        let Some(folder) = &self.folder else { return };
        let w = self.writer.get_or_insert_with(|| {
            let (orders, inbox) = sync_channel(WAITING);
            Writer { orders: Some(orders), thread: Some(std::thread::spawn(move || write_all(&inbox))), missed: 0 }
        });
        if w.orders.as_ref().is_some_and(|o| o.try_send((folder.join(name), pair, of)).is_err()) {
            w.missed += 1;
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.orders = None;
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
        if self.missed > 0 {
            log::note(&format!("The infrared pictures of {} frames were not kept, as the disk was too slow", self.missed));
        }
    }
}

/// Of the scan that is written now.
#[derive(Default)]
struct Kept {
    to: PathBuf,
    next: Option<usize>,
    frames: usize,
    bytes: u64,
    /// Why the last one could not be written. Said once, and each frame tries again.
    why: Option<String>,
}

impl Kept {
    fn of(to: PathBuf) -> Self {
        Kept { to, ..Self::default() }
    }

    /// The number of the next frame. A scan that is gone on with has some already.
    fn number(&mut self) -> Result<usize, String> {
        if self.next.is_none() {
            let files = std::fs::read_dir(&self.to).and_then(Iterator::collect::<std::io::Result<Vec<_>>>).map_err(|e| format!("{}: {e}", self.to.display()))?;
            let last = files.iter().filter_map(|e| e.file_name().to_str()?.split(['_', '.']).next()?.parse::<usize>().ok()).max();
            self.next = Some(last.map_or(0, |n| n + 1));
        }
        Ok(self.next.unwrap_or_default())
    }

    fn write(&mut self, pair: &Pair, of: &Of) -> Result<u64, String> {
        std::fs::create_dir_all(&self.to).map_err(|e| format!("{}: {e}", self.to.display()))?;
        if project::room(&self.to).is_some_and(|free| free < SPARE) {
            return Err("the disk is nearly full".into());
        }
        let n = self.number()?;
        let stem = format!("{n:06}");
        let written = write(&self.to, &stem, pair, of);
        match written {
            Ok(_) => self.next = Some(n + 1),
            Err(_) => for end in ["_ir0.png", "_ir1.png", ".json"] {
                std::fs::remove_file(self.to.join(format!("{stem}{end}"))).ok();
            },
        }
        written
    }

    fn told(&self) {
        if self.frames > 0 {
            log::note(&format!("Kept the infrared pictures of {} frames in {}, {} MB", self.frames, self.to.display(), self.bytes / 1_000_000));
        }
    }
}

fn write_all(inbox: &Receiver<(PathBuf, Pair, Of)>) {
    let mut kept = Kept::default();
    for (to, pair, of) in inbox {
        if kept.to != to {
            kept.told();
            kept = Kept::of(to);
        }
        let why = match kept.write(&pair, &of) {
            Ok(bytes) => {
                (kept.frames, kept.bytes) = (kept.frames + 1, kept.bytes + bytes);
                None
            }
            Err(why) => Some(why),
        };
        if let Some(why) = why.as_ref().filter(|_| kept.why.is_none()) {
            log::note(&format!("The infrared pictures of a frame could not be kept: {why}"));
        }
        kept.why = why;
    }
    kept.told();
}

/// The pictures can be read by all that reads captured ones. What they were seen with comes last, and
/// without it a frame is not whole.
fn write(to: &Path, stem: &str, pair: &Pair, of: &Of) -> Result<u64, String> {
    let (right, left) = std::thread::scope(|scope| {
        let right = scope.spawn(|| picture(&to.join(format!("{stem}_ir0.png")), &pair.right));
        let left = picture(&to.join(format!("{stem}_ir1.png")), &pair.left);
        (right.join().unwrap_or_else(|_| Err("the right picture could not be written".into())), left)
    });
    let bytes = right? + left?;
    let about = json!({
        "id": of.id, "run": of.run, "pose": of.pose.as_ref().map(pose_json),
        "tilt": pair.seen.tilt, "exposure_set_us": pair.seen.exposure, "calibration": calibrate::to_json(&pair.seen.calibration),
    });
    let file = to.join(format!("{stem}.json"));
    std::fs::write(&file, about.to_string()).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(bytes)
}

fn picture(path: &Path, data: &[u8]) -> Result<u64, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let mut png = png::Encoder::new(BufWriter::new(std::fs::File::create(path).map_err(|e| err(&e))?), WIDTH as u32, HEIGHT as u32);
    png.set_color(png::ColorType::Grayscale);
    png.set_depth(png::BitDepth::Eight);
    // Scanning goes on meanwhile.
    png.set_compression(png::Compression::Fast);
    let mut writer = png.write_header().map_err(|e| err(&e))?;
    writer.write_image_data(data).map_err(|e| err(&e))?;
    // Also tells when the last of it did not fit on the disk.
    writer.finish().map_err(|e| err(&e))?;
    path.metadata().map(|m| m.len()).map_err(|e| err(&e))
}

/// What a kept frame was seen with, and which one it is; None for pictures that were not kept by this.
pub fn about(dir: &Path, stem: &str) -> Result<Option<(Seen, Of)>, String> {
    let file = dir.join(format!("{stem}.json"));
    if !file.exists() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let read = || {
        let v: Value = serde_json::from_str(&text).ok()?;
        let number = |k: &str| Some(v[k].as_u64()? as u32);
        let seen = Seen { tilt: numbers(&v["tilt"]), calibration: calibrate::from_json(&v["calibration"])?, exposure: number("exposure_set_us")? };
        Some((seen, Of { id: number("id")?, run: number("run")?, pose: pose_from(&v["pose"]) }))
    };
    read().map(Some).ok_or_else(|| format!("{}: this is not about a kept frame", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth;

    #[test]
    fn keeps_what_the_cameras_saw() {
        let dir = std::env::temp_dir().join(format!("einstar-pairs-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let calibration = calibrate::tests::factory();
        let picture = |k: usize| (0..WIDTH * HEIGHT).map(|i| (i * k % 251) as u8).collect::<Vec<_>>();
        let pair = || Pair { right: picture(7), left: picture(13), seen: Seen { tilt: Some([1e-4, 2e-4, -3e-5]), calibration: calibration.clone(), exposure: 1414 } };
        // Going on with a scan puts more beside what is there.
        for id in [5, 9] {
            let mut keeper = Keeper::at(Some(dir.clone()));
            assert!(keeper.wanted());
            keeper.keep("Bike/one", pair(), Of { id, run: 2, pose: (id == 9).then(Pose::default) });
        }
        let to = dir.join("Bike/one");
        assert_eq!(depth::list(&to).unwrap(), ["000000", "000001"]);
        assert!(depth::read_pair(&to, "000001").unwrap() == (picture(7), picture(13)));
        let (seen, of) = about(&to, "000001").unwrap().unwrap();
        assert_eq!((seen.tilt, seen.exposure, of.id, of.run, of.pose.is_some()), (Some([1e-4, 2e-4, -3e-5]), 1414, 9, 2, true));
        assert!((seen.calibration.ir_right.t[0] - calibration.ir_right.t[0]).abs() < 1e-9 && (seen.calibration.ir_left.fx - calibration.ir_left.fx).abs() < 1e-9);
        assert!(about(&to, "000000").unwrap().unwrap().1.pose.is_none() && about(&to, "1").unwrap().is_none());
        assert!(!Keeper::at(None).wanted());
        std::fs::remove_dir_all(&dir).ok();
    }
}
