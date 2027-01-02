//! Cuts the mesh in work along a plane and closes it there, or puts the mirrored other half in
//! place of what was cut away.

use std::collections::HashMap;

use spade::{ConstrainedDelaunayTriangulation, HasPosition, Point2, Triangulation};

use crate::calibration::Vec3;
use crate::edit::{How, Work};
use crate::fill::Patch;
use crate::finish::{length, minus};
use crate::mend::Trial;
use crate::mesh::{direction, folded};
use crate::planes::{cross, normalize};
use crate::track::dot;
use crate::volume::{Corner, PARTS};

type Flat = [f64; 2];

/// A corner in the plane, and its number.
struct Spot(Flat, u32);

impl HasPosition for Spot {
    type Scalar = f64;
    fn position(&self) -> Point2<f64> {
        Point2::new(self.0[0], self.0[1])
    }
}

/// Closes flat rims that lie in one plane, also rims within rims. `up` is the way the new surface
/// faces, and what is to be filled lies at the left of the edges, seen from there. New points
/// `step` apart lie inside, so that no triangle has to go right across. Returns the triangles and
/// the new points, whose numbers follow those of the old ones; None where the rims cross or go
/// round a place more than once.
pub fn caps(points: &[Vec3], edges: &[(u32, u32)], up: Vec3, step: f64) -> Option<(Vec<[u32; 3]>, Vec<Vec3>)> {
    let side = if up[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let right = normalize(cross(side, up));
    let ahead = cross(up, right);
    let places: Vec<Flat> = points.iter().map(|p| [dot(*p, right), dot(*p, ahead)]).collect();
    let height = edges.first().map_or(0.0, |e| dot(points[e.0 as usize], up));
    let whole: f64 = edges.iter().map(|&(a, b)| (places[a as usize], places[b as usize])).map(|(a, b)| a[0] * b[1] - a[1] * b[0]).sum::<f64>() / 2.0;
    let mut net: ConstrainedDelaunayTriangulation<Spot> = ConstrainedDelaunayTriangulation::new();
    let mut handles = HashMap::new();
    for c in edges.iter().flat_map(|e| [e.0, e.1]) {
        if let std::collections::hash_map::Entry::Vacant(free) = handles.entry(c) {
            free.insert(net.insert(Spot(places[c as usize], c)).ok()?);
        }
    }
    // Two in the same place would have become one.
    if net.num_vertices() != handles.len() {
        return None;
    }
    // How many more edges go this way than the other.
    let mut along: HashMap<(u32, u32), i32> = HashMap::new();
    for &(a, b) in edges {
        if !net.can_add_constraint(handles[&a], handles[&b]) {
            return None;
        }
        net.add_constraint(handles[&a], handles[&b]);
        *along.entry((a, b)).or_default() += 1;
        *along.entry((b, a)).or_default() -= 1;
    }
    // Never so many that it takes long.
    let inner = inside(&places, edges, step.max((whole.max(0.0) / 20_000.0).sqrt()));
    let mut hint = *handles.values().next()?;
    for (i, p) in inner.iter().enumerate() {
        hint = net.insert_with_hint(Spot(*p, (places.len() + i) as u32), hint).ok()?;
    }
    // How often the rims go round each triangle, from the outside in.
    let mut round = vec![None; net.num_all_faces()];
    let outer = net.outer_face().fix();
    round[outer.index()] = Some(0);
    let mut next = vec![outer];
    for e in net.directed_edges().filter(|e| e.face().is_outer()) {
        cross_over(&e, 0, &along, &mut round, &mut next);
    }
    let mut triangles = Vec::new();
    while let Some(f) = next.pop() {
        let Some(face) = net.face(f).as_inner() else { continue };
        let here = round[f.index()]?;
        match here {
            0 => {}
            1 => triangles.push(face.vertices().map(|v| v.data().1)),
            _ => return None,
        }
        for e in face.adjacent_edges() {
            cross_over(&e, here, &along, &mut round, &mut next);
        }
    }
    let new = inner.iter().map(|p| std::array::from_fn(|k| right[k] * p[0] + ahead[k] * p[1] + up[k] * height)).collect();
    Some((triangles, new))
}

type Side<'a> = spade::handles::DirectedEdgeHandle<'a, Spot, (), spade::CdtEdge<()>, ()>;

/// Goes to the triangle at the other side of an edge.
fn cross_over(e: &Side, here: i32, along: &HashMap<(u32, u32), i32>, round: &mut [Option<i32>], next: &mut Vec<spade::handles::FixedFaceHandle<spade::handles::PossiblyOuterTag>>) {
    let there = e.rev().face().fix();
    if round[there.index()].is_none() {
        round[there.index()] = Some(here - along.get(&(e.from().data().1, e.to().data().1)).copied().unwrap_or(0));
        next.push(there);
    }
}

/// Places inside the rims, in rows, with some room to the rims.
fn inside(places: &[Flat], edges: &[(u32, u32)], step: f64) -> Vec<Flat> {
    let cell = |p: Flat| p.map(|v| (v / step).floor() as i64);
    let mut near: HashMap<[i64; 2], Vec<Flat>> = HashMap::new();
    let mut lines = Vec::new();
    for e in edges {
        let (a, b) = (places[e.0 as usize], places[e.1 as usize]);
        lines.push((a, b));
        // Also along the edge, which can be longer than a step.
        let many = (((b[0] - a[0]).hypot(b[1] - a[1]) / step * 2.0).ceil() as usize).max(1);
        (0..many).map(|k| k as f64 / many as f64).map(|t| [0, 1].map(|k| a[k] + (b[k] - a[k]) * t)).for_each(|p| near.entry(cell(p)).or_default().push(p));
    }
    let (low, high) = lines.iter().fold((f64::MAX, f64::MIN), |(l, h), e| (l.min(e.0[1]), h.max(e.0[1])));
    let high_enough = step * 0.75f64.sqrt();
    let rows = if low < high { ((high - low) / high_enough) as usize } else { 0 };
    // Only the lines that reach a row are looked at for it.
    let mut reach: Vec<Vec<usize>> = vec![Vec::new(); rows + 1];
    let y_of = |row: usize| low + (row as f64 + 0.5) * high_enough;
    for (i, (a, b)) in lines.iter().enumerate() {
        let (from, to) = (a[1].min(b[1]), a[1].max(b[1]));
        let first = (((from - low) / high_enough - 0.5).floor().max(0.0)) as usize;
        (first..=rows).take_while(|&r| y_of(r) <= to).filter(|&r| y_of(r) >= from).for_each(|r| reach[r].push(i));
    }
    let mut all = Vec::new();
    for (row, reach) in reach.iter().enumerate() {
        let y = y_of(row);
        let mut at: Vec<f64> = reach.iter().map(|&i| lines[i]).filter(|(a, b)| (a[1] > y) != (b[1] > y)).map(|(a, b)| a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0])).collect();
        at.sort_by(f64::total_cmp);
        for pair in at.chunks_exact(2) {
            let first = (pair[0] / step).floor() as i64;
            for x in (first..).map(|k| (k as f64 + 0.5 * (row % 2) as f64) * step).skip_while(|x| *x <= pair[0]).take_while(|x| *x < pair[1]) {
                let [i, j] = cell([x, y]);
                let free = (i - 1..=i + 1).flat_map(|i| (j - 1..=j + 1).map(move |j| [i, j])).filter_map(|c| near.get(&c)).flatten().all(|q| (q[0] - x).hypot(q[1] - y) > 0.6 * step);
                if free {
                    all.push([x, y]);
                }
            }
        }
    }
    all
}

