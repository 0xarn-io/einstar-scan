//! Depth from an infrared pair: rectify, match, triangulate. Offline over a capture
//! directory, or frame by frame for the live view (`Live`).
//!
//! Matching is semi-global (8 paths) on 9x7 census transforms at half resolution.
//! Results are in the rectified left infrared camera frame, in millimetres.

use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::ops::Range;
use std::path::Path;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::{matmul, mul, relative, transpose, Calibration, Camera, Mat3, Vec3};
use crate::capture::{write_png, HEIGHT, WIDTH};
use crate::gpu::{self, Card, Gpu};
use crate::planes::{self, cross, normalize};

const SCALE: f64 = 0.5;
const W: usize = 720;
const H: usize = 576;
const MIN_DEPTH: f64 = 150.0;
const MAX_DEPTH: f64 = 3000.0;
/// The live view covers the scanner's working range only, for speed.
const LIVE_MIN_DEPTH: f64 = 180.0;
const LIVE_MAX_DEPTH: f64 = 1000.0;
/// Frames used to estimate the camera shift at the start of a live session.
const LIVE_TILT_FRAMES: usize = 5;
/// How far the cameras usually turn towards each other at most, in radians.
pub const USUAL_TILT: f64 = 1.5e-4;
const P1: u8 = 5;
const P2: u8 = 80;
const CENSUS_BITS: u8 = 62;
const MIN_REGION: usize = 150;

/// Why the matching found no depth for a pixel. It is written into the NaN that stands for that, so that
/// keeping it costs nothing. Only the processor does so.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    /// The left camera does not see all around the pixel.
    Unseen,
    /// What fits best lies at the end of the depths looked at.
    AtEnd,
    /// What fits best lies outside of what the right camera sees.
    Outside,
    /// The place in the right picture fits better to another one in the left.
    OneSided,
    /// Something else fits nearly as well.
    Unclear,
    /// The patch around it that hangs together is too small to be trusted.
    Small,
    /// The brightness around it does not fit. Only with `SURE`.
    Unsure,
}

impl Why {
    pub const ALL: [Why; 7] = [Why::Unseen, Why::AtEnd, Why::Outside, Why::OneSided, Why::Unclear, Why::Small, Why::Unsure];

    const fn mark(self) -> f32 {
        f32::from_bits(f32::NAN.to_bits() | self as u32)
    }

    fn of(disparity: f32) -> Option<Why> {
        disparity.is_nan().then(|| Self::ALL[((disparity.to_bits() & 7) as usize).min(Self::ALL.len() - 1)])
    }
}

struct Rectification {
    /// Rotation from each camera into the shared rectified frame.
    left: Mat3,
    right: Mat3,
    f: f64,
    cx_left: f64,
    cx_right: f64,
    cy: f64,
    baseline: f64,
}

impl Rectification {
    /// `tilt` is the right camera's small rotation error, from `fit_tilt`.
    fn new(l: &Camera, r: &Camera, tilt: Vec3) -> Result<Self, String> {
        let (rot, t) = relative(l, r);
        // Right camera centre in the left frame; it must lie towards +x.
        let centre = mul(&transpose(&rot), t.map(|v| -v));
        let baseline = centre.iter().map(|v| v * v).sum::<f64>().sqrt();
        if centre[0] < 0.8 * baseline {
            return Err(format!("unexpected camera arrangement: right camera at {centre:?} mm"));
        }
        let x = normalize(centre);
        // Look along the mean of both optical axes, made perpendicular to the baseline.
        let axis = [rot[2][0], rot[2][1], rot[2][2] + 1.0];
        let y = normalize(cross(axis, x));
        let left = [x, y, cross(x, y)];
        let right = matmul(&rotation(tilt.map(|v| -v)), &matmul(&left, &transpose(&rot)));
        let f = SCALE * (l.fx + l.fy + r.fx + r.fy) / 4.0;
        // Centre each view on its own camera's middle pixel; rows must share cy.
        let middle = |c: &Camera, m: &Mat3| {
            let d = [(WIDTH as f64 / 2.0 - c.cx) / c.fx, (HEIGHT as f64 / 2.0 - c.cy) / c.fy, 1.0];
            let v = mul(m, d);
            (f * v[0] / v[2], f * v[1] / v[2])
        };
        let (a, b) = (middle(l, &left), middle(r, &right));
        Ok(Rectification {
            left,
            right,
            f,
            cx_left: W as f64 / 2.0 - a.0,
            cx_right: W as f64 / 2.0 - b.0,
            cy: H as f64 / 2.0 - (a.1 + b.1) / 2.0,
            baseline,
        })
    }

    /// Disparity (left x minus right x) of a depth.
    fn disparity(&self, z: f64) -> f64 {
        self.f * self.baseline / z + self.cx_left - self.cx_right
    }

    fn depth(&self, d: f64) -> f64 {
        self.f * self.baseline / (d - self.cx_left + self.cx_right)
    }

    /// Where each output pixel comes from in a camera image.
    fn map(&self, cam: &Camera, to_rect: &Mat3, cx: f64) -> Vec<Option<[Tap; 4]>> {
        let back = transpose(to_rect);
        let tap = |u: f64, v: f64| {
            let (x, y) = cam.project(mul(&back, [(u - cx) / self.f, (v - self.cy) / self.f, 1.0]));
            let inside = x >= 0.0 && y >= 0.0 && x < (WIDTH - 1) as f64 && y < (HEIGHT - 1) as f64;
            inside.then(|| Tap {
                at: y as u32 * WIDTH as u32 + x as u32,
                fx: x.fract() as f32,
                fy: y.fract() as f32,
            })
        };
        (0..W * H)
            .map(|i| {
                // Average 2x2 samples, matching the half-size output.
                let (u, v) = ((i % W) as f64, (i / W) as f64);
                Some([tap(u - 0.25, v - 0.25)?, tap(u + 0.25, v - 0.25)?, tap(u - 0.25, v + 0.25)?, tap(u + 0.25, v + 0.25)?])
            })
            .collect()
    }
}

/// How far apart the infrared cameras are, in mm, and how much further right the middle of
/// the right view is in EXStar, in pixels of the full size. There the corners of a view are
/// centred, as OpenCV does it, not its middle as above.
pub fn views(calib: &Calibration) -> Result<[f64; 2], String> {
    let (l, r) = (&calib.ir_left, &calib.ir_right);
    let rect = Rectification::new(l, r, [0.0; 3])?;
    let f = (l.fy + r.fy) / 2.0;
    let middle = |c: &Camera, m: &Mat3| {
        let corners = [[0.0, 0.0], [WIDTH as f64, 0.0], [0.0, HEIGHT as f64], [WIDTH as f64, HEIGHT as f64]];
        let seen = corners.map(|[u, v]| {
            let (mut x, mut y) = ((u - c.cx) / c.fx, (v - c.cy) / c.fy);
            // Takes the distortion out step by step.
            for _ in 0..20 {
                let (a, b) = c.project([x, y, 1.0]);
                (x, y) = (x + (u - a) / c.fx, y + (v - b) / c.fy);
            }
            let way = mul(m, [x, y, 1.0]);
            f * way[0] / way[2]
        });
        seen.iter().sum::<f64>() / 4.0
    };
    Ok([rect.baseline, middle(l, &rect.left) - middle(r, &rect.right)])
}

/// A bilinear sample: the top left pixel and the position within its cell.
#[derive(Clone, Copy)]
struct Tap {
    at: u32,
    fx: f32,
    fy: f32,
}

pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// Fills an image on several threads. Each takes the next few rows when it is done with
/// the last; `fill` gets the number of the first row and the rows.
pub fn in_rows<T: Send>(out: &mut [T], threads: usize, fill: impl Fn(usize, &mut [T]) + Sync) {
    const ROWS: usize = 8;
    if threads <= 1 {
        return out.chunks_mut(ROWS * W).enumerate().for_each(|(i, part)| fill(i * ROWS, part));
    }
    // Starting threads for every image takes longer than much of the work.
    out.par_chunks_mut(ROWS * W).enumerate().for_each(|(i, part)| fill(i * ROWS, part));
}

/// Resamples an image; pixels outside the source are negative.
fn warp(image: &[u8], map: &[Option<[Tap; 4]>], threads: usize) -> Vec<f32> {
    let sample = |t: &Tap| {
        let p = |offset: usize| f32::from(image[t.at as usize + offset]);
        (p(0) * (1.0 - t.fx) + p(1) * t.fx) * (1.0 - t.fy) + (p(WIDTH) * (1.0 - t.fx) + p(WIDTH + 1) * t.fx) * t.fy
    };
    let mut out = vec![-1.0; W * H];
    in_rows(&mut out, threads, |first, rows| {
        for (v, taps) in rows.iter_mut().zip(&map[first * W..]) {
            if let Some(t) = taps {
                *v = t.iter().map(sample).sum::<f32>() / 4.0;
            }
        }
    });
    out
}

/// Everything about a camera pair that stays the same from frame to frame.
struct Matcher {
    rect: Rectification,
    left_map: Vec<Option<[Tap; 4]>>,
    right_map: Vec<Option<[Tap; 4]>>,
    d_min: i32,
    d_count: usize,
    windows: &'static [Window],
}

struct Matched {
    left: Vec<f32>,
    right: Vec<f32>,
    cl: Vec<Option<u64>>,
    cr: Censuses,
    disparity: Vec<f32>,
}

