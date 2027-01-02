//! Finds where the scanner is by laying a new depth image onto the model so far.

use rayon::prelude::*;

use crate::calibration::{matmul, mul, transpose, Mat3, Vec3};
use crate::depth::{in_rows, rotation};
use crate::planes::{self, cross, normalize};
use crate::stickers::{Pin, Sticker, TAG};
use crate::texture::{Mark, Texture, LEVELS};
use crate::upright;
use crate::volume::Sight;

/// Takes points from one frame into another: `r * x + t`, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub r: Mat3,
    pub t: Vec3,
}

impl Default for Pose {
    fn default() -> Self {
        Pose { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] }
    }
}

impl Pose {
    pub fn apply(&self, p: Vec3) -> Vec3 {
        let q = mul(&self.r, p);
        std::array::from_fn(|i| q[i] + self.t[i])
    }

    pub fn inverse(&self) -> Pose {
        let r = transpose(&self.r);
        Pose { r, t: mul(&r, self.t).map(|v| -v) }
    }

    /// First `other`, then this.
    pub fn after(&self, other: &Pose) -> Pose {
        Pose { r: matmul(&self.r, &other.r), t: self.apply(other.t) }
    }

    /// The same pose with rounding errors taken out of the rotation. Predicting the next
    /// pose from the last ones multiplies such errors, so they must not stay.
    pub fn cleaned(&self) -> Pose {
        let x = normalize(self.r[0]);
        let z = normalize(cross(x, self.r[1]));
        Pose { r: [x, cross(z, x), z], t: self.t }
    }

    /// After a step: turns about `pivot`, measured at `reach` from it, then shifts.
    pub fn moved(&self, step: &Six, pivot: Vec3, reach: f64) -> Pose {
        let turn = rotation([step[0] / reach, step[1] / reach, step[2] / reach]);
        let turned = mul(&turn, std::array::from_fn(|k| self.t[k] - pivot[k]));
        Pose { r: matmul(&turn, &self.r), t: std::array::from_fn(|k| turned[k] + pivot[k] + step[3 + k]) }.cleaned()
    }

    /// The same movement, `k` times as far.
    pub fn times(&self, k: f64) -> Pose {
        let r = &self.r;
        let turn = ((r[0][0] + r[1][1] + r[2][2] - 1.0) / 2.0).clamp(-1.0, 1.0).acos();
        let scale = if turn < 1e-6 { 0.5 } else { turn / (2.0 * turn.sin()) } * k;
        let turn = [r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]].map(|v| v * scale);
        Pose { r: rotation(turn), t: self.t.map(|v| v * k) }
    }

    /// As a 4x4 matrix, column by column.
    pub fn columns(&self) -> [f32; 16] {
        std::array::from_fn(|i| match (i % 4, i / 4) {
            (3, 3) => 1.0,
            (3, _) => 0.0,
            (row, 3) => self.t[row] as f32,
            (row, column) => self.r[row][column] as f32,
        })
    }

    /// How far apart two places are: millimetres and degrees.
    pub fn distance(&self, other: &Pose) -> (f64, f64) {
        let d: Vec3 = std::array::from_fn(|i| self.t[i] - other.t[i]);
        let turn = matmul(&transpose(&self.r), &other.r);
        let cos = (turn[0][0] + turn[1][1] + turn[2][2] - 1.0) / 2.0;
        (dot(d, d).sqrt(), cos.clamp(-1.0, 1.0).acos().to_degrees())
    }
}

pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Squares of this many pixels tell what lies behind.
const CELL: usize = 4;

/// Noise is measured in squares of this many pixels.
const PATCH: usize = 24;

/// How much the depth jitters in every patch, in mm: hardly on most things, a lot on dark
/// or shiny ones further away. `near` is one divided by the depth.
fn noise(near: &[f32], (w, h): (usize, usize)) -> Vec<f32> {
    /// Neighbouring pixels share their errors; this far apart they hardly do.
    const APART: usize = 4;
    let across = w.div_ceil(PATCH);
    (0..across * h.div_ceil(PATCH))
        .into_par_iter()
        .map(|k| {
            let (left, top) = (k % across * PATCH, k / across * PATCH);
            let mut bends = Vec::with_capacity(PATCH * PATCH / 2);
            for y in top..(top + PATCH).min(h) {
                // Every other pixel is plenty.
                for x in (left.max(APART) + y % 2..(left + PATCH).min(w - APART)).step_by(2) {
                    let [a, z, b] = [x - APART, x, x + APART].map(|x| near[y * w + x]);
                    if a > 0.0 && z > 0.0 && b > 0.0 {
                        bends.push((a + b - 2.0 * z).abs() / (z * z));
                    }
                }
            }
            if bends.len() < 40 {
                return 0.0;
            }
            // Edges and bends in the surface are few, so the middle value is noise only.
            let half = bends.len() / 2;
            *bends.select_nth_unstable_by(half, f32::total_cmp).1 * 0.6
        })
        .collect()
}

/// Takes the noise out of a depth image where there is much of it, and leaves the rest as
/// it is. Pixels count in pairs from opposite sides, and one divided by the depth changes
/// evenly along anything flat, so that keeps its place exactly.
fn smoothed(depth: &[f32], (w, h): (usize, usize), threads: usize) -> Vec<f32> {
    let near: Vec<f32> = depth.iter().map(|&z| if z > 0.0 { 1.0 / z } else { 0.0 }).collect();
    let noise = noise(&near, (w, h));
    let mut out = vec![0.0f32; w * h];
    in_rows(&mut out, threads, |first, rows| {
        for (k, out) in rows.iter_mut().enumerate() {
            let (x, y) = (k % w, first + k / w);
            let i = y * w + x;
            let z = near[i];
            *out = depth[i];
            let noise = noise[y / PATCH * w.div_ceil(PATCH) + x / PATCH];
            let reach = match noise {
                n if n < 0.1 => 0,
                n if n < 0.3 => 1,
                n if n < 0.6 => 2,
                _ => 3,
            };
            if z <= 0.0 || reach == 0 || x < reach || y < reach || x + reach >= w || y + reach >= h {
                continue;
            }
            let (mut sum, mut n) = (0.0, 1.0);
            let side = 2 * reach + 1;
            // Half of the window; the other half is opposite.
            for j in side * side / 2 + 1..side * side {
                let k = (y + j / side - reach) * w + x + j % side - reach;
                let (a, b) = (near[k], near[2 * i - k]);
                // Together they show whether the surface goes on straight here.
                if a > 0.0 && b > 0.0 && (a - z).abs() < 0.03 * z && (a + b - 2.0 * z).abs() < 5.0 * noise * z * z {
                    (sum, n) = (sum + a + b - 2.0 * z, n + 2.0);
                }
            }
            *out = 1.0 / (z + sum / n);
        }
    });
    out
}

