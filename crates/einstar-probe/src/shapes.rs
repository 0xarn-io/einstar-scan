//! Simple shapes laid through the scanned points: planes, cylinders, spheres and cones. From a
//! place somebody pressed the shape grows over the surface as far as that follows it. With
//! each comes on how many points it rests, how far they scatter, and how much of it was seen.
//! Everything is in mm in the space the scan is shown in.

use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::Vec3;
use crate::finish::{length, minus};
use crate::mesh::{direction, position};
use crate::parts::Model;
use crate::planes::{cross, normalize};
use crate::track::{dot, Pose};

mod seek;
pub use seek::propose;
pub use seek::{same, seek};

/// Fewer points than this say nothing about a shape.
const FEWEST: usize = 40;
/// The scanner is not better than about this, however many points there are.
pub const SCANNER: f64 = 0.1;
/// What the scanner gets wrong is alike within about this far, so that the points in a patch
/// of this size count as one when it comes to how sure a size is.
const ALIKE: f64 = 3.0;
/// The surface faces the way the shape does up to this angle, as its cosine: 25 degrees.
const FACING: f64 = 0.906;
/// The farthest from the shape that still counts as part of it unless something else is said.
const WIDEST: f64 = 0.5;

/// A scanned point and the way the surface faces there.
#[derive(Clone, Copy)]
pub struct Dot {
    pub at: [f32; 3],
    pub facing: [f32; 3],
}

impl Dot {
    fn place(&self) -> Vec3 {
        self.at.map(f64::from)
    }

    fn way(&self) -> Vec3 {
        self.facing.map(f64::from)
    }
}

/// The points of a model in the space the scan is shown in.
pub fn dots(model: &Model) -> Vec<Dot> {
    let turn = Pose { t: [0.0; 3], ..model.level };
    model.mesh().corners.par_iter().map(|c| Dot {
        at: model.level.apply(position(c, model.spacing)).map(|v| v as f32),
        facing: turn.apply(direction(c).map(f64::from)).map(|v| v as f32),
    }).collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Plane,
    Cylinder,
    Sphere,
    Cone,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Plane, Kind::Cylinder, Kind::Sphere, Kind::Cone];

    pub fn name(self) -> &'static str {
        ["plane", "cylinder", "sphere", "cone"][self as usize]
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// A shape without an end: where it is, which way it goes, how large it is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Form {
    pub kind: Kind,
    /// A place on the plane or the axis, or the middle of the sphere.
    pub at: Vec3,
    /// The way the plane faces, or the axis. Nothing for a sphere.
    pub way: Vec3,
    /// At `at`. Nothing for a plane.
    pub radius: f64,
    /// How much a cone's radius grows for each mm along the axis.
    pub slope: f64,
    /// The surface is the inside of it, as in a hole.
    pub hollow: bool,
}

/// Two directions square to this one and to each other.
pub fn beside(way: Vec3) -> [Vec3; 2] {
    let least = (0..3).min_by(|&a, &b| way[a].abs().total_cmp(&way[b].abs())).unwrap_or(0);
    let u = normalize(cross(way, std::array::from_fn(|k| if k == least { 1.0 } else { 0.0 })));
    [u, cross(way, u)]
}

impl Form {
    /// How far a point is from the surface, outward from a plane's front or from the axis, and
    /// the way the surface faces there.
    pub fn off(&self, p: Vec3) -> (f64, Vec3) {
        let d = minus(p, self.at);
        let (off, out) = match self.kind {
            Kind::Plane => return (dot(d, self.way), self.way),
            Kind::Sphere => {
                let far = length(d).max(1e-9);
                (far - self.radius, d.map(|v| v / far))
            }
            Kind::Cylinder | Kind::Cone => {
                let z = dot(d, self.way);
                let side: Vec3 = std::array::from_fn(|k| d[k] - self.way[k] * z);
                let far = length(side).max(1e-9);
                let cos = 1.0 / self.slope.hypot(1.0);
                let out = std::array::from_fn(|k| (side[k] / far - self.way[k] * self.slope) * cos);
                ((far - self.radius - self.slope * z) * cos, out)
            }
        };
        (off, if self.hollow { out.map(|v| -v) } else { out })
    }

    fn numbers(&self) -> usize {
        match self.kind {
            Kind::Plane => 3,
            Kind::Sphere => 4,
            Kind::Cylinder => 5,
            Kind::Cone => 6,
        }
    }

    /// How `off` changes with each number of the shape: along the two sides and the direction
    /// for a plane; where it is, its tilt, its radius and its slope for the others.
    fn change(&self, p: Vec3, [u, v]: [Vec3; 2]) -> [f64; 6] {
        let d = minus(p, self.at);
        match self.kind {
            Kind::Plane => [-1.0, dot(d, u), dot(d, v), 0.0, 0.0, 0.0],
            Kind::Sphere => {
                let far = length(d).max(1e-9);
                [-d[0] / far, -d[1] / far, -d[2] / far, -1.0, 0.0, 0.0]
            }
            Kind::Cylinder | Kind::Cone => {
                let (x, y, z) = (dot(d, u), dot(d, v), dot(d, self.way));
                let far = x.hypot(y).max(1e-9);
                let (x, y) = (x / far, y / far);
                // Tilting the axis moves it sideways and turns what is along it.
                let lean = z + self.slope * far;
                let cos = 1.0 / self.slope.hypot(1.0);
                [-x * cos, -y * cos, -lean * x * cos, -lean * y * cos, -cos, -z * cos]
            }
        }
    }

    fn moved(&self, step: &[f64; 6], [u, v]: [Vec3; 2]) -> Form {
        let along = |a: f64, b: f64, to: Vec3| -> Vec3 { std::array::from_fn(|k| to[k] + u[k] * a + v[k] * b) };
        match self.kind {
            Kind::Plane => Form {
                at: std::array::from_fn(|k| self.at[k] + self.way[k] * step[0]),
                way: normalize(along(step[1], step[2], self.way)),
                ..*self
            },
            Kind::Sphere => Form { at: std::array::from_fn(|k| self.at[k] + step[k]), radius: self.radius + step[3], ..*self },
            Kind::Cylinder | Kind::Cone => Form {
                at: along(step[0], step[1], self.at),
                way: normalize(along(step[2], step[3], self.way)),
                radius: self.radius + step[4],
                slope: self.slope + if self.kind == Kind::Cone { step[5] } else { 0.0 },
                ..*self
            },
        }
    }

    /// The same shape, held at the place on it nearest to the middle of the points.
    fn held(mut self, middle: Vec3) -> Form {
        match self.kind {
            Kind::Sphere => {}
            Kind::Plane => {
                let off = dot(minus(middle, self.at), self.way);
                self.at = std::array::from_fn(|k| middle[k] - self.way[k] * off);
            }
            Kind::Cylinder | Kind::Cone => {
                let z = dot(minus(middle, self.at), self.way);
                self.at = std::array::from_fn(|k| self.at[k] + self.way[k] * z);
                self.radius += self.slope * z;
            }
        }
        self
    }

    /// Where a cone comes to its point.
    pub fn tip(&self) -> Option<Vec3> {
        (self.kind == Kind::Cone && self.slope.abs() > 1e-6).then(|| std::array::from_fn(|k| self.at[k] - self.way[k] * self.radius / self.slope))
    }

    /// The same shape as seen from a space that lies differently.
    pub fn moved_by(&self, pose: &Pose) -> Form {
        Form { at: pose.apply(self.at), way: Pose { t: [0.0; 3], ..*pose }.apply(self.way), ..*self }
    }
}

/// Inverts a matrix of `n` by `n` numbers. None when it has no inverse worth the name.
#[allow(clippy::needless_range_loop)]
fn inverse(mut a: [[f64; 6]; 6], n: usize) -> Option<[[f64; 6]; 6]> {
    let mut out = [[0.0; 6]; 6];
    (0..6).for_each(|i| out[i][i] = 1.0);
    let size: [f64; 6] = std::array::from_fn(|i| a[i][i].abs().max(1e-300));
    for c in 0..n {
        let best = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[best][c].abs() < 1e-12 * size[c] {
            return None;
        }
        a.swap(c, best);
        out.swap(c, best);
        let by = a[c][c];
        for k in 0..n {
            a[c][k] /= by;
            out[c][k] /= by;
        }
        for r in (0..n).filter(|&r| r != c) {
            let by = a[r][c];
            for k in 0..n {
                a[r][k] -= by * a[c][k];
                out[r][k] -= by * out[c][k];
            }
        }
    }
    Some(out)
}

/// The directions in which these spread, from the least to the most.
fn spread(all: &[Vec3], middle: Vec3) -> [Vec3; 3] {
    let mut a = [[0.0; 3]; 3];
    for p in all {
        let d = minus(*p, middle);
        (0..9).for_each(|k| a[k / 3][k % 3] += d[k / 3] * d[k % 3]);
    }
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..30 {
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if a[p][q] == 0.0 {
                continue;
            }
            let (s, c) = (0.5 * (2.0 * a[p][q]).atan2(a[q][q] - a[p][p])).sin_cos();
            for m in [&mut a, &mut v] {
                for row in m.iter_mut() {
                    (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
                }
            }
            for k in 0..3 {
                (a[p][k], a[q][k]) = (c * a[p][k] - s * a[q][k], s * a[p][k] + c * a[q][k]);
            }
        }
    }
    let mut order = [0, 1, 2];
    order.sort_by(|&i, &j| a[i][i].total_cmp(&a[j][j]));
    order.map(|i| normalize([v[0][i], v[1][i], v[2][i]]))
}

