//! Works out a calibration from pictures of a board whose dots are known: lenses, how the
//! three cameras stand to each other, where the board was in every picture, and small errors
//! of the board itself, all at the same time.
//!
//! Every number starts from the calibration there is and is held near it as firmly as the
//! number is trusted, so that pictures that say little about one cannot carry it away.

use crate::board::{solved, Seen, DOTS};
use crate::calibration::{matmul, mul, relative, transpose, Calibration, Camera, Mat3, Vec3};
use crate::planes::{cross, normalize};
use crate::track::{dot, Pose};

/// What the three cameras saw of the board at one moment, upright, in full-size pixels:
/// left infrared, right infrared, colour.
#[derive(Clone, Default)]
pub struct Shot {
    pub seen: [Vec<Seen>; 3],
}

/// What is known about the board beforehand.
#[derive(Clone)]
pub struct Target {
    pub points: Vec<Vec3>,
    /// Radius of the dot around each point in mm, 0 for a corner.
    pub radius: Vec<f64>,
    /// How far the whole board may be larger or smaller than it says, as a share.
    pub scale: f64,
    /// How far each point may be off along the board and out of it, in mm.
    pub off: [f64; 2],
}

/// How far numbers may move from the calibration there was: one standard deviation.
#[derive(Clone, Copy)]
pub struct Trust {
    /// Focal length, its difference between across and down, and the middle, in pixels.
    pub focal: f64,
    pub aspect: f64,
    pub centre: f64,
    /// k1 k2 p1 p2 k3.
    pub lens: [f64; 5],
    /// Between the cameras: radians, and mm along the line between the infrared ones and
    /// across it.
    pub turn: f64,
    pub along: f64,
    pub across: f64,
}

impl Default for Trust {
    fn default() -> Self {
        Trust { focal: 3.0, aspect: 0.1, centre: 4.0, lens: [0.004, 0.02, 3e-4, 3e-4, 0.03], turn: 0.02, along: 0.03, across: 0.3 }
    }
}

const LENS: usize = 9;
const LENSES: usize = 3 * LENS;
const PLACES: usize = LENSES + 12;
const SCALE: usize = PLACES;
const POINTS: usize = SCALE + 1;

pub struct Answer {
    pub calib: Calibration,
    pub target: Vec<Vec3>,
    /// How far dots are from where they should be, in pixels, per camera.
    pub rms: [f64; 3],
    /// How much larger than expected the board came out, as a share, and how much farther
    /// apart the infrared cameras than before, in mm. Neither can be much.
    pub larger: f64,
    pub wider: f64,
    /// Dots that fit nothing and were not used.
    pub left_out: usize,
    /// How sure a depth of 400 mm is: one standard deviation, in mm.
    pub depth_sure: f64,
}

/// The direction, at depth 1, that ends up at a pixel.
pub fn ray(c: &Camera, [x, y]: [f64; 2]) -> [f64; 2] {
    let goal = [(x - c.cx) / c.fx, (y - c.cy) / c.fy];
    let mut at = goal;
    for _ in 0..20 {
        let now = c.project([at[0], at[1], 1.0]);
        at = [at[0] + goal[0] - (now.0 - c.cx) / c.fx, at[1] + goal[1] - (now.1 - c.cy) / c.fy];
    }
    at
}

/// The middle of the ellipse a round dot makes, as a direction. It is not quite where the
/// middle of the dot is seen.
fn seen_middle(middle: Vec3, facing: Vec3, radius: f64) -> Vec3 {
    let r2 = radius * radius;
    let at = |i: usize| middle[i] * middle[2] - r2 * (f64::from(u8::from(i == 2)) - facing[i] * facing[2]);
    let w = at(2);
    [at(0) / w, at(1) / w, 1.0]
}

fn pixel(c: &Camera, p: Vec3, facing: Vec3, radius: f64) -> [f64; 2] {
    let (x, y) = c.project(if radius > 0.0 { seen_middle(p, facing, radius) } else { p });
    [x, y]
}

