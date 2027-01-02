//! Evens out a surface within a width in mm, whatever the size of its triangles: all over, or
//! only between its sharp edges.

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::closed::mates;
use crate::edit::NONE;
use crate::finish::{length, minus};
use crate::mend::Go;
use crate::mesh::root;
use crate::planes::cross;
use crate::refine::STOPPED;
use crate::smooth::around;

/// How long heat spreads, in parts of the width squared, so that in two steps of that time a
/// tenth is left of a wave as long as the width.
const TIME: f64 = 0.0547;
/// Most turns to solve for one step. What is left then is less than anyone can see.
const TURNS: usize = 300;
/// Triangles that differ by about this much (the length between two unit vectors, about 20
/// degrees) are on two sides of an edge.
const SAME_FACE: f64 = 0.35;

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(a: Vec3) -> Vec3 {
    let l = length(a).max(1e-12);
    a.map(|v| v / l)
}

/// How corners pull at each other: one list for each, one after the other.
struct Pull {
    start: Vec<u32>,
    to: Vec<(u32, f64)>,
    /// How much surface, or rim, each corner stands for.
    mass: Vec<f64>,
}

impl Pull {
    /// Of pairs in both directions. Those that are in there several times are added up.
    fn new(mut pairs: Vec<(u32, u32, f64)>, mass: Vec<f64>) -> Self {
        pairs.par_sort_unstable_by_key(|p| (p.0, p.1));
        pairs.dedup_by(|b, a| {
            let same = (a.0, a.1) == (b.0, b.1);
            if same {
                a.2 += b.2;
            }
            same
        });
        let mut start = vec![0u32; mass.len() + 1];
        pairs.iter().for_each(|p| start[p.0 as usize + 1] += 1);
        (0..mass.len()).for_each(|i| start[i + 1] += start[i]);
        Pull { start, to: pairs.into_iter().map(|p| (p.1, p.2)).collect(), mass }
    }

    fn of(&self, i: usize) -> &[(u32, f64)] {
        &self.to[self.start[i] as usize..self.start[i + 1] as usize]
    }

    /// For how long heat spreads among the corners that hang together, to even out within `mm`. Less
    /// where that is small and nothing holds it, as a loose bit would become a single point.
    fn times(&self, points: &[Vec3], held: &[bool], mm: f64) -> Vec<f64> {
        let mut parent: Vec<u32> = (0..points.len() as u32).collect();
        for i in 0..points.len() {
            for &(j, _) in self.of(i) {
                let (a, b) = (root(&mut parent, i as u32), root(&mut parent, j));
                parent[a.max(b) as usize] = a.min(b);
            }
        }
        let mut wide = vec![([f64::INFINITY; 3], [f64::NEG_INFINITY; 3], false); points.len()];
        for (i, p) in points.iter().enumerate() {
            let (low, high, holds) = &mut wide[root(&mut parent, i as u32) as usize];
            (0..3).for_each(|k| (low[k], high[k]) = (low[k].min(p[k]), high[k].max(p[k])));
            *holds |= held[i];
        }
        (0..points.len()).map(|i| {
            let (low, high, holds) = &wide[root(&mut parent, i as u32) as usize];
            let across = (0..3).map(|k| high[k] - low[k]).fold(0.0, f64::max);
            TIME * if *holds { mm } else { mm.min(across / 2.5) }.powi(2)
        }).collect()
    }