/// Corners closer to the plane than this, as a share of the spacing, are moved into it. Beside
/// them there would be triangles as thin as needles.
const ON: f64 = 0.15;
/// Two triangles that only touch the plane with their common edge get a corner there that is this
/// far from it, as the surface on the other side has the same edge.
const OFF: f64 = 0.1;
/// Closer than this they are moved in any case: a corner has no place in between.
const STEP: f64 = 1.0 / PARTS as f64;
const ITSELF: &str = "the cut goes through a place where the mesh runs into itself. Repair that first, or press Make Printable";

/// What is at the cut afterwards.
enum End {
    Open,
    /// A flat end that faces this way.
    Flat(Vec3),
    /// The mirrored other half, with the plane across this way.
    Seam(Vec3),
}

/// What a cut takes away and puts there.
struct Cut {
    gone: Vec<u32>,
    /// New corners: between which two there were, how far on the way, and where. Twice the same
    /// for one that was moved.
    corners: Vec<(u32, u32, f64, Vec3)>,
    /// So many of them, the first ones, lie in the plane.
    flat: usize,
    /// Triangles between corners there were and, after those, the new ones.
    triangles: Vec<[u32; 3]>,
    /// Edges along the cut, the way the surface that closes it goes.
    open: Vec<(u32, u32)>,
}

