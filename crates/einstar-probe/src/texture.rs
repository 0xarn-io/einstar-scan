//! What surfaces look like, for following the scanner over parts whose shape says little:
//! a flat plate, a round bottle or a row of equal keys.

use rayon::prelude::*;

use crate::calibration::{mul, Camera, Vec3};
use crate::capture::DARK;
use crate::track::Pose;

/// Sizes a picture is kept in; each is half as big as the one before.
pub const LEVELS: usize = 4;
/// Brightness is told in this many parts of the usual contrast around a pixel.
const PARTS: f32 = 32.0;

struct Level {
    size: (usize, usize),
    /// Brightness compared with the surroundings, which takes out most of what the
    /// scanner's own light does as it moves along.
    data: Vec<i8>,
}

/// A colour picture reduced to its patterns.
pub struct Texture {
    levels: Vec<Level>,
    /// Lens for the first level's pixels.
    lens: [f64; 4],
    dist: [f64; 5],
    /// The scanner's view into the colour camera.
    to_camera: Pose,
}

fn halved(size: (usize, usize), data: &[f32]) -> ((usize, usize), Vec<f32>) {
    let (w, h) = (size.0 / 2, size.1 / 2);
    let mut out = vec![0.0; w * h];
    for (y, row) in out.chunks_exact_mut(w).enumerate() {
        let (a, b) = data[2 * y * size.0..][..2 * size.0].split_at(size.0);
        for (x, v) in row.iter_mut().enumerate() {
            *v = (a[2 * x] + a[2 * x + 1] + b[2 * x] + b[2 * x + 1]) / 4.0;
        }
    }
    ((w, h), out)
}

/// Compares every pixel with those around it.
fn evened((w, h): (usize, usize), data: &[f32]) -> Vec<i8> {
    const AROUND: usize = 8;
    /// Contrast below this is mostly noise, in grey steps after brightening.
    const NOISE: f64 = 3.0;
    // Sums over everything above and to the left, so that any box is four look-ups.
    let mut sums = vec![[0.0f64; 2]; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = [0.0; 2];
        for x in 0..w {
            let v = f64::from(data[y * w + x]);
            row = [row[0] + v, row[1] + v * v];
            let above = sums[y * (w + 1) + x + 1];
            sums[(y + 1) * (w + 1) + x + 1] = [above[0] + row[0], above[1] + row[1]];
        }
    }
    let row = |y: usize| -> Vec<i8> {
        (0..w).map(|x| {
            let (l, r, t, b) = (x.saturating_sub(AROUND), (x + AROUND + 1).min(w), y.saturating_sub(AROUND), (y + AROUND + 1).min(h));
            let n = ((r - l) * (b - t)) as f64;
            let corner = |x: usize, y: usize| sums[y * (w + 1) + x];
            let [sum, squares]: [f64; 2] = std::array::from_fn(|i| corner(r, b)[i] - corner(l, b)[i] - corner(r, t)[i] + corner(l, t)[i]);
            let mean = sum / n;
            let contrast = (squares / n - mean * mean).max(0.0).sqrt();
            ((f64::from(data[y * w + x]) - mean) / (contrast + NOISE) * f64::from(PARTS)).clamp(-127.0, 127.0) as i8
        }).collect()
    };
    (0..h).into_par_iter().flat_map_iter(row).collect()
}

impl Texture {
    /// `camera` is for the pixels of `rgb`.
    pub fn new(rgb: &[u8], size: (usize, usize), camera: &Camera) -> Self {
        // The sensor's own values are very dark. This brings out what is in the shade, but
        // hardly more at the very bottom, where there is nothing but noise.
        let root = |v: f32| (v + 16.0).sqrt() - 4.0;
        let shown: [f32; 1021] = std::array::from_fn(|v| root((v as f32 / 4.0 - DARK).max(0.0)) / root(255.0 - DARK) * 255.0);
        let grey: Vec<f32> = rgb.chunks_exact(3).map(|c| shown[usize::from(c[0]) + 2 * usize::from(c[1]) + usize::from(c[2])]).collect();
        let mut now = halved(size, &grey);
        let mut levels = Vec::new();
        for _ in 0..LEVELS {
            levels.push(Level { size: now.0, data: evened(now.0, &now.1) });
            now = halved(now.0, &now.1);
        }
        let half = |c: f64| (c + 0.5) / 2.0 - 0.5;
        Texture { levels, lens: [camera.fx / 2.0, camera.fy / 2.0, half(camera.cx), half(camera.cy)], dist: camera.dist, to_camera: Pose { r: camera.r, t: camera.t } }
    }

