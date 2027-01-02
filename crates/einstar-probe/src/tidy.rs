//! Cleans a mesh that stays open: loose bits go, spikes at open edges go, and those edges are
//! evened out. Where the scan ends the grid leaves them ragged.

use std::collections::HashSet;

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::closed::{mates, pieces, sums, used, NONE, WORTH};
use crate::fewer::Shape;
use crate::finish::{length, minus};
use crate::planes::cross;
use crate::problems::LOOSE;

/// A spike is a triangle that only one other holds. Behind one there can be another.
const SPIKES: usize = 3;
/// How often each corner at an edge moves towards the two beside it.
const ROUNDS: usize = 6;

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn face(points: &[Vec3], t: &[u32; 3]) -> Vec3 {
    let [a, b, c] = t.map(|i| points[i as usize]);
    cross(minus(b, a), minus(c, a))
}

/// The same mesh without its loose bits and with tidy edges, where no corner moves further
/// than `most` mm. Also returns how many of the bits were more than crumbs, and the share of
/// the surface that all of them had.
pub fn tidied(mut shape: Shape, most: f64) -> (Shape, usize, f64) {
    for _ in 0..SPIKES {
        let mates = mates(&shape.points, &shape.triangles);
        let held: Vec<bool> = mates.par_chunks_exact(3).map(|m| m.iter().filter(|m| **m != NONE).count() > 1).collect();
        if held.iter().all(|h| *h) {
            break;
        }
        let mut held = held.iter();
        shape.triangles.retain(|_| *held.next().unwrap());
    }
    let piece = pieces(&shape);
    let area = sums(&shape, &piece, |[a, b, c]| length(cross(minus(b, a), minus(c, a))) / 2.0);
    let least = area.values().copied().fold(0.0, f64::max) * LOOSE;
    let (all, out) = (area.values().sum::<f64>().max(1e-12), area.values().filter(|a| **a < least));
    let (large, share) = (out.clone().filter(|a| **a > WORTH).count(), out.sum::<f64>() / all);
    shape.triangles.retain(|t| area[&piece[t[0] as usize]] >= least);
    let mut shape = used(shape);
    even(&mut shape, most);
    (shape, large, share)
}

