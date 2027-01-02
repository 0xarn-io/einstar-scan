//! Why has a picture no depth somewhere? Answered for infrared pairs that were kept: what is a fault
//! of the matching, and what the two cameras could not have seen.

use std::path::Path;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::Calibration;
use crate::capture::write_png;
use crate::depth::{self, fit_tilt, Explained, Live, Why, USUAL_TILT};
use crate::frames::{Notes, Recording};
use crate::pairs::{self, Of};
use crate::planes::normalize;
use crate::track::{dot, Pose, Surface};

const W: usize = Live::SIZE.0;
const H: usize = Live::SIZE.1;
/// Pairs looked at in a folder, evenly chosen.
const MOST: usize = 12;
/// Frames of the scan that tell what is there.
const OTHERS: usize = 60;
/// Other frames agree on a place when they have it within so many mm.
const AGREE: f32 = 1.5;
/// Depth further than this from where the scan has the surface does not fit it, in mm.
const OFF: f64 = 3.0;
/// From this angle on, between the surface and looking at it squarely, depth gets rare.
const STEEP: f64 = 60.0;
/// The two views are compared in windows that reach so far.
const REACH: usize = 5;
/// So near to the end of the right picture the windows are cut off.
const MARGIN: i64 = 8;
/// Two windows look alike from this much on, where 1 is the same. Dots that have nothing to do with
/// each other reach 0.6 somewhere along a row.
const ALIKE: f32 = 0.75;
/// Brightness that varies less in such a window, of 255, is mostly noise.
const PLAIN: f32 = 2.0;
/// At this brightness the camera has reached its limit.
const WHITE: f32 = 250.0;
/// Where angles are told apart, in degrees.
const ANGLES: [f64; 8] = [0.0, 40.0, 50.0, 60.0, 65.0, 70.0, 75.0, 90.0];

/// What lies behind a pixel without depth: its name, the colour in the picture, and that colour's name.
const CAUSES: [(&str, [u8; 3], &str); 10] = [
    ("too bright for the camera", [255, 255, 0], "yellow"),
    ("nearer or further than is looked for, or than the scan takes", [150, 75, 0], "brown"),
    ("outside of the right camera's picture", [0, 90, 255], "blue"),
    ("hidden from the right camera by something before it", [0, 220, 255], "light blue"),
    ("matched, but the patch is too small to be trusted", [0, 200, 0], "green"),
    ("nothing to compare: dark, or without dots", [150, 0, 200], "violet"),
    ("seen from a low angle, 60 degrees or more", [255, 140, 0], "orange"),
    ("beside an edge, where near and far mix", [255, 150, 200], "pink"),
    ("nothing in the right picture looks like it: most often hidden there by a side that only the right camera sees", [255, 0, 255], "magenta"),
    ("no clear match, and none of the above", [255, 0, 0], "red"),
];
const BRIGHT: u8 = 0;
const RANGE: u8 = 1;
const OUTSIDE: u8 = 2;
const HIDDEN: u8 = 3;
const SMALL: u8 = 4;
const DARK: u8 = 5;
const LOW: u8 = 6;
const EDGE: u8 = 7;
const ALONE: u8 = 8;
const OPEN: u8 = 9;
const FOUND: u8 = 254;
/// The left camera does not see there either.
const UNSEEN: u8 = 255;

/// The surface that is there as far as it is known: how far away, and how steeply it is seen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct There {
    z: f64,
    /// Degrees from looking at it squarely.
    angle: Option<f64>,
}

/// Mean and spread of the brightness around each pixel, and the share of it that is white.
fn around(left: &[f32]) -> Vec<(f32, f32)> {
    (0..W * H).into_par_iter().map(|i| {
        let (x, y) = (i % W, i / W);
        let (mut n, mut sum, mut squares, mut white) = (0.0f32, 0.0, 0.0, 0.0);
        for y in y.saturating_sub(REACH)..(y + REACH + 1).min(H) {
            for v in left[y * W..][x.saturating_sub(REACH)..(x + REACH + 1).min(W)].iter().filter(|v| **v >= 0.0) {
                (n, sum, squares) = (n + 1.0, sum + v, squares + v * v);
                white += f32::from(u8::from(*v >= WHITE));
            }
        }
        if n == 0.0 { (0.0, 0.0) } else { ((squares / n - (sum / n).powi(2)).max(0.0).sqrt(), white / n) }
    }).collect()
}