    /// Lets heat spread for some time from `from`, among the corners that are free; the others
    /// are at `x` and stay there. Solves for the end of it, so any time will do.
    fn spread(&self, free: &[bool], from: &[Vec3], mut x: Vec<Vec3>, times: &[f64]) -> Vec<Vec3> {
        let apply = |v: &[Vec3]| -> Vec<Vec3> {
            (0..v.len()).into_par_iter().with_min_len(1 << 12).map(|i| {
                if !free[i] {
                    return [0.0; 3];
                }
                let mut out = v[i].map(|a| a * self.mass[i]);
                for &(j, w) in self.of(i) {
                    (0..3).for_each(|k| out[k] += times[i] * w * (v[i][k] - v[j as usize][k]));
                }
                out
            }).collect()
        };
        let sums = |a: &[Vec3], b: &[Vec3]| -> Vec3 {
            // In fixed parts, so that it comes out the same every time.
            let parts: Vec<Vec3> = a.par_chunks(1 << 14).zip(b.par_chunks(1 << 14)).map(|(a, b)| a.iter().zip(b).fold([0.0; 3], |s, (a, b)| std::array::from_fn(|k| s[k] + a[k] * b[k]))).collect();
            parts.into_iter().fold([0.0; 3], |s, p| std::array::from_fn(|k| s[k] + p[k]))
        };
        let ease: Vec<f64> = (0..x.len()).into_par_iter().map(|i| 1.0 / (self.mass[i] + times[i] * self.of(i).iter().map(|w| w.1).sum::<f64>()).max(1e-12)).collect();
        let eased = |r: &[Vec3]| -> Vec<Vec3> { r.par_iter().zip(&ease).map(|(r, e)| r.map(|v| v * e)).collect() };
        let now = apply(&x);
        let mut r: Vec<Vec3> = (0..x.len()).into_par_iter().map(|i| if free[i] { std::array::from_fn(|k| self.mass[i] * from[i][k] - now[i][k]) } else { [0.0; 3] }).collect();
        let mut z = eased(&r);
        let mut way = z.clone();
        let mut size = sums(&r, &z);
        let enough = size.map(|s| s * 1e-9);
        for _ in 0..TURNS {
            if (0..3).all(|k| size[k] <= enough[k].max(1e-18)) {
                break;
            }
            let pulled = apply(&way);
            let down = sums(&way, &pulled);
            let far: Vec3 = std::array::from_fn(|k| if down[k] > 0.0 { size[k] / down[k] } else { 0.0 });
            x.par_iter_mut().zip(&way).for_each(|(x, w)| (0..3).for_each(|k| x[k] += far[k] * w[k]));
            r.par_iter_mut().zip(&pulled).for_each(|(r, p)| (0..3).for_each(|k| r[k] -= far[k] * p[k]));
            z = eased(&r);
            let new = sums(&r, &z);
            let on: Vec3 = std::array::from_fn(|k| if size[k] > 0.0 { new[k] / size[k] } else { 0.0 });
            way.par_iter_mut().zip(&z).for_each(|(w, z)| (0..3).for_each(|k| w[k] = z[k] + on[k] * w[k]));
            size = new;
        }
        x
    }
}

/// Which triangles are as thin as a needle, or folded back onto the one beside them. A little
/// stricter than what counts as a problem, as places are rounded afterwards.
pub fn misshapen(points: &[Vec3], triangles: &[[u32; 3]], mates: &[u32]) -> Vec<bool> {
    let faces: Vec<Vec3> = triangles.par_iter().map(|t| {
        let p = t.map(|i| points[i as usize]);
        cross(minus(p[1], p[0]), minus(p[2], p[0]))
    }).collect();
    triangles.par_iter().enumerate().map(|(n, t)| {
        let p = t.map(|i| points[i as usize]);
        let longest = (0..3).map(|k| length(minus(p[k], p[(k + 1) % 3]))).fold(0.0, f64::max);
        length(faces[n]) * 90.0 <= longest * longest || (0..3).any(|k| {
            let m = mates[3 * n + k];
            m != NONE && {
                let (a, b) = (faces[n], faces[m as usize / 3]);
                length(cross(a, b)).atan2(dot(a, b)) > 165f64.to_radians()
            }
        })
    }).collect()
}

