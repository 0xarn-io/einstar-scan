//! A handful of the colour photos a scan keeps, for somebody who has never seen the object: the
//! sharp ones that together show the most of it, each with the place of the camera.

use rayon::prelude::*;

use crate::bake;
use crate::calibration::{mul, Camera, Vec3};
use crate::capture;
use crate::edit::Scaled;
use crate::frames::Recording;
use crate::mesh::{direction, position};
use crate::parts::Model;
use crate::refine::Progress;
use crate::scan::{half_size, PICTURE};
use crate::track::{dot, Pose};

/// Places on the surface that are looked at, to tell what a photo shows.
const PLACES: usize = 4000;
/// A photo has to add this share of what the best one shows.
const WORTH: f64 = 0.02;
/// A place that was filled in counts as this share of a scanned one. Not nothing: a photo is all
/// there is to know of it.
const FILLED: f64 = 0.25;
/// Around the object in a cropped photo, as a share of its larger side, and in pixels.
const MARGIN: (f64, f64) = (0.08, 8.0);
/// Smaller ones show nothing that could be made out.
const LEAST: usize = 48;

/// A photo without the bend of its lens, and turned so that up is up. A place `q` in front of
/// the camera (x right, y down, z ahead) shows at `f * q.x / q.z + c[0]` and
/// `f * q.y / q.z + c[1]`, where whole numbers are the middles of pixels.
pub struct Taken {
    pub size: [usize; 2],
    pub rgb: Vec<u8>,
    pub f: f64,
    pub c: [f64; 2],
    /// From the camera to the levelled space. If the mesh was stretched, its directions are
    /// neither square to each other nor of length 1, and a place still shows where they say.
    pub from: Pose,
    /// The place on the surface in the middle of it.
    pub shows: Option<Vec3>,
}

/// How well a photo shows a place on the surface, 0 if it does not. What stands in front of it
/// is not looked at.
fn seen(to_camera: &Pose, eye: Vec3, lens: &Camera, sharp: f64, (at, way): &(Vec3, Vec3)) -> f64 {
    let back: Vec3 = std::array::from_fn(|k| eye[k] - at[k]);
    let far = dot(back, back).sqrt().max(1.0);
    let facing = dot(back, *way) / far;
    if facing < 0.2 || bake::pixel(lens, to_camera.apply(*at)).is_none() {
        return 0.0;
    }
    facing.min(0.8) * sharp * (300.0 / far).min(1.0)
}

/// Up to `most` photos that show the most of the model between them, best first. With `cropped`
/// only what is around the model in each. `poses` are the places of the frames in its space,
/// before it was `scaled`. `made_up` tells of each triangle whether it was filled in, and is
/// empty when that is not known; what was scanned is shown first.
#[allow(clippy::too_many_arguments)]
pub fn choose(recording: &Recording, poses: &[Option<Pose>], m: &Model, scaled: Option<&Scaled>, made_up: &[bool], most: usize, cropped: bool, progress: Progress) -> Result<Vec<Taken>, String> {
    let all = bake::apart(recording, poses, &mut *progress)?;
    let corners = &m.mesh().corners;
    let surface: Vec<(Vec3, Vec3)> = corners.iter().step_by(corners.len() / PLACES + 1).map(|c| (position(c, m.spacing), direction(c).map(f64::from))).collect();
    // The photos show the thing as large as it was.
    let surface = match scaled {
        Some(s) => s.undone(&surface.iter().map(|p| p.0).collect::<Vec<_>>()).into_iter().zip(surface).map(|(at, p)| (at, s.faced(p.1))).collect(),
        None => surface,
    };
    let mut scanned = vec![made_up.is_empty(); corners.len()];
    m.mesh().triangles.iter().zip(made_up).filter(|t| !t.1).flat_map(|t| t.0).for_each(|i| scanned[*i as usize] = true);
    let counts: Vec<f64> = scanned.iter().step_by(corners.len() / PLACES + 1).map(|s| if *s { 1.0 } else { FILLED }).collect();
    let first = recording.read(all[0].1)?.camera;
    let (lens, to_color) = (half_size(&first), Pose { r: first.r, t: first.t });
    let sharpest = all.iter().map(|g| f64::from(g.2)).fold(1e-6, f64::max);
    let worth: Vec<Vec<f64>> = all.par_iter().map(|(pose, _, sharp)| {
        let to_camera = to_color.after(&pose.inverse());
        let eye = to_camera.inverse().t;
        surface.iter().zip(&counts).map(|(p, count)| count * seen(&to_camera, eye, &lens, (f64::from(*sharp) / sharpest).sqrt(), p)).collect()
    }).collect();
    // The next one is always that which shows most places better than those there are.
    let (mut best, mut chosen, mut top) = (vec![0.0f64; surface.len()], Vec::new(), 0.0);
    while chosen.len() < most {
        let gain = |w: &Vec<f64>| w.iter().zip(&best).map(|(w, b)| (w - b).max(0.0)).sum::<f64>();
        let Some((i, more)) = worth.par_iter().enumerate().map(|(i, w)| (i, gain(w))).max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0))) else { break };
        top = f64::max(top, more);
        if more <= WORTH * top || more <= 0.0 {
            break;
        }
        best.iter_mut().zip(&worth[i]).for_each(|(b, w)| *b = b.max(*w));
        chosen.push(all[i].1);
    }
    let mut out = Vec::new();
    for (n, i) in chosen.iter().enumerate() {
        if !progress("Reading photos", n as f64 / chosen.len() as f64) {
            return Err(crate::refine::STOPPED.into());
        }
        let frame = recording.read(*i)?;
        let (Some(pose), Some(mut rgb)) = (poses[*i], frame.color) else { continue };
        capture::balance(&mut rgb);
        let from = pose.after(&Pose { r: frame.camera.r, t: frame.camera.t }.inverse());
        out.extend(straight(&rgb, &half_size(&frame.camera), &from, m, scaled, &surface, cropped));
    }
    Ok(out)
}