/// Evens out the open edges, along the surface.
fn even(shape: &mut Shape, most: f64) {
    let mates = mates(&shape.points, &shape.triangles);
    // The corners beside each one along the edge. Where edges meet nothing moves.
    let (mut before, mut after) = (vec![NONE; shape.points.len()], vec![NONE; shape.points.len()]);
    let mut met = HashSet::new();
    for s in (0..mates.len()).filter(|s| mates[*s] == NONE) {
        let (t, k) = (shape.triangles[s / 3], s % 3);
        let (a, b) = (t[k], t[(k + 1) % 3]);
        if after[a as usize] != NONE {
            met.insert(a);
        }
        if before[b as usize] != NONE {
            met.insert(b);
        }
        (after[a as usize], before[b as usize]) = (b, a);
    }
    let rim: Vec<u32> = (0..shape.points.len() as u32).filter(|i| after[*i as usize] != NONE && before[*i as usize] != NONE && !met.contains(i)).collect();
    if rim.is_empty() {
        return;
    }
    let mut moves = vec![false; shape.points.len()];
    rim.iter().for_each(|i| moves[*i as usize] = true);
    let beside: Vec<[u32; 3]> = shape.triangles.par_iter().copied().filter(|t| t.iter().any(|i| moves[*i as usize])).collect();
    let mut way = vec![[0.0; 3]; shape.points.len()];
    for t in &beside {
        let n = face(&shape.points, t);
        t.iter().for_each(|i| (0..3).for_each(|k| way[*i as usize][k] += n[k]));
    }
    let was = shape.points.clone();
    for _ in 0..ROUNDS {
        let new: Vec<Vec3> = rim
            .par_iter()
            .map(|&i| {
                let [a, p, b] = [before[i as usize], i, after[i as usize]].map(|i| shape.points[i as usize]);
                let (from, n) = (was[i as usize], way[i as usize]);
                let d: Vec3 = std::array::from_fn(|k| p[k] + (a[k] + b[k] - 2.0 * p[k]) / 4.0 - from[k]);
                let off = dot(d, n) / dot(n, n).max(1e-12);
                let d: Vec3 = std::array::from_fn(|k| d[k] - off * n[k]);
                let less = (most / length(d).max(1e-12)).min(1.0);
                std::array::from_fn(|k| from[k] + d[k] * less)
            })
            .collect();
        rim.iter().zip(new).for_each(|(i, p)| shape.points[*i as usize] = p);
    }
    // A triangle that would turn round or lose nearly all of its surface keeps its corners.
    loop {
        let spoilt: Vec<u32> = beside
            .par_iter()
            .filter(|t| { let (old, new) = (face(&was, t), face(&shape.points, t)); dot(old, new) < 0.2 * dot(old, old) })
            .flat_map_iter(|t| t.iter().copied())
            .filter(|i| shape.points[*i as usize] != was[*i as usize])
            .collect();
        if spoilt.is_empty() {
            return;
        }
        spoilt.iter().for_each(|i| shape.points[*i as usize] = was[*i as usize]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fewer::tests::block;

    /// How long all open edges are together.
    fn open(shape: &Shape) -> f64 {
        let m = mates(&shape.points, &shape.triangles);
        (0..m.len()).filter(|s| m[*s] == NONE).map(|s| { let t = shape.triangles[s / 3]; length(minus(shape.points[t[s % 3] as usize], shape.points[t[(s % 3 + 1) % 3] as usize])) }).sum()
    }

    #[test]
    fn loose_bits_and_ragged_edges_go() {
        // A box cut off along a slanted line, as ragged as the grid makes it, with a crumb
        // beside it and a larger loose piece.
        let spacing = 0.5;
        let mut shape = block(spacing, 0.0);
        shape.triangles.retain(|t| t.iter().all(|&i| { let p = shape.points[i as usize]; p[2] + 0.37 * p[0] < 12.0 }));
        let whole = shape.triangles.len();
        for (at, side) in [(60.0, 3), (80.0, 21)] {
            let first = shape.points.len() as u32;
            for i in 0..(side + 1) * (side + 1) {
                shape.points.push([at + f64::from(i % (side + 1)) * spacing, f64::from(i / (side + 1)) * spacing, 0.0]);
                shape.looks.push([0.0; 4]);
            }
            for i in 0..side * side {
                let a = first + (i / side * (side + 1) + i % side) as u32;
                let up = side as u32 + 1;
                shape.triangles.extend([[a, a + 1, a + up + 1], [a, a + up + 1, a + up]]);
            }
        }
        let before = shape.clone();
        let (tidy, large, share) = tidied(shape, spacing / 2.0);
        // 110 square mm are more than one of 100 of this box, so the larger one stays, but for the
        // triangles at two of its corners that only one other holds.
        assert_eq!((large, tidy.points.iter().filter(|p| p[0] > 70.0).count()), (0, 22 * 22 - 2));
        assert!(share > 0.0 && share < 0.002 && tidy.points.iter().all(|p| !(50.0..70.0).contains(&p[0])), "{share}");
        assert!(tidy.triangles.len() <= whole + 882 && tidy.triangles.len() > (whole + 882) * 97 / 100, "{} of {}", tidy.triangles.len(), whole + 882);
        println!("open edges {:.1} -> {:.1} mm", open(&before), open(&tidy));
        assert!(open(&tidy) < 0.93 * open(&before));
        // Nothing left the surface of the box, went further than it may, or turned round.
        let on = |p: &Vec3| [30.0, 20.0, 10.0].iter().enumerate().any(|(k, s)| p[k].abs() < 1e-9 || (p[k] - s).abs() < 1e-9);
        assert!(tidy.points.iter().filter(|p| p[0] < 50.0).filter(|p| !on(p)).count() < 8);
        let near = |p: &Vec3| before.points.iter().map(|q| length(minus(*p, *q))).fold(f64::INFINITY, f64::min);
        assert!(tidy.points.iter().all(|p| near(p) < spacing / 2.0 + 1e-9));
        assert!(tidy.triangles.iter().all(|t| length(face(&tidy.points, t)) > 0.19 * spacing * spacing));
    }

    #[test]
    fn what_is_closed_stays_as_it_is() {
        let shape = block(1.0, 0.05);
        let (same, large, share) = tidied(shape.clone(), 0.5);
        assert_eq!((same.triangles.len(), large, share), (shape.triangles.len(), 0, 0.0));
        assert!(tidied(Shape::default(), 0.5).0.triangles.is_empty());
    }
}
