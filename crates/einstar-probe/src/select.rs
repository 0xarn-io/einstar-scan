//! Ways to pick triangles of a mesh: what a brush went over, what an outline goes round, a
//! loose piece, a flat area. Places are in the space the scan is shown in, in mm.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::edit::{Work, NONE};
use crate::finish::{length, minus};
use crate::make::nearest;
use crate::mesh::direction;
use crate::planes::normalize;
use crate::track::dot;

/// Pixels across an outline, each way at most.
const PICTURE: usize = 1024;
/// As far as this from a point, in mm, something of the mesh is looked for.
pub const NEAR: f64 = 10.0;

impl Work {
    /// The tiles with something in this box in grid space.
    fn in_box(&self, low: Vec3, high: Vec3) -> impl Iterator<Item = &[u32]> + Clone {
        let spacing = self.spacing;
        let meets = move |s: &[[u32; 3]; 2]| (0..3).all(|k| f64::from(s[0][k]) * spacing <= high[k] && f64::from(s[1][k]) * spacing >= low[k]);
        self.tiles.iter().filter(move |t| meets(&t.span)).map(|t| &t.slots[..])
    }

    fn off(&self, p: Vec3, slot: u32) -> f64 {
        length(minus(p, nearest(p, self.points(slot))))
    }

    /// The triangle closest to a point, if there is one within so many mm.
    pub fn at(&self, p: Vec3, within: f64) -> Option<u32> {
        self.at_grid(self.level.inverse().apply(p), within)
    }