/// A depth image with the direction of the surface at each pixel.
pub struct Surface {
    pub size: (usize, usize),
    pub lens: [f64; 3],
    pub depth: Vec<f32>,
    /// The same with less noise, for comparing it with other images.
    smooth: Vec<f32>,
    /// How squarely the scanner sees the pixel, 0 to 1; 0 where that is unknown or the
    /// pixel lies at an edge, where matching mixes front and back.
    pub facing: Vec<f32>,
    pub normals: Vec<[f32; 3]>,
}

/// The parts of a depth image that show something else than what the scanner is aimed at,
/// further away. It may move by itself; often it is the person who scans.
pub struct Behind {
    size: (usize, usize),
    lens: [f64; 3],
    parts: Vec<bool>,
}

impl Behind {
    pub fn any(&self) -> bool {
        self.parts.contains(&true)
    }

    fn at(&self, p: &Vec3) -> usize {
        let [f, cx, cy] = self.lens;
        let at = |v: f64, c: f64, all: usize| ((v / p[2] * f + c).round().max(0.0) as usize / CELL).min(all - 1);
        at(p[1], cy, self.size.1) * self.size.0 + at(p[0], cx, self.size.0)
    }

    /// Whether a point of that image is part of it.
    pub fn holds(&self, p: &Vec3) -> bool {
        self.parts[self.at(p)]
    }
}

impl Surface {
    /// `depth` is in tenths of a millimetre, 0 where unknown; what lies outside of
    /// `range`, in millimetres, is left out.
    pub fn new(depth: &[u16], size: (usize, usize), lens: [f64; 3], range: [f64; 2], threads: usize) -> Self {
        const NEAR: usize = 3;
        let (w, h) = size;
        let range = range.map(|v| (v * 10.0) as u16);
        let depth: Vec<f32> = depth.iter().map(|z| if (range[0]..=range[1]).contains(z) { f32::from(*z) / 10.0 } else { 0.0 }).collect();
        let [f, cx, cy] = lens.map(|v| v as f32);
        let smooth = smoothed(&depth, size, threads);
        let point = |x: usize, y: usize| {
            let z = smooth[y * w + x];
            [(x as f32 - cx) * z / f, (y as f32 - cy) * z / f, z]
        };
        let mut found = vec![([0.0f32; 3], 0.0f32); w * h];
        in_rows(&mut found, threads, |first, rows| {
            for (k, out) in rows.iter_mut().enumerate() {
                let (x, y) = (k % w, first + k / w);
                let z = depth[y * w + x];
                if z <= 0.0 || x < NEAR || y < NEAR || x + NEAR >= w || y + NEAR >= h {
                    continue;
                }
                let (left, right, up, down) = (x - NEAR, x + NEAR, y - NEAR, y + NEAR);
                let around = [(left, y), (right, y), (x, up), (x, down), (left, up), (right, up), (left, down), (right, down)];
                let known = around.iter().filter(|(x, y)| depth[y * w + x] > 0.0).count();
                let jump = around.iter().map(|(x, y)| depth[y * w + x]).any(|n| n > 0.0 && (n - z).abs() > 0.03 * z);
                if jump || known < 6 {
                    continue;
                }
                // Along the row and the column, from whichever neighbours are known.
                let along = |a: (usize, usize), b: (usize, usize)| {
                    let a = if depth[a.1 * w + a.0] > 0.0 { a } else { (x, y) };
                    let b = if depth[b.1 * w + b.0] > 0.0 { b } else { (x, y) };
                    let (a, b) = (point(a.0, a.1), point(b.0, b.1));
                    [f64::from(b[0] - a[0]), f64::from(b[1] - a[1]), f64::from(b[2] - a[2])]
                };
                let normal = cross(along((x, up), (x, down)), along((left, y), (right, y)));
                if dot(normal, normal) < 1e-9 {
                    continue;
                }
                let normal = normalize(normal);
                let ray = normalize(point(x, y).map(f64::from));
                // Towards the scanner, which looks along +z.
                *out = (normal.map(|v| v as f32), (-dot(normal, ray)).max(0.0) as f32);
            }
        });
        let (normals, facing) = found.into_iter().unzip();
        Surface { size, lens, depth, smooth, facing, normals }
    }

    /// The point the scanner is aimed at: on the surface that fills most of the middle of
    /// the image. None when hardly anything is in range.
    pub fn middle(&self) -> Option<Vec3> {
        self.middle_of(2000)
    }

    /// The same as soon as this many pixels are known. Few are enough when it is known where
    /// the image was taken from.
    pub fn middle_of(&self, least: usize) -> Option<Vec3> {
        let (w, h) = self.size;
        let known: Vec<usize> = (0..self.depth.len()).filter(|&i| self.facing[i] > 0.0).collect();
        if known.len() < least {
            return None;
        }
        let aside = |i: usize| ((i % w) as f64 - w as f64 / 2.0).hypot((i / w) as f64 - h as f64 / 2.0);
        let mut central: Vec<usize> = known.iter().copied().filter(|&i| aside(i) < h as f64 / 4.0).collect();
        if central.len() < 1000 {
            central = known;
        }
        let half = central.len() / 2;
        let median = self.depth[*central.select_nth_unstable_by(half, |&a, &b| self.depth[a].total_cmp(&self.depth[b])).1];
        let near = central.into_iter().filter(|&i| (self.depth[i] - median).abs() < 0.05 * median);
        let i = near.min_by(|&a, &b| aside(a).total_cmp(&aside(b)))?;
        let [f, cx, cy] = self.lens;
        let z = f64::from(self.depth[i]);
        Some([((i % w) as f64 - cx) * z / f, ((i / w) as f64 - cy) * z / f, z])
    }