fn middle(all: impl ExactSizeIterator<Item = Vec3>) -> Vec3 {
    let n = all.len().max(1) as f64;
    all.fold([0.0; 3], |s, p| std::array::from_fn(|k| s[k] + p[k])).map(|v| v / n)
}

/// What the points and the ways they face tell about the shape, to begin with. Several, as a
/// small piece of one can leave open which way the axis goes.
fn first(kind: Kind, points: &[Dot]) -> Vec<Form> {
    let centre = middle(points.iter().map(Dot::place));
    let ways: Vec<Vec3> = points.iter().map(Dot::way).collect();
    let facing = middle(ways.iter().copied());
    let form = Form { kind, at: centre, way: [0.0, 0.0, 1.0], radius: 0.0, slope: 0.0, hollow: false };
    // Each point is as far from the middle as the radius, the way it faces.
    let round = |parts: &dyn Fn(Vec3) -> Vec3| {
        let (at, to): (Vec<Vec3>, Vec<Vec3>) = points.iter().map(|d| (parts(d.place()), parts(d.way()))).unzip();
        let (am, tm) = (middle(at.iter().copied()), middle(to.iter().copied()));
        let (mut both, mut own) = (0.0, 0.0);
        for (a, t) in at.iter().zip(&to) {
            both += dot(minus(*a, am), minus(*t, tm));
            own += dot(minus(*t, tm), minus(*t, tm));
        }
        let radius = both / own.max(1e-12);
        (std::array::from_fn::<f64, 3, _>(|k| am[k] - tm[k] * radius), radius)
    };
    match kind {
        Kind::Plane => {
            let way = spread(&points.iter().map(Dot::place).collect::<Vec<_>>(), centre)[0];
            vec![Form { way: if dot(way, facing) < 0.0 { way.map(|v| -v) } else { way }, ..form }]
        }
        Kind::Sphere => {
            let (at, radius) = round(&|p| p);
            vec![Form { at, radius: radius.abs(), hollow: radius < 0.0, ..form }]
        }
        Kind::Cylinder | Kind::Cone => {
            // Square to the axis all around a cylinder; at one angle to it around a cone.
            let mut axes = spread(&ways, [0.0; 3])[..2].to_vec();
            if kind == Kind::Cone {
                axes.extend(&spread(&ways, facing)[..2]);
            }
            axes.into_iter().map(|way| {
                let flat = |p: Vec3| { let z = dot(p, way); std::array::from_fn(|k| p[k] - way[k] * z) };
                let (at, radius) = round(&flat);
                let z = dot(centre, way);
                // The way it faces along the axis is how much it narrows.
                let hollow = radius < 0.0;
                let lean = dot(facing, way) * if hollow { -1.0 } else { 1.0 };
                let slope = if kind == Kind::Cone { (-lean / (1.0 - lean * lean).max(0.01).sqrt()).clamp(-5.0, 5.0) } else { 0.0 };
                Form { at: std::array::from_fn(|k| at[k] + way[k] * z), way, radius: radius.abs(), slope, hollow, ..form }
            }).collect()
        }
    }
}

/// Moves the shape until the squares of the distances are least. Also returns how sure each
/// of its numbers is, as the inverse of what the points say about it.
fn settle(mut form: Form, points: &[Vec3]) -> Option<(Form, [[f64; 6]; 6])> {
    let n = form.numbers();
    let centre = middle(points.iter().copied());
    form = form.held(centre);
    let sum = |form: &Form| points.par_iter().with_min_len(4096).map(|p| form.off(*p).0.powi(2)).sum::<f64>();
    let (mut now, mut damp) = (sum(&form), 1e-6);
    for _ in 0..60 {
        let sides = beside(form.way);
        // Distances count outward from the axis here, whichever side was seen.
        let (a, b) = points.par_iter().with_min_len(4096).fold(
            || ([[0.0; 6]; 6], [0.0; 6]),
            |(mut a, mut b), p| {
                let (f, j) = (form.off(*p).0, form.change(*p, sides));
                for i in 0..n {
                    (0..n).for_each(|k| a[i][k] += j[i] * j[k]);
                    b[i] += j[i] * f;
                }
                (a, b)
            },
        ).reduce(|| ([[0.0; 6]; 6], [0.0; 6]), |(a, b), (c, d)| (std::array::from_fn(|i| std::array::from_fn(|k| a[i][k] + c[i][k])), std::array::from_fn(|i| b[i] + d[i])));
        let mut better = None;
        for _ in 0..12 {
            let mut held = a;
            (0..n).for_each(|i| held[i][i] *= 1.0 + damp);
            let Some(inv) = inverse(held, n) else {
                damp = (damp * 10.0).max(1e-6);
                continue;
            };
            let step: [f64; 6] = std::array::from_fn(|i| if i < n { -(0..n).map(|k| inv[i][k] * b[k]).sum::<f64>() } else { 0.0 });
            let next = form.moved(&step, sides).held(centre);
            let then = sum(&next);
            if then.is_finite() && then <= now {
                better = Some((next, then));
                damp = (damp / 10.0).max(1e-12);
                break;
            }
            damp *= 10.0;
        }
        let Some((next, then)) = better else { return inverse(a, n).map(|inv| (form, inv)) };
        let done = now - then <= 1e-10 * now + 1e-18;
        (form, now) = (next, then);
        if done {
            return inverse(a, n).map(|inv| (form, inv));
        }
    }
    None
}

/// Cubes the space is divided in.
fn cube(p: [f32; 3], side: f32) -> [i32; 3] {
    p.map(|v| (v / side).floor() as i32)
}

/// What to lay a shape through.
pub struct Ask {
    pub kind: Kind,
    /// Places on the surface.
    pub at: Vec<Vec3>,
    /// So far around each of them it surely is the shape.
    pub near: Option<f64>,
    /// It goes on from there as far as the surface follows the shape.
    pub grow: bool,
    /// What is farther from it than this is no part of it.
    pub within: Option<f64>,
}

/// A shape as it was found in the scan.
#[derive(Clone, Debug, PartialEq)]
pub struct Fitted {
    pub form: Form,
    pub points: usize,
    /// Of the distances of the points: the root of the mean square, and what 95 % stay within.
    pub scatter: f64,
    pub most: f64,
    /// Length and width of a plane, length of a cylinder or cone.
    pub size: [f64; 2],
    /// The directions of a plane's length.
    pub along: Vec3,
    /// The share of the way round, or of the whole sphere, that was seen.
    pub seen: f64,
    /// Give or take for the diameter, as far as it can be told.
    pub sure: f64,
    /// Give or take for the direction, in degrees.
    pub sure_way: f64,
    /// How far apart the two are between which all of the surface lies: two planes, or two
    /// cylinders with one axis. Then the same for the way round alone. None when too little
    /// was seen to tell. Of patches, so that the scatter of single points hardly counts.
    pub uneven: [Option<f64>; 2],
}

pub const TOO_LITTLE: &str = "There is too little of the scan at this place";

struct Surface<'a> {
    dots: &'a [Dot],
    /// Side of the cubes in which points count as next to each other.
    side: f32,
    at: Vec<Vec3>,
    /// The ways the surface faces at those.
    facing: Vec<Vec3>,
}

impl Surface<'_> {
    /// The points up to `reach` from the places that `take` allows, as far as they hang
    /// together with those.
    fn around(&self, reach: f64, take: impl Fn(&Dot) -> bool + Sync) -> Vec<Dot> {
        let most = (reach * reach) as f32;
        let at: Vec<[f32; 3]> = self.at.iter().map(|p| p.map(|v| v as f32)).collect();
        let near = |d: &Dot| at.iter().any(|a| (0..3).map(|k| (a[k] - d.at[k]).powi(2)).sum::<f32>() <= most);
        let mut all: Vec<([i32; 3], Dot)> = self.dots.par_iter().filter(|d| near(d) && take(d)).map(|d| (cube(d.at, self.side), *d)).collect();
        all.par_sort_unstable_by_key(|a| a.0);
        // From and to where the points of each cube are.
        let mut cubes: HashMap<[i32; 3], (usize, usize)> = HashMap::new();
        for (i, (c, _)) in all.iter().enumerate() {
            cubes.entry(*c).or_insert((i, i)).1 = i + 1;
        }
        let next = |c: [i32; 3]| (0..27).map(move |i| [c[0] + i / 9 - 1, c[1] + i / 3 % 3 - 1, c[2] + i % 3 - 1]);
        let mut open: Vec<[i32; 3]> = at.iter().flat_map(|a| next(cube(*a, self.side))).collect();
        let mut out = Vec::new();
        while let Some(c) = open.pop() {
            if let Some((from, to)) = cubes.remove(&c) {
                out.extend(all[from..to].iter().map(|a| a.1));
                open.extend(next(c));
            }
        }
        out
    }
}

/// Half of the distances are less than this, made into what the root of the mean square would
/// be without outliers.
fn usual(form: &Form, points: &[Dot]) -> f64 {
    let mut off: Vec<f64> = points.iter().map(|d| form.off(d.place()).0.abs()).collect();
    if off.is_empty() {
        return 0.0;
    }
    let half = off.len() / 2;
    *off.select_nth_unstable_by(half, f64::total_cmp).1 * 1.4826
}