/// Lets corners go less far from where they were in `old` where a triangle that was right would
/// turn over, fold back or become as thin as a needle.
pub fn unfolded(points: &mut [Vec3], old: &[Vec3], triangles: &[[u32; 3]]) {
    const HALVES: usize = 6;
    let mates = mates(old, triangles);
    let before = misshapen(old, triangles, &mates);
    let normal = |p: [Vec3; 3]| cross(minus(p[1], p[0]), minus(p[2], p[0]));
    for turn in 0..=2 * HALVES {
        let now = misshapen(points, triangles, &mates);
        let mut corners: Vec<u32> = (0..triangles.len()).into_par_iter().filter(|&n| {
            let t = triangles[n];
            !before[n] && (now[n] || dot(normal(t.map(|i| old[i as usize])), normal(t.map(|i| points[i as usize]))) <= 0.0)
        }).flat_map_iter(|n| triangles[n]).collect();
        if corners.is_empty() {
            return;
        }
        corners.par_sort_unstable();
        corners.dedup();
        for c in corners {
            let (p, o) = (&mut points[c as usize], old[c as usize]);
            *p = if turn < HALVES { std::array::from_fn(|k| (p[k] + o[k]) / 2.0) } else { o };
        }
    }
}

/// Evens out everything that goes up and down within `mm`, edges too. What is larger stays, so
/// that a ball does not shrink. Corners that are held stay, and where the surface ends its rim
/// is evened out for itself.
pub fn all_over(points: &mut Vec<Vec3>, triangles: &[[u32; 3]], held: &[bool], mm: f64, go: Go) -> Result<(), String> {
    let count = points.len();
    let (mut pairs, mut mass, mut sides) = (Vec::with_capacity(6 * triangles.len()), vec![0.0; count], Vec::with_capacity(3 * triangles.len()));
    for t in triangles {
        let p = t.map(|i| points[i as usize]);
        let twice = length(cross(minus(p[1], p[0]), minus(p[2], p[0])));
        // A very thin triangle pulls less, but at all its corners alike: a flat place stays at rest.
        let by = (0..3).map(|k| length(minus(p[k], p[(k + 1) % 3])).powi(2)).fold(twice, |by, side| by.max(0.05 * side)).max(1e-9);
        for k in 0..3 {
            let (a, b) = (t[(k + 1) % 3], t[(k + 2) % 3]);
            let w = dot(minus(p[(k + 1) % 3], p[k]), minus(p[(k + 2) % 3], p[k])) / by / 2.0;
            pairs.extend([(a, b, w), (b, a, w)]);
            mass[t[k] as usize] += twice / 6.0;
            sides.push((a.min(b), a.max(b)));
        }
    }
    sides.par_sort_unstable();
    let (mut rim, mut round, mut along) = (vec![false; count], Vec::new(), vec![0.0; count]);
    for s in sides.chunk_by(|a, b| a == b).filter(|s| s.len() == 1) {
        let (a, b) = s[0];
        let far = length(minus(points[a as usize], points[b as usize])).max(1e-6);
        round.extend([(a, b, 1.0 / far), (b, a, 1.0 / far)]);
        for c in [a, b] {
            rim[c as usize] = !held[c as usize];
            along[c as usize] += far / 2.0;
        }
    }
    let (face, round) = (Pull::new(pairs, mass), Pull::new(round, along));
    let inner: Vec<bool> = (0..count).map(|i| !held[i] && !rim[i]).collect();
    let (faces_for, rims_for) = (face.times(points, held, mm), round.times(points, held, mm));
    let step = |from: &[Vec3]| {
        let x = if rim.contains(&true) { round.spread(&rim, from, from.to_vec(), &rims_for) } else { from.to_vec() };
        face.spread(&inner, from, x, &faces_for)
    };
    let mut told = |share: f64| if go(share) { Ok(()) } else { Err(STOPPED.to_string()) };
    told(0.0)?;
    let once = step(points);
    told(0.25)?;
    let soft = step(&once);
    told(0.5)?;
    // What was lost of the large shape comes back; of the small one there is nothing in there.
    let lost: Vec<Vec3> = points.iter().zip(&soft).map(|(p, s)| minus(*p, *s)).collect();
    let once = step(&lost);
    told(0.75)?;
    let back = step(&once);
    told(1.0)?;
    points.iter_mut().zip(soft.iter().zip(&back)).enumerate().filter(|(i, _)| !held[*i]).for_each(|(_, (p, (s, b)))| *p = std::array::from_fn(|k| s[k] + b[k]));
    Ok(())
}