impl Cut {
    /// Finds the edges in the plane. One that has a triangle at both sides already gets a corner
    /// of its own in the middle, a little before the plane.
    fn touching(&mut self, first: u32, off: impl Fn(f64) -> f64, way: Vec3) {
        // A triangle has at most one there, as one of its corners is before the plane.
        let mut at: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (n, t) in self.triangles.iter().enumerate() {
            (0..3).map(|k| (t[k], t[(k + 1) % 3])).filter(|e| e.0 >= first && e.1 >= first).for_each(|e| at.entry(e).or_default().push(n));
        }
        let mut all: Vec<(u32, u32)> = at.keys().copied().collect();
        all.sort_unstable();
        for (a, b) in all {
            let (Some(mut on), back) = (at.remove(&(a, b)), at.remove(&(b, a)).unwrap_or_default()) else { continue };
            let mut back = back;
            while let (true, true) = (!on.is_empty(), !back.is_empty()) {
                let (p, q) = (self.corners[(a - first) as usize], self.corners[(b - first) as usize]);
                let new = first + self.corners.len() as u32;
                self.corners.push((p.0, p.1, p.2, std::array::from_fn(|k| (p.3[k] + q.3[k]) / 2.0 + off(way[k]))));
                for (n, a, b) in [on.pop().map(|n| (n, a, b)), back.pop().map(|n| (n, b, a))].into_iter().flatten() {
                    let t = self.triangles[n];
                    self.triangles[n] = t.map(|c| if c == b { new } else { c });
                    self.triangles.push(t.map(|c| if c == a { new } else { c }));
                }
            }
            self.open.extend(on.iter().map(|_| (b, a)).chain(back.iter().map(|_| (a, b))));
        }
        self.open.sort_unstable();
    }
}

impl Work {
    /// Cuts along a plane through a place, in grid space, and takes away what is behind it.
    fn behind(&self, from: Vec3, way: Vec3) -> Result<Cut, String> {
        use rayon::prelude::*;
        let way = normalize(way);
        let real: Vec<f64> = (0..self.corners.len() as u32).into_par_iter().map(|c| dot(minus(self.point(c), from), way)).collect();
        let mut heights: Vec<f64> = real.iter().map(|h| if h.abs() < ON * self.spacing { 0.0 } else { *h }).collect();
        // One whose triangle would turn over stays where it is, and that can be so for the next then.
        let mut look: Vec<u32> = self.slots().filter(|&n| self.triangles[n as usize].iter().any(|&c| heights[c as usize] == 0.0)).collect();
        while !look.is_empty() {
            let back: Vec<u32> = look.par_iter().filter(|&&n| {
                let t = self.triangles[n as usize];
                let was = t.map(|c| self.point(c));
                let now: [Vec3; 3] = std::array::from_fn(|i| if heights[t[i] as usize] == 0.0 { std::array::from_fn(|k| was[i][k] - real[t[i] as usize] * way[k]) } else { was[i] });
                let face = |p: &[Vec3; 3]| cross(minus(p[1], p[0]), minus(p[2], p[0]));
                t.iter().any(|&c| heights[c as usize] > 0.0) && dot(face(&was), face(&now)) <= 0.0
            }).flat_map_iter(|&n| self.triangles[n as usize]).filter(|&c| heights[c as usize] == 0.0 && real[c as usize].abs() > STEP * self.spacing).collect();
            back.iter().for_each(|&c| heights[c as usize] = real[c as usize]);
            look = back.iter().flat_map(|&c| self.around(c)).collect();
            look.sort_unstable();
            look.dedup();
        }
        let over = |c: u32| heights[c as usize];
        let mut cut = Cut { gone: Vec::new(), corners: Vec::new(), flat: 0, triangles: Vec::new(), open: Vec::new() };
        let first = self.corners.len() as u32;
        let mut number: HashMap<(u32, u32), u32> = HashMap::new();
        let mut slots: Vec<u32> = self.slots().filter(|&n| self.triangles[n as usize].iter().any(|&c| over(c) <= 0.0)).collect();
        slots.sort_unstable();
        if !slots.iter().any(|&n| self.triangles[n as usize].iter().any(|&c| over(c) < 0.0)) {
            return Err("nothing of the mesh is on that side".into());
        }
        for &n in &slots {
            let t = self.triangles[n as usize];
            if t.iter().all(|&c| over(c) <= 0.0) {
                continue;
            }
            let mut new = |a: u32, b: u32| {
                let (a, b) = (a.min(b), a.max(b));
                *number.entry((a, b)).or_insert_with(|| {
                    let (p, q) = (self.point(a), self.point(b));
                    let share = if a == b { 0.0 } else { over(a) / (over(a) - over(b)) };
                    let at: Vec3 = std::array::from_fn(|k| p[k] + (q[k] - p[k]) * share);
                    // Right into the plane, which one that is moved is not in.
                    let h = dot(minus(at, from), way);
                    cut.corners.push((a, b, share, std::array::from_fn(|k| at[k] - h * way[k])));
                    first + cut.corners.len() as u32 - 1
                })
            };
            // What is left of it has three or four corners.
            let mut left = Vec::with_capacity(4);
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if over(a) > 0.0 {
                    left.push(a);
                } else if over(a) == 0.0 {
                    left.push(new(a, a));
                }
                if over(a) * over(b) < 0.0 {
                    left.push(new(a, b));
                }
            }
            let place = |c: u32| if c < first { self.point(c) } else { cut.corners[(c - first) as usize].3 };
            match left[..] {
                [a, b, c] => cut.triangles.push([a, b, c]),
                // Along the shorter way across.
                [a, b, c, d] if length(minus(place(a), place(c))) <= length(minus(place(b), place(d))) => cut.triangles.extend([[a, b, c], [a, c, d]]),
                [a, b, c, d] => cut.triangles.extend([[a, b, d], [b, c, d]]),
                _ => {}
            }
        }
        if slots.len() == self.live && cut.triangles.is_empty() {
            return Err("nothing of the mesh would be left".into());
        }
        cut.gone = slots;
        cut.flat = cut.corners.len();
        cut.touching(first, |k| k * OFF * self.spacing, way);
        Ok(cut)
    }

    /// Cuts the mesh along a plane through a place, and takes away what is behind it, as one
    /// edit. `close` puts a flat end there.
    pub fn cut_flat(&mut self, from: Vec3, way: Vec3, close: bool) -> Result<(), String> {
        let cut = self.behind(from, way)?;
        let end = if close { End::Flat(normalize(way).map(|v| -v)) } else { End::Open };
        let mut trial = Trial::new(self);
        if let Err(e) = trial.cut(&cut, end) {
            trial.back(0);
            return Err(e);
        }
        trial.keep("Cut flat")?;
        self.take(&[], How::Replace);
        Ok(())
    }

    /// Takes away what is behind a plane, and puts what is before it there, mirrored.
    pub fn mirror(&mut self, from: Vec3, way: Vec3) -> Result<(), String> {
        let cut = self.behind(from, way)?;
        if cut.corners.is_empty() {
            return Err("the plane has to go through the mesh".into());
        }
        let way = normalize(way);
        let mut trial = Trial::new(self);
        if let Err(e) = trial.cut(&cut, End::Seam(way)).and_then(|first| trial.other_half(first..first + cut.flat as u32, from, way)) {
            trial.back(0);
            return Err(e);
        }
        trial.keep("Mirror")?;
        self.take(&[], How::Replace);
        Ok(())
    }
}