    /// What lies behind the thing the scanner is aimed at, cut off from it by a step in
    /// depth. None when there is nothing in the middle.
    pub fn behind(&self) -> Option<Behind> {
        let middle = self.middle()?;
        let size = (self.size.0.div_ceil(CELL), self.size.1.div_ceil(CELL));
        let mut behind = Behind { size, lens: self.lens, parts: Vec::new() };
        let (w, h) = size;
        let start = behind.at(&middle);
        let depth = |i: usize| if i == start { middle[2] as f32 } else { self.depth[(i / w * self.size.0 + i % w) * CELL] };
        let mut with = vec![false; w * h];
        with[start] = true;
        let mut next = vec![start];
        while let Some(i) = next.pop() {
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            // Also across single squares that are unknown.
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1), (2, 0), (-2, 0), (0, 2), (0, -2)] {
                let (u, v) = (x + dx, y + dy);
                if u < 0 || v < 0 || u >= w as i32 || v >= h as i32 {
                    continue;
                }
                let j = v as usize * w + u as usize;
                if !with[j] && depth(j) > 0.0 && (depth(j) - depth(i)).abs() < 0.03 * depth(i) {
                    with[j] = true;
                    next.push(j);
                }
            }
        }
        behind.parts = (0..w * h).map(|i| !with[i] && f64::from(depth(i)) > 1.15 * middle[2]).collect();
        Some(behind)
    }

    /// Forgets all that, but for the empty space in front of it. So what stood there before
    /// and went away does not stay in the model. Nothing else goes by values below 0.
    pub fn leave_out(&mut self, behind: &Behind) {
        let w = self.size.0;
        for (i, facing) in self.facing.iter_mut().enumerate() {
            if behind.parts[i / w / CELL * behind.size.0 + i % w / CELL] {
                *facing = -facing.abs();
            }
        }
    }

    /// Turns this view so that the largest flat part, such as a table, lies level at height
    /// 0 and the middle of the view stands over the origin; x is to the right and z is up.
    /// Without such a part the top of the image is up, and the answer says so.
    pub fn level(&self, middle: Vec3) -> (Pose, bool) {
        let w = self.size.0;
        let [f, cx, cy] = self.lens;
        // Every other pixel is plenty.
        let small: Vec<usize> = (0..self.size.1).step_by(2).flat_map(|y| (0..w).step_by(2).map(move |x| y * w + x)).collect();
        let points: Vec<Option<Vec3>> = small
            .iter()
            .map(|&i| {
                let z = f64::from(self.depth[i]);
                (self.facing[i] > 0.0).then(|| [((i % w) as f64 - cx) * z / f, ((i / w) as f64 - cy) * z / f, z])
            })
            .collect();
        let known = points.iter().flatten().count();
        let flat = planes::find(&points, &vec![false; points.len()], w.div_ceil(2))
            .into_iter()
            .filter(|p| p.pixels.len() * 6 > known)
            .map(|p| (if dot(p.normal, p.centre) > 0.0 { p.normal.map(|v| -v) } else { p.normal }, p))
            // A table counts for more than a wall behind it; y points down. Later the whole
            // model shows better which way is up.
            .max_by(|(n, a), (m, b)| {
                let weight = |n, p: &planes::Plane| upright::weight(p.pixels.len() as f64, n, [0.0, -1.0, 0.0]);
                weight(*n, a).total_cmp(&weight(*m, b))
            });
        let (up, height) = flat.map_or(([0.0, -1.0, 0.0], None), |(n, p)| (n, Some(p.centre)));
        let r = upright::axes(up, &Pose::default());
        let mut t = mul(&r, middle).map(|v| -v);
        if let Some(on) = height {
            t[2] = -dot(up, on);
        }
        (Pose { r, t }, height.is_some())
    }

    /// What was seen, for laying other images on it: every `step`th pixel both ways, as
    /// taken from `pose`.
    pub fn sight(&self, pose: &Pose, step: usize) -> Sight {
        let w = self.size.0;
        let size = (w.div_ceil(step), self.size.1.div_ceil(step));
        let [f, cx, cy] = self.lens;
        let hits = (0..size.0 * size.1).map(|k| {
            let (x, y) = (k % size.0 * step, k / size.0 * step);
            let i = y * w + x;
            let z = f64::from(self.smooth[i]);
            (self.facing[i] > 0.15).then(|| {
                let p = pose.apply([(x as f64 - cx) * z / f, (y as f64 - cy) * z / f, z]);
                (p.map(|v| v as f32), mul(&pose.r, self.normals[i].map(f64::from)).map(|v| v as f32))
            })
        });
        Sight { from: *pose, size, step, hits: hits.collect() }
    }

    /// Where every `step`th pixel both ways is.
    pub fn points(&self, step: usize) -> Vec<Vec3> {
        let [f, cx, cy] = self.lens;
        let w = self.size.0;
        let rows = (0..self.size.1).step_by(step);
        rows.flat_map(|y| (0..w).step_by(step).map(move |x| (x, y)))
            .filter(|&(x, y)| self.depth[y * w + x] > 0.0)
            .map(|(x, y)| {
                let z = f64::from(self.depth[y * w + x]);
                [(x as f64 - cx) * z / f, (y as f64 - cy) * z / f, z]
            })
            .collect()
    }

    /// Every `step`th usable pixel in both directions.
    pub fn samples(&self, step: usize) -> Vec<Sample> {
        let (w, h) = self.size;
        let [f, cx, cy] = self.lens;
        let mut out = Vec::with_capacity(w * h / step / step);
        for y in (0..h).step_by(step) {
            for x in (0..w).step_by(step) {
                let i = y * w + x;
                if self.facing[i] > 0.15 {
                    let z = f64::from(self.smooth[i]);
                    let near = 300.0 / z;
                    let trust = (near * near * f64::from(self.facing[i])).min(2.0);
                    out.push(([(x as f64 - cx) * z / f, (y as f64 - cy) * z / f, z], self.normals[i].map(f64::from), trust));
                }
            }
        }
        // A big table would outvote the small things on it, which are what stops the image
        // from sliding along the table. Directions that are rare count for more.
        let mut count = [0usize; 6 * 25];
        let bins: Vec<usize> = out.iter().map(|s| direction_bin(s.1)).collect();
        bins.iter().for_each(|&b| count[b] += 1);
        for (sample, &b) in out.iter_mut().zip(&bins) {
            let share = count[b] as f64 / bins.len() as f64;
            // Directions with hardly any pixels are mostly noise.
            sample.2 *= share.max(0.01).powf(-RARE);
        }
        out
    }
}

