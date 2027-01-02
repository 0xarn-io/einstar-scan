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

use nusb::transfer::{Buffer, Bulk, In};
use nusb::{Endpoint, Interface};
use serde_json::{json, Value};

use crate::live;
use crate::wire::Wire;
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
    /// When all of it was here. None for what was not taken just now.
    pub at: Option<Instant>,
    /// Taken before the scanner had the last order that changes the infrared light: exposure, gain,
    /// projector or floodlight. Never so over a cable, where a picture is here before the next order
    /// goes out. Over a slow way it must say so, or its brightness is taken for the new one's. Other
    /// orders do not count: the buttons are asked for all the time.
    pub old: bool,
    pub data: Vec<u8>,
}

impl Frame {
    /// One that did not come from the scanner just now.
    pub fn new(camera: u8, id: u32, data: Vec<u8>) -> Self {
        Frame { camera, id, timestamp: 0, at: None, old: false, data }
    }
}

#[derive(Default)]
pub struct Assembler {
    buf: Vec<u8>,
    timestamp: u64,
    broken: usize,
    last_id: Option<u32>,
}

impl Assembler {
    /// Feeds one USB transfer; returns a frame when its last transfer completes it.
    pub fn push(&mut self, t: &[u8]) -> Option<Frame> {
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
        Some(Frame { camera, id, timestamp: self.timestamp, at: Some(Instant::now()), old: false, data })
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

fn get<T: Wire>(link: &mut Link<T>, query: &Query, payload: &[u8]) -> Result<u32, String> {
    let reply = link.transact(query, payload).map_err(|e| format!("{}: {e}", query.name))?;
    let len = reply.get(8).copied().unwrap_or(0) as usize;
    match reply.get(9..9 + len) {
        Some(v) if (1..=4).contains(&len) => Ok(v.iter().fold(0, |n, &b| n << 8 | b as u32)),
        _ => Err(format!("{}: unexpected reply length", query.name)),
    }
}

fn set<T: Wire>(link: &mut Link<T>, query: &Query, payload: &[u8]) -> Result<(), String> {
    link.transact(query, payload).map(|_| ()).map_err(|e| format!("{}: {e}", query.name))
}

fn set_camera<T: Wire>(link: &mut Link<T>, cam: u8, exposure: u32, gain: u16) -> Result<(), String> {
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

pub fn set_signal<T: Wire>(link: &mut Link<T>, signal: Signal) -> Result<(), String> {
    link.attempt(&SET_SIGNAL, &[signal as u8, 1], BRIEFLY).map(|_| ()).map_err(|e| format!("{}: {e}", SET_SIGNAL.name))
}

/// How each of the three buttons was pressed since the last call: 0 not at all, 1 once,
/// 2 twice, 3 for long.
pub fn buttons<T: Wire>(link: &mut Link<T>) -> Result<[u8; 3], String> {
    let reply = link.attempt(&GET_STATUS, &[], BRIEFLY).map_err(|e| format!("{}: {e}", GET_STATUS.name))?;
    reply.get(9..12).map(|b| [b[0], b[1], b[2]]).ok_or_else(|| "status: reply too short".into())
}

/// Switches the white light and the colour camera together. Works while streaming.
pub fn set_color<T: Wire>(link: &mut Link<T>, on: bool) -> Result<(), String> {
    let level = if on { 300u16 } else { 0 }.to_be_bytes();
    set(link, &SET_STROBE, &[1, level[0], level[1]])?;
    // Images per cycle: colour in the high half of the byte, infrared in the low half.
    set(link, &SET_TRIGGER, &[if on { 0x11 } else { 0x01 }])
}

/// Adds the infrared floodlight to the projected dots, in which stickers and tags are easier to
/// find, or takes it away. Works while streaming. The dots have hardly more than on and off: at 15
/// percent they still give nine tenths of their light, and depth is as good.
pub fn set_floodlight<T: Wire>(link: &mut Link<T>, on: bool) -> Result<(), String> {
    let level = if on { 1000u16 } else { 0 }.to_be_bytes();
    // What gets darker goes first.
    if on {
        set(link, &SET_LASER, &[15])?;
        set(link, &SET_STROBE, &[0, level[0], level[1]])
    } else {
        set(link, &SET_STROBE, &[0, level[0], level[1]])?;
        set(link, &SET_LASER, &[100])
    }
}

/// Time between two images in microseconds: as fast as it goes, and with the scanner lying
/// around, when the lights shall flash less.
const PERIOD: u32 = 90_000;
const SLOW: u32 = 200_000;

/// Takes fewer images, or as many as usual again. Works while streaming.
pub fn set_slow<T: Wire>(link: &mut Link<T>, slow: bool) -> Result<(), String> {
    set(link, &SET_PERIOD, &if slow { SLOW } else { PERIOD }.to_be_bytes())
}

pub fn start<T: Wire>(link: &mut Link<T>, ir_exposure: u32, color: bool) -> Result<(), String> {
    set_camera(link, 0, ir_exposure, 105)?;
    set_camera(link, 1, ir_exposure, 105)?;
    set_camera(link, 2, 5000, 180)?;
    // Infrared floodlight off: it only lowers the contrast of the projected dots.
    set(link, &SET_STROBE, &[0, 0, 0])?;
    set(link, &SET_LASER, &[100])?; // speckle projector, percent
    set_slow(link, true)?;
    set_color(link, color)?;
    set_slow(link, false)
}

/// Lights for the calibration board: the infrared floodlight and the white one instead of the
/// projected dots, with the values Shining3D's program uses for it.
pub fn start_board<T: Wire>(link: &mut Link<T>) -> Result<(), String> {
    set_camera(link, 0, BOARD_EXPOSURE, 400)?;
    set_camera(link, 1, BOARD_EXPOSURE, 400)?;
    set_camera(link, 2, 1000, 180)?;
    set(link, &SET_LASER, &[0])?;
    let level = 1000u16.to_be_bytes();
    set(link, &SET_STROBE, &[0, level[0], level[1]])?;
    set_slow(link, true)?;
    set_color(link, true)?;
    set_slow(link, false)
}

pub const BOARD_EXPOSURE: u32 = 1500;

/// How much above black a 32x32 patch of an infrared image is, at the dots and between them:
/// the level only 5% of its pixels exceed, and the one half of them do.
type Patch = [f32; 2];

/// What an image shows without any light.
const BLACK: f32 = 14.0;
/// Below this a patch is as good as black, and its level is mere noise.
const NOISE: f32 = 2.0;
/// Above the first a patch begins to be washed out, and above the second it is all white. That
/// the dots themselves clip does no harm.
const WASHED: [f32; 2] = [176.0, 236.0];
/// From here on, in microseconds, a moving hand blurs the dots.
const BLURS: f32 = 2000.0;
/// So much more of the image has to become useful for twice the exposure beyond that.
const BLUR: f32 = 0.05;
/// So much more of the image has to become useful for any change, as each costs a few frames.
const WORTH: f32 = 0.01;
/// So much less it is worth for half the exposure below that: nothing is gained by it, and dots
/// too faint to be seen may be there.
const SHORT: f32 = 0.02;
/// After so many frames all white is tried with less light again, about five seconds.
const AGAIN: u32 = 60;
/// So much of the image may be washed out when someone wishes for more light.
const WASTE: f32 = 0.1;
/// With so much more or less of the image white, it is another view.
const SWING: f32 = 0.05;

/// With `fine` the levels lie between whole numbers, as faint dots stand out by less than one.
fn patches(data: &[u8], fine: bool) -> Vec<Patch> {
    const PATCH: usize = 32;
    let mut found = Vec::with_capacity(WIDTH * HEIGHT / PATCH / PATCH);
    for top in (0..HEIGHT).step_by(PATCH) {
        for left in (0..WIDTH).step_by(PATCH) {
            let mut histogram = [0u16; 256];
            for y in top..top + PATCH {
                data[y * WIDTH + left..][..PATCH].iter().for_each(|&v| histogram[v as usize] += 1);
            }
            let brightest = |parts: usize| {
                let mut above = 0;
                let level = (0..256).rev().find(|&v| {
                    above += histogram[v] as usize;
                    above * parts >= PATCH * PATCH
                });
                let level = level.unwrap_or(0);
                let share = if fine {
                    let there = histogram[level] as usize;
                    0.5 - ((PATCH * PATCH / parts + there) as f32 - above as f32) / there.max(1) as f32
                } else {
                    0.0
                };
                level as f32 + share - BLACK
            };
            found.push([brightest(20), brightest(2)]);
        }
    }
    found
}

/// Set to 1, it makes the exposure go by how far the dots stand out from what lies between them, and
/// not by how bright they are: a lamp, daylight or the floodlight then counts for nothing.
pub const BY_DOTS: &str = "EINSTAR_EXPOSURE_DOTS";

/// How far the dots of a patch stand out from what lies between them, without what noise adds to
/// that. Measured: noise squared is 0.7, and 0.034 more for every level above black. The brightest 5%
/// of mere noise lie 1.64 times as far up, give or take a little: twice as far is never noise.
fn standing_out([dots, between]: Patch) -> f32 {
    let noise = 4.0 * (0.7 + 0.034 * between.max(0.0));
    ((dots - between).powi(2) - noise).max(0.0).sqrt()
}

/// The share of a patch that gives depth, had it `times` as much light. Measured with one view
/// at six exposures: a little light is enough, and more does not help. With `by_dots` only the
/// light of the dots counts. Measured on four views with four kinds of other light, the same
/// share gives depth then whatever else shines.
fn useful([dots, between]: Patch, times: f32, by_dots: bool) -> f32 {
    const GIVES: [[f32; 2]; 4] = [[2.0, 0.0], [5.0, 0.55], [12.0, 0.87], [40.0, 1.0]];
    /// Where nothing else shines, dots stand out by this share of their light, or somewhat more.
    const OUT: f32 = 0.35;
    let light = match by_dots {
        // All white shows no dots, but there may be some.
        true if between >= WASHED[1] => dots,
        true => standing_out([dots, between]) / OUT,
        false => dots,
    };
    if light < if by_dots { 0.5 / OUT } else { NOISE } {
        return 0.0;
    }
    let light = light * times;
    let gives = match GIVES.iter().position(|g| light < g[0]) {
        Some(0) => 0.0,
        Some(i) => {
            let ([a, low], [b, high]) = (GIVES[i - 1], GIVES[i]);
            low + (high - low) * (light - a) / (b - a)
        }
        None => 1.0,
    };
    // White is brighter than it shows, nobody knows by how much: try half the light at once.
    let between = if by_dots && between >= WASHED[1] { between * 1.4 } else { between };
    let washed = (between * times - WASHED[0]) / (WASHED[1] - WASHED[0]);
    gives * (1.0 - 2.0 * washed.clamp(0.0, 1.0))
}

/// Next infrared exposure to try, or `None` if it is good already: the one with which most of
/// the image gives depth. Something shiny may clip then, and need not leave the rest dark.
/// Sensor response is linear. `wish` is how much brighter than that someone wants it.
fn next_exposure(levels: &[Patch], exposure: u32, wish: f64, vain: bool, by_dots: bool) -> Option<u32> {
    // Black all over says only that it is too dark, and not by how much.
    let seen = levels.iter().filter(|p| p[0] >= NOISE).count();
    if (seen as f32) < levels.len() as f32 * WORTH && f64::from(exposure) < f64::from(BLURS) * wish * 0.94 {
        return Some((f64::from(BLURS) * wish).clamp(100.0, 8000.0) as u32);
    }
    // What it would be without the wish.
    let (now, wish) = (exposure as f32, wish as f32);
    let usual = now / wish;
    let worth = |times: f32| {
        let all: f32 = levels.iter().filter(|p| !vain || p[1] < WASHED[1]).map(|&p| useful(p, times / wish, by_dots)).sum();
        let longer = (usual * times / BLURS).log2();
        let cost = if by_dots { (-SHORT * longer).max(BLUR * longer) } else { BLUR * longer.max(0.0) };
        all / levels.len().max(1) as f32 - cost
    };
    let (mut best, mut most) = (1.0, worth(1.0) + WORTH);
    for times in (-8..=8).map(|i| 2f32.powf(i as f32 / 4.0)).filter(|t| (100.0..=8000.0).contains(&(usual * t))) {
        let worth = worth(times);
        if worth > most {
            (best, most) = (times, worth);
        }
    }
    // White that is there for good must not hold back the rest.
    let hidden = |p: &&Patch| by_dots && vain && p[1] >= WASHED[1];
    let limit = room(&levels.iter().filter(|p| !hidden(p)).copied().collect::<Vec<_>>());
    let next = (now * best).min(now * limit.max(best / wish)).round().clamp(100.0, 8000.0);
    // Smaller steps are not worth it.
    (!(0.94..=1.06).contains(&(next / now))).then_some(next as u32)
}

/// How many times the light there may be before too much is washed out.
fn room(levels: &[Patch]) -> f32 {
    let mut between: Vec<f32> = levels.iter().map(|p| p[1].max(1.0)).collect();
    let last = between.len().saturating_sub(1);
    let few = (between.len() as f32 * WASTE) as usize;
    match between.is_empty() {
        true => f32::INFINITY,
        false => WASHED[0] / *between.select_nth_unstable_by(last - few, f32::total_cmp).1,
    }
}

/// Follows the scene's brightness from the infrared frames as they arrive.
pub struct AutoExposure {
    pub exposure: u32,
    pub changes: Vec<u32>,
    levels: [Option<(u32, Vec<Patch>)>; 2],
    /// Frames up to this id may still have the previous exposure.
    settled_after: u32,
    /// The latest frame there was.
    seen: u32,
    /// How much brighter than usual the images should be; see `want`.
    wish: f64,
    /// The last change was to less light.
    less: bool,
    /// Less light did not help what is white, however bright that is really. This share of
    /// the image was white then; while it stays about so, it is not tried again, or the
    /// exposure would swing for ever.
    vain: Option<f32>,
    /// The frame that showed it.
    vain_since: u32,
    /// See `BY_DOTS`.
    by_dots: bool,
    floodlit: bool,
}

impl AutoExposure {
    pub fn new(exposure: u32) -> Self {
        Self::going_by(exposure, std::env::var(BY_DOTS).is_ok_and(|v| v == "1"))
    }

    fn going_by(exposure: u32, by_dots: bool) -> Self {
        AutoExposure { exposure, changes: vec![exposure], levels: [None, None], settled_after: 0, seen: 0, wish: 1.0, less: false, vain: None, vain_since: 0, by_dots, floodlit: false }
    }

    /// The floodlight was just switched. What was seen before says nothing about the new light: the
    /// exposure stays until images with that are in.
    pub fn floodlit(&mut self, on: bool) {
        if on != self.floodlit {
            (self.floodlit, self.levels, self.less, self.vain) = (on, [None, None], false, None);
            self.settled_after = self.seen + 2;
        }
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
        self.less = false;
        // White that did not go away does not with this either, and another search costs many frames.
        self.vain = self.vain.filter(|_| self.by_dots);
        if let [Some((_, a)), Some((_, b))] = &self.levels {
            let room = |levels: &[Patch]| room(&levels.iter().filter(|p| self.vain.is_none() || p[1] < WASHED[1]).copied().collect::<Vec<_>>());
            times = times.min(f64::from(room(a).min(room(b)).max(1.0)));
        }
        let next = (f64::from(self.exposure) * times).round().clamp(100.0, 8000.0) as u32;
        (next != self.exposure).then(|| self.change(next))
    }

    fn change(&mut self, next: u32) -> u32 {
        // Until new ones come, the levels are what they should become.
        let times = next as f32 / self.exposure as f32;
        for (_, levels) in self.levels.iter_mut().flatten() {
            levels.iter_mut().flatten().for_each(|v| *v *= times);
        }
        self.settled_after = self.seen + 2;
        self.exposure = next;
        self.changes.push(next);
        next
    }

    pub fn update(&mut self, f: &Frame) -> Option<u32> {
        self.seen = f.id;
        if f.old {
            self.settled_after = f.id + 2;
        }
        if f.camera > 1 || f.id <= self.settled_after {
            return None;
        }
        self.levels[f.camera as usize] = Some((f.id, patches(&f.data, self.by_dots)));
        let [Some(a), Some(b)] = &self.levels else { return None };
        if a.0 != b.0 {
            return None;
        }
        let levels = [&a.1[..], &b.1[..]].concat();
        let white = levels.iter().filter(|p| p[1] >= WASHED[1]).count() as f32 / levels.len() as f32;
        // Not known yet right after going back to more light.
        if self.vain.is_some_and(f32::is_nan) {
            (self.vain, self.vain_since) = (Some(white), f.id);
        }
        let waited = f.id.saturating_sub(self.vain_since);
        self.vain = self.vain.filter(|v| {
            // A window moves as the hand does: each search for it leaves the rest dark for a second.
            let swing = if self.by_dots { SWING.max(v.min(1.0 - v) / 2.0) } else { SWING };
            // Where all is white there is nothing to lose: now and then less light may help after all.
            (white - v).abs() < swing && !(self.by_dots && white > 0.9 && waited > AGAIN)
        });
        let next = next_exposure(&levels, self.exposure, self.wish, self.vain.is_some(), self.by_dots)?;
        let less = next < self.exposure;
        if !less && (self.less || self.vain.is_some()) {
            self.vain = Some(f32::NAN);
        }
        self.less = less;
        Some(self.change(next))
    }
}

/// Attempts every step even if one fails, so a single error cannot leave the lights on.
fn stop<T: Wire>(link: &mut Link<T>, cameras: &[(u32, u32)], period: u32) -> Vec<String> {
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
pub fn set_ir_exposure<T: Wire>(link: &mut Link<T>, exposure: u32) -> Vec<String> {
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
    pub fn read<T: Wire>(link: &mut Link<T>) -> Result<Self, String> {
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
    pub fn restore<T: Wire>(&self, link: &mut Link<T>) -> (Vec<String>, bool) {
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

pub fn run<T: Wire>(link: &mut Link<T>, iface: &Interface, dir: &Path, wanted: usize, ir_exposure: Option<u32>) -> Result<Value, String> {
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
        Frame { camera, id, timestamp: 0, at: None, old: false, data }
    }

    /// How useful the desk and the object of `scene` are on average.
    fn use_of(exposure: u32, times: f64) -> [f32; 2] {
        let all = patches(&scene(0, 0, exposure, times).data, false);
        // Patches that are all desk, and all object.
        [all[0], all[14 * WIDTH / 32 + 20]].map(|p| useful(p, 1.0, false))
    }

    #[test]
    fn exposure_suits_a_white_object_and_the_dark_desk_under_it() {
        [false, true].into_iter().for_each(exposure_suits_a_white_object_and_the_dark_desk_under_it_by);
    }

    fn exposure_suits_a_white_object_and_the_dark_desk_under_it_by(by_dots: bool) {
        for start in [200, 2000, 8000] {
            let mut auto = AutoExposure::going_by(start, by_dots);
            for id in 1..=20 {
                for camera in 0..2 {
                    auto.update(&scene(camera, id, auto.exposure, 4.0));
                }
            }
            let found = use_of(auto.exposure, 4.0);
            assert!(found.iter().all(|u| *u > 0.85), "from {start}: {:?}, {found:?}", auto.changes);
            assert!(auto.changes.len() < 6, "does not settle: {:?}", auto.changes);
        }
    }

    /// Pictures that were on their way for long must not be judged as if they had the new exposure.
    #[test]
    fn exposure_goes_the_same_way_when_pictures_come_late() {
        let changes = |late: u32, told: bool| {
            let mut auto = AutoExposure::going_by(200, false);
            // The newest picture there was when the scanner got an order; it shows two pictures later.
            let mut orders = vec![(0, 200)];
            for newest in 1..=40u32 {
                let Some(id) = newest.checked_sub(late).filter(|id| *id > 0) else { continue };
                let exposure = orders.iter().rev().find(|(at, _)| *at == 0 || id > at + 2).unwrap().1;
                let old = told && id <= orders.last().unwrap().0;
                for camera in 0..2 {
                    if let Some(next) = auto.update(&Frame { old, ..scene(camera, id, exposure, 4.0) }) {
                        orders.push((newest, next));
                    }
                }
            }
            auto.changes
        };
        let cable = changes(0, true);
        assert!(cable.len() > 1);
        assert_eq!(changes(6, true), cable);
        assert_ne!(changes(6, false), cable, "this test would not notice");
    }

    /// Where more light gives nothing, a moving hand should not blur the dots.
    #[test]
    fn exposure_stays_short_when_there_is_nothing_to_gain() {
        [false, true].into_iter().for_each(exposure_stays_short_when_there_is_nothing_to_gain_by);
    }

    fn exposure_stays_short_when_there_is_nothing_to_gain_by(by_dots: bool) {
        let bright = vec![[200.0, 60.0]; 100];
        assert_eq!(next_exposure(&bright, 2000, 1.0, false, by_dots), None);
        assert!(next_exposure(&bright, 8000, 1.0, false, by_dots).is_some_and(|e| (1900..=2100).contains(&e)));
        // A black view says nothing about how much would help, but it must not stay dark.
        assert_eq!(next_exposure(&vec![[1.0, 0.0]; 100], 2000, 1.0, false, by_dots), None);
        assert_eq!(next_exposure(&vec![[1.0, 0.0]; 100], 300, 1.0, false, by_dots), Some(2000));
        // All white: less, and at once.
        assert!(next_exposure(&vec![[241.0, 241.0]; 100], 4000, 1.0, false, by_dots).is_some_and(|e| e < 3000));
    }

    #[test]
    fn exposure_follows_what_is_wanted_and_settles() {
        [false, true].into_iter().for_each(exposure_follows_what_is_wanted_and_settles_by);
    }

    fn exposure_follows_what_is_wanted_and_settles_by(by_dots: bool) {
        let mut auto = AutoExposure::going_by(2000, by_dots);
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
        [false, true].into_iter().for_each(quick_presses_on_a_bright_view_do_not_swing_by);
    }

    fn quick_presses_on_a_bright_view_do_not_swing_by(by_dots: bool) {
        // White covers everything.
        let white = |camera, id, exposure: u32| scene(camera, id, exposure * 4, 1.0);
        let mut auto = AutoExposure::going_by(1000, by_dots);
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
            let found = useful(patches(&white(0, id, auto.exposure).data, false)[0], 1.0, false);
            assert!(id < 20 || found > 0.9, "frame {id}: {found}, {:?}", auto.changes);
        }
        let before = auto.changes.iter().rposition(|&e| e < auto.exposure).unwrap();
        assert!(auto.changes[before..].is_sorted(), "{:?}", auto.changes);
    }

    /// A reflection 50 times as bright as the desk must not leave the desk dark.
    #[test]
    fn exposure_ignores_a_strong_reflection() {
        [false, true].into_iter().for_each(exposure_ignores_a_strong_reflection_by);
    }

    fn exposure_ignores_a_strong_reflection_by(by_dots: bool) {
        for start in [200, 2000, 8000] {
            let mut auto = AutoExposure::going_by(start, by_dots);
            for id in 1..=20 {
                for camera in 0..2 {
                    auto.update(&scene(camera, id, auto.exposure, 50.0));
                }
            }
            let [desk, _] = use_of(auto.exposure, 50.0);
            assert!(desk > 0.85, "from {start}: {:?}, {desk}", auto.changes);
            assert!(auto.changes.len() < 8, "does not settle: {:?}", auto.changes);
        }
    }

    /// Shiny metal before a dark desk: less light does not help it, and more is needed for the
    /// desk.
    #[test]
    fn exposure_does_not_swing_between_a_shiny_thing_and_a_dark_desk() {
        [false, true].into_iter().for_each(exposure_does_not_swing_between_a_shiny_thing_and_a_dark_desk_by);
    }

    fn exposure_does_not_swing_between_a_shiny_thing_and_a_dark_desk_by(by_dots: bool) {
        for (share, times) in [(4, 50.0), (6, 50.0), (10, 50.0), (10, 300.0), (16, 300.0), (30, 300.0)] {
            for start in [300, 1000, 2000, 8000] {
                let mut auto = AutoExposure::going_by(start, by_dots);
                // The camera shows a new exposure two frames late.
                let mut used = [start; 3];
                for id in 1..=60 {
                    for camera in 0..2 {
                        let mut f = scene(camera, id, used[0], 1.0);
                        let rows = HEIGHT * share / 100 / 32 * 32 + 32;
                        f.data[..rows * WIDTH].copy_from_slice(&scene(camera, id, (f64::from(used[0]) * times) as u32, 1.0).data[..rows * WIDTH]);
                        auto.update(&f);
                    }
                    used = [used[1], used[2], auto.exposure];
                    if id == 40 {
                        auto.changes.push(0);
                    }
                }
                assert!(auto.changes.last() == Some(&0) && auto.changes.len() < 14, "{share} % {times} times as bright, from {start}: {:?}", auto.changes);
            }
        }
    }

    /// Faint dots, `dots` times as bright as usual, other light `sun` a microsecond, and `window` of the rows washed white.
    fn lit(camera: u8, id: u32, exposure: u32, dots: f64, sun: f64, window: usize) -> Frame {
        let data = (0..FRAME_SIZE)
            .map(|i| {
                let (x, y) = (i % WIDTH, i / WIDTH);
                let dot = if x % 6 < 2 && y % 6 < 2 { 0.005 } else { 0.0015 };
                let sun = if y < window { 0.8 } else { sun };
                // Noise that repeats, so that nothing depends on luck: eight numbers from 0 to 15 added.
                let mixed = (i as u32 ^ 0x5bd1_e995).wrapping_mul(2_654_435_761);
                let mixed = (mixed ^ mixed >> 15).wrapping_mul(2_246_822_519);
                let mixed = mixed ^ mixed >> 13;
                let noise = ((0..8).map(|k| mixed >> (4 * k) & 15).sum::<u32>() as f64 - 60.0) / 13.04;
                let light = f64::from(exposure) * (dot * dots + sun);
                (14.5 + light + (0.7 + 0.034 * light).sqrt() * noise).clamp(0.0, 255.0) as u8
            })
            .collect();
        Frame { camera, id, timestamp: 0, at: None, old: false, data }
    }

    /// Where it ends, from `start`.
    fn settled(start: u32, by_dots: bool, dots: f64, sun: f64, window: usize) -> u32 {
        let mut auto = AutoExposure::going_by(start, by_dots);
        let mut used = [start; 3];
        for id in 1..=60 {
            (0..2).for_each(|camera| _ = auto.update(&lit(camera, id, used[0], dots, sun, window)));
            used = [used[1], used[2], auto.exposure];
            if id == 45 {
                auto.changes.push(0);
            }
        }
        assert_eq!(auto.changes.last(), Some(&0), "does not settle from {start}: {:?}", auto.changes);
        auto.exposure
    }

    /// Daylight and a window are bright, but give no depth: the dots need their time all the same.
    #[test]
    fn other_light_does_not_starve_the_dots() {
        for start in [300, 2000, 8000] {
            let [alone, day, window] = [(0.0, 0), (0.02, 0), (0.005, 320)].map(|(sun, rows)| settled(start, true, 1.0, sun, rows));
            let near = |e: u32| e * 10 > alone * 6 && e * 6 < alone * 10;
            assert!((2000..6000).contains(&alone) && near(day) && near(window), "from {start}: {alone}, by day {day}, window {window}");
        }
        // Without it a window leaves them in the dark.
        assert!(settled(2000, false, 1.0, 0.005, 320) < 1000);
        // What washes the dots out is still too much.
        assert!(settled(8000, true, 1.0, 0.15, 0) < 2000);
        // A lit wall without dots has nothing to gain from more light, and must not be taken for dots.
        for sun in [0.005, 0.025, 0.05] {
            assert!((1800..2200).contains(&settled(2000, true, 0.0, sun, 0)), "lit by {sun}");
        }
    }

    /// A window that the hand moves into the view and out again: the rest must not stay dark for long.
    #[test]
    fn a_window_passing_by_leaves_the_dots_their_light() {
        let dark = |by_dots| {
            let mut auto = AutoExposure::going_by(2000, by_dots);
            let mut used = [2000; 3];
            (1..=90usize).filter(|&id| {
                let window = 32 * (id.min(90 - id) / 4);
                (0..2).for_each(|camera| _ = auto.update(&lit(camera, id as u32, used[0], 1.0, 0.005, window)));
                used = [used[1], used[2], auto.exposure];
                used[0] < 1000
            }).count()
        };
        let [before, now] = [false, true].map(dark);
        assert!(now < 30 && now * 2 < before, "dark for {now} frames of 90, {before} without");
    }

    /// The lamp that made all white is gone, but it is still white: less light shows the dots now.
    #[test]
    fn all_white_is_tried_again() {
        let mut auto = AutoExposure::going_by(2000, true);
        let mut used = [2000; 3];
        for id in 1..=130 {
            let sun = if id < 40 { 5.0 } else { 0.2 };
            (0..2).for_each(|camera| _ = auto.update(&lit(camera, id, used[0], 30.0, sun, 0)));
            used = [used[1], used[2], auto.exposure];
            if id == 39 {
                assert!(auto.exposure > 1500, "nothing helped: {:?}", auto.changes);
            }
        }
        assert!((200..1100).contains(&auto.exposure), "{:?}", auto.changes);
    }

    #[test]
    fn switching_the_floodlight_waits_for_images_with_it() {
        let mut auto = AutoExposure::going_by(1000, true);
        let see = |auto: &mut AutoExposure, id, sun| (0..2).filter_map(|camera| auto.update(&lit(camera, id, auto.exposure, 1.0, sun, 0))).count();
        (1..=30).for_each(|id| _ = see(&mut auto, id, 0.0));
        let before = auto.exposure;
        auto.floodlit(true);
        // Black and white ones that were on their way count for nothing.
        assert_eq!(see(&mut auto, 31, 9.0) + see(&mut auto, 32, 9.0), 0);
        assert_eq!(auto.exposure, before);
        auto.floodlit(true);
        assert!(see(&mut auto, 33, 9.0) > 0, "the same again is no switch");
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
