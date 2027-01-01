//! The body that can stand at the corner of the 3D view in place of the axes: a cube, or a scan
//! made so coarse that it fits into the settings. It is drawn by the processor into a small
//! picture that knows which side each of its dots shows, so that a side can be pressed.

use std::collections::{BTreeMap, HashMap, HashSet};

use egui::Color32;

use crate::camera::{add, cross, dot, length, place, turn, unit, Axes, V3};
use crate::Mesh;

/// How many triangles a scan may keep. More could not be told apart at this size.
const MOST: usize = 6000;
/// A flatter or thinner one could hardly be seen from its edge. The same as in SolidCraft.
const THINNEST: f64 = 0.2;
/// Dots of the picture that make one on the screen, along each side.
const FINE: usize = 2;
/// The picture is never larger than this.
const LARGEST: usize = 512;
/// How directions are told apart: those to the sides, edges and corners of a cube.
const SIDES: usize = 27;

pub struct Body {
    /// Its middle is at zero and its farthest corner at a distance of 1.
    points: Vec<V3>,
    normals: Vec<V3>,
    colors: Vec<[u8; 3]>,
    triangles: Vec<[u16; 3]>,
    /// Which side each triangle belongs to, and where that looks.
    side: Vec<u8>,
    pub sides: Vec<V3>,
    /// As the settings keep it; empty for the cube.
    kept: String,
}

impl PartialEq for Body {
    fn eq(&self, other: &Self) -> bool {
        self.kept == other.kept
    }
}

impl std::fmt::Debug for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Body of {} triangles", self.triangles.len())
    }
}

impl Body {
    pub fn cube() -> Self {
        let r = 1.0 / 3f64.sqrt();
        let mut b = Body { points: vec![], normals: vec![], colors: vec![], triangles: vec![], side: vec![], sides: vec![], kept: String::new() };
        for k in 0..3 {
            for sign in [1.0, -1.0] {
                let axis = |k: usize, v: f64| std::array::from_fn(|i| if i == k % 3 { v } else { 0.0 });
                let (out, u, v): (V3, V3, V3) = (axis(k, sign), axis(k + 1, sign), axis(k + 2, 1.0));
                let first = b.points.len() as u16;
                for (x, y) in [(-r, -r), (r, -r), (r, r), (-r, r)] {
                    b.points.push(add(add(out.map(|c| c * r), u, x), v, y));
                    b.normals.push(out);
                    b.colors.push([200; 3]);
                }
                b.triangles.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
                b.side.extend([b.sides.len() as u8; 2]);
                b.sides.push(out);
            }
        }
        b
    }

    /// The cube's edges that can be seen: their ends, and the sides they are between.
    pub fn edges(&self, axes: &Axes) -> Vec<([V3; 2], [usize; 2])> {
        if !self.kept.is_empty() {
            return Vec::new();
        }
        let r = 1.0 / 3f64.sqrt();
        let mut all = Vec::new();
        for a in 0..6 {
            for b in a + 1..6 {
                let (p, q) = (self.sides[a], self.sides[b]);
                if dot(p, q) == 0.0 && dot(p, axes.back).max(dot(q, axes.back)) > 1e-6 {
                    let (middle, along) = (add(p, q, 1.0).map(|v| v * r), cross(p, q));
                    all.push(([add(middle, along, -r), add(middle, along, r)], [a, b]));
                }
            }
        }
        all
    }

    pub fn is_cube(&self) -> bool {
        self.kept.is_empty()
    }