fn on(form: &Form, d: &Dot, band: f64) -> bool {
    let (off, way) = form.off(d.place());
    off.abs() <= band && dot(way, d.way()) >= FACING
}

/// Enough points, from all over the surface, to find a shape by. All of them count in the end.
const ENOUGH: usize = 6000;

/// A shape through most of these points, without those that are of something else.
fn through(kind: Kind, all: &[Dot], widest: f64) -> Option<(Form, [[f64; 6]; 6], Vec<Dot>)> {
    // They come cube by cube, so every so many of them lie spread over the surface.
    let some: Vec<Dot>;
    let points = if all.len() > 2 * ENOUGH { some = all.iter().step_by(all.len() / ENOUGH).copied().collect(); &some } else { all };
    let one = |start: Form| {
        let (mut form, mut left, mut inv) = (start, points.to_vec(), None);
        for _ in 0..8 {
            if left.len() < FEWEST {
                return None;
            }
            let places: Vec<Vec3> = left.iter().map(Dot::place).collect();
            let (next, sure) = settle(form, &places)?;
            (form, inv) = (next, Some(sure));
            let band = (3.0 * usual(&form, &left)).clamp(0.05, widest);
            let keep: Vec<Dot> = points.iter().filter(|d| on(&form, d, band)).copied().collect();
            let same = keep.len() == left.len();
            left = keep;
            if same {
                break;
            }
        }
        // More than half has to be of it, or it is a shape of chance.
        (left.len() >= FEWEST && left.len() * 2 > points.len()).then_some((form, inv?, left))
    };
    let found: Vec<_> = first(kind, points).into_iter().filter(|f| f.radius.is_finite()).filter_map(one).collect();
    let rank = |f: &(Form, [[f64; 6]; 6], Vec<Dot>)| f.2.len() as f64 / (usual(&f.0, &f.2) + 0.02);
    let (form, inv, left) = found.into_iter().max_by(|a, b| rank(a).total_cmp(&rank(b)))?;
    if points.len() == all.len() {
        return Some((form, inv, left));
    }
    let band = (3.0 * usual(&form, &left)).clamp(0.05, widest);
    Some((form, inv, all.par_iter().filter(|d| on(&form, d, band)).copied().collect()))
}

/// Lays a shape through the scan at the places somebody pressed. Fails with why not, in
/// words for a person.
pub fn fit(dots: &[Dot], spacing: f64, ask: &Ask) -> Result<Fitted, String> {
    laid(dots, spacing, ask, None)
}

const GONE: &str = "Nothing like it is there any more";
/// Lost by a version that did not keep what it was: laid by its place alone it could be another one.
pub const FORGOTTEN: &str = "Not known any more: lay it again";

/// Lays a shape through the scan that is known from before, on another model of it. The places
/// alone may lead to a larger one beside it, so it begins with the surface where the shape was.
/// What is no longer like it is not it.
pub fn again(dots: &[Dot], spacing: f64, ask: &Ask, was: &Fitted) -> Result<Fitted, String> {
    let like = |f: &Fitted| alike(was, f);
    if ask.grow && ask.near.is_none() && let Some(f) = laid(dots, spacing, ask, Some(was)).ok().filter(like) {
        return Ok(f);
    }
    laid(dots, spacing, ask, None).and_then(|f| if like(&f) { Ok(f) } else { Err(GONE.into()) })
}

/// Whether the second can be the first one, seen better or worse.
fn alike(was: &Fitted, now: &Fitted) -> bool {
    /// How far it may have moved, in mm, as the parts of a scan do when it is refined. The next
    /// face is often only a few mm away, and it is better not found than taken for another.
    const MOVED: f64 = 1.0;
    /// How much wider or narrower it may come out, in mm. Refining moves things, it does not make them larger.
    const GROWN: f64 = 0.3;
    let (a, b) = (&was.form, &now.form);
    let (flat, sure) = (a.kind == Kind::Plane, was.sure + now.sure);
    let same_way = a.kind == Kind::Sphere || {
        let cos = dot(a.way, b.way);
        // A plane that faces the other way is the other side of a wall.
        (if flat { cos } else { cos.abs() }) >= (if flat { 5.0 } else { 20.0 } + was.sure_way + now.sure_way).min(60.0).to_radians().cos()
    };
    let apart = minus(a.at, b.at);
    if flat {
        // Each was held in the middle of what was seen of it: by the one whose direction is known better.
        let off = dot(apart, a.way).abs().min(dot(apart, b.way).abs());
        // The middle of a bent one lies elsewhere when less of it is seen.
        return same_way && off <= MOVED + sure + was.most.min(1.0);
    }
    let beside = |way: Vec3| {
        let up = if a.kind == Kind::Sphere { 0.0 } else { dot(apart, way) };
        length(std::array::from_fn(|k| apart[k] - way[k] * up))
    };
    // At the height where the other one was measured, which counts for a cone.
    let up = if a.kind == Kind::Sphere { 0.0 } else { dot(apart, b.way) };
    let size = (a.radius - (b.radius + b.slope * up)).abs();
    same_way && a.hollow == b.hollow && beside(a.way).min(beside(b.way)) <= MOVED + sure && size <= GROWN + sure
}

fn laid(dots: &[Dot], spacing: f64, ask: &Ask, was: Option<&Fitted>) -> Result<Fitted, String> {
    let widest = ask.within.unwrap_or(WIDEST);
    // A little of it may have moved since. Of a small hole less, or all of it would count.
    let was = was.map(|w| (w, if w.form.kind == Kind::Plane { 1.0 } else { (0.25 * w.form.radius).clamp(0.15, 1.0) }));
    let there = |d: &Dot| was.is_none_or(|(w, band)| on(&w.form, d, band.max(widest)));
    // What was pressed lies on the surface only about.
    let mut surface = Surface { dots, side: (3.0 * spacing).max(0.6) as f32, at: Vec::new(), facing: Vec::new() };
    for p in &ask.at {
        let far = |d: &Dot| length(minus(d.place(), *p));
        let found = dots.par_iter().filter(|d| there(d)).map(|d| (far(d), d)).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|f| f.0 <= 10.0).ok_or(TOO_LITTLE)?.1;
        surface.at.push(found.place());
        // A single one follows the noise.
        let way = dots.par_iter().filter(|d| length(minus(d.place(), found.place())) < 3.0 * spacing && dot(d.way(), found.way()) > 0.0).map(Dot::way)
            .reduce(|| [0.0; 3], |a, b| std::array::from_fn(|k| a[k] + b[k]));
        surface.facing.push(if length(way) > 1e-6 { normalize(way) } else { found.way() });
    }
    // The other side of a thin wall is near, too, and faces away.
    let front = |d: &Dot| {
        let (k, _) = surface.at.iter().enumerate().map(|(k, a)| (k, length(minus(*a, d.place())))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((0, 0.0));
        dot(d.way(), surface.facing[k]) > if ask.kind == Kind::Plane { 0.8 } else { 0.1 }
    };
    let least = (6.0 * spacing).max(3.0);
    let starts = match (was, ask.near) {
        // From one end of it to the other.
        (Some((w, _)), _) => vec![2.0 * (w.size[0] / 2.0).hypot(w.size[1] / 2.0).hypot(w.form.radius) + least],
        (None, Some(near)) => vec![near],
        (None, None) => vec![least, 2.5 * least, 6.0 * least, 15.0 * least],
    };
    let mut best: Option<(Form, [[f64; 6]; 6], Vec<Dot>, f64)> = None;
    for start in starts {
        let begin = if was.is_some() { surface.around(start, there) } else { surface.around(start, front) };
        if begin.len() < FEWEST {
            continue;
        }
        // Nothing else to find where nearly all is of the shape that is there already.
        if best.as_ref().is_some_and(|(f, _, _, s)| { let band = (4.0 * s).clamp(0.15_f64.min(widest), widest); ask.grow && begin.iter().filter(|d| on(f, d, band)).count() * 10 >= begin.len() * 9 }) {
            continue;
        }
        let Some((mut form, mut inv, mut left)) = through(ask.kind, &begin, widest) else { continue };
        if ask.grow {
            let mut reach = start;
            for _ in 0..60 {
                let before = left.len();
                reach *= 1.4;
                let band = (4.0 * usual(&form, &left)).clamp(0.15_f64.min(widest), widest);
                let more = surface.around(reach, |d| on(&form, d, band));
                let Some(next) = through(ask.kind, &more, widest) else { break };
                (form, inv, left) = next;
                // All there is was within reach by now.
                let far = left.iter().map(|d| surface.at.iter().map(|a| length(minus(*a, d.place()))).fold(f64::INFINITY, f64::min)).fold(0.0, f64::max);
                if far * 1.5 < reach && left.len().abs_diff(before) * 500 <= before {
                    break;
                }
            }
        }
        let scatter = usual(&form, &left);
        // A start that is larger only wins when it found much more that fits as well.
        let wins = best.as_ref().is_none_or(|(_, _, b, s)| left.len() as f64 > 1.3 * b.len() as f64 && scatter <= 1.5 * s + 0.02);
        if wins {
            best = Some((form, inv, left, scatter));
        }
    }
    let (form, inv, left, _) = best.ok_or_else(|| {
        let some = surface.around(ask.near.unwrap_or(least), front).len();
        if some < FEWEST { TOO_LITTLE.to_string() } else { format!("The surface here does not follow a {}", ask.kind.name()) }
    })?;
    // A large one was found by some of its points only.
    let (form, inv) = if left.len() > ENOUGH { settle(form, &left.iter().map(Dot::place).collect::<Vec<_>>()).unwrap_or((form, inv)) } else { (form, inv) };
    let mut found = about(form, &inv, &left, spacing)?;
    // Here a dent or a bump counts, too, as far as it still can be of the same surface.
    let all = surface.around(ask.near.filter(|_| !ask.grow).unwrap_or(f64::from(f32::MAX).sqrt() / 2.0), |d| on(&found.form, d, widest));
    found.uneven = uneven(&found, &all);
    Ok(found)
}

