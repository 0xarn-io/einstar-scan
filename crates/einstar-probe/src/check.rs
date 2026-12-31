//! How good is the calibration? Answered from ordinary pictures of anything, with no board:
//! what both infrared cameras see must lie on the same row, flat things must come out flat,
//! and the colour picture must sit on the shape. A small turn of a camera, as from a knock
//! or from warmth, shows in that and can be taken out again.

use rayon::prelude::*;

use crate::calibration::{matmul, mul, relative, transpose, Calibration, Camera, Vec3};
use crate::capture::{HEIGHT, WIDTH};
use crate::depth::{self, fit_tilt, rotation, tilt_effect, Live, RowSample, Sight};
use crate::planes;
use crate::track::dot;

const W: usize = Live::SIZE.0;
const H: usize = Live::SIZE.1;

pub fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let half = v.len() / 2;
    Some(*v.select_nth_unstable_by(half, f64::total_cmp).1)
}

/// How far the rows of the two pictures are apart, in pixels of the camera, when the right
/// camera is turned by `tilt`. Single patches are noisy, so this compares the middle ones
/// of many small areas.
pub fn rows_apart(rows: &[RowSample], f: f64, tilt: Vec3) -> Option<f64> {
    /// Areas side by side, over a field of view of about 60 degrees.
    const AREAS: f64 = 10.0;
    /// Fewer patches than this say little about an area.
    const FEWEST: usize = 40;
    let mut areas = std::collections::HashMap::<(i32, i32), Vec<f64>>::new();
    for s in rows {
        let off = s[2] - dot(tilt_effect(s), tilt);
        areas.entry(((s[0] * AREAS).floor() as i32, (s[1] * AREAS).floor() as i32)).or_default().push(off);
    }
    let middles: Vec<f64> = areas.values_mut().filter(|v| v.len() >= FEWEST).filter_map(|v| median(v)).collect();
    // The views the rows were measured in are half as fine as the cameras.
    (middles.len() >= 8).then(|| 2.0 * f * (middles.iter().map(|v| v * v).sum::<f64>() / middles.len() as f64).sqrt())
}

/// The calibration with the right camera turned by `tilt`. `fit_tilt` measures in the
/// rectified view, which looks a few degrees another way than the camera; for turns this
/// small that matters little, and measuring again takes care of the rest.
pub fn turned(c: &Calibration, tilt: Vec3) -> Calibration {
    let turn = rotation(tilt);
    Calibration { ir_right: Camera { r: matmul(&turn, &c.ir_right.r), t: mul(&turn, c.ir_right.t), ..c.ir_right.clone() }, ..c.clone() }
}

/// How far flat faces are from flat, in mm at a distance of 300 mm: each number is for a
/// small area of a face, whose mean has little noise left.
pub fn bends(points: &[Option<Vec3>]) -> Vec<f64> {
    /// Areas are this many pixels wide.
    const AREA: usize = 32;
    let faces = planes::find(points, &vec![false; W * H], W);
    let mut found = Vec::new();
    for face in faces.iter().filter(|p| p.pixels.len() > 20_000) {
        let mut areas = std::collections::BTreeMap::<usize, [f64; 3]>::new();
        for &i in &face.pixels {
            let Some(p) = points[i] else { continue };
            let off = dot(std::array::from_fn(|k| p[k] - face.centre[k]), face.normal);
            let sum = areas.entry(i / W / AREA * W + i % W / AREA).or_default();
            *sum = [sum[0] + 1.0, sum[1] + off, sum[2] + p[2]];
        }
        found.extend(areas.values().filter(|s| s[0] > (AREA * AREA / 2) as f64).map(|s| s[1] / s[0] * (300.0 * s[0] / s[2]).powi(2)));
    }
    found
}