    /// A scan as it is now. The error says why it cannot be used.
    pub fn of_scan(mesh: &dyn Mesh) -> Result<Self, String> {
        if mesh.cloud() {
            return Err("Points have no sides to press. Make the mesh first, then use it in the corner".into());
        }
        let (step, level) = (mesh.spacing() / 32.0, mesh.level());
        // Crumbs far from the scan would make it tiny.
        let most = mesh.bounds().map(|[a, b]| {
            let more = length(add(b, a, -1.0)) * 0.05;
            [a.map(|v| v - more), b.map(|v| v + more)]
        });
        let mut corners: Vec<(V3, V3, [f32; 3])> = Vec::new();
        let mut triangles: Vec<[u32; 3]> = Vec::new();
        for piece in mesh.since(0) {
            let Some(coarse) = piece.triangles.iter().rev().find(|t| !t.is_empty()) else { continue };
            let mut number = HashMap::new();
            for t in *coarse {
                let of = t.map(|i| {
                    *number.entry(i).or_insert_with(|| {
                        corners.push(unpacked(&piece.corners[usize::from(i)], step, &level));
                        corners.len() as u32 - 1
                    })
                });
                triangles.push(of);
            }
        }
        let inside = |p: V3| most.is_none_or(|[a, b]| (0..3).all(|k| (a[k]..=b[k]).contains(&p[k])));
        triangles.retain(|t| t.iter().all(|i| inside(corners[*i as usize].0)));
        main_part(&corners, &mut triangles);
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in triangles.iter().flatten().map(|i| corners[*i as usize].0) {
            (low, high) = (std::array::from_fn(|k| low[k].min(p[k])), std::array::from_fn(|k| high[k].max(p[k])));
        }
        let size = add(high, low, -1.0);
        let longest = size.iter().copied().fold(0.0, f64::max);
        if triangles.is_empty() || !(longest > 0.0) {
            return Err("There is no model to use in the corner yet".into());
        }
        if size.iter().any(|s| *s < longest * THINNEST) {
            return Err("This scan is too flat or too thin to be used in the corner: its thinnest side must be at least a fifth of its longest".into());
        }
        // Coarser and coarser, until there are few enough.
        let mut cells = 56.0;
        loop {
            let made = gathered(&corners, &triangles, low, longest / cells);
            if made.1.len() <= MOST || cells < 4.0 {
                let bytes = packed(&made.0, &made.1, low, longest);
                return Self::unpack(&bytes).ok_or_else(|| "This scan cannot be used in the corner".into());
            }
            cells *= 0.85;
        }
    }

    /// From the settings; None if it makes no sense.
    pub fn read(text: &str) -> Option<Self> {
        Self::unpack(&from_text(text)?)
    }

    pub fn written(&self) -> &str {
        &self.kept
    }