    pub fn level(&self, level: usize) -> ((usize, usize), &[i8]) {
        (self.levels[level].size, &self.levels[level].data)
    }

    /// Where a point of the camera's view shows.
    fn project(&self, level: usize, q: Vec3) -> Option<(f64, f64)> {
        if q[2] < 50.0 {
            return None;
        }
        let (x, y) = (q[0] / q[2], q[1] / q[2]);
        let [k1, k2, p1, p2, k3] = self.dist;
        let r2 = x * x + y * y;
        let radial = 1.0 + r2 * (k1 + r2 * (k2 + r2 * k3));
        let scale = f64::from(1u32 << level);
        let u = (x * radial + 2.0 * p1 * x * y + p2 * (r2 + 2.0 * x * x)) * self.lens[0] + self.lens[2];
        let v = (y * radial + p1 * (r2 + 2.0 * y * y) + 2.0 * p2 * x * y) * self.lens[1] + self.lens[3];
        let (u, v) = ((u + 0.5) / scale - 0.5, (v + 0.5) / scale - 0.5);
        let size = self.levels[level].size;
        (u >= 1.0 && v >= 1.0 && u < (size.0 - 2) as f64 && v < (size.1 - 2) as f64).then_some((u, v))
    }

    /// Where a point of the scanner's view shows.
    pub fn pixel(&self, level: usize, p: Vec3) -> Option<(f64, f64)> {
        self.project(level, self.to_camera.apply(p))
    }

    /// Brightness and how it changes per pixel, where a point of the scanner's view shows;
    /// also the point in the camera's view.
    fn at(&self, level: usize, p: Vec3) -> Option<([f32; 3], Vec3)> {
        let q = self.to_camera.apply(p);
        let (u, v) = self.project(level, q)?;
        let l = &self.levels[level];
        let (x, y) = (u as usize, v as usize);
        let (fx, fy) = ((u - x as f64) as f32, (v - y as f64) as f32);
        let i = y * l.size.0 + x;
        let four = [i, i + 1, i + l.size.0, i + l.size.0 + 1].map(|i| f32::from(l.data[i]) / PARTS);
        let (top, bottom) = (four[0] + (four[1] - four[0]) * fx, four[2] + (four[3] - four[2]) * fx);
        let along = (four[1] - four[0]) * (1.0 - fy) + (four[3] - four[2]) * fy;
        Some(([top + (bottom - top) * fy, along, bottom - top], q))
    }

    /// The points among `points` that show a pattern at this level.
    pub fn marks(&self, level: usize, points: &[Vec3]) -> Vec<Mark> {
        points
            .iter()
            .filter_map(|&p| {
                let ([value, x, y], _) = self.at(level, p)?;
                (x.hypot(y) > 0.12).then_some(Mark { p, value })
            })
            .collect()
    }

    /// What this picture shows for a point `p` of its own view: the brightness, and how it
    /// changes when the point moves by 1 mm along each axis of that view.
    pub fn slope(&self, level: usize, p: Vec3) -> Option<(f64, Vec3)> {
        let ([value, gx, gy], q) = self.at(level, p)?;
        let scale = f64::from(1u32 << level);
        let (gx, gy) = (f64::from(gx) * self.lens[0] / scale / q[2], f64::from(gy) * self.lens[1] / scale / q[2]);
        let slope = [gx, gy, -(gx * q[0] + gy * q[1]) / q[2]];
        Some((f64::from(value), mul(&crate::calibration::transpose(&self.to_camera.r), slope)))
    }
}

/// A point of the scanner's view and how bright it is compared with its surroundings.
#[derive(Clone, Copy)]
pub struct Mark {
    pub p: Vec3,
    pub value: f32,
}
