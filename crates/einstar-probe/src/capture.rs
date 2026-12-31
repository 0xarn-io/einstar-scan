//! Frame capture: lights and trigger on, save a few frames, everything off again.
//!
//! Only volatile settings are changed (exposure, gain, lights, trigger). Exposure,
//! gain and trigger period are put back afterwards; lights and trigger are turned off.
//! Stream reads are only queued while the trigger runs: when they wait without images
//! arriving, this unit (firmware V2.10, WinUSB) answers commands seconds late.
//! Values and stream layout follow libeinstar's docs/PROTOCOL.md and stream.cpp.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::time::{Duration, Instant};

use nusb::transfer::{Buffer, Bulk, BulkOrInterrupt, In};
use nusb::{Endpoint, Interface};
use serde_json::{json, Value};

use crate::live;
use crate::{q, Decode, Link, Query, GROUP_CAMERA, GROUP_SYSTEM};

pub const EP_STREAM_IN: u8 = 0x83;
const TRANSFER_SIZE: usize = 0xA400;
const QUEUE_DEPTH: usize = 64;
const HEADER: usize = 0x20;
pub const WIDTH: usize = 1280;
pub const HEIGHT: usize = 1024;
const FRAME_SIZE: usize = WIDTH * HEIGHT;
const TIME_LIMIT: Duration = Duration::from_secs(10);

const GET_TRIGGER: Query = q("trigger_counts", GROUP_CAMERA, 0x40, 10, false, Decode::Uint);
const GET_EXPOSURE: Query = q("exposure", GROUP_CAMERA, 0x22, 16, true, Decode::Uint);
const GET_GAIN: Query = q("gain", GROUP_CAMERA, 0x26, 16, true, Decode::Uint);
const GET_PERIOD: Query = q("trigger_period", GROUP_CAMERA, 0x48, 50, false, Decode::Uint);

const GET_LASER: Query = q("laser_brightness", GROUP_CAMERA, 0x67, 50, false, Decode::Uint);
const GET_STROBE: Query = q("strobe_brightness", GROUP_CAMERA, 0x6f, 50, false, Decode::Uint);

const SET_EXPOSURE: Query = q("set_exposure", GROUP_CAMERA, 0x23, 16, true, Decode::Hex(0));
const SET_GAIN: Query = q("set_gain", GROUP_CAMERA, 0x27, 16, true, Decode::Hex(0));
const SET_TRIGGER: Query = q("set_trigger_counts", GROUP_CAMERA, 0x41, 10, false, Decode::Hex(0));
const SET_PERIOD: Query = q("set_trigger_period", GROUP_CAMERA, 0x49, 50, false, Decode::Hex(0));
const SET_LASER: Query = q("set_laser", GROUP_CAMERA, 0x68, 50, false, Decode::Hex(0));
const SET_STROBE: Query = q("set_strobe", GROUP_CAMERA, 0x70, 50, false, Decode::Hex(0));
const SET_SIGNAL: Query = q("set_signal", GROUP_CAMERA, 0x62, 16, false, Decode::Hex(0));
/// Also tells which buttons were pressed since it was last asked.
const GET_STATUS: Query = q("status", GROUP_SYSTEM, 0x07, 50, false, Decode::Hex(7));

pub struct Frame {
    pub camera: u8,
    pub id: u32,
    timestamp: u64,
    pub data: Vec<u8>,
}

impl Frame {
    /// One that did not come from the scanner just now.
    pub fn new(camera: u8, id: u32, data: Vec<u8>) -> Self {
        Frame { camera, id, timestamp: 0, data }
    }
}

#[derive(Default)]
struct Assembler {
    buf: Vec<u8>,
    timestamp: u64,
    broken: usize,
    last_id: Option<u32>,
}

impl Assembler {
    /// Feeds one USB transfer; returns a frame when its last transfer completes it.
    fn push(&mut self, t: &[u8]) -> Option<Frame> {
        if t.len() <= HEADER {
            return None;
        }
        if self.buf.is_empty() {
            self.timestamp = u64::from_be_bytes(t[0x10..0x18].try_into().unwrap());
        }
        self.buf.extend_from_slice(&t[HEADER..]);
        let last = t[0x08] == 1;
        if !last && self.buf.len() < FRAME_SIZE {
            return None;
        }
        let data = std::mem::take(&mut self.buf);
        if !last || data.len() != FRAME_SIZE {
            self.broken += 1;
            return None;
        }
        let camera = match (t[0x02] >> 3) & 7 {
            1 => 0,
            2 => 1,
            4 => 2,
            _ => {
                self.broken += 1;
                return None;
            }
        };
        // The scanner counts frames up to 255 and starts again; keep counting instead.
        let sent = u32::from_be_bytes(t[0x0c..0x10].try_into().unwrap());
        let id = match self.last_id {
            Some(last) => last.wrapping_add_signed(i32::from((sent as u8).wrapping_sub(last as u8) as i8)),
            None => sent,
        };
        self.last_id = Some(id);
        Some(Frame { camera, id, timestamp: self.timestamp, data })
    }
}

