//! Scanners of other makes: what they see, brought into the form the model is made from.
//!
//! The model wants every depth image in one size with one plain lens, and every colour picture in
//! one size as well. The Einstar's depth is computed that way. A camera that hands over finished
//! depth has sizes and lenses of its own, so its pictures are laid out anew here. Nothing after
//! this needs to know what took them.

use std::time::Instant;

use rayon::prelude::*;

use crate::calibration::Camera;
use crate::depth::Live;
use crate::exstar;
use crate::scan::PICTURE;
use crate::track::Pose;

/// A finished depth image and what it was taken with, as the model wants it.
pub struct Ready {
    /// Counts the pictures of the camera, those left out included.
    pub id: u32,
    /// When the picture came in, before anything was done with it: what else is fixed to the scanner
    /// says where it was then. None for a recording, which nothing goes with that is there now.
    pub at: Option<Instant>,
    pub lens: [f64; 3],
    /// Colour camera at twice the size of `PICTURE`, relative to the depth image's view.
    pub camera: Camera,
    /// Tenths of a millimetre, 0 where unknown.
    pub depth: Vec<u16>,
}

/// Marks a place the camera does not see.
const NOWHERE: u32 = u32::MAX;

/// Where a lens begins to fold back, as the square of the distance from the middle at 1 mm. Beyond
/// it the formula leads into the picture again, to things that are not there.
fn bend([k1, k2, _, _, k3]: [f64; 5]) -> f64 {
    (1..=1600).map(|i| f64::from(i) * 0.01).find(|r2| 1.0 + r2 * (3.0 * k1 + r2 * (5.0 * k2 + r2 * 7.0 * k3)) <= 0.0).unwrap_or(f64::INFINITY)
}

/// Lays out the pictures of one camera anew.
pub struct Fit {
    /// For every pixel of the depth image wanted, the one of the camera's.
    from: Vec<u32>,
    pub lens: [f64; 3],
    /// Columns and rows of the camera's colour picture that make one column or row of ours.
    columns: Vec<(usize, usize)>,
    rows: Vec<(usize, usize)>,
    width: usize,
    pub camera: Camera,
    /// Ordinary picture levels as the model keeps them.
    levels: [[u8; 256]; 3],
}

impl Fit {
    /// For depth images of this size from that camera, which stands where the points are
    /// measured from, and colour pictures of that size. `color` is placed relative to `depth`.
    pub fn new(size: (usize, usize), depth: &Camera, picture: (usize, usize), color: &Camera) -> Self {
        let (w, h) = Live::SIZE;
        // The whole view has to fit in. Nothing is made bigger than it was: that would only add
        // steps which are not there.
        let scale = (w as f64 / size.0 as f64).min(h as f64 / size.1 as f64).min(1.0);
        let f = depth.fx * scale;
        let centre = |c: f64, from: usize, to: usize| (c + 0.5) * scale - 0.5 + ((to as f64 - from as f64 * scale) / 2.0).floor();
        let lens = [f, centre(depth.cx, size.0, w), centre(depth.cy, size.1, h)];
        let plain = Camera { r: Pose::default().r, t: [0.0; 3], ..depth.clone() };
        let limit = bend(depth.dist);
        let from = (0..w * h).map(|i| {
            let (x, y) = (((i % w) as f64 - lens[1]) / f, ((i / w) as f64 - lens[2]) / f);
            if x * x + y * y >= limit {
                return NOWHERE;
            }
            let (u, v) = plain.project([x, y, 1.0]);
            let (u, v) = (u.round(), v.round());
            let inside = u >= 0.0 && v >= 0.0 && u < size.0 as f64 && v < size.1 as f64;
            if inside { (v as usize * size.0 + u as usize) as u32 } else { NOWHERE }
        });

        // Colour fills the whole picture, and what does not fit is cut off at two sides: an empty
        // border would count as black.
        let scale = (PICTURE.0 as f64 / picture.0 as f64).max(PICTURE.1 as f64 / picture.1 as f64);
        let cut = |from: usize, to: usize| ((from as f64 * scale - to as f64) / 2.0).max(0.0).floor();
        let cuts = [cut(picture.0, PICTURE.0), cut(picture.1, PICTURE.1)];
        let parts = |from: usize, to: usize, cut: f64| -> Vec<(usize, usize)> {
            let at = |i: usize| ((i as f64 + cut) / scale + 0.5) as usize;
            (0..to).map(|i| { let first = at(i).min(from - 1); (first, at(i + 1).clamp(first + 1, from)) }).collect()
        };
        // `scan::half_size` undoes this.
        let middle = |c: f64, cut: f64| 2.0 * ((c + 0.5) * scale - 0.5 - cut) + 0.5;
        Fit {
            from: from.collect(),
            lens,
            columns: parts(picture.0, PICTURE.0, cuts[0]),
            rows: parts(picture.1, PICTURE.1, cuts[1]),
            width: picture.0,
            camera: Camera { fx: 2.0 * color.fx * scale, fy: 2.0 * color.fy * scale, cx: middle(color.cx, cuts[0]), cy: middle(color.cy, cuts[1]), ..color.clone() },
            levels: exstar::camera_levels(),
        }
    }