/// Where a flat board is, from where a camera sees its points.
pub fn board_pose(c: &Camera, points: &[Vec3], seen: &[Seen]) -> Option<Pose> {
    if seen.len() < 6 {
        return None;
    }
    // Takes places on the board to directions; both scaled to about 1.
    let size = points.iter().map(|p| p[0].hypot(p[1])).fold(1.0, f64::max);
    let (mut m, mut v) = ([[0.0; 8]; 8], [0.0; 8]);
    let from = [0, 1].map(|k| seen.iter().map(|s| ray(c, s.at)[k]).sum::<f64>() / seen.len() as f64);
    for s in seen {
        let (p, r) = (points[s.id], ray(c, s.at));
        let (x, y, u, w) = (p[0] / size, p[1] / size, r[0] - from[0], r[1] - from[1]);
        for (row, goal) in [([x, y, 1.0, 0.0, 0.0, 0.0, -x * u, -y * u], u), ([0.0, 0.0, 0.0, x, y, 1.0, -x * w, -y * w], w)] {
            for i in 0..8 {
                (0..8).for_each(|j| m[i][j] += row[i] * row[j]);
                v[i] += row[i] * goal;
            }
        }
    }
    let h = solved(m, v)?;
    // Undo the shift, then the columns are two axes and the place, up to a factor.
    let third = [h[6], h[7], 1.0];
    let row = |k: usize| -> Vec3 { std::array::from_fn(|j| h[k * 3 + j] + from[k] * third[j]) };
    let (a, b) = (row(0), row(1));
    let (x, y, t): (Vec3, Vec3, Vec3) = ([a[0], b[0], third[0]], [a[1], b[1], third[1]], [a[2], b[2], third[2]]);
    let length = (dot(x, x).sqrt() + dot(y, y).sqrt()) / 2.0;
    if length.is_nan() || length <= 0.0 {
        return None;
    }
    // Dots taken for their neighbours can lie as neatly as the right ones, but not square.
    if dot(normalize(x), normalize(y)).abs() > 0.15 || (dot(x, x).sqrt() / length - 1.0).abs() > 0.1 {
        return None;
    }
    let x = normalize(x);
    let z = normalize(cross(x, y));
    let y = cross(z, x);
    Some(Pose { r: transpose(&[x, y, z]), t: t.map(|v| v / length * size) })
}

#[derive(Clone)]
struct State {
    /// Left, right, colour; each takes points from the left camera's view into its own.
    cameras: [Camera; 3],
    scale: f64,
    points: Vec<Vec3>,
    poses: Vec<Option<Pose>>,
}

fn turned(r: &Mat3, w: Vec3) -> Mat3 {
    Pose { r: matmul(&crate::depth::rotation(w), r), t: [0.0; 3] }.cleaned().r
}

impl State {
    fn new(calib: &Calibration, target: &Target, poses: Vec<Option<Pose>>) -> Self {
        let place = |c: &Camera| {
            let (r, t) = relative(&calib.ir_left, c);
            Camera { r, t, ..c.clone() }
        };
        State { cameras: [place(&calib.ir_left), place(&calib.ir_right), place(&calib.color)], scale: 1.0, points: target.points.clone(), poses }
    }

    fn calibration(&self, start: &Calibration) -> Calibration {
        let l = &start.ir_left;
        let put = |c: &Camera| {
            let shift = mul(&c.r, l.t);
            Camera { r: matmul(&c.r, &l.r), t: std::array::from_fn(|k| shift[k] + c.t[k]), ..c.clone() }
        };
        Calibration { ir_left: Camera { r: l.r, t: l.t, ..self.cameras[0].clone() }, ir_right: put(&self.cameras[1]), color: put(&self.cameras[2]) }
    }