pub fn write_png(path: &Path, w: usize, h: usize, color: png::ColorType, data: &[u8]) -> Result<(), String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = File::create(path).map_err(|e| err(&e))?;
    let mut enc = png::Encoder::new(BufWriter::new(file), w as u32, h as u32);
    enc.set_color(color);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| err(&e))?;
    writer.write_image_data(data).map_err(|e| err(&e))
}

/// Half-size RGB preview: each 2x2 Bayer cell (B G / G R) becomes one pixel.
pub fn bayer_preview(raw: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(FRAME_SIZE / 4 * 3);
    for y in (0..HEIGHT).step_by(2) {
        for x in (0..WIDTH).step_by(2) {
            let i = y * WIDTH + x;
            let green = (raw[i + 1] as u16 + raw[i + WIDTH] as u16) / 2;
            rgb.extend([raw[i + WIDTH + 1], green as u8, raw[i]]);
        }
    }
    rgb
}

/// The colour camera's picture, half size and the right way up: it is mounted upside down.
pub fn upright_color(raw: &[u8]) -> Vec<u8> {
    bayer_preview(raw).chunks_exact(3).rev().flatten().copied().collect()
}

/// What the colour camera reports where there is no light.
pub const DARK: f32 = 12.0;

/// Makes white look white and dark areas visible. The balance was measured on a white
/// object under the scanner's own light.
pub fn balance(rgb: &mut [u8]) {
    let curve = [1.87f32, 1.0, 1.73].map(|gain| {
        let curve: [u8; 256] = std::array::from_fn(|v| (((v as f32 - DARK).max(0.0) * gain / (255.0 - DARK)).min(1.0).sqrt() * 255.0) as u8);
        curve
    });
    for pixel in rgb.chunks_exact_mut(3) {
        (0..3).for_each(|k| pixel[k] = curve[k][usize::from(pixel[k])]);
    }
}

fn save(frame: &Frame, dir: &Path) -> Result<Value, String> {
    let role = ["ir0", "ir1", "color"][frame.camera as usize];
    let name = format!("frame_{:06}_{role}.png", frame.id);
    write_png(&dir.join(&name), WIDTH, HEIGHT, png::ColorType::Grayscale, &frame.data)?;
    let mut v = json!({ "file": name });
    if frame.camera == 2 {
        let preview = format!("frame_{:06}_{role}_preview.png", frame.id);
        write_png(&dir.join(&preview), WIDTH / 2, HEIGHT / 2, png::ColorType::Rgb, &bayer_preview(&frame.data))?;
        v["preview"] = json!(preview);
    }
    let sum: u64 = frame.data.iter().map(|&b| b as u64).sum();
    let saturated = frame.data.iter().filter(|&&b| b >= 250).count();
    v["camera"] = json!(frame.camera);
    v["frame_id"] = json!(frame.id);
    v["timestamp"] = json!(frame.timestamp);
    v["mean"] = json!((sum as f64 / FRAME_SIZE as f64 * 10.0).round() / 10.0);
    v["max"] = json!(frame.data.iter().max());
    v["saturated_percent"] = json!((saturated as f64 / FRAME_SIZE as f64 * 1000.0).round() / 10.0);
    Ok(v)
}

fn get<T: BulkOrInterrupt>(link: &mut Link<T>, query: &Query, payload: &[u8]) -> Result<u32, String> {
    let reply = link.transact(query, payload).map_err(|e| format!("{}: {e}", query.name))?;
    let len = reply.get(8).copied().unwrap_or(0) as usize;
    match reply.get(9..9 + len) {
        Some(v) if (1..=4).contains(&len) => Ok(v.iter().fold(0, |n, &b| n << 8 | b as u32)),
        _ => Err(format!("{}: unexpected reply length", query.name)),
    }
}