/// How uneven the surface is, without its edges, which are never sharp in a scan.
fn uneven(f: &Fitted, points: &[Dot]) -> [Option<f64>; 2] {
    /// Of a patch. Together they show what is larger than the scatter of points.
    const SIDE: f64 = 3.0;
    const FEW: u32 = 6;
    let form = &f.form;
    if form.kind == Kind::Sphere {
        return [None; 2];
    }
    let [u, v] = beside(form.way);
    // All round there is a whole number of patches.
    let round = (TAU * form.radius / SIDE).round().max(8.0) as i32;
    let mut patches: HashMap<[i32; 2], (f64, u32)> = HashMap::new();
    for d in points {
        let (q, off) = (minus(d.place(), form.at), form.off(d.place()).0);
        let (x, y) = (dot(q, u), dot(q, v));
        let at = if form.kind == Kind::Plane {
            [(x / SIDE).floor() as i32, (y / SIDE).floor() as i32]
        } else {
            [(dot(q, form.way) / SIDE).floor() as i32, (((y.atan2(x) / TAU + 0.5) * f64::from(round)) as i32).min(round - 1)]
        };
        let p = patches.entry(at).or_default();
        *p = (p.0 + off, p.1 + 1);
    }
    let wrap = |k: i32| if form.kind == Kind::Plane { k } else { k.rem_euclid(round) };
    let there = |at: [i32; 2]| patches.get(&at).is_some_and(|p| p.1 >= FEW);
    let inner: Vec<([i32; 2], f64)> = patches.iter().filter(|(_, p)| p.1 >= FEW)
        .filter(|(at, _)| (0..9).all(|i| there([at[0] + i / 3 - 1, wrap(at[1] + i % 3 - 1)])))
        .map(|(at, p)| (*at, p.0 / f64::from(p.1))).collect();
    let wide = |all: &mut dyn Iterator<Item = f64>| {
        let (low, high, n) = all.fold((f64::INFINITY, f64::NEG_INFINITY, 0), |(low, high, n), v| (low.min(v), high.max(v), n + 1));
        (n >= 4).then_some(high - low)
    };
    let whole = wide(&mut inner.iter().map(|p| p.1));
    if form.kind == Kind::Plane {
        return [whole, None];
    }
    // The way round, each part of it averaged along the axis.
    let mut around: HashMap<i32, (f64, u32)> = HashMap::new();
    for (at, off) in &inner {
        let p = around.entry(at[1]).or_default();
        *p = (p.0 + off, p.1 + 1);
    }
    [whole, wide(&mut around.values().map(|p| p.0 / f64::from(p.1)))]
}

/// All there is to tell about a shape, or why it is none.
fn about(mut form: Form, inv: &[[f64; 6]; 6], points: &[Dot], spacing: f64) -> Result<Fitted, String> {
    let n = points.len() as f64;
    let mut off: Vec<f64> = points.iter().map(|d| form.off(d.place()).0.abs()).collect();
    let scatter = (off.iter().map(|v| v * v).sum::<f64>() / (n - form.numbers() as f64).max(1.0)).sqrt();
    let at = ((n * 0.95) as usize).min(off.len() - 1);
    let most = *off.select_nth_unstable_by(at, f64::total_cmp).1;
    let patches = points.iter().map(|d| cube(d.at, ALIKE as f32)).collect::<HashSet<_>>().len() as f64;
    let sure = |i: usize| 2.0 * scatter * (inv[i][i].max(0.0) * (n / patches).max(1.0)).sqrt();
    let (mut size, mut along, mut seen) = ([0.0; 2], [0.0; 3], 1.0);
    let (mut sure_size, mut sure_way) = (0.0, 0.0);
    match form.kind {
        Kind::Plane => {
            let [u, v] = beside(form.way);
            let flat: Vec<[f64; 2]> = points.iter().step_by(points.len() / 20_000 + 1).map(|d| { let q = minus(d.place(), form.at); [dot(q, u), dot(q, v)] }).collect();
            // The smallest rectangle around it.
            let (_, turn, ends) = (0..90).map(|k| {
                let (s, c) = f64::from(k).to_radians().sin_cos();
                let ends = flat.iter().fold([f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY], |e, [x, y]| {
                    let (a, b) = (x * c + y * s, y * c - x * s);
                    [e[0].min(a), e[1].max(a), e[2].min(b), e[3].max(b)]
                });
                ((ends[1] - ends[0]) * (ends[3] - ends[2]), (s, c), ends)
            }).min_by(|a, b| a.0.total_cmp(&b.0)).ok_or(TOO_LITTLE)?;
            let (s, c) = turn;
            let axes: [Vec3; 2] = [std::array::from_fn(|k| u[k] * c + v[k] * s), std::array::from_fn(|k| v[k] * c - u[k] * s)];
            let half = [(ends[0] + ends[1]) / 2.0, (ends[2] + ends[3]) / 2.0];
            form.at = std::array::from_fn(|k| form.at[k] + axes[0][k] * half[0] + axes[1][k] * half[1]);
            size = [ends[1] - ends[0], ends[3] - ends[2]];
            along = axes[0];
            if size[1] > size[0] {
                size.reverse();
                along = axes[1];
            }
            sure_way = sure(1).hypot(sure(2)).to_degrees();
        }
        Kind::Sphere => {
            let cells = points.iter().map(|d| {
                let q = minus(d.place(), form.at).map(|v| v / form.radius);
                // Each of these has the same area.
                (((q[2].clamp(-1.0, 1.0) + 1.0) * 7.999) as i32, ((q[1].atan2(q[0]) / TAU + 0.5) * 31.999) as i32)
            }).collect::<HashSet<_>>();
            // Nor more than the cap it all lies in: cells at the poles are long and thin.
            let to = normalize(middle(points.iter().map(|d| normalize(minus(d.place(), form.at)))));
            let least = points.iter().map(|d| dot(normalize(minus(d.place(), form.at)), to)).fold(1.0, f64::min);
            seen = (cells.len() as f64 / (16.0 * 32.0)).min((1.0 - least) / 2.0);
            sure_size = 2.0 * sure(3);
        }
        Kind::Cylinder | Kind::Cone => {
            // The same axis is always told the same way round.
            let first = (0..3).max_by(|&a, &b| form.way[a].abs().total_cmp(&form.way[b].abs())).unwrap_or(0);
            if form.way[first] < 0.0 {
                (form.way, form.slope) = (form.way.map(|v| -v), -form.slope);
            }
            let [u, v] = beside(form.way);
            let (mut low, mut high, mut round) = (f64::INFINITY, f64::NEG_INFINITY, Vec::with_capacity(points.len() + 1));
            for d in points {
                let q = minus(d.place(), form.at);
                let z = dot(q, form.way);
                (low, high) = (low.min(z), high.max(z));
                round.push(dot(q, v).atan2(dot(q, u)));
            }
            // All but the gaps, which are wider than from one point to the next.
            round.par_sort_unstable_by(f64::total_cmp);
            round.push(round[0] + TAU);
            let gap = (3.0 * spacing / form.radius.max(1e-6)).max(5_f64.to_radians());
            seen = 1.0 - round.windows(2).map(|w| w[1] - w[0]).filter(|g| *g > gap).sum::<f64>() / TAU;
            size[0] = high - low;
            // Held in the middle of what was seen.
            let half = (low + high) / 2.0;
            form.at = std::array::from_fn(|k| form.at[k] + form.way[k] * half);
            form.radius += form.slope * half;
            (sure_size, sure_way) = (2.0 * sure(4), sure(2).hypot(sure(3)).to_degrees());
        }
    }
    if form.kind != Kind::Plane {
        // How far the surface rises over what was seen of it, against how far its points scatter.
        let facing = middle(points.iter().map(Dot::way));
        let bent = form.radius * (1.0 - length(facing).min(1.0));
        if !(form.radius.is_finite() && form.radius > 0.05) || seen < 0.03 || bent < 2.0 * scatter.max(0.01) || sure_size > 0.2 * form.radius {
            return Err(format!("Too little of the {} was scanned to tell its size, or the surface is flat here", form.kind.name()));
        }
    }
    let sure = if form.kind == Kind::Plane { SCANNER } else { sure_size.hypot(SCANNER) };
    Ok(Fitted { form, points: points.len(), scatter, most, size, along, seen, sure, sure_way, uneven: [None; 2] })
}