/// The pixels of a depth image that are compared when it is laid on something.
pub struct Probe<'a> {
    pub surface: &'a Surface,
    /// Reference stickers in the picture.
    pub stickers: Vec<Sticker>,
    size: (usize, usize),
    lens: [f64; 3],
    coarse: Vec<Sample>,
    fine: Vec<Sample>,
    /// For the last steps, where every one helps against noise.
    all: Vec<Sample>,
    /// Points with a pattern, for every size of the picture; empty without a picture.
    marks: Vec<Vec<Mark>>,
    pub middle: Vec3,
    /// Turns are measured at this distance from the middle, so they compare with shifts.
    reach: f64,
    /// The same without what lies far behind, and only that, when there is enough of both.
    parts: Option<Box<(Probe<'a>, Probe<'a>)>>,
}

/// Point, normal and trust.
type Sample = (Vec3, Vec3, f64);

impl<'a> Probe<'a> {
    /// None when there is too little to go by.
    pub fn new(surface: &'a Surface, texture: Option<&Texture>, stickers: Vec<Sticker>) -> Option<Self> {
        let all = surface.samples(3);
        if all.len() < 1000 {
            return None;
        }
        let fine: Vec<Sample> = all.iter().step_by(all.len().div_ceil(MOST_SAMPLES)).copied().collect();
        let n = fine.len() as f64;
        let middle: Vec3 = std::array::from_fn(|k| fine.iter().map(|s| s.0[k]).sum::<f64>() / n);
        let reach = (fine.iter().map(|s| (0..3).map(|k| (s.0[k] - middle[k]).powi(2)).sum::<f64>()).sum::<f64>() / n).sqrt().max(1.0);
        let marks = texture.map_or(Vec::new(), |t| {
            let points: Vec<Vec3> = all.iter().map(|s| s.0).collect();
            (0..LEVELS)
                .into_par_iter()
                .map(|level| {
                    let marks = t.marks(level, &points);
                    let every = marks.len().div_ceil(MOST_MARKS).max(1);
                    marks.into_iter().step_by(every).collect()
                })
                .collect()
        });
        let mut probe = Probe { surface, stickers, size: surface.size, lens: surface.lens, coarse: surface.samples(8), fine, all, marks, middle, reach, parts: None };
        if let Some(behind) = surface.behind() {
            let (near, far) = probe.split(&behind);
            if near.fine.len() >= 500 && far.fine.len() >= 100 {
                probe.parts = Some(Box::new((near, far)));
            }
        }
        Some(probe)
    }
}

impl<'a> Probe<'a> {
    /// What the scanner is aimed at, and what lies behind that.
    pub fn split(&self, behind: &Behind) -> (Probe<'a>, Probe<'a>) {
        let part = |near: bool| {
            let keep = |p: &Vec3| behind.holds(p) != near;
            let some = |all: &[Sample]| -> Vec<Sample> { all.iter().filter(|s| keep(&s.0)).copied().collect() };
            let fine = some(&self.fine);
            let n = fine.len().max(1) as f64;
            let middle: Vec3 = std::array::from_fn(|k| fine.iter().map(|s| s.0[k]).sum::<f64>() / n);
            let reach = (fine.iter().map(|s| (0..3).map(|k| (s.0[k] - middle[k]).powi(2)).sum::<f64>()).sum::<f64>() / n).sqrt().max(1.0);
            let marks = self.marks.iter().map(|m| m.iter().filter(|m| keep(&m.p)).copied().collect()).collect();
            Probe { surface: self.surface, stickers: self.stickers.clone(), size: self.size, lens: self.lens, coarse: some(&self.coarse), fine, all: some(&self.all), marks, middle, reach, parts: None }
        };
        (part(true), part(false))
    }

    /// The thing itself lies on the model there.
    pub fn rests(&self, sight: &Sight, pose: &Pose) -> bool {
        self.parts.as_deref().is_some_and(|(near, _)| {
            let thing = compare(near, &near.fine, sight, pose, 2.0);
            thing.covered * 4 > near.fine.len() && thing.agree() > 0.8
        })
    }

    /// There is enough both of the thing and of what lies far behind.
    pub fn divided(&self) -> bool {
        self.parts.is_some()
    }

    /// What lies far behind is in the model, too, but does not go with this place: it moved.
    pub fn loose(&self, sight: &Sight, pose: &Pose) -> bool {
        self.parts.as_deref().is_some_and(|(_, far)| {
            let behind = compare(far, &far.fine, sight, pose, 2.0);
            behind.covered * 4 > far.fine.len() && behind.agree() < 0.7
        })
    }
}

/// How much rare directions gain: 0 is nothing, 1 makes all directions count the same.
const RARE: f64 = 0.7;

/// Sorts directions by the side of a cube they point at and the place on that side.
fn direction_bin(n: Vec3) -> usize {
    let side = (0..3).max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs())).unwrap();
    let place = |k: usize| (((n[(side + k) % 3] / n[side].abs() + 1.0) * 2.5) as usize).min(4);
    (side * 2 + usize::from(n[side] > 0.0)) * 25 + place(1) * 5 + place(2)
}