/// The same between sharp edges: evens out the ways the triangles face, each among those around
/// it that face about the same way, and then moves the corners to fit.
pub fn between_edges(points: &mut [Vec3], triangles: &[[u32; 3]], held: &[bool], mm: f64, go: Go) -> Result<(), String> {
    let (start, list) = around(points.len(), triangles);
    let of = |c: u32| &list[start[c as usize] as usize..start[c as usize + 1] as usize];
    let faces: Vec<(Vec3, Vec3)> = triangles.par_iter().map(|t| {
        let [a, b, c] = t.map(|i| points[i as usize]);
        (cross(minus(b, a), minus(c, a)), std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0))
    }).collect();
    let mut ways: Vec<Vec3> = faces.par_iter().map(|f| unit(f.0)).collect();
    // Across this distance the influence of one round fades.
    let reach = 2.0 * (faces.iter().map(|f| length(f.0)).sum::<f64>() / faces.len().max(1) as f64).sqrt();
    let rounds = ((mm / (2.5 * reach)).powi(2).ceil() as usize).clamp(1, 60);
    let moves = (10 + 2 * rounds).min(100);
    let all = (rounds + moves) as f64;
    for round in 0..rounds {
        if !go(round as f64 / all) {
            return Err(STOPPED.into());
        }
        ways = (0..triangles.len()).into_par_iter().map(|i| {
            let (way, middle) = (ways[i], faces[i].1);
            let mut sum = [0.0; 3];
            for n in triangles[i].iter().flat_map(|&c| of(c)).map(|&n| n as usize) {
                let (apart, turned) = (minus(faces[n].1, middle), minus(ways[n], way));
                let weight = length(faces[n].0) * (-dot(apart, apart) / (2.0 * reach * reach) - dot(turned, turned) / (2.0 * SAME_FACE * SAME_FACE)).exp();
                (0..3).for_each(|k| sum[k] += weight * ways[n][k]);
            }
            if dot(sum, sum) > 0.0 { unit(sum) } else { way }
        }).collect();
    }
    for turn in 0..moves {
        if !go((rounds + turn) as f64 / all) {
            return Err(STOPPED.into());
        }
        let middles: Vec<Vec3> = triangles.par_iter().map(|t| std::array::from_fn(|k| t.iter().map(|&i| points[i as usize][k]).sum::<f64>() / 3.0)).collect();
        points.par_iter_mut().enumerate().filter(|(i, _)| !held[*i]).for_each(|(i, p)| {
            let mine = of(i as u32);
            let mut by = [0.0; 3];
            for &t in mine {
                let way = ways[t as usize];
                let far = dot(way, minus(middles[t as usize], *p));
                (0..3).for_each(|k| by[k] += way[k] * far / mine.len() as f64);
            }
            (0..3).for_each(|k| p[k] += by[k]);
        });
    }
    if go(1.0) { Ok(()) } else { Err(STOPPED.into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loose_bit_does_not_become_a_point() {
        let mesh = crate::finish::tests::ball(|_| false);
        // One millimetre across its half.
        let mut points: Vec<Vec3> = mesh.positions(0.5).into_iter().map(|p| p.map(|v| v * 0.1)).collect();
        let size = |points: &[Vec3]| {
            let n = points.len() as f64;
            let middle: Vec3 = std::array::from_fn(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
            points.iter().map(|p| length(minus(*p, middle))).sum::<f64>() / n
        };
        let (before, held) = (size(&points), vec![false; points.len()]);
        all_over(&mut points, &mesh.triangles, &held, 50.0, &mut |_| true).unwrap();
        assert!((size(&points) / before - 1.0).abs() < 0.05, "{before} {}", size(&points));
    }
}
