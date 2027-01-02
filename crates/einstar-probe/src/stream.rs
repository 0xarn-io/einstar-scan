//! A recording of any camera that makes depth: a folder of pictures with a list of them.
//!
//! The list is `stream.json`:
//!
//! ```json
//! {
//!   "format": "depth and colour pictures", "version": 1,
//!   "device": "what took them",
//!   "depth": { "size": [640, 480], "lens": [525.0, 525.0, 319.5, 239.5], "unit_mm": 0.2 },
//!   "color": { "size": [640, 480], "lens": [525.0, 525.0, 319.5, 239.5] },
//!   "frames": [{ "ms": 0, "depth": "depth/0001.png", "color": "rgb/0001.png" }]
//! }
//! ```
//!
//! `lens` is the focal length along x and y, and the middle, in pixels; the middle of the first
//! pixel is at 0, 0. Both can have a `distortion`: k1, k2, p1, p2, k3 as OpenCV has them. Points
//! go from the depth camera to the colour camera by `rotation` (nine numbers, row by row) and then
//! `shift_mm` of `color`; without them both are in the same place. Depth pictures are PNG files with
//! 16 bits of grey, where 0 is unknown and everything else counts steps of `unit_mm` along the
//! view. `reach_mm` of `depth` is how far away the camera still sees well, 1000 if not given; a
//! scan whose range was not made shorter goes that far. Colour pictures are PNG or JPEG files; a
//! frame may have none, and so may the recording.
//!
//! A colour picture has to be of the same moment as its depth. The place is found by its pattern,
//! too, and while the camera moves, 10 ms between them are enough to get lost. Such a frame is
//! better without colour.

use std::fs::File;
use std::io::BufReader;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use crate::calibration::{matmul, transpose, Camera};
use crate::planes::cross;
use crate::device::{Fit, Ready};
use crate::frames::numbers;
use crate::joiner;
use crate::live::{self, Shared, Source, COLOR, DEPTH, UNWATCHED};
use crate::said::Said;
use crate::scan::{PICTURE, RANGE};
use crate::track::Pose;

pub const LIST: &str = "stream.json";
/// Longest wait for the last frame to be worked on.
const LAST: Duration = Duration::from_secs(10);

struct Taken {
    at: Duration,
    depth: PathBuf,
    color: Option<PathBuf>,
}

/// Plays a recording once, no faster than it was taken and without leaving anything out.
pub struct Stream {
    device: String,
    size: (usize, usize),
    /// Of the colour pictures.
    picture: (usize, usize),
    unit: f64,
    /// How far away things are still of use, in mm.
    reach: f64,
    fit: Fit,
    frames: Vec<Taken>,
}

fn size(v: &Value) -> Option<(usize, usize)> {
    let [w, h] = numbers::<2>(v)?;
    let fine = |n: f64| n.fract() == 0.0 && (16.0..=8192.0).contains(&n);
    (fine(w) && fine(h)).then_some((w as usize, h as usize))
}

fn camera(v: &Value) -> Result<Camera, &'static str> {
    let [fx, fy, cx, cy] = numbers::<4>(&v["lens"]).filter(|[fx, fy, ..]| *fx > 1.0 && *fy > 1.0).ok_or("no lens with four numbers")?;
    let or = |name: &str| !v[name].is_null();
    let dist = if or("distortion") { numbers(&v["distortion"]).ok_or("a distortion without five numbers")? } else { [0.0; 5] };
    let t = if or("shift_mm") { numbers(&v["shift_mm"]).ok_or("a shift_mm without three numbers")? } else { [0.0; 3] };
    let r = if or("rotation") {
        let n = numbers::<9>(&v["rotation"]).ok_or("a rotation without nine numbers")?;
        std::array::from_fn(|i| std::array::from_fn(|k| n[3 * i + k]))
    } else {
        Pose::default().r
    };
    // Turning there and back again has to end where it began, and nothing may be mirrored.
    let back = matmul(&transpose(&r), &r);
    let same = |i: usize, k: usize| (back[i][k] - f64::from(u8::from(i == k))).abs() < 1e-3;
    if !(0..9).all(|i| same(i / 3, i % 3)) || (0..3).map(|k| cross(r[0], r[1])[k] * r[2][k]).sum::<f64>() < 0.0 {
        return Err("a rotation that is none");
    }
    Ok(Camera { fx, fy, cx, cy, dist, r, t })
}