    fn unpack(bytes: &[u8]) -> Option<Self> {
        let count = |at: usize| Some(usize::from(u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?])));
        let (corners, triangles) = (count(0)?, count(2)?);
        // The text goes in threes, so there may be up to two more.
        let needed = 4 + 6 * (corners + triangles);
        if corners < 4 || !(4..=MOST).contains(&triangles) || !(needed..needed + 3).contains(&bytes.len()) {
            return None;
        }
        let (first, rest) = bytes[4..needed].split_at(6 * corners);
        let mut points: Vec<V3> = first.chunks_exact(6).map(|c| [0, 1, 2].map(|k| f64::from(c[k]))).collect();
        let colors = first.chunks_exact(6).map(|c| [c[3], c[4], c[5]]).collect();
        let triangles: Vec<[u16; 3]> = rest.chunks_exact(6).map(|c| [0, 2, 4].map(|k| u16::from_le_bytes([c[k], c[k + 1]]))).collect();
        if triangles.iter().flatten().any(|i| usize::from(*i) >= corners) {
            return None;
        }
        let range = [0, 1, 2].map(|k| points.iter().fold((f64::INFINITY, 0.0), |(a, b): (f64, f64), p| (a.min(p[k]), b.max(p[k]))));
        let (middle, radius) = (range.map(|(a, b)| (a + b) / 2.0), length(range.map(|(a, b)| b - a)) / 2.0);
        if !(radius > 0.0) {
            return None;
        }
        points.iter_mut().for_each(|p| *p = add(*p, middle, -1.0).map(|v| v / radius));
        let mut normals = vec![[0.0; 3]; corners];
        let mut groups: BTreeMap<usize, V3> = BTreeMap::new();
        let facing: Vec<V3> = triangles.iter().map(|t| flat(t.map(|i| points[usize::from(i)]))).collect();
        for (t, n) in triangles.iter().zip(&facing) {
            for i in t {
                normals[usize::from(*i)] = add(normals[usize::from(*i)], *n, 1.0);
            }
            let sum = groups.entry(toward(*n)).or_default();
            *sum = add(*sum, *n, 1.0);
        }
        let number: Vec<usize> = groups.keys().copied().collect();
        let side = facing.iter().map(|n| number.binary_search(&toward(*n)).unwrap_or(0) as u8).collect();
        Some(Body { points, normals: normals.into_iter().map(unit).collect(), colors, triangles, side, sides: groups.into_values().map(unit).collect(), kept: to_text(&bytes[..needed]) })
    }

    /// As seen along these axes, filling a square of so many dots.
    pub fn drawn(&self, axes: &Axes, dots: usize) -> Drawn {
        let dots = dots.clamp(1, LARGEST);
        let across = dots * FINE;
        let mut out = Drawn { dots, across, depth: vec![f32::NEG_INFINITY; across * across], shown: vec![u16::MAX; across * across], shade: vec![0.0; across * across] };
        let half = across as f64 / 2.0;
        let scale = half - 1.0;
        let seen: Vec<[f32; 4]> = self
            .points
            .iter()
            .zip(&self.normals)
            .map(|(p, n)| {
                let light = dot(*n, axes.back);
                // The side turned away, as through a hole in a scan, is darker.
                let light = if light >= 0.0 { 0.66 + 0.34 * light } else { 0.5 };
                [half + dot(*p, axes.right) * scale, half - dot(*p, axes.up) * scale, dot(*p, axes.back), light].map(|v| v as f32)
            })
            .collect();
        for (number, t) in self.triangles.iter().enumerate() {
            let [a, b, c] = t.map(|i| seen[usize::from(i)]);
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if !area.is_finite() || area.abs() < 1e-6 {
                continue;
            }
            let range = |k: usize| {
                let (low, high) = (a[k].min(b[k]).min(c[k]), a[k].max(b[k]).max(c[k]));
                (low.max(0.0) as usize)..(high.max(0.0).ceil() as usize).min(across)
            };
            let share = |p: [f32; 4], q: [f32; 4], x: f32, y: f32| ((q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])) / area;
            for row in range(1) {
                for column in range(0) {
                    let (x, y) = (column as f32 + 0.5, row as f32 + 0.5);
                    let w = [share(b, c, x, y), share(c, a, x, y), share(a, b, x, y)];
                    if w.iter().any(|w| *w < 0.0) {
                        continue;
                    }
                    let mix = |k: usize| w[0] * a[k] + w[1] * b[k] + w[2] * c[k];
                    let at = row * across + column;
                    if mix(2) > out.depth[at] {
                        (out.depth[at], out.shown[at], out.shade[at]) = (mix(2), number as u16, mix(3));
                    }
                }
            }
        }
        out
    }

    /// The side at a place of the picture, from 0 to 1 across and down.
    pub fn side_at(&self, drawn: &Drawn, x: f32, y: f32) -> Option<usize> {
        if !((0.0..1.0).contains(&x) && (0.0..1.0).contains(&y)) {
            return None;
        }
        let at = |v: f32| (v * drawn.across as f32) as usize;
        self.side.get(usize::from(*drawn.shown.get(at(y) * drawn.across + at(x))?)).map(|s| usize::from(*s))
    }

    /// The picture in colours: of the faces, of the side under the pointer, and behind everything,
    /// into which it fades by `faint`. `own` are the colours of the scan.
    pub fn painted(&self, drawn: &Drawn, paint: &Paint) -> egui::ColorImage {
        let color = |triangle: u16, shade: f32| {
            let t = self.triangles[usize::from(triangle)];
            let lit = paint.lit == self.side.get(usize::from(triangle)).map(|s| usize::from(*s));
            let base = if paint.own {
                let of = t.map(|i| self.colors[usize::from(i)]);
                let mean = [0, 1, 2].map(|k| of.iter().map(|c| f32::from(c[k])).sum::<f32>() / 3.0);
                if lit { mean.map(|v| v * 0.8 + 51.0) } else { mean }
            } else {
                let c = if lit { paint.hover } else { paint.face };
                [c.r(), c.g(), c.b()].map(f32::from)
            };
            let behind = [paint.behind.r(), paint.behind.g(), paint.behind.b()].map(f32::from);
            let faint = if paint.own { paint.faint } else { 0.0 };
            std::array::from_fn::<f32, 3, _>(|k| (base[k] * shade) * (1.0 - faint) + behind[k] * faint)
        };
        let mut pixels = Vec::with_capacity(drawn.dots * drawn.dots);
        for y in 0..drawn.dots {
            for x in 0..drawn.dots {
                let mut sum = [0.0f32; 4];
                for k in 0..FINE * FINE {
                    let at = (y * FINE + k / FINE) * drawn.across + x * FINE + k % FINE;
                    if drawn.shown[at] != u16::MAX {
                        let [r, g, b] = color(drawn.shown[at], drawn.shade[at]);
                        sum = [sum[0] + r, sum[1] + g, sum[2] + b, sum[3] + 255.0];
                    }
                }
                let [r, g, b, a] = sum.map(|v| (v / (FINE * FINE) as f32) as u8);
                pixels.push(Color32::from_rgba_premultiplied(r, g, b, a));
            }
        }
        egui::ColorImage::new([drawn.dots; 2], pixels)
    }
}