fn set<T: BulkOrInterrupt>(link: &mut Link<T>, query: &Query, payload: &[u8]) -> Result<(), String> {
    link.transact(query, payload).map(|_| ()).map_err(|e| format!("{}: {e}", query.name))
}

fn set_camera<T: BulkOrInterrupt>(link: &mut Link<T>, cam: u8, exposure: u32, gain: u16) -> Result<(), String> {
    let mask = 1u8 << cam;
    let e = exposure.to_be_bytes();
    let g = gain.to_be_bytes();
    // Attempt both, so a failed exposure cannot leave the gain unrestored.
    let exposed = set(link, &SET_EXPOSURE, &[mask, e[0], e[1], e[2], e[3]]);
    set(link, &SET_GAIN, &[mask, g[0], g[1]]).and(exposed)
}

/// Buttons and signal are extras that must not hold up the images for long.
const BRIEFLY: Duration = Duration::from_millis(150);

/// What the light on top of the scanner can show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Signal {
    Red = 0,
    Green = 1,
    Blue = 2,
}

pub fn set_signal<T: BulkOrInterrupt>(link: &mut Link<T>, signal: Signal) -> Result<(), String> {
    link.attempt(&SET_SIGNAL, &[signal as u8, 1], BRIEFLY).map(|_| ()).map_err(|e| format!("{}: {e}", SET_SIGNAL.name))
}

/// How each of the three buttons was pressed since the last call: 0 not at all, 1 once,
/// 2 twice, 3 for long.
pub fn buttons<T: BulkOrInterrupt>(link: &mut Link<T>) -> Result<[u8; 3], String> {
    let reply = link.attempt(&GET_STATUS, &[], BRIEFLY).map_err(|e| format!("{}: {e}", GET_STATUS.name))?;
    reply.get(9..12).map(|b| [b[0], b[1], b[2]]).ok_or_else(|| "status: reply too short".into())
}

/// Switches the white light and the colour camera together. Works while streaming.
pub fn set_color<T: BulkOrInterrupt>(link: &mut Link<T>, on: bool) -> Result<(), String> {
    let level = if on { 300u16 } else { 0 }.to_be_bytes();
    set(link, &SET_STROBE, &[1, level[0], level[1]])?;
    // Images per cycle: colour in the high half of the byte, infrared in the low half.
    set(link, &SET_TRIGGER, &[if on { 0x11 } else { 0x01 }])
}

pub fn start<T: BulkOrInterrupt>(link: &mut Link<T>, ir_exposure: u32, color: bool) -> Result<(), String> {
    set_camera(link, 0, ir_exposure, 105)?;
    set_camera(link, 1, ir_exposure, 105)?;
    set_camera(link, 2, 5000, 180)?;
    // Infrared floodlight off: it only lowers the contrast of the projected dots.
    set(link, &SET_STROBE, &[0, 0, 0])?;
    set(link, &SET_LASER, &[100])?; // speckle projector, percent
    set(link, &SET_PERIOD, &200_000u32.to_be_bytes())?;
    set_color(link, color)?;
    set(link, &SET_PERIOD, &90_000u32.to_be_bytes())
}

/// Lights for the calibration board: the infrared floodlight and the white one instead of the
/// projected dots, with the values Shining3D's program uses for it.
pub fn start_board<T: BulkOrInterrupt>(link: &mut Link<T>) -> Result<(), String> {
    set_camera(link, 0, BOARD_EXPOSURE, 400)?;
    set_camera(link, 1, BOARD_EXPOSURE, 400)?;
    set_camera(link, 2, 1000, 180)?;
    set(link, &SET_LASER, &[0])?;
    let level = 1000u16.to_be_bytes();
    set(link, &SET_STROBE, &[0, level[0], level[1]])?;
    set(link, &SET_PERIOD, &200_000u32.to_be_bytes())?;
    set_color(link, true)?;
    set(link, &SET_PERIOD, &90_000u32.to_be_bytes())
}

pub const BOARD_EXPOSURE: u32 = 1500;

/// How bright the dots are in an infrared image, judged by 32x32 patches: a patch's
/// level is the one only 5% of its pixels exceed.
#[derive(Clone, Copy, Debug)]
struct DotLevel {
    /// The sixth brightest patch, so that a small white object counts in a dark view
    /// and a glint does not.
    bright: u8,
    /// The level the brightest 15% of patches reach.
    broad: u8,
}

