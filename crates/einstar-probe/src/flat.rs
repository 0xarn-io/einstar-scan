//! Makes a place flat, and finds what sticks out of a surface like a needle.

use std::collections::BTreeMap;

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::closed::mates;
use crate::even::misshapen;
use crate::finish::{length, minus};
use crate::mesh::root;
use crate::planes::{cross, fit};
use crate::smooth::around;

/// Corners further off than so many times the usual do not count for where the flat place is.
const OFF: f64 = 2.5;
/// A spike sticks out by so many times what is usual.
const USUAL: f64 = 5.0;
/// Most rings of triangles from the tip of a spike to its foot.
const WIDE: usize = 3;

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Makes each place flat that hangs together, for itself.
pub fn flatten(points: &mut [Vec3], triangles: &[[u32; 3]]) -> Result<(), String> {
    let mut parent: Vec<u32> = (0..points.len() as u32).collect();
    for t in triangles {
        for c in [t[1], t[2]] {
            let (a, b) = (root(&mut parent, t[0]), root(&mut parent, c));
            parent[a.max(b) as usize] = a.min(b);
        }
    }
    let mut places: BTreeMap<u32, (Vec<u32>, Vec<[u32; 3]>)> = BTreeMap::new();
    let mut number = vec![0u32; points.len()];
    for c in 0..points.len() as u32 {
        let all = &mut places.entry(root(&mut parent, c)).or_default().0;
        number[c as usize] = all.len() as u32;
        all.push(c);
    }
    for t in triangles {
        places.entry(root(&mut parent, t[0])).or_default().1.push(t.map(|c| number[c as usize]));
    }
    for (corners, its) in places.into_values() {
        let mut some: Vec<Vec3> = corners.iter().map(|&c| points[c as usize]).collect();
        flat(&mut some, &its)?;
        corners.iter().zip(some).for_each(|(&c, p)| points[c as usize] = p);
    }
    Ok(())
}

/// Puts all points into the plane that fits them best. Bumps that stand out do not pull it
/// towards them.
fn flat(points: &mut [Vec3], triangles: &[[u32; 3]]) -> Result<(), String> {
    if points.len() < 3 {
        return Err("choose a larger place first".into());
    }
    let (mut centre, mut normal) = fit(points);
    for _ in 0..5 {
        let far = |p: &Vec3| dot(minus(*p, centre), normal);
        let usual = (points.par_iter().map(|p| far(p).powi(2)).sum::<f64>() / points.len() as f64).sqrt();
        let near: Vec<Vec3> = points.iter().filter(|p| far(p).abs() <= OFF * usual).copied().collect();
        if near.len() == points.len() || near.len() < 3 {
            break;
        }
        (centre, normal) = fit(&near);
    }
    // Seen along the normal, how much of the surface there faces either way?
    let (mut one, mut other) = (0.0, 0.0);
    for t in triangles {
        let [a, b, c] = t.map(|i| points[i as usize]);
        let n = cross(minus(b, a), minus(c, a));
        let (l, along) = (length(n), dot(n, normal));
        if along > 0.5 * l { one += l } else if along < -0.5 * l { other += l } else { (one, other) = (one + l / 2.0, other + l / 2.0) }
    }
    if one.min(other) > 0.15 * (one + other) {
        return Err("what is chosen goes around a corner; choose one place that should be flat".into());
    }
    points.par_iter_mut().for_each(|p| {
        let far = dot(minus(*p, centre), normal);
        *p = std::array::from_fn(|k| p[k] - far * normal[k]);
    });
    Ok(())
}

/// The corners in rings around one: itself, those beside it, and so on.
fn rings(c: u32, count: usize, triangles: &[[u32; 3]], of: impl Fn(u32) -> std::ops::Range<usize>, list: &[u32]) -> Vec<Vec<u32>> {
    let mut all = vec![vec![c]];
    let mut seen = vec![c];
    for _ in 0..count {
        let mut next: Vec<u32> = all.last().into_iter().flatten().flat_map(|&c| &list[of(c)]).flat_map(|&n| triangles[n as usize]).collect();
        next.sort_unstable();
        next.dedup();
        next.retain(|c| !seen.contains(c));
        seen.extend(&next);
        all.push(next);
    }
    all
}