fn round(v: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    // Without minus zero.
    (v * k).round() / k + 0.0
}

impl Fitted {
    /// For people and programs, rounded.
    pub fn json(&self) -> Value {
        let (f, mm) = (&self.form, |v: f64| round(v, 3));
        let mut v = json!({
            "kind": f.kind.name(), "at": f.at.map(mm), "points": self.points, "scatter_mm": round(self.scatter, 4), "most_mm": round(self.most, 4),
        });
        let mut more = match f.kind {
            Kind::Plane => json!({ "facing": f.way.map(|v| round(v, 5)), "along": self.along.map(|v| round(v, 5)), "size_mm": self.size.map(mm) }),
            Kind::Sphere => json!({ "diameter_mm": mm(2.0 * f.radius), "give_or_take_mm": mm(self.sure), "seen_share": round(self.seen, 2), "hollow": f.hollow }),
            Kind::Cylinder | Kind::Cone => json!({
                "axis": f.way.map(|v| round(v, 5)), "diameter_mm": mm(2.0 * f.radius), "give_or_take_mm": mm(self.sure),
                "length_mm": mm(self.size[0]), "seen_degrees": (self.seen * 360.0).round(), "hollow": f.hollow,
            }),
        };
        if f.kind != Kind::Sphere {
            more["direction_give_or_take_degrees"] = json!(round(self.sure_way, 3));
        }
        if let Some(mm) = self.uneven[0] {
            more[if f.kind == Kind::Plane { "flatness_mm" } else { "form_mm" }] = json!(round(mm, 3));
        }
        if let Some(mm) = self.uneven[1] {
            more["roundness_mm"] = json!(round(mm, 3));
        }
        if let Some(tip) = f.tip() {
            (more["tip"], more["angle_degrees"]) = (json!(tip.map(mm)), json!(round(2.0 * f.slope.abs().atan().to_degrees(), 3)));
        }
        if let (Some(v), Value::Object(more)) = (v.as_object_mut(), more) {
            v.extend(more);
        }
        v
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Always the same numbers, spread evenly from 0 to 1.
    struct Chance(u64);

    impl Chance {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }

        /// As errors are spread.
        fn error(&mut self, size: f64) -> f64 {
            (-2.0 * self.next().max(1e-12).ln()).sqrt() * (TAU * self.next()).cos() * size
        }
    }

    /// Points every half mm on a part of a shape: `a` along or up, `b` round from 0 to 1.
    fn surface(form: &Form, a: [f64; 2], b: [f64; 2], noise: f64) -> Vec<Dot> {
        let (mut chance, mut out) = (Chance(88_172_645_463_325_252), Vec::new());
        let [u, v] = beside(form.way);
        let mut put = |p: Vec3| {
            let way = form.off(p).1;
            let by = chance.error(noise);
            let tilt: Vec3 = std::array::from_fn(|_| chance.error(noise));
            out.push(Dot { at: std::array::from_fn(|k| (p[k] + way[k] * by) as f32), facing: normalize(std::array::from_fn(|k| way[k] + tilt[k])).map(|v| v as f32) });
        };
        const STEP: f64 = 0.5;
        let steps = |from: f64, to: f64| (0..=((to - from) / STEP).round() as i32).map(move |i| from + f64::from(i) * STEP);
        for z in steps(a[0], a[1]) {
            match form.kind {
                Kind::Plane => steps(b[0], b[1]).for_each(|y| put(std::array::from_fn(|k| form.at[k] + u[k] * z + v[k] * y))),
                _ => {
                    // On a sphere `a` goes along the axis, too.
                    let r = if form.kind == Kind::Sphere { (form.radius.powi(2) - z * z).max(0.0).sqrt() } else { form.radius + form.slope * z };
                    let count = ((b[1] - b[0]) * TAU * r / STEP).ceil().max(1.0);
                    for i in 0..count as i32 {
                        let (s, c) = ((b[0] + (b[1] - b[0]) * f64::from(i) / count) * TAU).sin_cos();
                        put(std::array::from_fn(|k| form.at[k] + form.way[k] * z + (u[k] * c + v[k] * s) * r));
                    }
                }
            }
        }
        out
    }

    fn form(kind: Kind, radius: f64, slope: f64, hollow: bool) -> Form {
        Form { kind, at: [40.0, -25.0, 60.0], way: normalize([0.3, -0.5, 0.8]), radius, slope, hollow }
    }

    fn ask(kind: Kind, at: Vec3) -> Ask {
        Ask { kind, at: vec![at], near: None, grow: true, within: None }
    }

    /// The angle between two axes in degrees.
    fn between(a: Vec3, b: Vec3) -> f64 {
        length(cross(a, b)).atan2(dot(a, b).abs()).to_degrees()
    }

    /// How far a place is from a line.
    fn beside_axis(p: Vec3, f: &Form) -> f64 {
        length(cross(minus(p, f.at), f.way))
    }

    #[test]
    fn exact_shapes_are_found_exactly() {
        let plane = form(Kind::Plane, 0.0, 0.0, false);
        let all = surface(&plane, [-20.0, 20.0], [-15.0, 15.0], 0.0);
        let found = fit(&all, 0.5, &ask(Kind::Plane, all[700].place())).unwrap();
        assert_eq!(found.points, all.len());
        assert!(between(found.form.way, plane.way) < 1e-3 && dot(found.form.way, plane.way) > 0.0 && plane.off(found.form.at).0.abs() < 1e-4, "{found:?}");
        assert!((found.size[0] - 40.0).abs() < 0.1 && (found.size[1] - 30.0).abs() < 0.1 && length(minus(found.form.at, plane.at)) < 0.1, "{found:?}");

        for hollow in [false, true] {
            for radius in [3.0, 12.5, 60.0] {
                let tube = form(Kind::Cylinder, radius, 0.0, hollow);
                let all = surface(&tube, [-15.0, 15.0], [0.0, 1.0], 0.0);
                let found = fit(&all, 0.5, &ask(Kind::Cylinder, all[all.len() / 2].place())).unwrap();
                assert!((found.form.radius - radius).abs() < 1e-3 && between(found.form.way, tube.way) < 1e-2 && beside_axis(found.form.at, &tube) < 1e-3, "{radius} {found:?}");
                assert!(found.form.hollow == hollow && found.seen == 1.0 && (found.size[0] - 30.0).abs() < 0.1 && found.points == all.len(), "{radius} {found:?}");

                let ball = form(Kind::Sphere, radius, 0.0, hollow);
                let all = surface(&ball, [-radius, radius], [0.0, 1.0], 0.0);
                let found = fit(&all, 0.5, &ask(Kind::Sphere, all[all.len() / 2].place())).unwrap();
                assert!((found.form.radius - radius).abs() < 1e-3 && length(minus(found.form.at, ball.at)) < 1e-3 && found.form.hollow == hollow, "{radius} {found:?}");
                assert!(found.seen > 0.8 || radius < 5.0, "{radius} {found:?}");
            }
            let cone = form(Kind::Cone, 15.0, 0.4, hollow);
            let all = surface(&cone, [-20.0, 20.0], [0.0, 1.0], 0.0);
            let found = fit(&all, 0.5, &ask(Kind::Cone, all[all.len() / 2].place())).unwrap();
            assert!((found.form.slope.abs() - 0.4).abs() < 1e-3 && length(minus(found.form.tip().unwrap(), cone.tip().unwrap())) < 0.01, "{found:?}");
        }
    }

    /// As rough as the scanner is: 0.06 mm up and down, 3 degrees in the way it faces.
    const ROUGH: f64 = 0.06;

    #[test]
    fn rough_shapes_come_out_within_what_is_told() {
        let mut off = Vec::new();
        for radius in [4.0, 10.0, 40.0] {
            for hollow in [false, true] {
                // All round, half, and a quarter.
                for round in [1.0, 0.5, 0.25] {
                    let tube = form(Kind::Cylinder, radius, 0.0, hollow);
                    let all = surface(&tube, [-15.0, 15.0], [0.1, 0.1 + round], ROUGH);
                    let found = fit(&all, 0.5, &ask(Kind::Cylinder, all[all.len() / 2].place())).unwrap();
                    let wrong = 2.0 * (found.form.radius - radius).abs();
                    assert!(wrong < found.sure && (found.scatter - ROUGH).abs() < 0.01 && found.points * 10 > all.len() * 9, "{radius} {round} off {wrong} {found:?}");
                    assert!((found.seen - round).abs() < 0.04 && found.form.hollow == hollow, "{radius} {round} {found:?}");
                    off.push(wrong);
                }
            }
            let ball = form(Kind::Sphere, radius, 0.0, false);
            for up in [-radius, 0.0, 0.6 * radius] {
                let all = surface(&ball, [up, radius], [0.0, 1.0], ROUGH);
                let found = fit(&all, 0.5, &ask(Kind::Sphere, all[all.len() / 2].place())).unwrap();
                let wrong = 2.0 * (found.form.radius - radius).abs();
                assert!(wrong < found.sure && found.points * 10 > all.len() * 9, "{radius} {up} off {wrong} {found:?}");
            }
        }
        assert!(off.iter().sum::<f64>() / (off.len() as f64) < 0.05, "{off:?}");
        let plane = form(Kind::Plane, 0.0, 0.0, false);
        let all = surface(&plane, [-20.0, 20.0], [-15.0, 15.0], ROUGH);
        let found = fit(&all, 0.5, &ask(Kind::Plane, all[700].place())).unwrap();
        assert!(between(found.form.way, plane.way) < found.sure_way.max(0.02) && plane.off(found.form.at).0.abs() < 0.01 && (found.scatter - ROUGH).abs() < 0.01, "{found:?}");
    }

