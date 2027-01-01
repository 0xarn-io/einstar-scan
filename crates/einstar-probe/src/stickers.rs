//! Finds the round reference stickers (a white dot in a black ring) and the numbered tags
//! in the colour picture, and where they are in space.

use std::collections::BTreeMap;

use crate::calibration::{mul, transpose, Camera, Vec3};
use crate::capture::DARK;
use crate::markers::Ticked;
use crate::planes::{cross, normalize};
use crate::tags;
use crate::track::{solve, Pose, Surface};

/// Radius of the white dot, in mm: common stickers have dots of 3 to 12 mm across, large
/// ones 25 mm.
const RADIUS: [f64; 2] = [1.0, 14.0];
/// Directions in which the edge of a dot is looked for.
const RAYS: usize = 32;
/// Brightness that may separate a dot from its ring; pictures differ a lot.
const LEVELS: [u8; 6] = [30, 50, 80, 120, 175, 235];
/// Size of a dot in the picture, in pixels.
const PIXELS: [usize; 2] = [14, 10000];

/// A sticker as one picture shows it, from the scanner's view. The corners of a tag count as
/// four stickers with a number.
#[derive(Clone, Copy, Debug)]
pub struct Sticker {
    pub at: Vec3,
    pub facing: Vec3,
    /// Of the white dot; 0 for the corner of a tag.
    pub radius: f64,
    /// Which corner of which tag: the tag's number times 4, and 0 to 3. A corner is only ever
    /// the one with the same code.
    pub code: Option<u16>,
}

/// Whether two sightings may be of stickers of the same size; small dots are measured
/// only roughly.
fn alike(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.3 + 0.25 * a.max(b)
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The edge of a dot in the picture.
struct Ring {
    middle: [f64; 2],
    edge: Vec<[f64; 2]>,
}

struct Grey<'a> {
    size: (usize, usize),
    data: &'a [u8],
}