    /// Changes everything a little, by the numbers of the equations.
    fn step(&self, d: &[f64]) -> State {
        let mut s = self.clone();
        for (k, c) in s.cameras.iter_mut().enumerate() {
            let d = &d[k * LENS..][..LENS];
            c.fx += d[0];
            c.fy += d[0] + d[1];
            c.cx += d[2];
            c.cy += d[3];
            (0..5).for_each(|i| c.dist[i] += d[4 + i]);
        }
        for k in 1..3 {
            let d = &d[LENSES + (k - 1) * 6..][..6];
            let c = &mut s.cameras[k];
            c.r = turned(&c.r, [d[0], d[1], d[2]]);
            (0..3).for_each(|i| c.t[i] += d[3 + i]);
        }
        s.scale += d[SCALE];
        for (i, p) in s.points.iter_mut().enumerate() {
            (0..3).for_each(|k| p[k] += d[POINTS + 3 * i + k]);
        }
        let first = POINTS + 3 * self.points.len();
        for (i, p) in s.poses.iter_mut().enumerate() {
            if let Some(p) = p {
                let d = &d[first + 6 * i..][..6];
                p.r = turned(&p.r, [d[0], d[1], d[2]]);
                (0..3).for_each(|k| p.t[k] += d[3 + k]);
            }
        }
        s
    }

    /// Where a dot should be seen, and that dot in the camera's view.
    fn predict(&self, camera: usize, shot: usize, id: usize, radius: f64) -> Option<([f64; 2], Vec3, Vec3, Pose)> {
        let pose = self.poses[shot]?;
        let c = &self.cameras[camera];
        let spun = mul(&pose.r, self.points[id].map(|v| v * self.scale));
        let left: Vec3 = std::array::from_fn(|k| spun[k] + pose.t[k]);
        let turned = mul(&c.r, left);
        let p: Vec3 = std::array::from_fn(|k| turned[k] + c.t[k]);
        let facing = mul(&c.r, mul(&pose.r, [0.0, 0.0, 1.0]));
        (p[2] > 1.0).then(|| (pixel(c, p, facing, radius * self.scale), spun, turned, pose))
    }
}

/// One dot in one picture.
#[derive(Clone, Copy)]
struct Sight {
    camera: usize,
    shot: usize,
    id: usize,
    at: [f64; 2],
}

/// How the pixel moves with each number that matters to it: its place in the equations and
/// the change across and down.
fn slopes(s: &State, o: &Sight, radius: f64) -> Option<([f64; 2], Vec<(usize, [f64; 2])>)> {
    let (at, spun, turned, pose) = s.predict(o.camera, o.shot, o.id, radius)?;
    let c = &s.cameras[o.camera];
    let p: Vec3 = std::array::from_fn(|k| turned[k] + c.t[k]);
    let mut out = Vec::with_capacity(9 + 6 + 1 + 3 + 6);
    let base = o.camera * LENS;
    let (x, y) = (p[0] / p[2], p[1] / p[2]);
    let r2 = x * x + y * y;
    let look = c.project(p);
    out.push((base, [(look.0 - c.cx) / c.fx, (look.1 - c.cy) / c.fy]));
    out.push((base + 1, [0.0, (look.1 - c.cy) / c.fy]));
    out.push((base + 2, [1.0, 0.0]));
    out.push((base + 3, [0.0, 1.0]));
    let bends = [[x * r2, y * r2], [x * r2 * r2, y * r2 * r2], [2.0 * x * y, r2 + 2.0 * y * y], [r2 + 2.0 * x * x, 2.0 * x * y], [x * r2 * r2 * r2, y * r2 * r2 * r2]];
    bends.iter().enumerate().for_each(|(i, b)| out.push((base + 4 + i, [c.fx * b[0], c.fy * b[1]])));
    // By the place in the camera's view.
    let h = 1e-4 * p[2];
    let by: [[f64; 2]; 3] = std::array::from_fn(|k| {
        let ends = [h, -h].map(|h| { let mut q = p; q[k] += h; c.project(q) });
        [(ends[0].0 - ends[1].0) / (2.0 * h), (ends[0].1 - ends[1].1) / (2.0 * h)]
    });
    let along = |v: Vec3| -> [f64; 2] { [0, 1].map(|i| (0..3).map(|k| by[k][i] * v[k]).sum()) };
    let axis = |k: usize| -> Vec3 { std::array::from_fn(|i| f64::from(u8::from(i == k))) };
    if o.camera > 0 {
        let first = LENSES + (o.camera - 1) * 6;
        (0..3).for_each(|k| out.push((first + k, along(cross(axis(k), turned)))));
        (0..3).for_each(|k| out.push((first + 3 + k, along(axis(k)))));
    }
    let from_board = |v: Vec3| along(mul(&c.r, mul(&pose.r, v)));
    out.push((SCALE, from_board(s.points[o.id])));
    (0..3).for_each(|k| out.push((POINTS + 3 * o.id + k, from_board(axis(k).map(|v| v * s.scale)))));
    let first = POINTS + 3 * s.points.len() + 6 * o.shot;
    (0..3).for_each(|k| out.push((first + k, along(mul(&c.r, cross(axis(k), spun))))));
    (0..3).for_each(|k| out.push((first + 3 + k, along(mul(&c.r, axis(k))))));
    Some((at, out))
}

