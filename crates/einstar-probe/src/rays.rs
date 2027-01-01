//! Finds where the scanner is from numbered tags in the colour picture alone. Shiny paper seen
//! at a low angle leaves the depth image empty, while the tags on it can still be read.

use std::collections::BTreeMap;

use crate::calibration::{mul, transpose, Camera, Vec3};
use crate::planes::{cross, normalize};
use crate::stickers::{across, direction, distance, frame, Sticker, TAG};
use crate::tags::Seen;
use crate::track::{dot, solve, Pose};

/// Turns are measured at this distance, in mm.
const REACH: f64 = 100.0;
/// A corner that is read right is no further off than this, in pixels.
const OFF: f64 = 1.5;
/// How exactly a corner is read, in pixels.
const READ: f64 = 0.3;
/// The place has to be known this well, in mm.
const WELL: f64 = 1.0;
/// How far off the corners may be on average, in pixels. When part of the tags were moved
/// together, the place bends until all seem to fit, but not as well.
const CLOSE: f64 = 0.45;
/// Leaving out any one tag may move the place by this much, in mm.
const STEADY: f64 = 2.0;
/// Leaving out one half of the tags may move them by this much, in mm.
const HALVES: f64 = 1.5;
/// More tags than this hold each other, and trying without each takes long.
const MANY: usize = 10;
/// So many tags have to fit. Of fewer, two that were moved together can pass for right.
const FEW: usize = 6;

/// A corner that is known: where it is, and the way from the camera to it.
#[derive(Clone, Copy)]
struct Ray {
    code: u16,
    there: Vec3,
    facing: Vec3,
    way: Vec3,
}

/// Those of the tags `seen` that are `known`, as stickers seen from the scanner. None of them
/// without enough tags that leave no doubt about the place.
pub fn stickers(known: &[Sticker], seen: &[Seen], camera: &Camera) -> Vec<Sticker> {
    let (rays, eye) = rays(known, seen, camera);
    let Some(pose) = place(&rays, eye, 1.0 / camera.fx) else { return Vec::new() };
    let into = pose.inverse();
    rays.chunks_exact(TAG).filter(|tag| tag.iter().all(|r| off(r, &into, eye) < OFF / camera.fx)).flatten().map(|r| {
        let q = into.apply(r.there);
        let far = dot(std::array::from_fn(|k| q[k] - eye[k]), r.way);
        Sticker { at: std::array::from_fn(|k| eye[k] + r.way[k] * far), facing: mul(&into.r, r.facing), radius: 0.0, code: Some(r.code) }
    }).collect()
}

/// The corners of those of the tags `seen` that are `known`, and where the camera is.
fn rays(known: &[Sticker], seen: &[Seen], camera: &Camera) -> (Vec<Ray>, Vec3) {
    let known: BTreeMap<u16, &Sticker> = known.iter().filter_map(|s| Some((s.code?, s))).collect();
    let back = transpose(&camera.r);
    let eye = mul(&back, camera.t.map(|v| -v));
    let rays = seen.iter().filter_map(|t| {
        let all: Option<Vec<Ray>> = (0..TAG).map(|k| {
            let code = t.id * TAG as u16 + k as u16;
            let s = known.get(&code)?;
            Some(Ray { code, there: s.at, facing: s.facing, way: normalize(mul(&back, direction(camera, t.corners[k]))) })
        }).collect();
        all
    }).flatten().collect();
    (rays, eye)
}

/// The angle between where a corner is seen and where it should be.
fn off(r: &Ray, into: &Pose, eye: Vec3) -> f64 {
    let q = into.apply(r.there);
    let to = normalize(std::array::from_fn(|k| q[k] - eye[k]));
    let apart = cross(to, r.way);
    if dot(to, r.way) > 0.0 { dot(apart, apart).sqrt() } else { f64::INFINITY }
}

