//! What is left out of the finished model or filled in. The scanned data stays as it is,
//! so all of this can be taken back.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::Vec3;
use crate::depth::cores;
use crate::mesh::{direction, position, Mesh};
use crate::planes::cross;
use crate::stray::Places;
use crate::track::Pose;
use crate::volume::Corner;

/// Something that was taken away.
#[derive(Clone, Debug, PartialEq)]
pub enum Cut {
    /// An outline drawn on the screen; everything behind it is cut away.
    Outline(Outline),
    /// Small pieces that lay apart.
    Pieces(Arc<Places>),
    /// What a round brush went over.
    Strokes(Vec<Stroke>),
}

/// All that is near a line, in the levelled space.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    radius: f64,
    line: Vec<Vec3>,
    /// The box round it.
    bounds: [Vec3; 2],
}

impl Stroke {
    /// None when the numbers do not describe one.
    pub fn new(radius: f64, line: Vec<Vec3>) -> Option<Self> {
        if !(radius > 0.0 && radius < 1e4) || !(1..=Cut::MOST_STROKED).contains(&line.len()) || line.iter().flatten().any(|v| !v.is_finite()) {
            return None;
        }
        let end = |far: f64, pick: fn(f64, f64) -> f64| std::array::from_fn(|k| line.iter().fold(far, |v, p| pick(v, p[k])));
        let (low, high): (Vec3, Vec3) = (end(f64::INFINITY, f64::min), end(f64::NEG_INFINITY, f64::max));
        Some(Stroke { radius, bounds: [low.map(|v| v - radius), high.map(|v| v + radius)], line })
    }