fn dot_level(data: &[u8]) -> DotLevel {
    const PATCH: usize = 32;
    let mut levels = Vec::with_capacity(WIDTH * HEIGHT / PATCH / PATCH);
    for top in (0..HEIGHT).step_by(PATCH) {
        for left in (0..WIDTH).step_by(PATCH) {
            let mut histogram = [0u16; 256];
            for y in top..top + PATCH {
                data[y * WIDTH + left..][..PATCH].iter().for_each(|&v| histogram[v as usize] += 1);
            }
            let mut above = 0;
            let level = (0..256).rev().find(|&v| {
                above += histogram[v] as usize;
                above * 20 >= PATCH * PATCH
            });
            levels.push(level.unwrap_or(0) as u8);
        }
    }
    levels.sort_unstable_by(|a, b| b.cmp(a));
    DotLevel { bright: levels[5], broad: levels[levels.len() * 15 / 100] }
}

/// Next infrared exposure to try, or `None` if it is good already. The brightest
/// patches should be just below clipping, unless that leaves most of the view too dark:
/// then something is reflecting the projector, and is allowed to clip.
/// Sensor response is linear above a dark level of 14. `wish` is how much brighter than
/// that someone wants it.
fn next_exposure(level: DotLevel, exposure: u32, wish: f64) -> Option<u32> {
    let aim = |target: f64| 14.0 + (target - 14.0) * wish;
    let reach = |[from, target, to]: [f64; 3], level: u8| {
        let level = f64::from(level);
        if (from..=to).contains(&level) { 1.0 } else { (target - 14.0) / (level - 14.0).max(4.0) }
    };
    // Wishing for more light alone does not make the brightest patches clip; the dark rest
    // of the view may ask for it.
    let bright = if level.bright >= 250 { 0.5 } else { reach([aim(160.0).min(200.0), aim(190.0).min(220.0), aim(220.0).min(240.0)], level.bright) };
    let broad = reach([aim(50.0), aim(60.0), aim(75.0)], level.broad);
    let next = (f64::from(exposure) * bright.max(broad)).round().clamp(100.0, 8000.0) as u32;
    (next != exposure).then_some(next)
}

/// Follows the scene's brightness from the infrared frames as they arrive.
pub struct AutoExposure {
    pub exposure: u32,
    pub changes: Vec<u32>,
    levels: [Option<(u32, DotLevel)>; 2],
    /// Frames up to this id may still have the previous exposure.
    settled_after: u32,
    /// The latest frame there was.
    seen: u32,
    /// How much brighter than usual the images should be; see `want`.
    wish: f64,
}

impl AutoExposure {
    pub fn new(exposure: u32) -> Self {
        AutoExposure { exposure, changes: vec![exposure], levels: [None; 2], settled_after: 0, seen: 0, wish: 1.0 }
    }

    /// Makes the images `wish` times as bright as usual: at once, so that it shows, and then
    /// around that. Where everything is bright already there is a limit, or it would clip.
    /// Returns the new exposure if there is one.
    pub fn want(&mut self, wish: f64) -> Option<u32> {
        if wish == self.wish {
            return None;
        }
        let mut times = wish / self.wish;
        self.wish = wish;
        if let [Some((_, a)), Some((_, b))] = self.levels {
            let most = |aim: f64, level: u8| (aim - 14.0) / (f64::from(level) - 14.0).max(4.0);
            let room = most(235.0, a.bright.max(b.bright)).max(most(14.0 + 61.0 * wish, a.broad.max(b.broad)));
            times = times.min(room.max(1.0));
        }
        let next = (f64::from(self.exposure) * times).round().clamp(100.0, 8000.0) as u32;
        (next != self.exposure).then(|| self.change(next))
    }

    fn change(&mut self, next: u32) -> u32 {
        // Until new ones come, the levels are what they should become.
        let times = f64::from(next) / f64::from(self.exposure);
        let scaled = |v: u8| (14.0 + (f64::from(v) - 14.0) * times).clamp(0.0, 255.0) as u8;
        for (_, level) in self.levels.iter_mut().flatten() {
            *level = DotLevel { bright: scaled(level.bright), broad: scaled(level.broad) };
        }
        self.settled_after = self.seen + 2;
        self.exposure = next;
        self.changes.push(next);
        next
    }