impl Matcher {
    fn new(calib: &Calibration, tilt: Vec3, near: f64, far: f64) -> Result<Self, String> {
        let (l, r) = (&calib.ir_left, &calib.ir_right);
        let rect = Rectification::new(l, r, tilt)?;
        let d_min = rect.disparity(far).floor() as i32;
        Ok(Matcher {
            left_map: rect.map(l, &rect.left, rect.cx_left),
            right_map: rect.map(r, &rect.right, rect.cx_right),
            d_min,
            d_count: (rect.disparity(near).ceil() as i32 - d_min) as usize,
            rect,
            windows: windows(),
        })
    }

    /// The rectified left and right image. `ir0` and `ir1` are raw stream images; ir0 is
    /// the right camera, upside down.
    fn rectify(&self, ir0: &[u8], ir1: &[u8]) -> (Vec<f32>, Vec<f32>) {
        let upright: Vec<u8> = ir0.iter().rev().copied().collect();
        std::thread::scope(|scope| {
            let left = scope.spawn(|| warp(ir1, &self.left_map, cores() / 2));
            let right = warp(&upright, &self.right_map, cores() / 2);
            (left.join().unwrap(), right)
        })
    }

    fn settings(&self) -> gpu::Settings<'static> {
        gpu::Settings {
            size: (W, H),
            // Correcting the camera shift changes the count a little.
            candidates: self.d_count + 16,
            census_bits: CENSUS_BITS,
            p1: P1,
            p2: P2,
            windows: self.windows,
        }
    }

    /// The same as `run`, on the graphics card.
    fn run_on(&self, gpu: &Gpu, left: &[f32], right: &[f32]) -> Result<Vec<f32>, String> {
        let mut disparity = gpu.matched(left, right, self.d_min, self.d_count)?;
        remove_small_regions(&mut disparity);
        let mut disparity = gpu.refined(&disparity, looks() > 1, sure())?;
        keep_creases(&mut disparity);
        Ok(disparity)
    }

    fn run(&self, left: Vec<f32>, right: Vec<f32>, work: &mut [Workspace]) -> Matched {
        let (cl, cr) = std::thread::scope(|scope| {
            let threads = cores() / (self.windows.len() + 1);
            let cr: Vec<_> = self.windows.iter().map(|&window| {
                let right = &right;
                scope.spawn(move || census(right, window, threads))
            }).collect();
            (census(&left, PLAIN, threads), cr.into_iter().map(|c| c.join().unwrap()).collect::<Censuses>())
        });
        let mut disparity = match_strips(&cl, &cr.iter().map(|c| &c[..]).collect::<Vec<_>>(), self.d_min, self.d_count, work);
        remove_small_regions(&mut disparity);
        refine(&left, &right, &mut disparity, looks(), sure());
        Matched { left, right, cl, cr, disparity }
    }
}

/// How the right view is compared with the left one.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    /// Pixels from one column to the next. A surface that falls away sideways looks squeezed in one
    /// view and stretched in the other; each step covers about +-20%.
    pub stretch: f32,
    /// Pixels each row lies further right than the one above. A surface that falls away upwards or
    /// downwards, as the side of a thing that is looked down on, looks sheared.
    pub lean: f32,
}

const PLAIN: Window = Window { stretch: 1.0, lean: 0.0 };

const fn upright(stretch: f32) -> Window {
    Window { stretch, lean: 0.0 }
}

const fn leaning(lean: f32) -> Window {
    Window { stretch: 1.0, lean }
}

/// The first is the plain one. Those that lean are used with `LEAN` only.
const WINDOWS: [Window; 9] = [PLAIN, upright(0.7), upright(1.45), upright(0.5), upright(2.0), leaning(0.7), leaning(-0.7), leaning(1.4), leaning(-1.4)];
const UPRIGHT: usize = 5;

/// 1 also compares with windows that lean, for surfaces that fall away upwards or downwards.
const LEAN: &str = "EINSTAR_DEPTH_LEAN";

fn windows() -> &'static [Window] {
    let lean = std::env::var(LEAN).is_ok_and(|v| v.trim() == "1");
    &WINDOWS[..if lean { WINDOWS.len() } else { UPRIGHT }]
}

/// The right view's census for each window.
type Censuses = Vec<Vec<Option<u64>>>;

/// 9x7 census transform; `None` where the window leaves the image.
fn census(img: &[f32], window: Window, threads: usize) -> Vec<Option<u64>> {
    if window.lean != 0.0 {
        return census_leaning(img, window, threads);
    }
    let stretch = window.stretch;
    let columns: [(isize, f32); 9] = std::array::from_fn(|i| {
        let at = (i as f32 - 4.0) * stretch;
        (at.floor() as isize, at - at.floor())
    });
    // Columns between two pixels also need the pixel after them.
    let next = usize::from(stretch != 1.0);
    let margin = (4.0 * stretch).ceil() as usize + next;
    let mut out = vec![None; W * H];
    in_rows(&mut out, threads, |first, rows| {
        // The window columns of every pixel in these rows and the three around them.
        let from = first.saturating_sub(3);
        let to = (first + rows.len() / W + 3).min(H);
        let mut wide = vec![[-1.0f32; 9]; (to - from) * W];
        for (k, wide) in wide.iter_mut().enumerate().filter(|(k, _)| (margin..W - margin).contains(&(k % W))) {
            *wide = columns.map(|(whole, f)| {
                let k = (from * W + k).wrapping_add_signed(whole);
                if img[k] < 0.0 || img[k + next] < 0.0 { -1.0 } else { img[k] * (1.0 - f) + img[k + next] * f }
            });
        }
        for (i, out) in rows.iter_mut().enumerate() {
            let (x, y) = (i % W, first + i / W);
            if y < 3 || y + 3 >= H || x < margin || x >= W - margin {
                continue;
            }
            let centre = img[y * W + x];
            let window: [&[f32; 9]; 7] = std::array::from_fn(|j| &wide[(y + j - 3 - from) * W + x]);
            if window.iter().any(|row| row.iter().any(|&v| v < 0.0)) {
                continue;
            }
            // The centre itself is always 0.
            *out = Some(window.iter().flat_map(|row| row.iter()).fold(0, |bits, &v| bits << 1 | u64::from(v > centre)));
        }
    });
    out
}

/// The same for a window whose rows lie at different places.
fn census_leaning(img: &[f32], Window { stretch, lean }: Window, threads: usize) -> Vec<Option<u64>> {
    let margin = (4.0 * stretch + 3.0 * lean.abs()).ceil() as usize + 1;
    let places: [[(isize, f32); 9]; 7] = std::array::from_fn(|j| {
        std::array::from_fn(|i| {
            let at = (i as f32 - 4.0) * stretch + (j as f32 - 3.0) * lean;
            ((j as isize - 3) * W as isize + at.floor() as isize, at - at.floor())
        })
    });
    let mut out = vec![None; W * H];
    in_rows(&mut out, threads, |first, rows| {
        for (k, out) in rows.iter_mut().enumerate() {
            let (x, y) = (k % W, first + k / W);
            if y < 3 || y + 3 >= H || x < margin || x >= W - margin {
                continue;
            }
            let at = y * W + x;
            let centre = img[at];
            let (mut bits, mut whole) = (0u64, true);
            for (n, &(step, f)) in places.iter().flatten().enumerate() {
                let k = at.wrapping_add_signed(step);
                let (a, b) = (img[k], img[k + 1]);
                whole &= a >= 0.0 && b >= 0.0;
                bits = bits << 1 | u64::from(n != 31 && a * (1.0 - f) + b * f > centre);
            }
            *out = whole.then_some(bits);
        }
    });
    out
}

/// One step of semi-global aggregation. `prev` has one padding entry on each side.
/// Results are at most CENSUS_BITS + P2, so bytes are enough.
#[inline(always)]
fn step(cost: &[u8], prev: &[u8], prev_min: u8, out: &mut [u8]) -> u8 {
    let n = cost.len();
    let (below, same, above) = (&prev[..n], &prev[1..n + 1], &prev[2..n + 2]);
    let out = &mut out[1..n + 1];
    let jump = prev_min + P2;
    let mut min = u8::MAX;
    for i in 0..n {
        let near = below[i].min(above[i]).saturating_add(P1);
        let v = cost[i] + (same[i].min(near).min(jump) - prev_min);
        out[i] = v;
        min = min.min(v);
    }
    min
}

/// Matches horizontal strips at the same time, one thread each. Strips overlap so that
/// matching near a seam still sees the rows beyond it.
fn match_strips(cl: &[Option<u64>], cr: &[&[Option<u64>]], d_min: i32, d_count: usize, work: &mut [Workspace]) -> Vec<f32> {
    const OVERLAP: usize = 8;
    let mut out = vec![f32::NAN; W * H];
    let rows = H.div_ceil(work.len());
    std::thread::scope(|scope| {
        for ((i, part), work) in out.chunks_mut(rows * W).enumerate().zip(work) {
            scope.spawn(move || {
                let first = i * rows;
                let from = first.saturating_sub(OVERLAP);
                let to = (first + part.len() / W + OVERLAP).min(H);
                let d = match_pair(&cl[from * W..to * W], &cr.iter().map(|c| &c[from * W..to * W]).collect::<Vec<_>>(), d_min, d_count, work);
                part.copy_from_slice(&d[(first - from) * W..][..part.len()]);
            });
        }
    });
    out
}

/// The large buffer of `match_pair`, kept between frames: getting fresh memory is slow.
type Workspace = Vec<u16>;