    fn at_grid(&self, p: Vec3, within: f64) -> Option<u32> {
        let mut reach = (4.0 * self.spacing).min(within);
        loop {
            let (low, high) = (p.map(|v| v - reach), p.map(|v| v + reach));
            let all = self.in_box(low, high).flatten().copied();
            let found = all.map(|n| (self.off(p, n), n)).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|f| f.0 <= reach);
            if found.is_some() || reach >= within {
                return found.map(|f| f.1);
            }
            reach = (reach * 4.0).min(within);
        }
    }

    /// What lies within `radius` of a line through these points. Without `through` only what
    /// hangs together there with the surface at the points: not the other side of a wall.
    pub fn near(&self, line: &[Vec3], radius: f64, through: bool) -> Vec<u32> {
        let back = self.level.inverse();
        let line: Vec<Vec3> = line.iter().map(|p| back.apply(*p)).collect();
        let Some(&first) = line.first() else { return Vec::new() };
        let low = line.iter().fold(first, |a, b| std::array::from_fn(|k| a[k].min(b[k]))).map(|v| v - radius);
        let high = line.iter().fold(first, |a, b| std::array::from_fn(|k| a[k].max(b[k]))).map(|v| v + radius);
        let pieces: Vec<[Vec3; 2]> = if line.len() == 1 { vec![[first; 2]] } else { line.windows(2).map(|w| [w[0], w[1]]).collect() };
        let close = |p: Vec3, pieces: &[&[Vec3; 2]]| pieces.iter().any(|&&[a, b]| {
            let (way, to) = (minus(b, a), minus(p, a));
            let t = (dot(to, way) / dot(way, way).max(1e-12)).clamp(0.0, 1.0);
            let off: Vec3 = std::array::from_fn(|k| to[k] - way[k] * t);
            dot(off, off) <= radius * radius
        });
        let tiles: Vec<&[u32]> = self.in_box(low, high).collect();
        let mut picked: Vec<u32> = tiles.par_iter().flat_map(|t| t.par_chunks(256)).flat_map_iter(|some| {
            let p: Vec<Vec3> = some.iter().map(|&n| self.middle(n)).collect();
            let ends = |k: usize| p.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |s, q| (s.0.min(q[k]), s.1.max(q[k])));
            let ends = [ends(0), ends(1), ends(2)];
            // Of a long line only what comes near these.
            let near: Vec<&[Vec3; 2]> = pieces.iter().filter(|[a, b]| (0..3).all(|k| a[k].min(b[k]) - radius <= ends[k].1 && a[k].max(b[k]) + radius >= ends[k].0)).collect();
            some.iter().copied().zip(p).filter(|(_, p)| close(*p, &near)).map(|(n, _)| n).collect::<Vec<_>>()
        }).collect();
        // With a small brush on a coarse mesh at least the one that was hit.
        let seeds: Vec<u32> = line.iter().filter_map(|p| self.at_grid(*p, radius)).collect();
        picked.extend(&seeds);
        if through {
            picked.sort_unstable();
            picked.dedup();
            return picked;
        }
        let mut open = vec![false; self.triangles.len()];
        picked.iter().for_each(|&n| open[n as usize] = true);
        self.spread(seeds, |n| std::mem::take(&mut open[n as usize]))
    }

    /// Goes on from these triangles over common edges, to those that may be taken, and takes each once.
    fn spread(&self, seeds: Vec<u32>, mut may: impl FnMut(u32) -> bool) -> Vec<u32> {
        let mut out: Vec<u32> = seeds.into_iter().filter(|&n| may(n)).collect();
        let mut at = 0;
        while let Some(&n) = out.get(at) {
            at += 1;
            out.extend(self.beside(n).filter(|&b| may(b)));
        }
        out
    }

    /// What lies in a box along the axes of the space the scan is shown in.
    pub fn inside(&self, [low, high]: [Vec3; 2]) -> Vec<u32> {
        self.slots().filter(|&n| {
            let p = self.level.apply(self.middle(n));
            (0..3).all(|k| (low[k]..=high[k]).contains(&p[k]))
        }).collect()
    }

    /// The loose pieces these triangles belong to.
    pub fn whole_pieces(&mut self, of: &[u32]) -> Vec<u32> {
        let pieces = self.pieces();
        let mut wanted = vec![false; self.corners.len()];
        of.iter().for_each(|&n| wanted[pieces[self.triangles[n as usize][0] as usize] as usize] = true);
        self.slots().filter(|&n| wanted[pieces[self.triangles[n as usize][0] as usize] as usize]).collect()
    }

    /// The way the surface faces at a triangle: smoother than the triangle itself, which
    /// follows the noise of the scanner.
    pub fn facing(&self, slot: u32) -> Vec3 {
        let all = self.triangles[slot as usize].map(|c| direction(&self.corners[c as usize]).map(f64::from));
        normalize(std::array::from_fn(|k| all[0][k] + all[1][k] + all[2][k]))
    }

    /// The area around a triangle that faces the same way, up to so many degrees.
    pub fn flat(&self, from: u32, degrees: f64) -> Vec<u32> {
        // The way most of it faces near there.
        let mut near = vec![from];
        for _ in 0..4 {
            near.extend(near.iter().flat_map(|&n| self.beside(n)).collect::<Vec<_>>());
            near.sort_unstable();
            near.dedup();
        }
        let way = normalize(near.iter().map(|&n| self.facing(n)).fold([0.0; 3], |s, n| std::array::from_fn(|k| s[k] + n[k])));
        let (least, mut seen) = (degrees.to_radians().cos(), vec![false; self.triangles.len()]);
        self.spread(vec![from], |n| !std::mem::replace(&mut seen[n as usize], true) && (n == from || dot(self.facing(n), way) >= least))
    }

    /// The area around a triangle up to where the surface turns by more than so many degrees
    /// from one triangle to the next.
    pub fn smooth(&self, from: u32, degrees: f64) -> Vec<u32> {
        let (least, mut seen) = (degrees.to_radians().cos(), vec![false; self.triangles.len()]);
        seen[from as usize] = true;
        let mut out = vec![from];
        let mut at = 0;
        while let Some(&n) = out.get(at) {
            at += 1;
            let way = self.facing(n);
            out.extend(self.beside(n).filter(|&b| dot(self.facing(b), way) >= least && !std::mem::replace(&mut seen[b as usize], true)));
        }
        out
    }

    /// Triangles that are not chosen, next to those that are: one ring, or up to so many mm away.
    pub fn ring(&self, mm: Option<f64>) -> Vec<u32> {
        let chosen = self.all_chosen();
        let Some(mm) = mm else {
            let mut all: Vec<u32> = chosen.iter().flat_map(|&n| self.triangles[n as usize]).flat_map(|c| self.around(c)).filter(|&n| !self.chosen[n as usize]).collect();
            all.sort_unstable();
            all.dedup();
            return all;
        };
        let far = self.away(self.seam(&chosen), mm, false);
        self.reached(&far, |t, far| t.iter().all(|c| far.contains_key(c)), false)
    }

    /// Triangles that are chosen, next to those that are not: one ring, or up to so many mm in.
    pub fn edge(&self, mm: Option<f64>) -> Vec<u32> {
        let chosen = self.all_chosen();
        let seam = self.seam(&chosen);
        let far = match mm {
            Some(mm) => self.away(seam, mm, true),
            None => seam.into_iter().map(|c| (c, 0.0)).collect(),
        };
        // Short of the full distance, so that growing again comes out where it was.
        let most = mm.map_or(f64::INFINITY, |mm| mm - 1e-9);
        self.reached(&far, |t, far| t.iter().any(|c| far.get(c).is_some_and(|d| *d < most)), true)
    }

    /// Corners where chosen triangles meet others. Where the mesh ends nothing is met.
    fn seam(&self, chosen: &[u32]) -> Vec<u32> {
        let mut all: Vec<u32> = chosen.iter().flat_map(|&n| self.triangles[n as usize]).filter(|&c| self.around(c).any(|n| !self.chosen[n as usize])).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// The triangles at the corners in `far` that are chosen or are not, and for which `take` holds.
    fn reached(&self, far: &HashMap<u32, f64>, take: impl Fn(&[u32; 3], &HashMap<u32, f64>) -> bool, chosen: bool) -> Vec<u32> {
        let mut all: Vec<u32> = far.keys().flat_map(|&c| self.around(c)).filter(|&n| self.chosen[n as usize] == chosen && take(&self.triangles[n as usize], far)).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// How far it is along edges to the corners around these, up to so many mm, through
    /// triangles that are chosen or through the others.
    fn away(&self, from: Vec<u32>, most: f64, chosen: bool) -> HashMap<u32, f64> {
        // Whole numbers can be sorted.
        let rank = |mm: f64| (mm * 1e6) as u64;
        let mut far: HashMap<u32, f64> = from.iter().map(|&c| (c, 0.0)).collect();
        let mut queue: BinaryHeap<Reverse<(u64, u32)>> = from.into_iter().map(|c| Reverse((0, c))).collect();
        while let Some(Reverse((at, c))) = queue.pop() {
            let so_far = far[&c];
            if at > rank(so_far) {
                continue;
            }
            for n in self.around(c).filter(|&n| self.chosen[n as usize] == chosen) {
                for other in self.triangles[n as usize].into_iter().filter(|&o| o != c) {
                    let there = so_far + length(minus(self.point(c), self.point(other)));
                    if there <= most && far.get(&other).is_none_or(|d| there < *d) {
                        far.insert(other, there);
                        queue.push(Reverse((rank(there), other)));
                    }
                }
            }
        }
        far
    }

    /// What an outline on a view goes round. `view` takes the space the scan is shown in to the picture,
    /// column by column, and the outline is in it, from -1 to 1 both ways. Without `through`
    /// only what can be seen there.
    pub fn outlined(&self, view: &[f64; 16], outline: &[[f64; 2]], through: bool) -> Vec<u32> {
        let Some(frame) = Frame::new(view, outline) else { return Vec::new() };
        let placed: Vec<[f32; 3]> = self.corners.par_iter().map(|c| frame.place(self.level.apply(crate::mesh::position(c, self.spacing)))).collect();
        let of = |n: u32| self.triangles[n as usize].map(|c| placed[c as usize]);
        let [w, h] = frame.size;
        let middle = |t: [[f32; 3]; 3]| -> [f32; 3] { std::array::from_fn(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0) };
        let pixel = |p: [f32; 3]| (p[2] > 0.0 && p[0] >= 0.0 && p[1] >= 0.0 && p[0] < w as f32 && p[1] < h as f32).then(|| p[1] as usize * w + p[0] as usize);
        let within = |n: &u32| pixel(middle(of(*n))).is_some_and(|i| frame.mask[i]);
        if through {
            return self.slots().filter(within).collect();
        }
        // The nearest triangle at every pixel; the third number is greater when it is nearer.
        let pixels: Vec<AtomicU64> = (0..w * h).map(|_| AtomicU64::new(0)).collect();
        self.slots().for_each(|n| {
            let [a, b, c] = of(n);
            let ends = |k: usize| (a[k].min(b[k]).min(c[k]), a[k].max(b[k]).max(c[k]));
            let ((left, right), (top, bottom)) = (ends(0), ends(1));
            // Behind the eye, or with a corner there; those are not drawn in the window either.
            if [a, b, c].iter().any(|p| p[2] <= 0.0) || right < 0.0 || bottom < 0.0 || left >= w as f32 || top >= h as f32 {
                return;
            }
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area == 0.0 {
                return;
            }
            for y in top.max(0.0) as usize..=bottom.min(h as f32 - 1.0) as usize {
                for x in left.max(0.0) as usize..=right.min(w as f32 - 1.0) as usize {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let side = |a: [f32; 3], b: [f32; 3]| ((b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0])) / area;
                    let (wa, wb, wc) = (side(b, c), side(c, a), side(a, b));
                    if wa >= -1e-4 && wb >= -1e-4 && wc >= -1e-4 {
                        // Numbers above zero sort the same way as their bits.
                        let z = (wa * a[2] + wb * b[2] + wc * c[2]).max(0.0);
                        pixels[y * w + x].fetch_max(u64::from(z.to_bits()) << 32 | u64::from(n), Ordering::Relaxed);
                    }
                }
            }
        });
        let pixels: Vec<u64> = pixels.into_iter().map(AtomicU64::into_inner).collect();
        let mut seen = vec![false; self.triangles.len()];
        pixels.iter().filter(|p| **p != 0).for_each(|p| seen[(p & u64::from(NONE)) as usize] = true);
        let mm = |z: f32| frame.mm(z);
        // Behind the edge of something some get a pixel, too. A surface that is seen from its
        // back has nothing beside it that looks here.
        let visible = |n: u32| self.looks_to(&frame, n) || self.turned(&frame, n) < -0.1 && !self.beside(n).any(|b| self.looks_to(&frame, b));
        self.slots()
            .filter(within)
            .filter(|&n| {
                if seen[n as usize] {
                    return visible(n);
                }
                // Too small for a pixel of its own: then it has to lie with the one that is seen there.
                let p = middle(of(n));
                let there = pixels[pixel(p).expect("within")];
                if there == 0 {
                    return self.looks_to(&frame, n);
                }
                let (z, other) = (f32::from_bits((there >> 32) as u32), there as u32);
                let way = self.facing(other);
                // A pixel takes in more of the depth the more the surface leans.
                let lean = frame.lean(self, other).min(8.0);
                let deeper = mm(p[2]) - mm(z);
                deeper <= 1.5 * self.spacing + 2.0 * frame.pixel(z) * lean && (deeper <= 0.0 || dot(self.facing(n), way) > 0.0) && self.looks_to(&frame, n)
            })
            .collect()
    }
}