/// How well a depth image lies on the model.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    pub pose: Pose,
    /// Samples compared, those that met the model at all, and those lying on it.
    pub samples: usize,
    pub covered: usize,
    pub matched: usize,
    /// Typical distance of the matched samples from the model, in mm.
    pub error: f64,
    /// How firmly the shape holds the least certain direction, 0 to 1. Near 0 the image
    /// can slide along the model without a difference, as on a bare table.
    pub hold: f64,
    /// The same without the help of stickers.
    pub alone: f64,
    /// The same from the shape alone, without the pattern and stickers.
    pub shape: f64,
    /// Stickers that lie where they should.
    pub pins: usize,
    /// Numbered tags that lie where they are known to be. That is no accident, but one
    /// alone may have been moved.
    pub tags: usize,
    /// They were recognised by their pattern, which fits nowhere else.
    pub recognised: bool,
    /// Share of what was compared that lies on the model, 0 to 1, where rare directions
    /// count more. A wrong place can match a table but not what stands on it.
    pub agree: f64,
    /// How alike the patterns are that were seen here now and earlier, up to 1. None
    /// without a picture or where hardly any pattern is.
    pub alike: Option<f64>,
    /// The same for the whole image, with the parts that seem to have changed.
    pub whole: Option<f64>,
    /// There was a picture to compare.
    pub photo: bool,
    /// It is where the movement so far led to.
    pub sure_place: bool,
    /// What lies far behind was left out, and it does not go with this place: it moved.
    pub loose: bool,
}

type Six = [f64; 6];

/// Sums for one step: normal equations, matched samples, weights and squared errors.
#[derive(Clone, Copy)]
struct Sums {
    a: [Six; 6],
    b: Six,
    /// Like `a`, but between the model's directions and the image's. Their noise differs,
    /// so it cancels out here, where in `a` it looks like shape.
    shape: [Six; 6],
    compared: f64,
    covered: usize,
    matched: usize,
    trusted: f64,
    weight: f64,
    squares: f64,
}

/// A place seen earlier: its surface and, with a picture, what that looked like.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub texture: &'a Texture,
    /// Where it was taken from, and the surface seen from there.
    pub sight: &'a Sight,
}

/// How a picture's pattern fits: the normal equations of the brightness differences, and
/// how alike the two are.
#[derive(Clone, Copy, Default)]
struct Pattern {
    a: [Six; 6],
    b: Six,
    n: usize,
    /// Sums of both brightnesses, their squares and their product.
    sums: [f64; 5],
    /// How much there is and how alike it is, with what was left out.
    all: usize,
    whole: f64,
}

impl Pattern {
    fn add(&mut self, other: &Pattern) {
        self.n += other.n;
        self.sums.iter_mut().zip(other.sums).for_each(|(sum, v)| *sum += v);
        for i in 0..6 {
            (0..=i).for_each(|j| self.a[i][j] += other.a[i][j]);
            self.b[i] += other.b[i];
        }
    }

    /// 1 is the same pattern, 0 is no connection.
    fn alike(&self) -> f64 {
        let n = self.n.max(1) as f64;
        let [x, y, xx, yy, xy] = self.sums.map(|v| v / n);
        (xy - x * y) / ((xx - x * x) * (yy - y * y)).max(1e-9).sqrt()
    }
}

/// The image is split into this many parts, across and down, to tell where the pattern fits.
const PARTS: (usize, usize) = (6, 5);

/// Adds up the parts of an image, without those that have changed while most have not: a
/// screen that shows something else now, a hand or a shadow.
fn steady(parts: &mut [Pattern]) -> Pattern {
    let all: usize = parts.iter().map(|p| p.n).sum();
    // Few points can be alike by chance.
    let level = |p: &Pattern| p.alike() * (p.n as f64 / (p.n as f64 + 20.0));
    parts.sort_by(|a, b| level(b).total_cmp(&level(a)));
    let mut whole = Pattern::default();
    parts.iter().for_each(|p| whole.add(p));
    let mut out = Pattern::default();
    for part in parts.iter().filter(|p| p.n > 0) {
        if out.n * 5 > all * 2 && out.alike() > 0.6 && level(part) < 0.25 {
            break;
        }
        out.add(part);
    }
    (out.all, out.whole) = (all, whole.alike());
    out
}

/// Compares the patterns seen from `pose` with an earlier look at the same part.
fn pattern(probe: &Probe, look: &Look, level: usize, pose: &Pose) -> Pattern {
    /// Brightness differences beyond this are something else than a small shift.
    const ODD: f64 = 1.5;
    let sight = look.sight;
    let [f, cx, cy] = probe.lens;
    let into = sight.from.inverse();
    let pivot = pose.apply(probe.middle);
    let step = sight.step as f64;
    let one = |marks: &[Mark]| {
        let mut parts = [Pattern::default(); PARTS.0 * PARTS.1];
        for mark in marks {
            let q = pose.apply(mark.p);
            let v = into.apply(q);
            if v[2] < 50.0 {
                continue;
            }
            // Only what the earlier look showed too, not what was hidden from it.
            let (x, y) = (((v[0] / v[2] * f + cx) / step).round(), ((v[1] / v[2] * f + cy) / step).round());
            if x < 0.0 || y < 0.0 || x >= sight.size.0 as f64 || y >= sight.size.1 as f64 {
                continue;
            }
            let Some((m, facing)) = sight.hits[y as usize * sight.size.0 + x as usize] else { continue };
            let apart: Vec3 = std::array::from_fn(|k| f64::from(m[k]) - q[k]);
            if dot(apart, facing.map(f64::from)).abs() > 8.0 {
                continue;
            }
            let Some((value, slope)) = look.texture.slope(level, v) else { continue };
            let own = f64::from(mark.value);
            let part = |k: usize, c: f64, all: usize, parts: usize| ((mark.p[k] / mark.p[2] * f + c) / all as f64 * parts as f64).clamp(0.0, parts as f64 - 1.0) as usize;
            let out = &mut parts[part(1, cy, probe.size.1, PARTS.1) * PARTS.0 + part(0, cx, probe.size.0, PARTS.0)];
            out.n += 1;
            for (sum, v) in out.sums.iter_mut().zip([value, own, value * value, own * own, value * own]) {
                *sum += v;
            }
            let error = own - value;
            if error.abs() > ODD {
                continue;
            }
            let weight = (1.0 - (error / ODD).powi(2)).powi(2);
            let slope = mul(&sight.from.r, slope);
            let turn = cross(std::array::from_fn(|k| (q[k] - pivot[k]) / probe.reach), slope);
            let row = [turn[0], turn[1], turn[2], slope[0], slope[1], slope[2]];
            for i in 0..6 {
                for j in 0..=i {
                    out.a[i][j] += weight * row[i] * row[j];
                }
                out.b[i] += weight * row[i] * error;
            }
        }
        parts
    };
    let some: Vec<_> = probe.marks[level].par_chunks(500).map(one).collect();
    let mut parts = [Pattern::default(); PARTS.0 * PARTS.1];
    some.iter().for_each(|some| parts.iter_mut().zip(some).for_each(|(sum, part)| sum.add(part)));
    steady(&mut parts)
}