/// Candidate disparities of left pixel `x` that land inside the right image, and the
/// right pixels they land on. The first candidate lands on the last of those pixels.
#[inline(always)]
fn candidates(x: usize, d_min: i32, n: usize) -> (Range<usize>, Range<usize>) {
    let first = x as i32 - d_min;
    let from = (first - W as i32 + 1).clamp(0, n as i32);
    let to = (first + 1).clamp(from, n as i32);
    if from == to {
        return (0..0, 0..0);
    }
    (from as usize..to as usize, (first - to + 1) as usize..(first - from + 1) as usize)
}

/// Matching cost of every candidate disparity, for one row.
#[inline(always)]
fn row_cost(cl: &[Option<u64>], cr: &[&[Option<u64>]], d_min: i32, n: usize, cost: &mut [u8]) {
    let bits: Vec<_> = cr.iter().map(|cr| cr.iter().map(|r| r.unwrap_or(0)).collect::<Vec<u64>>()).collect();
    let valid: Vec<_> = cr.iter().map(|cr| cr.iter().map(Option::is_some).collect::<Vec<bool>>()).collect();
    for (x, row) in cost.chunks_exact_mut(n).enumerate() {
        let Some(l) = cl[x] else {
            row.fill(CENSUS_BITS / 2);
            continue;
        };
        row.fill(CENSUS_BITS);
        let (at, right) = candidates(x, d_min, n);
        for (bits, valid) in bits.iter().zip(&valid) {
            let pixels = bits[right.clone()].iter().zip(&valid[right.clone()]).rev();
            for (c, (r, ok)) in row[at.clone()].iter_mut().zip(pixels) {
                let differing = (l ^ r).count_ones() as u8;
                *c = if *ok { differing.min(*c) } else { *c };
            }
        }
    }
}

/// Sub-pixel disparity per left pixel, NaN where unmatched. Takes any number of rows.
/// Memory speed is the limit here, so only the sums of the first sweep are stored.
fn match_pair(cl: &[Option<u64>], cr: &[&[Option<u64>]], d_min: i32, d_count: usize, work: &mut Workspace) -> Vec<f32> {
    /// The same code, compiled for processors with AVX2 and with AVX-512 bit counting:
    /// several times faster.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,popcnt")]
    fn fast(cl: &[Option<u64>], cr: &[&[Option<u64>]], d_min: i32, d_count: usize, work: &mut Workspace) -> Vec<f32> {
        match_pair_any(cl, cr, d_min, d_count, work)
    }
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,popcnt,avx512f,avx512bw,avx512vl,avx512vpopcntdq")]
    fn newest(cl: &[Option<u64>], cr: &[&[Option<u64>]], d_min: i32, d_count: usize, work: &mut Workspace) -> Vec<f32> {
        match_pair_any(cl, cr, d_min, d_count, work)
    }
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx512bw") && is_x86_feature_detected!("avx512vl") && is_x86_feature_detected!("avx512vpopcntdq") {
        // SAFETY: the processor has these features, which imply the older ones.
        return unsafe { newest(cl, cr, d_min, d_count, work) };
    }
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("popcnt") {
        // SAFETY: the processor has both features.
        return unsafe { fast(cl, cr, d_min, d_count, work) };
    }
    match_pair_any(cl, cr, d_min, d_count, work)
}

#[inline(always)]
fn match_pair_any(cl: &[Option<u64>], cr: &[&[Option<u64>]], d_min: i32, d_count: usize, work: &mut Workspace) -> Vec<f32> {
    let n = d_count;
    let height = cl.len() / W;
    work.resize(W * height * n, 0);
    let mut cost = vec![0u8; W * n];
    let mut second_sweep = vec![0u16; W * n];
    let mut disparity = vec![f32::NAN; W * height];
    let pad = n + 2;
    const FAR: u8 = u8::MAX;
    for backward in [false, true] {
        // Paths from the previous pixel in the row, and three from the previous row.
        let mut current = vec![vec![FAR; W * pad]; 4];
        let mut previous = current.clone();
        let mut current_min = vec![vec![0u8; W]; 4];
        let mut previous_min = current_min.clone();
        for row in 0..height {
            let y = if backward { height - 1 - row } else { row };
            let (cl, cr) = (&cl[y * W..][..W], cr.iter().map(|c| &c[y * W..][..W]).collect::<Vec<_>>());
            row_cost(cl, &cr, d_min, n, &mut cost);
            let stored = &mut work[y * W * n..][..W * n];
            let total = if backward {
                second_sweep.copy_from_slice(stored);
                &mut second_sweep[..]
            } else {
                stored
            };
            std::mem::swap(&mut current, &mut previous);
            std::mem::swap(&mut current_min, &mut previous_min);
            // `col` counts along the scan direction, so col - 1 is always done.
            for col in 0..W {
                let x = if backward { W - 1 - col } else { col };
                let c = &cost[x * n..][..n];
                let t = &mut total[x * n..][..n];
                for path in 0..4 {
                    let source = match path {
                        0 => col.checked_sub(1),
                        _ if row == 0 => None,
                        1 => Some(col),
                        2 => col.checked_sub(1),
                        _ => Some(col + 1).filter(|&s| s < W),
                    };
                    current_min[path][col] = match source {
                        None => {
                            current[path][col * pad + 1..][..n].copy_from_slice(c);
                            *c.iter().min().unwrap()
                        }
                        Some(s) if path == 0 => {
                            let (done, rest) = current[0].split_at_mut(col * pad);
                            step(c, &done[s * pad..], current_min[0][s], &mut rest[..pad])
                        }
                        Some(s) => step(c, &previous[path][s * pad..][..pad], previous_min[path][s], &mut current[path][col * pad..][..pad]),
                    };
                }
                let [a, b, c, d] = std::array::from_fn(|path| &current[path][col * pad + 1..][..n]);
                for i in 0..n {
                    let sum = u16::from(a[i]) + u16::from(b[i]) + u16::from(c[i]) + u16::from(d[i]);
                    t[i] = if backward { t[i] + sum } else { sum };
                }
            }
            if backward {
                pick(cl, cr[0], d_min, n, total, &mut disparity[y * W..][..W]);
            }
        }
    }
    disparity
}

/// Chooses the best disparity of each pixel in a row, where it is clear and consistent.
#[inline(always)]
fn pick(cl: &[Option<u64>], cr: &[Option<u64>], d_min: i32, n: usize, total: &[u16], disparity: &mut [f32]) {
    // Best left match for each right pixel, for the consistency check.
    let mut lowest = vec![u16::MAX; W];
    let mut lowest_at = vec![0u16; W];
    for (x, t) in total.chunks_exact(n).enumerate() {
        let (at, right) = candidates(x, d_min, n);
        let last = at.end as u16;
        let values = t[at].iter().rev();
        for (k, ((low, low_at), &v)) in (1u16..).zip(lowest[right.clone()].iter_mut().zip(&mut lowest_at[right]).zip(values)) {
            let better = v < *low;
            *low = if better { v } else { *low };
            *low_at = if better { last.wrapping_sub(k) } else { *low_at };
        }
    }
    for (x, t) in total.chunks_exact(n).enumerate() {
        if cl[x].is_none() {
            continue;
        }
        let best = *t.iter().min().unwrap();
        let i = t.iter().position(|&v| v == best).unwrap();
        if i == 0 || i + 1 == n {
            disparity[x] = Why::AtEnd.mark();
            continue;
        }
        let xr = x as i32 - d_min - i as i32;
        if !(0..W as i32).contains(&xr) || cr[xr as usize].is_none() {
            disparity[x] = Why::Outside.mark();
            continue;
        }
        if usize::from(lowest_at[xr as usize]).abs_diff(i) > 1 {
            disparity[x] = Why::OneSided.mark();
            continue;
        }
        let second = t[..i - 1].iter().chain(&t[i + 2..]).min();
        if second.is_some_and(|&s| f32::from(best) * 1.1 > f32::from(s)) {
            disparity[x] = Why::Unclear.mark();
            continue;
        }
        let (a, b, c) = (f32::from(t[i - 1]), f32::from(best), f32::from(t[i + 1]));
        let curve = a - 2.0 * b + c;
        let sub = if curve > 0.0 { (a - c) / (2.0 * curve) } else { 0.0 };
        disparity[x] = d_min as f32 + i as f32 + sub;
    }
}

fn remove_small_regions(d: &mut [f32]) {
    let mut seen = vec![false; W * H];
    for start in 0..W * H {
        if seen[start] || d[start].is_nan() {
            continue;
        }
        seen[start] = true;
        let mut region = vec![start];
        let mut next = 0;
        while next < region.len() {
            let i = region[next];
            next += 1;
            let (x, y) = (i % W, i / W);
            let neighbours = [
                (x > 0).then(|| i - 1),
                (x + 1 < W).then(|| i + 1),
                (y > 0).then(|| i - W),
                (y + 1 < H).then(|| i + W),
            ];
            for j in neighbours.into_iter().flatten() {
                // A NaN difference compares false, so unmatched pixels stop the region.
                if !seen[j] && (d[j] - d[i]).abs() <= 1.0 {
                    seen[j] = true;
                    region.push(j);
                }
            }
        }
        if region.len() < MIN_REGION {
            for i in region {
                d[i] = Why::Small.mark();
            }
        }
    }
}

/// How the brightness around a pixel is compared. One look leaves about 0.08 pixels of error on a
/// sheet of paper that the scanner looks at, and a tenth of the pixels as rough as before. A second look starts
/// from what the first one found all around, so it knows better how the surface leans: 0.06.
struct Look {
    /// How far the square around the pixel reaches.
    reach: usize,
    /// Pixels count less the further out they are, by this spread: a square with a hard border jumps
    /// when a bright dot enters it.
    spread: Option<f32>,
}