impl Trial<'_> {
    /// Returns the number of the first corner along the cut.
    fn cut(&mut self, cut: &Cut, end: End) -> Result<u32, String> {
        // Where the mesh was open before, the line of the cut has ends and goes round nothing.
        let mut ways: HashMap<u32, i32> = HashMap::new();
        for e in &cut.open {
            *ways.entry(e.0).or_default() += 1;
            *ways.entry(e.1).or_default() -= 1;
        }
        if matches!(end, End::Flat(_)) && ways.values().any(|n| *n != 0) {
            return Err("the mesh has a hole where it would be cut, so it cannot be closed there. Fill that first, or press Make Printable".into());
        }
        let first = self.w.corners.len() as u32;
        self.out(&cut.gone);
        for (i, &(a, b, t, at)) in cut.corners.iter().enumerate() {
            let at = self.free(at).ok_or("there is no room for the new edge")?;
            let mut new = between(self.w.corners[a as usize], self.w.corners[b as usize], t, at);
            if let (End::Seam(way), true) = (&end, i < cut.flat) {
                // It belongs to both halves, so it faces neither.
                let faces = direction(&new).map(f64::from);
                let over = dot(faces, *way);
                let faces: Vec3 = std::array::from_fn(|k| faces[k] - over * way[k]);
                if length(faces) > 0.05 {
                    new[1] = new[1] & 0xffff | folded(normalize(faces).map(|v| v as f32)) << 16;
                }
            }
            self.corner(new, at);
        }
        cut.triangles.iter().for_each(|t| self.triangle(*t));
        let (End::Flat(up), false) = (end, cut.open.is_empty()) else { return Ok(first) };
        let numbers: Vec<u32> = (first..first + cut.flat as u32).collect();
        // Where they are before they are rounded, as then they do not cross for that.
        let points: Vec<Vec3> = cut.corners[..cut.flat].iter().map(|c| c.3).collect();
        let edges: Vec<(u32, u32)> = cut.open.iter().map(|e| (e.0 - first, e.1 - first)).collect();
        let (triangles, inner) = caps(&points, &edges, up, self.w.spacing * 2.0).ok_or(ITSELF)?;
        // The colour of its edge.
        let look: [f32; 4] = std::array::from_fn(|k| if k < 3 { numbers.iter().map(|c| (self.w.corners[*c as usize][2] >> (8 * k) & 0xff) as f32).sum::<f32>() / numbers.len() as f32 } else { 0.0 });
        let looks = vec![look; inner.len()];
        self.put(&numbers, &Patch { points: inner, looks, triangles })?;
        self.joined_well(first..first + cut.flat as u32)?;
        Ok(first)
    }

    /// Whether each edge between these has one triangle at each side.
    fn joined_well(&self, flat: std::ops::Range<u32>) -> Result<(), String> {
        for a in flat.clone() {
            let mut ways: HashMap<u32, (i32, i32)> = HashMap::new();
            for n in self.w.around(a) {
                let t = self.w.triangles[n as usize];
                for (p, q) in (0..3).map(|k| (t[k], t[(k + 1) % 3])) {
                    if p == a && flat.contains(&q) {
                        ways.entry(q).or_default().0 += 1;
                    } else if q == a && flat.contains(&p) {
                        ways.entry(p).or_default().1 += 1;
                    }
                }
            }
            if ways.values().any(|w| *w != (1, 1)) {
                return Err(ITSELF.into());
            }
        }
        Ok(())
    }

    /// Mirrors all there is at a plane. These corners lie in it and are those of both halves.
    fn other_half(&mut self, flat: std::ops::Range<u32>, from: Vec3, way: Vec3) -> Result<(), String> {
        let slots: Vec<u32> = (0..self.w.triangles.len() as u32).filter(|&n| !self.w.gone[n as usize]).collect();
        let mut number: HashMap<u32, u32> = HashMap::new();
        for n in slots {
            let mut t = self.w.triangles[n as usize];
            for c in &mut t {
                if flat.contains(c) {
                    continue;
                }
                *c = match number.get(c) {
                    Some(there) => *there,
                    None => {
                        let (p, old) = (self.w.point(*c), self.w.corners[*c as usize]);
                        let far = dot(minus(p, from), way);
                        let [x, y, z] = self.free(std::array::from_fn(|k| p[k] - 2.0 * far * way[k])).ok_or("the other half would reach too far from the scan")?;
                        let faces = direction(&old).map(f64::from);
                        let along = dot(faces, way);
                        let faces: [f32; 3] = std::array::from_fn(|k| (faces[k] - 2.0 * along * way[k]) as f32);
                        let new = self.corner([x & 0xffff | y << 16, z & 0xffff | folded(faces) << 16, old[2], old[3] & 0xff | x >> 16 << 8 | y >> 16 << 16 | z >> 16 << 24], [x, y, z]);
                        number.insert(*c, new);
                        new
                    }
                };
            }
            self.triangle([t[0], t[2], t[1]]);
        }
        self.joined_well(flat)
    }
}

