//! Walls of a thickness: the inside of a hollow body, and a second side for a surface.

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::closed::{mates, untangled, used};
use crate::edit::NONE;
use crate::fewer::Shape;
use crate::finish::{length, minus};
use crate::make::Tree;
use crate::mend::Go;
use crate::mesh::root;
use crate::planes::cross;
use crate::refine::STOPPED;

/// Most places along the longest side of the thing that are looked at.
const ALONG: f64 = 320.0;
/// How far corners that only touched are pulled apart, as a share of the way to those around.
const APART: f64 = 0.2;

/// The surface inside a closed one that is `wall` mm away from it everywhere, facing into the
/// hollow.
pub fn inside(shape: &Shape, wall: f64, finest: f64, go: Go) -> Result<Shape, String> {
    let (low, high) = shape.points.iter().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(l, h), p| (std::array::from_fn(|k| l[k].min(p[k])), std::array::from_fn(|k| h[k].max(p[k]))));
    let longest = (0..3).map(|k| high[k] - low[k]).fold(0.0, f64::max);
    let cell = (wall / 3.0).max(finest).max(longest / ALONG);
    if wall < 1.5 * cell {
        return Err(format!("a wall this thin cannot be made in something this large; at least {:.1} mm", (15.0 * cell).ceil() / 10.0));
    }
    // Two places more all around, which are outside for certain.
    let origin: Vec3 = low.map(|v| v - 2.0 * cell);
    let size: [usize; 3] = std::array::from_fn(|k| ((high[k] - low[k]) / cell).ceil() as usize + 5);
    let [w, h, d] = size;
    let at = |i: usize| -> Vec3 { [i % w, i / w % h, i / w / h].iter().zip(origin).map(|(n, o)| o + *n as f64 * cell).collect::<Vec<_>>().try_into().expect("three") };
    let tree = Tree::new(&shape.points, &shape.triangles);
    let mut far: Vec<f32> = Vec::with_capacity(w * h * d);
    for z in 0..d {
        if !go(0.8 * z as f64 / d as f64) {
            return Err(STOPPED.into());
        }
        let layer: Vec<f32> = (z * w * h..(z + 1) * w * h).into_par_iter().map(|i| tree.distance(at(i), wall + 2.0 * cell) as f32).collect();
        far.extend(layer);
    }
    // What can be reached from outside without coming near the surface is outside. Between two
    // places beside each other the surface is never further than one cell from both.
    let near = cell as f32;
    let mut outside = vec![false; far.len()];
    outside[0] = true;
    let mut open = vec![0usize];
    while let Some(i) = open.pop() {
        let p = [i % w, i / w % h, i / w / h];
        for (k, step) in [1, w, w * h].into_iter().enumerate() {
            for j in [(p[k] > 0).then(|| i - step), (p[k] + 1 < size[k]).then(|| i + step)].into_iter().flatten() {
                if far[j] > near && !std::mem::replace(&mut outside[j], true) {
                    open.push(j);
                }
            }
        }
    }
    // A room that is there already is closed off from outside, or its mouth is too narrow to be seen.
    let mut seen = outside.clone();
    for first in 0..far.len() {
        if far[first] <= near || std::mem::replace(&mut seen[first], true) {
            continue;
        }
        let (mut room, mut next) = (vec![first], 0);
        while let Some(&i) = room.get(next) {
            next += 1;
            let p = [i % w, i / w % h, i / w / h];
            for (k, step) in [1, w, w * h].into_iter().enumerate() {
                for j in [(p[k] > 0).then(|| i - step), (p[k] + 1 < size[k]).then(|| i + step)].into_iter().flatten() {
                    if far[j] > near && !std::mem::replace(&mut seen[j], true) {
                        room.push(j);
                    }
                }
            }
        }
        let some = room.iter().step_by(room.len() / 50 + 1);
        let (front, all) = some.filter_map(|&i| tree.closest(at(i), f64::INFINITY, |_| true).map(|(_, on, n)| {
            let [a, b, c] = shape.triangles[n as usize].map(|c| shape.points[c as usize]);
            let (n, way) = (cross(minus(b, a), minus(c, a)), minus(at(i), on));
            (0..3).map(|k| n[k] * way[k]).sum::<f64>() > 0.0
        })).fold((0, 0), |s, front| (s.0 + usize::from(front), s.1 + 1));
        if 2 * front > all {
            room.iter().for_each(|&i| outside[i] = true);
        }
    }
    // Above zero in the hollow.
    let value = |i: usize| if outside[i] { -1.0 } else { f64::from(far[i]) - wall };
    if !(0..far.len()).any(|i| value(i) > 0.0) {
        return Err("there is no room inside for a wall this thick. If the mesh has open holes, close them first".into());
    }
    // One corner in each cell the surface goes through, in the middle of where it meets its edges.
    let mut number = vec![NONE; far.len()];
    let mut out = Shape::default();
    for z in 0..d - 1 {
        for y in 0..h - 1 {
            for x in 0..w - 1 {
                let i = x + w * (y + h * z);
                let corner = |n: usize| i + (n & 1) + w * (n >> 1 & 1) + w * h * (n >> 2);
                let v: [f64; 8] = std::array::from_fn(|n| value(corner(n)));
                if v.iter().all(|v| *v > 0.0) || v.iter().all(|v| *v <= 0.0) {
                    continue;
                }
                let (mut sum, mut count) = ([0.0; 3], 0.0);
                for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
                    if (v[a] > 0.0) != (v[b] > 0.0) {
                        let (p, q, t) = (at(corner(a)), at(corner(b)), v[a] / (v[a] - v[b]));
                        (0..3).for_each(|k| sum[k] += p[k] + (q[k] - p[k]) * t);
                        count += 1.0;
                    }
                }
                number[i] = out.points.len() as u32;
                out.points.push(sum.map(|s| s / count));
                // Nobody has seen it.
                out.looks.push([150.0, 150.0, 150.0, 1.0]);
            }
        }
    }
    if !go(0.9) {
        return Err(STOPPED.into());
    }
    for z in 1..d - 1 {
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = x + w * (y + h * z);
                for (step, u, v) in [(1, w, w * h), (w, w * h, 1), (w * h, 1, w)] {
                    let (a, b) = (value(i) > 0.0, value(i + step) > 0.0);
                    if a == b {
                        continue;
                    }
                    let q = [i - u - v, i - v, i, i - u].map(|c| number[c]);
                    // Facing the hollow, which is where the value is above zero.
                    let q = if a { [q[0], q[3], q[2], q[1]] } else { q };
                    out.triangles.extend([[q[0], q[1], q[2]], [q[0], q[2], q[3]]]);
                }
            }
        }
    }
    Ok(used(untangled(out, APART)))
}