impl Work {
    /// How far something at a triangle that faces this way is turned to the eye: 1 straight to
    /// it, 0 seen from the side, below that from the back.
    fn toward(&self, frame: &Frame, slot: u32, way: Vec3) -> f64 {
        let eye = frame.to_eye(self.level.apply(self.points(slot)[0]));
        dot(crate::calibration::mul(&self.level.r, way), eye) / (length(way) * length(eye)).max(1e-12)
    }

    fn turned(&self, frame: &Frame, slot: u32) -> f64 {
        let p = self.points(slot);
        self.toward(frame, slot, crate::planes::cross(minus(p[1], p[0]), minus(p[2], p[0])))
    }

    /// Whether a triangle is turned to the eye, or at least all of the surface at its corners:
    /// single triangles of a rough surface can be turned away.
    fn looks_to(&self, frame: &Frame, slot: u32) -> bool {
        let own = self.turned(frame, slot);
        // The ways at corners are kept in steps of about a hundredth.
        own > 0.0 || own > -0.3 && self.triangles[slot as usize].iter().all(|c| self.toward(frame, slot, direction(&self.corners[*c as usize]).map(f64::from)) > 0.02)
    }
}

/// The part of a view an outline is in, as a picture.
struct Frame {
    /// Rows for across, down and the nearness, each to be divided by the last.
    rows: [[f64; 4]; 4],
    size: [usize; 2],
    /// Which pixels are inside the outline.
    mask: Vec<bool>,
    /// The size of a pixel in mm, at one mm of distance if things further away look smaller.
    step: f64,
    perspective: bool,
    /// How many mm one of the last row is.
    scale: f64,
    /// Where the eye looks, in the space the scan is shown in.
    ahead: Vec3,
    /// Where it is, if things further away look smaller.
    eye: Option<Vec3>,
}