const LOOKS: [Look; 2] = [Look { reach: 5, spread: None }, Look { reach: 7, spread: Some(3.2) }];
/// Names how many of the looks are taken, 1 or 2, to compare them.
pub const LOOKS_TAKEN: &str = "EINSTAR_DEPTH_LOOKS";

fn looks() -> usize {
    std::env::var(LOOKS_TAKEN).ok().and_then(|n| n.parse().ok()).unwrap_or(LOOKS.len()).clamp(1, LOOKS.len())
}

/// Names how far off a pixel may be, in pixels of disparity, as the second look has it; 0 keeps all.
pub const SURE: &str = "EINSTAR_DEPTH_SURE";

/// Past the edge of a thing that lies before something blurred, depth runs on for some pixels. The
/// brightness there does not fit, and 0.15 leaves half of it out. Off by itself: it also takes
/// rough but true depth on dark things.
fn sure() -> f32 {
    std::env::var(SURE).ok().and_then(|n| n.parse().ok()).filter(|n| *n >= 0.0).map_or(0.0, |n: f32| n.min(10.0))
}

/// Sharpens every disparity by comparing image brightness around it, which the census
/// transform ignores. Pixels where that is not conclusive keep their value.
fn refine(left: &[f32], right: &[f32], disparity: &mut [f32], looks: usize, sure: f32) {
    for (i, look) in LOOKS[..looks].iter().enumerate() {
        let strict = i == 1 && sure > 0.0;
        let coarse = disparity.to_vec();
        in_rows(disparity, cores(), |first, rows| {
            for (k, d) in rows.iter_mut().enumerate().filter(|(_, d)| !d.is_nan()) {
                match refine_at(left, right, &coarse, first * W + k, look) {
                    Some((better, off)) if strict && off > sure => *d = better + UNSURE,
                    Some((better, _)) => *d = better,
                    None if strict => *d += UNSURE,
                    None => {}
                }
            }
        });
    }
    keep_creases(disparity);
}

/// Added to a disparity that is not sure, as its mark.
const UNSURE: f32 = 1e4;

/// Takes the marks off again. Across a sharp crease the brightness does not fit either, but there
/// sure depth lies on both sides and this lies between: that stays. The rest goes.
fn keep_creases(disparity: &mut [f32]) {
    const REACH: i32 = 8;
    const MARKED: f32 = UNSURE / 2.0;
    let kept: Vec<(usize, f32)> = (0..W * H)
        .into_par_iter()
        .filter(|&i| disparity[i] > MARKED)
        .map(|i| {
            let (x, y, d) = ((i % W) as i32, (i / W) as i32, disparity[i] - UNSURE);
            // The nearest sure depth that way, and how far it is.
            let next = |dx: i32, dy: i32| (1..=REACH).find_map(|n| {
                let (x, y) = (x + n * dx, y + n * dy);
                let inside = (0..W as i32).contains(&x) && (0..H as i32).contains(&y);
                inside.then(|| disparity[y as usize * W + x as usize]).filter(|d| *d < MARKED).map(|d| (d, n as f32))
            });
            let between = [(1, 0), (0, 1), (1, 1), (1, -1)].into_iter().any(|(dx, dy)| match (next(dx, dy), next(-dx, -dy)) {
                (Some((a, to_a)), Some((b, to_b))) => (d - (a * to_b + b * to_a) / (to_a + to_b)).abs() < 1.0,
                _ => false,
            });
            (i, if between { d } else { Why::Unsure.mark() })
        })
        .collect();
    for (i, d) in kept {
        disparity[i] = d;
    }
}

