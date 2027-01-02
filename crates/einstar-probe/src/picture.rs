//! Pictures for those who cannot look at the page: the model drawn from any side, and what
//! the cameras see. Drawn by the processor, so that it works without a window.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use rayon::prelude::*;

use crate::calibration::{mul, Vec3};
use crate::parts::Model;
use crate::mesh::{direction, position};
use crate::planes::{cross, normalize};
use crate::track::dot;

const BACKGROUND: [u8; 3] = [32, 36, 45];
/// So many pictures stay known, to cut and measure in them.
const KNOWN: usize = 12;
/// Pixels drawn for one of the picture, each way.
const FINER: usize = 2;

/// Which colours the model gets.
#[derive(Clone, Copy, PartialEq)]
pub enum Show {
    Shape,
    Color,
    /// How well each spot was seen: red a little, green well.
    Seen,
    /// The colours as they are, in even light, so that they can be read by a scale.
    Scale,
}

/// Looks at the model from far away, so that a millimetre is as long everywhere.
#[derive(Clone, Copy)]
pub struct Camera {
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
    pub centre: Vec3,
    /// How much of the model fits across the picture, in mm.
    pub width_mm: f64,
    pub size: [usize; 2],
}

impl Camera {
    /// Turned `yaw` degrees to the right of the front, and `pitch` degrees up.
    pub fn new(yaw: f64, pitch: f64, size: [usize; 2]) -> Self {
        let ((sy, cy), (sp, cp)) = (yaw.to_radians().sin_cos(), pitch.to_radians().sin_cos());
        let (right, forward) = ([cy, sy, 0.0], [-cp * sy, cp * cy, -sp]);
        Camera { right, up: cross(right, forward), forward, centre: [0.0; 3], width_mm: 100.0, size }
    }

    pub fn mm_per_pixel(&self) -> f64 {
        self.width_mm / self.size[0] as f64
    }

    /// From the space the scan is shown in to the picture, -1 to 1 both ways; column by column, as
    /// `finish::Cut` wants it.
    fn matrix(&self) -> [f64; 16] {
        let k = [2.0 / self.width_mm, 2.0 / (self.mm_per_pixel() * self.size[1] as f64), 0.0];
        let axes = [self.right, self.up, self.forward];
        std::array::from_fn(|i| match (i % 4, i / 4) {
            (3, 3) => 1.0,
            (3, _) => 0.0,
            (row, 3) => -dot(axes[row], self.centre) * k[row],
            (row, column) => axes[row][column] * k[row],
        })
    }

    /// Takes in the whole model. Single bits far away do not count in a point cloud, which
    /// has more of them.
    fn fit(&mut self, points: &[Vec3], share: f64) {
        let every = points.len() / 200_000 + 1;
        let [x, y, z] = [self.right, self.up, self.forward].map(|axis| {
            let mut v: Vec<f64> = points.iter().step_by(every).map(|p| dot(axis, *p)).collect();
            v.sort_unstable_by(f64::total_cmp);
            let at = |share: f64| v[((v.len() - 1) as f64 * share).round() as usize];
            [at(share), at(1.0 - share)]
        });
        let middle = [x, y, z].map(|[a, b]| (a + b) / 2.0);
        self.centre = std::array::from_fn(|k| self.right[k] * middle[0] + self.up[k] * middle[1] + self.forward[k] * middle[2]);
        let shape = self.size[0] as f64 / self.size[1] as f64;
        self.width_mm = ((x[1] - x[0]).max((y[1] - y[0]) * shape) * 1.08).max(1.0);
    }
}

/// A picture that was given out.
struct Known {
    number: u64,
    version: u64,
    camera: Camera,
    /// Distance along the view at every pixel, in mm from the centre; NaN where nothing is.
    depth: Vec<f32>,
}

static PICTURES: Mutex<(u64, VecDeque<Known>)> = Mutex::new((0, VecDeque::new()));

