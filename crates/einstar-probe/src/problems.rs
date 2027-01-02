//! Finds what is wrong with the mesh in work: holes, bad spots and loose bits.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::Vec3;
use crate::edit::Work;
use crate::finish::{length, minus, rims};
use crate::mesh::root;
use crate::planes::cross;
use crate::track::{dot, Pose};
use crate::volume::{steps, Corner};

/// A piece with less surface than this share of the largest is a loose bit.
pub const LOOSE: f64 = 0.01;
/// A triangle so many times as long as it is high is as thin as a needle.
const THIN: f64 = 100.0;
/// Two triangles that turn back more sharply than this at their edge lie on each other.
const FOLDED: f64 = 170.0;
/// Triangles that could run through each other are looked for in boxes of so many steps.
const BOX: u32 = 96;

/// The lowest and the highest corner of a box, in steps.
pub type Span = [[u32; 3]; 2];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum What {
    Hole,
    Bad,
    Loose,
}

impl What {
    pub const ALL: [What; 3] = [What::Hole, What::Bad, What::Loose];

    pub fn name(self) -> &'static str {
        ["hole", "bad", "loose"][self as usize]
    }

    /// What its repair is called.
    pub fn repair(self) -> &'static str {
        ["Fill hole", "Repair", "Remove loose bit"][self as usize]
    }
}

/// Something wrong with the mesh.
#[derive(Clone, Debug)]
pub struct Problem {
    /// Stays the same for as long as the problem is there, as nothing is ever renumbered.
    pub id: u64,
    pub what: What,
    pub why: &'static str,
    /// Where it is, in the space the scan is shown in.
    pub at: Vec3,
    /// How long the rim of a hole is, and how large the others are across, in mm.
    pub mm: f64,
    /// The corners around a hole.
    pub rim: Vec<u32>,
    /// The triangles of the others.
    pub slots: Vec<u32>,
}

impl Problem {
    pub fn json(&self) -> Value {
        let round = |v: f64| (v * 100.0).round() / 100.0;
        json!({ "id": self.id, "what": self.what.name(), "why": self.why, "at": self.at.map(round), "mm": round(self.mm), "triangles": self.slots.len() })
    }
}

/// The same after the mesh was put from one place to another.
pub fn moved(all: &[Problem], from: &Pose, to: &Pose) -> Vec<Problem> {
    let by = to.after(&from.inverse());
    all.iter().map(|p| Problem { at: by.apply(p.at), ..p.clone() }).collect()
}

fn sides(t: [u32; 3]) -> [(u32, u32); 3] {
    [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]
}

/// Which way `d` lies of the plane through `a`, `b` and `c`: exact, as corners are at whole steps.
fn side(a: [i64; 3], b: [i64; 3], c: [i64; 3], d: [i64; 3]) -> i128 {
    let from = |p: [i64; 3]| -> [i128; 3] { std::array::from_fn(|k| i128::from(p[k] - a[k])) };
    let (u, v, w) = (from(b), from(c), from(d));
    (w[0] * (u[1] * v[2] - u[2] * v[1]) + w[1] * (u[2] * v[0] - u[0] * v[2]) + w[2] * (u[0] * v[1] - u[1] * v[0])).signum()
}

/// Whether two triangles run through each other. Where they only touch, or share a corner, they
/// do not.
pub fn crossing(w: &Work, one: u32, two: u32) -> bool {
    w.faces().crossing(one, two)
}

/// Triangles between corners, of the mesh or of something that is to become a part of it.
#[derive(Clone, Copy)]
pub struct Faces<'a> {
    pub corners: &'a [Corner],
    pub triangles: &'a [[u32; 3]],
}

impl Work {
    /// All there is, the largest first: holes, then bad spots, then loose bits.
    pub fn problems(&mut self) -> Arc<Vec<Problem>> {
        if let Some(found) = &self.problems {
            return found.clone();
        }
        let pieces = self.pieces();
        let w = &*self;
        let of = |n: u32| pieces[w.triangles[n as usize][0] as usize];
        let (sizes, mut all) = w.loose_bits(&pieces);
        let largest = sizes.values().copied().fold(0.0, f64::max);
        let loose = |n: u32| sizes[&of(n)] < largest * LOOSE;
        // What is loose goes as a whole, whatever else is wrong with it.
        let (open, mut bad) = w.bad_edges();
        let crossed = w.crossed(&w.slots().collect::<Vec<_>>(), |_| true);
        bad.extend(crossed.iter().flat_map(|c| [(c.0, "crossing"), (c.1, "crossing")]));
        bad.retain(|b| !loose(b.0));
        all.extend(w.spots(bad, &crossed));
        let mut ids = HashSet::new();
        // A triangle too many or one turned round is no hole.
        let alone: HashSet<(u32, u32)> = open.iter().filter(|e| e.1).map(|e| e.0).collect();
        for rim in rims(&open.iter().map(|e| e.0).collect::<Vec<_>>()) {
            if !(0..rim.len()).any(|i| alone.contains(&(rim[i], rim[(i + 1) % rim.len()]))) {
                continue;
            }
            if sizes[&pieces[rim[0] as usize]] < largest * LOOSE {
                continue;
            }
            let p: Vec<Vec3> = rim.iter().map(|&c| w.point(c)).collect();
            let mm = (0..p.len()).map(|i| length(minus(p[i], p[(i + 1) % p.len()]))).sum();
            let middle = std::array::from_fn(|k| p.iter().map(|q| q[k]).sum::<f64>() / p.len() as f64);
            // Two holes can touch at a corner.
            let mut sorted = rim.clone();
            sorted.sort_unstable();
            let id = sorted.iter().map(|c| u64::from(*c) * 3).find(|i| ids.insert(*i)).unwrap_or_default();
            all.push(Problem { id, what: What::Hole, why: "open", at: w.level.apply(middle), mm, rim, slots: Vec::new() });
        }
        all.sort_by(|a, b| (a.what as u8).cmp(&(b.what as u8)).then(b.mm.total_cmp(&a.mm)).then(a.id.cmp(&b.id)));
        let all = Arc::new(all);
        self.problems = Some(all.clone());
        all
    }