/// A file of the recording. The list may come from anywhere, so it names nothing outside its folder.
fn inside(dir: &Path, name: &Value) -> Option<PathBuf> {
    let name = Path::new(name.as_str()?);
    let picture = name.extension().is_some_and(|e| ["png", "jpg", "jpeg"].iter().any(|k| e.eq_ignore_ascii_case(k)));
    // Older Windows takes these for devices in every folder, whatever the ending.
    let device = |part: &str| {
        let stem = part.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) || stem.starts_with("COM") && stem.chars().count() == 4 || stem.starts_with("LPT") && stem.chars().count() == 4
    };
    let plain = name.components().all(|c| matches!(c, Component::Normal(part) if part.to_str().is_some_and(|p| !device(p))));
    (picture && plain).then(|| dir.join(name))
}

impl Stream {
    /// Whether that folder holds such a recording.
    pub fn is(dir: &Path) -> bool {
        dir.join(LIST).is_file()
    }

    pub fn open(dir: &Path) -> Result<Self, String> {
        let file = dir.join(LIST);
        let bad = |why: &str| format!("{}: {why}", file.display());
        let v: Value = serde_json::from_slice(&std::fs::read(&file).map_err(|e| bad(&e.to_string()))?).map_err(|e| bad(&e.to_string()))?;
        if v["version"] != 1 {
            return Err(bad("this version of the format is not known"));
        }
        let about = |v: &Value, what: &str| -> Result<_, String> {
            Ok((size(&v["size"]).ok_or_else(|| bad(&format!("{what}: no size")))?, camera(v).map_err(|e| bad(&format!("{what}: {e}")))?))
        };
        let (size, depth) = about(&v["depth"], "depth")?;
        let (picture, color) = if v["color"].is_null() { (size, depth.clone()) } else { about(&v["color"], "color")? };
        let unit = v["depth"]["unit_mm"].as_f64().filter(|u| (1e-3..=10.0).contains(u)).ok_or_else(|| bad("depth: no unit_mm"))?;
        let reach = match &v["depth"]["reach_mm"] {
            Value::Null => RANGE[1],
            v => v.as_f64().filter(|r| (100.0..=6500.0).contains(r)).ok_or_else(|| bad("depth: reach_mm is not from 100 to 6500"))?,
        };
        let list = v["frames"].as_array().filter(|f| !f.is_empty()).ok_or_else(|| bad("no frames"))?;
        let mut frames: Vec<Taken> = Vec::with_capacity(list.len());
        for (i, f) in list.iter().enumerate() {
            let bad = |what: &str| bad(&format!("frame {i}: {what}"));
            let ms = f["ms"].as_f64().filter(|t| (0.0..=1e9).contains(t)).ok_or_else(|| bad("no time in ms"))?;
            let color = if f["color"].is_null() || v["color"].is_null() { None } else { Some(inside(dir, &f["color"]).ok_or_else(|| bad("color is no file in this folder"))?) };
            frames.push(Taken { at: Duration::from_secs_f64(ms / 1000.0), depth: inside(dir, &f["depth"]).ok_or_else(|| bad("depth is no file in this folder"))?, color });
        }
        if !frames.is_sorted_by_key(|f| f.at) {
            return Err(bad("the frames are not in the order of their times"));
        }
        let device = v["device"].as_str().unwrap_or("recording").into();
        Ok(Stream { device, size, picture, unit, reach, fit: Fit::new(size, &depth, picture, &color), frames })
    }

    fn read(&self, taken: &Taken) -> Result<(Vec<u16>, Option<Vec<u8>>), String> {
        let depth = self.fit.depth(&grey(&taken.depth, self.size)?, self.unit);
        Ok((depth, taken.color.as_ref().map(|file| picture(file, self.picture).map(|rgb| self.fit.color(&rgb))).transpose()?))
    }
}

/// A PNG file with 16 bits of grey.
fn grey(file: &Path, size: (usize, usize)) -> Result<Vec<u16>, String> {
    let bad = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    let mut reader = png::Decoder::new(BufReader::new(File::open(file).map_err(|e| bad(&e))?)).read_info().map_err(|e| bad(&e))?;
    let about = reader.info();
    if (about.width as usize, about.height as usize) != size || (about.color_type, about.bit_depth) != (png::ColorType::Grayscale, png::BitDepth::Sixteen) {
        return Err(bad(&format!("not a picture of {} x {} with 16 bits of grey", size.0, size.1)));
    }
    let mut data = vec![0; size.0 * size.1 * 2];
    reader.next_frame(&mut data).map_err(|e| bad(&e))?;
    Ok(data.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect())
}