/// More points than this only take longer to find the place.
const MOST_SAMPLES: usize = 8000;
/// The same for points with a pattern.
const MOST_MARKS: usize = 4000;
/// Fewer points with a pattern than this say nothing.
const MARKS: usize = 120;

/// Lays samples taken from `pose` on what `sight` shows and adds up how they fit. Only
/// surfaces up to `gate` millimetres apart are compared.
fn compare(probe: &Probe, samples: &[Sample], sight: &Sight, pose: &Pose, gate: f64) -> Sums {
    let [f, cx, cy] = probe.lens;
    let into_sight = sight.from.inverse();
    let pivot = pose.apply(probe.middle);
    let step = sight.step as f64;
    let one = |part: &[Sample]| {
        let mut s = Sums { a: [[0.0; 6]; 6], b: [0.0; 6], shape: [[0.0; 6]; 6], compared: 0.0, covered: 0, matched: 0, trusted: 0.0, weight: 0.0, squares: 0.0 };
        for (p, normal, trust) in part {
            let q = pose.apply(*p);
            let v = into_sight.apply(q);
            if v[2] < 1.0 {
                continue;
            }
            let (x, y) = (((v[0] / v[2] * f + cx) / step).round(), ((v[1] / v[2] * f + cy) / step).round());
            if x < 0.0 || y < 0.0 || x >= sight.size.0 as f64 || y >= sight.size.1 as f64 {
                continue;
            }
            let Some((m, facing)) = sight.hits[y as usize * sight.size.0 + x as usize] else { continue };
            s.covered += 1;
            s.compared += trust;
            let (m, facing) = (m.map(f64::from), facing.map(f64::from));
            let d: Vec3 = std::array::from_fn(|k| m[k] - q[k]);
            let seen = mul(&pose.r, *normal);
            if dot(d, d) > gate * gate * 4.0 || dot(seen, facing) < 0.8 {
                continue;
            }
            let error = dot(d, facing);
            if error.abs() > gate {
                continue;
            }
            let soft = 1.0 - (error / gate).powi(2);
            let weight = trust * soft * soft;
            let arm: Vec3 = std::array::from_fn(|k| (q[k] - pivot[k]) / probe.reach);
            let turn = cross(arm, facing);
            let row = [turn[0], turn[1], turn[2], facing[0], facing[1], facing[2]];
            let turn = cross(arm, seen);
            let other = [turn[0], turn[1], turn[2], seen[0], seen[1], seen[2]];
            for i in 0..6 {
                for j in 0..=i {
                    s.a[i][j] += weight * row[i] * row[j];
                    s.shape[i][j] += weight * (row[i] * other[j] + other[i] * row[j]) / 2.0;
                }
                s.b[i] += weight * row[i] * error;
            }
            s.matched += 1;
            s.trusted += trust;
            s.weight += weight;
            s.squares += weight * error * error;
        }
        s
    };
    // Always added up in the same order, so that the same image gives the same place.
    let parts: Vec<Sums> = samples.par_chunks(1500).map(one).collect();
    let mut total = parts.first().copied().unwrap_or_else(|| one(&[]));
    for s in parts.iter().skip(1) {
        for i in 0..6 {
            for j in 0..=i {
                total.a[i][j] += s.a[i][j];
                total.shape[i][j] += s.shape[i][j];
            }
            total.b[i] += s.b[i];
        }
        total.compared += s.compared;
        total.trusted += s.trusted;
        total.covered += s.covered;
        total.matched += s.matched;
        total.weight += s.weight;
        total.squares += s.squares;
    }
    total
}

impl Sums {
    fn agree(&self) -> f64 {
        self.trusted / self.compared
    }
}

/// How much the pattern counts next to the shape: a difference as big as the usual contrast
/// is worth this many square millimetres of distance.
const PATTERN: f64 = 1.0;

/// Moves `pose` as `s` asks for, and the stickers no further off than `gate`. Returns how
/// far that was, in mm.
fn follow(probe: &Probe, s: &Sums, pattern: Option<&Pattern>, pins: &[Pin], gate: f64, pose: &mut Pose) -> Option<f64> {
    let pivot = pose.apply(probe.middle);
    let mut a = s.a.map(|row| row.map(|v| v / s.weight));
    let mut b = s.b.map(|v| v / s.weight);
    if let Some(p) = pattern {
        for i in 0..6 {
            (0..=i).for_each(|j| a[i][j] += PATTERN * p.a[i][j] / p.n as f64);
            b[i] += PATTERN * p.b[i] / p.n as f64;
        }
    }
    for (row, error, weight) in pins.iter().filter_map(|p| p.rows(pose, pivot, probe.reach, gate)).flatten() {
        for i in 0..6 {
            (0..=i).for_each(|j| a[i][j] += weight * row[i] * row[j]);
            b[i] += weight * row[i] * error;
        }
    }
    // Keeps directions the shape says nothing about from running away.
    (0..6).for_each(|i| a[i][i] += 1e-4);
    let step = solve(&a, &b)?;
    *pose = pose.moved(&step, pivot, probe.reach);
    Some(step.iter().map(|v| v * v).sum::<f64>().sqrt())
}