/// What the body's picture shows, dot by dot.
pub struct Drawn {
    pub dots: usize,
    across: usize,
    depth: Vec<f32>,
    /// The number of the triangle; the highest number for none.
    shown: Vec<u16>,
    shade: Vec<f32>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Paint {
    pub face: Color32,
    pub hover: Color32,
    pub behind: Color32,
    pub own: bool,
    pub faint: f32,
    /// The side under the pointer.
    pub lit: Option<usize>,
}

/// A triangle's direction, as long as twice its area.
fn flat([a, b, c]: [V3; 3]) -> V3 {
    cross(add(b, a, -1.0), add(c, a, -1.0))
}

/// Which of the sides, edges and corners of a cube a direction goes to.
fn toward(n: V3) -> usize {
    unit(n).iter().fold(0, |all, v| all * 3 + if *v > 0.38 { 2 } else if *v < -0.38 { 0 } else { 1 }).min(SIDES - 1)
}

/// A corner as the program packs it: place and direction in the levelled space, and its colour.
fn unpacked(c: &[u32; 4], step: f64, level: &[f64; 16]) -> (V3, V3, [f32; 3]) {
    let high = |shift: u32| (c[3] >> shift & 0xff) << 16;
    let at = [c[0] & 0xffff | high(8), c[0] >> 16 | high(16), c[1] & 0xffff | high(24)].map(|v| f64::from(v) * step);
    let [x, y] = [16, 24].map(|shift| f64::from(c[1] >> shift & 0xff) / 255.0 * 2.0 - 1.0);
    let z = 1.0 - x.abs() - y.abs();
    let n = if z < 0.0 { [(1.0 - y.abs()) * if x < 0.0 { -1.0 } else { 1.0 }, (1.0 - x.abs()) * if y < 0.0 { -1.0 } else { 1.0 }, z] } else { [x, y, z] };
    (place(level, at), turn(level, unit(n)), [0, 8, 16].map(|shift| (c[2] >> shift & 0xff) as f32))
}

type Corner = (V3, [f32; 3]);

/// All corners in a cell become one in their middle; what is left of the triangles looks outwards.
fn gathered(corners: &[(V3, V3, [f32; 3])], triangles: &[[u32; 3]], low: V3, cell: f64) -> (Vec<Corner>, Vec<[u16; 3]>) {
    let mut cells: HashMap<[i32; 3], u32> = HashMap::new();
    let mut sums: Vec<(V3, [f32; 3], f64)> = Vec::new();
    let mut goes: Vec<Option<u32>> = vec![None; corners.len()];
    let mut made = Vec::new();
    let mut known = HashSet::new();
    for t in triangles {
        let to = t.map(|i| {
            *goes[i as usize].get_or_insert_with(|| {
                let (p, _, color) = corners[i as usize];
                let number = *cells.entry(std::array::from_fn(|k| ((p[k] - low[k]) / cell) as i32)).or_insert_with(|| {
                    sums.push(([0.0; 3], [0.0; 3], 0.0));
                    sums.len() as u32 - 1
                });
                let sum = &mut sums[number as usize];
                *sum = (add(sum.0, p, 1.0), std::array::from_fn(|k| sum.1[k] + color[k]), sum.2 + 1.0);
                number
            })
        });
        let mut sorted = to;
        sorted.sort_unstable();
        if sorted[0] != sorted[1] && sorted[1] != sorted[2] && known.insert(sorted) {
            made.push((to, t));
        }
        // Far too many already; the next try is coarser.
        if made.len() > 4 * MOST {
            break;
        }
    }
    let points: Vec<Corner> = sums.iter().map(|(p, c, n)| (p.map(|v| v / n), c.map(|v| v / *n as f32))).collect();
    let triangles = made
        .into_iter()
        .map(|(to, t)| {
            let outwards = t.iter().fold([0.0; 3], |sum, i| add(sum, corners[*i as usize].1, 1.0));
            let [a, b, c] = to.map(|i| i as u16);
            if dot(flat(to.map(|i| points[i as usize].0)), outwards) < 0.0 { [a, c, b] } else { [a, b, c] }
        })
        .collect();
    (points, triangles)
}

/// A byte for each of x, y, z, red, green and blue, and two for each corner of a triangle.
fn packed(points: &[Corner], triangles: &[[u16; 3]], low: V3, longest: f64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(4 + 6 * (points.len() + triangles.len()));
    bytes.extend((points.len() as u16).to_le_bytes());
    bytes.extend((triangles.len() as u16).to_le_bytes());
    for (p, color) in points {
        bytes.extend([0, 1, 2].map(|k| ((p[k] - low[k]) / longest * 255.0).round().clamp(0.0, 255.0) as u8));
        // As bright as the 3D view shows them: the pictures hold the light they were taken in.
        bytes.extend(color.map(|c| (c * 1.43).clamp(0.0, 255.0) as u8));
    }
    bytes.extend(triangles.iter().flatten().flat_map(|i| i.to_le_bytes()));
    bytes
}

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Leaves what lies together: loose bits away from the rest would make the body tiny. Bits closer to
/// each other than about a thirtieth of everything count as together, as the keys of a keyboard do.
fn main_part(corners: &[(V3, V3, [f32; 3])], triangles: &mut Vec<[u32; 3]>) {
    let middle = |t: &[u32; 3]| t.iter().fold([0.0; 3], |sum, i| add(sum, corners[*i as usize].0, 1.0 / 3.0));
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for m in triangles.iter().map(middle) {
        (low, high) = (std::array::from_fn(|k| low[k].min(m[k])), std::array::from_fn(|k| high[k].max(m[k])));
    }
    let cell = add(high, low, -1.0).iter().copied().fold(0.0, f64::max) / 30.0;
    if !(cell > 0.0 && cell.is_finite()) {
        return;
    }
    let cell_of = |t: &[u32; 3]| add(middle(t), low, -1.0).map(|v| (v / cell) as i32);
    let mut filled: HashMap<[i32; 3], usize> = HashMap::new();
    for t in triangles.iter() {
        *filled.entry(cell_of(t)).or_default() += 1;
    }
    let mut part: HashMap<[i32; 3], usize> = HashMap::new();
    let mut sizes = Vec::new();
    for start in filled.keys() {
        if part.contains_key(start) {
            continue;
        }
        let (mut open, mut size) = (vec![*start], 0);
        part.insert(*start, sizes.len());
        while let Some(at) = open.pop() {
            size += filled[&at];
            for k in 0..27 {
                let next = [at[0] + k % 3 - 1, at[1] + k / 3 % 3 - 1, at[2] + k / 9 - 1];
                if filled.contains_key(&next) && !part.contains_key(&next) {
                    part.insert(next, sizes.len());
                    open.push(next);
                }
            }
        }
        sizes.push(size);
    }
    // A second large part belongs to it, too.
    let most = sizes.iter().copied().max().unwrap_or(0);
    triangles.retain(|t| sizes[part[&cell_of(t)]] * 5 >= most);
}

/// Four letters for three bytes; what is missing at the end is zero.
fn to_text(bytes: &[u8]) -> String {
    let four = |b: &[u8]| {
        let all = (0..3).fold(0u32, |all, k| all << 8 | u32::from(b.get(k).copied().unwrap_or(0)));
        [18, 12, 6, 0].map(|shift| char::from(LETTERS[(all >> shift & 63) as usize]))
    };
    bytes.chunks(3).flat_map(four).collect()
}

fn from_text(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    for four in text.as_bytes().chunks_exact(4) {
        let mut all = 0u32;
        for letter in four {
            all = all << 6 | LETTERS.iter().position(|l| l == letter)? as u32;
        }
        out.extend([16, 8, 0].map(|shift| (all >> shift) as u8));
    }
    Some(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::camera::Camera;
    use crate::Piece;

    /// A ball of 40 mm radius, squeezed along z, with a corner every few degrees.
    pub struct Ball {
        pub cloud: bool,
        corners: Vec<[u32; 4]>,
        triangles: Vec<[u16; 3]>,
    }

    impl Ball {
        pub fn new(squeeze: f64) -> Self {
            const N: usize = 120;
            let mut b = Ball { cloud: false, corners: vec![], triangles: vec![] };
            for i in 0..=N {
                for j in 0..=N {
                    let (a, c) = (i as f64 / N as f64 * std::f64::consts::PI, j as f64 / N as f64 * std::f64::consts::TAU);
                    let n = [a.sin() * c.cos(), a.sin() * c.sin(), a.cos()];
                    let at = [0, 1, 2].map(|k| ((n[k] * [1.0, 1.0, squeeze][k] + 1.0) * 40.0 * 32.0) as u32);
                    let s = n.iter().map(|v| v.abs()).sum::<f64>();
                    let (mut x, mut y) = (n[0] / s, n[1] / s);
                    if n[2] < 0.0 {
                        (x, y) = ((1.0 - y.abs()) * x.signum(), (1.0 - x.abs()) * y.signum());
                    }
                    let way = [x, y].map(|v| ((v + 1.0) / 2.0 * 255.0).round() as u32);
                    b.corners.push([at[0] | at[1] << 16, at[2] | way[0] << 16 | way[1] << 24, 0x204060, 40]);
                }
            }
            let row = N as u16 + 1;
            for k in (0..N as u16 * row).filter(|k| k % row < N as u16) {
                // Half of them the wrong way round, which must not matter.
                b.triangles.extend([[k, k + row, k + 1], [k + 1, k + row, k + row + 1]].map(|t| if k % 2 == 0 { t } else { [t[0], t[2], t[1]] }));
            }
            b
        }
    }

    impl Mesh for Ball {
        fn version(&self) -> u64 {
            1
        }
        fn epoch(&self) -> u64 {
            1
        }
        fn spacing(&self) -> f64 {
            1.0
        }
        fn level(&self) -> [f64; 16] {
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -40.0, -40.0, -40.0, 1.0]
        }
        fn bounds(&self) -> Option<[V3; 2]> {
            None
        }
        fn cloud(&self) -> bool {
            self.cloud
        }
        fn since(&self, _stamp: u64) -> Vec<Piece<'_>> {
            vec![Piece { key: 1, stamp: 1, span: [[0; 3], [90; 3]], corners: &self.corners, triangles: [&self.triangles, &[], &[]], points: [0; 3] }]
        }
    }