impl Grey<'_> {
    /// Brightness between pixels, if it is inside the picture.
    fn at(&self, x: f64, y: f64) -> Option<f64> {
        let (w, h) = self.size;
        if x < 0.0 || y < 0.0 || x >= (w - 1) as f64 || y >= (h - 1) as f64 {
            return None;
        }
        let (i, fx, fy) = (y as usize * w + x as usize, x.fract(), y.fract());
        let p = |k: usize| f64::from(self.data[i + k]);
        Some((p(0) * (1.0 - fx) + p(1) * fx) * (1.0 - fy) + (p(w) * (1.0 - fx) + p(w + 1) * fx) * fy)
    }

    /// Bright patches that look like an ellipse: the middle and the two half axes.
    fn patches(&self, level: u8) -> Vec<([f64; 2], [[f64; 2]; 2])> {
        let (w, h) = self.size;
        // Runs of bright pixels, joined with those they touch in the row above.
        let mut owner: Vec<usize> = Vec::new();
        fn root(owner: &mut [usize], mut i: usize) -> usize {
            while owner[i] != i {
                owner[i] = owner[owner[i]];
                i = owner[i];
            }
            i
        }
        // Count, then sums of x, y, xx, xy, yy, and whether it touches the border.
        let mut sums: Vec<([f64; 6], bool)> = Vec::new();
        let (mut above, mut row): (Vec<(usize, usize, usize)>, Vec<(usize, usize, usize)>) = (Vec::new(), Vec::new());
        for y in 0..h {
            let line = &self.data[y * w..][..w];
            row.clear();
            let (mut x, mut k) = (0, 0);
            while x < w {
                let Some(from) = line[x..].iter().position(|&v| v >= level).map(|d| x + d) else { break };
                let to = line[from..].iter().position(|&v| v < level).map_or(w, |d| from + d);
                x = to;
                let id = owner.len();
                owner.push(id);
                let n = (to - from) as f64;
                let (a, b, yy) = (from as f64, to as f64 - 1.0, y as f64);
                let sx = (a + b) * n / 2.0;
                let squares = |v: f64| v * (v + 1.0) * (2.0 * v + 1.0) / 6.0;
                sums.push(([n, sx, yy * n, squares(b) - squares(a - 1.0), sx * yy, yy * yy * n], from == 0 || to == w || y == 0 || y == h - 1));
                while k < above.len() && above[k].1 <= from {
                    k += 1;
                }
                let mut j = k;
                while j < above.len() && above[j].0 < to {
                    let (p, q) = (root(&mut owner, above[j].2), root(&mut owner, id));
                    if p != q {
                        owner[q] = p;
                        let from = sums[q];
                        (0..6).for_each(|i| sums[p].0[i] += from.0[i]);
                        sums[p].1 |= from.1;
                    }
                    j += 1;
                }
                row.push((from, to, id));
            }
            std::mem::swap(&mut above, &mut row);
        }
        let mut out = Vec::new();
        for i in (0..owner.len()).filter(|&i| owner[i] == i) {
            let ([n, x, y, xx, xy, yy], border) = sums[i];
            if border || n < PIXELS[0] as f64 || n > PIXELS[1] as f64 {
                continue;
            }
            let (mx, my) = (x / n, y / n);
            let (a, b, c) = (xx / n - mx * mx, xy / n - mx * my, yy / n - my * my);
            let (mean, gap) = ((a + c) / 2.0, ((a - c).powi(2) / 4.0 + b * b).sqrt());
            let (long, short) = (2.0 * (mean + gap).sqrt(), 2.0 * (mean - gap).max(0.0).sqrt());
            if short < 0.25 * long || (n / (std::f64::consts::PI * long * short) - 1.0).abs() > 0.2 {
                continue;
            }
            let turn = b.atan2((a - c) / 2.0) / 2.0;
            let (s, c) = turn.sin_cos();
            out.push(([mx, my], [[c * long, s * long], [-s * short, c * short]]));
        }
        out
    }

    /// Where a bright patch ends, if it is a dot with a dark ring all around.
    fn ring(&self, middle: [f64; 2], axes: [[f64; 2]; 2]) -> Option<Ring> {
        let mut edge = Vec::with_capacity(RAYS);
        for k in 0..RAYS {
            let (s, c) = (k as f64 / RAYS as f64 * std::f64::consts::TAU).sin_cos();
            let way = [0, 1].map(|i| axes[0][i] * c + axes[1][i] * s);
            let length = way[0].hypot(way[1]);
            let look = |t: f64| self.at(middle[0] + way[0] * t, middle[1] + way[1] * t);
            let inside = look(0.4)?;
            // The ring is the darkest place soon after the edge.
            let step = (0.25 / length).min(0.1);
            let (mut dark, mut dark_at, mut t) = (f64::MAX, 0.0, 0.7);
            while t < 1.35 + 1.5 / length {
                let v = look(t)?;
                if v < dark {
                    (dark, dark_at) = (v, t);
                }
                t += step;
            }
            if dark > 0.6 * inside || inside - dark < 12.0 {
                return None;
            }
            // Between the two, where the brightness is halfway.
            let half = (inside + dark) / 2.0;
            let (mut t, mut before) = (0.4, inside);
            let at = loop {
                t += step;
                let v = look(t)?;
                if v < half {
                    break t - step * (half - v) / (before - v).max(1e-9);
                }
                if t > dark_at {
                    return None;
                }
                before = v;
            };
            edge.push([middle[0] + way[0] * at, middle[1] + way[1] * at]);
        }
        Some(Ring { middle, edge })
    }

    fn rings(&self) -> Vec<Ring> {
        let found: Vec<Vec<Ring>> = std::thread::scope(|scope| {
            let threads: Vec<_> = LEVELS.map(|level| scope.spawn(move || self.patches(level).into_iter().filter_map(|(m, a)| self.ring(m, a)).collect())).into();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        // The same dot shows at several levels. The highest one is least disturbed.
        let mut out: Vec<Ring> = Vec::new();
        for ring in found.into_iter().rev().flatten() {
            let near = |r: &Ring| (r.middle[0] - ring.middle[0]).hypot(r.middle[1] - ring.middle[1]) < 3.0;
            if !out.iter().any(near) {
                out.push(ring);
            }
        }
        out
    }
}

/// Whether a bright dot with a dark ring is a sticker. The ring ends where the surface with
/// the sticker begins, which is lighter: measured on 2800 sightings, only 6 did not show it.
/// On a black thing it cannot show, so there the dot has to be white and large enough to be
/// surely round. Small signs on a screen in the background are neither.
fn genuine(rgb: &[u8], (w, h): (usize, usize), ring: &Ring) -> bool {
    const ROUND: f64 = 3.5;
    // At so many times the edge's distance, and some pixels more.
    let mean = |t: f64, more: f64| -> Vec3 {
        let mut sum = [0.0; 3];
        for e in &ring.edge {
            let way = [e[0] - ring.middle[0], e[1] - ring.middle[1]];
            let t = t + more / way[0].hypot(way[1]);
            let [x, y] = [0, 1].map(|i| (ring.middle[i] + way[i] * t).round().max(0.0) as usize);
            let i = y.min(h - 1) * w + x.min(w - 1);
            (0..3).for_each(|k| sum[k] += f64::from(rgb[3 * i + k]));
        }
        sum.map(|v| v / ring.edge.len() as f64)
    };
    let (dot, dark, around) = (mean(0.3, 0.0), mean(1.4, 0.0)[1], mean(2.1, 0.8)[1]);
    if around - dark > (0.1 * (dot[1] - dark)).max(8.0) {
        return true;
    }
    // Untreated pictures show white as greenish, with red and blue alike; bright white is 255
    // in all three.
    let [r, g, b] = dot.map(|v| v - f64::from(DARK));
    let (low, high) = (r.min(b), r.max(b));
    let white = high - low < 0.3 * high + 4.0 && high < 1.2 * g + 8.0 && low > 0.4 * g - 4.0;
    white && ring.edge.iter().all(|e| (e[0] - ring.middle[0]).hypot(e[1] - ring.middle[1]) > ROUND)
}

/// The direction in the camera's view that ends up at a pixel.
pub fn direction(c: &Camera, [x, y]: [f64; 2]) -> Vec3 {
    let goal = [(x - c.cx) / c.fx, (y - c.cy) / c.fy];
    let mut at = goal;
    for _ in 0..8 {
        let now = c.project([at[0], at[1], 1.0]);
        at = [at[0] + goal[0] - (now.0 - c.cx) / c.fx, at[1] + goal[1] - (now.1 - c.cy) / c.fy];
    }
    [at[0], at[1], 1.0]
}

/// The corners of a tag, if they make a square.
fn square(corners: &[Vec3], facing: Vec3, id: u16) -> Option<[Sticker; 4]> {
    let sides: [f64; 4] = std::array::from_fn(|k| distance(corners[k], corners[(k + 1) % 4]));
    let across = [distance(corners[0], corners[2]), distance(corners[1], corners[3])];
    let side = sides.iter().sum::<f64>() / 4.0;
    let even = sides.iter().all(|s| (s / side - 1.0).abs() < 0.1) && across.iter().all(|a| (a / side / 2f64.sqrt() - 1.0).abs() < 0.1);
    even.then(|| std::array::from_fn(|k| Sticker { at: corners[k], facing, radius: 0.0, code: Some(id * 4 + k as u16) }))
}

/// Finds the stickers and tags. `camera` is the colour camera for pictures of this size, relative
/// to the view of `surface`.
pub fn find(rgb: &[u8], size: (usize, usize), camera: &Camera, surface: &Surface, ticked: &Ticked) -> Vec<Sticker> {
    find_all(rgb, size, camera, surface, ticked).0
}

/// The same, and the tags that were read where the depth image does not tell their place.
pub fn find_all(rgb: &[u8], size: (usize, usize), camera: &Camera, surface: &Surface, ticked: &Ticked) -> (Vec<Sticker>, Vec<tags::Seen>) {
    const CELL: usize = 8;
    if ticked.none() {
        return Default::default();
    }
    // Tags are found in any case, as the squares in them are no dots.
    let grey: Vec<u8> = rgb.chunks_exact(3).map(|p| p[1]).collect();
    let (mut rings, mut tags) = rayon::join(|| if ticked.dots() { Grey { size, data: &grey }.rings() } else { Vec::new() }, || tags::find(&grey, size));
    // White squares in a tag are no dots.
    let inside = |r: &Ring| tags.iter().any(|t| (0..4).all(|k| {
        let (a, b) = (t.corners[k], t.corners[(k + 1) % 4]);
        (b[0] - a[0]) * (r.middle[1] - a[1]) > (b[1] - a[1]) * (r.middle[0] - a[0])
    }));
    rings.retain(|r| genuine(rgb, size, r) && !inside(r));
    // Two with the same number tell nothing, unless one was read worse and is another one.
    let all: Vec<(u16, u8)> = tags.iter().map(|t| (t.id, t.fixed)).collect();
    tags.retain(|t| all.iter().filter(|o| o.0 == t.id && o.1 <= t.fixed).count() == 1);
    let dots = rings.len();
    rings.extend(tags.iter().map(|t| Ring { middle: [0, 1].map(|k| t.corners.iter().map(|c| c[k]).sum::<f64>() / 4.0), edge: t.corners.to_vec() }));
    if rings.is_empty() {
        return Default::default();
    }
    // Which parts of the depth image can be seen where in the picture.
    let (w, h) = (size.0.div_ceil(CELL), size.1.div_ceil(CELL));
    let mut wanted = vec![false; w * h];
    let reach = |r: &Ring| r.edge.iter().map(|e| (e[0] - r.middle[0]).hypot(e[1] - r.middle[1])).fold(0.0, f64::max) * if r.edge.len() == 4 { 1.0 } else { 1.7 } + 3.0;
    let area = |r: &Ring| {
        let far = reach(r);
        let cell = |v: f64, n: usize| ((v.max(0.0) / CELL as f64) as usize).min(n - 1);
        (cell(r.middle[0] - far, w)..=cell(r.middle[0] + far, w), cell(r.middle[1] - far, h)..=cell(r.middle[1] + far, h))
    };
    for r in &rings {
        let (xs, ys) = area(r);
        ys.for_each(|y| xs.clone().for_each(|x| wanted[y * w + x] = true));
    }
    let mut cells: Vec<Vec<([f64; 2], Vec3)>> = vec![Vec::new(); w * h];
    let [f, cx, cy] = surface.lens;
    for y in (0..surface.size.1).step_by(2) {
        for x in (0..surface.size.0).step_by(2) {
            let z = f64::from(surface.depth[y * surface.size.0 + x]);
            if z <= 0.0 {
                continue;
            }
            let p = [(x as f64 - cx) * z / f, (y as f64 - cy) * z / f, z];
            let q: Vec3 = { let q = mul(&camera.r, p); std::array::from_fn(|k| q[k] + camera.t[k]) };
            if q[2] <= 1.0 {
                continue;
            }
            let (u, v) = camera.project(q);
            if u < 0.0 || v < 0.0 || u >= size.0 as f64 || v >= size.1 as f64 {
                continue;
            }
            let cell = v as usize / CELL * w + u as usize / CELL;
            if wanted[cell] {
                cells[cell].push(([u, v], p));
            }
        }
    }
    let back = transpose(&camera.r);
    let eye = mul(&back, camera.t.map(|v| -v));
    let out: Vec<Sticker> = rings.iter().enumerate().filter_map(|(i, r)| {
        let far = reach(r);
        let (xs, ys) = area(r);
        let near: Vec<Vec3> = ys.flat_map(|y| xs.clone().map(move |x| y * w + x)).flat_map(|c| &cells[c])
            .filter(|(u, _)| (u[0] - r.middle[0]).hypot(u[1] - r.middle[1]) < far).map(|&(_, p)| p).collect();
        let (on, facing) = plane(&near)?;
        // The edge, on that plane, must be a circle.
        let meet = |e: [f64; 2]| -> Option<Vec3> {
            let way = mul(&back, direction(camera, e));
            let down = dot(way, facing);
            let t = dot(std::array::from_fn(|k| on[k] - eye[k]), facing) / down;
            (down < 0.0 && t > 0.0).then(|| std::array::from_fn(|k| eye[k] + way[k] * t))
        };
        let edge: Vec<Vec3> = r.edge.iter().map(|&e| meet(e)).collect::<Option<_>>()?;
        Some(match i.checked_sub(dots) {
            None => vec![circle(&edge, facing).filter(|s| ticked.dot(2.0 * s.radius))?],
            Some(t) => {
                let wide = (0..4).map(|k| distance(edge[k], edge[(k + 1) % 4])).sum::<f64>() / 4.0;
                square(&edge, facing, tags[t].id).filter(|_| ticked.tag(wide))?.to_vec()
            }
        })
    }).flatten().collect();
    tags.retain(|t| out.iter().all(|s| s.code.is_none_or(|c| c / 4 != t.id)));
    (out, tags)
}

/// The plane through points, without the few that lie far off: a point and the direction
/// towards the scanner.
fn plane(points: &[Vec3]) -> Option<(Vec3, Vec3)> {
    let mut kept: Vec<Vec3> = points.to_vec();
    let mut out = None;
    for _ in 0..4 {
        if kept.len() < 12 {
            return None;
        }
        let n = kept.len() as f64;
        let on: Vec3 = std::array::from_fn(|k| kept.iter().map(|p| p[k]).sum::<f64>() / n);
        // z = a x + b y + c, about the middle. Solved with the solver for six unknowns.
        let mut a = [[0.0; 6]; 6];
        let mut b = [0.0; 6];
        for p in &kept {
            let row = [p[0] - on[0], p[1] - on[1]];
            for i in 0..2 {
                (0..=i).for_each(|j| a[i][j] += row[i] * row[j]);
                b[i] += row[i] * (p[2] - on[2]);
            }
        }
        (2..6).for_each(|i| a[i][i] = 1.0);
        let x = solve(&a, &b)?;
        let facing = normalize([x[0], x[1], -1.0]);
        let off = |p: &Vec3| dot(std::array::from_fn(|k| p[k] - on[k]), facing).abs();
        let mut all: Vec<f64> = points.iter().map(off).collect();
        let middle = all.len() / 2;
        let typical = *all.select_nth_unstable_by(middle, f64::total_cmp).1;
        if typical > 0.6 {
            return None;
        }
        out = Some((on, facing));
        kept = points.iter().filter(|p| off(p) < (typical * 3.0).max(0.1)).copied().collect();
    }
    out
}

/// The circle through the edge of a dot, if it is one.
fn circle(edge: &[Vec3], facing: Vec3) -> Option<Sticker> {
    let (side, up) = across(facing);
    let from = edge[0];
    let flat: Vec<[f64; 2]> = edge.iter().map(|p| {
        let d: Vec3 = std::array::from_fn(|k| p[k] - from[k]);
        [dot(d, side), dot(d, up)]
    }).collect();
    // The middle of the area inside.
    let (mut area, mut mx, mut my) = (0.0, 0.0, 0.0);
    for (k, a) in flat.iter().enumerate() {
        let b = flat[(k + 1) % flat.len()];
        let part = a[0] * b[1] - b[0] * a[1];
        area += part;
        mx += (a[0] + b[0]) * part;
        my += (a[1] + b[1]) * part;
    }
    let (mx, my) = (mx / (3.0 * area), my / (3.0 * area));
    let far: Vec<f64> = flat.iter().map(|p| (p[0] - mx).hypot(p[1] - my)).collect();
    let radius = far.iter().sum::<f64>() / far.len() as f64;
    let uneven = (far.iter().map(|r| (r - radius).powi(2)).sum::<f64>() / far.len() as f64).sqrt();
    if !(RADIUS[0]..=RADIUS[1]).contains(&radius) || uneven > 0.1 * radius {
        return None;
    }
    Some(Sticker { at: std::array::from_fn(|k| from[k] + side[k] * mx + up[k] * my), facing, radius, code: None })
}

/// A sticker seen from the scanner and the one it is known to be.
#[derive(Clone, Copy, Debug)]
pub struct Pin {
    pub here: Vec3,
    pub there: Vec3,
    /// Of the known one.
    pub facing: Vec3,
    /// It has a number, so it is no other one.
    pub sure: bool,
}

/// How much one sticker counts when a depth image is laid onto the model, compared with
/// all of its surface: along the sticker's own surface, where only stickers tell on a flat
/// thing, and towards the scanner, where the depth image knows as much.
const SHARE: [f64; 2] = [0.02, 0.002];

impl Pin {
    /// Rows and errors for finding a better pose, with how much each counts: the turn
    /// about `pivot` measured at `reach`, then the shift. Nothing when further off than
    /// `gate`.
    pub fn rows(&self, pose: &Pose, pivot: Vec3, reach: f64, gate: f64) -> Option<[([f64; 6], f64, f64); 3]> {
        let q = pose.apply(self.here);
        let d: Vec3 = std::array::from_fn(|k| self.there[k] - q[k]);
        let far = dot(d, d).sqrt();
        if far >= gate {
            return None;
        }
        let soft = (1.0 - (far / gate).powi(2)).powi(2);
        let arm: Vec3 = std::array::from_fn(|k| (q[k] - pivot[k]) / reach);
        let (side, up) = across(self.facing);
        Some([(side, SHARE[0]), (up, SHARE[0]), (self.facing, SHARE[1])].map(|(n, share)| {
            let turn = cross(arm, n);
            ([turn[0], turn[1], turn[2], n[0], n[1], n[2]], dot(d, n), share * soft)
        }))
    }

    pub fn off(&self, pose: &Pose) -> f64 {
        let q = pose.apply(self.here);
        distance(q, self.there)
    }
}

/// Two directions at right angles to `n` and to each other.
pub fn across(n: Vec3) -> (Vec3, Vec3) {
    let side = normalize(cross(n, if n[0].abs() < 0.7 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    (side, cross(n, side))
}

pub fn distance(a: Vec3, b: Vec3) -> f64 {
    let d: Vec3 = std::array::from_fn(|k| a[k] - b[k]);
    dot(d, d).sqrt()
}

/// The same sticker is never found further off than this once the place is right, in mm.
const SAME: f64 = 3.0;
/// Times a sticker must have been seen to count by itself. A pattern needs no more.
const FIRM: u32 = 3;
/// So many stickers make a pattern that is worth a try.
pub const PATTERN: usize = 4;
/// The corners of one tag.
pub const TAG: usize = 4;
/// So many in the right pattern are no accident, whatever the surface looks like.
pub const SURE: usize = 5;
/// A tag that was seen elsewhere so many times has been moved.
const MOVED: u32 = 10;
/// A sticker that was seen just once is forgotten after so many frames.
const FORGET: usize = 100;

#[derive(Clone, Copy, Debug)]
struct Known {
    at: Vec3,
    facing: Vec3,
    radius: f64,
    code: Option<u16>,
    seen: u32,
    /// Number of the frame that saw it first.
    since: usize,
    /// Times in a row that a tag was seen somewhere else.
    moved: u32,
}

impl Known {
    fn new(s: &Sticker, at: Vec3, facing: Vec3, seen: u32, since: usize) -> Self {
        Known { at, facing, radius: s.radius, code: s.code, seen, since, moved: 0 }
    }

    /// Whether it may be this one, by what it looks like.
    fn like(&self, s: &Sticker) -> bool {
        self.code == s.code && alike(self.radius, s.radius)
    }
}

/// The stickers of a scan, in the space of its model.
#[derive(Default)]
pub struct Board {
    known: Vec<Known>,
    /// Frames learned from.
    frames: usize,
}

impl Board {
    /// The stickers one frame saw, as if they were known for long.
    pub fn of(seen: &[Sticker]) -> Self {
        Board { known: seen.iter().map(|s| Known::new(s, s.at, s.facing, FIRM, 0)).collect(), frames: 0 }
    }

    pub fn clear(&mut self) {
        self.known.clear();
    }

    /// Forgets the kinds that are no longer looked for.
    pub fn keep(&mut self, ticked: &Ticked) {
        let sides: BTreeMap<u16, Vec3> = self.known.iter().filter_map(|k| Some((k.code?, k.at))).collect();
        self.known.retain(|k| match k.code {
            None => ticked.dot(2.0 * k.radius),
            Some(c) => {
                let first = c / TAG as u16 * TAG as u16;
                sides.get(&first).zip(sides.get(&(first + 1))).is_some_and(|(a, b)| ticked.tag(distance(*a, *b)))
            }
        });
    }

    /// How many stickers were seen often enough to rely on.
    pub fn count(&self) -> usize {
        self.firm().count()
    }

    fn firm(&self) -> impl Iterator<Item = &Known> {
        self.known.iter().filter(|k| k.seen >= FIRM)
    }

    /// The stickers it relies on.
    pub fn known(&self) -> Vec<Sticker> {
        self.firm().map(|k| Sticker { at: k.at, facing: k.facing, radius: k.radius, code: k.code }).collect()
    }

    /// Whether one is known. Without a place only the number of a tag can tell.
    pub fn knows(&self, pose: Option<&Pose>, s: &Sticker) -> bool {
        self.firm().any(|k| k.like(s) && match pose {
            Some(pose) => distance(k.at, pose.apply(s.at)) < 2.0 * SAME,
            None => s.code.is_some(),
        })
    }

    /// Whether a plain dot is only a white square of a known tag, taken for a sticker because
    /// the tag could not be read, as at the border of the picture.
    pub fn in_tag(&self, pose: &Pose, s: &Sticker) -> bool {
        s.code.is_none() && self.covered(pose.apply(s.at), mul(&pose.r, s.facing))
    }

    /// Whether a place lies within a known tag, on the side it is printed on.
    fn covered(&self, at: Vec3, facing: Vec3) -> bool {
        self.firm().filter(|k| k.code.is_some_and(|c| usize::from(c) % TAG == 0) && dot(k.facing, facing) > 0.0).any(|first| {
            let to = |p: Vec3| -> Vec3 { std::array::from_fn(|i| p[i] - first.at[i]) };
            let side = |k: u16| self.firm().find(|o| o.code == first.code.map(|c| c + k)).map(|o| to(o.at));
            let Some((x, y)) = side(1).zip(side(3)) else { return false };
            let along = |way: Vec3| (0.0..1.0).contains(&(dot(to(at), way) / dot(way, way)));
            along(x) && along(y) && dot(to(at), first.facing).abs() < SAME
        })
    }

    /// Remembers what was seen from a place that is certain.
    pub fn learn(&mut self, pose: &Pose, seen: &[Sticker]) {
        self.frames += 1;
        let now = self.frames;
        self.known.retain(|k| k.seen > 1 || now - k.since < FORGET);
        // A tag moves as a whole, though one corner may stay about where it was.
        let moved: Vec<u16> = seen.iter().filter_map(|s| {
            let k = self.known.iter().find(|k| s.code.is_some() && k.code == s.code)?;
            (distance(k.at, pose.apply(s.at)) >= SAME).then_some(s.code? / 4)
        }).collect();
        for s in seen {
            let (at, facing) = (pose.apply(s.at), mul(&pose.r, s.facing));
            // A tag is known by its number, a plain dot by its place.
            let near = self.known.iter_mut().filter(|k| k.code == s.code).map(|k| (distance(k.at, at), k)).min_by(|a, b| a.0.total_cmp(&b.0));
            match near {
                Some((far, k)) if far < SAME && s.code.is_none_or(|c| !moved.contains(&(c / 4))) => {
                    k.moved = 0;
                    k.seen += 1;
                    let part = 1.0 / f64::from(k.seen.min(50));
                    k.at = std::array::from_fn(|i| k.at[i] + (at[i] - k.at[i]) * part);
                    k.radius += (s.radius - k.radius) * part;
                    k.facing = normalize(std::array::from_fn(|i| k.facing[i] + (facing[i] - k.facing[i]) * part));
                }
                Some((_, k)) if s.code.is_some() => {
                    k.moved += 1;
                    if k.moved >= MOVED {
                        *k = Known::new(s, at, facing, 1, now);
                    }
                }
                // Too near to be another sticker.
                Some((far, _)) if far < 2.0 * SAME => {}
                _ => self.known.push(Known::new(s, at, facing, 1, now)),
            }
        }
        if seen.iter().any(|s| s.code.is_some()) || seen.iter().any(|s| self.in_tag(pose, s)) {
            let squares: Vec<Vec3> = self.known.iter().filter(|k| k.code.is_none() && self.covered(k.at, k.facing)).map(|k| k.at).collect();
            self.known.retain(|k| k.code.is_some() || !squares.contains(&k.at));
        }
    }

    /// Which known stickers those in view are if the scanner is at about `pose`: the ones
    /// nearest to each other, or with the same number, not more than `gate` apart, that lie in
    /// the same pattern.
    pub fn pins(&self, pose: &Pose, seen: &[Sticker], gate: f64) -> Vec<Pin> {
        let placed: Vec<Vec3> = seen.iter().map(|s| pose.apply(s.at)).collect();
        let mut out: Vec<Pin> = Vec::new();
        for (s, &at) in seen.iter().zip(&placed) {
            let Some(k) = self.known.iter().filter(|k| k.code == s.code).min_by(|a, b| distance(a.at, at).total_cmp(&distance(b.at, at))) else { continue };
            let far = distance(k.at, at);
            let taken = s.code.is_none() && seen.iter().zip(&placed).any(|(o, &other)| o.code.is_none() && distance(other, k.at) < far);
            if far < gate && !taken && k.like(s) && dot(mul(&pose.r, s.facing), k.facing) > 0.7 {
                out.push(Pin { here: s.at, there: k.at, facing: k.facing, sure: s.code.is_some() });
            }
        }
        // Whatever the place, the distances between stickers stay the same.
        let fits = |a: &Pin, b: &Pin| (distance(a.here, b.here) - distance(a.there, b.there)).abs() < SAME;
        if out.len() > 1 {
            let count = |p: &Pin| out.iter().filter(|o| fits(p, o)).count();
            let Some(best) = out.iter().max_by_key(|p| count(p)).copied() else { return out };
            out.retain(|p| fits(&best, p));
        }
        if out.len() < PATTERN {
            out.retain(|p| self.firm().any(|k| k.at == p.there));
        }
        // One or two are easily others than the ones meant, and so are all in a row or grid.
        let far = out.iter().map(|p| p.off(pose)).fold(0.0, f64::max);
        let numbered = out.iter().filter(|p| p.sure).count() >= TAG;
        if !numbered && (far > 2.0 * SAME && out.len() < 3 || self.repeats(&out, far)) {
            out.clear();
        }
        out
    }

    /// The stickers in `pins`, up to `far` off, could as well be others beside them.
    fn repeats(&self, pins: &[Pin], far: f64) -> bool {
        let Some(first) = pins.first().map(|p| p.there) else { return false };
        self.known.iter().filter(|k| (2.0 * SAME..far / 0.3).contains(&distance(k.at, first))).any(|k| {
            let aside: Vec3 = std::array::from_fn(|i| k.at[i] - first[i]);
            let fitting = pins.iter().filter(|p| {
                let at = std::array::from_fn(|i| p.there[i] + aside[i]);
                self.known.iter().any(|k| distance(k.at, at) < SAME)
            }).count();
            fitting * 2 > pins.len().max(3)
        })
    }

    /// Where the scanner is according to the stickers alone, starting from `pose`.
    pub fn settle(&self, pose: &Pose, seen: &[Sticker], gate: f64) -> Option<Pose> {
        let pins = self.pins(pose, seen, gate);
        (pins.len() >= 3).then(|| fit(&pins, *pose, gate * 2.0)).flatten()
    }

    /// Where the scanner is by the known tags in view, if most of them say the same. The more
    /// there are and the further apart, the better.
    fn by_tags(&self, seen: &[Sticker]) -> Option<Pose> {
        // By their numbers, so that the corners of a tag come one after the other.
        let known: BTreeMap<u16, &Known> = self.firm().filter_map(|k| Some((k.code?, k))).collect();
        let mut found: BTreeMap<u16, Pin> = seen.iter().filter_map(|s| {
            let k = known.get(&s.code?)?;
            Some((s.code?, Pin { here: s.at, there: k.at, facing: k.facing, sure: true }))
        }).collect();
        let whole: Vec<u16> = found.keys().filter(|&c| (0..4).all(|k| found.contains_key(&(c / 4 * 4 + k)))).copied().collect();
        found.retain(|c, _| whole.contains(c));
        let pins: Vec<Pin> = found.into_values().collect();
        let place = |tag: &[Pin]| {
            let turned = |p: fn(&Pin) -> Vec3| {
                let c: Vec<Vec3> = tag.iter().map(p).collect();
                let up = cross(std::array::from_fn(|k| c[1][k] - c[3][k]), std::array::from_fn(|k| c[2][k] - c[0][k]));
                frame(c[0], c[2], up)
            };
            let guess = turned(|p| p.there).after(&turned(|p| p.here).inverse());
            fit(tag, guess, 4.0 * SAME)
        };
        let agree = |pose: &Pose| pins.iter().filter(|p| p.off(pose) < 2.0 * SAME).copied().collect::<Vec<_>>();
        // One small tag tells the direction only roughly, so others far away may seem off:
        // those near it are added first.
        let best = pins.chunks_exact(TAG).filter_map(|tag| {
            let mut pose = place(tag)?;
            for _ in 0..3 {
                let with = agree(&pose);
                if with.len() < TAG {
                    return None;
                }
                pose = fit(&with, pose, 4.0 * SAME)?;
            }
            Some((agree(&pose).len(), pose))
        }).max_by_key(|b| b.0)?;
        (best.0 * 2 > pins.len()).then_some(best.1)
    }

    /// Where the space of these stickers lies in that of others, by the tags that both know:
    /// how many tags lie within 2 mm of each other then, and how many both know. None when
    /// that is not most of them.
    pub fn within(&self, other: &Board) -> Option<(Pose, usize, usize)> {
        let mine: Vec<Sticker> = self.known().into_iter().filter(|s| s.code.is_some()).collect();
        let pose = other.by_tags(&mine)?;
        let mut tags: BTreeMap<u16, bool> = BTreeMap::new();
        for s in &mine {
            if let Some(k) = other.firm().find(|k| k.code == s.code) {
                *tags.entry(s.code? / 4).or_insert(true) &= distance(pose.apply(s.at), k.at) < 2.0;
            }
        }
        let together = tags.values().filter(|&&t| t).count();
        (together * 2 > tags.len()).then_some((pose, together, tags.len()))
    }

    /// Finds the place from which the stickers in view form the pattern seen, whatever it was
    /// before, and how many of them have to lie right to be certain. None when several places
    /// are about as good, as in a grid of stickers. Tags tell by themselves.
    pub fn recognise(&self, seen: &[Sticker]) -> Option<(Pose, usize)> {
        if let Some(pose) = self.by_tags(seen) {
            return Some((pose, TAG));
        }
        self.by_pattern(seen).map(|pose| (pose, SURE))
    }

    fn by_pattern(&self, seen: &[Sticker]) -> Option<Pose> {
        const CLOSE: f64 = 1.2;
        const PAIRS: usize = 12;
        /// Stickers in view that are compared; more only take longer.
        const ENOUGH: usize = 12;
        /// Places to look at, roughly and closely. Only repeating patterns need more.
        const TRIES: [usize; 2] = [60_000, 1500];
        let mut known: Vec<Known> = self.known.iter().filter(|k| k.seen > 1 && k.code.is_none()).copied().collect();
        known.sort_by(|a, b| a.at[0].total_cmp(&b.at[0]));
        let dots: Vec<Sticker> = seen.iter().filter(|s| s.code.is_none()).copied().collect();
        let seen: Vec<Sticker> = dots.iter().step_by(dots.len().div_ceil(ENOUGH).max(1)).copied().collect();
        if seen.len() < PATTERN || known.len() < PATTERN {
            return None;
        }
        // Long distances tell more than short ones.
        let mut pairs: Vec<(f64, usize, usize)> = (0..seen.len()).flat_map(|i| (0..i).map(move |j| (i, j))).map(|(i, j)| (distance(seen[i].at, seen[j].at), i, j)).filter(|p| p.0 > 10.0).collect();
        pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
        // Every sticker gets its turn, so that a false one does not spoil all pairs.
        let mut used = vec![0; seen.len()];
        pairs.retain(|&(_, i, j)| {
            let take = used[i] < 3 && used[j] < 3;
            if take {
                used[i] += 1;
                used[j] += 1;
            }
            take
        });
        pairs.truncate(PAIRS);
        let fitting = |pose: &Pose, gate: f64| seen.iter().filter(|s| {
            let (at, facing) = (pose.apply(s.at), mul(&pose.r, s.facing));
            let from = known.partition_point(|k| k.at[0] < at[0] - gate);
            known[from..].iter().take_while(|k| k.at[0] < at[0] + gate).any(|k| distance(k.at, at) < gate && alike(k.radius, s.radius) && dot(k.facing, facing) > 0.7)
        }).count();
        let mut found: Vec<(usize, Pose)> = Vec::new();
        let mut tries = TRIES;
        for a in &known {
            for b in &known {
                let apart = distance(a.at, b.at);
                for &(far, i, j) in &pairs {
                    if (apart - far).abs() > CLOSE || !alike(a.radius, seen[i].radius) || !alike(b.radius, seen[j].radius) {
                        continue;
                    }
                    tries[0] = tries[0].checked_sub(1)?;
                    // Two points and the way they face give a place.
                    let here = frame(seen[i].at, seen[j].at, std::array::from_fn(|k| seen[i].facing[k] + seen[j].facing[k]));
                    let there = frame(a.at, b.at, std::array::from_fn(|k| a.facing[k] + b.facing[k]));
                    let pose = there.after(&here.inverse());
                    if fitting(&pose, 2.0 * SAME) < PATTERN {
                        continue;
                    }
                    tries[1] = tries[1].checked_sub(1)?;
                    let Some(pose) = self.settle(&pose, &seen, 2.0 * SAME).and_then(|p| self.settle(&p, &seen, SAME)) else { continue };
                    let count = fitting(&pose, CLOSE);
                    if count < PATTERN {
                        continue;
                    }
                    let same = |p: &Pose| { let (shift, turn) = p.distance(&pose); shift < 5.0 && turn < 2.0 };
                    match found.iter_mut().find(|f| same(&f.1)) {
                        Some(f) if f.0 < count => *f = (count, pose),
                        Some(_) => {}
                        None => found.push((count, pose)),
                    }
                }
            }
        }
        let most = found.iter().map(|f| f.0).max()?;
        let mut best = found.into_iter().filter(|f| f.0 + 1 >= most);
        let place = best.next()?.1;
        best.next().is_none().then_some(place)
    }

    /// Whether the stickers in view speak against `pose`: known ones are missing where the
    /// scanner must see them, others are seen where none are known, and those are no fewer
    /// than the ones that match. A few may have been moved.
    pub fn contradicts(&self, pose: &Pose, seen: &[Sticker], surface: &Surface, camera: &Camera, picture: (usize, usize)) -> bool {
        const EDGE: f64 = 12.0;
        let pins = self.pins(pose, seen, SAME);
        // A tag that is known to lie elsewhere says so by itself.
        let elsewhere = seen.iter().filter(|s| s.code.is_some() && self.firm().any(|k| k.code == s.code && distance(pose.apply(s.at), k.at) > 4.0 * SAME)).count();
        if elsewhere >= TAG && elsewhere > pins.len() {
            return true;
        }
        // Two tags are right about each other.
        if pins.iter().filter(|p| p.sure).count() >= 2 * TAG {
            return false;
        }
        let stray = seen.iter().filter(|s| !self.in_tag(pose, s)).count().saturating_sub(pins.len());
        if stray < 2 {
            return false;
        }
        let into = pose.inverse();
        let [f, cx, cy] = surface.lens;
        let inside = |x: f64, y: f64, (w, h): (usize, usize)| x > EDGE && y > EDGE && x < w as f64 - EDGE && y < h as f64 - EDGE;
        let depth = |x: f64, y: f64| f64::from(surface.depth[y as usize * surface.size.0 + x as usize]);
        // The colour camera looks from aside: something in between may hide a sticker from it.
        let eye = Pose { r: camera.r, t: camera.t }.inverse().t;
        let hidden = |q: Vec3| (1..20).any(|i| {
            let p: Vec3 = std::array::from_fn(|k| q[k] + (eye[k] - q[k]) * f64::from(i) / 20.0);
            let (x, y) = (p[0] / p[2] * f + cx, p[1] / p[2] * f + cy);
            p[2] > 1.0 && inside(x, y, surface.size) && (1.0..p[2] - 5.0).contains(&depth(x, y))
        });
        let missing = self.firm().filter(|k| {
            let q = into.apply(k.at);
            if q[2] < 1.0 || pins.iter().any(|p| distance(p.there, k.at) < SAME) {
                return false;
            }
            let (x, y) = (q[0] / q[2] * f + cx, q[1] / q[2] * f + cy);
            let c: Vec3 = { let c = mul(&camera.r, q); std::array::from_fn(|k| c[k] + camera.t[k]) };
            if !inside(x, y, surface.size) || c[2] < 1.0 {
                return false;
            }
            let (u, v) = camera.project(c);
            inside(u, v, picture) && dot(mul(&into.r, k.facing), normalize(q)) < -0.5 && (depth(x, y) - q[2]).abs() < 2.0 * SAME && !hidden(q)
        }).count();
        missing >= 2 && pins.len() <= missing.max(stray)
    }
}

/// A frame with its origin at `a`, x towards `b` and z about along `up`.
pub fn frame(a: Vec3, b: Vec3, up: Vec3) -> Pose {
    let x = normalize(std::array::from_fn(|k| b[k] - a[k]));
    let y = normalize(cross(up, x));
    Pose { r: transpose(&[x, y, cross(x, y)]), t: a }
}

/// The pose that brings stickers onto the ones they are.
fn fit(pins: &[Pin], mut pose: Pose, gate: f64) -> Option<Pose> {
    const REACH: f64 = 100.0;
    let n = pins.len() as f64;
    let middle: Vec3 = std::array::from_fn(|k| pins.iter().map(|p| p.here[k]).sum::<f64>() / n);
    for _ in 0..12 {
        let pivot = pose.apply(middle);
        let (mut a, mut b) = ([[0.0; 6]; 6], [0.0; 6]);
        let mut count = 0;
        for rows in pins.iter().filter_map(|p| p.rows(&pose, pivot, REACH, gate)) {
            count += 1;
            for (row, error, weight) in rows {
                for i in 0..6 {
                    (0..=i).for_each(|j| a[i][j] += weight * row[i] * row[j]);
                    b[i] += weight * row[i] * error;
                }
            }
        }
        if count < 3 {
            return None;
        }
        // Stickers in a line do not tell the turn about it.
        (0..6).for_each(|i| a[i][i] += 1e-6);
        let step = solve(&a, &b)?;
        pose = pose.moved(&step, pivot, REACH);
        if step.iter().all(|v| v.abs() < 1e-4) {
            break;
        }
    }
    Some(pose)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::rotation;

    const SIZE: (usize, usize) = (640, 512);
    const DEPTH: (usize, usize) = (720, 576);

    /// About the real one: 12 cm beside the depth image's view and turned a little.
    fn camera() -> Camera {
        Camera { fx: 575.0, fy: 575.0, cx: 319.0, cy: 251.0, dist: [-0.154, 0.175, 0.0005, 0.0, 0.018], r: rotation([0.0, 0.1, 0.0]), t: [-122.0, 0.1, 12.3] }
    }

    /// The table seen from the scanner, so far away: a point on it and the way it faces.
    fn table(away: f64) -> (Vec3, Vec3) {
        ([0.0, 0.0, away], normalize([0.1, -0.5, -0.85]))
    }

    fn meet(away: f64, from: Vec3, way: Vec3) -> Vec3 {
        let (on, facing) = table(away);
        let t = dot(std::array::from_fn(|k| on[k] - from[k]), facing) / dot(way, facing);
        std::array::from_fn(|k| from[k] + way[k] * t)
    }

    fn surface(away: f64) -> Surface {
        let lens = [580.0, 240.0, 288.0];
        let depth: Vec<u16> = (0..DEPTH.0 * DEPTH.1).map(|i| {
            let (x, y) = ((i % DEPTH.0) as f64, (i / DEPTH.0) as f64);
            let noise = (i * 7919 % 5) as f64 - 2.0;
            (meet(away, [0.0; 3], [(x - lens[1]) / lens[0], (y - lens[2]) / lens[0], 1.0])[2] * 10.0 + noise) as u16
        }).collect();
        Surface::new(&depth, DEPTH, lens, [0.0, 1000.0], 4)
    }

    /// Where on the table, sideways and up, a point lies.
    fn on_table(away: f64, p: Vec3) -> [f64; 2] {
        let (on, facing) = table(away);
        let (side, up) = across(facing);
        let d: Vec3 = std::array::from_fn(|k| p[k] - on[k]);
        [dot(d, side), dot(d, up)]
    }

    fn spot(away: f64, [x, y]: [f64; 2]) -> Vec3 {
        let (on, facing) = table(away);
        let (side, up) = across(facing);
        std::array::from_fn(|k| on[k] + side[k] * x + up[k] * y)
    }

    /// The colour picture of the table, with `paint` telling how bright each place is.
    fn picture(away: f64, paint: impl Fn([f64; 2]) -> f64) -> Vec<u8> {
        let c = camera();
        let back = transpose(&c.r);
        let eye = mul(&back, c.t.map(|v| -v));
        let mut out = Vec::new();
        for i in 0..SIZE.0 * SIZE.1 {
            // 4 x 4 samples per pixel, as a lens would blend them.
            let sum: f64 = (0..16).map(|k| {
                let at = [(i % SIZE.0) as f64 + (k % 4) as f64 / 4.0 - 0.375, (i / SIZE.0) as f64 + (k / 4) as f64 / 4.0 - 0.375];
                paint(on_table(away, meet(away, eye, mul(&back, direction(&c, at)))))
            }).sum();
            out.extend([(sum / 16.0) as u8; 3]);
        }
        out
    }

    #[test]
    fn finds_stickers_and_nothing_else() {
        let stickers = [[0.0, 0.0], [40.0, 10.0], [-30.0, 25.0], [15.0, -35.0]];
        // A pale dot, a square with a ring, a dot far too big, half a sticker.
        let rgb = picture(320.0, |p| {
            for s in stickers {
                let far = (p[0] - s[0]).hypot(p[1] - s[1]);
                if far < 5.0 {
                    return if far < 3.0 { 250.0 } else { 20.0 };
                }
            }
            let square = (p[0] - 60.0).abs().max((p[1] + 20.0).abs());
            let half = (p[0] + 50.0).hypot(p[1] + 20.0);
            let big = (p[0] + 70.0).hypot(p[1] - 70.0);
            match () {
                () if (p[0] - 20.0).hypot(p[1] - 40.0) < 3.0 => 170.0,
                () if square < 5.0 => if square < 3.0 { 250.0 } else { 20.0 },
                () if half < 5.0 && p[0] < -50.0 => if half < 3.0 { 250.0 } else { 20.0 },
                () if big < 25.0 => if big < 18.0 { 250.0 } else { 20.0 },
                () => 120.0,
            }
        });
        let found = find(&rgb, SIZE, &camera(), &surface(320.0), &Ticked::all());
        for s in &found {
            println!("{s:?} at {:?}", on_table(320.0, s.at));
        }
        assert_eq!(found.len(), stickers.len());
        for s in stickers {
            let best = found.iter().min_by(|a, b| distance(a.at, spot(320.0, s)).total_cmp(&distance(b.at, spot(320.0, s)))).unwrap();
            assert!(distance(best.at, spot(320.0, s)) < 0.15, "{} mm off", distance(best.at, spot(320.0, s)));
            assert!(dot(best.facing, table(320.0).1) > 0.999);
        }
    }

    /// Softens a picture as a lens slightly out of focus does, and adds noise.
    fn spoil(rgb: &mut [u8], noise: i32) {
        let (w, h) = SIZE;
        let old: Vec<u8> = rgb.chunks_exact(3).map(|p| p[1]).collect();
        let mut seed = 1u32;
        for (i, p) in rgb.chunks_exact_mut(3).enumerate() {
            let near = |dx: usize, dy: usize| i32::from(old[(i / w + dy).clamp(1, h) * w - w + (i % w + dx).clamp(1, w) - 1]);
            let soft = [(0, 1), (1, 2), (2, 1)].iter().flat_map(|&(x, a)| [(0, 1), (1, 2), (2, 1)].map(|(y, b)| a * b * near(x, y))).sum::<i32>() / 16;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            p.fill((soft + (seed >> 16) as i32 % (2 * noise + 1) - noise).clamp(0, 255) as u8);
        }
    }

    /// Dots and rings as sold, and larger: how wide each is, in mm.
    const SOLD: [[f64; 2]; 7] = [[3.0, 6.0], [5.0, 10.0], [6.0, 10.0], [8.0, 14.0], [10.0, 16.0], [12.0, 20.0], [25.0, 40.0]];

    /// The stickers found out of all sizes side by side: their number in `SOLD`, how far
    /// off they are and the radius measured.
    fn all_sizes(away: f64) -> Vec<(usize, f64, f64)> {
        const AT: [[f64; 2]; 7] = [[-40.0, 0.0], [-20.0, 5.0], [-2.0, -4.0], [18.0, 6.0], [40.0, 0.0], [10.0, 35.0], [-28.0, 38.0]];
        let mut rgb = picture(away, |p| {
            let far = |k: &usize| (p[0] - AT[*k][0]).hypot(p[1] - AT[*k][1]);
            match (0..7).find(|k| far(k) < SOLD[*k][1] / 2.0) {
                Some(k) => if far(&k) < SOLD[k][0] / 2.0 { 200.0 } else { 20.0 },
                None => 90.0,
            }
        });
        spoil(&mut rgb, 4);
        find(&rgb, SIZE, &camera(), &surface(away), &Ticked::all()).iter().map(|s| {
            let far = |k: &usize| distance(s.at, spot(away, AT[*k]));
            let k = (0..7).min_by(|a, b| far(a).total_cmp(&far(b))).unwrap();
            (k, far(&k), s.radius)
        }).collect()
    }

    #[test]
    fn finds_stickers_of_all_sizes_together() {
        for away in [300.0, 400.0] {
            let mut found = all_sizes(away);
            found.sort_by_key(|f| f.0);
            println!("{away} mm: {found:.2?}");
            assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), (0..7).collect::<Vec<_>>());
            for (k, off, radius) in found {
                assert!(off < 0.3 && alike(radius, SOLD[k][0] / 2.0), "{:?}: {off} mm off, radius {radius}", SOLD[k]);
            }
        }
    }

    /// How far away each size can be; run by hand.
    #[test]
    #[ignore]
    fn how_far_each_size_is_found() {
        for away in (200..=1000).step_by(50) {
            let mut found = all_sizes(f64::from(away));
            found.sort_by_key(|f| f.0);
            println!("{away} mm: {}", found.iter().map(|(k, off, r)| format!("{}: {off:.2} off, {:.1} wide", SOLD[*k][0], 2.0 * r)).collect::<Vec<_>>().join(" | "));
        }
    }

    #[test]
    fn signs_on_a_screen_are_no_stickers() {
        // Bright dots on black: small white, large white, large blue. Only the large white one
        // could be a sticker on a black thing.
        let mut rgb = picture(320.0, |p| {
            let far = |x: f64, y: f64| (p[0] - x).hypot(p[1] - y);
            if far(0.0, 0.0) < 1.6 || far(30.0, 0.0) < 4.0 || far(-30.0, 0.0) < 4.0 { 200.0 } else { 18.0 }
        });
        let c = camera();
        let blue = { let q = mul(&c.r, spot(320.0, [-30.0, 0.0])); c.project(std::array::from_fn(|k| q[k] + c.t[k])) };
        for (i, p) in rgb.chunks_exact_mut(3).enumerate() {
            if ((i % SIZE.0) as f64 - blue.0).hypot((i / SIZE.0) as f64 - blue.1) < 15.0 {
                p[0] = 18;
            }
        }
        let found = find(&rgb, SIZE, &c, &surface(320.0), &Ticked::all());
        assert_eq!(found.len(), 1);
        assert!(distance(found[0].at, spot(320.0, [30.0, 0.0])) < 0.2);
    }

    #[test]
    fn a_sticker_of_another_size_is_another_one() {
        let mut board = Board::default();
        let mut seen = seen_from(&away(0.0), &SPOTS);
        (0..FIRM).for_each(|_| board.learn(&away(0.0), &seen));
        assert_eq!(board.pins(&away(0.0), &seen, 8.0).len(), SPOTS.len());
        assert!(board.recognise(&seen).is_some());
        seen.iter_mut().for_each(|s| s.radius = 6.0);
        assert!(board.pins(&away(0.0), &seen, 8.0).is_empty() && board.recognise(&seen).is_none());
    }

    /// Stickers lying around on a table at height 0 and seen from `pose`.
    fn seen_from(pose: &Pose, spots: &[[f64; 2]]) -> Vec<Sticker> {
        let into = pose.inverse();
        spots.iter().map(|s| Sticker { at: into.apply([s[0], s[1], 0.0]), facing: mul(&into.r, [0.0, 0.0, 1.0]), radius: 3.0, code: None }).collect()
    }

    const SPOTS: [[f64; 2]; 9] = [[0.0, 0.0], [31.0, 4.0], [70.0, -11.0], [12.0, 45.0], [55.0, 38.0], [96.0, 30.0], [-25.0, 71.0], [40.0, 88.0], [110.0, 95.0]];

    fn away(turn: f64) -> Pose {
        Pose { r: matmul_down(turn), t: [30.0, 40.0, 300.0] }
    }

    /// Looks down at the table, turned about the upright axis.
    fn matmul_down(turn: f64) -> crate::calibration::Mat3 {
        crate::calibration::matmul(&rotation([0.0, 0.0, turn]), &rotation([std::f64::consts::PI, 0.0, 0.0]))
    }

    #[test]
    fn recognises_a_pattern_from_anywhere() {
        let mut board = Board::default();
        for _ in 0..FIRM {
            board.learn(&away(0.0), &seen_from(&away(0.0), &SPOTS));
        }
        assert_eq!(board.count(), SPOTS.len());
        // Upside down, five of them in view and one that is none.
        let truth = Pose { t: [80.0, 60.0, 340.0], ..away(2.8) };
        let mut seen = seen_from(&truth, &SPOTS[3..8]);
        seen.push(Sticker { at: truth.inverse().apply([20.0, 20.0, 0.0]), ..seen[0] });
        let (shift, turn) = board.recognise(&seen).unwrap().0.distance(&truth);
        assert!(shift < 0.05 && turn < 0.05, "off by {shift} mm, {turn} deg");
        // Three do not make a pattern, and neither do stickers that are not known.
        assert!(board.recognise(&seen[..3]).is_none());
        assert!(board.recognise(&seen_from(&truth, &[[0.0, 0.0], [17.0, 3.0], [50.0, 13.0], [81.0, 53.0], [9.0, 27.0]])).is_none());
    }

    #[test]
    fn squares_of_a_tag_are_no_stickers() {
        let spot = |x: f64, y: f64, code: Option<u16>| Sticker { at: [x, y, 400.0], facing: [0.0, 0.0, -1.0], radius: if code.is_some() { 0.0 } else { 1.6 }, code };
        let tag: Vec<Sticker> = [[0.0, 0.0], [24.0, 0.0], [24.0, 24.0], [0.0, 24.0]].iter().zip(0..).map(|(c, k)| spot(c[0], c[1], Some(28 + k))).collect();
        let dots = [spot(7.0, 10.0, None), spot(30.0, 10.0, None)];
        // Seen before the tag, and after it.
        for order in [[&dots[..], &tag[..]], [&tag[..], &dots[..]]] {
            let mut board = Board::default();
            order.iter().for_each(|seen| (0..5).for_each(|_| board.learn(&away(20.0), seen)));
            assert_eq!(board.known().iter().filter(|s| s.code.is_none()).count(), 1);
            assert_eq!(board.count(), 5);
            assert!(board.in_tag(&away(20.0), &dots[0]) && !board.in_tag(&away(20.0), &dots[1]));
        }
    }

    #[test]
    fn a_wrong_place_is_noticed() {
        let mut board = Board::default();
        for _ in 0..FIRM {
            board.learn(&away(0.0), &seen_from(&away(0.0), &SPOTS));
        }
        let lens = [580.0, 360.0, 288.0];
        let surface = Surface::new(&vec![3000; DEPTH.0 * DEPTH.1], DEPTH, lens, [0.0, 1000.0], 4);
        let camera = Camera { dist: [0.0; 5], r: rotation([0.0; 3]), t: [0.0; 3], ..camera() };
        let seen = seen_from(&away(0.0), &SPOTS);
        let wrong = Pose { t: [42.0, 40.0, 300.0], ..away(0.0) };
        assert!(!board.contradicts(&away(0.0), &seen, &surface, &camera, SIZE));
        assert!(board.contradicts(&wrong, &seen, &surface, &camera, SIZE));
        // Nothing in view says nothing, and new stickers beside known ones are no reason to doubt.
        assert!(!board.contradicts(&wrong, &[], &surface, &camera, SIZE));
        let more = seen_from(&away(0.0), &[SPOTS.as_slice(), &[[20.0, 20.0], [60.0, 60.0], [-10.0, 30.0]]].concat());
        assert!(!board.contradicts(&away(0.0), &more, &surface, &camera, SIZE));
    }

    #[test]
    fn a_sticker_hidden_from_the_colour_camera_is_not_missing() {
        let mut board = Board::default();
        for _ in 0..FIRM {
            board.learn(&away(0.0), &seen_from(&away(0.0), &SPOTS));
        }
        let camera = Camera { dist: [0.0; 5], r: rotation([0.0; 3]), t: [-120.0, 0.0, 0.0], ..camera() };
        let wrong = Pose { t: [42.0, 40.0, 300.0], ..away(0.0) };
        for wall in [false, true] {
            // Something close by at the side of the colour camera.
            let depth: Vec<u16> = (0..DEPTH.0 * DEPTH.1).map(|i| if wall && i % DEPTH.0 > 520 { 1400 } else { 3000 }).collect();
            let surface = Surface::new(&depth, DEPTH, [580.0, 360.0, 288.0], [0.0, 1000.0], 4);
            assert_eq!(board.contradicts(&wrong, &seen_from(&away(0.0), &SPOTS), &surface, &camera, SIZE), !wall);
        }
    }

    #[test]
    fn the_distance_between_two_stickers_has_to_fit() {
        let mut board = Board::default();
        for _ in 0..FIRM {
            board.learn(&away(0.0), &seen_from(&away(0.0), &[[0.0, 0.0], [40.0, 0.0]]));
        }
        let pins = |spots: &[[f64; 2]]| board.pins(&away(0.0), &seen_from(&away(0.0), spots), 8.0).len();
        assert_eq!(pins(&[[1.0, 0.0], [41.0, 0.0]]), 2);
        assert!(pins(&[[-4.0, 0.0], [45.0, 0.0]]) < 2);
        // Two in view near one that is known: only the nearer one is it.
        assert_eq!(pins(&[[1.0, 0.0], [1.0, 4.0], [41.0, 0.0]]), 2);
    }
}
