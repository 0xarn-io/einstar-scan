//! What is left out of the finished model or filled in. The scanned data stays as it is,
//! so all of this can be taken back.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::Vec3;
use crate::crop::Block;
use crate::depth::cores;
use crate::mesh::{direction, position, Mesh};
use crate::picture::{base64, from_base64};
use crate::placing::Placing;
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
    /// All that is outside of a box.
    Box(Block),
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
    /// Only what was seen there goes, not what lies behind it.
    front: Option<Front>,
}

/// How far the surface went that was seen when an outline was drawn: squares laid over the outline,
/// each with a depth. It is found once, so that the cut stays the same however the scan grows.
#[derive(Clone, Debug, PartialEq)]
pub struct Front {
    /// Where the squares begin in the picture, and how large they are.
    from: [f64; 2],
    square: [f64; 2],
    size: [usize; 2],
    /// Depths in mm: the least, and how much each step is. `NOTHING` where nothing was seen.
    least: f64,
    step: f64,
    steps: Arc<Vec<u16>>,
    /// What was left out to look inside was not seen either: what lies farther along the first
    /// three than the last.
    open: Option<[f64; 4]>,
}

/// A depth in mm along the way one looks, for any view. Pictures without perspective do not hold it;
/// then it is square to right and up.
fn sight(m: &[f64; 16]) -> [f64; 4] {
    let row = |k: usize| [m[k], m[4 + k], m[8 + k]];
    let (way, from) = if length(row(3)) > 1e-12 { (row(3), m[15]) } else { (cross(row(1), row(0)), 0.0) };
    let long = length(way);
    [way[0] / long, way[1] / long, way[2] / long, from / long]
}

impl Front {
    /// Most squares along each side.
    const MOST: usize = 128;
    const NOTHING: u16 = u16::MAX;