/// Square root of a symmetric positive matrix, below the diagonal. False if it is not one.
fn cholesky(a: &mut [f64], n: usize) -> bool {
    for i in 0..n {
        let (above, below) = a.split_at_mut(i * n);
        let row = &mut below[..n];
        for j in 0..=i {
            let sum = if j < i {
                let other = &above[j * n..][..n];
                let sum = row[j] - row[..j].iter().zip(&other[..j]).map(|(a, b)| a * b).sum::<f64>();
                sum / other[j]
            } else {
                let sum = row[i] - row[..i].iter().map(|v| v * v).sum::<f64>();
                if sum.is_nan() || sum <= 0.0 {
                    return false;
                }
                sum.sqrt()
            };
            row[j] = sum;
        }
    }
    true
}

fn back(l: &[f64], n: usize, b: &mut [f64]) {
    for i in 0..n {
        b[i] = (b[i] - (0..i).map(|j| l[i * n + j] * b[j]).sum::<f64>()) / l[i * n + i];
    }
    for i in (0..n).rev() {
        b[i] = (b[i] - (i + 1..n).map(|j| l[j * n + i] * b[j]).sum::<f64>()) / l[i * n + i];
    }
}

/// How much a residual counts: fully while it is ordinary, less and less beyond.
fn weight(off: f64, usual: f64) -> f64 {
    let limit = 2.5 * usual;
    if off <= limit { 1.0 } else if off > 6.0 * usual { 0.0 } else { limit / off }
}

