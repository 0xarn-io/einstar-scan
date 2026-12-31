//! Small distinctive spots in the colour pictures, such as print, stickers or grain. They
//! are recognised again from other sides and distances, so they tell where the scanner is
//! without knowing anything beforehand.

use rayon::prelude::*;

use crate::calibration::{matmul, mul, transpose, Vec3};
use crate::planes::cross;
use crate::texture::Texture;
use crate::track::{dot, solve_rigid, Pose};

/// Spots kept per picture size.
const MOST: usize = 350;
/// Pixels around a spot that describe it.
const REACH: i32 = 13;
/// Spots that have to move together.
const TOGETHER: usize = 10;
/// How far, in mm, a spot may be from where the others say it is.
const OFF: f64 = 4.0;

pub struct Landmarks {
    /// Where each is, from the scanner's own view.
    points: Vec<Vec3>,
    /// What each looks like: which of two pixels nearby is brighter, 256 times.
    signs: Vec<[u64; 4]>,
}

/// Pairs of pixels that are compared, spread around the middle in the same way always.
fn pairs() -> Vec<[f32; 4]> {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut near = || {
        // Two sums make the middle more likely.
        let v = (random.next() % 1000 + random.next() % 1000) as f32 / 1000.0 - 1.0;
        v * (REACH as f32 - 3.0) * 0.7
    };
    (0..256).map(|_| [near(), near(), near(), near()]).collect()
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 11
    }
}

impl Landmarks {
    /// `points` are what the scanner saw, densely.
    pub fn new(texture: &Texture, points: &[Vec3]) -> Self {
        let pairs = pairs();
        let one = |level: usize| -> Vec<(Vec3, [u64; 4])> {
            let (size, data) = texture.level(level);
            let (w, h) = (size.0 as i32, size.1 as i32);
            // The closest point behind every pixel.
            let mut depth: Vec<Option<Vec3>> = vec![None; data.len()];
            for &p in points {
                if let Some((u, v)) = texture.pixel(level, p) {
                    let i = v.round() as usize * size.0 + u.round() as usize;
                    if depth[i].is_none_or(|q| p[2] < q[2]) {
                        depth[i] = Some(p);
                    }
                }
            }
            // Edges of a mark often have no depth of their own.
            let known = depth.clone();
            for i in size.0 + 1..depth.len() - size.0 - 1 {
                if known[i].is_none() {
                    depth[i] = [i - 1, i + 1, i - size.0, i + size.0].iter().find_map(|&j| known[j]);
                }
            }
            let at = |x: i32, y: i32| i32::from(data[(y * w + x) as usize]);
            // Corners: brightness changes along both directions. The best of every small cell.
            const CELL: i32 = 7;
            let edge = REACH + 2;
            let row = |cy: i32| {
                let mut corners: Vec<(f32, i32, i32)> = Vec::new();
                for cx in (edge..w - edge - CELL).step_by(CELL as usize) {
                    let mut best = (0.0f32, 0, 0);
                    for y in cy..cy + CELL {
                        for x in cx..cx + CELL {
                            if depth[(y * w + x) as usize].is_none() {
                                continue;
                            }
                            let (mut xx, mut yy, mut xy) = (0i32, 0i32, 0i32);
                            for v in y - 2..=y + 2 {
                                for u in x - 2..=x + 2 {
                                    let (gx, gy) = (at(u + 1, v) - at(u - 1, v), at(u, v + 1) - at(u, v - 1));
                                    (xx, yy, xy) = (xx + gx * gx, yy + gy * gy, xy + gx * gy);
                                }
                            }
                            let (xx, yy, xy) = (xx as f32, yy as f32, xy as f32);
                            let weaker = (xx + yy) / 2.0 - ((xx - yy).powi(2) / 4.0 + xy * xy).sqrt();
                            if weaker > best.0 {
                                best = (weaker, x, y);
                            }
                        }
                    }
                    if best.0 > 2000.0 {
                        corners.push(best);
                    }
                }
                corners
            };
            let rows: Vec<i32> = (edge..h - edge - CELL).step_by(CELL as usize).collect();
            let mut corners: Vec<_> = rows.into_par_iter().flat_map_iter(row).collect();
            corners.sort_by(|a, b| b.0.total_cmp(&a.0));
            corners.truncate(MOST);
            let soft = |x: i32, y: i32| (-1..=1).map(|v| (-1..=1).map(|u| at(x + u, y + v)).sum::<i32>()).sum::<i32>();
            let describe = |(_, x, y): (f32, i32, i32)| {
                // Turned with the picture: towards where it gets brighter.
                let (mut mx, mut my) = (0.0f32, 0.0f32);
                for v in -7i32..=7 {
                    for u in -7i32..=7 {
                        if u * u + v * v <= 50 {
                            let b = at(x + u, y + v) as f32;
                            (mx, my) = (mx + b * u as f32, my + b * v as f32);
                        }
                    }
                }
                let (sin, cos) = my.atan2(mx).sin_cos();
                let look = |u: f32, v: f32| soft(x + (u * cos - v * sin).round() as i32, y + (u * sin + v * cos).round() as i32);
                let mut sign = [0u64; 4];
                for (k, [a, b, c, d]) in pairs.iter().enumerate() {
                    sign[k / 64] |= u64::from(look(*a, *b) < look(*c, *d)) << (k % 64);
                }
                (depth[(y * w + x) as usize].unwrap(), sign)
            };
            corners.into_par_iter().map(describe).collect()
        };
        let (large, small) = rayon::join(|| one(0), || one(1));
        let (points, signs) = large.into_iter().chain(small).unzip();
        Landmarks { points, signs }
    }