/// Where each corner goes when the surface moves `mm` against the way it faces, all of it as far.
/// In a bend that is narrower than that, corners come together where both of its sides end.
pub fn further(shape: &Shape, mm: f64) -> Vec<Vec3> {
    let count = shape.points.len();
    let mut ways = vec![[0.0; 3]; count];
    let faces: Vec<Vec3> = shape.triangles.iter().map(|t| {
        let [a, b, c] = t.map(|i| shape.points[i as usize]);
        let n = cross(minus(b, a), minus(c, a));
        n.map(|v| v / length(n).max(1e-12))
    }).collect();
    for (t, n) in shape.triangles.iter().zip(&faces) {
        let p = t.map(|i| shape.points[i as usize]);
        for (k, &c) in t.iter().enumerate() {
            let (a, b) = (minus(p[(k + 1) % 3], p[k]), minus(p[(k + 2) % 3], p[k]));
            let angle = length(cross(a, b)).atan2((0..3).map(|i| a[i] * b[i]).sum());
            (0..3).for_each(|i| ways[c as usize][i] += n[i] * angle);
        }
    }
    let ways: Vec<Vec3> = ways.into_iter().map(|w| w.map(|v| v / length(w).max(1e-12))).collect();
    // Along an edge the corner goes further, so that the walls beside it are as thick as asked.
    let mut least = vec![1.0f64; count];
    for (t, n) in shape.triangles.iter().zip(&faces) {
        for &c in t {
            let along = (0..3).map(|k| n[k] * ways[c as usize][k]).sum::<f64>();
            least[c as usize] = least[c as usize].min(along);
        }
    }
    let (tree, far) = (Tree::new(&shape.points, &shape.triangles), mm.abs());
    (0..count).into_par_iter().map(|i| {
        let mut p: Vec3 = std::array::from_fn(|k| shape.points[i][k] - ways[i][k] * mm / least[i].clamp(0.5, 1.0));
        // Too close to another place of the surface it would lie behind what comes from there.
        for _ in 0..12 {
            let Some((_, at, _)) = tree.closest(p, 0.99 * far, |_| true) else { break };
            let way = minus(p, at);
            let l = length(way);
            if l < 1e-6 {
                break;
            }
            p = std::array::from_fn(|k| at[k] + way[k] * far / l);
        }
        p
    }).collect()
}