pub fn solve(start: &Calibration, shots: &[Shot], target: &Target, trust: &Trust) -> Result<Answer, String> {
    let cameras = [&start.ir_left, &start.ir_right, &start.color];
    let poses: Vec<Option<Pose>> = shots.iter().map(|shot| {
        // From the camera that sees most of it, into the left camera's view.
        let k = (0..3).max_by_key(|&k| shot.seen[k].len())?;
        let pose = board_pose(cameras[k], &target.points, &shot.seen[k])?;
        let (r, t) = relative(cameras[0], cameras[k]);
        Some(Pose { r, t }.inverse().after(&pose))
    }).collect();
    let mut state = State::new(start, target, poses);
    let first = state.clone();
    let n = POINTS + 3 * target.points.len() + 6 * shots.len();
    let mut sights = Vec::new();
    for (shot, s) in shots.iter().enumerate().filter(|(i, _)| first.poses[*i].is_some()) {
        for camera in 0..3 {
            sights.extend(s.seen[camera].iter().map(|o| Sight { camera, shot, id: o.id, at: o.at }));
        }
    }
    if sights.len() < 100 {
        return Err("Too few dots of the board were found in the pictures.".into());
    }
    // How firmly each number is held where it started.
    let mut hold = vec![0.0; n];
    for k in 0..3 {
        let of = [trust.focal, trust.aspect, trust.centre, trust.centre, trust.lens[0], trust.lens[1], trust.lens[2], trust.lens[3], trust.lens[4]];
        of.iter().enumerate().for_each(|(i, t)| hold[k * LENS + i] = 1.0 / (t * t));
    }
    for k in 0..2 {
        for i in 0..3 {
            hold[LENSES + 6 * k + i] = 1.0 / (trust.turn * trust.turn);
            hold[LENSES + 6 * k + 3 + i] = 1.0 / (trust.across * trust.across);
        }
    }
    // The distance between the infrared cameras sets the size of everything.
    let line = normalize(first.cameras[1].t);
    let firm = 1.0 / (trust.along * trust.along) - 1.0 / (trust.across * trust.across);
    hold[SCALE] = 1.0 / (target.scale * target.scale);
    for i in 0..target.points.len() {
        (0..3).for_each(|k| hold[POINTS + 3 * i + k] = 1.0 / target.off[k / 2].powi(2));
    }
    // Poses are free; this only keeps those without any dots from being undecided.
    hold[POINTS + 3 * target.points.len()..].iter_mut().for_each(|h| *h = 1e-9);

    let mut moved = vec![0.0; n];
    let residuals = |s: &State| -> Vec<Option<[f64; 2]>> {
        sights.iter().map(|o| s.predict(o.camera, o.shot, o.id, target.radius[o.id]).map(|p| [o.at[0] - p.0[0], o.at[1] - p.0[1]])).collect()
    };
    // That of the worst camera: one that does not fit yet must not be taken for mistakes
    // because the two others do.
    let typical = |r: &[Option<[f64; 2]>]| (0..3).filter_map(|camera| {
        let mut all: Vec<f64> = sights.iter().zip(r).filter(|(o, _)| o.camera == camera).filter_map(|(_, r)| r.map(|r| r[0].hypot(r[1]))).collect();
        all.sort_unstable_by(f64::total_cmp);
        // From the middle of the lengths to one standard deviation along one axis.
        all.get(all.len() / 2).map(|v| v / 1.177)
    }).fold(0.0, f64::max).clamp(0.02, 5.0);
    let along = |m: &[f64]| (0..3).map(|k| line[k] * m[LENSES + 3 + k]).sum::<f64>();
    let cost = |r: &[Option<[f64; 2]>], m: &[f64], usual: f64| {
        let limit = 2.5 * usual;
        let seen: f64 = r.iter().map(|r| r.map_or(36.0 * usual * usual, |r| {
            let off = r[0].hypot(r[1]).min(6.0 * usual);
            if off <= limit { off * off } else { 2.0 * limit * off - limit * limit }
        })).sum();
        seen / (usual * usual) + (0..n).map(|i| hold[i] * m[i] * m[i]).sum::<f64>() + firm * along(m).powi(2)
    };
    let mut now = residuals(&state);
    let mut damp = 1e-3;
    let mut normal = Vec::new();
    let mut usual = typical(&now);
    for round in 0..60 {
        // Stricter only step by step, so that everything gets the chance to fall into place.
        let next = typical(&now).max(usual / 2.0);
        let settled = next > 0.9 * usual;
        usual = next;
        let (mut a, mut b) = (vec![0.0; n * n], vec![0.0; n]);
        for (o, r) in sights.iter().zip(&now) {
            let (Some(r), Some((_, list))) = (r, slopes(&state, o, target.radius[o.id])) else { continue };
            let w = weight(r[0].hypot(r[1]), usual) / (usual * usual);
            if w == 0.0 {
                continue;
            }
            for &(i, p) in &list {
                b[i] += w * (p[0] * r[0] + p[1] * r[1]);
                for &(j, q) in &list {
                    if j <= i {
                        a[i * n + j] += w * (p[0] * q[0] + p[1] * q[1]);
                    }
                }
            }
        }
        for i in 0..n {
            a[i * n + i] += hold[i];
            b[i] -= hold[i] * moved[i];
        }
        for i in 0..3 {
            b[LENSES + 3 + i] -= firm * line[i] * along(&moved);
            (0..=i).for_each(|j| a[(LENSES + 3 + i) * n + LENSES + 3 + j] += firm * line[i] * line[j]);
        }
        let before = cost(&now, &moved, usual);
        normal = a;
        let mut better = None;
        for _ in 0..8 {
            let mut l = normal.clone();
            (0..n).for_each(|i| l[i * n + i] *= 1.0 + damp);
            if cholesky(&mut l, n) {
                let mut d = b.clone();
                back(&l, n, &mut d);
                let next = state.step(&d);
                let r = residuals(&next);
                let m: Vec<f64> = moved.iter().zip(&d).map(|(m, d)| m + d).collect();
                let after = cost(&r, &m, usual);
                if after <= before {
                    better = Some((next, r, m, before - after));
                    damp = (damp / 10.0).max(1e-9);
                    break;
                }
            }
            damp *= 10.0;
        }
        let Some((next, r, m, gained)) = better else {
            if settled { break } else { continue }
        };
        (state, now, moved) = (next, r, m);
        if gained < 1e-6 * before && round > 3 && settled {
            break;
        }
    }

    // What the numbers could still be, from how the pictures decide them.
    let sure = |wanted: &[(usize, f64)]| {
        let mut l = normal.clone();
        let mut b = vec![0.0; n];
        wanted.iter().for_each(|&(i, v)| b[i] = v);
        if !cholesky(&mut l, n) {
            return f64::NAN;
        }
        let goal = b.clone();
        back(&l, n, &mut b);
        goal.iter().zip(&b).map(|(a, b)| a * b).sum::<f64>().sqrt()
    };
    // A point straight ahead at 400 mm: the depth follows the two directions across, and
    // how far apart the cameras are.
    let (z, base) = (400.0, dot(first.cameras[1].t, first.cameras[1].t).sqrt());
    let f = state.cameras[0].fx;
    let gain = z * z / (f * base);
    let far = |i: usize| (LENSES + 3 + i, z / base * line[i]);
    let depth = [(2, gain), (LENS + 2, -gain), (LENSES + 1, -gain * f), far(0), far(1), far(2)];
    let mut rms = [0.0; 3];
    let mut left_out = 0;
    for (camera, rms) in rms.iter_mut().enumerate() {
        let off: Vec<f64> = sights.iter().zip(&now).filter(|(o, _)| o.camera == camera).map(|(_, r)| r.map_or(f64::MAX, |r| r[0].hypot(r[1]))).collect();
        let fine: Vec<f64> = off.iter().copied().filter(|&r| r <= 6.0 * usual).collect();
        left_out += off.len() - fine.len();
        *rms = (fine.iter().map(|r| r * r).sum::<f64>() / fine.len().max(1) as f64).sqrt();
    }
    if left_out * 5 > sights.len() {
        return Err("The pictures of the board do not fit together. Lay it down flat, do not move it, and try again.".into());
    }
    Ok(Answer {
        calib: state.calibration(start),
        target: state.points.iter().map(|p| p.map(|v| v * state.scale)).collect(),
        rms,
        larger: state.scale - 1.0,
        wider: along(&moved),
        left_out,
        depth_sure: sure(&depth),
    })
}