/// The disparity, and how far off it may be as the pixels around it have it.
fn refine_at(left: &[f32], right: &[f32], coarse: &[f32], at: usize, look: &Look) -> Option<(f32, f32)> {
    const MOST: usize = 15 * 15;
    let r = look.reach;
    let (x, y) = (at % W, at / W);
    if x < r || y < r || x + r >= W || y + r >= H {
        return None;
    }
    // Neighbours on the same surface, and the plane through their disparities: a tilted
    // surface is stretched differently in the two views.
    let mut near = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); MOST];
    let mut n = 0;
    let (mut si, mut sj, mut sd, mut sii, mut sij, mut sjj, mut sid, mut sjd) = (0.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for j in 0..=2 * r {
        for i in 0..=2 * r {
            let k = (y + j - r) * W + x + i - r;
            let d = coarse[k] - coarse[at];
            let (i, j) = (i as f32 - r as f32, j as f32 - r as f32);
            // Steep surfaces change by up to one per pixel. Also false for NaN.
            if d.abs() < 1.0 + 0.8 * i.abs().max(j.abs()) && left[k] >= 0.0 {
                near[n] = (i, j, left[k], look.spread.map_or(1.0, |s| (-(i * i + j * j) / (2.0 * s * s)).exp()));
                n += 1;
                (si, sj, sd) = (si + i, sj + j, sd + d);
                (sii, sij, sjj) = (sii + i * i, sij + i * j, sjj + j * j);
                (sid, sjd) = (sid + i * d, sjd + j * d);
            }
        }
    }
    if n < (2 * r + 1).pow(2) / 3 {
        return None;
    }
    let c = n as f32;
    let (ii, ij, jj) = (sii - si * si / c, sij - si * sj / c, sjj - sj * sj / c);
    let (id, jd) = (sid - si * sd / c, sjd - sj * sd / c);
    let det = ii * jj - ij * ij;
    if det < 1.0 {
        return None;
    }
    let (gi, gj) = ((id * jj - jd * ij) / det, (jd * ii - id * ij) / det);
    let start = coarse[at] + (sd - gi * si - gj * sj) / c;
    let mut d = start;
    for _ in 0..4 {
        // Least squares: left = gain * right + offset - gain * shift * slope of right.
        let (mut sl, mut sr, mut sg, mut srr, mut srg, mut sgg, mut slr, mut slg, mut sll) = (0.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        let (mut used, mut m) = (0, 0.0f32);
        for &(i, j, l, w) in &near[..n] {
            let xr = x as f32 + i - (d + gi * i + gj * j);
            if !(xr >= 1.0 && xr < (W - 2) as f32) {
                continue;
            }
            let whole = xr as usize;
            let f = xr - whole as f32;
            let row = &right[(y as f32 + j) as usize * W + whole - 1..][..4];
            if row.iter().any(|&v| v < 0.0) {
                continue;
            }
            // A curve through the four pixels: a straight line between two of them blurs, more so
            // halfway, and pulls the result towards whole pixels.
            let c1 = (row[2] - row[0]) / 2.0;
            let c2 = row[0] - 2.5 * row[1] + 2.0 * row[2] - row[3] / 2.0;
            let c3 = 1.5 * (row[1] - row[2]) + (row[3] - row[0]) / 2.0;
            let v = ((c3 * f + c2) * f + c1) * f + row[1];
            let g = (3.0 * c3 * f + 2.0 * c2) * f + c1;
            used += 1;
            m += w;
            (sl, sr, sg) = (sl + w * l, sr + w * v, sg + w * g);
            (srr, srg, sgg) = (srr + w * v * v, srg + w * v * g, sgg + w * g * g);
            (slr, slg, sll) = (slr + w * l * v, slg + w * l * g, sll + w * l * l);
        }
        if (used as f32) < c * 0.8 {
            return None;
        }
        let (rr, rg, gg) = (srr - sr * sr / m, srg - sr * sg / m, sgg - sg * sg / m);
        let (lr, lg, ll) = (slr - sl * sr / m, slg - sl * sg / m, sll - sl * sl / m);
        let det = rr * gg - rg * rg;
        // Too little contrast to say anything.
        if det <= 0.0 || gg < m {
            return None;
        }
        let gain = (lr * gg - lg * rg) / det;
        if gain < 0.2 {
            return None;
        }
        let moved = -(lg * rr - lr * rg) / det / gain;
        let shift = moved.clamp(-0.5, 0.5);
        d += shift;
        if (d - start).abs() > 1.0 {
            return None;
        }
        if shift.abs() < 0.02 {
            let rest = (ll - gain * lr + gain * moved * lg).max(0.0) / (m - 3.0).max(1.0);
            return Some((d, (rest * rr / det).sqrt() / gain));
        }
    }
    None
}

fn percentile(values: &mut [f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    Some(values[((values.len() - 1) as f64 * p) as usize])
}

/// Rotation by a vector: its direction is the axis, its length the angle in radians.
pub fn rotation(w: Vec3) -> Mat3 {
    let angle = w.iter().map(|x| x * x).sum::<f64>().sqrt();
    if angle < 1e-12 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let [x, y, z] = w.map(|v| v / angle);
    let (s, c) = angle.sin_cos();
    let t = 1.0 - c;
    [
        [t * x * x + c, t * x * y - s * z, t * x * z + s * y],
        [t * x * y + s * z, t * y * y + c, t * y * z - s * x],
        [t * x * z - s * y, t * y * z + s * x, t * z * z + c],
    ]
}

/// A matched patch: its ray in the right view (x, y at unit depth), and how far
/// up or down (same units) the right image must move to agree best with the left.
pub type RowSample = [f64; 3];

fn row_samples(rect: &Rectification, cl: &[Option<u64>], cr: &[Option<u64>], disparity: &[f32]) -> Vec<RowSample> {
    let mut found = Vec::new();
    for y in (12..H - 12).step_by(6) {
        for x in (8..W - 8).step_by(6) {
            let d = disparity[y * W + x];
            if d.is_nan() {
                continue;
            }
            let xr = x as i32 - d.round() as i32;
            if xr < 8 || xr >= W as i32 - 8 {
                continue;
            }
            let score = |dy: i32| -> Option<f64> {
                let mut sum = 0;
                for j in -5..=5i32 {
                    for i in -5..=5i32 {
                        let l = cl[(y as i32 + j) as usize * W + (x as i32 + i) as usize]?;
                        let r = cr[(y as i32 + j + dy) as usize * W + (xr + i) as usize]?;
                        sum += (l ^ r).count_ones();
                    }
                }
                Some(f64::from(sum))
            };
            let Some(s) = (-4..=4).map(score).collect::<Option<Vec<f64>>>() else { continue };
            let k = (0..9).min_by(|&a, &b| s[a].total_cmp(&s[b])).unwrap();
            if k == 0 || k == 8 {
                continue;
            }
            let curve = s[k - 1] - 2.0 * s[k] + s[k + 1];
            let sub = if curve > 0.0 { (s[k - 1] - s[k + 1]) / (2.0 * curve) } else { 0.0 };
            found.push([
                (f64::from(xr) - rect.cx_right) / rect.f,
                (y as f64 - rect.cy) / rect.f,
                (k as f64 - 4.0 + sub) / rect.f,
            ]);
        }
    }
    found
}

/// Row shift caused by a small rotation `w`, per component.
pub fn tilt_effect(s: &RowSample) -> Vec3 {
    let (x, y) = (s[0], s[1]);
    [-(1.0 + y * y), x * y, x]
}

/// The right camera's rotation error that best explains the row shifts. Matched
/// points must share a row, so this needs no calibration target. The y component
/// also shifts depth, and is only visible through a slight twist of the rows. Few or
/// noisy samples must not make it up: it stays around `usual` (radians) or less unless
/// they are sure of it.
pub fn fit_tilt(samples: &[RowSample], usual: f64) -> Option<Vec3> {
    /// Neighbouring samples err together: about this many count as independent.
    const INDEPENDENT: f64 = 400.0;
    let mut used: Vec<RowSample> = samples.to_vec();
    let mut w = [0.0; 3];
    let mut noise = 0.0;
    for _ in 0..6 {
        if used.len() < 300 {
            return None;
        }
        let mut m = [[0.0; 4]; 3];
        for s in &used {
            let e = tilt_effect(s);
            for i in 0..3 {
                for j in 0..3 {
                    m[i][j] += e[i] * e[j];
                }
                m[i][3] += e[i] * s[2];
            }
        }
        m[1][1] += used.len() as f64 / INDEPENDENT * (noise / usual).powi(2);
        for i in 0..3 {
            let pivot = m[i][i];
            if pivot.abs() < 1e-12 {
                return None;
            }
            m[i].iter_mut().for_each(|v| *v /= pivot);
            for k in 0..3 {
                if k != i {
                    let factor = m[k][i];
                    for j in 0..4 {
                        m[k][j] -= factor * m[i][j];
                    }
                }
            }
        }
        w = [m[0][3], m[1][3], m[2][3]];
        let residual = |s: &RowSample| (s[2] - (0..3).map(|i| tilt_effect(s)[i] * w[i]).sum::<f64>()).abs();
        let mut all: Vec<f64> = samples.iter().map(residual).collect();
        let limit = 4.0 * percentile(&mut all, 0.5)?;
        noise = limit / 4.0 * 1.48;
        used = samples.iter().filter(|s| residual(s) <= limit).copied().collect();
    }
    Some(w)
}

/// Typical distance of points from a plane fitted to their 15x15 neighbourhood.
fn local_roughness(points: &[Option<Vec3>]) -> Option<f64> {
    let mut found = Vec::new();
    for y in (7..H - 7).step_by(8) {
        for x in (7..W - 7).step_by(8) {
            let mut near: Vec<&Vec3> = Vec::with_capacity(225);
            for j in y - 7..=y + 7 {
                near.extend(points[j * W + x - 7..=j * W + x + 7].iter().flatten());
            }
            if near.len() < 200 {
                continue;
            }
            // Least squares z = a x + b y + c about the mean.
            let n = near.len() as f64;
            let mean: Vec3 = std::array::from_fn(|k| near.iter().map(|p| p[k]).sum::<f64>() / n);
            let s = |i: usize, j: usize| near.iter().map(|p| (p[i] - mean[i]) * (p[j] - mean[j])).sum::<f64>();
            let (xx, xy, yy, xz, yz) = (s(0, 0), s(0, 1), s(1, 1), s(0, 2), s(1, 2));
            let det = xx * yy - xy * xy;
            let (a, b) = ((xz * yy - yz * xy) / det, (yz * xx - xz * xy) / det);
            let sq: f64 = near
                .iter()
                .map(|p| ((p[2] - mean[2]) - a * (p[0] - mean[0]) - b * (p[1] - mean[1])).powi(2))
                .sum();
            found.push((sq / n / (1.0 + a * a + b * b)).sqrt());
        }
    }
    percentile(&mut found, 0.5)
}

struct Depth {
    left: Vec<f32>,
    right: Vec<f32>,
    points: Vec<Option<Vec3>>,
    rows: Vec<RowSample>,
    f: f64,
    /// Pixels on the border of what the left view sees.
    edge: Vec<bool>,
    /// Pixels that could match: valid in the left view.
    visible: usize,
}

fn compute(calib: &Calibration, ir0: &[u8], ir1: &[u8], tilt: Vec3) -> Result<Depth, String> {
    let matcher = Matcher::new(calib, tilt, MIN_DEPTH, MAX_DEPTH)?;
    let (left, right) = matcher.rectify(ir0, ir1);
    let Matched { left, right, cl, cr, disparity } = matcher.run(left, right, &mut [Workspace::new()]);
    let rect = &matcher.rect;
    let cr = &cr[0];
    let points = disparity
        .iter()
        .enumerate()
        .map(|(i, &d)| {
            (!d.is_nan()).then(|| {
                let z = rect.depth(f64::from(d));
                [((i % W) as f64 - rect.cx_left) * z / rect.f, ((i / W) as f64 - rect.cy) * z / rect.f, z]
            })
        })
        .collect();
    // Seen by both cameras: the left pixel is valid and so is some right pixel on its row.
    let edge = (0..W * H)
        .map(|i| {
            let (x, y) = (i % W, i / W);
            let outside = |x: i64, y: i64| {
                x < 0 || y < 0 || x >= W as i64 || y >= H as i64 || cl[y as usize * W + x as usize].is_none()
            };
            let d = disparity[i];
            let right_end = !d.is_nan() && {
                let xr = x as i64 - d.round() as i64;
                [-3, 3].iter().any(|o| !(0..W as i64).contains(&(xr + o)) || cr[y * W + (xr + o) as usize].is_none())
            };
            let (x, y) = (x as i64, y as i64);
            right_end || outside(x - 3, y) || outside(x + 3, y) || outside(x, y - 3) || outside(x, y + 3)
        })
        .collect();
    Ok(Depth {
        rows: row_samples(rect, &cl, cr, &disparity),
        f: rect.f,
        edge,
        visible: cl.iter().flatten().count(),
        left,
        right,
        points,
    })
}

/// What a page needs to place a depth image in space (in the view it was taken from, in mm) and to
/// look up its colour in the colour camera.
pub fn geometry([f, cx, cy]: [f64; 3], c: &Camera) -> Value {
    json!({
        "f": f, "cx": cx, "cy": cy,
        "color": {
            "rotation": c.r, "translation": c.t,
            "f": [c.fx, c.fy], "center": [c.cx, c.cy], "distortion": c.dist, "size": [WIDTH, HEIGHT],
        },
    })
}

/// Depth frame by frame. The camera shift is estimated from the first frames after
/// `restart` and corrected from then on.
pub struct Live {
    calib: Calibration,
    matcher: Matcher,
    /// One per strip.
    work: Vec<Workspace>,
    rows: Vec<RowSample>,
    frames: usize,
    pub tilt: Option<Vec3>,
    /// The last depth image was made with the shift corrected. The one that completes the
    /// estimate was not, and is a few millimetres off.
    pub corrected: bool,
    /// Does the matching if there is a suitable card, otherwise the processor does.
    gpu: Option<Gpu>,
    /// Also for building models; or why there is none.
    pub card: Result<Card, String>,
    /// What does the matching, and why it is not a graphics card.
    pub engine: String,
}

impl Live {
    pub const SIZE: (usize, usize) = (W, H);

    pub fn new(calib: Calibration) -> Result<Self, String> {
        // Memory speed limits matching, so more than 12 strips would be slower again.
        let matcher = Matcher::new(&calib, [0.0; 3], LIVE_MIN_DEPTH, LIVE_MAX_DEPTH)?;
        let card = Card::open();
        let gpu = card.clone().and_then(|card| Gpu::new(&card, &matcher.settings()));
        Ok(Live {
            matcher,
            engine: match (&gpu, &card) {
                (Ok(_), Ok(card)) => card.name.clone(),
                (Err(e), _) | (_, Err(e)) => format!("processor ({e})"),
            },
            gpu: gpu.ok(),
            card,
            calib,
            work: (0..(cores() / 2).clamp(1, 12)).map(|_| Workspace::new()).collect(),
            rows: Vec::new(),
            frames: 0,
            tilt: None,
            corrected: false,
        })
    }

    /// Focal length and centre of the depth image, in pixels.
    pub fn lens(&self) -> [f64; 3] {
        let rect = &self.matcher.rect;
        [rect.f, rect.cx_left, rect.cy]
    }

    /// The colour camera, placed relative to the depth image's view.
    pub fn color_camera(&self) -> Camera {
        let (r, t) = relative(&self.calib.ir_left, &self.calib.color);
        Camera { r: matmul(&r, &transpose(&self.matcher.rect.left)), t, ..self.calib.color.clone() }
    }

    /// The left infrared camera, placed in the same way.
    pub fn left_camera(&self) -> Camera {
        Camera { r: transpose(&self.matcher.rect.left), t: [0.0; 3], ..self.calib.ir_left.clone() }
    }

    pub fn calibration(&self) -> &Calibration {
        &self.calib
    }

    /// Uses another calibration from now on.
    pub fn change(&mut self, calib: Calibration) -> Result<(), String> {
        self.matcher = Matcher::new(&calib, [0.0; 3], LIVE_MIN_DEPTH, LIVE_MAX_DEPTH)?;
        (self.calib, self.tilt) = (calib, None);
        Ok(())
    }

    pub fn restart(&mut self) {
        self.rows.clear();
        self.frames = 0;
    }

    /// Depth in tenths of a millimetre for each left image pixel, 0 where unknown.
    pub fn depth(&mut self, ir0: &[u8], ir1: &[u8]) -> Result<Vec<u16>, String> {
        // The shift is measured against the uncorrected calibration.
        if self.frames == 0 && self.tilt.take().is_some() {
            self.matcher = Matcher::new(&self.calib, [0.0; 3], LIVE_MIN_DEPTH, LIVE_MAX_DEPTH)?;
        }
        self.corrected = self.tilt.is_some();
        let (left, right) = self.matcher.rectify(ir0, ir1);
        let found = self.gpu.as_ref().map(|gpu| self.matcher.run_on(gpu, &left, &right));
        if let Some(Err(e)) = &found {
            self.engine = format!("processor ({e})");
            self.gpu = None;
        }
        // The camera shift needs the census of both images.
        let (disparity, census) = match found {
            Some(Ok(disparity)) => (disparity, self.tilt.is_none().then(|| [&left, &right].map(|image| census(image, PLAIN, cores())))),
            _ => {
                let m = self.matcher.run(left, right, &mut self.work);
                let plain = m.cr.into_iter().next().unwrap_or_default();
                (m.disparity, Some([m.cl, plain]))
            }
        };
        self.frames += 1;
        let rect = &self.matcher.rect;
        let depth = disparity.iter().map(|&d| if d.is_nan() { 0 } else { (rect.depth(f64::from(d)) * 10.0).round() as u16 }).collect();
        if let (None, Some([cl, cr])) = (self.tilt, census) {
            self.rows.extend(row_samples(rect, &cl, &cr, &disparity));
            if self.frames >= LIVE_TILT_FRAMES {
                if let Some(tilt) = fit_tilt(&self.rows, USUAL_TILT) {
                    self.matcher = Matcher::new(&self.calib, tilt, LIVE_MIN_DEPTH, LIVE_MAX_DEPTH)?;
                    self.tilt = Some(tilt);
                }
                self.rows.clear();
            }
        }
        Ok(depth)
    }
}

pub fn read_gray(path: &Path) -> Result<Vec<u8>, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = File::open(path).map_err(|e| err(&e))?;
    let mut reader = png::Decoder::new(BufReader::new(file)).read_info().map_err(|e| err(&e))?;
    let info = reader.info();
    if (info.width as usize, info.height as usize) != (WIDTH, HEIGHT) || info.color_type != png::ColorType::Grayscale {
        return Err(err(&"not a 1280x1024 grey image"));
    }
    let mut data = vec![0; WIDTH * HEIGHT];
    reader.next_frame(&mut data).map_err(|e| err(&e))?;
    Ok(data)
}

/// Brightens dark areas for display without turning bright ones white.
fn grey(v: f32) -> u8 {
    (((v - 14.0).max(0.0) / 241.0).sqrt() * 255.0) as u8
}

/// Near is red, far is blue.
fn color(t: f64) -> [u8; 3] {
    let h = t.clamp(0.0, 1.0) * 4.0;
    let ramp = |v: f64| (v.clamp(0.0, 1.0) * 255.0) as u8;
    [ramp(2.0 - h), ramp(h.min(4.0 - h)), ramp(h - 2.0)]
}

pub fn read_pair(dir: &Path, stem: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    Ok((read_gray(&dir.join(format!("{stem}_ir0.png")))?, read_gray(&dir.join(format!("{stem}_ir1.png")))?))
}

/// Median row mismatch in camera pixels.
fn row_error(d: &Depth) -> Option<f64> {
    let mut e: Vec<f64> = d.rows.iter().map(|s| (s[2] * d.f / SCALE).abs()).collect();
    percentile(&mut e, 0.5)
}

fn process(calib: &Calibration, dir: &Path, stem: &str, tilt: Vec3) -> Result<Value, String> {
    let (ir0, ir1) = read_pair(dir, stem)?;
    let d = compute(calib, &ir0, &ir1, tilt)?;
    let faces = planes::find(&d.points, &d.edge, W);

    let mut z: Vec<f64> = d.points.iter().flatten().map(|p| p[2]).collect();
    let count = z.len();
    let near = percentile(&mut z, 0.02).unwrap_or(0.0);
    let middle = percentile(&mut z, 0.5);
    let far = percentile(&mut z, 0.98).unwrap_or(1.0);

    let depth_png = format!("{stem}_depth.png");
    let pixels: Vec<u8> = d
        .points
        .iter()
        .flat_map(|p| p.map_or([0; 3], |p| color((p[2] - near) / (far - near).max(1.0))))
        .collect();
    write_png(&dir.join(&depth_png), W, H, png::ColorType::Rgb, &pixels)?;

    // Each flat face in its own colour, over the infrared image.
    let faces_png = format!("{stem}_faces.png");
    const PALETTE: [[f32; 3]; 6] =
        [[1.0, 0.3, 0.2], [0.2, 0.9, 0.3], [0.3, 0.5, 1.0], [1.0, 0.9, 0.2], [1.0, 0.3, 1.0], [0.2, 0.9, 0.9]];
    let mut shown: Vec<[u8; 3]> = d.left.iter().map(|&v| [grey(v); 3]).collect();
    for (face, tint) in faces.iter().zip(PALETTE) {
        for &i in &face.pixels {
            shown[i] = tint.map(|t| (t * (90.0 + f32::from(shown[i][0]) * 0.6)).min(255.0) as u8);
        }
    }
    write_png(&dir.join(&faces_png), W, H, png::ColorType::Rgb, shown.as_flattened())?;

    // Both rectified views side by side, brightened: the same feature sits on the same row.
    let pair_png = format!("{stem}_rectified.png");
    let mut pair = Vec::with_capacity(2 * W * H);
    for y in 0..H {
        pair.extend(d.left[y * W..][..W].iter().map(|&v| grey(v)));
        pair.extend(d.right[y * W..][..W].iter().map(|&v| grey(v)));
    }
    write_png(&dir.join(&pair_png), 2 * W, H, png::ColorType::Grayscale, &pair)?;

    let cloud = format!("{stem}_points.ply");
    let path = dir.join(&cloud);
    let write = || -> std::io::Result<()> {
        let mut f = BufWriter::new(File::create(&path)?);
        write!(f, "ply\nformat binary_little_endian 1.0\nelement vertex {count}\n")?;
        write!(f, "property float x\nproperty float y\nproperty float z\nend_header\n")?;
        for v in d.points.iter().flatten().flatten() {
            f.write_all(&(*v as f32).to_le_bytes())?;
        }
        f.flush()
    };
    write().map_err(|e| format!("{}: {e}", path.display()))?;

    Ok(json!({
        "frame": stem,
        "coverage_percent": (count as f64 / d.visible.max(1) as f64 * 1000.0).round() / 10.0,
        "points": count,
        "depth_mm": { "near": near, "median": middle, "far": far },
        "row_error_px": row_error(&d),
        "local_roughness_mm": local_roughness(&d.points),
        "measured": planes::report(&faces),
        "files": [depth_png, faces_png, pair_png, cloud],
    }))
}

/// Processes every infrared pair in a capture directory. With `correct`, the
/// cameras' shift since calibration is estimated from the images and undone.
/// Names of the frames in a capture directory, in order.
pub fn list(dir: &Path) -> Result<Vec<String>, String> {
    let mut stems: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| Some(e.ok()?.file_name().to_str()?.strip_suffix("_ir0.png")?.to_string()))
        .collect();
    stems.sort();
    if stems.is_empty() {
        return Err(format!("{}: no *_ir0.png images", dir.display()));
    }
    Ok(stems)
}