    pub fn update(&mut self, f: &Frame) -> Option<u32> {
        self.seen = f.id;
        if f.camera > 1 || f.id <= self.settled_after {
            return None;
        }
        self.levels[f.camera as usize] = Some((f.id, dot_level(&f.data)));
        let [Some(a), Some(b)] = self.levels else { return None };
        if a.0 != b.0 {
            return None;
        }
        let level = DotLevel { bright: a.1.bright.max(b.1.bright), broad: a.1.broad.max(b.1.broad) };
        let next = next_exposure(level, self.exposure, self.wish)?;
        Some(self.change(next))
    }
}

/// Attempts every step even if one fails, so a single error cannot leave the lights on.
fn stop<T: BulkOrInterrupt>(link: &mut Link<T>, cameras: &[(u32, u32)], period: u32) -> Vec<String> {
    let mut results = vec![
        set(link, &SET_TRIGGER, &[0]),
        set(link, &SET_LASER, &[0]),
        set(link, &SET_STROBE, &[0, 0, 0]),
        set(link, &SET_STROBE, &[1, 0, 0]),
        set(link, &SET_PERIOD, &period.to_be_bytes()),
    ];
    for (cam, &(exposure, gain)) in cameras.iter().enumerate() {
        results.push(set_camera(link, cam as u8, exposure, gain as u16));
    }
    results.into_iter().filter_map(Result::err).collect()
}