    fn hides(&self, p: Vec3) -> bool {
        if (0..3).any(|k| p[k] < self.bounds[0][k] || p[k] > self.bounds[1][k]) {
            return false;
        }
        // A line of one point is a ball.
        let last = self.line.len().saturating_sub(2);
        (0..=last).any(|i| {
            let (a, way) = (self.line[i], minus(self.line[(i + 1).min(self.line.len() - 1)], self.line[i]));
            let (from, long) = (minus(p, a), dot(way, way));
            let along = if long > 0.0 { (dot(from, way) / long).clamp(0.0, 1.0) } else { 0.0 };
            let away = minus(from, way.map(|v| v * along));
            dot(away, away) <= self.radius * self.radius
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    /// From the levelled space to the screen, -1 to 1 both ways; column by column.
    view: [f64; 16],
    outline: Vec<[f64; 2]>,
}

impl Cut {
    pub const MOST_POINTS: usize = 400;
    /// So many points the lines of a brush have together at most.
    pub const MOST_STROKED: usize = 1000;

    /// None when the numbers do not describe an outline.
    pub fn new(view: &[f64], outline: &[f64]) -> Option<Self> {
        let points = outline.len() / 2;
        if outline.len() % 2 != 0 || !(3..=Self::MOST_POINTS).contains(&points) || view.iter().chain(outline).any(|v| !v.is_finite()) {
            return None;
        }
        Some(Cut::Outline(Outline { view: view.try_into().ok()?, outline: outline.chunks_exact(2).map(|p| [p[0], p[1]]).collect() }))
    }

    /// Cuts away everything outside of the outline instead. None if it has too many corners.
    pub fn around(self) -> Option<Self> {
        let Cut::Outline(mut cut) = self else { return None };
        // All there is, with the outline as a hole in it. The way there and back is level, and
        // `hides` passes level lines by.
        const FAR: f64 = 1e9;
        let first = cut.outline[0];
        cut.outline.extend([first, [-FAR, first[1]], [-FAR, -FAR], [FAR, -FAR], [FAR, FAR], [-FAR, FAR], [-FAR, first[1]]]);
        (cut.outline.len() <= Self::MOST_POINTS).then_some(Cut::Outline(cut))
    }

    pub fn hides(&self, p: Vec3) -> bool {
        match self {
            Cut::Outline(cut) => cut.hides(p),
            Cut::Pieces(places) => places.hides(p),
            Cut::Strokes(all) => all.iter().any(|s| s.hides(p)),
        }
    }

    fn json(&self) -> Value {
        match self {
            Cut::Outline(cut) => json!({ "view": cut.view, "outline": cut.outline }),
            Cut::Pieces(places) => json!({ "pieces": places.json() }),
            Cut::Strokes(all) => json!({ "strokes": all.iter().map(|s| json!({ "radius": s.radius, "line": s.line })).collect::<Vec<_>>() }),
        }
    }
}

impl Outline {
    fn hides(&self, p: Vec3) -> bool {
        let m = &self.view;
        let at = |row: usize| m[row] * p[0] + m[4 + row] * p[1] + m[8 + row] * p[2] + m[12 + row];
        let w = at(3);
        if w <= 0.0 {
            return false;
        }
        let (x, y) = (at(0) / w, at(1) / w);
        let mut inside = false;
        let mut b = self.outline[self.outline.len() - 1];
        for &a in &self.outline {
            if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
                inside = !inside;
            }
            b = a;
        }
        inside
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Holes {
    #[default]
    Keep,
    /// Only those up to `SMALL` mm around.
    Small,
    All,
}

const SMALL: f64 = 40.0;
const HOLES: [(&str, Holes); 3] = [("keep", Holes::Keep), ("small", Holes::Small), ("all", Holes::All)];

impl Holes {
    pub fn named(name: &str) -> Option<Self> {
        HOLES.iter().find(|h| h.0 == name).map(|h| h.1)
    }

    /// How far around the largest hole is that is filled, in mm; none if none are.
    pub fn most(self) -> Option<f64> {
        match self {
            Holes::Keep => None,
            Holes::Small => Some(SMALL),
            Holes::All => Some(f64::INFINITY),
        }
    }

    pub fn name(self) -> &'static str {
        HOLES.iter().find(|h| h.1 == self).map_or("", |h| h.0)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Finish {
    /// Leave out the table the object stands on, and all below it.
    pub no_table: bool,
    pub holes: Holes,
    pub cuts: Vec<Cut>,
    /// Points only, no triangles.
    pub points: bool,
}

impl Finish {
    pub fn json(&self) -> Value {
        json!({
            "no_table": self.no_table, "holes": self.holes.name(), "points": self.points,
            "cuts": self.cuts.iter().map(Cut::json).collect::<Vec<_>>(),
        })
    }

    pub fn from_json(v: &Value) -> Self {
        let numbers = |v: &Value| -> Vec<f64> {
            v.as_array().into_iter().flatten().flat_map(|v| v.as_array().cloned().unwrap_or_else(|| vec![v.clone()])).filter_map(|v| v.as_f64()).collect()
        };
        let strokes = |v: &Value| -> Option<Cut> {
            let one = |s: &Value| Stroke::new(s["radius"].as_f64()?, numbers(&s["line"]).chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect());
            Some(Cut::Strokes(v.as_array()?.iter().map(one).collect::<Option<_>>()?))
        };
        Finish {
            no_table: v["no_table"] == true,
            holes: v["holes"].as_str().and_then(Holes::named).unwrap_or_default(),
            points: v["points"] == true,
            cuts: v["cuts"].as_array().into_iter().flatten().filter_map(|c| if c["strokes"].is_array() { strokes(&c["strokes"]) } else if c["pieces"].is_object() { Places::from_json(&c["pieces"]).map(|p| Cut::Pieces(Arc::new(p))) } else { Cut::new(&numbers(&c["view"]), &numbers(&c["outline"])) }).collect(),
        }
    }

    /// Up to this height a table is left out, if it is.
    pub fn floor(&self, spacing: f64, table: bool) -> Option<f64> {
        (self.no_table && table).then_some((1.5 * spacing).max(1.0))
    }

    /// Tells which corners stay, if some may have to go. `level` takes grid space to the
    /// levelled space; `table` tells whether there is one, at height 0.
    pub fn keeps<'a>(&'a self, spacing: f64, level: &'a Pose, table: bool) -> Option<impl Fn(&Corner) -> bool + Sync + 'a> {
        let floor = self.floor(spacing, table);
        (floor.is_some() || !self.cuts.is_empty()).then_some(move |c: &Corner| {
            let p = level.apply(position(c, spacing));
            floor.is_none_or(|f| p[2] > f) && !self.cuts.iter().any(|cut| cut.hides(p))
        })
    }

    /// Turns the corners found by the graphics card, sorted by `cube_id`, into the model.
    /// `parts` does the same step by step; both have to give the same.
    pub fn build(&self, mut corners: Vec<Corner>, spacing: f64, level: &Pose, table: bool) -> Mesh {
        if let Some(keep) = self.keeps(spacing, level, table) {
            let size = corners.len().div_ceil(cores()).max(1);
            corners = std::thread::scope(|scope| {
                let parts: Vec<_> = corners.chunks(size).map(|part| scope.spawn(|| part.iter().copied().filter(&keep).collect::<Vec<_>>())).collect();
                parts.into_iter().flat_map(|t| t.join().unwrap()).collect()
            });
        }
        if self.points {
            return Mesh { corners, triangles: Vec::new() };
        }
        let mut mesh = Mesh::new(corners, spacing);
        if let Some(most) = self.holes.most() {
            fill(&mut mesh, spacing, most);
        }
        mesh
    }
}

pub fn minus(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|k| a[k] - b[k])
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn length(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

/// Of the uses of one edge, sorted, those that no use the other way goes with. Where
/// surfaces touch, more than two triangles have the same edge. Counted this way as many open
/// edges lead to every corner as away from it, so that all rims close.
pub fn unmatched<T>(same: &[(T, T, bool)]) -> &[(T, T, bool)] {
    let back = same.iter().filter(|e| e.2).count();
    let on = same.len() - back;
    if on > back { &same[..on - back] } else { &same[2 * on..] }
}

/// Edges that no other triangle goes along the other way, turned round and sorted.
pub fn open_edges(mesh: &Mesh) -> Vec<(u32, u32)> {
    // Every edge as low corner, high corner, and which way it is used.
    let mut edges: Vec<(u32, u32, bool)> = mesh
        .triangles
        .iter()
        .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
        .map(|(a, b)| if a < b { (a, b, false) } else { (b, a, true) })
        .collect();
    edges.sort_unstable();
    let mut open: Vec<(u32, u32)> =
        edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).flat_map(unmatched).map(|&(a, b, back)| if back { (a, b) } else { (b, a) }).collect();
    open.sort_unstable();
    open
}

/// The rims of all holes, each in the direction the triangles filling it have to go.
pub fn rims(open: &[(u32, u32)]) -> Vec<Vec<u32>> {
    let mut used = vec![false; open.len()];
    let mut rims = Vec::new();
    for first in 0..open.len() {
        if used[first] {
            continue;
        }
        // Where holes touch, a corner has several ways on. A walk that meets itself there
        // has gone round one hole; take that off and go on.
        let mut walk = vec![open[first].0];
        let mut at = first;
        loop {
            used[at] = true;
            let next = open[at].1;
            if let Some(k) = walk.iter().rposition(|&c| c == next) {
                rims.push(walk.split_off(k));
            }
            walk.push(next);
            let from = open.partition_point(|e| e.0 < next);
            match (from..open.len()).take_while(|&i| open[i].0 == next).find(|&i| !used[i]) {
                Some(i) => at = i,
                None => break,
            }
        }
    }
    rims.retain(|r| r.len() >= 3);
    rims
}

/// The same mesh with its holes closed, those up to `most` mm around. Where the filling lies
/// back to back on triangles there were, both go: nothing is in between.
pub fn filled(mut mesh: Mesh, spacing: f64, most: f64) -> Mesh {
    fill(&mut mesh, spacing, most);
    mesh.triangles = crate::export::without_doubles(&mesh.triangles);
    mesh.drop_unused();
    mesh
}

/// Closes holes that are up to `most` mm around.
fn fill(mesh: &mut Mesh, spacing: f64, most: f64) {
    let new = patches(&open_edges(mesh), &mesh.corners, spacing, most);
    mesh.triangles.extend(new);
}

/// The triangles that close holes up to `most` mm around. `open` are the edges that only one
/// triangle has, turned round and sorted, between these corners.
pub fn patches(open: &[(u32, u32)], corners: &[Corner], spacing: f64, most: f64) -> Vec<[u32; 3]> {
    let point = |i: u32| position(&corners[i as usize], spacing);
    let around = |rim: &[u32]| -> f64 { (0..rim.len()).map(|i| length(minus(point(rim[i]), point(rim[(i + 1) % rim.len()])))).sum() };
    let filled = |rim: Vec<u32>| {
        let around = around(&rim);
        let mut new = Vec::new();
        if around <= most {
            close(&rim, corners, spacing, around, &mut new);
        }
        new
    };
    rims(open).into_par_iter().flat_map_iter(filled).collect()
}

/// Fills one rim, which is `around` mm long.
fn close(rim: &[u32], corners: &[Corner], spacing: f64, around: f64, out: &mut Vec<[u32; 3]>) {
    let points: Vec<Vec3> = rim.iter().map(|&i| position(&corners[i as usize], spacing)).collect();
    let (new, _) = ears(&points, around, |i| direction(&corners[rim[i] as usize]).map(f64::from), |_, _| true);
    out.extend(new.into_iter().map(|t| t.map(|i| rim[i])));
}

/// Fills a rim that is `around` mm long by cutting off its sharpest corner again and again.
/// `surface` is the way the surface faces at a corner, and `may` says whether an edge can be
/// put between two corners. Also returns what stays open when it can not.
pub fn ears(points: &[Vec3], around: f64, surface: impl Fn(usize) -> Vec3, mut may: impl FnMut(usize, usize) -> bool) -> (Vec<[usize; 3]>, Vec<usize>) {
    let n = points.len();
    let p = |i: usize| points[i];
    // The way the filling faces: the rim's own plane if it has one, else the surface.
    let area = (1..n - 1).fold([0.0; 3], |sum: Vec3, i| {
        let c = cross(minus(p(i), p(0)), minus(p(i + 1), p(0)));
        std::array::from_fn(|k| sum[k] + c[k] / 2.0)
    });
    let flat = length(area) * 4.0 * std::f64::consts::PI / (around * around).max(1e-9);
    let facing = |i: usize| {
        let v = if flat > 0.05 { area } else { surface(i) };
        v.map(|x| x / length(v).max(1e-9))
    };
    let mut before: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let mut after: Vec<usize> = (0..n).map(|i| (i + 1) % n).collect();
    // Angle inside the hole, 0 to a full turn.
    let angle = |a: usize, i: usize, b: usize| {
        let (come, go) = (minus(p(i), p(a)), minus(p(b), p(i)));
        std::f64::consts::PI - dot(cross(come, go), facing(i)).atan2(dot(come, go))
    };
    // Sharpest first; an entry counts only while its number is the latest for the corner.
    let rank = |v: f64| (v * 1e9) as u64;
    let mut latest = vec![0u32; n];
    let mut queue: BinaryHeap<_> = (0..n).map(|i| Reverse((rank(angle(before[i], i, after[i])), i, 0u32))).collect();
    let (mut left, mut out) = (n, Vec::with_capacity(n));
    while left > 2 {
        let Some(Reverse((_, i, number))) = queue.pop() else { break };
        if number != latest[i] {
            continue;
        }
        let (a, b) = (before[i], after[i]);
        // The last triangle needs no new edge.
        if left > 3 && !may(a, b) {
            continue;
        }
        out.push([a, i, b]);
        latest[i] = u32::MAX;
        (after[a], before[b]) = (b, a);
        left -= 1;
        if left > 2 {
            for k in [a, b] {
                latest[k] += 1;
                queue.push(Reverse((rank(angle(before[k], k, after[k])), k, latest[k])));
            }
        }
    }
    let first = (0..n).find(|&i| latest[i] != u32::MAX).filter(|_| left > 2);
    let mut open: Vec<usize> = first.into_iter().collect();
    while let Some(&at) = open.last() && Some(after[at]) != first {
        open.push(after[at]);
    }
    (out, open)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn a_filling_back_to_back_on_the_surface_goes_with_it() {
        // A tetrahedron without its floor, and a flap of one triangle on one of its edges.
        let at = |x: u32, y: u32, z: u32| [x * 32 | (y * 32) << 16, z * 32, 0, 0];
        let corners = vec![at(10, 10, 10), at(30, 10, 10), at(10, 30, 10), at(10, 10, 30), at(40, 40, 40), at(42, 40, 40), at(40, 42, 40)];
        let mesh = Mesh { corners, triangles: vec![[0, 1, 3], [1, 2, 3], [2, 0, 3], [4, 5, 6]] };
        let whole = filled(mesh, 1.0, f64::INFINITY);
        // The filling of the flap is its other side, so it is gone with its corners.
        assert_eq!((whole.corners.len(), whole.triangles.len()), (4, 4));
        assert!(open_edges(&whole).is_empty());
    }

    /// Corners and triangles of a ball with a few triangles missing.
    pub fn ball(leave_out: impl Fn(Vec3) -> bool) -> Mesh {
        let (rings, sides) = (24u32, 48u32);
        let at = |v: Vec3| {
            let q = v.map(|x| ((x * 20.0 + 40.0) * 32.0).round() as u32);
            let s = v.map(f64::abs).iter().sum::<f64>();
            let (mut x, mut y) = (v[0] / s, v[1] / s);
            if v[2] < 0.0 {
                (x, y) = ((1.0 - y.abs()).copysign(x), (1.0 - x.abs()).copysign(y));
            }
            let byte = |v: f64| ((v * 0.5 + 0.5) * 255.0).round() as u32;
            [q[0] | q[1] << 16, q[2] | byte(x) << 16 | byte(y) << 24, 0x808080, 40]
        };
        let mut corners = vec![at([0.0, 0.0, 1.0]), at([0.0, 0.0, -1.0])];
        for r in 1..rings {
            for s in 0..sides {
                let (a, b) = (std::f64::consts::PI * f64::from(r) / f64::from(rings), std::f64::consts::TAU * f64::from(s) / f64::from(sides));
                corners.push(at([a.sin() * b.cos(), a.sin() * b.sin(), a.cos()]));
            }
        }
        let c = |r: u32, s: u32| if r == 0 { 0 } else if r == rings { 1 } else { 2 + (r - 1) * sides + s % sides };
        let mut triangles = Vec::new();
        for r in 0..rings {
            for s in 0..sides {
                if r > 0 {
                    triangles.push([c(r, s), c(r + 1, s), c(r, s + 1)]);
                }
                if r + 1 < rings {
                    triangles.push([c(r, s + 1), c(r + 1, s), c(r + 1, s + 1)]);
                }
            }
        }
        let mut mesh = Mesh { corners, triangles };
        let points = mesh.positions(1.0);
        mesh.triangles.retain(|t| !leave_out(std::array::from_fn(|k| t.iter().map(|&i| points[i as usize][k] - 40.0).sum::<f64>() / 60.0)));
        mesh
    }

    /// Volume inside, and how many edges are not shared by two triangles in opposite ways.
    fn check(mesh: &Mesh) -> (f64, usize) {
        let p = mesh.positions(1.0);
        let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
        for t in &mesh.triangles {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *edges.entry((a, b)).or_default() += 1;
            }
        }
        let open = edges.iter().filter(|((a, b), n)| **n != 1 || edges.get(&(*b, *a)) != Some(&1)).count();
        (mesh.triangles.iter().map(|t| dot(p[t[0] as usize], cross(p[t[1] as usize], p[t[2] as usize])) / 6.0).sum(), open)
    }

    #[test]
    fn closes_holes() {
        let whole = check(&ball(|_| false));
        assert_eq!(whole.1, 0);
        // A small hole at the side and a big one below, where the ball stood on a table.
        let holed = || ball(|p| p[2] < -0.8 || p[0] > 0.97);
        assert!(check(&holed()).1 > 0);
        let mut mesh = holed();
        fill(&mut mesh, 1.0, 40.0);
        let some = check(&mesh);
        fill(&mut mesh, 1.0, f64::INFINITY);
        let closed = check(&mesh);
        println!("volume {:.0} whole, {:.0} filled; open edges {} then {}", whole.0, closed.0, some.1, closed.1);
        assert!(some.1 > 0 && closed.1 == 0);
        // Filled flat, a ball loses its caps: about 3 % here.
        assert!(closed.0 < whole.0 && closed.0 > whole.0 * 0.94);
    }

    #[test]
    fn holes_that_touch_are_told_apart() {
        // Two triangles missing from a sheet, sharing one corner.
        let mut mesh = ball(|_| false);
        let gone = [mesh.triangles[200], *mesh.triangles.iter().rev().find(|t| t.contains(&mesh.triangles[200][0]) && t.iter().filter(|c| mesh.triangles[200].contains(c)).count() == 1).unwrap()];
        mesh.triangles.retain(|t| !gone.contains(t));
        assert_eq!(rims(&open_edges(&mesh)).iter().map(Vec::len).collect::<Vec<_>>(), [3, 3]);
        fill(&mut mesh, 1.0, 1000.0);
        assert_eq!(check(&mesh).1, 0);
    }

    #[test]
    fn rims_close_where_surfaces_touch() {
        // A ball with a hole, and a loose triangle that stands on one edge of the rim. That
        // edge has three triangles then, or two that go the same way.
        for turned in [false, true] {
            let mut mesh = ball(|p| p[2] < -0.8);
            let (b, a) = open_edges(&mesh)[0];
            let far = mesh.corners.len() as u32 - 1;
            mesh.triangles.push(if turned { [b, a, far] } else { [a, b, far] });
            let open = open_edges(&mesh);
            let mut ways = vec![0; mesh.corners.len()];
            for &(from, to) in &open {
                ways[from as usize] += 1;
                ways[to as usize] -= 1;
            }
            assert!(ways.iter().all(|&w| w == 0));
            let walked: usize = rims(&open).iter().map(Vec::len).sum();
            assert!(walked + 2 >= open.len() && walked > 10, "{walked} of {}", open.len());
            fill(&mut mesh, 1.0, f64::INFINITY);
            assert!(open_edges(&mesh).len() <= 2, "{}", open_edges(&mesh).len());
        }
    }

    #[test]
    fn keeps_only_what_is_inside_the_outline() {
        let mut view = [0.0; 16];
        (view[0], view[5], view[10], view[15]) = (1.0, 1.0, 1.0, 1.0);
        let cut = Cut::new(&view, &[-0.5, -0.5, 0.5, -0.3, 0.4, 0.5, 0.0, 0.1]).unwrap();
        let around = cut.clone().around().unwrap();
        for k in 0..2000 {
            let p = [f64::from(k % 50) * 0.11 - 2.7, f64::from(k / 50) * 0.13 - 2.6, 0.0];
            assert_ne!(cut.hides(p), around.hides(p), "{p:?}");
        }
        // At the height of the corner the way out starts from, too.
        assert!(around.hides([-3.0, -0.5, 0.0]) && around.hides([3.0, -0.5, 0.0]));
        let most = [0.1; 2 * Cut::MOST_POINTS];
        assert!(Cut::new(&view, &most).unwrap().around().is_none());
    }

    #[test]
    fn a_brush_takes_what_is_near_its_line() {
        let bar = Stroke::new(2.0, vec![[0.0; 3], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]]).unwrap();
        let cut = Cut::Strokes(vec![bar, Stroke::new(1.0, vec![[50.0; 3]]).unwrap()]);
        for (p, goes) in [([5.0, 1.9, 0.0], true), ([5.0, 2.1, 0.0], false), ([-1.9, 0.0, 0.0], true), ([-1.5, 1.5, 0.0], false), ([10.0, 11.0, 1.0], true), ([5.0, 5.0, 0.0], false), ([50.0, 50.9, 50.0], true), ([50.0, 51.1, 50.0], false)] {
            assert_eq!(cut.hides(p), goes, "{p:?}");
        }
        let finish = Finish { cuts: vec![cut], ..Finish::default() };
        assert_eq!(Finish::from_json(&serde_json::from_str(&finish.json().to_string()).unwrap()), finish);
        assert!(Stroke::new(0.0, vec![[0.0; 3]]).is_none() && Stroke::new(1.0, vec![]).is_none() && Stroke::new(1.0, vec![[f64::NAN; 3]]).is_none());
    }

    #[test]
    fn cuts_what_lies_behind_the_outline() {
        // Straight down on the levelled space, 100 mm to each side.
        let mut view = [0.0; 16];
        (view[0], view[5], view[10], view[15]) = (0.01, 0.01, 0.01, 1.0);
        let cut = Cut::new(&view, &[-0.5, -0.5, 0.5, -0.5, 0.5, 0.5, -0.5, 0.5]).unwrap();
        assert!(cut.hides([0.0, 0.0, 30.0]) && cut.hides([49.0, -49.0, 0.0]) && !cut.hides([51.0, 0.0, 0.0]));
        let finish = Finish { no_table: true, holes: Holes::Small, cuts: vec![cut], points: true };
        assert_eq!(Finish::from_json(&finish.json()), finish);
        assert_eq!(Finish::from_json(&Value::Null), Finish::default());
        // Heights 0 and 5 mm at x = 60: only the upper one is left; x = 10 is cut away.
        let corner = |x: u32, z: u32| [x * 32, z * 32 | 0x8080 << 16, 0, 0];
        let kept = finish.build(vec![corner(60, 0), corner(60, 5), corner(10, 5)], 1.0, &Pose::default(), true);
        assert_eq!(kept.corners, [corner(60, 5)]);
        // Without a table nothing is taken for one.
        assert_eq!(finish.build(vec![corner(60, 0)], 1.0, &Pose::default(), false).corners.len(), 1);
        assert!(Cut::new(&view[..15], &[0.0; 6]).is_none() && Cut::new(&view, &[0.0; 4]).is_none() && Cut::new(&view, &[f64::NAN; 6]).is_none());
    }
}