    /// A plate with a boss on it and a hole in it: each shape takes its own points only.
    #[test]
    fn each_shape_ends_where_the_next_one_begins() {
        let plate = form(Kind::Plane, 0.0, 0.0, false);
        let [u, _] = beside(plate.way);
        let beside_it = |by: f64| -> Vec3 { std::array::from_fn(|k| plate.at[k] + u[k] * by) };
        let boss = Form { kind: Kind::Cylinder, at: beside_it(-15.0), radius: 8.0, ..plate };
        let hole = Form { kind: Kind::Cylinder, at: beside_it(15.0), radius: 5.0, hollow: true, ..plate };
        let mut all = surface(&plate, [-40.0, 40.0], [-25.0, 25.0], ROUGH);
        all.retain(|d| beside_axis(d.place(), &boss) > 8.0 && beside_axis(d.place(), &hole) > 5.0);
        let flat = all.len();
        all.extend(surface(&boss, [0.0, 12.0], [0.0, 1.0], ROUGH));
        let bossy = all.len();
        all.extend(surface(&hole, [-10.0, 0.0], [0.0, 1.0], ROUGH));
        let at = |i: usize| all[i].place();

        let found = fit(&all, 0.5, &ask(Kind::Plane, at(300))).unwrap();
        assert!(found.points.abs_diff(flat) * 25 < flat && between(found.form.way, plate.way) < 0.05 && plate.off(found.form.at).0.abs() < 0.02, "{flat} {found:?}");
        let found = fit(&all, 0.5, &ask(Kind::Cylinder, at((flat + bossy) / 2))).unwrap();
        assert!((found.form.radius - 8.0).abs() < 0.03 && !found.form.hollow && between(found.form.way, plate.way) < 0.3 && (found.size[0] - 12.0).abs() < 1.0, "{found:?}");
        let found = fit(&all, 0.5, &ask(Kind::Cylinder, at((bossy + all.len()) / 2))).unwrap();
        assert!((found.form.radius - 5.0).abs() < 0.03 && found.form.hollow && between(found.form.way, plate.way) < 0.3 && beside_axis(found.form.at, &hole) < 0.03, "{found:?}");
    }

    #[test]
    fn says_how_flat_and_how_round_it_is() {
        let plane = form(Kind::Plane, 0.0, 0.0, false);
        let [u, v] = beside(plane.way);
        let mut all = surface(&plane, [-20.0, 20.0], [-15.0, 15.0], ROUGH);
        let even = fit(&all, 0.5, &ask(Kind::Plane, all[700].place())).unwrap().uneven;
        // The scatter of the points adds a little of its own, and less than one point is off.
        assert!(even[0].unwrap() < 0.1 && even[1].is_none(), "{even:?}");
        // Bent by 0.4 mm from the middle to the ends.
        for d in &mut all {
            let x = dot(minus(d.place(), plane.at), u);
            d.at = std::array::from_fn(|k| d.at[k] + (plane.way[k] * 0.001 * x * x) as f32);
        }
        let bent = fit(&all, 0.5, &ask(Kind::Plane, all[700].place())).unwrap().uneven;
        assert!((0.25..0.45).contains(&bent[0].unwrap()), "{bent:?}");

        let tube = form(Kind::Cylinder, 15.0, 0.0, false);
        let mut all = surface(&tube, [-15.0, 15.0], [0.0, 1.0], ROUGH);
        let even = fit(&all, 0.5, &ask(Kind::Cylinder, all[0].place())).unwrap().uneven;
        assert!(even[0].unwrap() < 0.1 && even[1].unwrap() < 0.05, "{even:?}");
        // Oval by 0.2 mm in the radius: 0.4 between the widest and the narrowest place.
        for d in &mut all {
            let q = minus(d.place(), tube.at);
            let (x, y) = (dot(q, u), dot(q, v));
            let by = 0.2 * (2.0 * y.atan2(x)).cos() / x.hypot(y);
            d.at = std::array::from_fn(|k| d.at[k] + ((u[k] * x + v[k] * y) * by) as f32);
        }
        let oval = fit(&all, 0.5, &ask(Kind::Cylinder, all[0].place())).unwrap();
        assert!((oval.uneven[1].unwrap() - 0.4).abs() < 0.06 && oval.uneven[0] >= oval.uneven[1] && (oval.form.radius - 15.0).abs() < 0.03, "{oval:?}");
    }

    /// A table top is never quite flat, and is no ball of many metres for that.
    #[test]
    fn a_bowed_table_is_no_ball() {
        let ball = form(Kind::Sphere, 2000.0, 0.0, false);
        let all: Vec<Dot> = surface(&form(Kind::Plane, 0.0, 0.0, false), [-60.0, 60.0], [-50.0, 50.0], ROUGH).into_iter().map(|d| {
            let q = minus(d.place(), ball.at);
            let sink = (dot(q, q) - dot(q, ball.way).powi(2)) / (2.0 * ball.radius);
            Dot { at: std::array::from_fn(|k| d.at[k] - (ball.way[k] * sink) as f32), ..d }
        }).collect();
        let found = fit(&all, 0.5, &ask(Kind::Sphere, all[all.len() / 2].place()));
        assert!(found.as_ref().is_err_and(|e| e.contains("flat") || e.contains("does not follow")), "{found:?}");
    }

    #[test]
    fn what_is_no_such_shape_is_refused() {
        let plane = form(Kind::Plane, 0.0, 0.0, false);
        let all = surface(&plane, [-20.0, 20.0], [-15.0, 15.0], ROUGH);
        for kind in [Kind::Cylinder, Kind::Sphere, Kind::Cone] {
            assert!(fit(&all, 0.5, &ask(kind, plane.at)).is_err(), "{kind:?} {:?}", fit(&all, 0.5, &ask(kind, plane.at)));
        }
        assert_eq!(fit(&all, 0.5, &ask(Kind::Plane, [500.0; 3])).unwrap_err(), TOO_LITTLE);
        assert_eq!(fit(&[], 0.5, &ask(Kind::Plane, [0.0; 3])).unwrap_err(), TOO_LITTLE);
    }

    #[test]
    fn stays_in_the_circle_when_it_is_not_to_grow() {
        let plane = form(Kind::Plane, 0.0, 0.0, false);
        let all = surface(&plane, [-20.0, 20.0], [-15.0, 15.0], ROUGH);
        let found = fit(&all, 0.5, &Ask { near: Some(6.0), grow: false, ..ask(Kind::Plane, plane.at) }).unwrap();
        // Four points for each mm².
        assert!((found.points as f64 / (4.0 * 36.0 * std::f64::consts::PI) - 1.0).abs() < 0.1 && found.size[0] <= 12.1, "{found:?}");
    }

    #[test]
    fn a_shape_told_as_json_keeps_its_numbers() {
        let tube = form(Kind::Cylinder, 12.5, 0.0, true);
        let all = surface(&tube, [-15.0, 15.0], [0.0, 1.0], ROUGH);
        let v = fit(&all, 0.5, &ask(Kind::Cylinder, all[0].place())).unwrap().json();
        assert!((v["diameter_mm"].as_f64().unwrap() - 25.0).abs() < 0.05 && v["seen_degrees"] == 360.0 && v["hollow"] == true, "{v}");
        assert!(v["give_or_take_mm"].as_f64().unwrap() >= SCANNER && v["points"].as_u64().unwrap() > 1000, "{v}");
    }

    /// Lays shapes through a copy of a real scan, named in `EINSTAR_SHAPES_SCAN`: the folder
    /// of a scan with a mesh. Tells what came out; there is no right answer to hold it against.
    #[test]
    #[ignore = "needs a copy of a real scan"]
    fn on_a_real_scan() {
        let dir = std::path::PathBuf::from(std::env::var("EINSTAR_SHAPES_SCAN").expect("EINSTAR_SHAPES_SCAN names the folder"));
        let made = crate::make::Made::load(&dir, Vec::new()).unwrap().expect("it has a mesh");
        let model = &made.model;
        let all = dots(model);
        println!("{} points every {} mm", all.len(), model.spacing);
        for kind in Kind::ALL {
            for i in 0..12 {
                let at = all[all.len() * (2 * i + 1) / 24].place();
                let began = std::time::Instant::now();
                let found = fit(&all, model.spacing, &ask(kind, at));
                let told = found.map_or_else(|e| e, |f| f.json().to_string());
                println!("{} at {:?} in {:.2} s: {told}", kind.name(), at.map(|v| v.round()), began.elapsed().as_secs_f64());
            }
        }
    }