    fn face(&self, slot: u32) -> Vec3 {
        let [a, b, c] = self.points(slot);
        cross(minus(b, a), minus(c, a))
    }

    /// The surface of each piece, and the pieces that are small.
    pub fn loose_bits(&self, pieces: &[u32]) -> (HashMap<u32, f64>, Vec<Problem>) {
        let areas: Vec<(u32, f64)> = self.slots().map(|n| (pieces[self.triangles[n as usize][0] as usize], length(self.face(n)) / 2.0)).collect();
        let mut sizes: HashMap<u32, f64> = HashMap::new();
        for same in areas.chunk_by(|a, b| a.0 == b.0) {
            *sizes.entry(same[0].0).or_default() += same.iter().map(|a| a.1).sum::<f64>();
        }
        let largest = sizes.values().copied().fold(0.0, f64::max);
        let mut small: HashMap<u32, Vec<u32>> = sizes.iter().filter(|s| *s.1 < largest * LOOSE).map(|s| (*s.0, Vec::new())).collect();
        if !small.is_empty() {
            for (n, a) in self.slots().collect::<Vec<_>>().into_iter().zip(&areas) {
                if let Some(all) = small.get_mut(&a.0) {
                    all.push(n);
                }
            }
        }
        let all = small.into_iter().map(|(piece, slots)| self.spot(u64::from(piece) * 3 + 2, What::Loose, "loose", slots));
        (sizes, all.collect())
    }

    fn spot(&self, id: u64, what: What, why: &'static str, slots: Vec<u32>) -> Problem {
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in slots.iter().flat_map(|&n| self.points(n)) {
            (0..3).for_each(|k| (low[k], high[k]) = (low[k].min(p[k]), high[k].max(p[k])));
        }
        // On the surface, which the middle of the box need not be.
        let middle: Vec3 = std::array::from_fn(|k| (low[k] + high[k]) / 2.0);
        let near = slots.iter().map(|&n| self.middle(n)).min_by(|a, b| length(minus(*a, middle)).total_cmp(&length(minus(*b, middle))));
        Problem { id, what, why, at: self.level.apply(near.unwrap_or(middle)), mm: length(minus(high, low)), rim: Vec::new(), slots }
    }