/// Nearest known disparities to both sides in each row, and how far those are: what lies between is
/// taken from there when nothing else tells. Of two that are far apart the further one goes on behind
/// the nearer.
fn between(d: &[f32], row: usize, e: &Explained) -> Vec<(Option<There>, bool)> {
    let d = &d[row * W..][..W];
    let mut out = vec![(None, false); W];
    let mut x = 0;
    while x < W {
        if !d[x].is_nan() {
            x += 1;
            continue;
        }
        let from = x;
        while x < W && d[x].is_nan() {
            x += 1;
        }
        let (before, after) = (from.checked_sub(1).map(|k| f64::from(d[k])), d.get(x).map(|v| f64::from(*v)));
        for (k, out) in out.iter_mut().enumerate().take(x).skip(from) {
            *out = match (before, after) {
                (Some(a), Some(b)) => {
                    let wide = (x - from + 1) as f64;
                    let share = (k - from + 1) as f64 / wide;
                    if (a - b).abs() > 1.0 + wide {
                        // A step. Close to it both sides are in the window.
                        (Some(There { z: e.depth_at(a.min(b)), angle: None }), x - from <= 3 * REACH)
                    } else {
                        let [f, cx, _] = e.lens();
                        let at = |k: f64, d: f64| { let z = e.depth_at(d); [(k - cx) * z / f, z] };
                        let (p, q) = (at(from as f64 - 1.0, a), at(x as f64, b));
                        let (along, middle) = ([q[0] - p[0], q[1] - p[1]], [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0]);
                        let sine = (along[0] * middle[1] - along[1] * middle[0]).abs() / (along[0].hypot(along[1]) * middle[0].hypot(middle[1])).max(1e-9);
                        (Some(There { z: e.depth_at(a + (b - a) * share), angle: Some(sine.min(1.0).acos().to_degrees()) }), false)
                    }
                }
                (a, b) => (a.or(b).map(|d| There { z: e.depth_at(d), angle: None }), false),
            };
        }
    }
    out
}

/// Whether the right picture has anything in this row that looks like what the left one has here.
fn alike(e: &Explained, x: usize, y: usize) -> bool {
    const SIDE: usize = 7;
    const UP: usize = 5;
    const N: usize = (2 * SIDE + 1) * (2 * UP + 1);
    if x < SIDE || y < UP || x + SIDE >= W || y + UP >= H {
        return true;
    }
    // Without its mean, and as long as 1. None where the camera sees nothing or nothing varies.
    let window = |v: &[f32], x: usize| {
        let mut w = [0.0f32; N];
        for (row, w) in w.chunks_mut(2 * SIDE + 1).enumerate() {
            w.copy_from_slice(&v[(y + row - UP) * W + x - SIDE..][..2 * SIDE + 1]);
        }
        let mean = w.iter().sum::<f32>() / N as f32;
        let seen = w.iter().all(|v| *v >= 0.0);
        w.iter_mut().for_each(|v| *v -= mean);
        let long = w.iter().map(|v| v * v).sum::<f32>().sqrt();
        (seen && long > 1.0).then(|| w.map(|v| v / long))
    };
    let Some(here) = window(&e.left, x) else { return true };
    let [near, far] = Explained::RANGE.map(|z| x as f64 - e.disparity_at(z));
    (near.max(SIDE as f64) as usize..(far.max(0.0) as usize + 1).min(W - SIDE)).any(|xr| window(&e.right, xr).is_some_and(|there| here.iter().zip(there).map(|(a, b)| a * b).sum::<f32>() > ALIKE))
}