    /// None if nothing of the model is there. `all` are its points in the levelled space, `apart`
    /// how far they are from each other.
    fn new<I: ParallelIterator<Item = Vec3>>(view: &[f64; 16], outline: &[[f64; 2]], all: impl Fn() -> I, apart: f64, open: Option<[f64; 4]>) -> Option<Self> {
        let end = |pick: fn(f64, f64) -> f64, k: usize| outline.iter().map(|p| p[k].clamp(-4.0, 4.0)).reduce(pick).unwrap_or(0.0);
        let (low, high) = ([0, 1].map(|k| end(f64::min, k)), [0, 1].map(|k| end(f64::max, k)));
        let (sight, wide) = (sight(view), [0, 1].map(|k| high[k] - low[k]));
        if !sight.iter().all(|v| v.is_finite()) || wide.iter().any(|w| *w <= 0.0) {
            return None;
        }
        // Where a point is in the picture, in parts of the outline's box, how deep, and its `w`.
        let there = |p: Vec3| {
            let (x, y, w) = on_picture(view, p)?;
            let part = [(x - low[0]) / wide[0], (y - low[1]) / wide[1]];
            let seen = part.iter().all(|v| (0.0..1.0).contains(v)) && !beyond(open, p);
            seen.then(|| (part, dot([sight[0], sight[1], sight[2]], p) + sight[3], w))
        };
        let (count, sum) = all().filter_map(|p| there(p)).map(|t| (1_u64, t.2)).reduce(|| (0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        if count == 0 {
            return None;
        }
        let w = sum / count as f64;
        // How many mm go across the box, and squares that several points fall into.
        let mm = [0, 1].map(|k| wide[k] * w / length([view[k], view[4 + k], view[8 + k]]));
        let size = mm.map(|mm| ((mm / (2.5 * apart)) as usize).clamp(1, Self::MOST));
        let square = (mm[0] / size[0] as f64).max(mm[1] / size[1] as f64);
        let [columns, rows] = size;
        let nearest = all()
            .filter_map(|p| there(p))
            .fold(|| vec![f64::INFINITY; columns * rows], |mut near, (part, depth, _)| {
                let at = (part[1] * rows as f64) as usize * columns + (part[0] * columns as f64) as usize;
                near[at] = near[at].min(depth);
                near
            })
            .reduce(|| vec![f64::INFINITY; columns * rows], |a, b| a.iter().zip(&b).map(|(a, b)| a.min(*b)).collect());
        let around = |near: &[f64], at: usize| -> Vec<f64> {
            let (x, y) = (at % columns, at / columns);
            let (xs, ys) = (x.saturating_sub(1)..(x + 2).min(columns), y.saturating_sub(1)..(y + 2).min(rows));
            ys.flat_map(|y| xs.clone().map(move |x| y * columns + x)).filter(|k| *k != at).map(|k| near[k]).collect()
        };
        // A gap between the points is no window to what lies behind them.
        let closed: Vec<f64> = (0..nearest.len())
            .map(|at| {
                let mut nearer: Vec<f64> = around(&nearest, at).into_iter().filter(|n| *n < nearest[at] - 4.0 * square).collect();
                nearer.sort_by(f64::total_cmp);
                if nearer.len() > 4 { nearer[nearer.len() / 2] } else { nearest[at] }
            })
            .collect();
        // As deep as the surface goes on within a square, more where it leans.
        let limits: Vec<f64> = (0..closed.len())
            .map(|at| {
                let lean = around(&closed, at).into_iter().map(|n| n - closed[at]).filter(|d| *d <= 8.0 * square).fold(0.0, f64::max);
                closed[at] + 2.0 * square + 2.0 * apart + lean
            })
            .collect();
        let of = |pick: fn(f64, f64) -> f64| limits.iter().copied().filter(|l| l.is_finite()).reduce(pick);
        let least = of(f64::min)?;
        let step = ((of(f64::max)? - least) / f64::from(Self::NOTHING - 1)).max(0.01);
        let steps = limits.iter().map(|l| if l.is_finite() { (((l - least) / step).round() as u16).min(Self::NOTHING - 1) } else { Self::NOTHING }).collect();
        Some(Front { from: low, square: [wide[0] / columns as f64, wide[1] / rows as f64], size, least, step, steps: Arc::new(steps), open })
    }

    /// It was seen, or lies so little behind that it belongs to what was.
    fn shows(&self, view: &[f64; 16], x: f64, y: f64, p: Vec3) -> bool {
        let at = [(x - self.from[0]) / self.square[0], (y - self.from[1]) / self.square[1]];
        if at[0] < 0.0 || at[1] < 0.0 || at[0] >= self.size[0] as f64 || at[1] >= self.size[1] as f64 || beyond(self.open, p) {
            return false;
        }
        let steps = self.steps[at[1] as usize * self.size[0] + at[0] as usize];
        let s = sight(view);
        steps != Self::NOTHING && dot([s[0], s[1], s[2]], p) + s[3] <= self.least + f64::from(steps) * self.step
    }

    fn json(&self) -> Value {
        let bytes: Vec<u8> = self.steps.iter().flat_map(|s| s.to_le_bytes()).collect();
        json!({ "from": self.from, "square": self.square, "size": self.size, "least": self.least, "step": self.step, "steps": base64(&bytes), "open": self.open })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let front = Front {
            from: serde_json::from_value(v["from"].clone()).ok()?,
            square: serde_json::from_value(v["square"].clone()).ok()?,
            size: serde_json::from_value(v["size"].clone()).ok()?,
            least: v["least"].as_f64()?,
            step: v["step"].as_f64()?,
            steps: Arc::new(from_base64(v["steps"].as_str()?)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect()),
            open: serde_json::from_value(v["open"].clone()).ok()?,
        };
        let good = front.size.iter().all(|n| (1..=Self::MOST).contains(n)) && front.steps.len() == front.size[0] * front.size[1] && front.square.iter().all(|s| *s > 0.0);
        good.then_some(front)
    }
}

fn beyond(open: Option<[f64; 4]>, p: Vec3) -> bool {
    open.is_some_and(|[x, y, z, most]| dot([x, y, z], p) > most)
}

/// Where a point is in a picture, and its `w`; None behind the eye.
fn on_picture(m: &[f64; 16], p: Vec3) -> Option<(f64, f64, f64)> {
    let at = |row: usize| m[row] * p[0] + m[4 + row] * p[1] + m[8 + row] * p[2] + m[12 + row];
    let w = at(3);
    (w > 0.0).then(|| (at(0) / w, at(1) / w, w))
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
        Some(Cut::Outline(Outline { view: view.try_into().ok()?, outline: outline.chunks_exact(2).map(|p| [p[0], p[1]]).collect(), front: None }))
    }

    /// Cuts away only what of a model is seen in that view, and leaves what lies behind it. None if
    /// nothing of it is there. What lies farther along `open` than its last number is not looked at.
    pub fn seen<I: ParallelIterator<Item = Vec3>>(self, all: impl Fn() -> I, apart: f64, open: Option<[f64; 4]>) -> Option<Self> {
        let Cut::Outline(mut cut) = self else { return None };
        cut.front = Some(Front::new(&cut.view, &cut.outline, all, apart, open)?);
        Some(Cut::Outline(cut))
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
            Cut::Box(block) => block.hides(p),
        }
    }