impl Frame {
    fn new(view: &[f64; 16], outline: &[[f64; 2]]) -> Option<Self> {
        if outline.len() < 3 || outline.iter().flatten().chain(view).any(|v| !v.is_finite()) {
            return None;
        }
        let row = |r: usize| -> [f64; 4] { std::array::from_fn(|c| view[4 * c + r]) };
        let (x, y, w) = (row(0), row(1), row(3));
        let three = |r: [f64; 4]| [r[0], r[1], r[2]];
        let perspective = length(three(w)) > 1e-9;
        // Without a depth of its own the view is along what is square to both.
        let ahead = if perspective { normalize(three(w)) } else { normalize(crate::planes::cross(three(y), three(x))) };
        let low = [0, 1].map(|k| outline.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min));
        let high = [0, 1].map(|k| outline.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max));
        // The one place where across, up and the distance are all nothing.
        let eye = perspective.then(|| {
            let (a, b, c) = (three(x), three(y), three(w));
            let (bc, ca, ab) = (crate::planes::cross(b, c), crate::planes::cross(c, a), crate::planes::cross(a, b));
            let all = dot(a, bc);
            std::array::from_fn(|k| -(x[3] * bc[k] + y[3] * ca[k] + w[3] * ab[k]) / all)
        });
        // Pixels are as wide as they are high on the surface, not in the numbers of the view.
        let long = [length(three(x)), length(three(y))];
        let wide = [0, 1].map(|k| (high[k] - low[k]) / long[k].max(1e-12));
        let pixel = wide[0].max(wide[1]) / PICTURE as f64;
        if pixel.is_nan() || pixel <= 0.0 {
            return None;
        }
        let size = [0, 1].map(|k| ((wide[k] / pixel).ceil() as usize).clamp(1, PICTURE));
        let k = [0, 1].map(|k| size[k] as f64 / (high[k] - low[k]).max(1e-12));
        // To pixels: (v / w - low) * k, which is (v - low * w) * k / w.
        let to = |r: [f64; 4], n: usize| std::array::from_fn(|c| (r[c] - low[n] * w[c]) * k[n]);
        // 1 / w is even across a triangle in the picture; without perspective so is the depth itself.
        let deep = if perspective { [0.0, 0.0, 0.0, 1.0] } else { [-ahead[0], -ahead[1], -ahead[2], 1e5] };
        let rows = [to(x, 0), to(y, 1), deep, w];
        let points: Vec<[f64; 2]> = outline.iter().map(|p| [(p[0] - low[0]) * k[0], (p[1] - low[1]) * k[1]]).collect();
        let mut mask = vec![false; size[0] * size[1]];
        mask.par_chunks_mut(size[0]).enumerate().for_each(|(row, line)| {
            let y = row as f64 + 0.5;
            let mut cuts: Vec<f64> = (0..points.len())
                .filter_map(|i| {
                    let (a, b) = (points[i], points[(i + 1) % points.len()]);
                    ((a[1] > y) != (b[1] > y)).then(|| a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
                })
                .collect();
            cuts.sort_unstable_by(f64::total_cmp);
            for c in cuts.as_chunks::<2>().0 {
                let wide = line.len() as f64;
                let end = |v: f64| (v - 0.5).ceil().clamp(0.0, wide) as usize;
                line[end(c[0])..end(c[1]).max(end(c[0]))].fill(true);
            }
        });
        Some(Frame { rows, size, mask, step: pixel, perspective, scale: length(three(w)).recip(), ahead, eye })
    }

    /// Pixels, and a number that is greater the nearer; not above zero behind the eye.
    fn place(&self, p: Vec3) -> [f32; 3] {
        let at = |r: &[f64; 4]| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3];
        let w = at(&self.rows[3]);
        if w <= 1e-9 {
            return [0.0, 0.0, -1.0];
        }
        [0, 1, 2].map(|k| (at(&self.rows[k]) / w) as f32)
    }

    fn to_eye(&self, p: Vec3) -> Vec3 {
        self.eye.map_or(self.ahead.map(|v| -v), |e| minus(e, p))
    }

    /// How far away that is in mm, from some place that is the same for all.
    fn mm(&self, z: f32) -> f64 {
        if self.perspective { self.scale / f64::from(z) } else { -f64::from(z) }
    }

    /// The size of a pixel there in mm.
    fn pixel(&self, z: f32) -> f64 {
        if self.perspective { self.step / f64::from(z) } else { self.step }
    }

    /// How much deeper a triangle gets for each mm across.
    fn lean(&self, work: &Work, slot: u32) -> f64 {
        let way = crate::calibration::mul(&work.level.r, work.facing(slot));
        let square = dot(way, self.ahead).abs().max(1e-3);
        (1.0 - square * square).max(0.0).sqrt() / square
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::tests::{sheet, work};
    use crate::edit::How;
    use crate::mesh::Mesh;
    use crate::volume::Corner;

    /// A box of 40 x 30 x 20 mm around the origin of the space the scan is shown in, with corners every mm,
    /// each side with corners of its own.
    fn block() -> Work {
        let size = [40u32, 30, 20];
        let mut mesh = Mesh::default();
        for k in 0..3 {
            let (a, b) = ((k + 1) % 3, (k + 2) % 3);
            for far in [false, true] {
                let first = mesh.corners.len() as u32;
                let mut way = [0.0f32; 3];
                way[k] = if far { 1.0 } else { -1.0 };
                for v in 0..=size[b] {
                    for u in 0..=size[a] {
                        let mut at = [0u32; 3];
                        (at[a], at[b], at[k]) = (u, v, if far { size[k] } else { 0 });
                        // 0.5 mm spacing, the middle of the box at 50 mm.
                        let s = [0, 1, 2].map(|i| (100 - size[i] + 2 * at[i]) * 32);
                        mesh.corners.push([s[0] | s[1] << 16, s[2] | crate::mesh::folded(way) << 16, 0, 20]);
                    }
                }
                let n = |u: u32, v: u32| first + v * (size[a] + 1) + u;
                for (u, v) in (0..size[b]).flat_map(|v| (0..size[a]).map(move |u| (u, v))) {
                    let two = [[n(u, v), n(u + 1, v), n(u + 1, v + 1)], [n(u, v), n(u + 1, v + 1), n(u, v + 1)]];
                    mesh.triangles.extend(if far { two } else { two.map(|[a, b, c]| [a, c, b]) });
                }
            }
        }
        // The sides meet in the same corners, which then face in between.
        let mut first: HashMap<[u32; 3], u32> = HashMap::new();
        let mut one = Vec::new();
        for (i, c) in (0u32..).zip(&mesh.corners) {
            one.push(*first.entry(crate::volume::steps(c)).or_insert(i));
        }
        let mut ways = vec![[0.0f32; 3]; mesh.corners.len()];
        for (c, &o) in mesh.corners.iter().zip(&one) {
            let d = direction(c);
            (0..3).for_each(|k| ways[o as usize][k] += d[k]);
        }
        mesh.corners.iter_mut().zip(&ways).for_each(|(c, w)| if w != &[0.0; 3] { c[1] = c[1] & 0xffff | crate::mesh::folded(*w) << 16 });
        mesh.triangles.iter_mut().flatten().for_each(|i| *i = one[*i as usize]);
        let mut w = work(mesh, None);
        w.level = crate::track::Pose { t: [-50.0; 3], ..Default::default() };
        w
    }

    /// From a place towards the origin with things further away smaller, and from far away.
    fn views(eye: Vec3) -> [[f64; 16]; 2] {
        let ahead = normalize(eye.map(|v| -v));
        let right = normalize(crate::planes::cross(ahead, [0.0, 0.0, 1.0]));
        let up = crate::planes::cross(right, ahead);
        let rows = |a: [f64; 4], b: [f64; 4], c: [f64; 4], d: [f64; 4]| std::array::from_fn(|i| [a, b, c, d][i % 4][i / 4]);
        let row = |v: Vec3, k: f64| [v[0] * k, v[1] * k, v[2] * k, -dot(v, eye) * k];
        [rows(row(right, 2.0), row(up, 2.0), [0.0; 4], row(ahead, 1.0)), rows(row(right, 0.02), row(up, 0.02), [0.0; 4], [0.0, 0.0, 0.0, 1.0])]
    }

    const ALL: [[f64; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];

    #[test]
    fn an_outline_picks_what_can_be_seen_or_all_behind_it() {
        let w = block();
        for view in views([300.0, 200.0, 150.0]) {
            // Three of the six sides can be seen.
            let seen = w.outlined(&view, &ALL, false);
            let hidden: Vec<(Vec3, Vec3)> = seen.iter().map(|&n| (w.facing(n), w.level.apply(w.middle(n)))).filter(|(f, _)| f.iter().all(|v| *v < 0.5)).collect();
            assert!(hidden.is_empty(), "{hidden:?}");
            assert_eq!(seen.len(), 2 * (40 * 30 + 30 * 20 + 20 * 40));
            assert!(seen.iter().all(|&n| dot(w.facing(n), [3.0, 2.0, 1.5]) > 0.0 || w.facing(n).iter().any(|v| *v > 0.5)));
            assert_eq!(w.outlined(&view, &ALL, true).len(), w.live);
        }
        // Straight on, a ring of an outline with a bay in it: only what is inside counts.
        let [near, far] = views([0.0, 0.0, 500.0].map(|v: f64| v + 1e-9));
        let bay = [[-0.2, -0.2], [0.2, -0.2], [0.2, 0.2], [0.0, 0.0], [-0.2, 0.2]];
        for (view, mm) in [(near, 490.0 / 2.0), (far, 50.0)] {
            let picked = w.outlined(&view, &bay, false);
            let area = picked.len() as f64 / 2.0;
            let wanted = 0.12 * mm * mm;
            // Seen from further away than the box is wide it is all in view.
            if wanted < 1000.0 {
                assert!((area / wanted - 1.0).abs() < 0.05, "{area} of {wanted}");
            }
            assert!(picked.iter().all(|&n| w.level.apply(w.middle(n))[2] > 9.9));
        }
        assert!(w.outlined(&near, &[[0.0, 0.0], [1.0, 1.0]], true).is_empty() && w.outlined(&[f64::NAN; 16], &ALL, true).is_empty());
        assert!(w.outlined(&near, &[[0.5, 0.5]; 5], true).is_empty());
    }

    #[test]
    fn a_thin_wall_keeps_its_other_side() {
        // Two sheets half a millimetre apart, facing away from each other, with triangles far
        // smaller than a pixel.
        let side = 400u32;
        let one = |z: u32, way: f32| -> Vec<Corner> { (0..side * side).map(|i| [(i % side * 2 + 3200) | (i / side * 2 + 3200) << 16, z | crate::mesh::folded([0.0, 0.0, way]) << 16, 0, 9]).collect() };
        let plain = sheet(side).triangles;
        let corners = [one(3232, 1.0), one(3200, -1.0)].concat();
        let triangles = plain.iter().copied().chain(plain.iter().map(|[a, b, c]| [a + side * side, c + side * side, b + side * side])).collect();
        let mut w = work(Mesh { corners, triangles }, None);
        w.level = crate::track::Pose { t: [-56.25, -56.25, -50.25], ..Default::default() };
        let outline = ALL.map(|p| p.map(|v| v * 0.9));
        for view in views([60.0, 20.0, 400.0]) {
            let picked = w.outlined(&view, &outline, false);
            // Of the other one only the end that sticks out.
            let front = picked.iter().filter(|&&n| n < plain.len() as u32).count();
            assert!(front == plain.len() && picked.len() - front < 10 * side as usize, "{front} {}", picked.len());
        }
        // So does a brush, unless it is to go through.
        let brush = |through| w.near(&[[0.0, 0.0, 0.25], [2.0, 0.0, 0.25]], 1.0, through);
        assert!(brush(false).iter().all(|&n| n < plain.len() as u32));
        assert!(brush(true).len() > brush(false).len() * 9 / 5);
        // A line with round ends, in mm².
        let area = brush(false).len() as f64 / 2.0 * (2.0f64 / 64.0).powi(2);
        assert!((area - (4.0 + std::f64::consts::PI)).abs() < 0.2, "{area}");
    }

    #[test]
    fn flat_and_smooth_areas_end_where_the_surface_turns() {
        let mut w = block();
        let top = w.at([3.0, 4.0, 10.0], NEAR).unwrap();
        for picked in [w.flat(top, 20.0), w.smooth(top, 10.0)] {
            // All of the top but its edge, where corners face in between.
            assert!((38 * 28 * 2..=40 * 30 * 2).contains(&picked.len()), "{}", picked.len());
            assert!(picked.iter().all(|&n| w.level.apply(w.middle(n))[2] > 9.9));
        }
        assert_eq!(w.smooth(top, 90.0).len(), w.live);
        assert_eq!(w.whole_pieces(&[top]).len(), w.live);
        assert!(w.at([3.0, 4.0, 25.0], NEAR).is_none() && w.at([3.0, 4.0, 19.0], NEAR).is_some());
        let half = w.inside([[-100.0; 3], [100.0, 100.0, 0.0]]);
        assert_eq!(half.len(), 2 * (40 * 30 + 2 * 10 * (40 + 30)));
    }

    #[test]
    fn grows_and_shrinks() {
        let mut w = work(sheet(200), None);
        let middle = w.level.apply(w.point(100 * 200 + 100));
        let seed = w.near(&[middle], 10.0, false);
        w.take(&seed, How::Replace);
        let before = w.all_chosen();
        // A ring on and off again.
        w.take(&w.ring(None), How::Add);
        let more = w.count;
        assert!(more > before.len());
        w.take(&w.edge(None), How::Remove);
        assert!(before.iter().all(|&n| w.chosen[n as usize]) && w.count <= more);
        // By mm the area grows as a circle does, along a surface that is not quite flat.
        w.take(&before, How::Replace);
        let size = |w: &Work| (w.about().area / std::f64::consts::PI).sqrt();
        let start = size(&w);
        w.take(&w.ring(Some(5.0)), How::Add);
        let wide = size(&w);
        assert!((3.5..6.0).contains(&(wide - start)), "{start} {wide}");
        w.take(&w.edge(Some(5.0)), How::Remove);
        assert!((size(&w) - start).abs() < 1.5, "{start} {}", size(&w));
        // The edge of the mesh is no edge of what is chosen.
        let all: Vec<u32> = (0..w.triangles.len() as u32).collect();
        w.take(&all, How::Replace);
        assert!(w.edge(Some(5.0)).is_empty() && w.edge(None).is_empty() && w.ring(None).is_empty());
    }

    #[test]
    fn loose_pieces_are_told_apart() {
        let one = sheet(60);
        let n = one.corners.len() as u32;
        let far = one.corners.iter().map(|c| [c[0], (c[1] & 0xffff) + 2000 | c[1] & 0xffff_0000, c[2], c[3]]);
        let corners: Vec<Corner> = one.corners.iter().copied().chain(far).collect();
        let triangles: Vec<[u32; 3]> = one.triangles.iter().copied().chain(one.triangles.iter().map(|t| t.map(|i| i + n))).collect();
        let mut w = work(Mesh { corners, triangles }, None);
        let half = w.live as u32 / 2;
        assert!(w.whole_pieces(&[half + 7]).iter().copied().eq(half..2 * half));
        assert_eq!(w.whole_pieces(&[3, half + 7]).len(), w.live);
        // Cut in two, one piece becomes two.
        let strip: Vec<u32> = (0..w.triangles.len() as u32).filter(|&t| w.triangles[t as usize].iter().any(|c| c % n % 60 == 30) && t < half).collect();
        w.take(&strip, How::Replace);
        w.delete().unwrap();
        assert!((half / 3..half / 2).contains(&(w.whole_pieces(&[0]).len() as u32)));
    }
}