    /// The movement that takes this view into `other`'s and how many landmarks agree on it.
    pub fn find(&self, other: &Landmarks) -> Option<(Pose, usize)> {
        let mut same: Vec<(Vec3, Vec3)> = Vec::new();
        for (p, a) in self.points.iter().zip(&self.signs) {
            let (mut best, mut second, mut at) = (257, 257, 0);
            for (i, b) in other.signs.iter().enumerate() {
                let apart = a.iter().zip(b).map(|(a, b)| (a ^ b).count_ones()).sum::<u32>();
                if apart < best {
                    // The same spot is often found at both picture sizes.
                    let twin = best < 257 && distance(other.points[i], other.points[at]) < OFF;
                    (best, second, at) = (apart, if twin { second } else { best }, i);
                } else if apart < second && distance(other.points[i], other.points[at]) >= OFF {
                    second = apart;
                }
            }
            if best < 70 && best * 10 < second * 9 {
                same.push((*p, other.points[at]));
            }
        }
        if same.len() < TOGETHER {
            return None;
        }
        let mut random = Random(0x1234_5678_9abc_def1);
        let mut best: (Pose, usize) = (Pose::default(), 0);
        for _ in 0..400 {
            let three: [usize; 3] = std::array::from_fn(|_| random.next() as usize % same.len());
            let [a, b, c] = three.map(|i| same[i]);
            let alike = |x: (Vec3, Vec3), y: (Vec3, Vec3)| {
                let d = distance(x.0, y.0);
                d > 12.0 && (d - distance(x.1, y.1)).abs() < OFF
            };
            if !(alike(a, b) && alike(b, c) && alike(a, c)) {
                continue;
            }
            let (Some(from), Some(to)) = (frame(a.0, b.0, c.0), frame(a.1, b.1, c.1)) else { continue };
            let r = matmul(&transpose(&to), &from);
            let middle = |p: [Vec3; 3]| -> Vec3 { std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0) };
            let (m, n) = (mul(&r, middle([a.0, b.0, c.0])), middle([a.1, b.1, c.1]));
            let pose = Pose { r, t: std::array::from_fn(|k| n[k] - m[k]) };
            let count = same.iter().filter(|(p, q)| distance(pose.apply(*p), *q) < OFF * 1.5).count();
            if count > best.1 {
                best = (pose, count);
            }
        }
        let mut pose = best.0;
        for _ in 0..4 {
            let near: Vec<_> = same.iter().filter(|(p, q)| distance(pose.apply(*p), *q) < OFF).copied().collect();
            if near.len() < TOGETHER {
                return None;
            }
            pose = solve_rigid(&near, pose)?;
            best = (pose, near.len());
        }
        (best.1 * 4 > same.len()).then_some(best)
    }
}

fn distance(a: Vec3, b: Vec3) -> f64 {
    let d: Vec3 = std::array::from_fn(|k| a[k] - b[k]);
    dot(d, d).sqrt()
}

/// Axes that go with a triangle, as rows.
fn frame(a: Vec3, b: Vec3, c: Vec3) -> Option<[Vec3; 3]> {
    let less = |a: Vec3, b: Vec3| -> Vec3 { std::array::from_fn(|k| a[k] - b[k]) };
    let unit = |v: Vec3| {
        let n = dot(v, v).sqrt();
        (n > 5.0).then(|| v.map(|c| c / n))
    };
    let x = unit(less(b, a))?;
    let side = less(c, a);
    let along = dot(side, x);
    let y = unit(std::array::from_fn(|k| side[k] - along * x[k]))?;
    Some([x, y, cross(x, y)])
}