/// Reads the stream until `on` returns false. `on` is called after every transfer or
/// timeout, with the frame it completed if any, and may send commands. No transfer is
/// left queued afterwards, so commands can be sent again.
pub fn pump(stream: &mut Endpoint<Bulk, In>, mut on: impl FnMut(Option<Frame>) -> bool) -> Value {
    for _ in 0..QUEUE_DEPTH {
        stream.submit(Buffer::new(TRANSFER_SIZE));
    }
    let mut assembler = Assembler::default();
    let (mut transfers, mut errors) = (0usize, 0usize);
    let started = Instant::now();
    loop {
        let mut frame = None;
        if let Some(done) = stream.wait_next_complete(Duration::from_millis(200)) {
            if done.status.is_ok() {
                transfers += 1;
                frame = assembler.push(&done.buffer);
            } else {
                errors += 1;
                if errors > QUEUE_DEPTH {
                    break;
                }
            }
            stream.submit(done.buffer);
        }
        if !on(frame) {
            break;
        }
    }
    stream.cancel_all();
    while stream.pending() > 0 && stream.wait_next_complete(Duration::from_secs(1)).is_some() {}
    json!({
        "seconds": (started.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        "transfers": transfers,
        "transfer_errors": errors,
        "incomplete_frames": assembler.broken,
    })
}

/// Reads `wanted` frames per camera after dropping the first `skip`.
/// `watch` sees every frame as it arrives and may send commands.
fn collect(
    stream: &mut Endpoint<Bulk, In>,
    wanted: usize,
    skip: usize,
    mut watch: impl FnMut(&Frame),
) -> (Vec<Frame>, Value) {
    let mut frames: Vec<Frame> = Vec::new();
    let mut seen = [0usize; 3];
    let started = Instant::now();
    let mut stats = pump(stream, |frame| {
        if let Some(f) = frame {
            watch(&f);
            let n = &mut seen[f.camera as usize];
            *n += 1;
            if *n > skip && *n <= wanted + skip {
                frames.push(f);
            }
        }
        !live::quitting() && started.elapsed() < TIME_LIMIT && seen.iter().any(|&n| n < wanted + skip)
    });
    stats["frames_per_camera"] = json!(seen);
    (frames, stats)
}

/// Sets the exposure of both infrared cameras; returns what went wrong.
pub fn set_ir_exposure<T: BulkOrInterrupt>(link: &mut Link<T>, exposure: u32) -> Vec<String> {
    let e = exposure.to_be_bytes();
    [1, 2].iter().filter_map(|&mask| set(link, &SET_EXPOSURE, &[mask, e[0], e[1], e[2], e[3]]).err()).collect()
}

/// The settings a capture changes, to be put back afterwards.
pub struct Before {
    /// Exposure and gain of each camera.
    cameras: Vec<(u32, u32)>,
    period: u32,
}

impl Before {
    pub fn read<T: BulkOrInterrupt>(link: &mut Link<T>) -> Result<Self, String> {
        if get(link, &GET_TRIGGER, &[])? != 0 {
            // An earlier run was cut short: its settings are still active, so use the
            // values this scanner has after power-up.
            return Ok(Before { cameras: vec![(5000, 500); 3], period: 66_666 });
        }
        let period = get(link, &GET_PERIOD, &[])?;
        let mut cameras = Vec::new();
        for cam in 0..3u8 {
            let mask = [1u8 << cam];
            cameras.push((get(link, &GET_EXPOSURE, &mask)?, get(link, &GET_GAIN, &mask)?));
        }
        Ok(Before { cameras, period })
    }

    /// Everything off and restored, tried up to three times. Returns the errors of the
    /// last try and whether the lights read back as off.
    pub fn restore<T: BulkOrInterrupt>(&self, link: &mut Link<T>) -> (Vec<String>, bool) {
        let mut errors = Vec::new();
        let mut lights_off = false;
        for _ in 0..3 {
            errors = stop(link, &self.cameras, self.period);
            lights_off = [(&GET_STROBE, &[0u8][..]), (&GET_STROBE, &[1]), (&GET_LASER, &[])]
                .iter()
                .all(|(query, payload)| get(link, query, payload) == Ok(0));
            if lights_off && errors.is_empty() {
                break;
            }
        }
        (errors, lights_off)
    }
}

pub fn run<T: BulkOrInterrupt>(link: &mut Link<T>, iface: &Interface, dir: &Path, wanted: usize, ir_exposure: Option<u32>) -> Result<Value, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let before = Before::read(link)?;
    let mut stream = iface.endpoint::<Bulk, In>(EP_STREAM_IN).map_err(|e| format!("endpoint 83: {e}"))?;

    live::catch_exit();
    let mut auto = AutoExposure::new(ir_exposure.unwrap_or(2000));
    let mut exposure_errors = Vec::new();
    let started = start(link, auto.exposure, true);
    // The first frame after starting is overexposed; with automatic exposure, allow a
    // few more for it to settle, and keep following the scene while recording.
    let skip = if ir_exposure.is_some() { 2 } else { 10 };
    let collected = started.is_ok().then(|| {
        collect(&mut stream, wanted, skip, |frame| {
            if ir_exposure.is_some() {
                return;
            }
            if let Some(next) = auto.update(frame) {
                exposure_errors.extend(set_ir_exposure(link, next));
            }
        })
    });
    let (stop_errors, lights_off) = before.restore(link);

    if live::quitting() {
        live::finished();
        return Err(format!("stopped; lights off: {lights_off}"));
    }

    let mut v = json!({
        "ir_exposures_us": auto.changes,
        "exposure_errors": exposure_errors,
        "directory": dir.display().to_string(),
        "stop_errors": stop_errors,
        "lights_off": lights_off,
    });
    if let Err(e) = started {
        v["error"] = json!(e);
    }
    if let Some((frames, stats)) = collected {
        v["stream"] = stats;
        v["frames"] = frames.iter().map(|f| save(f, dir)).collect::<Result<Vec<_>, _>>()?.into();
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transfers(camera_field: u8, id: u32) -> Vec<Vec<u8>> {
        let image: Vec<u8> = (0..FRAME_SIZE).map(|i| (i % 251) as u8).collect();
        let chunks: Vec<&[u8]> = image.chunks(TRANSFER_SIZE - HEADER).collect();
        let count = chunks.len();
        chunks
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut t = vec![0u8; HEADER];
                t[0x02] = camera_field << 3;
                t[0x08] = (i + 1 == count) as u8;
                t[0x0c..0x10].copy_from_slice(&id.to_be_bytes());
                t.extend_from_slice(c);
                t
            })
            .collect()
    }

    #[test]
    fn assembles_a_frame() {
        let mut a = Assembler::default();
        let done: Vec<Frame> = transfers(4, 7).iter().filter_map(|t| a.push(t)).collect();
        assert_eq!(done.len(), 1);
        assert_eq!((done[0].camera, done[0].id), (2, 7));
        assert!(done[0].data.iter().enumerate().all(|(i, &b)| b == (i % 251) as u8));
    }

    #[test]
    fn keeps_counting_when_frame_numbers_start_again() {
        let mut a = Assembler::default();
        let sent = [(1, 254), (2, 254), (4, 255), (1, 255), (2, 255), (4, 0), (1, 0), (2, 0), (1, 1)];
        let ids: Vec<u32> = sent.iter().flat_map(|&(c, id)| transfers(c, id)).filter_map(|t| a.push(&t)).map(|f| f.id).collect();
        assert_eq!(ids, [254, 254, 255, 255, 255, 256, 256, 256, 257]);
    }

    /// Dots on a dark desk with a small object `times` as bright.
    fn scene(camera: u8, id: u32, exposure: u32, times: f64) -> Frame {
        let data = (0..FRAME_SIZE)
            .map(|i| {
                let (x, y) = (i % WIDTH, i / WIDTH);
                let dot = if x % 6 < 2 && y % 6 < 2 { 1.0 } else { 0.3 };
                let white = if (600..760).contains(&x) && (400..600).contains(&y) { times } else { 1.0 };
                (14.0 + f64::from(exposure) * 0.04 * dot * white).min(255.0) as u8
            })
            .collect();
        Frame { camera, id, timestamp: 0, data }
    }

    #[test]
    fn exposure_follows_a_small_white_object() {
        for start in [200, 2000, 8000] {
            let mut auto = AutoExposure::new(start);
            for id in 1..=10 {
                for camera in 0..2 {
                    auto.update(&scene(camera, id, auto.exposure, 4.0));
                }
            }
            let level = dot_level(&scene(0, 0, auto.exposure, 4.0).data).bright;
            assert!((160..=220).contains(&level), "from {start}: {:?}, level {level}", auto.changes);
        }
    }

    #[test]
    fn exposure_follows_what_is_wanted_and_settles() {
        let mut auto = AutoExposure::new(2000);
        let mut id = 0;
        let mut found = Vec::new();
        for brightness in [0, 1, 2, 3, 2, 1, 0, -1, -2, -3] {
            auto.want(live::wish(brightness));
            for _ in 0..12 {
                id += 1;
                for camera in 0..2 {
                    auto.update(&scene(camera, id, auto.exposure, 4.0));
                }
            }
            id += 1;
            assert!((0..2).all(|camera| auto.update(&scene(camera, id, auto.exposure, 4.0)).is_none()), "{brightness}: {:?}", auto.changes);
            found.push(auto.exposure);
        }
        // Every step shows.
        assert!(found[..4].windows(2).all(|w| w[1] * 10 > w[0] * 11), "{found:?}");
        assert!(found[3..].windows(2).all(|w| w[1] * 11 < w[0] * 10), "{found:?}");
    }

    /// The camera shows a new exposure two frames late, and someone presses twice quickly.
    #[test]
    fn quick_presses_on_a_bright_view_do_not_swing() {
        // White covers everything.
        let white = |camera, id, exposure: u32| scene(camera, id, exposure * 4, 1.0);
        let mut auto = AutoExposure::new(1000);
        let mut used = [1000; 3];
        for id in 1..60 {
            match id {
                20 | 21 | 24 => auto.want(live::wish([1, 2, 3][usize::min(id as usize - 20, 2)])),
                _ => None,
            };
            used = [auto.exposure, used[0], used[1]];
            for camera in 0..2 {
                auto.update(&white(camera, id, used[2]));
            }
            let level = dot_level(&white(0, id, auto.exposure).data).bright;
            assert!(id < 20 || (155..250).contains(&level), "frame {id}: level {level}, {:?}", auto.changes);
        }
        let before = auto.changes.iter().rposition(|&e| e < auto.exposure).unwrap();
        assert!(auto.changes[before..].is_sorted(), "{:?}", auto.changes);
    }

    /// A reflection 50 times as bright as the desk must not leave the desk dark.
    #[test]
    fn exposure_ignores_a_strong_reflection() {
        for start in [200, 2000, 8000] {
            let mut auto = AutoExposure::new(start);
            for id in 1..=20 {
                for camera in 0..2 {
                    auto.update(&scene(camera, id, auto.exposure, 50.0));
                }
            }
            let level = dot_level(&scene(0, 0, auto.exposure, 50.0).data).broad;
            assert!((50..=75).contains(&level), "from {start}: {:?}, level {level}", auto.changes);
            assert!(auto.changes.len() < 8, "does not settle: {:?}", auto.changes);
        }
    }

    #[test]
    fn recovers_after_a_lost_transfer() {
        let mut a = Assembler::default();
        let mut damaged = transfers(1, 1);
        damaged.remove(3);
        assert!(damaged.iter().all(|t| a.push(t).is_none()));
        assert_eq!(a.broken, 1);
        assert_eq!(transfers(1, 2).iter().filter_map(|t| a.push(t)).count(), 1);
    }
}