    /// The depth image, from the camera's own with steps of `unit` mm.
    pub fn depth(&self, raw: &[u16], unit: f64) -> Vec<u16> {
        self.from.iter().map(|&i| {
            let z = raw.get(i as usize).map_or(0.0, |&z| (f64::from(z) * unit * 10.0).round());
            // Farther than can be told is as good as unknown.
            if z <= f64::from(u16::MAX) { z as u16 } else { 0 }
        }).collect()
    }

    /// The colour picture, from an ordinary one with 3 bytes per pixel.
    pub fn color(&self, rgb: &[u8]) -> Vec<u8> {
        let wide = PICTURE.0;
        let mut out = vec![[0u8; 3]; wide * PICTURE.1];
        out.par_chunks_mut(wide).zip(&self.rows).for_each(|(row, y)| {
            for (pixel, x) in row.iter_mut().zip(&self.columns) {
                let mut sum = [0u32; 3];
                for row in y.0..y.1 {
                    for p in rgb[3 * (row * self.width + x.0)..3 * (row * self.width + x.1)].chunks_exact(3) {
                        (0..3).for_each(|k| sum[k] += u32::from(p[k]));
                    }
                }
                let n = ((x.1 - x.0) * (y.1 - y.0)) as u32;
                *pixel = std::array::from_fn(|k| self.levels[k][(sum[k] / n) as usize]);
            }
        });
        out.into_flattened()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::half_size;

    #[test]
    fn a_lens_does_not_fold_back() {
        let size = (320, 240);
        let fit = Fit::new(size, &camera([150.0; 2], [159.5, 119.5], [-0.08, 0.0, 0.0, 0.0, 0.0], [0.0; 3]), size, &camera([150.0; 2], [159.5, 119.5], [0.0; 5], [0.0; 3]));
        let depth = fit.depth(&vec![1000; size.0 * size.1], 1.0);
        let (w, h) = Live::SIZE;
        assert!(depth[0] == 0 && depth[w - 1] == 0 && depth[w * h - 1] == 0 && depth[w * (h / 2) + w / 2] == 10000);
    }

    fn camera(f: [f64; 2], c: [f64; 2], dist: [f64; 5], t: [f64; 3]) -> Camera {
        Camera { fx: f[0], fy: f[1], cx: c[0], cy: c[1], dist, r: Pose::default().r, t }
    }

    /// A slanted plane as the camera sees it, in steps of `unit` mm.
    fn plane(at: impl Fn(f64, f64) -> f64, size: (usize, usize), c: &Camera, unit: f64) -> Vec<u16> {
        (0..size.0 * size.1).map(|i| (at(((i % size.0) as f64 - c.cx) / c.fx, ((i / size.0) as f64 - c.cy) / c.fy) / unit).round() as u16).collect()
    }

    #[test]
    fn a_plane_stays_where_it_is() {
        // z = 500 + 0.2 x + 0.1 y, along the ray through each pixel.
        let along = |x: f64, y: f64| 500.0 / (1.0 - 0.2 * x - 0.1 * y);
        // Smaller than ours, wider than ours, and one whose pixels are not square.
        for (size, f, c) in [((640, 480), [525.0, 525.0], [319.5, 239.5]), ((848, 480), [425.0, 425.0], [424.1, 238.7]), ((1280, 720), [640.0, 636.0], [645.0, 355.0])] {
            let own = camera(f, c, [0.0; 5], [0.0; 3]);
            let fit = Fit::new(size, &own, size, &own);
            let depth = fit.depth(&plane(along, size, &own, 0.1), 0.1);
            let ([f, cx, cy], w) = (fit.lens, Live::SIZE.0);
            let known: Vec<_> = depth.iter().enumerate().filter(|(_, z)| **z > 0).collect();
            let seen = known.len() as f64 / (size.0 * size.1) as f64;
            assert!(seen > 0.99 * (f / own.fx).powi(2) * own.fy / own.fx, "{size:?}: {seen}");
            let worst = known.iter().map(|(i, z)| (f64::from(**z) / 10.0 - along(((i % w) as f64 - cx) / f, ((i / w) as f64 - cy) / f)).abs()).fold(0.0, f64::max);
            // At most half a pixel of the camera to the side.
            assert!(worst < 0.25 * 500.0 / own.fx + 0.2, "{size:?}: {worst}");
        }
    }

    #[test]
    fn the_same_size_and_lens_changes_nothing() {
        let own = camera([600.0; 2], [350.0, 280.0], [0.0; 5], [0.0; 3]);
        let raw: Vec<u16> = (0..Live::SIZE.0 * Live::SIZE.1).map(|i| (i % 60000) as u16).collect();
        let fit = Fit::new(Live::SIZE, &own, (1280, 1024), &own);
        assert_eq!((fit.lens, fit.depth(&raw, 0.1)), ([600.0, 350.0, 280.0], raw));
        assert_eq!((fit.camera.fx, fit.camera.cx, fit.camera.cy), (600.0, 350.0, 280.0));
    }

    #[test]
    fn what_is_too_far_or_unknown_is_left_out() {
        let own = camera([525.0; 2], [319.5, 239.5], [0.0; 5], [0.0; 3]);
        let fit = Fit::new((640, 480), &own, (640, 480), &own);
        assert!(fit.depth(&vec![9000; 640 * 480], 1.0).iter().all(|&z| z == 0));
        assert!(fit.depth(&vec![0; 640 * 480], 1.0).iter().all(|&z| z == 0));
    }

    #[test]
    fn a_colour_is_found_where_the_camera_says() {
        // A bright spot in a dark picture, for wide, usual and small pictures, with some distortion.
        for size in [(1920, 1080), (1280, 1024), (640, 480), (1280, 720)] {
            let own = camera([0.8 * size.0 as f64; 2], [size.0 as f64 / 2.0 + 3.0, size.1 as f64 / 2.0 - 2.0], [0.05, -0.1, 1e-3, 0.0, 0.02], [15.0, 0.0, 0.0]);
            let p = [40.0, -30.0, 400.0];
            let (u, v) = own.project([p[0] + 15.0, p[1], p[2]]);
            let rgb: Vec<u8> = (0..size.0 * size.1).flat_map(|i| {
                let away = ((i % size.0) as f64 - u).hypot((i / size.0) as f64 - v);
                [if away < size.0 as f64 / 100.0 { 250 } else { 20 }; 3]
            }).collect();
            let fit = Fit::new((640, 480), &camera([525.0; 2], [319.5, 239.5], [0.0; 5], [0.0; 3]), size, &own);
            let ours = fit.color(&rgb);
            let bright: Vec<_> = (0..PICTURE.0 * PICTURE.1).filter(|i| ours[3 * i + 1] > 100).collect();
            let middle = [0, 1].map(|k| bright.iter().map(|i| [i % PICTURE.0, i / PICTURE.0][k] as f64).sum::<f64>() / bright.len() as f64);
            let (x, y) = half_size(&fit.camera).project([p[0] + 15.0, p[1], p[2]]);
            assert!((middle[0] - x).hypot(middle[1] - y) < 0.5, "{size:?}: {middle:?} instead of {x:.2} {y:.2}");
        }
    }
}