    /// What is wrong with the shape of a triangle: as thin as a needle, or folded back onto
    /// the one beside it.
    pub fn misshapen(&self, n: u32) -> Option<&'static str> {
        let (t, p, own) = (self.triangles[n as usize], self.points(n), self.face(n));
        let longest = (0..3).map(|k| length(minus(p[k], p[(k + 1) % 3]))).fold(0.0, f64::max);
        if length(own) * THIN <= longest * longest {
            return Some("thin");
        }
        let folded = sides(t).into_iter().any(|(a, b)| {
            self.around(a).filter(|o| sides(self.triangles[*o as usize]).contains(&(b, a))).any(|o| {
                let other = self.face(o);
                length(cross(own, other)).atan2(dot(own, other)) > FOLDED.to_radians()
            })
        });
        folded.then_some("folded")
    }

    /// Edges without a partner, the way a filling goes, sorted, and whether there is only one
    /// triangle at each; and the triangles at edges that are not right, or that have a wrong shape.
    fn bad_edges(&self) -> (Vec<((u32, u32), bool)>, Vec<(u32, &'static str)>) {
        let found: Vec<(Option<((u32, u32), bool)>, Option<(u32, &'static str)>)> = self
            .slots()
            .flat_map_iter(|n| {
                let t = self.triangles[n as usize];
                let mut why = self.misshapen(n);
                let mut open = [None; 3];
                for (k, (a, b)) in sides(t).into_iter().enumerate() {
                    let (mut on, mut back, mut first) = (0, 0, true);
                    for o in self.around(a) {
                        for s in sides(self.triangles[o as usize]) {
                            if s == (a, b) {
                                on += 1;
                                first &= o >= n;
                            } else if s == (b, a) {
                                back += 1;
                            }
                        }
                    }
                    if on > 1 || back > 1 {
                        why = Some(if on == 2 && back == 0 { "flipped" } else { "crowded" });
                    }
                    // One of them tells for all that go this way.
                    if on > back && first {
                        open[k] = Some(((b, a), on - back, on == 1));
                    }
                }
                let open = open.into_iter().flatten().flat_map(|(e, count, alone)| (0..count).map(move |_| (Some((e, alone)), None)));
                open.chain(why.map(|why| (None, Some((n, why)))))
            })
            .collect();
        let mut open: Vec<((u32, u32), bool)> = found.iter().filter_map(|f| f.0).collect();
        open.sort_unstable();
        (open, found.into_iter().filter_map(|f| f.1).collect())
    }

    fn faces(&self) -> Faces<'_> {
        Faces { corners: &self.corners, triangles: &self.triangles }
    }

    pub fn span(&self, slot: u32) -> Span {
        self.faces().span(slot)
    }

    /// See `Faces::crossed`.
    pub fn crossed(&self, slots: &[u32], asked: impl Fn(u32) -> bool + Sync) -> Vec<(u32, u32)> {
        self.faces().crossed(slots, asked)
    }

    /// Puts bad triangles that touch or run through each other together.
    pub fn spots(&self, mut bad: Vec<(u32, &'static str)>, crossed: &[(u32, u32)]) -> Vec<Problem> {
        bad.sort_by_key(|b| b.0);
        bad.dedup_by_key(|b| b.0);
        let at: HashMap<u32, u32> = (0..).zip(&bad).map(|(i, b)| (b.0, i)).collect();
        let mut parent: Vec<u32> = (0..bad.len() as u32).collect();
        let mut join = |a: u32, b: u32| {
            let (a, b) = (root(&mut parent, a), root(&mut parent, b));
            parent[a.max(b) as usize] = a.min(b);
        };
        let mut first: HashMap<u32, u32> = HashMap::new();
        for (i, b) in (0..).zip(&bad) {
            self.triangles[b.0 as usize].iter().for_each(|c| join(i, *first.entry(*c).or_insert(i)));
        }
        for (a, b) in crossed {
            if let (Some(a), Some(b)) = (at.get(a), at.get(b)) {
                join(*a, *b);
            }
        }
        let mut groups: HashMap<u32, Vec<u32>> = HashMap::new();
        (0..bad.len() as u32).for_each(|i| groups.entry(root(&mut parent, i)).or_default().push(i));
        groups.into_iter().map(|(first, all)| {
            // The gravest of them gives it its name.
            let rank = |why: &str| ["crowded", "flipped", "crossing", "folded", "thin"].iter().position(|w| *w == why);
            let why = all.iter().map(|&i| bad[i as usize].1).min_by_key(|w| rank(w)).unwrap_or("thin");
            self.spot(u64::from(bad[first as usize].0) * 3 + 1, What::Bad, why, all.iter().map(|&i| bad[i as usize].0).collect())
        }).collect()
    }

    /// The pieces that have fewer triangles than this or are smaller across than so many mm,
    /// but never the largest. Also tells how many pieces those are.
    pub fn stray(&mut self, triangles: usize, mm: f64) -> (Vec<u32>, usize) {
        let pieces = self.pieces();
        let mut all: HashMap<u32, (usize, [Vec3; 2])> = HashMap::new();
        let low_high = |c: Corner| -> Vec3 { crate::mesh::position(&c, self.spacing) };
        for n in self.slots().collect::<Vec<_>>() {
            let t = self.triangles[n as usize];
            let (count, [low, high]) = all.entry(pieces[t[0] as usize]).or_insert((0, [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]]));
            *count += 1;
            for p in t.map(|c| low_high(self.corners[c as usize])) {
                (0..3).for_each(|k| (low[k], high[k]) = (low[k].min(p[k]), high[k].max(p[k])));
            }
        }
        let largest = all.iter().max_by_key(|a| (a.1.0, std::cmp::Reverse(*a.0))).map(|a| *a.0);
        all.retain(|piece, (count, [low, high])| Some(*piece) != largest && (*count < triangles || length(minus(*high, *low)) < mm));
        (self.slots().filter(|&n| all.contains_key(&pieces[self.triangles[n as usize][0] as usize])).collect(), all.len())
    }
}

impl Faces<'_> {
    fn crossing(&self, one: u32, two: u32) -> bool {
        let (s, t) = (self.triangles[one as usize], self.triangles[two as usize]);
        let at = |c: u32| steps(&self.corners[c as usize]).map(i64::from);
        let through = |s: [u32; 3], t: [u32; 3]| {
            let p = t.map(at);
            sides(s).into_iter().any(|(a, b)| {
                if t.contains(&a) || t.contains(&b) {
                    return false;
                }
                let (q, r) = (at(a), at(b));
                if side(p[0], p[1], p[2], q) * side(p[0], p[1], p[2], r) >= 0 {
                    return false;
                }
                // Right through an edge or a corner counts as well.
                let round = [0, 1, 2].map(|k| side(q, r, p[k], p[(k + 1) % 3]));
                round.iter().all(|v| *v >= 0) || round.iter().all(|v| *v <= 0)
            })
        };
        through(s, t) || through(t, s)
    }

    /// The box around a triangle, in steps.
    pub fn span(&self, slot: u32) -> Span {
        let p = self.triangles[slot as usize].map(|c| steps(&self.corners[c as usize]));
        [std::array::from_fn(|k| p[0][k].min(p[1][k]).min(p[2][k])), std::array::from_fn(|k| p[0][k].max(p[1][k]).max(p[2][k]))]
    }

    /// Pairs of these triangles that run through each other, those with at least one that is
    /// asked for.
    pub fn crossed(&self, slots: &[u32], asked: impl Fn(u32) -> bool + Sync) -> Vec<(u32, u32)> {
        // Each goes by boxes that are about as large as it is, so none is in many.
        let level = |[low, high]: &Span| {
            let wide = (0..3).map(|k| high[k] - low[k]).max().unwrap_or(0);
            (0..).find(|l| wide <= (2 * BOX) << l).unwrap_or(0)
        };
        let cells = |l: u32, span: Span| {
            let [low, high] = span.map(|p| p.map(|v| u64::from(v / (BOX << l))));
            (low[2]..=high[2]).flat_map(move |z| (low[1]..=high[1]).flat_map(move |y| (low[0]..=high[0]).map(move |x| u64::from(l) << 56 | z << 36 | y << 18 | x)))
        };
        // Its number twice, plus one for those that are smaller than the box.
        let mut boxes: Vec<(u64, u64)> = slots.par_iter().flat_map_iter(|&n| { let s = self.span(n); cells(level(&s), s).map(move |c| (c, u64::from(n) * 2)) }).collect();
        let wide: HashSet<u64> = boxes.par_iter().map(|b| b.0).filter(|c| c >> 56 > 0).collect();
        if !wide.is_empty() {
            let mut levels: Vec<u32> = wide.iter().map(|c| (c >> 56) as u32).collect();
            levels.sort_unstable();
            levels.dedup();
            let (levels, wide) = (&levels, &wide);
            let small: Vec<(u64, u64)> = slots.par_iter().flat_map_iter(|&n| {
                let s = self.span(n);
                let own = level(&s);
                levels.iter().filter(move |l| **l > own).flat_map(move |l| cells(*l, s)).filter(|c| wide.contains(c)).map(move |c| (c, u64::from(n) * 2 + 1))
            }).collect();
            boxes.extend(small);
        }
        boxes.par_sort_unstable();
        let some: Vec<&[(u64, u64)]> = boxes.chunk_by(|a, b| a.0 == b.0).filter(|c| c.len() > 1).collect();
        let pairs = |same: &&[(u64, u64)]| {
            // Those as large as the box first. Two smaller ones meet in a smaller box.
            let mut its: Vec<(bool, u32, Span)> = same.iter().map(|s| (s.1 & 1 == 1, (s.1 / 2) as u32, self.span((s.1 / 2) as u32))).collect();
            its.sort_by_key(|i| i.0);
            let own = its.iter().take_while(|i| !i.0).count();
            let of = |i: usize| {
                let (_, n, a) = its[i];
                let hit = |(_, m, b): &&(bool, u32, Span)| (0..3).all(|k| a[0][k] <= b[1][k] && b[0][k] <= a[1][k]) && (asked(n) || asked(*m)) && self.crossing(n, *m);
                its[i + 1..].iter().filter(hit).map(|(_, m, _)| (n.min(*m), n.max(*m))).collect::<Vec<_>>()
            };
            if its.len() > 1000 { (0..own).into_par_iter().flat_map_iter(of).collect() } else { (0..own).flat_map(of).collect::<Vec<_>>() }
        };
        let mut pairs: Vec<(u32, u32)> = some.par_iter().with_min_len(64).flat_map_iter(pairs).collect();
        pairs.par_sort_unstable();
        pairs.dedup();
        pairs
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::edit::tests::{placed, work};
    use crate::edit::How;
    use crate::fill::Follow;
    use crate::mesh::Mesh;

    /// A closed ball around a place, both in mm, of six times `side` by `side` squares.
    pub fn ball(mesh: &mut Mesh, middle: Vec3, radius: f64, side: i32) {
        let mut number: HashMap<[i32; 3], u32> = HashMap::new();
        let n = side;
        for face in 0..6 {
            let mut at = |x: i32, y: i32| {
                let flat = [2 * x - n, 2 * y - n, if face < 3 { n } else { -n }];
                // Turned so that all faces look outwards.
                let flat = if face < 3 { flat } else { [flat[1], flat[0], flat[2]] };
                let q: [i32; 3] = std::array::from_fn(|k| flat[(k + 3 - face as usize % 3) % 3]);
                *number.entry(q).or_insert_with(|| {
                    let way = q.map(|v| (f64::from(v) / f64::from(n) * std::f64::consts::FRAC_PI_4).tan());
                    let l = length(way);
                    let p: [u32; 3] = std::array::from_fn(|k| ((middle[k] + way[k] / l * radius) * 64.0).round() as u32);
                    mesh.corners.push([p[0] | p[1] << 16, p[2] | crate::mesh::folded(way.map(|v| (v / l) as f32)) << 16, 0x80_90a0, 40]);
                    mesh.corners.len() as u32 - 1
                })
            };
            for (x, y) in (0..n * n).map(|i| (i % n, i / n)) {
                let [a, b, c, d] = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
                mesh.triangles.extend([[a, b, c], [b, d, c]]);
            }
        }
    }

    pub fn balls() -> Mesh {
        let mut mesh = Mesh { corners: Vec::new(), triangles: Vec::new() };
        ball(&mut mesh, [100.0; 3], 20.0, 40);
        mesh
    }

    /// Edges that do not have exactly one triangle each way, counted apart from the rest.
    pub fn wrong_edges(mesh: &Mesh) -> usize {
        let mut count: HashMap<(u32, u32), i32> = HashMap::new();
        mesh.triangles.iter().flat_map(|t| sides(*t)).for_each(|s| *count.entry(s).or_default() += 1);
        count.iter().filter(|((a, b), n)| **n != 1 || count.get(&(*b, *a)) != Some(&1)).count()
    }

    fn told(w: &mut Work) -> Vec<(What, &'static str)> {
        w.problems().iter().map(|p| (p.what, p.why)).collect()
    }

    /// The farthest any corner is from a ball of 20 mm.
    fn off(mesh: &Mesh) -> f64 {
        mesh.positions(0.5).iter().map(|p| (length(minus(*p, [100.0; 3])) - 20.0).abs()).fold(0.0, f64::max)
    }

    #[test]
    fn a_good_mesh_has_no_problems() {
        let mut w = work(balls(), None);
        assert_eq!((wrong_edges(w.model().mesh()), told(&mut w)), (0, vec![]));
    }

    #[test]
    fn everything_wrong_is_found_and_repaired() {
        let mut mesh = balls();
        let way = |mesh: &Mesh, t: [u32; 3]| minus(mesh.positions(0.5)[t[0] as usize], [100.0; 3]).map(|v| v / 20.0);
        let near = |mesh: &Mesh, to: Vec3| (0..mesh.triangles.len()).max_by(|a, b| dot(way(mesh, mesh.triangles[*a]), to).total_cmp(&dot(way(mesh, mesh.triangles[*b]), to))).unwrap();
        // A corner drawn right through the ball and out at the other side, a triangle turned
        // round, one that is there twice, a hole, and a small ball inside.
        let places = mesh.positions(0.5);
        let pulled = (0..places.len()).max_by(|a, b| places[*a][0].total_cmp(&places[*b][0])).unwrap();
        mesh.corners[pulled][0] = mesh.corners[pulled][0] & 0xffff_0000 | 78 * 64;
        let turned = near(&mesh, [0.0, 1.0, 0.0]);
        mesh.triangles[turned].swap(0, 1);
        let twice = mesh.triangles[near(&mesh, [0.0, 0.0, 1.0])];
        mesh.triangles.push(twice);
        let middle = near(&mesh, [0.0, -1.0, 0.0]);
        let around = mesh.positions(0.5)[mesh.triangles[middle][0] as usize];
        let places = mesh.positions(0.5);
        mesh.triangles.retain(|t| t.iter().all(|i| length(minus(places[*i as usize], around)) > 3.0));
        ball(&mut mesh, [100.0; 3], 1.5, 4);
        let old = mesh.triangles.len();

        let mut w = work(mesh, None);
        let found = told(&mut w);
        assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), [What::Hole, What::Bad, What::Bad, What::Bad, What::Loose], "{found:?}");
        for why in ["crossing", "flipped", "crowded"] {
            assert!(found.iter().any(|f| f.1 == why), "{why} {found:?}");
        }
        let all = w.problems();
        assert!(length(minus(all[0].at, w.level.apply(around))) < 2.0 && (18.0..35.0).contains(&all[0].mm), "{:?}", all[0].json());
        // One of them alone.
        let mended = w.repair(&all[..1], Follow::Curve, &mut |_| true).unwrap();
        assert_eq!((mended.done, &mended.failed[..]), (1, &[][..]));
        let left: Vec<u64> = w.problems().iter().map(|p| p.id).collect();
        assert_eq!(left, all[1..].iter().map(|p| p.id).collect::<Vec<_>>());
        assert!(w.count > 50 && w.about().undo.unwrap() == "Fill hole");
        // Stopped after two more, which takes those back as well.
        let all = w.problems();
        let (before, mut asked) = (w.model().mesh().triangles.clone(), 0);
        assert_eq!(w.repair(&all, Follow::Curve, &mut |_| { asked += 1; asked < 3 }).unwrap_err(), crate::refine::STOPPED);
        crate::edit::tests::sound(&w);
        assert!(w.holds() == 1 && w.model().mesh().triangles == before && w.problems().iter().map(|p| p.id).eq(all.iter().map(|p| p.id)));
        // Also during the last one.
        assert_eq!(w.repair(&all[..1], Follow::Curve, &mut |share| share < 1.0).unwrap_err(), crate::refine::STOPPED);
        assert!(w.holds() == 1 && w.model().mesh().triangles == before);
        // And then the rest.
        let mended = w.repair(&all, Follow::Curve, &mut |_| true).unwrap();
        assert_eq!((mended.done, &mended.failed[..]), (4, &[][..]));
        crate::edit::tests::sound(&w);
        assert_eq!((told(&mut w), wrong_edges(w.model().mesh())), (vec![], 0));
        println!("{:.3} mm off", off(w.model().mesh()));
        assert!(off(w.model().mesh()) < 0.15);
        w.go_to(0).unwrap();
        crate::edit::tests::sound(&w);
        assert_eq!((w.live, told(&mut w)), (old, found));
    }

    #[test]
    fn what_is_chosen_is_erased_and_the_surface_goes_on() {
        // A bump on the ball.
        let mut mesh = balls();
        let places = mesh.positions(0.5);
        for (c, p) in mesh.corners.iter_mut().zip(&places) {
            if p[2] > 119.0 {
                c[1] += 2 * 64;
            }
        }
        let before = mesh.corners.clone();
        let mut w = work(mesh, None);
        let top = w.level.apply([100.0, 100.0, 122.0]);
        // With a part left out in the middle, which goes as well.
        let chosen = w.near(&[top], 9.0, false);
        w.take(&chosen, How::Replace);
        let inner = w.near(&[top], 1.5, false);
        w.take(&inner, How::Remove);
        assert!(!inner.is_empty() && w.count == chosen.len() - inner.len());
        let mended = w.erase(Follow::Curve, &mut |_| true).unwrap();
        assert_eq!((mended.done, mended.failed.len()), (1, 0));
        crate::edit::tests::sound(&w);
        assert_eq!((wrong_edges(w.model().mesh()), told(&mut w)), (0, vec![]));
        println!("{:.3} mm off after it was erased", off(w.model().mesh()));
        assert!(off(w.model().mesh()) < 0.35);
        // Nothing of the rest has moved.
        let kept = w.model().mesh().corners.iter().filter(|c| before.contains(c)).count();
        assert!(kept > before.len() * 8 / 10);
        // A mesh that ends somewhere is not closed there.
        let mut w = work(crate::edit::tests::sheet(60), None);
        let at = w.point(30);
        let chosen = w.near(&[w.level.apply(at)], 5.0, true);
        w.take(&chosen, How::Replace);
        assert!(w.erase(Follow::Slope, &mut |_| true).unwrap_err().contains("edge of the mesh"));
        assert!(w.holds() == 0 && w.count == chosen.len());
        // With a place in the middle only that one is done, and the other stays chosen.
        let all = (0..w.triangles.len() as u32).map(|n| w.middle(n)).fold([0.0; 3], |s, p| std::array::from_fn(|k| s[k] + p[k] / w.triangles.len() as f64));
        let inside = w.near(&[w.level.apply(all)], 3.0, true);
        w.take(&inside, How::Add);
        assert!(w.count == chosen.len() + inside.len());
        let mended = w.erase(Follow::Slope, &mut |_| true).unwrap();
        assert!(mended.done == 1 && mended.failed.len() == 1 && w.all_chosen() == chosen);
        crate::edit::tests::sound(&w);
    }

    #[test]
    fn a_long_hole_is_bridged_and_what_is_left_filled() {
        let mut w = work(balls(), None);
        // A slit over the top.
        let slit: Vec<u32> = w.slots().filter(|&n| { let p = minus(w.middle(n), [100.0; 3]); p[2] > 10.0 && p[1].abs() < 3.0 }).collect();
        w.take(&slit, How::Replace);
        w.delete().unwrap();
        // Corners that only touch make tiny holes beside the long one.
        let all = w.problems();
        let before = all.len();
        let rim = &all[0].rim;
        let near = |to: Vec3| (0..rim.len()).min_by(|a, b| length(minus(w.point(rim[*a]), to)).total_cmp(&length(minus(w.point(rim[*b]), to)))).unwrap();
        let ends = [near([100.0, 97.0, 119.8]), near([100.0, 103.0, 119.8])];
        let rim = rim.clone();
        w.bridge(&rim, ends, 4.0).unwrap();
        let all = w.problems();
        assert!(all.len() == before + 1 && all.iter().all(|p| p.what == What::Hole) && all[1].mm > 15.0);
        for p in all.iter() {
            w.fill_hole(&p.rim, Follow::Slope).unwrap();
        }
        crate::edit::tests::sound(&w);
        assert_eq!((wrong_edges(w.model().mesh()), told(&mut w)), (0, vec![]));
        println!("{:.3} mm off with a bridge", off(w.model().mesh()));
        assert!(off(w.model().mesh()) < 0.5);
    }

    /// How long it all takes on a real mesh. EDIT_SCAN is the folder of a copy of a scan that
    /// has one, EDIT_COPIES how many of it to put above each other for a larger one.
    #[test]
    #[ignore = "needs a scan"]
    fn on_a_real_scan() {
        let dir = std::path::PathBuf::from(std::env::var("EDIT_SCAN").unwrap());
        let _unused = std::fs::remove_file(dir.join(crate::history::FILE));
        let took = |name: &str, what: &mut dyn FnMut()| {
            let from = std::time::Instant::now();
            what();
            println!("{name:>28} {:>7.0} ms", from.elapsed().as_secs_f64() * 1000.0);
        };
        let mut made = crate::make::Made::load(&dir, Vec::new()).unwrap().unwrap();
        let copies: u32 = std::env::var("EDIT_COPIES").map_or(1, |v| v.parse().unwrap());
        if copies > 1 {
            let one = made.model.mesh();
            let high = |c: &Corner| crate::volume::steps(c)[2];
            let (low, top) = (one.corners.iter().map(high).min().unwrap(), one.corners.iter().map(high).max().unwrap());
            let mut mesh = Mesh::default();
            for i in 0..copies {
                let first = mesh.corners.len() as u32;
                mesh.corners.extend(one.corners.iter().map(|c| {
                    let z = high(c) - low + 64 + i * (top - low + 320);
                    [c[0], z & 0xffff | c[1] & 0xffff_0000, c[2], c[3] & 0x00ff_ffff | z >> 16 << 24]
                }));
                mesh.triangles.extend(one.triangles.iter().map(|t| t.map(|c| c + first)));
            }
            made = crate::make::Made::test(crate::parts::Model::finished(mesh, made.model.spacing, made.model.level, crate::parts::next_version()));
        }
        let old = placed(made.model.mesh());
        let (wrong, open) = (wrong_edges(made.model.mesh()), crate::finish::open_edges(made.model.mesh()).len());
        println!("{} triangles, {wrong} edges not right, {open} open", made.model.triangles);
        let mut w = None;
        took("got ready", &mut || w = Some(Work::new(&made, Some(&dir)).unwrap()));
        let mut w = w.unwrap();
        // A place in the middle with nothing open near it.
        let n = w.triangles.len() as u32;
        let p = (0..1000).map(|i| w.middle(i * (n / 1000))).fold([0.0; 3], |s, p| std::array::from_fn(|k| s[k] + p[k] / 1000.0));
        let rim: Vec<Vec3> = w.problems().iter().flat_map(|p| p.rim.iter().map(|c| w.point(*c)).collect::<Vec<_>>()).collect();
        let free = |n: &u32| !rim.iter().any(|r| length(minus(*r, w.middle(*n))) < 12.0);
        let at = (0..n).step_by(50).filter(free).min_by(|a, b| length(minus(w.middle(*a), p)).total_cmp(&length(minus(w.middle(*b), p)))).unwrap_or(0);
        let here = w.level.apply(w.middle(at));
        let mut all = Vec::new();
        took("a step of the brush", &mut || { all = w.near(&[here], 5.0, false); w.take(&all, How::Add); });
        took("the same right through", &mut || { all = w.near(&[here, here.map(|v| v + 3.0)], 5.0, true); w.take(&all, How::Add); });
        println!("{} chosen", w.count);
        took("one ring more", &mut || { let more = w.ring(None); w.take(&more, How::Add); });
        took("flat area", &mut || { all = w.flat(at, 15.0); w.take(&all, How::Add); });
        took("all the others", &mut || { all = w.slots().filter(|&n| !w.chosen[n as usize]).collect(); w.take(&all, How::Replace); });
        took("nothing", &mut || { w.take(&[], How::Replace); });
        took("whole piece", &mut || { all = w.whole_pieces(&[at]); });
        all = w.near(&[here], 5.0, false);
        w.take(&all, How::Replace);
        took("delete", &mut || w.delete().unwrap());
        took("undo", &mut || w.go_to(0).unwrap());
        took("redo", &mut || w.go_to(1).unwrap());
        took("undo", &mut || w.go_to(0).unwrap());
        w.take(&all, How::Replace);
        took("erase and fill", &mut || match w.erase(Follow::Curve, &mut |_| true) {
            Ok(m) => println!("{m:?}"),
            Err(e) => println!("not erased: {e}"),
        });
        w.go_to(0).unwrap();
        let mut found = w.problems();
        w.problems = None;
        took("problems", &mut || found = w.problems());
        let mut kinds: std::collections::BTreeMap<(&str, &str), usize> = Default::default();
        found.iter().for_each(|p| *kinds.entry((p.what.name(), p.why)).or_default() += 1);
        println!("{kinds:?}");
        let some: Vec<Problem> = found.iter().filter(|p| p.what != What::Hole || p.mm <= 100.0).cloned().collect();
        took("repair all", &mut || {
            let m = w.repair(&some, Follow::Curve, &mut |_| true).unwrap();
            println!("{} repaired, {} not: {:?}", m.done, m.failed.len(), m.failed.iter().take(5).collect::<Vec<_>>());
        });
        let after = w.problems();
        let mut kinds: std::collections::BTreeMap<(&str, &str), usize> = Default::default();
        after.iter().for_each(|p| *kinds.entry((p.what.name(), p.why)).or_default() += 1);
        let mesh = w.model().mesh();
        let now = (wrong_edges(mesh), crate::finish::open_edges(mesh).len());
        println!("left {kinds:?}, {} edges not right, {} open", now.0, now.1);
        // A bad spot at the end of the scan can leave a few edges more there, but no hole more.
        let holes = |all: &[Problem]| all.iter().filter(|p| p.what == What::Hole).count();
        assert!(now.0 <= wrong && now.1 <= open + open / 50 && holes(&after) <= holes(&found));
        took("undo all", &mut || w.go_to(0).unwrap());
        assert!(placed(w.model().mesh()) == old);
        if let Ok(out) = std::env::var("EDIT_OUT") {
            w.go_to(usize::MAX).unwrap();
            std::fs::write(out, w.model().mesh().stl(0.5, &w.level)).unwrap();
        }
    }

    #[test]
    fn large_triangles_are_checked_as_well() {
        let mut mesh = balls();
        // Three hundred slanted ones far larger than the ball, of which two go through it.
        for i in 0..300u32 {
            let by = if i < 2 { 100 + i } else { 200 + i } * 64;
            let at = |x: u32, y: u32, z: u32| [x * 64 | (y * 64 + by) << 16, z * 64 | 0x8080 << 16, 0, 1];
            let first = mesh.corners.len() as u32;
            mesh.corners.extend([at(2, 0, 2), at(450, 1, 100), at(100, 2, 450)]);
            mesh.triangles.push([first, first + 1, first + 2]);
        }
        let small = mesh.triangles.len() as u32 - 300;
        let w = work(mesh, None);
        // With threads of its own: those of all would wait here for the other tests.
        let own = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let begun = std::time::Instant::now();
        let pairs = own.install(|| w.crossed(&w.slots().collect::<Vec<_>>(), |_| true));
        let took = begun.elapsed();
        println!("{} pairs in {took:.1?}", pairs.len());
        // The same as each against each.
        let all: Vec<u32> = (0..w.triangles.len() as u32).collect();
        let meets = |a: Span, b: Span| (0..3).all(|k| a[0][k] <= b[1][k] && b[0][k] <= a[1][k]);
        let (w, all) = (&w, &all);
        let mut slow: Vec<(u32, u32)> = all[small as usize..].par_iter().flat_map_iter(|&n| all[..n as usize].iter().filter(move |&&m| meets(w.span(n), w.span(m)) && crossing(w, n, m)).map(move |&m| (m, n)).collect::<Vec<_>>()).collect();
        slow.sort_unstable();
        assert!(pairs.len() > 50 && pairs == slow && took.as_secs() < 5);
        assert!(w.crossed(all, |n| n >= small + 2).is_empty());
    }

    #[test]
    fn a_repair_closes_only_the_hole_it_is_for() {
        // A triangle with one corner at the end of the sheet goes: the hole touches the end there.
        let side = 40;
        let mut mesh = crate::edit::tests::sheet(side);
        let end = |c: u32| c / side == side - 1;
        let n = (0..mesh.triangles.len()).find(|&n| { let t = mesh.triangles[n]; t.contains(&((side - 1) * side + 20)) && t.iter().filter(|c| end(**c)).count() == 1 }).unwrap();
        mesh.triangles.remove(n);
        let mut w = work(mesh, None);
        let found = w.problems();
        let (hole, other): (Vec<&Problem>, Vec<&Problem>) = found.iter().partition(|p| p.rim.len() == 3);
        assert!(hole.len() == 1 && other.len() == 1, "{:?}", told(&mut w));
        let hole = hole[0].clone();
        assert_eq!(w.repair(&[hole], Follow::Curve, &mut |_| true).unwrap().done, 1);
        let left = w.problems();
        assert!(left.len() == 1 && left[0].rim.len() == 4 * (side as usize - 1), "{:?}", told(&mut w));
    }

    #[test]
    fn surfaces_that_touch_are_parted() {
        // Two balls that have an edge in common, each whole without the other.
        let mut mesh = balls();
        let half = mesh.triangles.len();
        ball(&mut mesh, [140.5, 100.0, 100.0], 20.0, 40);
        let places = mesh.positions(0.5);
        let nearest = |range: std::ops::Range<usize>, to: Vec3| range.min_by(|a, b| length(minus(places[*a], to)).total_cmp(&length(minus(places[*b], to)))).unwrap() as u32;
        let count = places.len();
        let (a, b) = (nearest(0..count / 2, [120.0, 100.0, 100.0]), nearest(count / 2..count, [120.5, 100.0, 100.0]));
        let (a2, b2) = (nearest(0..count / 2, [120.0, 100.8, 100.0]), nearest(count / 2..count, [120.5, 100.8, 100.0]));
        assert!(mesh.triangles.iter().any(|t| t.contains(&a) && t.contains(&a2)) && mesh.triangles.iter().any(|t| t.contains(&b) && t.contains(&b2)));
        mesh.triangles[half..].iter_mut().flatten().for_each(|i| *i = if *i == b { a } else if *i == b2 { a2 } else { *i });
        let mesh = crate::edit::tests::used(mesh);
        let mut w = work(mesh, None);
        let all = w.problems();
        assert!(all.len() == 1 && all[0].why == "crowded", "{:?}", told(&mut w));
        assert_eq!(w.repair(&all, Follow::Curve, &mut |_| true).unwrap().done, 1);
        crate::edit::tests::sound(&w);
        assert_eq!((told(&mut w), wrong_edges(w.model().mesh()), w.live), (vec![], 0, 2 * half));
        w.go_to(0).unwrap();
        assert_eq!(told(&mut w), [(What::Bad, "crowded")]);
    }

    #[test]
    fn stray_bits_by_size() {
        let mut mesh = balls();
        ball(&mut mesh, [130.0, 100.0, 100.0], 2.0, 4);
        ball(&mut mesh, [70.0, 100.0, 100.0], 3.0, 2);
        let mut w = work(mesh, None);
        assert_eq!(w.stray(0, 0.0), (vec![], 0));
        let (slots, pieces) = w.stray(50, 0.0);
        assert_eq!((slots.len(), pieces), (48, 1));
        assert_eq!(w.stray(0, 7.5).0.len(), 192);
        assert_eq!(w.stray(0, 11.0).0.len(), 240);
        // The largest stays whatever is asked for.
        assert_eq!(w.stray(usize::MAX, 1e9).1, 2);
    }
}