/// How well a calibration measures the board, using only where its dots are in the two
/// infrared pictures (and the colour one).
#[derive(Clone, Copy, Debug)]
pub struct Quality {
    /// How far the two views disagree up and down, in pixels.
    pub rows: f64,
    /// Distances between dots, against what they should be: how far off they are in mm.
    pub distance: f64,
    /// How much too large everything comes out, as a share.
    pub larger: f64,
    /// How far dots found in colour are from where the shape says, in pixels.
    pub color: f64,
    pub dots: usize,
}

/// The place seen by both cameras, in the left one's view, and how far the views disagree,
/// in pixels.
pub fn meet(left: &Camera, right: &Camera, a: [f64; 2], b: [f64; 2]) -> (Vec3, f64) {
    let (r, t) = relative(left, right);
    let back = transpose(&r);
    let eye = mul(&back, t.map(|v| -v));
    let [u, v] = ray(left, a);
    let d: Vec3 = [u, v, 1.0];
    let [u, v] = ray(right, b);
    let e = mul(&back, [u, v, 1.0]);
    // Closest points of the two rays.
    let (dd, de, ee) = (dot(d, d), dot(d, e), dot(e, e));
    let (dw, ew) = (dot(d, eye), dot(e, eye));
    let det = dd * ee - de * de;
    let (s, q) = ((dw * ee - ew * de) / det, (dw * de - ew * dd) / det);
    let p: Vec3 = std::array::from_fn(|k| (d[k] * s + eye[k] + e[k] * q) / 2.0);
    let n = normalize(cross(d, e));
    let gap = dot(n, eye);
    // Seen from the middle distance, as an angle, in pixels.
    (p, gap * left.fx / p[2].max(1.0))
}