fn known<R>(number: u64, ask: impl FnOnce(&Known) -> R) -> Result<R, String> {
    let pictures = PICTURES.lock().unwrap_or_else(PoisonError::into_inner);
    pictures.1.iter().find(|k| k.number == number).map(ask).ok_or_else(|| format!("Picture {number} is not known any more; take a new one with model.picture"))
}

/// The view of a picture, the outline in it from pixels to -1 to 1, and the version of the
/// model in it.
pub fn outline(number: u64, pixels: &[[f64; 2]]) -> Result<([f64; 16], Vec<[f64; 2]>, u64), String> {
    known(number, |k| {
        let [w, h] = k.camera.size.map(|v| v as f64);
        (k.camera.matrix(), pixels.iter().map(|[x, y]| [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0]).collect(), k.version)
    })
}

/// The point of the model at a pixel of a picture, or near it, and the version of the model.
pub fn point(number: u64, [x, y]: [f64; 2]) -> Result<(Vec3, u64), String> {
    known(number, |k| {
        let c = &k.camera;
        let [w, h] = c.size.map(|v| v as i64);
        let (x, y) = (x.floor() as i64, y.floor() as i64);
        let near = (-3..=3i64).flat_map(|dy| (-3..=3i64).map(move |dx| (dx, dy))).filter_map(|(dx, dy)| {
            let (px, py) = (x + dx, y + dy);
            let inside = (0..w).contains(&px) && (0..h).contains(&py);
            let z = if inside { k.depth[(py * w + px) as usize] } else { f32::NAN };
            z.is_finite().then_some((dx * dx + dy * dy, px, py, f64::from(z)))
        });
        let (_, px, py, z) = near.min_by_key(|n| n.0).ok_or_else(|| format!("There is nothing of the model at pixel {x}, {y} of picture {number}"))?;
        let mm = c.mm_per_pixel();
        let (u, v) = ((px as f64 + 0.5 - w as f64 / 2.0) * mm, (h as f64 / 2.0 - py as f64 - 0.5) * mm);
        Ok((std::array::from_fn(|i| c.centre[i] + c.right[i] * u + c.up[i] * v + c.forward[i] * z), k.version))
    })?
}

/// A model drawn, and what is needed to work with the picture.
pub struct Drawn {
    pub png: Vec<u8>,
    pub rgb: Vec<u8>,
    pub number: u64,
    pub camera: Camera,
    pub mm_per_pixel: f64,
}