    fn json(&self) -> Value {
        match self {
            Cut::Outline(cut) => match &cut.front {
                None => json!({ "view": cut.view, "outline": cut.outline }),
                Some(front) => json!({ "view": cut.view, "outline": cut.outline, "front": front.json() }),
            },
            Cut::Pieces(places) => json!({ "pieces": places.json() }),
            Cut::Strokes(all) => json!({ "strokes": all.iter().map(|s| json!({ "radius": s.radius, "line": s.line })).collect::<Vec<_>>() }),
            Cut::Box(block) => json!({ "box": block.json() }),
        }
    }
}

impl Outline {
    fn hides(&self, p: Vec3) -> bool {
        let Some((x, y, _)) = on_picture(&self.view, p) else { return false };
        let mut inside = false;
        let mut b = self.outline[self.outline.len() - 1];
        for &a in &self.outline {
            if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
                inside = !inside;
            }
            b = a;
        }
        inside && self.front.as_ref().is_none_or(|f| f.shows(&self.view, x, y, p))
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
    /// Where a person put it. Nothing else depends on that.
    pub placing: Placing,
}

impl Finish {
    pub fn json(&self) -> Value {
        let mut v = json!({
            "no_table": self.no_table, "holes": self.holes.name(), "points": self.points,
            "cuts": self.cuts.iter().map(Cut::json).collect::<Vec<_>>(),
        });
        if let placing @ Value::Object(_) = self.placing.json() {
            v["placing"] = placing;
        }
        v
    }

    /// Cuts and places that were drawn or chosen on the model as it was levelled, so that must
    /// not change any more.
    pub fn stays(&self) -> bool {
        !self.cuts.is_empty() || !self.placing.none()
    }

    /// Whether the other one makes the same model, wherever that stands.
    pub fn same_model(&self, other: &Self) -> bool {
        let Finish { no_table, holes, cuts, points, placing: _ } = self;
        (*no_table, *holes, *points) == (other.no_table, other.holes, other.points) && *cuts == other.cuts
    }