    /// A block of 60 by 40 by 20 with a hole of 10 through it, a round post of 16 on top and
    /// edges rounded by 2, as rough as a scan.
    fn part(chance: &mut Chance) -> Vec<Dot> {
        let mut all: Vec<Dot> = Vec::new();
        let mut put = |p: Vec3, way: Vec3| all.push(Dot { at: std::array::from_fn(|k| (p[k] + chance.error(0.04)) as f32), facing: normalize(std::array::from_fn(|k| way[k] + chance.error(0.05))).map(|v| v as f32) });
        let steps = |from: f64, to: f64| { let n = ((to - from) / 0.5).round().max(1.0) as usize; (0..=n).map(move |i| from + (to - from) * i as f64 / n as f64) };
        let apart = |x: f64, y: f64, at: [f64; 2]| (x - at[0]).hypot(y - at[1]);
        for (x, y) in steps(2.0, 58.0).flat_map(|x| steps(2.0, 38.0).map(move |y| (x, y))) {
            if apart(x, y, [15.0, 20.0]) > 5.0 {
                put([x, y, 0.0], [0.0, 0.0, -1.0]);
                if apart(x, y, [42.0, 20.0]) > 8.0 {
                    put([x, y, 20.0], [0.0, 0.0, 1.0]);
                }
            }
        }
        for z in steps(2.0, 18.0) {
            for x in steps(2.0, 58.0) {
                put([x, 0.0, z], [0.0, -1.0, 0.0]);
                put([x, 40.0, z], [0.0, 1.0, 0.0]);
            }
            for y in steps(2.0, 38.0) {
                put([0.0, y, z], [-1.0, 0.0, 0.0]);
                put([60.0, y, z], [1.0, 0.0, 0.0]);
            }
        }
        // The long edges on top, each a quarter round.
        for (x, a) in steps(2.0, 58.0).flat_map(|x| (0..=6).map(move |a| (x, (f64::from(a) * 15.0).to_radians()))) {
            put([x, 2.0 - 2.0 * a.cos(), 18.0 + 2.0 * a.sin()], [0.0, -a.cos(), a.sin()]);
            put([x, 38.0 + 2.0 * a.cos(), 18.0 + 2.0 * a.sin()], [0.0, a.cos(), a.sin()]);
        }
        for (r, at, low, high, side, n) in [(5.0, [15.0, 20.0], 0.0, 20.0, -1.0, 63), (8.0, [42.0, 20.0], 20.0, 45.0, 1.0, 100)] {
            for (z, a) in steps(low, high).flat_map(|z| (0..n).map(move |k| (z, f64::from(k) / f64::from(n) * TAU))) {
                put([at[0] + r * a.cos(), at[1] + r * a.sin(), z], [side * a.cos(), side * a.sin(), 0.0]);
            }
        }
        all
    }

    #[test]
    fn faces_and_holes_are_found_by_themselves() {
        let all = part(&mut Chance(11));
        let found = propose(&all, 0.5, 20, &|| false);
        for f in &found {
            println!("{}", f.json());
        }
        let of = |kind: Kind| found.iter().filter(|f| f.form.kind == kind).collect::<Vec<_>>();
        let (flat, round) = (of(Kind::Plane), of(Kind::Cylinder));
        assert_eq!((flat.len(), round.len(), found.len()), (6, 2, 8));
        assert!(found[..6].iter().all(|f| f.form.kind == Kind::Plane) && flat[0].form.way[2].abs() > 0.999 && flat[1].form.way[2].abs() > 0.999);
        assert!(!round[0].form.hollow && (round[0].form.radius - 8.0).abs() < 0.05 && round[1].form.hollow && (round[1].form.radius - 5.0).abs() < 0.05);
        assert!((round[1].form.at[0] - 15.0).abs() < 0.05 && (round[1].form.at[1] - 20.0).abs() < 0.05);
        // The same again, but for the last digits: the threads add up in another order each time.
        let again = propose(&all, 0.5, 20, &|| false);
        assert!(again.len() == found.len() && again.iter().zip(&found).all(|(a, b)| a.form.kind == b.form.kind && a.points == b.points && length(minus(a.form.at, b.form.at)) < 1e-6 && (a.form.radius - b.form.radius).abs() < 1e-6), "{again:?}");
        // The holes do not fall behind the faces.
        let few = propose(&all, 0.5, 3, &|| false);
        assert!(few.len() == 3 && few.iter().filter(|f| f.form.kind == Kind::Cylinder).count() == 1, "{few:?}");
        assert!(propose(&all, 0.5, 20, &|| true).is_empty());
    }

