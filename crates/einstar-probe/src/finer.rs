//! Gives a closed mesh that was made with coarse steps the detail back that the scan has: where
//! it lies on the scan its edges are divided, and the new corners go to where the scan is. What is
//! made up between stays coarse. The mesh stays closed.

use std::collections::HashSet;

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::finish::{length, minus};
use crate::make::Tree;
use crate::planes::cross;
use crate::slim::crossed;
use crate::track::dot;

/// A corner goes to the scan when that faces about the same way there (the cosine).
const LIKE: f64 = 0.5;
/// And a triangle at it may turn this far from the one it is a part of.
const TURN: f64 = 0.3;
/// The edges of triangles lower than this share of the longest edge stay: in the whole steps that
/// corners are kept in, the parts of one could tip over.
const LOW: f64 = 0.125;
/// Where the surface would run through itself, new corners stay on the edge they are on. So often
/// that is tried, and then all of them do.
const TRIES: usize = 4;

fn middle(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|k| (a[k] + b[k]) / 2.0)
}

fn face(points: &[Vec3], t: [u32; 3]) -> Vec3 {
    let [a, b, c] = t.map(|c| points[c as usize]);
    cross(minus(b, a), minus(c, a))
}

/// One round of it: divides the edges longer than `long` in two whose ends and middle are not
/// further than `near` from the scan. Returns whether there were any. None when it was stopped.
pub fn finer(points: &mut Vec<Vec3>, triangles: &mut Vec<[u32; 3]>, scan: &Tree, ways: &[[u32; 3]], at: &[Vec3], long: f64, near: f64, go: &mut dyn FnMut(f64) -> bool) -> Option<bool> {
    let side = |a: u32, b: u32| (a.min(b), a.max(b));
    let faces: Vec<Vec3> = triangles.par_iter().map(|t| face(points, *t)).collect();
    let mut all: Vec<((u32, u32), u32)> = triangles.par_iter().enumerate().flat_map_iter(|(n, t)| (0..3).map(move |k| (side(t[k], t[(k + 1) % 3]), n as u32))).filter(|(e, _)| length(minus(points[e.0 as usize], points[e.1 as usize])) > long).collect();
    all.par_sort_unstable();
    if !go(0.1) {
        return None;
    }
    let on: Vec<bool> = {
        let mut asked = vec![false; points.len()];
        all.iter().for_each(|(e, _)| (asked[e.0 as usize], asked[e.1 as usize]) = (true, true));
        points.par_iter().zip(&asked).map(|(p, asked)| *asked && scan.distance(*p, near) < near).collect()
    };
    if !go(0.3) {
        return None;
    }
    let edges: Vec<&[((u32, u32), u32)]> = all.chunk_by(|a, b| a.0 == b.0).collect();
    let found: Vec<((u32, u32), Vec3, Vec3)> = edges.par_iter().filter(|same| on[same[0].0.0 as usize] && on[same[0].0.1 as usize]).filter_map(|same| {
        let (a, b) = same[0].0;
        let low = |t: [u32; 3]| { let wide = (0..3).map(|k| length(minus(points[t[k] as usize], points[t[(k + 1) % 3] as usize]))).fold(0.0, f64::max); length(face(points, t)) < LOW * long * wide };
        if same.iter().any(|s| low(triangles[s.1 as usize])) {
            return None;
        }
        let p = middle(points[a as usize], points[b as usize]);
        let mut way = [0.0; 3];
        same.iter().for_each(|s| (0..3).for_each(|k| way[k] += faces[s.1 as usize][k]));
        let like = |n: u32| { let f = face(at, ways[n as usize]); dot(f, way) > LIKE * length(f) * length(way) };
        let (_, to, _) = scan.closest(p, near, like)?;
        Some(((a, b), p, to))
    }).collect();
    if found.is_empty() {
        return Some(false);
    }
    if !go(0.7) {
        return None;
    }
    let first = points.len() as u32;
    let number = |a: u32, b: u32| found.binary_search_by_key(&side(a, b), |f| f.0).ok().map(|n| first + n as u32);
    let parts: Vec<([[u32; 3]; 4], usize, u32)> = triangles.par_iter().enumerate().map(|(n, t)| {
        let m = [0, 1, 2].map(|k| number(t[k], t[(k + 1) % 3]));
        let none = [0; 3];
        let (new, count) = match m.iter().flatten().count() {
            0 => ([*t, none, none, none], 1),
            3 => {
                let [x, y, z] = m.map(|m| m.unwrap_or_default());
                ([[t[0], x, z], [x, t[1], y], [z, y, t[2]], [x, y, z]], 4)
            }
            1 => {
                let k = (0..3).find(|k| m[*k].is_some()).unwrap_or_default();
                let (x, [a, b, c]) = (m[k].unwrap_or_default(), [t[k], t[(k + 1) % 3], t[(k + 2) % 3]]);
                ([[a, x, c], [x, b, c], none, none], 2)
            }
            _ => {
                // The corner between the two that are divided comes second.
                let k = (0..3).find(|k| m[(*k + 2) % 3].is_none()).unwrap_or_default();
                let (x, y) = (m[k].unwrap_or_default(), m[(k + 1) % 3].unwrap_or_default());
                let [a, b, c] = [t[k], t[(k + 1) % 3], t[(k + 2) % 3]];
                ([[x, b, y], [a, x, y], [a, y, c], none], 3)
            }
        };
        (new, count, n as u32)
    }).collect();
    let from: Vec<u32> = parts.iter().flat_map(|p| std::iter::repeat_n(p.2, p.1)).collect();
    *triangles = parts.iter().flat_map(|p| p.0[..p.1].iter().copied()).collect();
    points.extend(found.iter().map(|f| f.2));
    // What is turned too far goes back, and what runs through something with all around it.
    let back = |points: &mut Vec<Vec3>, c: u32| if c >= first { points[c as usize] = found[(c - first) as usize].1 };
    for _ in 0..TRIES {
        let turned: Vec<u32> = triangles.par_iter().zip(&from).filter(|(t, n)| {
            let (f, old) = (face(points, **t), faces[**n as usize]);
            t.iter().any(|c| *c >= first) && dot(f, old) <= TURN * length(f) * length(old)
        }).flat_map_iter(|(t, _)| *t).collect();
        if turned.is_empty() {
            break;
        }
        turned.into_iter().for_each(|c| back(points, c));
    }
    for tried in 0.. {
        // What did so before is not for here.
        let moved = |n: &u32| triangles[*n as usize].iter().any(|c| *c >= first && points[*c as usize] != found[(*c - first) as usize].1);
        let bad: Vec<u32> = crossed(points, triangles, long / 64.0).into_iter().filter(moved).collect();
        if bad.is_empty() {
            break;
        }
        if tried == TRIES {
            (first..points.len() as u32).for_each(|c| back(points, c));
            break;
        }
        let mut near: HashSet<u32> = bad.iter().flat_map(|n| triangles[*n as usize]).collect();
        for _ in 0..=tried {
            let more: Vec<u32> = triangles.par_iter().filter(|t| t.iter().any(|c| near.contains(c))).flat_map_iter(|t| *t).collect();
            near.extend(more);
        }
        near.into_iter().for_each(|c| back(points, c));
    }
    Some(true)
}