/// Takes needles out: corners that stand out from everything around them, by more than `mm` or
/// than is usual there. Returns how many there were.
pub fn despike(points: &mut [Vec3], triangles: &[[u32; 3]], held: &[bool], mm: Option<f64>, least: f64) -> usize {
    let (start, list) = around(points.len(), triangles);
    let of = |c: u32| start[c as usize] as usize..start[c as usize + 1] as usize;
    let mut ways = vec![[0.0; 3]; points.len()];
    for t in triangles {
        let [a, b, c] = t.map(|i| points[i as usize]);
        let n = cross(minus(b, a), minus(c, a));
        t.iter().for_each(|&i| (0..3).for_each(|k| ways[i as usize][k] += n[k]));
    }
    // How a ring lies under a corner: the least and the mean height of the corner over it.
    let over = |c: u32, ring: &[u32], foot: &[u32]| -> (f64, f64) {
        let way = foot.iter().fold([0.0; 3], |s: Vec3, &i| std::array::from_fn(|k| s[k] + ways[i as usize][k]));
        let way = way.map(|v| v / length(way).max(1e-12));
        let all: Vec<f64> = ring.iter().map(|&o| dot(minus(points[c as usize], points[o as usize]), way)).collect();
        let mean = all.iter().sum::<f64>() / all.len() as f64;
        (all.iter().map(|h| h * mean.signum()).fold(f64::INFINITY, f64::min), mean.abs())
    };
    let free: Vec<u32> = (0..points.len() as u32).filter(|&c| !held[c as usize] && !of(c).is_empty()).collect();
    let most = mm.unwrap_or_else(|| {
        let mut some: Vec<f64> = free.par_iter().step_by(free.len() / 50_000 + 1).filter_map(|&c| {
            let r = rings(c, 1, triangles, of, &list);
            (r[1].len() > 2).then(|| over(c, &r[1], &r[1]).1)
        }).collect();
        some.par_sort_unstable_by(f64::total_cmp);
        USUAL * some.get(some.len() / 2).copied().unwrap_or(0.0)
    }).max(least);
    let found: Vec<(u32, Vec<u32>, Vec<u32>)> = free.par_iter().filter_map(|&c| {
        // Most corners are seen to be none of them from those beside them.
        let first = rings(c, 1, triangles, of, &list);
        if first[1].len() < 3 || over(c, &first[1], &first[1]).0 <= 0.0 {
            return None;
        }
        let r = rings(c, 2 * WIDE, triangles, of, &list);
        (1..=WIDE).find(|&k| {
            // Further out the ground goes on flat. Under the corner of a box it goes on falling.
            let (foot, out) = (&r[k], &r[2 * k]);
            if foot.len() < 3 || out.len() < 3 {
                return false;
            }
            let (near, far) = (over(c, foot, out), over(c, out, out));
            near.0 > most && far.1 < 1.5 * near.1
        }).map(|k| (c, r[..k].concat(), r[k].clone()))
    }).collect();
    let mut go = vec![false; points.len()];
    found.iter().flat_map(|f| &f.1).filter(|&&c| !held[c as usize]).for_each(|&c| go[c as usize] = true);
    // Where triangles would lie on each other in there, the foot gives way a little too.
    let mut eased = go.clone();
    found.iter().flat_map(|f| &f.2).filter(|&&c| !held[c as usize]).for_each(|&c| eased[c as usize] = true);
    let settled = |free: &[bool]| -> (Vec<(u32, Vec<u32>)>, Vec<Vec3>) {
        let mut points = points.to_vec();
        let moving: Vec<(u32, Vec<u32>)> = (0..points.len() as u32).filter(|&c| free[c as usize]).map(|c| (c, rings(c, 1, triangles, of, &list).swap_remove(1))).filter(|m| !m.1.is_empty()).collect();
        for _ in 0..100 {
            let new: Vec<Vec3> = moving.par_iter().map(|(_, its)| std::array::from_fn(|k| its.iter().map(|&o| points[o as usize][k]).sum::<f64>() / its.len() as f64)).collect();
            moving.iter().zip(new).for_each(|((c, _), p)| points[*c as usize] = p);
        }
        (moving, points)
    };
    let ((moving, close), (wider, wide)) = (settled(&go), settled(&eased));
    let mates = mates(points, triangles);
    let bad = [misshapen(&close, triangles, &mates), misshapen(&wide, triangles, &mates)];
    // Each place the way that leaves fewer bad triangles.
    for (c, _) in &wider {
        if !std::mem::take(&mut eased[*c as usize]) {
            continue;
        }
        let (mut place, mut next) = (vec![*c], 0);
        while let Some(&c) = place.get(next) {
            next += 1;
            for &o in &rings(c, 1, triangles, of, &list)[1] {
                if std::mem::take(&mut eased[o as usize]) {
                    place.push(o);
                }
            }
        }
        let mut its: Vec<u32> = place.iter().flat_map(|&c| &list[of(c)]).copied().collect();
        its.sort_unstable();
        its.dedup();
        let [a, b] = [0, 1].map(|w: usize| its.iter().filter(|&&n| bad[w][n as usize]).count());
        let best = if b < a { &wide } else { &close };
        place.iter().for_each(|&c| points[c as usize] = best[c as usize]);
    }
    // Several corners of one needle can each be taken for its tip.
    let mut spikes = 0;
    for (c, _) in &moving {
        if !std::mem::take(&mut go[*c as usize]) {
            continue;
        }
        spikes += 1;
        let mut open = vec![*c];
        while let Some(c) = open.pop() {
            for &o in &rings(c, 1, triangles, of, &list)[1] {
                if std::mem::take(&mut go[o as usize]) {
                    open.push(o);
                }
            }
        }
    }
    spikes
}