/// The scanner's place, if only one fits. `pixel` is how wide one is, as an angle.
fn place(rays: &[Ray], eye: Vec3, pixel: f64) -> Option<Pose> {
    if rays.len() < 2 * TAG {
        return None;
    }
    // The tag that looks biggest tells the distance. How it is tilted is tried out.
    let wide = |tag: &[Ray]| (0..TAG).map(|k| distance(tag[k].way, tag[(k + 1) % TAG].way)).fold(0.0, f64::max);
    let tag = rays.chunks_exact(TAG).max_by(|a, b| wide(a).total_cmp(&wide(b)))?;
    let middle = |p: fn(&Ray) -> Vec3| -> Vec3 { std::array::from_fn(|k| tag.iter().map(|r| p(r)[k]).sum::<f64>() / TAG as f64) };
    let way = normalize(middle(|r| r.way));
    let far = distance(tag[0].there, tag[1].there) / wide(tag);
    let at: Vec3 = std::array::from_fn(|k| eye[k] + way[k] * far);
    let (right, up) = across(way);
    let along: Vec3 = std::array::from_fn(|k| tag[1].way[k] - tag[0].way[k]);
    let centre = middle(|r| r.there);
    let world = frame(centre, std::array::from_fn(|k| centre[k] + tag[1].there[k] - tag[0].there[k]), tag[0].facing);
    let tilts = std::iter::once((0.0, 0.0)).chain((0..8).map(|k| (1.2, f64::from(k) * std::f64::consts::FRAC_PI_4)));
    let mut found: Vec<(Pose, usize, f64)> = tilts.filter_map(|(tilt, turn)| {
        let facing = normalize(std::array::from_fn(|k| tilt * (right[k] * f64::cos(turn) + up[k] * f64::sin(turn)) - way[k]));
        let side = dot(along, facing);
        let here = frame(at, std::array::from_fn(|k| at[k] + along[k] - facing[k] * side), facing);
        let pose = settle(rays, eye, pixel, world.after(&here.inverse()), 0)?;
        let into = pose.inverse();
        let apart: Vec<f64> = rays.iter().map(|r| off(r, &into, eye) / pixel).filter(|&o| o < OFF).collect();
        let front = rays.iter().filter(|r| dot(mul(&into.r, r.facing), r.way) < 0.0).count();
        (apart.len() * 3 >= rays.len() * 2 && apart.len() >= 2 * TAG && front == rays.len()).then(|| (pose, apart.len(), apart.iter().sum::<f64>() / apart.len() as f64))
    }).collect();
    found.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.total_cmp(&b.2)));
    let best = found.first()?;
    // A small flat pattern can look the same from two sides.
    let other = found.iter().any(|f| {
        let (shift, turn) = f.0.distance(&best.0);
        (shift > 3.0 || turn > 1.0) && f.1 * 10 >= best.1 * 9 && f.2 < best.2 + 0.3
    });
    (!other && known_by(rays, eye, pixel, &best.0) < WELL && steady(rays, eye, pixel, &best.0)).then_some(best.0)
}

/// Whether the place stays where it is without any one of the tags and without any half of
/// them. What was moved, a tag or a whole sheet, can bend it by centimetres while all still
/// seem to fit.
fn steady(rays: &[Ray], eye: Vec3, pixel: f64, pose: &Pose) -> bool {
    let into = pose.inverse();
    let mut fits: Vec<&[Ray]> = rays.chunks_exact(TAG).filter(|tag| tag.iter().all(|r| off(r, &into, eye) < OFF * pixel)).collect();
    let apart: f64 = fits.iter().copied().flatten().map(|r| off(r, &into, eye)).sum();
    if fits.len() < FEW || apart > CLOSE * pixel * (fits.len() * TAG) as f64 {
        return false;
    }
    let of = |tags: &[&[Ray]]| settle(&tags.concat(), eye, pixel, *pose, NARROW);
    let alone = fits.len() > MANY || (0..fits.len()).all(|k| {
        let others: Vec<&[Ray]> = fits.iter().enumerate().filter(|(i, _)| *i != k).map(|(_, tag)| *tag).collect();
        of(&others).is_some_and(|p| p.distance(pose).0 < STEADY)
    });
    let middle = |tags: &[&[Ray]]| -> Vec3 { std::array::from_fn(|k| tags.iter().copied().flatten().map(|r| r.there[k]).sum::<f64>() / (tags.len() * TAG) as f64) };
    let centre = middle(&fits);
    let aside = |tag: &[Ray]| -> Vec3 { let m = middle(&[tag]); std::array::from_fn(|k| m[k] - centre[k]) };
    // Cut in two across the longest way through them, and along it.
    let long = fits.iter().map(|tag| aside(tag)).max_by(|a, b| dot(*a, *a).total_cmp(&dot(*b, *b))).unwrap();
    alone && [long, cross(fits[0][0].facing, long)].into_iter().all(|way| {
        fits.sort_by(|a, b| dot(aside(a), way).total_cmp(&dot(aside(b), way)));
        let (one, other) = fits.split_at(fits.len() / 2);
        [(one, other), (other, one)].into_iter().all(|(kept, out)| {
            let m = middle(out);
            of(kept).is_some_and(|p| distance(p.inverse().apply(m), into.apply(m)) < HALVES)
        })
    })
}