/// A colour picture with 3 bytes per pixel.
fn picture(file: &Path, size: (usize, usize)) -> Result<Vec<u8>, String> {
    let bad = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    let other = || bad(&format!("not a colour picture of {} x {}", size.0, size.1));
    let all = 3 * size.0 * size.1;
    if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
        let mut reader = png::Decoder::new(BufReader::new(File::open(file).map_err(|e| bad(&e))?)).read_info().map_err(|e| bad(&e))?;
        let about = reader.info();
        if (about.width as usize, about.height as usize) != size || (about.color_type, about.bit_depth) != (png::ColorType::Rgb, png::BitDepth::Eight) {
            return Err(other());
        }
        let mut data = vec![0; all];
        reader.next_frame(&mut data).map_err(|e| bad(&e))?;
        return Ok(data);
    }
    let options = DecoderOptions::default().set_max_width(size.0).set_max_height(size.1);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(std::fs::read(file).map_err(|e| bad(&e))?), options);
    let data = decoder.decode().map_err(|e| bad(&e))?;
    if decoder.dimensions() != Some(size) || data.len() != all { Err(other()) } else { Ok(data) }
}

/// Why playing has to end now: for the reason in it, or because Stop was pressed.
fn ends(shared: &Shared) -> Option<Option<Said>> {
    let s = shared.lock();
    if !s.wanted || live::quitting() {
        return Some(None);
    }
    s.unwatched().then(|| Some(Said::look(UNWATCHED)))
}

impl Source for Stream {
    fn makes_depth(&self) -> bool {
        true
    }

    fn name(&mut self) -> String {
        self.device.clone()
    }

    fn play(&mut self, shared: &Shared) -> Option<Said> {
        shared.update(|s| s.phase = "on");
        let (session, began) = (shared.lock().session, Instant::now());
        let engine = format!("the camera itself ({})", self.device);
        shared.update(|s| s.engine = engine);
        for (i, taken) in self.frames.iter().enumerate() {
            let (depth, color) = match self.read(taken) {
                Ok(read) => read,
                Err(e) => return Some(Said::bad(e)),
            };
            loop {
                if let Some(why) = ends(shared) {
                    return why;
                }
                let early = taken.at.saturating_sub(began.elapsed() + self.frames[0].at);
                let state = shared.lock();
                if early.is_zero() && state.ready.is_none() {
                    break;
                }
                drop(shared.wait(state, early.clamp(Duration::from_millis(1), Duration::from_millis(50))));
            }
            let id = i as u32 + 1;
            if let Some(rgb) = color.filter(|_| shared.lock().color) {
                joiner::keep_picture(shared, id, &rgb);
                shared.show(COLOR, id, PICTURE, rgb, Value::Null);
            }
            let ready = Ready { id, at: None, lens: self.fit.lens, camera: self.fit.camera.clone(), depth };
            shared.update(|s| {
                // A scan that is only open keeps what it was made with.
                if s.joining.on || s.joining.frames == 0 {
                    s.joining.reach = self.reach;
                }
                s.ready = Some((session, ready));
            });
        }
        let (last, until) = (self.frames.len() as u32, Instant::now() + LAST);
        // The view may still hold the last frame from playing this before; `times` began anew.
        let shown = || { let s = shared.lock(); s.views[DEPTH].frame == last && !s.views[DEPTH].times.is_empty() };
        while !shown() && Instant::now() < until {
            if let Some(why) = ends(shared) {
                return why;
            }
            drop(shared.wait(shared.lock(), Duration::from_millis(50)));
        }
        // What went wrong meanwhile is more important.
        shared.lock().message.is_none().then(|| Said::good("The recording has ended."))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::depth::{self, Live};
    use crate::gpu::Card;
    use crate::scan::tests::{photograph, place, LENS};

    /// A folder that goes with the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("einstar-stream-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        fn write(&self, name: &str, size: (usize, usize), grey: &[u16]) {
            let mut png = png::Encoder::new(File::create(self.0.join(name)).unwrap(), size.0 as u32, size.1 as u32);
            (png.set_color(png::ColorType::Grayscale), png.set_depth(png::BitDepth::Sixteen));
            let bytes: Vec<u8> = grey.iter().flat_map(|v| v.to_be_bytes()).collect();
            png.write_header().unwrap().write_image_data(&bytes).unwrap();
        }