/// Colour of a spot that was seen `seen` times, from once to twenty times squarely from
/// 300 mm, as on the page.
fn rating(seen: f64) -> Vec3 {
    let t = (seen.max(1.0).ln() / 20f64.ln()).clamp(0.0, 1.0) * 2.0;
    let [red, yellow, green] = [[0.91, 0.32, 0.29], [0.95, 0.76, 0.31], [0.31, 0.69, 0.43]];
    let (a, b, t) = if t < 1.0 { (red, yellow, t) } else { (yellow, green, t - 1.0) };
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

/// Draws the model. Without a centre or width, all of it fits in.
pub fn model(m: &Model, camera: Camera, centre: Option<Vec3>, width_mm: Option<f64>, show: Show) -> Result<Drawn, String> {
    let (rgb, depth, camera) = draw(m, camera, centre, width_mm, show)?;
    let png = png(camera.size, png::ColorType::Rgb, &rgb)?;
    let mut pictures = PICTURES.lock().unwrap_or_else(PoisonError::into_inner);
    pictures.0 += 1;
    let number = pictures.0;
    pictures.1.push_back(Known { number, version: m.version, camera, depth });
    if pictures.1.len() > KNOWN {
        pictures.1.pop_front();
    }
    Ok(Drawn { png, rgb, number, camera, mm_per_pixel: camera.mm_per_pixel() })
}

/// The pixels of such a picture, how far the model is in each, and the camera with all of the
/// model in view. Nobody can cut or measure in it, as it is not remembered.
pub fn draw(m: &Model, mut camera: Camera, centre: Option<Vec3>, width_mm: Option<f64>, show: Show) -> Result<(Vec<u8>, Vec<f32>, Camera), String> {
    if m.mesh().corners.is_empty() {
        return Err("the model is empty".into());
    }
    let points: Vec<Vec3> = m.mesh().corners.par_iter().map(|c| m.level.apply(position(c, m.spacing))).collect();
    let cloud = m.mesh().triangles.is_empty();
    camera.fit(&points, if cloud { 0.002 } else { 0.0 });
    camera.centre = centre.unwrap_or(camera.centre);
    camera.width_mm = width_mm.unwrap_or(camera.width_mm);

    let [w, h] = camera.size.map(|v| v * FINER);
    let scale = w as f64 / camera.width_mm;
    // In pixels, and mm along the view.
    let placed: Vec<[f32; 3]> = points
        .par_iter()
        .map(|p| {
            let d = std::array::from_fn(|k| p[k] - camera.centre[k]);
            [(dot(camera.right, d) * scale + w as f64 / 2.0) as f32, (h as f64 / 2.0 - dot(camera.up, d) * scale) as f32, dot(camera.forward, d) as f32]
        })
        .collect();
    let (near, far) = placed.par_iter().map(|p| (p[2], p[2])).reduce(|| (f32::MAX, f32::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
    // Distance above, number of the triangle or point below; the nearest wins.
    let deep = f64::from((far - near).max(1e-3));
    let pixels: Vec<AtomicU64> = (0..w * h).map(|_| AtomicU64::new(u64::MAX)).collect();
    let put = |x: usize, y: usize, z: f32, number: usize| {
        let z = (f64::from(z - near) / deep).clamp(0.0, 1.0) * f64::from(u32::MAX - 1);
        pixels[y * w + x].fetch_min((z as u64) << 32 | number as u64, Ordering::Relaxed);
    };
    let clip = |low: f32, high: f32, most: usize| (low.max(0.0) as usize, (high.min(most as f32 - 1.0)));
    if cloud {
        let half = (m.spacing * scale * 0.6).clamp(0.5, 12.0) as f32;
        placed.par_iter().enumerate().for_each(|(i, p)| {
            let ((x0, x1), (y0, y1)) = (clip(p[0] - half, p[0] + half, w), clip(p[1] - half, p[1] + half, h));
            if x1 >= 0.0 && y1 >= 0.0 {
                (y0..=y1 as usize).for_each(|y| (x0..=x1 as usize).for_each(|x| put(x, y, p[2], i)));
            }
        });
    } else {
        m.mesh().triangles.par_iter().enumerate().for_each(|(i, t)| {
            let [a, b, c] = t.map(|k| placed[k as usize]);
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            let ends = |k: usize| (a[k].min(b[k]).min(c[k]), a[k].max(b[k]).max(c[k]));
            let ((left, right), (top, bottom)) = (ends(0), ends(1));
            let ((x0, x1), (y0, y1)) = (clip(left, right, w), clip(top, bottom, h));
            if area == 0.0 || x1 < 0.0 || y1 < 0.0 {
                return;
            }
            for y in y0..=y1 as usize {
                for x in x0..=x1 as usize {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let side = |a: [f32; 3], b: [f32; 3]| ((b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0])) / area;
                    let (wa, wb, wc) = (side(b, c), side(c, a), side(a, b));
                    if wa >= -1e-4 && wb >= -1e-4 && wc >= -1e-4 {
                        put(x, y, wa * a[2] + wb * b[2] + wc * c[2], i);
                    }
                }
            }
        });
    }

    let back = camera.forward.map(|v| -v);
    let key = normalize(std::array::from_fn(|k| back[k] * 0.8 + [-0.3, 0.2, 0.6][k]));
    let shade = |number: usize| -> Vec3 {
        let mut corners = [number as u32; 3];
        if !cloud {
            corners = m.mesh().triangles[number];
        }
        let of = corners.map(|k| &m.mesh().corners[k as usize]);
        let sum: Vec3 = of.iter().fold([0.0; 3], |s, c| {
            let n = direction(c);
            std::array::from_fn(|k| s[k] + f64::from(n[k]))
        });
        let mut n = normalize(mul(&m.level.r, sum));
        if dot(n, back) < 0.0 {
            n = n.map(|v| -v);
        }
        let mean = |f: &dyn Fn(&crate::volume::Corner) -> f64| of.iter().map(|c| f(c)).sum::<f64>() / 3.0;
        // Brightness as light; the square root further down makes it a picture.
        let base: Vec3 = match show {
            Show::Shape => [0.36, 0.38, 0.41],
            Show::Color => std::array::from_fn(|k| (mean(&|c| f64::from(c[2].to_le_bytes()[k]) / 255.0).powi(2) * 2.2).min(1.0)),
            Show::Seen => rating(mean(&|c| f64::from(c[3] & 0xff) / 4.0)).map(|v| v * v),
            Show::Scale => std::array::from_fn(|k| mean(&|c| f64::from(c[2].to_le_bytes()[k]) / 255.0).powi(2)),
        };
        let light = match show {
            Show::Scale => 0.6 + 0.45 * dot(n, back),
            _ => 0.25 + 0.75 * dot(n, key).max(0.0) + 0.15 * n[2].max(0.0),
        };
        base.map(|v| (v * light).min(1.0).sqrt() * 255.0)
    };
    // A scale is for paper.
    let background = if show == Show::Scale { [255; 3] } else { BACKGROUND };
    let [out_w, out_h] = camera.size;
    let mut rgb = vec![0u8; out_w * out_h * 3];
    let mut depth = vec![f32::NAN; out_w * out_h];
    rgb.par_chunks_mut(out_w * 3).zip(depth.par_chunks_mut(out_w)).enumerate().for_each(|(y, (colors, depths))| {
        for x in 0..out_w {
            let (mut sum, mut nearest) = ([0.0; 3], u64::MAX);
            for k in 0..FINER * FINER {
                let v = pixels[(y * FINER + k / FINER) * w + x * FINER + k % FINER].load(Ordering::Relaxed);
                nearest = nearest.min(v);
                let color = if v == u64::MAX { background.map(f64::from) } else { shade((v & 0xffff_ffff) as usize) };
                (0..3).for_each(|i| sum[i] += color[i]);
            }
            (0..3).for_each(|i| colors[x * 3 + i] = (sum[i] / (FINER * FINER) as f64) as u8);
            if nearest != u64::MAX {
                depths[x] = near + ((nearest >> 32) as f64 / f64::from(u32::MAX - 1) * deep) as f32;
            }
        }
    });
    Ok((rgb, depth, camera))
}

pub fn png([w, h]: [usize; 2], color: png::ColorType, data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w as u32, h as u32);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(data).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

/// An infrared image as on the page: brighter than it is, and red where overexposed.
/// Also the share that is overexposed.
pub fn infrared(image: &[u8]) -> (Vec<u8>, f64) {
    let rgb = image.iter().flat_map(|&v| if v == 255 { [255, 32, 32] } else { [((f64::from(v.saturating_sub(14)) / 241.0).sqrt() * 255.0) as u8; 3] }).collect();
    (rgb, image.iter().filter(|&&v| v == 255).count() as f64 / image.len().max(1) as f64)
}

/// A depth image in tenths of a millimetre as colours, red near and blue far, black where
/// nothing is known. Also the distances at both ends, the middle one in mm, and the share
/// that is known.
pub fn depth(z: &[u16]) -> (Vec<u8>, Option<[f64; 3]>, f64) {
    let mut found: Vec<u16> = z.iter().copied().filter(|&v| v > 0).collect();
    let share = found.len() as f64 / z.len().max(1) as f64;
    if found.is_empty() {
        return (vec![0; z.len() * 3], None, share);
    }
    found.sort_unstable();
    let at = |share: f64| f64::from(found[((found.len() - 1) as f64 * share) as usize]) / 10.0;
    let (near, middle, far) = (at(0.02), at(0.5), at(0.98).max(at(0.02) + 20.0));
    let color = |v: u16| {
        let t = ((f64::from(v) / 10.0 - near) / (far - near)).clamp(0.0, 1.0) * 4.0;
        [2.0 - t, t.min(4.0 - t), t - 2.0].map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8)
    };
    let rgb = z.iter().flat_map(|&v| if v == 0 { [0; 3] } else { color(v) }).collect();
    (rgb, Some([near, middle, far]), share)
}

pub fn base64(data: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for three in data.chunks(3) {
        let v = (0..3).fold(0u32, |v, k| v << 8 | u32::from(three.get(k).copied().unwrap_or(0)));
        (0..4).for_each(|k| out.push(if k <= three.len() { SIGNS[(v >> (18 - 6 * k) & 63) as usize] as char } else { '=' }));
    }
    out
}

/// None when it is not base64.
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0u32, 0);
    for c in text.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        (held, bits) = (held << 6 | u32::from(v), bits + 6);
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits & 0xff) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::finish::{Cut, Finish};
    use crate::mesh::Mesh;

    /// A flat square 40 mm wide at height 10, its corners 1 mm apart, facing up.
    pub fn plate() -> Model {
        let at = |v: usize| (v * 32) as u32;
        let corners = (0..41 * 41).map(|i| [at(i % 41 + 100) | at(i / 41 + 100) << 16, at(10) | 0x8080 << 16, 0x00_00ff, 40]).collect();
        let triangles = (0..40 * 40).flat_map(|i| {
            let a = (i / 40 * 41 + i % 40) as u32;
            [[a, a + 1, a + 42], [a, a + 42, a + 41]]
        });
        let mut model = Model::of(Mesh { corners, triangles: triangles.collect() }, 1.0);
        (model.version, model.frames) = (7, 1);
        model
    }

    #[test]
    fn a_picture_shows_the_model_to_scale() {
        let m = plate();
        let drawn = model(&m, Camera::new(0.0, 90.0, [200, 100]), None, None, Show::Shape).unwrap();
        // 40 mm high with some room around it, in 100 pixels.
        assert!((drawn.mm_per_pixel - 0.432).abs() < 0.001, "{}", drawn.mm_per_pixel);
        // From above x goes right and y up; the middle of the plate is at 120, 120.
        let (p, version) = point(drawn.number, [100.0, 50.0]).unwrap();
        assert!((p[0] - 120.2).abs() < 0.1 && (p[1] - 119.8).abs() < 0.1 && (p[2] - 10.0).abs() < 0.01 && version == 7, "{p:?}");
        assert!(point(drawn.number, [2.0, 50.0]).unwrap_err().contains("nothing of the model"));
        assert!(point(u64::MAX, [2.0, 50.0]).is_err());
        // An outline drawn around the left half of the picture takes the left half away.
        let (view, around, _) = outline(drawn.number, &[[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]]).unwrap();
        let cut = Cut::new(&view, &around.concat()).unwrap();
        let left = Finish { cuts: vec![cut], points: true, ..Finish::default() }.build(m.mesh().corners.clone(), 1.0, &m.level, false);
        let x: Vec<f64> = left.positions(1.0).iter().map(|p| p[0]).collect();
        assert!(!x.is_empty() && x.iter().all(|&x| x >= 119.9), "{x:?}");
    }

    #[test]
    fn views_are_named_after_where_one_stands() {
        for (yaw, pitch, right, up) in [(0.0, 0.0, [1, 0, 0], [0, 0, 1]), (90.0, 0.0, [0, 1, 0], [0, 0, 1]), (180.0, 0.0, [-1, 0, 0], [0, 0, 1]), (0.0, 90.0, [1, 0, 0], [0, 1, 0])] {
            let c = Camera::new(yaw, pitch, [100, 100]);
            assert_eq!((c.right.map(|v| v.round() as i32), c.up.map(|v| v.round() as i32)), (right, up), "{yaw} {pitch}");
        }
    }

    #[test]
    fn base64_goes_both_ways() {
        for (plain, packed) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(plain.as_bytes()), packed);
            assert_eq!(from_base64(packed).unwrap(), plain.as_bytes());
        }
        assert!(from_base64("a b").is_none());
    }
}
