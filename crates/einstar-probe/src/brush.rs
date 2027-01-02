//! What a brush does to the surface it goes over: most in the middle, nothing at its edge.

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::finish::{length, minus};
use crate::mend::Go;
use crate::planes::{cross, fit};
use crate::refine::STOPPED;

/// What the brush does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Does {
    Smooth,
    Flatten,
    /// Out by so many mm, or in when it is less than nothing.
    Push(f64),
}

fn off(p: Vec3, line: &[Vec3]) -> f64 {
    let dot = |a: Vec3, b: Vec3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let first = line.first().map_or(f64::INFINITY, |a| length(minus(p, *a)));
    line.windows(2).fold(first, |least, w| {
        let (way, to) = (minus(w[1], w[0]), minus(p, w[0]));
        let t = (dot(to, way) / dot(way, way).max(1e-12)).clamp(0.0, 1.0);
        least.min(length(std::array::from_fn(|k| to[k] - way[k] * t)))
    })
}

fn less(far: f64, radius: f64) -> f64 {
    (1.0 - (far / radius).powi(2)).max(0.0).powi(2)
}

/// How much of it each point gets, from 0 to 1. `go` says whether to go on.
pub fn share(points: &[Vec3], lines: &[Vec<Vec3>], radius: f64, go: Go) -> Result<Vec<f64>, String> {
    let mut all = Vec::with_capacity(points.len());
    for some in points.chunks(1 << 16) {
        if !go(all.len() as f64 / points.len() as f64) {
            return Err(STOPPED.into());
        }
        all.par_extend(some.par_iter().map(|p| less(lines.iter().map(|l| off(*p, l)).fold(f64::INFINITY, f64::min), radius)));
    }
    Ok(all)
}

/// The part of a line between two points that is in a box.
fn within(a: Vec3, b: Vec3, [low, high]: [Vec3; 2]) -> Option<[Vec3; 2]> {
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for k in 0..3 {
        let way = b[k] - a[k];
        if way.abs() < 1e-12 {
            if a[k] < low[k] || a[k] > high[k] {
                return None;
            }
            continue;
        }
        let (s, t) = ((low[k] - a[k]) / way, (high[k] - a[k]) / way);
        (from, to) = (from.max(s.min(t)), to.min(s.max(t)));
    }
    let at = |t: f64| std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t);
    (from <= to).then(|| [at(from), at(to)])
}

/// Places along a line, about `step` from each other, as far as it is in this box.
fn places(line: &[Vec3], step: f64, room: [Vec3; 2]) -> Vec<Vec3> {
    let mut all: Vec<Vec3> = Vec::new();
    // A slow hand leaves many points close together.
    let mut put = |p: Vec3| if all.last().is_none_or(|l| length(minus(p, *l)) >= 0.5 * step) { all.push(p) };
    if let [p] = line {
        put(*p);
    }
    for [a, b] in line.windows(2).filter_map(|w| within(w[0], w[1], room)) {
        let count = (length(minus(b, a)) / step).ceil().max(1.0) as usize;
        (0..=count).for_each(|i| put(std::array::from_fn(|k| a[k] + (b[k] - a[k]) * i as f64 / count as f64)));
    }
    all
}

/// Draws what is under the brush towards the plane it has there, place after place, so that it
/// goes along with a surface that bends further away. The other side of a thin wall stays out
/// of it: only what faces about the same way belongs together.
pub fn flatten(points: &mut [Vec3], triangles: &[[u32; 3]], held: &[bool], lines: &[Vec<Vec3>], radius: f64, strength: f64, go: Go) -> Result<(), String> {
    let facing = ways(points, triangles, 2);
    let room = points.iter().fold([[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]], |r, p| [std::array::from_fn(|k| r[0][k].min(p[k] - radius)), std::array::from_fn(|k| r[1][k].max(p[k] + radius))]);
    let all: Vec<Vec3> = lines.iter().flat_map(|l| places(l, radius / 2.0, room)).collect();
    for (turn, at) in all.iter().enumerate() {
        if !go(turn as f64 / all.len() as f64) {
            return Err(STOPPED.into());
        }
        let mut under: Vec<(usize, f64)> = points.par_iter().enumerate().with_min_len(1 << 12).map(|(i, p)| (i, length(minus(*p, *at)))).filter(|u| u.1 < radius).collect();
        let Some(first) = under.iter().min_by(|a, b| a.1.total_cmp(&b.1)).map(|u| facing[u.0]) else { continue };
        under.retain(|u| (0..3).map(|k| facing[u.0][k] * first[k]).sum::<f64>() > 0.3);
        if under.len() < 4 {
            continue;
        }
        let (centre, normal) = fit(&under.iter().map(|u| points[u.0]).collect::<Vec<_>>());
        for (i, near) in under.into_iter().filter(|u| !held[u.0]) {
            let p = points[i];
            let far = (0..3).map(|k| (p[k] - centre[k]) * normal[k]).sum::<f64>();
            let by = far * strength * less(near, radius);
            points[i] = std::array::from_fn(|k| p[k] - by * normal[k]);
        }
    }
    Ok(())
}

/// The way the surface faces at each corner, evened out over so many rings around it.
pub fn ways(points: &[Vec3], triangles: &[[u32; 3]], rings: usize) -> Vec<Vec3> {
    let straight = |all: Vec<Vec3>| -> Vec<Vec3> { all.into_iter().map(|w| w.map(|v| v / length(w).max(1e-12))).collect() };
    let mut ways = vec![[0.0; 3]; points.len()];
    for t in triangles {
        let [a, b, c] = t.map(|i| points[i as usize]);
        let n = cross(minus(b, a), minus(c, a));
        t.iter().for_each(|&i| (0..3).for_each(|k| ways[i as usize][k] += n[k]));
    }
    ways = straight(ways);
    for _ in 0..rings {
        let mut next = ways.clone();
        for t in triangles {
            let sum: Vec3 = std::array::from_fn(|k| t.iter().map(|&i| ways[i as usize][k]).sum());
            t.iter().for_each(|&i| (0..3).for_each(|k| next[i as usize][k] += sum[k]));
        }
        ways = straight(next);
    }
    ways
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_gone_along_in_even_steps() {
        let room = [[-1.0; 3], [11.0, 1.0, 1.0]];
        // It goes on for a thousand kilometres, but not here.
        let all = places(&[[0.0; 3], [0.01, 0.0, 0.0], [10.0, 0.0, 0.0], [1e9, 0.0, 0.0]], 1.0, room);
        assert!(all.windows(2).all(|w| (0.49..1.51).contains(&length(minus(w[1], w[0])))), "{all:?}");
        assert!((10..14).contains(&all.len()) && all[all.len() - 1][0] > 9.4);
        assert_eq!(places(&[[1.0; 3]], 1.0, room), [[1.0; 3]]);
        let got = share(&[[5.0, 0.0, 0.0], [5.0, 1.0, 0.0], [5.0, 2.0, 0.0]], &[vec![[0.0; 3], [10.0, 0.0, 0.0]], vec![[5.0, 9.0, 0.0]]], 2.0, &mut |_| true).unwrap();
        assert!(got[0] == 1.0 && (got[1] - 0.5625).abs() < 1e-9 && got[2] == 0.0);
    }
}