    #[test]
    fn the_cube_shows_the_sides_that_face_the_eye() {
        let cube = Body::cube();
        for (yaw, pitch) in [(0.0, 0.0), (1.0, 0.7), (-2.0, -0.4), (0.3, 1.5)] {
            let axes = Camera { yaw, pitch, ..Camera::new() }.axes();
            let drawn = cube.drawn(&axes, 60);
            let seen: HashSet<usize> = (0..3600).filter_map(|i| cube.side_at(&drawn, (i % 60) as f32 / 60.0, (i / 60) as f32 / 60.0)).collect();
            for s in &seen {
                assert!(dot(cube.sides[*s], axes.back) > 0.0, "{yaw} {pitch}: {s}");
            }
            // Those that are seen all but edge-on may be too thin for these few places.
            for (s, _) in cube.sides.iter().enumerate().filter(|(_, side)| dot(**side, axes.back) > 0.1) {
                assert!(seen.contains(&s), "{yaw} {pitch}: {s}");
            }
        }
        let axes = Camera::new().axes();
        assert_eq!(cube.edges(&axes).len(), 9, "three of the twelve edges are behind it");
        assert_eq!(cube.side_at(&cube.drawn(&axes, 60), 0.0, 0.0), None);
        for hostile in [0, 1, usize::MAX] {
            let d = cube.drawn(&axes, hostile);
            cube.painted(&d, &Paint { face: Color32::RED, hover: Color32::RED, behind: Color32::RED, own: true, faint: 0.5, lit: Some(0) });
        }
    }