/// Why each pixel has no depth. What `known` has comes before what its neighbours suggest.
fn causes(e: &Explained, known: Option<&[Option<There>]>, limits: [f64; 2]) -> Vec<u8> {
    let bright = around(&e.left);
    let mut out = vec![UNSEEN; W * H];
    out.par_chunks_mut(W).enumerate().for_each(|(y, out)| {
        let guessed = between(&e.disparity, y, e);
        let row = |i: usize| y * W + i;
        // What the right camera sees of this row: the nearest thing at each of its pixels.
        let mut front = vec![f64::MIN; W];
        for x in 0..W {
            let d = e.disparity[row(x)];
            let known = known.and_then(|k| k[row(x)]).map(|t| e.disparity_at(t.z));
            for d in (!d.is_nan()).then_some(f64::from(d)).into_iter().chain(known) {
                let at = (x as f64 - d).round();
                if (0.0..W as f64).contains(&at) {
                    front[at as usize] = front[at as usize].max(d);
                }
            }
        }
        for x in 0..W {
            let i = row(x);
            let why = match e.why[i] {
                None => {
                    let z = e.depth_at(f64::from(e.disparity[i]));
                    out[x] = if (limits[0]..=limits[1]).contains(&z) { FOUND } else { RANGE };
                    continue;
                }
                Some(Why::Unseen) => continue,
                Some(why) => why,
            };
            let (spread, white) = bright[i];
            let (guess, step) = guessed[x];
            let there = known.and_then(|k| k[i]).or(guess);
            let at = there.map(|t| (e.disparity_at(t.z), t));
            let wide = f64::from(e.wide[i]);
            let inside = |k: i64| (0..W as i64).contains(&k) && e.right[y * W + k as usize] >= 0.0;
            out[x] = if white > 0.25 {
                BRIGHT
            } else if !wide.is_nan() && !(limits[0]..=limits[1]).contains(&e.depth_at(wide)) && known.and_then(|k| k[i]).is_none_or(|t| !(limits[0]..=limits[1]).contains(&t.z)) {
                RANGE
            } else if at.is_some_and(|(d, _)| { let xr = (x as f64 - d).round() as i64; !inside(xr - MARGIN) || !inside(xr + MARGIN) }) || at.is_none() && (why == Why::Outside || (x as f64) < e.disparity_at(Explained::RANGE[1])) {
                OUTSIDE
            } else if at.is_some_and(|(d, _)| {
                let xr = (x as f64 - d).round() as usize;
                front[xr.saturating_sub(1)..(xr + 2).min(W)].iter().any(|f| *f > d + 2.0)
            }) {
                HIDDEN
            } else if why == Why::Small {
                SMALL
            } else if spread < PLAIN {
                DARK
            } else if at.is_some_and(|(_, t)| t.angle.is_some_and(|a| a >= STEEP)) {
                LOW
            } else if step {
                EDGE
            } else if !alike(e, x, y) {
                ALONE
            } else {
                OPEN
            };
        }
    });
    out
}

/// A frame of the scan as seen from `here`: how far away each pixel is, and which way it faces.
fn seen_from(surface: &Surface, to_here: &Pose, lens: [f64; 3]) -> Vec<(f32, [f32; 3])> {
    let mut out = vec![(f32::INFINITY, [0.0; 3]); W * H];
    let ([f, cx, cy], [g, gx, gy]) = (surface.lens, lens);
    for (i, &z) in surface.depth.iter().enumerate().filter(|(i, _)| surface.facing[*i] > 0.0) {
        let z = f64::from(z);
        let p = to_here.apply([((i % surface.size.0) as f64 - cx) * z / f, ((i / surface.size.0) as f64 - cy) * z / f, z]);
        let n = Pose { t: [0.0; 3], ..*to_here }.apply(surface.normals[i].map(f64::from));
        // The back of something is not what is seen.
        if p[2] <= 0.0 || dot(n, p) >= 0.0 {
            continue;
        }
        let (x, y) = (p[0] * g / p[2] + gx, p[1] * g / p[2] + gy);
        // On all pixels around, or there would be gaps where that frame was taken from further away.
        for (x, y) in [(x.floor(), y.floor()), (x.ceil(), y.floor()), (x.floor(), y.ceil()), (x.ceil(), y.ceil())] {
            if (0.0..W as f64).contains(&x) && (0.0..H as f64).contains(&y) {
                let k = y as usize * W + x as usize;
                if (p[2] as f32) < out[k].0 {
                    out[k] = (p[2] as f32, n.map(|v| v as f32));
                }
            }
        }
    }
    out
}