/// Adds up how the corners pull, each about as far off as `gate` at most.
fn pull(rays: &[Ray], eye: Vec3, pose: &Pose, gate: f64) -> ([[f64; 6]; 6], [f64; 6], Vec3) {
    let into = pose.inverse();
    let pivot: Vec3 = std::array::from_fn(|k| rays.iter().map(|r| r.there[k]).sum::<f64>() / rays.len() as f64);
    let (mut a, mut b) = ([[0.0; 6]; 6], [0.0; 6]);
    for r in rays {
        let q = into.apply(r.there);
        let far = dot(std::array::from_fn(|k| q[k] - eye[k]), r.way).max(20.0);
        let h = pose.apply(std::array::from_fn(|k| eye[k] + r.way[k] * far));
        let d: Vec3 = std::array::from_fn(|k| (r.there[k] - h[k]) / far);
        let soft = 1.0 / (1.0 + dot(d, d) / (gate * gate)).powi(2);
        let arm: Vec3 = std::array::from_fn(|k| (h[k] - pivot[k]) / REACH);
        let (right, up) = across(mul(&pose.r, r.way));
        for n in [right, up] {
            let turn = cross(arm, n);
            let row = [turn[0], turn[1], turn[2], n[0], n[1], n[2]].map(|v| v / far);
            for i in 0..6 {
                (0..=i).for_each(|j| a[i][j] += soft * row[i] * row[j]);
                b[i] += soft * row[i] * dot(d, n);
            }
        }
    }
    (a, b, pivot)
}

/// From this round on only corners that nearly fit count.
const NARROW: usize = 15;

/// Moves `pose` to where the corners fit best. Close to it, `first` can be `NARROW`.
fn settle(rays: &[Ray], eye: Vec3, pixel: f64, mut pose: Pose, first: usize) -> Option<Pose> {
    for round in first..40 {
        let gate = if round < NARROW { 100.0 } else { 3.0 } * pixel;
        let (mut a, b, pivot) = pull(rays, eye, &pose, gate);
        (0..6).for_each(|i| a[i][i] *= if round < 10 { 1.01 } else { 1.0001 });
        // Far from the place, a step can be much too long.
        let step = solve(&a, &b)?;
        let long = step.iter().map(|v| v * v).sum::<f64>().sqrt();
        pose = pose.moved(&step.map(|v| v * (40.0 / long).min(1.0)), pivot, REACH);
        if round > 16 && long < 1e-3 {
            break;
        }
    }
    Some(pose.cleaned())
}