/// What one infrared pair shows with a calibration as it is, for checking that.
pub struct Sight {
    pub rows: Vec<RowSample>,
    /// Focal length of the views, in their pixels.
    pub f: f64,
    /// The left view, 0 to 255 or NaN, and what is where in it, in mm.
    pub left: Vec<f32>,
    pub points: Vec<Option<Vec3>>,
    /// From the left view to the left camera.
    pub back: Mat3,
}

pub fn sight(calib: &Calibration, ir0: &[u8], ir1: &[u8]) -> Result<Sight, String> {
    let matcher = Matcher::new(calib, [0.0; 3], LIVE_MIN_DEPTH, LIVE_MAX_DEPTH)?;
    let (left, right) = matcher.rectify(ir0, ir1);
    let Matched { left, cl, cr, disparity, .. } = matcher.run(left, right, &mut vec![Workspace::new(); (cores() / 2).clamp(1, 12)]);
    let rect = &matcher.rect;
    // Outside the camera's picture nothing is known.
    let left = left.into_iter().map(|v| if v < 0.0 { f32::NAN } else { v }).collect();
    let points = disparity.iter().enumerate().map(|(i, &d)| (!d.is_nan()).then(|| {
        let z = rect.depth(f64::from(d));
        [((i % W) as f64 - rect.cx_left) * z / rect.f, ((i / W) as f64 - rect.cy) * z / rect.f, z]
    })).collect();
    Ok(Sight { rows: row_samples(rect, &cl, &cr[0], &disparity), f: rect.f, left, points, back: transpose(&rect.left) })
}