/// Mean over a square of `2 r + 1` pixels; where nothing is known (NaN) stays out of it.
fn blurred(image: &[f32], (w, h): (usize, usize), r: usize) -> Vec<f32> {
    let pass = |image: &[(f32, f32)], n: usize, lines: usize| -> Vec<(f32, f32)> {
        // Along each line, and turned on its side for the next pass.
        let mut out = vec![(0.0, 0.0); image.len()];
        for l in 0..lines {
            let line = &image[l * n..(l + 1) * n];
            let mut sum = (0.0f32, 0.0f32);
            for k in 0..n + r {
                if let Some(v) = line.get(k) {
                    sum = (sum.0 + v.0, sum.1 + v.1);
                }
                if k > 2 * r {
                    let v = line[k - 2 * r - 1];
                    sum = (sum.0 - v.0, sum.1 - v.1);
                }
                if k >= r {
                    out[(k - r) * lines + l] = sum;
                }
            }
        }
        out
    };
    let known: Vec<(f32, f32)> = image.iter().map(|v| if v.is_nan() { (0.0, 0.0) } else { (*v, 1.0) }).collect();
    pass(&pass(&known, w, h), h, w).iter().map(|v| if v.1 >= 1.0 { v.0 / v.1 } else { f32::NAN }).collect()
}

/// Largest shift of the colour picture that is looked for, in its half-size pixels.
const REACH: i32 = 12;
const SHIFTS: usize = (2 * REACH + 1) as usize;

/// What a shape and a colour picture of it look like together.
pub struct Look<'a> {
    pub points: &'a [Option<Vec3>],
    /// The colour camera, placed relative to the view of the points.
    pub camera: &'a Camera,
    /// Half-size, upright, three bytes per pixel.
    pub rgb: &'a [u8],
    /// The infrared picture in the same view as the points.
    pub ir: &'a [f32],
}

/// How well picture and shape agree for every shift of the picture.
pub type Scores = Vec<f64>;

impl Look<'_> {
    fn grey(&self) -> Vec<f32> {
        self.rgb.chunks_exact(3).map(|c| c.iter().map(|&v| f32::from(v)).sum::<f32>() / 3.0).collect()
    }

    /// Where a point is in the half-size colour picture.
    fn at(&self, p: Vec3) -> Option<[f64; 2]> {
        let v = mul(&self.camera.r, p);
        let v: Vec3 = std::array::from_fn(|k| v[k] + self.camera.t[k]);
        let (x, y) = (v[2] > 0.0).then(|| self.camera.project(v))?;
        Some([(x - 0.5) / 2.0, (y - 0.5) / 2.0])
    }

    /// Light and dark in infrared and in colour change in the same places.
    fn scores(&self) -> Scores {
        const AREA: usize = 48;
        // Only what changes over a short way tells where it is.
        let detail = |image: &[f32], size: (usize, usize)| -> Vec<f32> {
            blurred(image, size, 3).iter().zip(blurred(image, size, 14)).map(|(a, b)| (a - b) / (b + 5.0)).collect()
        };
        let ir = detail(self.ir, (W, H));
        let (w, h) = (WIDTH / 2, HEIGHT / 2);
        let grey = detail(&self.grey(), (w, h));
        let mut scores = vec![0.0; SHIFTS * SHIFTS];
        for ay in 0..H / AREA {
            for ax in 0..W / AREA {
                let mut spots = Vec::new();
                for y in (ay * AREA..(ay + 1) * AREA).step_by(3) {
                    for x in (ax * AREA..(ax + 1) * AREA).step_by(3) {
                        let i = y * W + x;
                        let Some([u, v]) = self.points[i].and_then(|p| self.at(p)) else { continue };
                        let inside = u > f64::from(REACH + 1) && v > f64::from(REACH + 1) && u < (w as i32 - REACH - 2) as f64 && v < (h as i32 - REACH - 2) as f64;
                        if inside && !ir[i].is_nan() {
                            spots.push((f64::from(ir[i]), u, v));
                        }
                    }
                }
                let n = spots.len() as f64;
                if n < 150.0 {
                    continue;
                }
                let mean = spots.iter().map(|s| s.0).sum::<f64>() / n;
                let spread = spots.iter().map(|s| (s.0 - mean).powi(2)).sum::<f64>() / n;
                if spread.sqrt() < 0.04 {
                    continue;
                }
                for (k, score) in scores.iter_mut().enumerate() {
                    let (dx, dy) = (k % SHIFTS, k / SHIFTS);
                    let (mut a, mut b, mut c) = (0.0, 0.0, 0.0);
                    for &(s, u, v) in &spots {
                        let (u, v) = (u + dx as f64 - f64::from(REACH), v + dy as f64 - f64::from(REACH));
                        let (x, y) = (u as usize, v as usize);
                        let (fx, fy) = (u.fract(), v.fract());
                        let g = |x: usize, y: usize| f64::from(grey[y * w + x]);
                        let g = (g(x, y) * (1.0 - fx) + g(x + 1, y) * fx) * (1.0 - fy) + (g(x, y + 1) * (1.0 - fx) + g(x + 1, y + 1) * fx) * fy;
                        a += g;
                        b += g * g;
                        c += g * (s - mean);
                    }
                    let other = b / n - (a / n).powi(2);
                    *score += (c / n).powi(2) / (spread * (other + 4e-4));
                }
            }
        }
        scores
    }
}