    #[test]
    fn a_known_shape_does_not_become_its_neighbour() {
        let mut chance = Chance(21);
        // A wide post on a plate, and a short hole beside it, as the scan shows them.
        let up = [0.0, 0.0, 1.0];
        let post = Form { kind: Kind::Cylinder, at: [0.0, 0.0, 25.0], way: up, radius: 21.0, slope: 0.0, hollow: false };
        let hole = Form { at: [-35.0, 0.0, 4.5], radius: 6.45, hollow: true, ..post };
        let scan = |by: f64, with: bool, chance: &mut Chance| {
            let mut all = surface(&post, [-15.0, 15.0], [0.0, 1.0], 0.05);
            if with {
                all.extend(surface(&Form { at: [-35.0 + by, 0.0, 4.5], ..hole }, [-3.5, 3.5], [0.0, 1.0], 0.08));
            }
            for (x, y) in (-100..=60).flat_map(|i| (-60..=60).map(move |j| (f64::from(i) / 2.0, f64::from(j) / 2.0))) {
                if x.hypot(y) > 22.0 && (x + 35.0 - by).hypot(y) > 7.0 {
                    all.push(Dot { at: [x, y, 8.0 + chance.error(0.05)].map(|v| v as f32), facing: [0.0, 0.0, 1.0] });
                }
            }
            all
        };
        let first = scan(0.0, true, &mut chance);
        // The place nearest to the post, and only so much of it that it is the hole.
        let at = [-35.0 + 6.45, 0.0, 4.5];
        let was = fit(&first, 0.5, &Ask { near: Some(4.0), ..ask(Kind::Cylinder, at) }).unwrap();
        assert!(was.form.hollow && (was.form.radius - 6.45).abs() < 0.1, "{was:?}");
        // Moved a little by refining, it is the same hole.
        for by in [0.0, 0.6] {
            let now = again(&scan(by, true, &mut chance), 0.5, &ask(Kind::Cylinder, at), &was).unwrap();
            assert!(now.form.hollow && (now.form.radius - 6.45).abs() < 0.1 && beside_axis([-35.0 + by, 0.0, 0.0], &now.form) < 0.3, "{now:?}");
        }
        // Gone, it is told so, kept in the file as what it was, and found when it is there again.
        let without = scan(0.0, false, &mut chance);
        assert!(again(&without, 0.5, &ask(Kind::Cylinder, at), &was).is_err());
        let model = |version| crate::parts::Model::finished(crate::mesh::Mesh { corners: Vec::new(), triangles: Vec::new() }, 0.5, crate::track::Pose::default(), version);
        let mut kept = crate::inspect::Kept::default();
        kept.add(&model(1), &first, Ask { near: Some(4.0), ..ask(Kind::Cylinder, at) }, None).unwrap();
        let sizes = |kept: &crate::inspect::Kept| kept.shapes[0].found.as_ref().map(|f| f.form.radius).ok();
        kept.again(&model(2), &without);
        assert_eq!(sizes(&kept), None);
        let dir = std::env::temp_dir().join(format!("einstar-known-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        kept.save(&dir).unwrap();
        let mut kept = crate::inspect::Kept::load(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        // A post where the hole was is still not the hole.
        kept.again(&model(3), &surface(&Form { hollow: false, ..hole }, [-3.5, 3.5], [0.0, 1.0], 0.05));
        assert_eq!(sizes(&kept), None);
        kept.again(&model(4), &first);
        assert!(sizes(&kept).is_some_and(|r| (r - 6.45).abs() < 0.1));
    }

    #[test]
    fn a_face_that_is_gone_does_not_become_the_next_one() {
        // A table, and a sheet of 3 mm on it with its edge at x = 0. Pressed was the table, near that edge.
        let scan = |table: Option<(f64, f64)>, sheet: f64| {
            let mut chance = Chance(31);
            let mut all: Vec<Dot> = Vec::new();
            for (x, y) in (-100..=100).flat_map(|i| (-50..=50).map(move |j| (f64::from(i) / 2.0, f64::from(j) / 2.0))) {
                let z = match table { _ if x >= 0.0 => sheet, Some((z, until)) if x <= until => z, _ => continue };
                all.push(Dot { at: [x, y, z + chance.error(0.05)].map(|v| v as f32), facing: normalize([chance.error(0.05), chance.error(0.05), 1.0]).map(|v| v as f32) });
            }
            all
        };
        let pressed = || ask(Kind::Plane, [-3.0, 0.0, 0.0]);
        let was = fit(&scan(Some((0.0, -0.5)), 3.0), 0.5, &pressed()).unwrap();
        assert!(was.form.at[2].abs() < 0.05 && was.form.at[0] < -20.0, "{was:?}");
        // Hidden, it is gone, also where the sheet is thinner or the step goes down.
        for sheet in [3.0, 2.0, -2.0, 4.5] {
            let now = again(&scan(None, sheet), 0.5, &pressed(), &was);
            assert!(now.is_err(), "{sheet}: {now:?}");
        }
        // Moved a little, or only a part of it left, it is the same face.
        for (z, until) in [(0.0, -0.5), (0.8, -0.5), (-0.8, -0.5), (0.0, -35.0)] {
            let from = Ask { at: vec![[if until < -30.0 { -36.0 } else { -3.0 }, 0.0, 0.0]], ..pressed() };
            let now = again(&scan(Some((z, until)), 3.0), 0.5, &from, &was).unwrap();
            assert!((now.form.at[2] - z).abs() < 0.05 && now.form.at[0] < -20.0, "{z} {until}: {now:?}");
        }
    }

    #[test]
    fn a_hole_that_is_gone_does_not_become_its_counterbore() {
        let hole = Form { kind: Kind::Cylinder, at: [0.0, 0.0, -5.0], way: [0.0, 0.0, 1.0], radius: 5.0, slope: 0.0, hollow: true };
        // Half the width of the hole and of the larger one above it, or beside it.
        for (small, large, aside) in [(5.0, 6.0, 0.0), (5.0, 5.8, 0.0), (1.7, 3.0, 0.0), (12.0, 13.0, 0.0), (1.7, 1.7, 5.0)] {
            let hole = Form { radius: small, ..hole };
            let with = |by: f64| surface(&Form { at: [by, 0.0, -5.0], ..hole }, [-4.5, 4.5], [0.0, 1.0], 0.05);
            let bore = surface(&Form { at: [aside, 0.0, 3.0], radius: large, ..hole }, [-2.5, 2.5], [0.0, 1.0], 0.05);
            let both = |by: f64| [with(by), bore.clone()].concat();
            let pressed = || ask(Kind::Cylinder, [small, 0.0, -2.0]);
            let was = fit(&both(0.0), 0.5, &Ask { near: Some(3.0), ..pressed() }).unwrap();
            assert!((was.form.radius - small).abs() < 0.1 && beside_axis([0.0; 3], &was.form) < 0.2, "{small}: {was:?}");
            let now = again(&bore, 0.5, &pressed(), &was);
            assert!(now.is_err(), "{small} became {now:?}");
            // While it is there it stays what it was.
            for by in [0.0, 0.1 * small.min(5.0)] {
                let now = again(&both(by), 0.5, &pressed(), &was).unwrap();
                assert!((now.form.radius - small).abs() < 0.1 && beside_axis([by, 0.0, 0.0], &now.form) < 0.2, "{small}: {now:?}");
            }
        }
    }

    #[test]
    fn a_shape_lost_before_it_was_remembered_stays_lost() {
        let all = part(&mut Chance(11));
        let model = |version| crate::parts::Model::finished(crate::mesh::Mesh { corners: Vec::new(), triangles: Vec::new() }, 0.5, crate::track::Pose::default(), version);
        let mut kept = crate::inspect::Kept::default();
        kept.add(&model(1), &all, ask(Kind::Plane, [30.0, 10.0, 20.0]), None).unwrap();
        kept.again(&model(2), &[]);
        let dir = std::env::temp_dir().join(format!("einstar-lost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        kept.save(&dir).unwrap();
        // As 0.6.16 and older wrote it.
        let file = dir.join("inspection.json");
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert!(v["shapes"][0]["was"].is_object());
        v["shapes"][0].as_object_mut().unwrap().remove("was");
        std::fs::write(&file, v.to_string()).unwrap();
        let mut old = crate::inspect::Kept::load(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        old.again(&model(3), &all);
        assert!(old.shapes[0].found.as_ref().is_err_and(|why| why.contains("lay it again")), "{:?}", old.shapes[0].found);
        // The same one laid now is found again, and one that is remembered comes back.
        old.add(&model(3), &all, ask(Kind::Plane, [30.0, 10.0, 20.0]), None).unwrap();
        old.again(&model(4), &all);
        kept.again(&model(4), &all);
        assert!(old.shapes[0].found.is_err() && old.shapes[1].found.is_ok() && kept.shapes[0].found.is_ok());
    }

    #[test]
    fn a_shape_is_measured_again_as_it_was_found() {
        let all = part(&mut Chance(11));
        let found = propose(&all, 0.5, 20, &|| false);
        // From any place on it, as the one that is kept may be next to something else.
        for f in &found {
            let on_it: Vec<&Dot> = all.iter().filter(|d| on(&f.form, d, f.scatter)).collect();
            for d in on_it.iter().step_by(on_it.len() / 5) {
                let now = again(&all, 0.5, &ask(f.form.kind, d.place()), f).unwrap();
                assert!(now.points.abs_diff(f.points) * 20 < f.points && between(now.form.way, f.form.way) < 0.2 && (now.form.radius - f.form.radius).abs() < 0.05, "{f:?} became {now:?}");
            }
        }
    }

    #[test]
    fn a_bent_sheet_is_one_face() {
        // 200 x 140 mm, and the middle 2.5 mm higher than two of its ends.
        let mut chance = Chance(9);
        let round = 2000.0_f64;
        let sheet: Vec<Dot> = (0..=400).flat_map(|i| (0..=280).map(move |j| (f64::from(i) / 2.0 - 100.0, f64::from(j) / 2.0 - 70.0))).map(|(x, y)| {
            let z = (round * round - x * x).sqrt() - round;
            Dot { at: [x, y, z + chance.error(0.05)].map(|v| v as f32), facing: normalize([x / round + chance.error(0.05), chance.error(0.05), 1.0]).map(|v| v as f32) }
        }).collect();
        let found = seek(&sheet, 0.5, 20, &|| false);
        assert_eq!(found.len(), 1, "{found:?}");
        let (f, within) = &found[0];
        assert!(f.form.kind == Kind::Plane && f.form.way[2] > 0.9999 && f.size[0] > 195.0 && f.size[1] > 135.0, "{f:?}");
        // How uneven it is, is told, and it can be found again as it was.
        assert!(f.uneven[0].is_some_and(|mm| (1.9..=2.7).contains(&mm)) && *within == Some(2.0), "{f:?}");
    }

    #[test]
    fn nothing_is_proposed_where_nothing_is_sure() {
        let mut chance = Chance(5);
        // A ball, a bowed shell, and hardly anything.
        let ball = surface(&form(Kind::Sphere, 20.0, 0.0, false), [-20.0, 20.0], [0.0, 1.0], 0.04);
        let found = propose(&ball, 0.5, 20, &|| false);
        assert!(found.is_empty(), "{found:?}");
        let waves: Vec<Dot> = (0..120).flat_map(|i| (0..120).map(move |j| (f64::from(i) / 2.0, f64::from(j) / 2.0))).map(|(x, y)| {
            let (z, dx, dy) = (3.0 * (x / 8.0).sin() * (y / 9.0).cos(), 3.0 / 8.0 * (x / 8.0).cos() * (y / 9.0).cos(), -3.0 / 9.0 * (x / 8.0).sin() * (y / 9.0).sin());
            Dot { at: [x, y, z + chance.error(0.04)].map(|v| v as f32), facing: normalize([-dx, -dy, 1.0]).map(|v| v as f32) }
        }).collect();
        let found = propose(&waves, 0.5, 20, &|| false);
        assert!(found.is_empty(), "{found:?}");
        // Strips of a wide drum are no flat faces, nor is a piece of a wider one.
        let wide = surface(&form(Kind::Cylinder, 500.0, 0.0, false), [-40.0, 40.0], [0.0, 0.1], 0.04);
        let found = propose(&wide, 0.5, 20, &|| false);
        assert!(found.iter().all(|f| f.form.kind != Kind::Plane), "{found:?}");
        let drum = surface(&form(Kind::Cylinder, 120.0, 0.0, false), [-25.0, 25.0], [0.0, 1.0], 0.04);
        let found = propose(&drum, 0.5, 20, &|| false);
        assert!(found.iter().all(|f| f.form.kind == Kind::Cylinder && (f.form.radius - 120.0).abs() < 0.2), "{found:?}");
        // A thin rod is found, but not one that is bent by a millimetre.
        let rod = form(Kind::Cylinder, 2.3, 0.0, false);
        let straight = surface(&rod, [-8.0, 8.0], [0.0, 1.0], 0.04);
        let found = propose(&straight, 0.5, 20, &|| false);
        assert!(found.len() == 1 && (found[0].form.radius - 2.3).abs() < 0.03, "{found:?}");
        let side = beside(rod.way)[0];
        let bent: Vec<Dot> = straight.iter().map(|d| {
            let along = dot(minus(d.place(), rod.at), rod.way);
            Dot { at: std::array::from_fn(|k| d.at[k] + (side[k] * 0.015 * along * along) as f32), ..*d }
        }).collect();
        let found = propose(&bent, 0.5, 20, &|| false);
        assert!(found.is_empty(), "{found:?}");
        assert!(propose(&waves[..20], 0.5, 20, &|| false).is_empty() && propose(&[], 0.5, 20, &|| false).is_empty());
    }

    #[test]
    #[ignore = "needs a copy of a real scan"]
    fn by_themselves_on_a_real_scan() {
        let dir = std::path::PathBuf::from(std::env::var("EINSTAR_SHAPES_SCAN").expect("EINSTAR_SHAPES_SCAN names the folder"));
        let made = crate::make::Made::load(&dir, Vec::new()).unwrap().expect("it has a mesh");
        let (all, began) = (dots(&made.model), std::time::Instant::now());
        let found = propose(&all, made.model.spacing, 20, &|| false);
        println!("{} points, {} shapes in {:.2} s", all.len(), found.len(), began.elapsed().as_secs_f64());
        found.iter().for_each(|f| println!("{}", f.json()));
    }
}