/// What the live view makes of one pair, and why it finds no depth where it does not.
pub struct Explained {
    rect: Rectification,
    /// Both views, 0 to 255, and -1 where the camera sees nothing.
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    /// NaN where there is no depth.
    pub disparity: Vec<f32>,
    pub why: Vec<Option<Why>>,
    /// The same when much nearer and further things are looked for, too.
    pub wide: Vec<f32>,
}

impl Explained {
    /// Nearer than that and further away the live view looks for nothing.
    pub const RANGE: [f64; 2] = [LIVE_MIN_DEPTH, LIVE_MAX_DEPTH];

    /// `tilt` is how far the right camera has turned.
    pub fn of(calib: &Calibration, tilt: Vec3, ir0: &[u8], ir1: &[u8]) -> Result<Self, String> {
        let mut work = vec![Workspace::new(); (cores() / 2).clamp(1, 12)];
        let live = Matcher::new(calib, tilt, LIVE_MIN_DEPTH, LIVE_MAX_DEPTH)?;
        let (left, right) = live.rectify(ir0, ir1);
        let wide = Matcher::new(calib, tilt, 0.6 * LIVE_MIN_DEPTH, MAX_DEPTH)?.run(left.clone(), right.clone(), &mut work).disparity;
        let Matched { left, right, disparity, .. } = live.run(left, right, &mut work);
        Ok(Explained { rect: live.rect, left, right, why: disparity.iter().map(|d| Why::of(*d)).collect(), disparity, wide })
    }

    /// Focal length and centre of the left view, in pixels, as `Live::lens` gives it.
    pub fn lens(&self) -> [f64; 3] {
        [self.rect.f, self.rect.cx_left, self.rect.cy]
    }

    /// How many pixels further left the right view shows what lies `z` mm away.
    pub fn disparity_at(&self, z: f64) -> f64 {
        self.rect.disparity(z)
    }

    pub fn depth_at(&self, disparity: f64) -> f64 {
        self.rect.depth(disparity)
    }
}

