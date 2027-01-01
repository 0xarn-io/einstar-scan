//! Works on the shape of a finished mesh: evens out the noise of the scanner.

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::finish::{length, minus};
use crate::planes::cross;

/// How much noise is taken out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Smooth {
    #[default]
    Off,
    Light,
    Strong,
}

const NAMES: [(&str, Smooth); 3] = [("off", Smooth::Off), ("light", Smooth::Light), ("strong", Smooth::Strong)];

impl Smooth {
    pub fn named(name: &str) -> Option<Self> {
        NAMES.iter().find(|n| n.0 == name).map(|n| n.1)
    }

    pub fn name(self) -> &'static str {
        NAMES.iter().find(|n| n.1 == self).map_or("", |n| n.0)
    }

    /// No corner moves further than this, in mm, so no real edge is rounded off by more.
    pub fn most(self) -> f64 {
        match self {
            Smooth::Off => 0.0,
            Smooth::Light => 0.1,
            Smooth::Strong => 0.3,
        }
    }

    /// How often directions are evened out. Each time reaches one triangle further.
    fn rounds(self) -> usize {
        match self {
            Smooth::Off => 0,
            Smooth::Light => 4,
            Smooth::Strong => 16,
        }
    }
}

/// Triangles whose directions differ by about this much (the length between two unit vectors;
/// about 20 degrees) belong to different faces of the thing, and do not even each other out.
const SAME_FACE: f64 = 0.35;
/// How often the corners are moved towards the directions found.
const MOVES: usize = 10;

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(a: Vec3) -> Vec3 {
    let l = length(a).max(1e-12);
    a.map(|v| v / l)
}

/// Which triangles each corner has, one list after the other, and where each list starts.
pub fn around(corners: usize, triangles: &[[u32; 3]]) -> (Vec<u32>, Vec<u32>) {
    let mut start = vec![0u32; corners + 1];
    triangles.iter().flatten().for_each(|&c| start[c as usize + 1] += 1);
    for i in 0..corners {
        start[i + 1] += start[i];
    }
    let mut next = start.clone();
    let mut list = vec![0u32; triangles.len() * 3];
    for (n, t) in (0u32..).zip(triangles) {
        for &c in t {
            list[next[c as usize] as usize] = n;
            next[c as usize] += 1;
        }
    }
    (start, list)
}

/// Evens out the directions of the triangles, each among those around it that face about the
/// same way, and then moves the corners to fit. Edges stay, as the two sides of one do not
/// mix. Corners move by whole steps of `step` mm, as they are kept later. `go` gets the
/// share done and can stop it.
pub fn smooth(points: &mut [Vec3], triangles: &[[u32; 3]], how: Smooth, step: f64, go: &mut dyn FnMut(f64) -> Result<(), String>) -> Result<(), String> {
    if how == Smooth::Off {
        return Ok(());
    }
    let (start, list) = around(points.len(), triangles);
    let of = |c: u32| &list[start[c as usize] as usize..start[c as usize + 1] as usize];
    // Direction times area, and the middle.
    let faces: Vec<(Vec3, Vec3)> = triangles
        .par_iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| points[i as usize]);
            (cross(minus(b, a), minus(c, a)), std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0))
        })
        .collect();
    let mut ways: Vec<Vec3> = faces.par_iter().map(|f| unit(f.0)).collect();
    // Across this distance the influence fades.
    let reach = {
        let some = faces.iter().step_by(faces.len() / 10_000 + 1);
        2.0 * (some.clone().map(|f| length(f.0)).sum::<f64>() / some.count().max(1) as f64).sqrt()
    };
    let steps = (how.rounds() + 2) as f64;
    for round in 0..how.rounds() {
        go(round as f64 / steps)?;
        ways = (0..triangles.len())
            .into_par_iter()
            .map(|i| {
                let (way, middle) = (ways[i], faces[i].1);
                let mut sum = [0.0; 3];
                for &c in &triangles[i] {
                    for &n in of(c) {
                        let n = n as usize;
                        let (apart, turned) = (minus(faces[n].1, middle), minus(ways[n], way));
                        let weight = length(faces[n].0) * (-dot(apart, apart) / (2.0 * reach * reach) - dot(turned, turned) / (2.0 * SAME_FACE * SAME_FACE)).exp();
                        (0..3).for_each(|k| sum[k] += weight * ways[n][k]);
                    }
                }
                if dot(sum, sum) > 0.0 { unit(sum) } else { way }
            })
            .collect();
    }
    go((steps - 2.0) / steps)?;
    let before = points.to_vec();
    let most = how.most();
    for _ in 0..MOVES {
        go((steps - 1.0) / steps)?;
        let middles: Vec<Vec3> = triangles.par_iter().map(|t| std::array::from_fn(|k| t.iter().map(|&i| points[i as usize][k]).sum::<f64>() / 3.0)).collect();
        points.par_iter_mut().enumerate().for_each(|(i, p)| {
            let mine = of(i as u32);
            if mine.is_empty() {
                return;
            }
            let mut by = [0.0; 3];
            for &t in mine {
                let way = ways[t as usize];
                let far = dot(way, minus(middles[t as usize], *p));
                (0..3).for_each(|k| by[k] += way[k] * far / mine.len() as f64);
            }
            let moved = minus(std::array::from_fn(|k| p[k] + by[k]), before[i]);
            let share = (most / length(moved).max(1e-12)).min(1.0);
            *p = std::array::from_fn(|k| before[i][k] + moved[k] * share);
        });
    }
    points.par_iter_mut().zip(&before).for_each(|(p, old)| {
        let way = minus(*p, *old).map(|v| v / step);
        // The nearest whole step, or the one before it if that is too far.
        let near = way.map(f64::round);
        let steps = if length(near) * step > most { way.map(f64::trunc) } else { near };
        *p = std::array::from_fn(|k| old[k] + steps[k] * step);
    });
    Ok(())
}