/// Like `align`, but what lies far behind only counts when it goes with the rest. Often it
/// is the person who scans, and they move.
pub fn settle(probe: &Probe, sight: &Sight, look: Option<Look>, pins: &[Pin], start: Pose, gate: f64) -> Option<Fit> {
    let Some((near, far)) = probe.parts.as_deref() else { return align(probe, sight, look, pins, start, gate) };
    let lies = |part: &Probe, f: &Fit| compare(part, &part.fine, sight, &f.pose, 2.0);
    // Both at once, because the second is needed often and a frame has little time.
    let (mut fit, all) = rayon::join(|| align(near, sight, look, pins, start, gate), || align(probe, sight, look, pins, start, gate));
    // Without what lies behind it may hold by nothing, or hardly any of it may be known.
    let little = |f: &Fit| f.matched * 4 < f.samples;
    if fit.is_none_or(|f| f.hold < 0.01 || f.agree < 0.9 || little(&f)) {
        // What lies behind has not moved when everything goes together. It is needed where
        // that holds much better or tells much more.
        let still = |f: &Fit, a: &Fit| {
            let (thing, before, behind) = (lies(near, a), lies(near, f), lies(far, a));
            (f.hold < 0.3 * a.hold || little(f)) && behind.covered * 5 > far.fine.len() * 2 && behind.agree() > 0.8 && thing.covered * 5 > before.covered * 4 && thing.agree() > before.agree() - 0.02
        };
        let worse = |f: &Fit, a: &Fit| lies(near, f).agree() < lies(near, a).agree() - 0.02;
        fit = fit.filter(|f| f.hold > 0.001 && all.is_none_or(|a| !worse(f, &a) && !still(f, &a)));
        if fit.is_none() {
            return all;
        }
    }
    let p = fit?;
    Some(Fit { loose: probe.loose(sight, &p.pose), ..p })
}

/// Moves `start` until the image lies on what `sight` shows. Only surfaces up to `gate`
/// millimetres apart are compared at first; a wide gate finds more and mistakes more. An
/// earlier `look` at the same part makes the patterns count too, and `pins` tells which
/// stickers are in view.
pub fn align(probe: &Probe, sight: &Sight, look: Option<Look>, pins: &[Pin], start: Pose, mut gate: f64) -> Option<Fit> {
    let look = look.filter(|_| probe.marks.first().is_some_and(|m| m.len() >= MARKS));
    let mut level = LEVELS - 1;
    let mut seen = None;
    let mut pose = start.cleaned();
    let mut last = None;
    let mut rounds = 0;
    let mut last_steps = 0;
    for round in 0..60 {
        let samples = if gate > 4.0 { &probe.coarse } else if last_steps == 0 { &probe.fine } else { &probe.all };
        let (s, look_seen) = rayon::join(|| compare(probe, samples, sight, &pose, gate), || look.as_ref().map(|l| pattern(probe, l, level, &pose)));
        if s.matched < 100 || s.weight <= 0.0 {
            return None;
        }
        seen = look_seen.filter(|p| p.all >= MARKS);
        let moved = follow(probe, &s, seen.as_ref(), pins, 2.0 * gate, &mut pose)?;
        last = Some(s);
        rounds += 1;
        if last_steps > 0 {
            last_steps += 1;
            if moved < 0.003 || last_steps > 6 {
                break;
            }
            continue;
        }
        if gate <= 2.0 && level == 0 && (moved < 0.003 || round >= 45) {
            last_steps = 1;
            continue;
        }
        // Sliding along a flat part goes slowly; tightening too soon would stop it.
        if (gate > 2.0 || level > 0) && (moved < gate * 0.02 || rounds >= 8) {
            gate = (gate * 0.6).max(2.0);
            level = level.saturating_sub(1);
            rounds = 0;
        }
    }
    let s = last?;
    // How far each direction can be told by itself, with all others free.
    let firm = |known: &[Six; 6]| 1.0 / (0..6).map(|i| solve(known, &std::array::from_fn(|k| if k == i { 1.0 } else { 0.0 })).map_or(f64::INFINITY, |x| x[i])).fold(0.0, f64::max);
    let mut known = s.shape.map(|row| row.map(|v| v / s.weight));
    let shape = firm(&known);
    let alike = seen.map(|p| p.alike());
    if let (Some(p), Some(alike)) = (seen, alike) {
        // As far as it is a pattern and not noise.
        let trust = PATTERN * (alike.max(0.0)).powi(2) / p.n as f64;
        (0..6).for_each(|i| (0..=i).for_each(|j| known[i][j] += trust * p.a[i][j]));
    }
    let alone = firm(&known);
    for (row, _, weight) in pins.iter().filter_map(|p| p.rows(&pose, pose.apply(probe.middle), probe.reach, 2.0 * gate)).flatten() {
        (0..6).for_each(|i| (0..=i).for_each(|j| known[i][j] += weight * row[i] * row[j]));
    }
    Some(Fit {
        pose,
        samples: probe.all.len(),
        covered: s.covered,
        matched: s.matched,
        error: (s.squares / s.weight).sqrt(),
        hold: if pins.is_empty() { alone } else { firm(&known) },
        alone,
        shape,
        pins: pins.iter().filter(|p| p.off(&pose) < 1.5).count(),
        tags: pins.iter().filter(|p| p.sure && p.off(&pose) < 1.5).count() / TAG,
        recognised: false,
        agree: s.agree(),
        alike,
        whole: seen.map(|p| p.whole),
        photo: !probe.marks.is_empty(),
        sure_place: false,
        loose: false,
    })
}