pub fn run(calib: &Calibration, dir: &Path, correct: bool) -> Result<Value, String> {
    let stems = list(dir)?;
    // First pass with the stored calibration, to see how far the cameras have shifted.
    let mut rows = Vec::new();
    for stem in &stems {
        let (ir0, ir1) = read_pair(dir, stem)?;
        rows.extend(compute(calib, &ir0, &ir1, [0.0; 3])?.rows);
    }
    let tilt = fit_tilt(&rows, USUAL_TILT);
    let used = tilt.filter(|_| correct).unwrap_or_default();
    let results: Result<Vec<Value>, String> = stems.iter().map(|s| process(calib, dir, s, used)).collect();
    Ok(json!({
        "right_camera_tilt_deg": tilt.map(|t| t.map(f64::to_degrees)),
        "tilt_corrected": correct && tilt.is_some(),
        "frames": results?,
    }))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn rotation_y(degrees: f64) -> Mat3 {
        let (s, c) = degrees.to_radians().sin_cos();
        [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
    }

    /// A camera at `x` mm along the baseline, turned by `degrees`.
    pub fn camera(x: f64, degrees: f64, cx: f64) -> Camera {
        let r = rotation_y(degrees);
        let t = mul(&r, [-x, 0.0, 0.0]);
        Camera { fx: 1160.0, fy: 1162.0, cx, cy: 500.0, dist: [0.0; 5], r, t }
    }

    /// Smooth random dots, drawn on the plane z = 300 + slope x.
    pub fn texture(x: f64, y: f64) -> f64 {
        let noise = |i: i64, j: i64| {
            let h = (i.wrapping_mul(374_761_393) ^ j.wrapping_mul(668_265_263)) as u64;
            let h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
            ((h ^ (h >> 16)) & 0xFF) as f64
        };
        let (x, y) = (x / 1.2, y / 1.2);
        let (i, j) = (x.floor(), y.floor());
        let (a, b) = (x - i, y - j);
        let (i, j) = (i as i64, j as i64);
        (noise(i, j) * (1.0 - a) + noise(i + 1, j) * a) * (1.0 - b)
            + (noise(i, j + 1) * (1.0 - a) + noise(i + 1, j + 1) * a) * b
    }

    fn render(c: &Camera, slope: f64) -> Vec<u8> {
        let back = transpose(&c.r);
        let centre = mul(&back, c.t.map(|v| -v));
        let mut out = Vec::with_capacity(WIDTH * HEIGHT);
        for v in 0..HEIGHT {
            for u in 0..WIDTH {
                let d = mul(&back, [(u as f64 - c.cx) / c.fx, (v as f64 - c.cy) / c.fy, 1.0]);
                let s = (300.0 + slope * centre[0] - centre[2]) / (d[2] - slope * d[0]);
                out.push(texture(centre[0] + s * d[0], centre[1] + s * d[1]) as u8);
            }
        }
        out
    }

    #[test]
    fn recovers_a_slanted_plane() {
        let left = camera(-80.0, -11.0, 650.0);
        let right = camera(80.0, 11.0, 630.0);
        let calib = Calibration { color: left.clone(), ir_left: left.clone(), ir_right: right.clone() };
        let ir1 = render(&left, 0.2);
        let ir0: Vec<u8> = render(&right, 0.2).into_iter().rev().collect();
        let d = compute(&calib, &ir0, &ir1, [0.0; 3]).unwrap();
        let count = d.points.iter().flatten().count();
        assert!(count as f64 > 0.3 * d.visible as f64, "only {count} of {} matched", d.visible);
        assert!(row_error(&d).unwrap() < 0.2, "row error {:?}", row_error(&d));

        // Back to the shared frame, then compare with the true plane.
        let rect = Rectification::new(&left, &right, [0.0; 3]).unwrap();
        let to_world = matmul(&transpose(&left.r), &transpose(&rect.left));
        let mut errors: Vec<f64> = d
            .points
            .iter()
            .flatten()
            .map(|p| {
                let w = mul(&to_world, *p);
                (w[2] - 300.0 - 0.2 * (w[0] - 80.0)).abs()
            })
            .collect();
        let (median, p95) = (percentile(&mut errors, 0.5).unwrap(), percentile(&mut errors, 0.95).unwrap());
        println!("median {median} mm, 95% {p95} mm, roughness {:?}", local_roughness(&d.points));
        assert!(median < 0.1 && p95 < 0.3, "median {median} mm, 95% {p95} mm");
    }

    /// The real right camera is turned slightly against its calibration.
    #[test]
    fn finds_a_shifted_camera_and_measures_the_plane() {
        let left = camera(-80.0, -11.0, 650.0);
        let right = camera(80.0, 11.0, 630.0);
        let calib = Calibration { color: left.clone(), ir_left: left.clone(), ir_right: right.clone() };
        let mut shifted = right.clone();
        let error = rotation([0.05, 0.1, 0.03].map(f64::to_radians));
        shifted.r = matmul(&error, &right.r);
        shifted.t = mul(&error, right.t);
        let ir1 = render(&left, 0.2);
        let ir0: Vec<u8> = render(&shifted, 0.2).into_iter().rev().collect();

        let before = compute(&calib, &ir0, &ir1, [0.0; 3]).unwrap();
        let tilt = fit_tilt(&before.rows, USUAL_TILT).unwrap();
        let after = compute(&calib, &ir0, &ir1, tilt).unwrap();
        println!("tilt {:?} deg", tilt.map(f64::to_degrees));
        println!("row error {:?} -> {:?}", row_error(&before), row_error(&after));
        assert!(row_error(&after).unwrap() < 0.2);

        // Slope 0.2 plane, 300 mm from the midpoint: its distance from the left camera is known.
        let planes = planes::find(&after.points, &after.edge, W);
        let face = &planes[0];
        let distance = -(0..3).map(|i| face.centre[i] * face.normal[i]).sum::<f64>();
        let truth = (300.0 - 0.2 * 80.0) / (1.0f64 + 0.04).sqrt();
        println!("distance {distance} mm, true {truth} mm, rms {}", face.rms);
        assert!((distance.abs() - truth).abs() < 0.5, "{distance} instead of {truth}");
    }

    /// Falls away at 50 degrees to the side: one view sees it nearly twice as wide.
    #[test]
    fn matches_a_steep_plane() {
        const SLOPE: f64 = 1.2;
        let left = camera(-80.0, -11.0, 650.0);
        let right = camera(80.0, 11.0, 630.0);
        let calib = Calibration { color: left.clone(), ir_left: left.clone(), ir_right: right.clone() };
        let ir0: Vec<u8> = render(&right, SLOPE).into_iter().rev().collect();
        let d = compute(&calib, &ir0, &render(&left, SLOPE), [0.0; 3]).unwrap();
        let rect = Rectification::new(&left, &right, [0.0; 3]).unwrap();
        let to_world = matmul(&transpose(&left.r), &transpose(&rect.left));
        let mut errors: Vec<f64> = d
            .points
            .iter()
            .flatten()
            .map(|p| {
                let w = mul(&to_world, *p);
                (w[2] - 300.0 - SLOPE * (w[0] - 80.0)).abs() / (1.0 + SLOPE * SLOPE).sqrt()
            })
            .collect();
        let share = errors.len() as f64 / d.visible as f64;
        let median = percentile(&mut errors, 0.5).unwrap();
        println!("steep plane: {:.0}% matched, median error {median} mm", share * 100.0);
        assert!(share > 0.3 && median < 0.1, "{share} matched, median {median} mm");
    }

    /// What falls away upwards or downwards, as the side of a thing that is looked down on, looks
    /// sheared. Windows that lean find it where upright ones see something else in every row.
    #[test]
    fn leaning_windows_match_what_falls_away_upwards() {
        const PER_ROW: f32 = 1.2;
        // The right view has the dots of each row of the left one further left by 1.2 pixels a row.
        let shift = |y: usize| 60.0 + PER_ROW * (y as f32 - 60.0);
        let dots = |x: f64, y: usize| (texture(0.45 * x, 0.45 * y as f64)) as f32;
        let picture = |moved: bool| -> Vec<f32> {
            (0..W * H).map(|i| dots((i % W) as f64 + if moved { f64::from(shift(i / W)) } else { 0.0 }, i / W)).collect()
        };
        let (left, right) = (picture(false), picture(true));
        let cl = census(&left, PLAIN, cores());
        let found = |windows: &[Window]| {
            let cr: Vec<_> = windows.iter().map(|&w| census(&right, w, cores())).collect();
            let mut work = vec![Workspace::new(); 4];
            let d = match_strips(&cl, &cr.iter().map(|c| &c[..]).collect::<Vec<_>>(), 20, 200, &mut work);
            let inside = (40..150).flat_map(|y| (300..600).map(move |x| (y, x)));
            inside.clone().filter(|&(y, x)| (d[y * W + x] - shift(y)).abs() < 1.5).count() as f64 / inside.count() as f64
        };
        let (upright, leaning) = (found(&WINDOWS[..UPRIGHT]), found(&WINDOWS));
        println!("found {:.0}% with upright windows, {:.0}% with leaning ones", upright * 100.0, leaning * 100.0);
        assert!(leaning > 0.5 && leaning > 1.3 * upright, "{upright} {leaning}");
    }

    /// Brightness that does not fit, as of a blurred table past the edge of a thing, is not depth.
    #[test]
    fn leaves_out_what_does_not_fit() {
        const SHIFT: f64 = 40.3;
        // The same dots, 40.3 pixels further left in the right view; something else from column 400 on.
        let left: Vec<f32> = (0..W * H).map(|i| {
            let (x, y) = ((i % W) as f64, (i / W) as f64);
            texture(0.5 * if x < 400.0 { x } else { x + 5000.0 }, 0.5 * y) as f32
        }).collect();
        let right: Vec<f32> = (0..W * H).map(|i| texture(0.5 * ((i % W) as f64 + SHIFT), 0.5 * (i / W) as f64) as f32).collect();
        let around = |d: &[f32], columns: Range<usize>| (100..200).flat_map(|y| columns.clone().map(move |x| y * W + x)).map(|i| d[i]).collect::<Vec<_>>();
        let mut kept = vec![40.0; W * H];
        refine(&left, &right, &mut kept, 2, 0.0);
        let mut strict = vec![40.0; W * H];
        refine(&left, &right, &mut strict, 2, 0.15);
        let fits = around(&strict, 200..380);
        let mut errors: Vec<f64> = fits.iter().map(|d| (f64::from(*d) - SHIFT).abs()).collect();
        let (usual, off) = (percentile(&mut errors, 0.5).unwrap(), percentile(&mut errors, 1.0).unwrap());
        let past = around(&strict, 420..600).iter().filter(|d| !d.is_nan()).count();
        println!("usually {usual} off, at most {off}, {past} of 18000 kept past the edge");
        // These dots are drawn with straight lines, which a curve between pixels does not follow: it
        // leans by 0.013 at this shift. In the scanner's pictures the lean is below 0.002.
        assert!(usual < 0.02 && off < 0.05 && past < 500, "{usual}, at most {off} off, {past} kept");
        assert!(around(&kept, 420..600).iter().all(|d| !d.is_nan()));
    }

    #[test]
    fn keeps_unsure_depth_between_sure_depth_only() {
        let mut d = vec![f32::NAN; W * H];
        // A crease: both sides sure, a strip between them not. Beside it a fringe with nothing beyond.
        for y in 100..140 {
            for x in 100..160 {
                let roof = 50.0 - 0.1 * (x as f32 - 130.0).abs();
                d[y * W + x] = if (127..134).contains(&x) || x >= 150 { roof + UNSURE } else { roof };
            }
        }
        d[120 * W + 128] += 3.0;
        keep_creases(&mut d);
        assert!((d[110 * W + 130] - 50.0).abs() < 0.01 && d[120 * W + 128].is_nan(), "{} {}", d[110 * W + 130], d[120 * W + 128]);
        assert!(d[120 * W + 155].is_nan() && (d[120 * W + 110] - 48.0).abs() < 1e-4);
        assert!(d.iter().all(|v| v.is_nan() || *v < 100.0));
    }

    #[test]
    fn graphics_card_agrees_with_processor() {
        let left = camera(-80.0, -11.0, 650.0);
        let right = camera(80.0, 11.0, 630.0);
        let calib = Calibration { color: left.clone(), ir_left: left.clone(), ir_right: right.clone() };
        for slope in [0.2, 1.2] {
            let ir0: Vec<u8> = render(&right, slope).into_iter().rev().collect();
            for windows in [&WINDOWS[..UPRIGHT], &WINDOWS] {
                compare_engines(&calib, &ir0, &render(&left, slope), windows);
            }
        }
    }

    fn compare_engines(calib: &Calibration, ir0: &[u8], ir1: &[u8], windows: &'static [Window]) {
        let mut live = Live::new(calib.clone()).unwrap();
        live.matcher.windows = windows;
        let card = live.card.as_ref().unwrap_or_else(|_| panic!("not compared: {}", live.engine));
        let gpu = &Gpu::new(card, &live.matcher.settings()).unwrap();
        let (left, right) = live.matcher.rectify(ir0, ir1);
        for _ in 0..2 {
            live.matcher.run_on(gpu, &left, &right).unwrap();
        }
        let started = std::time::Instant::now();
        let a = live.matcher.run_on(gpu, &left, &right).unwrap();
        let took = started.elapsed();
        // One strip, because the card matches the whole image at once.
        let b = live.matcher.run(left, right, &mut [Workspace::new()]).disparity;
        let known = b.iter().filter(|d| !d.is_nan()).count();
        let one_sided = a.iter().zip(&b).filter(|(a, b)| a.is_nan() != b.is_nan()).count();
        let different = a.iter().zip(&b).filter(|(a, b)| (*a - *b).abs() > 0.02).count();
        println!("{}: {took:?}, {known} matched, {one_sided} only by one, {different} differ", live.engine);
        assert!(known > 10_000 && one_sided * 1000 < known && different * 1000 < known);
    }

    /// The live path (strips, shorter range) must agree with the offline one.
    #[test]
    fn live_depth_agrees_with_offline() {
        let left = camera(-80.0, -11.0, 650.0);
        let right = camera(80.0, 11.0, 630.0);
        let calib = Calibration { color: left.clone(), ir_left: left.clone(), ir_right: right.clone() };
        let ir1 = render(&left, 0.2);
        let ir0: Vec<u8> = render(&right, 0.2).into_iter().rev().collect();
        let offline = compute(&calib, &ir0, &ir1, [0.0; 3]).unwrap();
        for on_card in [true, false] {
            let mut live = Live::new(calib.clone()).unwrap();
            if !on_card {
                live.gpu = None;
            }
            for _ in 0..LIVE_TILT_FRAMES {
                live.depth(&ir0, &ir1).unwrap();
            }
            let tilt = live.tilt.expect("camera shift not estimated").map(f64::to_degrees);
            assert!(tilt[0].abs() < 0.02 && tilt[2].abs() < 0.02, "tilt {tilt:?} deg");
            live.matcher = Matcher::new(&live.calib, [0.0; 3], LIVE_MIN_DEPTH, LIVE_MAX_DEPTH).unwrap();
            assert!(!live.corrected);
            let started = std::time::Instant::now();
            let depth = live.depth(&ir0, &ir1).unwrap();
            assert!(live.corrected);
            println!("one frame {:?}, graphics card {}", started.elapsed(), live.gpu.is_some());
            let known = depth.iter().filter(|&&z| z > 0).count();
            let expected = offline.points.iter().flatten().count();
            assert!(known as f64 > 0.97 * expected as f64, "{known} of {expected} points");
            let far = |(z, p): (&u16, &Option<Vec3>)| *z > 0 && p.is_some_and(|p| (f64::from(*z) / 10.0 - p[2]).abs() > 0.5);
            let different = depth.iter().zip(&offline.points).filter(|&x| far(x)).count();
            assert!(different * 200 < known, "{different} of {known} differ");
        }
    }
}