/// What the other frames of the scan found where this one looked: the nearest surface that two of them have.
fn from_scan((recording, notes): &(Recording, Notes), of: &Of, lens: [f64; 3]) -> Result<Option<Vec<Option<There>>>, String> {
    // The camera's numbers begin anew each time it is switched on, so the place has to be the same, too.
    let Some(was) = of.pose else { return Ok(None) };
    let same = |p: Option<Pose>| p.is_some_and(|p| (0..3).all(|k| (p.t[k] - was.t[k]).abs() < 1e-6 && (0..3).all(|j| (p.r[k][j] - was.r[k][j]).abs() < 1e-9)));
    let poses = recording.poses(notes);
    let mut this = None;
    for i in (0..recording.len()).filter(|&i| poses[i].is_some()) {
        if recording.id(i)? != of.id {
            continue;
        }
        let f = recording.read(i)?;
        if f.run == of.run && same(f.pose) {
            this = Some(i);
        }
    }
    let Some((this, here)) = this.and_then(|i| Some((i, poses[i]?))) else { return Ok(None) };
    let others: Vec<(usize, Pose)> = poses.iter().enumerate().filter(|(i, _)| *i != this).filter_map(|(i, p)| Some((i, (*p)?))).collect();
    let picked: Vec<_> = others.iter().step_by(others.len().div_ceil(OTHERS).max(1)).collect();
    let back = here.inverse();
    // One that cannot be read is missed little among so many.
    let all: Vec<_> = picked.par_iter().filter_map(|(i, pose)| {
        let f = recording.read(*i).ok()?;
        Some(seen_from(&Surface::new(&f.depth, f.size, f.lens, Explained::RANGE, 1), &back.after(pose), lens))
    }).collect();
    Ok(Some((0..W * H).into_par_iter().map(|i| {
        let mut here: Vec<_> = all.iter().map(|v| v[i]).filter(|v| v.0.is_finite()).collect();
        here.sort_by(|a, b| a.0.total_cmp(&b.0));
        let first = here.windows(2).position(|w| w[1].0 - w[0].0 < AGREE)?;
        let near: Vec<_> = here[first..].iter().take_while(|v| v.0 - here[first].0 < AGREE).collect();
        let n = near.iter().fold([0.0; 3], |s, v| std::array::from_fn(|k| s[k] + f64::from(v.1[k])));
        let [f, cx, cy] = lens;
        let ray = normalize([((i % W) as f64 - cx) / f, ((i / W) as f64 - cy) / f, 1.0]);
        let z = f64::from(near[near.len() / 2].0);
        Some(There { z, angle: Some((-dot(normalize(n), ray)).clamp(0.0, 1.0).acos().to_degrees()) })
    }).collect()))
}

fn percent(n: usize, of: usize) -> f64 {
    (n as f64 / of.max(1) as f64 * 1000.0).round() / 10.0
}

/// How many of these pixels are which, as shares of all of them.
fn shares(causes: &[u8], which: impl Fn(usize) -> bool) -> (usize, Value) {
    let mut n = [0usize; CAUSES.len()];
    let (mut all, mut found) = (0, 0);
    for (_, &c) in causes.iter().enumerate().filter(|(i, c)| **c != UNSEEN && which(*i)) {
        all += 1;
        match n.get_mut(c as usize) {
            Some(n) => *n += 1,
            None => found += 1,
        }
    }
    let without: serde_json::Map<_, _> = CAUSES.iter().zip(n).filter(|(_, n)| *n > 0).map(|(c, n)| (c.0.to_string(), json!(percent(n, all)))).collect();
    (all, json!({ "pixels": all, "with_depth_percent": percent(found, all), "without_percent": without }))
}

/// Shares of the pixels that the left camera sees, and with `known` the same by how steeply they are seen.
fn told(e: &Explained, causes: &[u8], known: Option<&[Option<There>]>) -> Value {
    let (all, mut told) = shares(causes, |_| true);
    let said = Why::ALL[1..].iter().map(|w| (format!("{w:?}"), json!(percent(e.why.iter().filter(|v| **v == Some(*w)).count(), all)))).collect::<serde_json::Map<_, _>>();
    told["matching_said_percent"] = said.into();
    if let Some(known) = known {
        told["by_angle"] = ANGLES.windows(2).map(|a| {
            let at = |i: usize| known[i].filter(|t| t.angle.is_some_and(|v| (a[0]..a[1]).contains(&v)));
            let (all, mut told) = shares(causes, |i| at(i).is_some());
            // Nearer than the scan has a surface, or beyond it: wrong, or the other frames saw something else there.
            let off = (0..W * H).filter(|&i| causes[i] == FOUND && at(i).is_some_and(|t| (e.depth_at(f64::from(e.disparity[i])) - t.z).abs() > OFF)).count();
            told["depth_off_the_scan_percent"] = json!(percent(off, all));
            told["degrees"] = json!(a);
            told
        }).collect::<Vec<_>>().into();
    }
    told
}