pub fn quality(calib: &Calibration, shots: &[Shot], points: &[Vec3]) -> Option<Quality> {
    let (mut rows, mut far, mut ratio, mut color) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (r, t) = relative(&calib.ir_left, &calib.color);
    for shot in shots {
        let [left, right, tex] = &shot.seen;
        let mut found: Vec<(usize, Vec3)> = Vec::new();
        for a in left {
            let Some(b) = right.iter().find(|b| b.id == a.id) else { continue };
            let (p, gap) = meet(&calib.ir_left, &calib.ir_right, a.at, b.at);
            rows.push(gap.abs());
            found.push((a.id, p));
            if let Some(c) = tex.iter().find(|c| c.id == a.id) {
                let q = mul(&r, p);
                let (x, y) = calib.color.project(std::array::from_fn(|k| q[k] + t[k]));
                color.push((x - c.at[0]).hypot(y - c.at[1]));
            }
        }
        let length = |a: Vec3, b: Vec3| { let d: Vec3 = std::array::from_fn(|k| a[k] - b[k]); dot(d, d).sqrt() };
        for (i, a) in found.iter().enumerate() {
            for b in &found[..i] {
                let (is, should) = (length(a.1, b.1), length(points[a.0], points[b.0]));
                far.push((is - should).abs());
                if should > 60.0 {
                    ratio.push(is / should - 1.0);
                }
            }
        }
    }
    let middle = |v: &mut Vec<f64>| {
        v.sort_unstable_by(f64::total_cmp);
        v.get(v.len() / 2).copied()
    };
    Some(Quality { dots: rows.len(), rows: middle(&mut rows)?, distance: middle(&mut far)?, larger: middle(&mut ratio)?, color: middle(&mut color).unwrap_or(f64::NAN) })
}

/// How far apart two calibrations are at a distance: the middle and the largest difference
/// in depth in mm, and how far they disagree about rows in pixels, over the view.
pub fn apart(a: &Calibration, b: &Calibration, z: f64) -> [f64; 3] {
    let (r, t) = relative(&a.ir_left, &a.ir_right);
    let (mut deep, mut rows) = (Vec::new(), Vec::new());
    for i in 0..=8 {
        for j in 0..=8 {
            let at = [40.0 + 150.0 * f64::from(i), 32.0 + 120.0 * f64::from(j)];
            let [x, y] = ray(&a.ir_left, at);
            let p = [x * z, y * z, z];
            let q = mul(&r, p);
            let (u, v) = a.ir_right.project(std::array::from_fn(|k| q[k] + t[k]));
            if u < 0.0 || v < 0.0 || u > 1279.0 || v > 1023.0 {
                continue;
            }
            let (found, gap) = meet(&b.ir_left, &b.ir_right, at, [u, v]);
            deep.push(found[2] - z);
            rows.push(gap.abs());
        }
    }
    deep.sort_unstable_by(f64::total_cmp);
    rows.sort_unstable_by(f64::total_cmp);
    let far = if deep[0].abs() > deep[deep.len() - 1].abs() { deep[0] } else { deep[deep.len() - 1] };
    [deep[deep.len() / 2], far, rows[rows.len() / 2]]
}

/// The board as `board` finds it.
pub fn dotted() -> Target {
    Target {
        points: (0..DOTS).map(crate::board::point).collect(),
        radius: (0..DOTS).map(crate::board::radius).collect(),
        scale: 3e-4,
        off: [0.15, 0.05],
    }
}

/// The same printed on paper: printers stretch a little, and paper does not lie quite flat.
pub fn printed() -> Target {
    Target { scale: 2e-2, off: [0.2, 0.3], ..dotted() }
}