/// How well the corners tell the place, in mm.
fn known_by(rays: &[Ray], eye: Vec3, pixel: f64, pose: &Pose) -> f64 {
    let (a, ..) = pull(rays, eye, pose, 3.0 * pixel);
    let worst = (0..6).map(|i| solve(&a, &std::array::from_fn(|k| f64::from(u8::from(k == i)))).map_or(f64::INFINITY, |x| x[i])).fold(0.0, f64::max);
    worst.sqrt() * READ * pixel
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::rotation;
    use crate::tags::Sheet;

    fn camera() -> Camera {
        Camera { fx: 575.0, fy: 575.0, cx: 319.5, cy: 250.0, dist: [-0.15, 0.19, 0.0005, 0.0, -0.03], r: rotation([0.02, -0.05, 0.01]), t: [38.0, 1.0, -3.0] }
    }

    /// A sheet of tags seen at a low angle, each corner read a little off.
    fn sheet(ids: std::ops::Range<u16>, pose: &Pose) -> (Vec<Sticker>, Vec<Seen>) {
        let (sheet, camera, into) = (Sheet::new(20.0, 0).unwrap(), camera(), pose.inverse());
        let (mut known, mut seen) = (Vec::new(), Vec::new());
        for id in ids {
            let at = sheet.corners(id).unwrap().map(|[x, y]| [x, y, 0.0]);
            known.extend(at.iter().enumerate().map(|(k, &at)| Sticker { at, facing: [0.0, 0.0, -1.0], radius: 0.0, code: Some(id * 4 + k as u16) }));
            let corners = std::array::from_fn(|k| {
                let q = mul(&camera.r, into.apply(at[k]));
                let (x, y) = camera.project(std::array::from_fn(|i| q[i] + camera.t[i]));
                let noise = |n: u16| f64::from((id * 29 + k as u16 * 13 + n * 7) % 11) / 20.0 - 0.25;
                [x + noise(0), y + noise(1)]
            });
            seen.push(Seen { id, corners, fixed: 0 });
        }
        (known, seen)
    }

    /// Looking at the middle of the tags from 300 mm away, at 25 degrees to the paper.
    fn low() -> Pose {
        let r = rotation([f64::to_radians(-65.0), 0.0, 0.0]);
        let ahead = [r[0][2], r[1][2], r[2][2]];
        Pose { r, t: std::array::from_fn(|k| [60.0, 30.0, 0.0][k] - 300.0 * ahead[k]) }
    }

    fn worst(known: &[Sticker], found: &[Sticker], pose: &Pose) -> f64 {
        found.iter().map(|s| distance(pose.apply(s.at), known.iter().find(|k| k.code == s.code).unwrap().at)).fold(0.0, f64::max)
    }

    #[test]
    fn tags_tell_the_place_without_depth() {
        let pose = low();
        let (known, mut seen) = sheet(0..10, &pose);
        let found = stickers(&known, &seen, &camera());
        assert_eq!(found.len(), 40);
        assert!(worst(&known, &found, &pose) < 1.0, "{}", worst(&known, &found, &pose));
        // One that was moved is left out, and the others stay right.
        seen[3].corners.iter_mut().for_each(|c| c[0] += 25.0);
        let found = stickers(&known, &seen, &camera());
        assert!(found.len() == 36 && worst(&known, &found, &pose) < 1.0);
    }

    #[test]
    fn a_few_tags_without_depth_are_not_enough() {
        for tags in 1..6 {
            let (known, seen) = sheet(0..tags, &low());
            assert!(stickers(&known, &seen, &camera()).is_empty());
        }
    }

    #[test]
    fn no_single_tag_decides_the_place() {
        let (pose, middle) = (low(), [0.0, 0.0, 300.0]);
        for tags in 6..13u16 {
            let (mut most, mut answers) = (0.0f64, 0);
            for (moved, by) in (0..tags as usize).flat_map(|t| [[2.0, 0.0], [-2.0, 0.0], [0.0, 2.0], [0.0, -2.0], [0.0, 4.0], [0.0, -4.0]].map(|by| (t, by))) {
                let (mut known, seen) = sheet(0..tags, &pose);
                // It was moved after it became known.
                known[4 * moved..][..4].iter_mut().for_each(|s| (s.at[0], s.at[1]) = (s.at[0] + by[0], s.at[1] + by[1]));
                let rays = rays(&known, &seen, &camera());
                let Some(found) = place(&rays.0, rays.1, 1.0 / camera().fx) else { continue };
                (most, answers) = (most.max(distance(found.apply(middle), pose.apply(middle))).max(distance(found.t, pose.t)), answers + 1);
            }
            println!("{tags} tags: {answers} answers of {}, {most:.1} mm off at most", 6 * tags);
            assert!(most < 4.0, "{tags} tags: {most} mm off");
        }
    }

    /// Part of the tags lie on a sheet that slid. Either sheet may be taken for right.
    #[test]
    fn a_sheet_that_slid_does_not_bend_the_place() {
        let pose = low();
        let middle = [0.0, 0.0, 300.0];
        for (tags, slid) in [(12u16, 6), (18, 9), (18, 6), (24, 12), (30, 8)] {
            let (mut most, mut answers) = (0.0f64, 0);
            for by in [[3.0, 0.0], [-3.0, 0.0], [0.0, 3.0], [0.0, -3.0], [1.5, 0.0], [-1.5, 0.0], [0.0, 1.5], [0.0, -1.5]] {
                let (mut known, seen) = sheet(0..tags, &pose);
                known[4 * (tags - slid) as usize..].iter_mut().for_each(|s| (s.at[0], s.at[1]) = (s.at[0] + by[0], s.at[1] + by[1]));
                let rays = rays(&known, &seen, &camera());
                let Some(found) = place(&rays.0, rays.1, 1.0 / camera().fx) else { continue };
                let other = Pose { t: [pose.t[0] + by[0], pose.t[1] + by[1], pose.t[2]], ..pose };
                let off = [pose, other].iter().map(|p| distance(found.apply(middle), p.apply(middle))).fold(f64::INFINITY, f64::min);
                (most, answers) = (most.max(off), answers + 1);
            }
            println!("{slid} of {tags} tags slid: {answers} answers of 8, {most:.1} mm off at most");
            assert!(most < 2.0, "{slid} of {tags} tags slid: {most} mm off");
        }
    }
}