/// The shift with the best score, in half-size pixels, and how much it stands out.
pub fn best(scores: &Scores) -> Option<([f64; 2], f64)> {
    let (k, &top) = scores.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    let (x, y) = (k % SHIFTS, k / SHIFTS);
    if x == 0 || y == 0 || x + 1 == SHIFTS || y + 1 == SHIFTS {
        return None;
    }
    let part = |a: f64, b: f64| if a + b < 2.0 * top { (a - b) / (2.0 * (a + b - 2.0 * top)) } else { 0.0 };
    let dx = part(scores[k - 1], scores[k + 1]);
    let dy = part(scores[k - SHIFTS], scores[k + SHIFTS]);
    let usual = median(&mut scores.clone())?;
    Some(([x as f64 - f64::from(REACH) + dx, y as f64 - f64::from(REACH) + dy], top / usual))
}

/// One picture of each camera, taken at the same time.
pub struct Shot {
    /// As the scanner sends them: right (upside down), left.
    pub ir: [Vec<u8>; 2],
    /// Half-size, upright, three bytes per pixel.
    pub color: Option<Vec<u8>>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict {
    /// The pictures do not show enough to tell.
    Unclear,
    Good,
    /// Off, but turning a camera back makes it good.
    Shifted,
    /// Off in a way that only a calibration with a board can mend.
    Board,
}

/// What the check found. Pixels are those of the full-size pictures.
pub struct Found {
    pub verdict: Verdict,
    /// How far the rows are apart, as it is and with the correction.
    pub rows: Option<f64>,
    pub rows_after: Option<f64>,
    /// How far the colour lies beside the shape, right and down.
    pub color: Option<[f64; 2]>,
    /// How far flat faces are from flat at 300 mm, in mm.
    pub flat: Option<f64>,
    /// The turn of the right camera that was found, in degrees.
    pub tilt: Vec3,
    /// Distances were off as well, clearly enough to correct them.
    pub distance: bool,
    pub better: Option<Calibration>,
    pub matches: usize,
}

/// Rows further apart than this are worth a correction; a good calibration gives about 0.1.
const ROWS: f64 = 0.45;
/// A correction is only offered when the rows then agree this well: a wrong lens can look
/// a little like a turn, and turning the camera for it would spoil the distances.
const MENDED: f64 = 0.35;
/// Nor when it takes a larger turn towards each other than this, in degrees.
const PLAUSIBLE: f64 = 0.35;
/// The same as `ROWS` for the colour picture, which only has to look right.
pub const COLOR: f64 = 4.0;

/// Turns towards each other below this, in degrees, come from the scene as well.
const SCENE: f64 = 0.06;
/// Beyond this it is believed even if the rows do not say so clearly; good calibrations
/// gave up to 0.096.
const SURELY: f64 = 0.1;

/// A turn between the two has to make the rows this much better than they are without it.
const EXPLAINED: f64 = 0.7;

/// How the right camera is turned against the left one in `b` but not in `a`, in degrees
/// about its own axes.
pub fn turn(a: &Calibration, b: &Calibration) -> Vec3 {
    let [a, b] = [a, b].map(|c| relative(&c.ir_left, &c.ir_right).0);
    let d = matmul(&b, &transpose(&a));
    [d[2][1] - d[1][2], d[0][2] - d[2][0], d[1][0] - d[0][1]].map(|v| (v / 2.0).to_degrees())
}

/// The colour camera turned so that its picture moves by `by` pixels of full size.
fn color_moved(c: &Calibration, by: [f64; 2]) -> Calibration {
    let turn = rotation([-by[1] / c.color.fy, by[0] / c.color.fx, 0.0]);
    Calibration { color: Camera { r: matmul(&turn, &c.color.r), t: mul(&turn, c.color.t), ..c.color.clone() }, ..c.clone() }
}

/// Where the colour lies on the shapes, in pixels of full size, if that is clear: both
/// halves of the pictures have to say the same.
fn color_off(calib: &Calibration, sights: &[Sight], shots: &[Shot]) -> Option<[f64; 2]> {
    let each: Vec<Scores> = sights.par_iter().zip(shots).filter_map(|(s, shot)| {
        let (r, t) = relative(&calib.ir_left, &calib.color);
        let camera = Camera { r: matmul(&r, &s.back), t, ..calib.color.clone() };
        Some(Look { points: &s.points, camera: &camera, rgb: shot.color.as_ref()?, ir: &s.left }.scores())
    }).collect();
    let sum = |of: &mut dyn Iterator<Item = &Scores>| of.fold(vec![0.0; SHIFTS * SHIFTS], |mut a, b| { a.iter_mut().zip(b).for_each(|(a, b)| *a += b); a });
    let halves = [0, 1].map(|k| best(&sum(&mut each.iter().skip(k).step_by(2))));
    let [Some(a), Some(b)] = halves else { return None };
    let clear = (a.0[0] - b.0[0]).hypot(a.0[1] - b.0[1]) < 1.5 && a.1.min(b.1) > 1.5;
    best(&sum(&mut each.iter())).filter(|_| clear).map(|b| b.0.map(|v| 2.0 * v))
}

/// Checks a calibration with some pictures. `progress` gets the share done, and stops it by
/// returning false.
pub fn check(calib: &Calibration, shots: &[Shot], progress: &mut dyn FnMut(f64) -> bool) -> Result<Found, String> {
    /// So many patches are needed to say anything.
    const FEWEST: usize = 8000;
    const ROUNDS: usize = 5;
    let steps = (ROUNDS * shots.len()) as f64;
    let mut done = 0.0;
    // `counts` for the share that is done.
    let mut sight = |calib: &Calibration, s: &Shot, counts: bool| {
        done += f64::from(u8::from(counts));
        if !progress((done / steps).min(1.0)) { return Err("stopped".to_string()) }
        depth::sight(calib, &s.ir[0], &s.ir[1])
    };
    let rows_of = |sights: &[Sight]| sights.iter().flat_map(|s| s.rows.iter().copied()).collect::<Vec<_>>();
    let mut sights = shots.iter().map(|s| sight(calib, s, true)).collect::<Result<Vec<_>, _>>()?;
    let f = sights.first().ok_or("no pictures")?.f;
    let rows = rows_apart(&rows_of(&sights), f, [0.0; 3]);
    let first = rows_of(&sights).len();
    let mut now = calib.clone();
    // Rows too far apart match nothing, so look for a turn with which they do.
    if first < 1500 * shots.len() {
        let mut count = |degrees: f64| {
            let some = shots.iter().step_by(shots.len().div_ceil(2)).map(|s| sight(&turned(calib, [degrees.to_radians(), 0.0, 0.0]), s, false).map(|s| s.rows.len()));
            some.sum::<Result<usize, String>>()
        };
        let mut best = (count(0.0)?, 0.0);
        for k in 1..=5 {
            for degrees in [-0.15 * f64::from(k), 0.15 * f64::from(k)] {
                let found = count(degrees)?;
                if found > best.0 {
                    best = (found, degrees);
                }
            }
        }
        now = turned(calib, [best.1.to_radians(), 0.0, 0.0]);
        sights = shots.iter().map(|s| sight(&now, s, false)).collect::<Result<_, _>>()?;
    }
    let mut distance = true;
    let mut held = None;
    for round in 1..ROUNDS {
        // The turn that changes distances shows only once the rows are nearly right.
        let free = round == 2 || round == 3;
        let tilt = |some: &[&Sight]| fit_tilt(&some.iter().flat_map(|s| s.rows.iter().copied()).collect::<Vec<_>>(), if free { 3e-3 } else { 1e-6 });
        let all: Vec<&Sight> = sights.iter().collect();
        let Some(found) = tilt(&all) else {
            distance = false;
            break;
        };
        if round == 2 {
            held = rows_apart(&rows_of(&sights), f, [0.0; 3]);
        }
        let next = turned(&now, found);
        if free {
            let halves = [0, 1].map(|k| tilt(&all.iter().skip(k).step_by(2).copied().collect::<Vec<_>>()));
            distance &= matches!(halves, [Some(a), Some(b)] if (a[1] - b[1]).abs() < 7e-4);
        }
        now = next;
        if round == 3 {
            // What is found differs a little from scene to scene, so a small turn of that
            // kind is not believed.
            let total = turn(calib, &now)[1];
            let explained = matches!((held, rows_apart(&rows_of(&sights), f, found)), (Some(without), Some(with)) if with < EXPLAINED * without);
            distance &= total.abs() > SURELY || total.abs() > SCENE && explained;
            if !distance {
                now = turned(&now, [0.0, -total.to_radians(), 0.0]);
            }
        }
        sights = shots.iter().map(|s| sight(&now, s, true)).collect::<Result<Vec<_>, _>>()?;
    }
    let after = rows_of(&sights);
    let rows_after = rows_apart(&after, f, [0.0; 3]);
    let good = |rows: Option<f64>| rows.is_some_and(|r| r <= ROWS) && !distance;
    let color = color_off(&now, &sights, shots);
    let mut flat: Vec<f64> = sights.par_iter().flat_map_iter(|s| bends(&s.points)).map(f64::abs).collect();
    let tilt = turn(calib, &now);
    // Infrared cameras that are good stay as they are.
    if good(rows) {
        now.ir_right = calib.ir_right.clone();
    }
    if let Some(off) = color.filter(|c| c[0].hypot(c[1]) > COLOR) {
        now = color_moved(&now, off);
        // The rest, measured where the pictures nearly fit.
        now = color_moved(&now, color_off(&now, &sights, shots).unwrap_or_default());
    }
    let verdict = match (rows_after, rows) {
        (None, _) => Verdict::Unclear,
        _ if after.len() < FEWEST => Verdict::Unclear,
        (Some(after), _) if after > ROWS => Verdict::Board,
        (_, rows) if good(rows) && color.is_none_or(|c| c[0].hypot(c[1]) <= COLOR) => Verdict::Good,
        (Some(after), rows) if !good(rows) && (after > MENDED || tilt[1].abs() > PLAUSIBLE) => Verdict::Board,
        _ => Verdict::Shifted,
    };
    Ok(Found {
        verdict, rows, rows_after, color,
        flat: median(&mut flat),
        tilt,
        distance,
        better: (verdict == Verdict::Shifted).then_some(now),
        matches: after.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Smooth noise between 0 and 1.
    fn noise(x: f64, y: f64) -> f64 {
        let at = |i: i64, j: i64| {
            let h = (i.wrapping_mul(374_761_393) ^ j.wrapping_mul(668_265_263)).wrapping_mul(1_274_126_177);
            ((h ^ (h >> 16)) & 0xffff) as f64 / 65535.0
        };
        let (i, j) = (x.floor(), y.floor());
        let (a, b) = (x - i, y - j);
        let (i, j) = (i as i64, j as i64);
        (at(i, j) * (1.0 - a) + at(i + 1, j) * a) * (1.0 - b) + (at(i, j + 1) * (1.0 - a) + at(i + 1, j + 1) * a) * b
    }

    fn camera(place: Vec3, degrees: f64, f: f64) -> Camera {
        let r = transpose(&rotation([0.0, f64::to_radians(degrees), 0.0]));
        Camera { fx: f, fy: f, cx: 640.0, cy: 510.0, dist: [0.0; 5], t: mul(&r, place.map(|v| -v)), r }
    }

    /// How a camera sees a table with two boxes on it, from one pixel to the next `step`.
    /// `dots` is how much the projected ones show. `pass` moves everything along.
    fn picture(c: &Camera, step: usize, dots: f64, pass: f64) -> Vec<u8> {
        let back = transpose(&c.r);
        let from = mul(&back, c.t.map(|v| -v));
        // Tops: depth at the middle, slope, and what they cover.
        let tops = [(290.0, 0.1, [-90.0, -20.0, -70.0, 10.0]), (330.0, 0.0, [10.0, 100.0, -40.0, 60.0]), (400.0, 0.12, [-1e9, 1e9, -1e9, 1e9])];
        (0..WIDTH * HEIGHT / step / step).into_par_iter().map(|i| {
            let off = (step - 1) as f64 / 2.0;
            let (u, v) = ((i % (WIDTH / step) * step) as f64 + off, (i / (WIDTH / step) * step) as f64 + off);
            let [x, y] = crate::solve::ray(c, [u, v]);
            let d = mul(&back, [x, y, 1.0]);
            tops.iter().find_map(|&(z, slope, [x0, x1, y0, y1])| {
                let s = (z + slope * from[0] - from[2]) / (d[2] - slope * d[0]);
                let (x, y) = (from[0] + s * d[0], from[1] + s * d[1]);
                (x > x0 && x < x1 && y > y0 && y < y1).then(|| {
                    let paint = 0.25 + 0.75 * f64::from(u8::from(noise(x / 14.0 + pass + z, y / 14.0) > 0.5));
                    (20.0 + 200.0 * paint * (1.0 - dots + dots * noise(x / 0.9 + pass, y / 0.9))) as u8
                })
            }).unwrap()
        }).collect()
    }

    fn cameras() -> Calibration {
        let mut left = camera([-80.0, 0.0, 0.0], 11.0, 1200.0);
        left.dist = [-0.08, 0.1, 0.0, 0.0, 0.0];
        Calibration { ir_left: left, ir_right: camera([80.0, 0.0, 0.0], -11.0, 1210.0), color: camera([0.0, -30.0, 5.0], 0.0, 1150.0) }
    }

    fn shots(c: &Calibration) -> Vec<Shot> {
        (0..2).map(|k| {
            let pass = f64::from(k) * 7.3;
            let mut right = picture(&c.ir_right, 1, 0.7, pass);
            right.reverse();
            Shot { ir: [right, picture(&c.ir_left, 1, 0.7, pass)], color: Some(picture(&c.color, 2, 0.0, pass).into_iter().flat_map(|v| [v; 3]).collect()) }
        }).collect()
    }

    /// The pictures come from cameras that are known; the calibration to check is that, or
    /// has a mistake in it.
    #[test]
    fn tells_good_from_spoiled_and_mends_it() {
        let truth = cameras();
        let shots = shots(&truth);
        let mut looked = 0;
        let mut ask = |c: &Calibration| check(c, &shots, &mut |_| { looked += 1; true }).unwrap();
        let say = |what: &str, f: &Found| println!("{what}: {:?} rows {:?} -> {:?}, colour {:?}, flat {:?}, turn {:.3?}, {} patches", f.verdict, f.rows, f.rows_after, f.color, f.flat, f.tilt, f.matches);

        let good = ask(&truth);
        say("good", &good);
        assert_eq!(good.verdict, Verdict::Good);
        assert!(good.rows.unwrap() < 0.1 && good.better.is_none() && good.flat.unwrap() < 0.05);
        assert!(good.color.unwrap().iter().all(|v| v.abs() < 1.0));

        for turn in [[0.1, -0.15, 0.05], [-0.4, 0.0, 0.0], [0.0, 0.15, 0.0]] {
            let found = ask(&turned(&truth, turn.map(f64::to_radians)));
            say(&format!("turned by {turn:?}"), &found);
            assert_eq!(found.verdict, Verdict::Shifted);
            let better = found.better.unwrap();
            let off = crate::solve::apart(&truth, &better, 300.0);
            println!("   distances at 300 mm then off by {:.2} mm, rows by {:.2} px", off[0], off[2]);
            assert!(off[0].abs() < 0.3 && off[2] < 0.15, "{off:?}");
        }

        let mut spoiled = truth.clone();
        spoiled.ir_right.fx *= 1.006;
        spoiled.ir_right.fy *= 1.006;
        let found = ask(&spoiled);
        say("wrong focal length", &found);
        assert!(found.verdict == Verdict::Board && found.better.is_none());

        let found = ask(&color_moved(&truth, [9.0, -6.0]));
        say("colour camera turned", &found);
        let off = found.color.unwrap();
        assert!(found.verdict == Verdict::Shifted && (off[0] + 9.0).abs() < 1.0 && (off[1] - 6.0).abs() < 1.0, "{off:?}");
        let better = found.better.unwrap();
        let place = |c: &Calibration| c.color.project(std::array::from_fn(|k| mul(&c.color.r, [10.0, 20.0, 350.0])[k] + c.color.t[k]));
        let (a, b) = (place(&truth), place(&better));
        assert!((a.0 - b.0).hypot(a.1 - b.1) < 1.0, "{a:?} {b:?}");
        assert_eq!(better.ir_right.r, truth.ir_right.r, "the infrared cameras were good");
        assert!(looked > 0);
    }

    #[test]
    fn a_blank_wall_says_nothing() {
        let blank = Shot { ir: [vec![90; WIDTH * HEIGHT], vec![90; WIDTH * HEIGHT]], color: None };
        let found = check(&cameras(), &[blank], &mut |_| true).unwrap();
        assert!(found.verdict == Verdict::Unclear && found.better.is_none() && found.color.is_none());
        assert!(check(&cameras(), &[], &mut |_| true).is_err());
    }

    #[test]
    fn blurring_leaves_out_what_is_unknown() {
        let image = [1.0, 2.0, 3.0, f32::NAN, 5.0, 6.0, 7.0, 8.0, 9.0];
        let out = blurred(&image, (3, 3), 1);
        assert!((out[4] - (1.0 + 2.0 + 3.0 + 5.0 + 6.0 + 7.0 + 8.0 + 9.0) / 8.0).abs() < 1e-5, "{out:?}");
        assert!((out[0] - (1.0 + 2.0 + 5.0) / 3.0).abs() < 1e-5, "{out:?}");
    }
}