/// Like `align` but quick and less exact, for trying many places. Returns the place and
/// the share of the image that lies on what `sight` shows, 0 to 1.
pub fn rough(probe: &Probe, sight: &Sight, start: Pose) -> Option<(Pose, f64)> {
    let mut pose = start.cleaned();
    let mut share = 0.0;
    for gate in [40.0, 24.0, 14.0, 8.0, 5.0] {
        for _ in 0..6 {
            let s = compare(probe, &probe.coarse, sight, &pose, gate);
            if s.matched * 10 < probe.coarse.len() || s.weight <= 0.0 {
                return None;
            }
            share = s.agree() * (s.covered as f64 / probe.coarse.len() as f64).min(0.7) / 0.7;
            if follow(probe, &s, None, &[], gate, &mut pose)? < gate * 0.03 {
                break;
            }
        }
    }
    Some((pose, share))
}

/// Moves `pose` so that it takes the first point of every pair as close as possible to the
/// second.
pub fn solve_rigid(pairs: &[(Vec3, Vec3)], pose: Pose) -> Option<Pose> {
    let n = pairs.len() as f64;
    let moved: Vec<Vec3> = pairs.iter().map(|(p, _)| pose.apply(*p)).collect();
    let pivot: Vec3 = std::array::from_fn(|k| moved.iter().map(|p| p[k]).sum::<f64>() / n);
    let (mut a, mut b) = ([[0.0; 6]; 6], [0.0; 6]);
    for (p, (_, q)) in moved.iter().zip(pairs) {
        // Scaled so that turns and shifts count about the same.
        let arm: Vec3 = std::array::from_fn(|k| (p[k] - pivot[k]) / 100.0);
        for axis in 0..3 {
            let unit: Vec3 = std::array::from_fn(|k| f64::from(u8::from(k == axis)));
            let turn = cross(arm, unit);
            let row = [turn[0], turn[1], turn[2], unit[0], unit[1], unit[2]];
            for i in 0..6 {
                (0..=i).for_each(|j| a[i][j] += row[i] * row[j] / n);
                b[i] += row[i] * (q[axis] - p[axis]) / n;
            }
        }
    }
    (0..6).for_each(|i| a[i][i] += 1e-6);
    let step = solve(&a, &b)?;
    let turn = rotation([step[0] / 100.0, step[1] / 100.0, step[2] / 100.0]);
    let turned = mul(&turn, std::array::from_fn(|k| pose.t[k] - pivot[k]));
    Some(Pose { r: matmul(&turn, &pose.r), t: std::array::from_fn(|k| turned[k] + pivot[k] + step[3 + k]) }.cleaned())
}

/// Solves `a x = b` for a symmetric matrix given by its lower half (Cholesky). There is no
/// answer when a direction is not held at all.
pub fn solve(a: &[Six; 6], b: &Six) -> Option<Six> {
    let mut l = [[0.0; 6]; 6];
    for i in 0..6 {
        for j in 0..=i {
            let rest = a[i][j] - (0..j).map(|k| l[i][k] * l[j][k]).sum::<f64>();
            if i == j {
                if rest <= 0.0 {
                    return None;
                }
                l[i][i] = rest.sqrt();
            } else {
                l[i][j] = rest / l[j][j];
            }
        }
    }
    let mut x = *b;
    for i in 0..6 {
        x[i] = (x[i] - (0..i).map(|k| l[i][k] * x[k]).sum::<f64>()) / l[i][i];
    }
    for i in (0..6).rev() {
        x[i] = (x[i] - (i + 1..6).map(|k| l[k][i] * x[k]).sum::<f64>()) / l[i][i];
    }
    Some(x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::Live;

    #[test]
    fn smoothing_takes_out_noise_but_moves_no_slope() {
        let size = (Live::SIZE.0, 64);
        let slope = |i: usize| 1.0 / (0.002 - 1e-6 * (i % size.0) as f32 + 1e-6 * (i / size.0) as f32);
        let noise = |i: usize| {
            let n = (i as u32 ^ i as u32 >> 7).wrapping_mul(0x85eb_ca6b);
            ((n ^ n >> 13).wrapping_mul(0xc2b2_ae35) >> 22) as f32 / 256.0 - 2.0
        };
        // A step to something behind, which must not wear off. Without noise nothing changes.
        let plain: Vec<f32> = (0..size.0 * size.1).map(|i| slope(i) + if i % size.0 > 400 { 100.0 } else { 0.0 }).collect();
        let kept = smoothed(&plain, size, 4);
        assert_eq!(plain, kept);
        let rough: Vec<f32> = plain.iter().enumerate().map(|(i, z)| z + noise(i)).collect();
        let off = |seen: &[f32]| (seen.iter().zip(&plain).map(|(a, b)| (a - b).powi(2)).sum::<f32>() / seen.len() as f32).sqrt();
        let after = off(&smoothed(&rough, size, 4));
        assert!(after < off(&rough) / 2.5, "{after} mm left of {}", off(&rough));
    }

    #[test]
    fn a_changed_part_of_the_picture_is_left_out_only_when_the_rest_is_clear() {
        let part = |alike: f64| {
            let mut p = Pattern { n: 200, ..Pattern::default() };
            p.sums = [0.0, 0.0, 200.0, 200.0, 200.0 * alike];
            p
        };
        // Two parts show a screen that has changed.
        let fits = steady(&mut [part(0.9), part(0.0), part(0.95), part(0.9), part(0.1), part(0.85)]);
        assert!(fits.n == 800 && fits.alike() > 0.85 && fits.whole < 0.65, "{} {} {}", fits.n, fits.alike(), fits.whole);
        // A wrong place, where one part happens to fit.
        let wrong = steady(&mut [part(0.9), part(0.1), part(0.0), part(0.2), part(0.1), part(0.0)]);
        assert!(wrong.n > 400 && wrong.alike() < 0.6, "{} {}", wrong.n, wrong.alike());
    }
}