/// Gives a surface a second side `mm` behind it, or before it when that is less than nothing,
/// and a rim between the two. Only what comes new: its corners follow those of the surface.
/// Nothing of a closed surface gets a rim, so it becomes hollow or grows a skin. Also says from
/// where on the surface each of them comes.
pub fn second_side(shape: &Shape, mm: f64) -> (Shape, Vec<Vec3>) {
    let count = shape.points.len();
    // Where the surface only touches itself in a corner, each side of it gets one of its own.
    let mates = mates(&shape.points, &shape.triangles);
    let mut parent: Vec<u32> = (0..3 * shape.triangles.len() as u32).collect();
    for (s, &m) in (0u32..).zip(&mates).filter(|m| *m.1 != NONE) {
        let after = |s: u32| s / 3 * 3 + (s % 3 + 1) % 3;
        for (a, b) in [(s, after(m)), (after(s), m)] {
            let (a, b) = (root(&mut parent, a), root(&mut parent, b));
            parent[a.max(b) as usize] = a.min(b);
        }
    }
    let mut number = vec![NONE; parent.len()];
    let mut apart = Shape::default();
    let mut ends = Vec::with_capacity(parent.len());
    for s in 0..parent.len() as u32 {
        let n = &mut number[root(&mut parent, s) as usize];
        if *n == NONE {
            *n = apart.points.len() as u32;
            let c = shape.triangles[s as usize / 3][s as usize % 3] as usize;
            apart.points.push(shape.points[c]);
            apart.looks.push(shape.looks[c]);
        }
        ends.push(*n);
    }
    apart.triangles = ends.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    let points = further(&apart, mm);
    let other = |c: u32| c + count as u32;
    let mut triangles: Vec<[u32; 3]> = apart.triangles.iter().map(|t| [other(t[0]), other(t[2]), other(t[1])]).collect();
    for (s, _) in mates.iter().enumerate().filter(|m| *m.1 == NONE) {
        let (k, l) = (s % 3, (s % 3 + 1) % 3);
        let (t, u) = (shape.triangles[s / 3], apart.triangles[s / 3]);
        triangles.extend([[t[l], t[k], other(u[k])], [t[l], other(u[k]), other(u[l])]]);
    }
    let mut all = shape.points.clone();
    all.extend(points);
    let free: Vec<bool> = (0..all.len()).map(|i| i >= count).collect();
    together(&all, &mut triangles, &free, (0.05 * mm.abs()).min(0.1));
    // Without those that went into others.
    let (mut number, mut new, mut feet) = (vec![NONE; all.len()], Shape::default(), Vec::new());
    new.triangles = triangles.into_iter().map(|t| t.map(|c| {
        if (c as usize) < count {
            return c;
        }
        let n = &mut number[c as usize];
        if *n == NONE {
            *n = other(new.points.len() as u32);
            new.points.push(all[c as usize]);
            feet.push(apart.points[c as usize - count]);
            let l = apart.looks[c as usize - count];
            new.looks.push([l[0], l[1], l[2], 1.0]);
        }
        *n
    })).collect();
    (new, feet)
}