/// What the mesh has at each pixel of a photo: 0 nothing, 1 what was scanned, 2 what was filled
/// in. `corners` are in the levelled space, as the photo's camera is.
pub fn measured(p: &Taken, corners: &[Vec3], triangles: &[[u32; 3]], made_up: &[bool]) -> Vec<u8> {
    let [right, down, ahead]: [Vec3; 3] = std::array::from_fn(|k| p.from.r.map(|row| row[k]));
    let at: Vec<([f32; 2], f32)> = corners.par_iter().map(|c| {
        let q: Vec3 = std::array::from_fn(|k| c[k] - p.from.t[k]);
        let far = dot(q, ahead);
        ([(p.f * dot(q, right) / far + p.c[0]) as f32, (p.f * dot(q, down) / far + p.c[1]) as f32], far as f32)
    }).collect();
    let mut shown = vec![0u8; p.size[0] * p.size[1]];
    // One by the distance, as that is what runs straight across a picture.
    let mut nearest = vec![0f32; shown.len()];
    for (t, made_up) in triangles.iter().zip(made_up) {
        let t = t.map(|i| at[i as usize]);
        if t.iter().any(|c| c.1 < 1.0) {
            continue;
        }
        bake::fill(t.map(|c| c.0), (p.size[0], p.size[1]), |i, part| {
            let near = (0..3).map(|k| part[k] / t[k].1).sum::<f32>();
            if near > nearest[i] {
                (nearest[i], shown[i]) = (near, 1 + u8::from(*made_up));
            }
        });
    }
    shown
}

/// The scanner's pictures are dark. The same for all three colours, so that they stay what they are.
fn brighten(rgb: &mut [u8]) {
    let mut count = [0usize; 256];
    rgb.chunks_exact(3).for_each(|p| count[usize::from(p[0].max(p[1]).max(p[2]))] += 1);
    let mut left = rgb.len() / 300;
    let bright = (1..256).rev().find(|v| { let n = count[*v]; let found = n > left; left = left.saturating_sub(n); found }).unwrap_or(255);
    let gain = (240.0 / bright as f32).clamp(1.0, 3.0);
    rgb.iter_mut().for_each(|v| *v = (f32::from(*v) * gain).min(255.0) as u8);
}