        fn list(&self, v: &Value) {
            std::fs::write(self.0.join(LIST), v.to_string()).unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _unused = std::fs::remove_dir_all(&self.0);
        }
    }

    fn small() -> Value {
        json!({
            "version": 1, "depth": { "size": [32, 16], "lens": [20.0, 20.0, 15.5, 7.5], "unit_mm": 0.5, "reach_mm": 800, "rotation": [1, 0, 0, 0, 1, 0, 0, 0, 1] },
            "frames": [{ "ms": 0, "depth": "a.png" }],
        })
    }

    #[test]
    fn a_wrong_list_is_refused() {
        let folder = Folder::new("wrong");
        folder.write("a.png", (32, 16), &[1000; 32 * 16]);
        folder.list(&small());
        let stream = Stream::open(&folder.0).unwrap();
        let (depth, color) = stream.read(&stream.frames[0]).unwrap();
        assert!(color.is_none() && depth.iter().filter(|z| **z > 0).all(|z| *z == 5000));
        assert_eq!(depth.iter().filter(|z| **z > 0).count(), 32 * 16);
        for (at, wrong) in [
            ("/version", json!(2)),
            ("/depth/size", json!([0, 16])),
            ("/depth/lens", json!([20.0, 20.0])),
            ("/depth/unit_mm", json!(0)),
            ("/depth/reach_mm", json!(9000)),
            ("/frames", json!([])),
            ("/depth/rotation", json!([1, 0, 0, 0, 1, 0, 0, 0, -1])),
            ("/frames/0/depth", json!("COM1")),
            ("/frames/0/depth", json!("com1.png")),
            ("/frames/0/depth", json!("../a.png")),
            ("/frames/0/depth", json!("C:/a.png")),
            ("/frames/0/depth", json!("//server/share/a.png")),
            ("/frames", json!([{ "ms": 5, "depth": "a.png" }, { "ms": 1, "depth": "a.png" }])),
        ] {
            let mut list = small();
            *list.pointer_mut(at).unwrap() = wrong.clone();
            folder.list(&list);
            assert!(Stream::open(&folder.0).is_err(), "{at} {wrong}");
        }
        // The pictures have to be what the list says.
        let mut list = small();
        list["depth"]["size"] = json!([16, 32]);
        folder.list(&list);
        let stream = Stream::open(&folder.0).unwrap();
        assert!(stream.read(&stream.frames[0]).is_err());
    }

    #[test]
    fn a_recording_becomes_a_scan() {
        const FRAMES: u32 = 12;
        let folder = Folder::new("scan");
        for i in 0..FRAMES {
            folder.write(&format!("{i}.png"), Live::SIZE, &photograph(&place(2.0 * f64::from(i)), true, i));
        }
        folder.list(&json!({
            "version": 1, "device": "nothing real",
            "depth": { "size": [Live::SIZE.0, Live::SIZE.1], "lens": [LENS[0], LENS[0], LENS[1], LENS[2]], "unit_mm": 0.1, "reach_mm": 1500 },
            "frames": (0..FRAMES).map(|i| json!({ "ms": 33 * i, "depth": format!("{i}.png") })).collect::<Vec<_>>(),
        }));
        let card = Card::open().unwrap();
        let shared = Arc::new(Shared::new());
        {
            let mut s = shared.lock();
            (s.scanner, s.viewer_seen) = (true, Some(Instant::now() + Duration::from_secs(3600)));
            (s.joining.spacing, s.joining.next_spacing) = (1.0, 1.0);
            s.scan();
            assert!(s.wanted && s.joining.on);
        }
        let (build, work) = std::sync::mpsc::sync_channel(1);
        let (other, scans) = (shared.clone(), folder.0.join("scans"));
        let building = std::thread::spawn({ let shared = shared.clone(); move || joiner::build_loop(&shared, &work) });
        let joining = std::thread::spawn(move || joiner::depth_loop(&other, None, Ok(card), scans, build));
        let mut stream = Stream::open(&folder.0).unwrap();
        assert_eq!(stream.play(&shared).as_deref(), Some("The recording has ended."));
        {
            let s = shared.lock();
            assert_eq!((s.joining.frames, s.joining.problem.as_ref()), (FRAMES as usize, None));
            assert_eq!(s.views[DEPTH].geometry["f"], json!(LENS[0]));
            assert_eq!((s.joining.range, s.joining.used()), (RANGE, [0.0, 1500.0]));
            assert!(s.engine.contains("nothing real"));
        }
        shared.update(|s| s.quit = true);
        joining.join().unwrap();
        building.join().unwrap();
        // Saved as every scan is, so that it opens like any other.
        let saved = std::fs::read_dir(folder.0.join("scans")).unwrap().filter_map(|e| crate::frames::Recording::open(&e.unwrap().path()).ok()).next().unwrap();
        assert_eq!(saved.len(), FRAMES as usize);
        assert_eq!(depth::Live::SIZE, saved.read(0).unwrap().size);
    }
}