/// A corner at a place on the way between two: looks and way it faces are those of the nearer.
fn between(a: Corner, b: Corner, t: f64, [x, y, z]: [u32; 3]) -> Corner {
    let n = if t < 0.5 { a } else { b };
    [x & 0xffff | y << 16, z & 0xffff | n[1] & 0xffff_0000, n[2], n[3] & 0xff | x >> 16 << 8 | y >> 16 << 16 | z >> 16 << 24]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::tests::{sound, work};
    use crate::mesh::Mesh;
    use crate::problems::tests::{ball, balls, wrong_edges};

    /// What a closed mesh holds, in mm³.
    fn volume(mesh: &Mesh) -> f64 {
        let p = mesh.positions(0.5);
        mesh.triangles.iter().map(|t| t.map(|i| minus(p[i as usize], [100.0; 3]))).map(|[a, b, c]| dot(a, cross(b, c)) / 6.0).sum()
    }

    fn good(w: &mut Work, what: &str) {
        sound(w);
        let found: Vec<&str> = w.problems().iter().map(|p| p.why).collect();
        assert_eq!((wrong_edges(w.model().mesh()), found), (0, vec![]), "{what}");
    }

    #[test]
    fn a_ball_is_cut_and_closed_flat() {
        let whole = volume(&balls());
        for way in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [1.0, 2.0, 3.0], [-0.3, 0.7, 0.1]] {
            for far in [0.0, 7.3, -12.0] {
                let mut w = work(balls(), None);
                let old = w.live;
                let n = normalize(way);
                w.cut_flat(std::array::from_fn(|k| 100.0 + n[k] * far), way, true).unwrap();
                good(&mut w, &format!("{way:?} {far}"));
                // A slice of a ball, as it is known.
                let h: f64 = 20.0 - far;
                let share = h * h * (60.0 - h) / (4.0 * 8000.0);
                assert!((volume(w.model().mesh()) / whole - share).abs() < 0.003, "{way:?} {far}: {} {share}", volume(w.model().mesh()) / whole);
                let lowest = w.model().mesh().positions(0.5).iter().map(|p| dot(minus(*p, [100.0; 3]), n) - far).fold(f64::MAX, f64::min);
                assert!(lowest > -0.05, "{lowest}");
                assert!(w.count == 0 && w.about().undo.unwrap() == "Cut flat");
                w.go_to(0).unwrap();
                sound(&w);
                assert_eq!(w.live, old);
            }
        }
    }

    #[test]
    fn a_hollow_thing_gets_a_ring_and_what_is_in_it_a_disc() {
        // A ball with a hollow in it, and another ball in there.
        let mut mesh = balls();
        let from = mesh.triangles.len();
        ball(&mut mesh, [100.0; 3], 14.0, 28);
        mesh.triangles[from..].iter_mut().for_each(|t| t.swap(1, 2));
        ball(&mut mesh, [100.0; 3], 7.0, 14);
        let whole = volume(&mesh);
        let mut w = work(mesh, None);
        w.cut_flat([100.0; 3], [1.0, 0.2, 0.0], true).unwrap();
        good(&mut w, "ring");
        assert!((volume(w.model().mesh()) / whole - 0.5).abs() < 0.003);
    }

    #[test]
    fn half_a_ball_is_mirrored_to_a_whole_one() {
        let mut mesh = balls();
        // A bump on one side, which is on both then.
        let p = mesh.positions(0.5);
        for (c, p) in mesh.corners.iter_mut().zip(&p) {
            if p[0] > 117.0 {
                c[0] += 2 * 64;
            }
        }
        let whole = volume(&mesh);
        let mut w = work(mesh, None);
        w.mirror([100.0; 3], [1.0, 0.1, 0.0]).unwrap();
        good(&mut w, "mirror");
        let p = w.model().mesh().positions(0.5);
        let n = normalize([1.0, 0.1, 0.0]);
        for far in [1.0, -1.0] {
            assert!((p.iter().map(|p| dot(minus(*p, [100.0; 3]), n) * far).fold(0.0, f64::max) - 22.0).abs() < 0.3);
        }
        assert!(volume(w.model().mesh()) > whole);
        // Each corner has one on the other side.
        for q in p.iter().step_by(37) {
            let far = dot(minus(*q, [100.0; 3]), n);
            let other: Vec3 = std::array::from_fn(|k| q[k] - 2.0 * far * n[k]);
            assert!(p.iter().any(|o| length(minus(*o, other)) < 0.1));
        }
        w.go_to(0).unwrap();
        sound(&w);
        assert_eq!(w.mirror([150.0; 3], [-1.0, 0.0, 0.0]).unwrap_err(), "nothing of the mesh is on that side");
    }

    /// Triangles over a field of corners that high, closed below at z = 90.
    fn field(size: usize, high: impl Fn(usize, usize) -> f64) -> Mesh {
        let mut mesh = Mesh::default();
        let corner = |x: f64, y: f64, z: f64| -> Corner {
            let [x, y, z] = [x, y, z].map(|v| (v * PARTS as f64 / 0.5).round() as u32);
            [x & 0xffff | y << 16, z & 0xffff | folded([0.0, 0.0, 1.0]) << 16, 0x80_90a0, 40 | x >> 16 << 8 | y >> 16 << 16 | z >> 16 << 24]
        };
        let (n, at) = (size as u32 + 1, |i: usize| 80.0 + i as f64 * 0.5);
        for below in [false, true] {
            for (i, j) in (0..=size).flat_map(|i| (0..=size).map(move |j| (i, j))) {
                mesh.corners.push(corner(at(i), at(j), if below { 90.0 } else { high(i, j) }));
            }
        }
        let low = n * n;
        for (i, j) in (0..n - 1).flat_map(|i| (0..n - 1).map(move |j| (i, j))) {
            let [a, b, c, d] = [i * n + j, (i + 1) * n + j, (i + 1) * n + j + 1, i * n + j + 1];
            mesh.triangles.extend([[a, b, c], [a, c, d], [low + a, low + c, low + b], [low + a, low + d, low + c]]);
        }
        for k in 0..n - 1 {
            for (a, b) in [(k * n, (k + 1) * n), ((k + 1) * n - 1 + n, (k + 1) * n - 1), (k + 1, k), ((n - 1) * n + k, (n - 1) * n + k + 1)] {
                mesh.triangles.extend([[a, low + a, low + b], [a, low + b, b]]);
            }
        }
        mesh
    }

    /// The same numbers each time, from 0 to 1.
    fn chance(i: usize, j: usize) -> f64 {
        let mut x = (i as u64 * 73_856_093 ^ j as u64 * 19_349_663).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x ^= x >> 31;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        (x >> 32) as f64 / u32::MAX as f64
    }

    #[test]
    fn a_cut_right_in_an_uneven_surface_stays_closed() {
        for (what, noise) in [("fine", 0.3), ("mostly within what is moved", 0.18), ("rough", 1.2)] {
            let mesh = || field(60, |i, j| 100.0 + (chance(i, j) - 0.5) * noise);
            assert_eq!(wrong_edges(&mesh()), 0);
            for way in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [0.002, 0.001, -1.0]] {
                for which in ["cut", "mirror"] {
                    let mut w = work(mesh(), None);
                    let from = [95.0, 95.0, 100.0];
                    if which == "cut" { w.cut_flat(from, way, true) } else { w.mirror(from, way) }.unwrap_or_else(|e| panic!("{what} {way:?} {which}: {e}"));
                    sound(&w);
                    assert_eq!(wrong_edges(w.model().mesh()), 0, "{what} {way:?} {which}");
                    w.go_to(0).unwrap();
                    sound(&w);
                }
            }
        }
    }

    #[test]
    fn what_lies_in_the_plane_is_not_left_over() {
        let mut w = work(field(20, |i, j| 100.0 + (chance(i, j) - 0.5) * 0.14), None);
        assert_eq!(w.cut_flat([85.0, 85.0, 100.0], [0.0, 0.0, 1.0], true).unwrap_err(), "nothing of the mesh would be left");
        assert_eq!(w.cut_flat([85.0, 85.0, 100.0], [0.0, 0.0, -1.0], true).unwrap_err(), "nothing of the mesh is on that side");
        sound(&w);
    }

    #[test]
    fn rims_in_rims_are_filled_once() {
        let ring = |p: &[Flat], from: u32| -> (Vec<Vec3>, Vec<(u32, u32)>) {
            let n = p.len() as u32;
            (p.iter().map(|p| [-p[1], p[0], 5.0]).collect(), (0..n).map(|i| (from + i, from + (i + 1) % n)).collect())
        };
        let close = |rims: &[&[Flat]]| {
            let (mut points, mut edges) = (Vec::new(), Vec::new());
            for r in rims {
                let (p, e) = ring(r, points.len() as u32);
                points.extend(p);
                edges.extend(e);
            }
            let (triangles, new) = caps(&points, &edges, [0.0, 0.0, 1.0], 1.0)?;
            points.extend(new);
            Some(triangles.iter().map(|t| t.map(|i| points[i as usize])).map(|[a, b, c]| cross(minus(b, a), minus(c, a))[2] / 2.0).inspect(|a| assert!(*a > 0.0)).sum::<f64>())
        };
        let outer: &[Flat] = &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let (one, two): (&[Flat], &[Flat]) = (&[[6.0, 5.0], [5.0, 2.0], [4.0, 3.0]], &[[3.0, 7.0], [2.0, 6.0], [1.0, 7.5]]);
        let area = |r: &[Flat]| (0..r.len()).map(|i| (r[i], r[(i + 1) % r.len()])).map(|(a, b)| a[0] * b[1] - a[1] * b[0]).sum::<f64>() / 2.0;
        let whole = close(&[outer, one, two]).unwrap();
        assert!((whole - area(outer) - area(one) - area(two)).abs() < 1e-9, "{whole}");
        // Two that cross, and two over each other.
        let moved: Vec<Flat> = outer.iter().map(|p| [p[0] + 5.0, p[1] + 5.0]).collect();
        let less: Vec<Flat> = outer.iter().map(|p| [p[0] / 2.0 + 2.0, p[1] / 2.0 + 2.0]).collect();
        assert!(close(&[outer, &moved]).is_none() && close(&[outer, &less]).is_none());
        // A hole that touches its rim at a corner.
        let points: Vec<Vec3> = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [2.0, 5.0], [5.0, 2.0]].iter().map(|p: &Flat| [-p[1], p[0], 5.0]).collect();
        let (triangles, _) = caps(&points, &[(0, 1), (1, 2), (2, 3), (3, 0), (0, 4), (4, 5), (5, 0)], [0.0, 0.0, 1.0], 100.0).unwrap();
        assert_eq!(triangles.len(), 5);
    }

    /// As large as the foot of a large scan, with a hole at every dip.
    #[test]
    #[ignore = "takes a while in a program that is not optimized"]
    fn a_large_uneven_foot_does_not_take_long() {
        let mut w = work(field(400, |i, j| 100.0 + (chance(i, j) - 0.5) * 0.6), None);
        for (way, mirror) in [([0.0, 0.0, 1.0], false), ([0.0, 0.0, -1.0], false), ([0.0, 0.0, -1.0], true)] {
            let begun = std::time::Instant::now();
            if mirror { w.mirror([180.0, 180.0, 100.0], way) } else { w.cut_flat([180.0, 180.0, 100.0], way, true) }.unwrap();
            println!("{way:?} {mirror}: {} ms, {} triangles", begun.elapsed().as_millis(), w.live);
            assert_eq!(wrong_edges(w.model().mesh()), 0);
            w.go_to(0).unwrap();
        }
    }

    /// PLANE_SCAN=folder PLANE_OUT=folder: cuts at three heights and slopes, and mirrors.
    #[test]
    #[ignore = "needs a scan with a mesh"]
    fn planes_through_a_real_scan() {
        let (dir, out) = ["PLANE_SCAN", "PLANE_OUT"].map(|k| std::path::PathBuf::from(std::env::var(k).unwrap())).into();
        let made = crate::make::Made::load(&dir, Vec::new()).unwrap().unwrap();
        let mut w = Work::new(&made, None).unwrap();
        let kinds = |w: &mut Work| {
            let mut all: std::collections::BTreeMap<&str, usize> = Default::default();
            w.problems().iter().for_each(|p| *all.entry(p.why).or_default() += 1);
            all
        };
        let z: Vec<f64> = made.model.mesh().positions(w.spacing).iter().map(|p| w.level.apply(*p)[2]).collect();
        let (low, high) = z.iter().fold((f64::MAX, f64::MIN), |(l, h), z| (l.min(*z), h.max(*z)));
        let wrong = kinds(&mut w);
        println!("{} triangles, {low:.1} to {high:.1} mm high, {wrong:?}", w.live);
        let back = w.level.inverse();
        let middle = { let all: Vec<Vec3> = made.model.mesh().positions(w.spacing).into_iter().map(|p| w.level.apply(p)).filter(|p| p[2] > low + (high - low) * 0.4).collect(); let n = all.len() as f64; all.iter().fold([0.0; 3], |s, p| std::array::from_fn(|k| s[k] + p[k] / n)) };
        for (share, way) in [(0.3, [0.0, 0.0, 1.0]), (0.5, [0.2, 0.1, 1.0]), (0.7, [0.0, 0.0, -1.0]), (0.5, [1.0, 0.0, 0.0]), (0.01, [0.0, 0.0, 1.0]), (0.02, [0.0, 0.0, 1.0])] {
            let at = [middle[0], middle[1], low + (high - low) * share];
            let (from, to) = (back.apply(at), back.apply(std::array::from_fn(|k| at[k] + way[k])));
            for (name, which) in [("closed", 0), ("open", 1), ("mirrored", 2)] {
                let begun = std::time::Instant::now();
                let done = match which { 0 => w.cut_flat(from, minus(to, from), true), 1 => w.cut_flat(from, minus(to, from), false), _ => w.mirror(from, minus(to, from)) };
                let ms = begun.elapsed().as_millis();
                match done {
                    Ok(()) => {
                        let wrong = kinds(&mut w);
                        println!("{share} {way:?} {name}: {ms} ms, {} triangles, {} open, {wrong:?}", w.live, crate::finish::open_edges(w.model().mesh()).len());
                        std::fs::write(out.join(format!("plane {share} {:.0}{:.0} {name}.stl", way[0], way[2])), w.model().mesh().stl(w.spacing, &w.level)).unwrap();
                        w.go_to(0).unwrap();
                    }
                    Err(e) => println!("{share} {way:?} {name}: {ms} ms, {e}"),
                }
            }
        }
    }

    #[test]
    fn an_open_mesh_is_cut_but_not_closed() {
        let mut w = work(crate::edit::tests::sheet(60), None);
        let middle = w.point(30 * 60 + 30);
        assert!(w.cut_flat(middle, [1.0, 0.1, 0.0], true).unwrap_err().contains("has a hole"));
        assert_eq!(w.holds(), 0);
        sound(&w);
        let old = w.live;
        w.cut_flat(middle, [1.0, 0.1, 0.0], false).unwrap();
        sound(&w);
        assert!((old * 2 / 5..old * 3 / 5).contains(&w.live));
        // Mirrored it hangs together along the plane.
        w.go_to(0).unwrap();
        w.mirror(middle, [1.0, 0.1, 0.0]).unwrap();
        sound(&w);
        let found = w.problems();
        assert_eq!(found.iter().map(|p| p.why).collect::<Vec<_>>(), ["open"]);
    }
}