/// Makes one of corners closer than `near` to each other, as they come together in a narrow
/// bend, where that leaves the surface whole. Only those that are free.
pub fn together(points: &[Vec3], triangles: &mut Vec<[u32; 3]>, free: &[bool], near: f64) {
    let mut at: Vec<Vec<u32>> = vec![Vec::new(); points.len()];
    for (n, t) in (0u32..).zip(triangles.iter()) {
        t.iter().for_each(|&c| at[c as usize].push(n));
    }
    let next_to = |at: &[Vec<u32>], triangles: &[[u32; 3]], c: u32| {
        let mut all: Vec<u32> = at[c as usize].iter().flat_map(|&n| triangles[n as usize]).filter(|&o| o != c).collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    for _ in 0..6 {
        let far = |a: u32, b: u32| length(minus(points[a as usize], points[b as usize]));
        let mut short: Vec<(f64, u32, u32)> = triangles.par_iter().filter(|t| t[0] != NONE).flat_map_iter(|t| (0..3).map(|k| (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]))))
            .filter(|e| free[e.0 as usize] && free[e.1 as usize]).map(|(a, b)| (far(a, b), a, b)).filter(|e| e.0 < near).collect();
        short.par_sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        short.dedup();
        let mut went = false;
        for (_, kept, gone) in short {
            let both: Vec<u32> = at[gone as usize].iter().copied().filter(|&n| triangles[n as usize].contains(&kept)).collect();
            let (a, b) = (next_to(&at, triangles, gone), next_to(&at, triangles, kept));
            let common = a.iter().filter(|c| b.binary_search(c).is_ok()).count();
            if both.is_empty() || both.len() > 2 || common != both.len() || a.len() + b.len() - common < 6 {
                continue;
            }
            for n in both {
                triangles[n as usize].iter().for_each(|&c| at[c as usize].retain(|&m| m != n));
                triangles[n as usize] = [NONE; 3];
            }
            for n in std::mem::take(&mut at[gone as usize]) {
                triangles[n as usize] = triangles[n as usize].map(|c| if c == gone { kept } else { c });
                at[kept as usize].push(n);
            }
            went = true;
        }
        if !went {
            break;
        }
    }
    triangles.retain(|t| t[0] != NONE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fewer::flaws;
    use crate::fewer::tests::volume;

    /// A ball of this radius around a place, closed.
    fn ball(radius: f64) -> Shape {
        let mut shape = Shape::default();
        let (rings, sides) = (40u32, 80u32);
        let mut put = |a: f64, b: f64| {
            shape.points.push([40.0 + radius * a.sin() * b.cos(), 40.0 + radius * a.sin() * b.sin(), 40.0 + radius * a.cos()]);
            shape.looks.push([1.0; 4]);
        };
        put(0.0, 0.0);
        (1..rings).for_each(|r| (0..sides).for_each(|s| put(std::f64::consts::PI * f64::from(r) / f64::from(rings), std::f64::consts::TAU * f64::from(s) / f64::from(sides))));
        put(std::f64::consts::PI, 0.0);
        let c = |r: u32, s: u32| if r == 0 { 0 } else if r == rings { 1 + (rings - 1) * sides } else { 1 + (r - 1) * sides + s % sides };
        for r in 0..rings {
            for s in 0..sides {
                if r > 0 { shape.triangles.push([c(r, s), c(r + 1, s), c(r, s + 1)]); }
                if r + 1 < rings { shape.triangles.push([c(r, s + 1), c(r + 1, s), c(r + 1, s + 1)]); }
            }
        }
        shape
    }

    fn of_ball(radius: f64) -> f64 {
        4.0 / 3.0 * std::f64::consts::PI * f64::powi(radius, 3)
    }

    #[test]
    fn the_hollow_of_a_ball_is_a_ball() {
        let hollow = inside(&ball(20.0), 3.0, 0.5, &mut |_| true).unwrap();
        assert_eq!(flaws(&hollow.triangles), 0);
        // Turned round, as it is the surface of what is not there.
        let v = -volume(&hollow);
        assert!((v / of_ball(17.0) - 1.0).abs() < 0.02, "{v} {}", of_ball(17.0));
        let off = hollow.points.iter().map(|p| (length(minus(*p, [40.0; 3])) - 17.0).abs()).fold(0.0, f64::max);
        assert!(off < 0.1, "{off}");
        assert!(inside(&ball(20.0), 25.0, 0.5, &mut |_| true).err().unwrap().contains("no room"));
        assert!(inside(&ball(20.0), 0.1, 0.5, &mut |_| true).err().unwrap().contains("thin"));
        // A second time there is the room from before, and nothing comes into it.
        let mut shell = ball(20.0);
        let count = shell.points.len() as u32;
        shell.points.extend(&hollow.points);
        shell.looks.extend(&hollow.looks);
        shell.triangles.extend(hollow.triangles.iter().map(|t| t.map(|c| c + count)));
        assert!(inside(&shell, 2.0, 0.5, &mut |_| true).err().unwrap().contains("no room"));
        // Open at the top.
        let mut open = ball(20.0);
        open.triangles.retain(|t| t.iter().any(|&c| open.points[c as usize][2] < 55.0));
        assert!(inside(&open, 3.0, 0.5, &mut |_| true).err().unwrap().contains("close"));
        assert_eq!(inside(&ball(20.0), 3.0, 0.5, &mut |_| false).err().unwrap(), STOPPED);
    }

    #[test]
    fn surfaces_that_touch_in_a_corner_get_walls_of_their_own() {
        let points = vec![[10.0, 10.0, 9.0], [20.0, 10.0, 9.0], [15.0, 20.0, 9.0], [10.0, 30.0, 9.0], [20.0, 30.0, 9.0]];
        let mut all = Shape { looks: vec![[1.0; 4]; 5], points, triangles: vec![[0, 1, 2], [2, 4, 3]] };
        let new = second_side(&all, 1.0).0;
        assert_eq!((new.points.len(), new.triangles.len()), (6, 2 + 12));
        (all.points.extend(new.points), all.looks.extend(new.looks), all.triangles.extend(new.triangles));
        assert_eq!(flaws(&all.triangles), 0);
    }

    #[test]
    fn a_bowl_gets_a_wall() {
        let mut bowl = ball(20.0);
        bowl.triangles.retain(|t| t.iter().all(|&c| bowl.points[c as usize][2] < 40.0 + 1e-6));
        for mm in [2.0, -2.0] {
            let new = second_side(&bowl, mm).0;
            let mut all = bowl.clone();
            (all.points.extend(new.points), all.looks.extend(new.looks), all.triangles.extend(new.triangles));
            assert_eq!(flaws(&all.triangles), 0);
            let (want, v) = ((of_ball(20.0) - of_ball(20.0 - mm)) / 2.0, volume(&all));
            assert!((v / want - 1.0).abs() < 0.03, "{mm}: {v} {want}");
        }
    }
}