    #[test]
    fn a_scan_gets_coarse_and_keeps_its_shape_and_sides() {
        let body = Body::of_scan(&Ball::new(1.0)).unwrap();
        assert!((500..=MOST).contains(&body.triangles.len()), "{}", body.triangles.len());
        assert!(body.sides.len() == 26, "{}", body.sides.len());
        // Every triangle looks outwards, so each side can be looked at from outside.
        for (t, s) in body.triangles.iter().zip(&body.side) {
            let middle = t.iter().fold([0.0; 3], |sum, i| add(sum, body.points[usize::from(*i)], 1.0));
            assert!(dot(middle, body.sides[usize::from(*s)]) > 0.0);
        }
        let front = Camera { yaw: 0.0, pitch: 0.0, ..Camera::new() }.axes();
        let side = body.side_at(&body.drawn(&front, 80), 0.5, 0.5).unwrap();
        assert!(dot(body.sides[side], [0.0, -1.0, 0.0]) > 0.99, "{:?}", body.sides[side]);
        // The settings give back the same one.
        let text = body.written();
        assert!(text.len() < 90_000, "{}", text.len());
        let again = Body::read(text).unwrap();
        assert!(again == body && again.triangles == body.triangles && again.points == body.points);
    }

    #[test]
    fn a_loose_crumb_does_not_make_it_small() {
        let whole = Body::of_scan(&Ball::new(1.0)).unwrap();
        let mut b = Ball::new(1.0);
        let first = b.corners.len() as u16;
        for [x, y] in [[1500, 1500], [1504, 1500], [1500, 1504]] {
            b.corners.push([x * 32 | (y * 32) << 16, 40 * 32, 0x204060, 40]);
        }
        b.triangles.push([first, first + 1, first + 2]);
        assert!(Body::of_scan(&b).unwrap() == whole);
    }

    #[test]
    fn says_why_a_scan_does_not_do() {
        assert!(Body::of_scan(&Ball::new(0.1)).unwrap_err().contains("too flat"));
        assert!(Body::of_scan(&Ball { cloud: true, ..Ball::new(1.0) }).unwrap_err().contains("mesh"));
        let none = Ball { triangles: vec![], ..Ball::new(1.0) };
        assert!(Body::of_scan(&none).unwrap_err().contains("no model"));
    }

    #[test]
    fn broken_settings_give_no_body() {
        let good = Body::of_scan(&Ball::new(1.0)).unwrap().written().to_string();
        for bad in ["", "AAAA", "no letters", "////////", &good[4..], &good[..good.len() - 40], &format!("{good}AAAA")] {
            assert!(Body::read(bad).is_none(), "{}", &bad[..bad.len().min(20)]);
        }
        // A corner that is not there.
        let mut bytes = from_text(&good).unwrap();
        let end = 4 + 6 * (usize::from(u16::from_le_bytes([bytes[0], bytes[1]])) + usize::from(u16::from_le_bytes([bytes[2], bytes[3]])));
        bytes[end - 1] = 255;
        assert!(Body::read(&to_text(&bytes)).is_none());
    }
}