    pub fn from_json(v: &Value) -> Self {
        let numbers = |v: &Value| -> Vec<f64> {
            v.as_array().into_iter().flatten().flat_map(|v| v.as_array().cloned().unwrap_or_else(|| vec![v.clone()])).filter_map(|v| v.as_f64()).collect()
        };
        let strokes = |v: &Value| -> Option<Cut> {
            let one = |s: &Value| Stroke::new(s["radius"].as_f64()?, numbers(&s["line"]).chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect());
            Some(Cut::Strokes(v.as_array()?.iter().map(one).collect::<Option<_>>()?))
        };
        let outline = |v: &Value| -> Option<Cut> {
            let Cut::Outline(mut cut) = Cut::new(&numbers(&v["view"]), &numbers(&v["outline"]))? else { return None };
            if !v["front"].is_null() {
                // Without it, more would go than was meant.
                cut.front = Some(Front::from_json(&v["front"])?);
            }
            Some(Cut::Outline(cut))
        };
        Finish {
            no_table: v["no_table"] == true,
            holes: v["holes"].as_str().and_then(Holes::named).unwrap_or_default(),
            points: v["points"] == true,
            cuts: v["cuts"].as_array().into_iter().flatten().filter_map(|c| if c["strokes"].is_array() { strokes(&c["strokes"]) } else if c["pieces"].is_object() { Places::from_json(&c["pieces"]).map(|p| Cut::Pieces(Arc::new(p))) } else if c["box"].is_object() { Block::from_json(&c["box"]).map(Cut::Box) } else { outline(c) }).collect(),
            placing: Placing::from_json(&v["placing"]),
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
    fn only_what_is_seen_goes_and_not_what_lies_behind() {
        // Two sheets, 40 mm apart, of which the upper one is half as wide; one point each mm.
        let sheet = |wide: i32, z: f64| (0..wide * 60).map(move |k| [f64::from(k % wide), f64::from(k / wide), z]);
        let all: Vec<Vec3> = sheet(30, 40.0).chain(sheet(60, 0.0)).collect();
        // From above: without perspective, as in the program's pictures, and with it from 300 mm.
        let level = [0.02, 0.0, 0.0, 0.0, 0.0, 0.02, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -0.6, -0.6, 0.0, 1.0];
        let deep = [3.0, 0.0, 0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0, -90.0, -90.0, 0.0, 300.0];
        for view in [level, deep] {
            let drawn = Cut::new(&view, &[-0.9, -0.9, 0.9, -0.9, 0.9, 0.9, -0.9, 0.9]).unwrap();
            assert!(drawn.hides([10.0, 30.0, 40.0]) && drawn.hides([10.0, 30.0, 0.0]));
            let cut = drawn.clone().seen(|| all.par_iter().copied(), 1.0, None).unwrap();
            assert!(cut.hides([10.0, 30.0, 40.0]) && !cut.hides([10.0, 30.0, 0.0]) && cut.hides([50.0, 30.0, 0.0]), "{view:?}");
            assert!(!cut.hides([50.0, 30.0, -20.0]));
            let finish = Finish { cuts: vec![cut], ..Finish::default() };
            assert_eq!(Finish::from_json(&serde_json::from_str(&finish.json().to_string()).unwrap()), finish);
            // The upper sheet is left out to look inside: then the lower one is seen, and the upper one stays.
            let inside = drawn.clone().seen(|| all.par_iter().copied(), 1.0, Some([0.0, 0.0, 1.0, 20.0])).unwrap();
            assert!(!inside.hides([10.0, 30.0, 40.0]) && inside.hides([10.0, 30.0, 0.0]));
            assert!(drawn.seen(|| all.par_iter().map(|p| [p[0] + 900.0, p[1], p[2]]), 1.0, None).is_none());
        }
        let mut broken = json!({ "cuts": [{ "view": level, "outline": [[0, 0], [1, 0], [1, 1]], "front": { "size": [2, 2] } }] });
        assert!(Finish::from_json(&broken).cuts.is_empty());
        broken["cuts"][0]["front"] = Value::Null;
        assert_eq!(Finish::from_json(&broken).cuts.len(), 1);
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
        let finish = Finish { no_table: true, holes: Holes::Small, cuts: vec![cut], points: true, placing: Placing::default() };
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