/// The left picture as it is, and beside it the same with every pixel without depth in the colour of its cause.
fn draw(e: &Explained, causes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 * W * H);
    // Infrared pictures are mostly dark.
    let light = |v: f32| (v.max(0.0) / 255.0).sqrt() * 255.0;
    for y in 0..H {
        out.extend(e.left[y * W..][..W].iter().flat_map(|v| [light(*v) as u8; 3]));
        out.extend(e.left[y * W..][..W].iter().zip(&causes[y * W..]).flat_map(|(v, c)| match CAUSES.get(*c as usize) {
            Some(cause) => cause.1.map(|t| (f32::from(t) * (0.45 + 0.55 * light(*v) / 255.0)) as u8),
            None => [light(*v) as u8; 3],
        }));
    }
    out
}

/// Looks at the pairs in `dir`, or at the one that the picture `dir` belongs to, and puts the pictures into `out`.
pub fn run(dir: &Path, calibration: Option<&Calibration>, scan: Option<&Path>, out: &Path) -> Result<Value, String> {
    let (dir, only) = if dir.is_file() {
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        let stem = ["_ir0.png", "_ir1.png", ".json"].iter().find_map(|end| name.strip_suffix(end)).ok_or("Give a folder, or a picture that ends in _ir0.png or _ir1.png")?;
        (dir.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")), Some(stem.to_string()))
    } else {
        (dir, None)
    };
    if calibration.is_some() && scan.is_some() {
        return Err("--of-scan goes with pictures that were kept during that scan. Those need no --calibration".into());
    }
    let recorded = scan.map(|dir| Ok::<_, String>((Recording::open(dir)?, Notes::load(dir)?))).transpose()?;
    let limits = recorded.as_ref().and_then(|r| r.1.range).unwrap_or(Explained::RANGE);
    let all = depth::list(dir)?;
    // Without what they were seen with, pictures beside such ones are not whole: the program ended just then.
    let kept = all.iter().any(|stem| dir.join(format!("{stem}.json")).exists());
    let stems: Vec<String> = match only {
        Some(stem) => vec![stem],
        None => all.iter().step_by(all.len().div_ceil(MOST)).cloned().collect(),
    };
    // For pictures that say nothing of it, how far the cameras have shifted is found as in a scan.
    let mut shifted = None;
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let (mut frames, mut damaged) = (Vec::new(), Vec::new());
    for stem in &stems {
        let whole = depth::read_pair(dir, stem).and_then(|pair| match pairs::about(dir, stem)? {
            None if kept => Err(format!("{stem}: this frame was not written to its end")),
            about => Ok((pair, about)),
        });
        let ((right, left), about) = match whole {
            Ok(whole) => whole,
            // The others still tell something.
            Err(why) if stems.len() > 1 => {
                damaged.push(why);
                continue;
            }
            Err(why) => return Err(why),
        };
        let (calib, tilt) = match (&about, calibration) {
            (Some((seen, _)), None) => (&seen.calibration, seen.tilt.unwrap_or_default()),
            (_, Some(calib)) => {
                if shifted.is_none() {
                    let mut rows = Vec::new();
                    for (right, left) in all.iter().filter_map(|stem| depth::read_pair(dir, stem).ok()).take(5) {
                        rows.extend(depth::sight(calib, &right, &left)?.rows);
                    }
                    shifted = Some(fit_tilt(&rows, USUAL_TILT).unwrap_or_default());
                }
                (calib, shifted.unwrap_or_default())
            }
            (None, None) => return Err(format!("{stem}: these pictures were not kept during a scan, so --calibration is needed")),
        };
        let e = Explained::of(calib, tilt, &right, &left)?;
        let known = match (&recorded, &about) {
            (Some(scan), Some((_, of))) => from_scan(scan, of, e.lens())?,
            (Some(_), None) => return Err(format!("{stem}: these pictures were not kept during a scan, so --of-scan does not go with them")),
            (None, _) => None,
        };
        let causes = causes(&e, known.as_deref(), limits);
        let file = out.join(format!("{stem}_missing.png"));
        write_png(&file, 2 * W, H, png::ColorType::Rgb, &draw(&e, &causes))?;
        let mut told = told(&e, &causes, known.as_deref());
        told["frame"] = json!(stem);
        told["picture"] = json!(file.display().to_string());
        if let Some((seen, of)) = &about {
            (told["exposure_set_us"], told["id"], told["joined"]) = (json!(seen.exposure), json!(of.id), json!(of.pose.is_some()));
        }
        if scan.is_some() && known.is_none() {
            told["of_scan"] = json!("This frame is not in the model of that scan, so nothing is known from there");
        }
        frames.push(told);
    }
    Ok(json!({ "colours": CAUSES.iter().map(|c| (c.2.to_string(), json!(c.0))).collect::<serde_json::Map<_, _>>(), "frames": frames, "damaged": damaged }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibration::{mul, transpose, Camera};
    use crate::capture::{HEIGHT, WIDTH};
    use crate::depth::tests::{camera, texture};

    /// A wall 300 mm away with a dark spot, and a block 50 mm before it.
    fn picture(c: &Camera) -> Vec<u8> {
        let back = transpose(&c.r);
        let centre = mul(&back, c.t.map(|v| -v));
        let ray = |u: usize, v: usize| mul(&back, [(u as f64 - c.cx) / c.fx, (v as f64 - c.cy) / c.fy, 1.0]);
        // The dark spot shows nothing but the noise of each camera.
        let noise = |i: usize| (texture(i as f64 * 1.2, c.t[0]) / 86.0) as u8;
        (0..WIDTH * HEIGHT).map(|i| {
            let d = ray(i % WIDTH, i / WIDTH);
            let at = |z: f64| [0, 1].map(|k| centre[k] + (z - centre[2]) / d[2] * d[k]);
            let (near, [x, y]) = (at(250.0), at(300.0));
            if near.iter().all(|v| v.abs() < 20.0) {
                texture(near[0] + 500.0, near[1]) as u8
            } else if (x - 10.0).abs() < 15.0 && (y - 60.0).abs() < 12.0 {
                8 + noise(i)
            } else {
                texture(x, y) as u8
            }
        }).collect()
    }

    #[test]
    fn tells_why_there_is_no_depth() {
        let (left, right) = (camera(-80.0, -11.0, 650.0), camera(80.0, 11.0, 630.0));
        let calib = Calibration { color: left.clone(), ir_left: left.clone(), ir_right: right.clone() };
        let ir0: Vec<u8> = picture(&right).into_iter().rev().collect();
        let e = Explained::of(&calib, [0.0; 3], &ir0, &picture(&left)).unwrap();
        let to_view = |p: [f64; 3]| {
            // The view looks straight at the wall, from where the left camera is.
            let [f, cx, cy] = e.lens();
            (((p[1]) * f / p[2] + cy).round() as usize) * W + ((p[0] + 80.0) * f / p[2] + cx).round() as usize
        };
        let found = causes(&e, None, Explained::RANGE);
        let most = |x: f64, y: f64| {
            let near: Vec<u8> = (-2..=2).flat_map(|dx| (-2..=2).map(move |dy| (dx, dy))).map(|(dx, dy)| found[to_view([x + f64::from(dx), y + f64::from(dy), 300.0])]).collect();
            (0..=u8::MAX).max_by_key(|c| near.iter().filter(|n| *n == c).count()).unwrap()
        };
        assert_eq!(most(60.0, 0.0), FOUND);
        assert_eq!(most(10.0, 60.0), DARK);
        // The right camera looks past the block from the other side: left of it, it does not see the wall.
        assert_eq!(most(-35.0, 0.0), HIDDEN);
        assert_eq!(found.iter().zip(&e.disparity).filter(|(c, d)| (**c == FOUND) == d.is_nan()).count(), 0);
        let (seen, told) = shares(&found, |_| true);
        println!("{told}");
        assert!(seen > W * H / 2 && told["with_depth_percent"].as_f64().unwrap() > 50.0);
        // What the right camera does not reach lies at one side, and that is most of the rest.
        let outside = (0..W * H).filter(|i| found[*i] == OUTSIDE).map(|i| i % W).collect::<Vec<_>>();
        println!("{} outside, up to column {:?}", outside.len(), outside.iter().max());
        assert!(outside.len() > 5000);
        assert_eq!(draw(&e, &found).len(), 6 * W * H);
    }
}