/// The photo as a camera without faults would have taken it.
#[allow(clippy::too_many_arguments)]
fn straight(rgb: &[u8], lens: &Camera, from: &Pose, m: &Model, scaled: Option<&Scaled>, surface: &[(Vec3, Vec3)], cropped: bool) -> Option<Taken> {
    let (w, h) = (PICTURE.0 as f64, PICTURE.1 as f64);
    let f = (lens.fx + lens.fy) / 2.0;
    let level = m.level.after(from);
    // Right and down in the new picture, as seen in the old one. Down is where the table is.
    let turns = [([1.0, 0.0], [0.0, 1.0]), ([0.0, 1.0], [-1.0, 0.0]), ([-1.0, 0.0], [0.0, -1.0]), ([0.0, -1.0], [1.0, 0.0])];
    let down = |d: [f64; 2]| -mul(&level.r, [d[0], d[1], 0.0])[2];
    let (right, below) = turns.into_iter().reduce(|a, b| if down(b.1) > down(a.1) + 1e-6 { b } else { a })?;
    let turned = |x: f64, y: f64| [(x * right[0] + y * right[1]) * f, (x * below[0] + y * below[1]) * f];
    let bounds = |all: &mut dyn Iterator<Item = [f64; 2]>| all.fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, [x, y]| [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]);
    let whole = bounds(&mut [[0.0, 0.0], [w, 0.0], [0.0, h], [w, h]].into_iter().map(|[u, v]| turned((u - lens.cx) / lens.fx, (v - lens.cy) / lens.fy)));
    let (to_camera, eye) = (from.inverse(), from.t);
    // What shows of the model: where in the picture, how far, and which place.
    let shown: Vec<([f64; 2], f64, Vec3)> = surface.iter().filter(|p| seen(&to_camera, eye, lens, 1.0, p) > 0.0)
        .map(|(at, _)| { let q = to_camera.apply(*at); (turned(q[0] / q[2], q[1] / q[2]), q[2], *at) }).collect();
    let mut b = whole;
    if cropped {
        let near = bounds(&mut shown.iter().map(|s| s.0));
        let more = (near[2] - near[0]).max(near[3] - near[1]) * MARGIN.0 + MARGIN.1;
        b = [(near[0] - more).max(whole[0]), (near[1] - more).max(whole[1]), (near[2] + more).min(whole[2]), (near[3] + more).min(whole[3])];
    }
    let (low, size) = ([b[0].floor(), b[1].floor()], [(b[2] - b[0]).max(0.0) as usize, (b[3] - b[1]).max(0.0) as usize]);
    if size[0] < LEAST || size[1] < LEAST {
        return None;
    }
    let mut out = vec![0u8; size[0] * size[1] * 3];
    out.par_chunks_mut(size[0] * 3).enumerate().for_each(|(row, line)| {
        for (column, pixel) in line.chunks_exact_mut(3).enumerate() {
            let (a, b) = ((column as f64 + low[0]) / f, (row as f64 + low[1]) / f);
            let (u, v) = lens.project([a * right[0] + b * below[0], a * right[1] + b * below[1], 1.0]);
            if !(u >= 0.0 && v >= 0.0 && u < w - 1.0 && v < h - 1.0) {
                continue;
            }
            let (x, y) = (u as usize, v as usize);
            let (fx, fy) = (u - x as f64, v - y as f64);
            for (k, to) in pixel.iter_mut().enumerate() {
                let at = |x: usize, y: usize| f64::from(rgb[3 * (y * PICTURE.0 + x) + k]);
                *to = ((at(x, y) * (1.0 - fx) + at(x + 1, y) * fx) * (1.0 - fy) + (at(x, y + 1) * (1.0 - fx) + at(x + 1, y + 1) * fx) * fy + 0.5) as u8;
            }
        }
    });
    brighten(&mut out);
    // The camera's axes turn with the picture.
    let axes = [[right[0], right[1], 0.0], [below[0], below[1], 0.0], [0.0, 0.0, 1.0]];
    let mut from = from.after(&Pose { r: std::array::from_fn(|i| std::array::from_fn(|k| axes[k][i])), t: [0.0; 3] });
    if let Some(s) = scaled {
        let ways: [Vec3; 3] = std::array::from_fn(|k| s.along(std::array::from_fn(|i| from.r[i][k])));
        // Only how long they are beside each other counts.
        let long = dot(ways[2], ways[2]).sqrt();
        from = Pose { r: std::array::from_fn(|i| std::array::from_fn(|k| ways[k][i] / long)), t: s.done(from.t) };
    }
    let from = m.level.after(&from);
    let (middle, near) = ([0, 1].map(|k| low[k] + size[k] as f64 / 2.0), size[0].max(size[1]) as f64 * 0.06);
    let shows = shown.iter().filter(|s| (s.0[0] - middle[0]).hypot(s.0[1] - middle[1]) < near).min_by(|a, b| a.1.total_cmp(&b.1)).map(|s| m.level.apply(scaled.map_or(s.2, |by| by.done(s.2))));
    Some(Taken { size, rgb: out, f, c: low.map(|v| -v), from, shows })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::{Frame, Recorder};
    use crate::parts::next_version;
    use crate::planes::{cross, normalize};

    /// A ball with a white spot, photographed from all round by a lens that bends, held in every
    /// way. The spot has to be where the numbers that come with each photo say.
    #[test]
    fn a_photo_shows_things_where_its_numbers_say() {
        let level = Pose { t: [5.0, -7.0, 30.0], ..Pose::default() };
        let m = Model::finished(crate::finish::tests::ball(|_| false), 0.5, level, next_version());
        let points: Vec<Vec3> = m.mesh().positions(m.spacing);
        let middle: Vec3 = std::array::from_fn(|k| points.iter().map(|p| p[k]).sum::<f64>() / points.len() as f64);
        let minus = |a: Vec3, b: Vec3| -> Vec3 { std::array::from_fn(|k| a[k] - b[k]) };
        let spot = points.iter().copied().max_by(|a, b| a[0].total_cmp(&b[0])).unwrap();
        let way = normalize(minus(spot, middle));
        let camera = Camera { fx: 1100.0, fy: 1090.0, cx: 630.0, cy: 520.0, dist: [-0.1, 0.05, 0.001, -0.002, 0.0], r: Pose::default().r, t: [-20.0, 3.0, 1.0] };
        let (lens, to_color) = (half_size(&camera), Pose { r: camera.r, t: camera.t });
        let scans = std::env::temp_dir().join(format!("einstar-photos-{}", std::process::id()));
        let recorder = Recorder::create(&scans).unwrap();
        for i in 0..24u32 {
            let (around, tilt) = (f64::from(i) * 15f64.to_radians(), f64::from(i % 4) * 90f64.to_radians());
            let ahead = normalize([-around.cos(), -around.sin(), -0.5]);
            let side = normalize(cross(ahead, [0.0, 0.0, 1.0]));
            let low = cross(ahead, side);
            let right: Vec3 = std::array::from_fn(|k| side[k] * tilt.cos() + low[k] * tilt.sin());
            let down = cross(ahead, right);
            let eye: Vec3 = std::array::from_fn(|k| middle[k] - ahead[k] * 220.0);
            let of_color = Pose { r: std::array::from_fn(|k| [right[k], down[k], ahead[k]]), t: eye };
            let mut rgb = vec![30u8; PICTURE.0 * PICTURE.1 * 3];
            if let Some((u, v)) = bake::pixel(&lens, of_color.inverse().apply(spot)) {
                for (n, pixel) in rgb.chunks_exact_mut(3).enumerate() {
                    if ((n % PICTURE.0) as f32 - u).hypot((n / PICTURE.0) as f32 - v) < 4.0 {
                        pixel.fill(200);
                    }
                }
            }
            let size = crate::depth::Live::SIZE;
            recorder.keep(Frame { id: i, run: 0, pose: Some(of_color.after(&to_color)), lens: [500.0, 320.0, 200.0], camera: camera.clone(), size, depth: vec![0; size.0 * size.1], color: Some(rgb), stickers: Vec::new() }).unwrap();
        }
        recorder.settle();
        let recording = Recording::open(&recorder.dir).unwrap();
        let poses = recording.poses(&crate::frames::Notes::default());
        let few = choose(&recording, &poses, &m, None, &[], 6, true, &mut |_, _| true).unwrap();
        let whole = choose(&recording, &poses, &m, None, &[], 6, false, &mut |_, _| true).unwrap();
        // The same ball made larger, and one that was stretched as well.
        let after = |by: [f64; 3]| {
            let made = crate::make::Made::test(Model::finished(crate::finish::tests::ball(|_| false), 0.5, level, next_version()));
            let mut w = crate::edit::Work::new(&made, None).unwrap();
            w.scaled(by, &mut |_| true).unwrap();
            let s = w.about().scaled.unwrap();
            (s, choose(&recording, &poses, &w.model().clone(), Some(&s), &[], 6, true, &mut |_, _| true).unwrap())
        };
        let others = [after([1.25; 3]), after([1.25, 0.8, 1.0])];
        assert!(others[0].0.times().is_some_and(|t| (t - 1.25).abs() < 1e-3) && others[1].0.times().is_none());
        assert_eq!(choose(&recording, &poses, &m, None, &[], 6, true, &mut |_, _| false).err().as_deref(), Some(crate::refine::STOPPED));
        // When one half was filled in, the first photo is of the other, whichever that is.
        let corners: Vec<Vec3> = points.iter().map(|p| level.apply(*p)).collect();
        for half in [1.0, -1.0] {
            let made_up: Vec<bool> = m.mesh().triangles.iter().map(|t| half * t.iter().map(|i| points[*i as usize][0] - middle[0]).sum::<f64>() < 0.0).collect();
            let best = choose(&recording, &poses, &m, None, &made_up, 1, true, &mut |_, _| true).unwrap().remove(0);
            assert!(half * (best.from.t[0] - level.apply(middle)[0]) > 100.0, "{half}: {:?}", best.from.t);
            // The back shows nowhere, though it is as large.
            let shown = measured(&best, &corners, &m.mesh().triangles, &made_up);
            let count = |what: u8| shown.iter().filter(|s| **s == what).count();
            assert!(count(1) > 4 * count(2) && count(0) > 0 && shown[0] == 0, "{} {} {}", count(0), count(1), count(2));
            assert_eq!(shown[best.size[1] / 2 * best.size[0] + best.size[0] / 2], 1);
        }
        drop(recorder);
        std::fs::remove_dir_all(&scans).ok();
        assert!(few.len() >= 4 && few.len() <= 6 && few.len() == whole.len(), "{}", few.len());
        let mut shown = 0;
        for p in few.iter().chain(&whole) {
            // Up is up, and the ball is in the middle of what it shows.
            assert!(p.from.r[2][1] < -0.5, "{:?}", p.from.r);
            assert!(p.shows.is_some_and(|s| minus(s, level.apply(middle)).iter().map(|v| v * v).sum::<f64>().sqrt() < 60.0) || p.size[0] > 400);
            let back = minus(p.from.t, level.apply(spot));
            if dot(normalize(back), way) < 0.3 {
                continue;
            }
            let q = p.from.inverse().apply(level.apply(spot));
            let at = [p.f * q[0] / q[2] + p.c[0], p.f * q[1] / q[2] + p.c[1]];
            let bright = |x: f64, y: f64| p.rgb[3 * ((y.round() as usize) * p.size[0] + x.round() as usize)];
            // The ground is brightened, too, but the dot stays the brightest.
            assert!(bright(at[0], at[1]) > 250 && [[9.0, 0.0], [-9.0, 0.0], [0.0, 9.0], [0.0, -9.0]].iter().all(|d| bright(at[0] + d[0], at[1] + d[1]) < 245), "{at:?} {:?}", p.size);
            shown += 1;
        }
        assert!(shown >= 2);
        for (s, photos) in &others {
            // A surface is known to face the way it did, which decides which photos show it well.
            let faced = s.faced(normalize(s.along([0.6, 0.0, 0.8])));
            assert!(minus(faced, [0.6, 0.0, 0.8]).iter().all(|v| v.abs() < 1e-6), "{faced:?}");
            let spot = level.apply(s.done(spot));
            let mut shown = 0;
            for p in photos {
                let ([right, down, ahead], q): ([Vec3; 3], _) = (std::array::from_fn(|k| p.from.r.map(|row| row[k])), minus(spot, p.from.t));
                let at = [dot(q, right) / dot(q, ahead) * p.f + p.c[0], dot(q, down) / dot(q, ahead) * p.f + p.c[1]];
                if dot(normalize(minus(p.from.t, spot)), way) < 0.4 {
                    continue;
                }
                assert!(p.rgb[3 * ((at[1].round() as usize) * p.size[0] + at[0].round() as usize)] > 250, "{at:?} {:?}", p.size);
                shown += 1;
            }
            assert!(shown >= 1 && (4..=6).contains(&photos.len()), "{shown} of {}, {}", photos.len(), few.len());
        }
        // Cropped ones are smaller, and both are of the same frames.
        assert!(few.iter().zip(&whole).all(|(a, b)| a.from.t == b.from.t && a.size[0] * a.size[1] < b.size[0] * b.size[1]));
    }
}
