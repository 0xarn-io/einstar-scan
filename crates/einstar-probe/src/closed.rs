//! Makes a mesh watertight: every edge has exactly two triangles, and
//! every corner belongs to one fan of them. Then closes what is open.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::fewer::Shape;
use crate::finish::{ears, length, minus};
use crate::mesh::root;
use crate::planes::cross;

pub const NONE: u32 = u32::MAX;
/// Pieces with less surface than this share of the largest are left out: nothing would hold
/// them in a print.
pub const LOOSE: f64 = 0.02;
/// How far corners that only touched are pulled apart for printing, as a share of the way to
/// those around.
const APART: f64 = 0.2;
/// A piece with more surface than this is worth a word when it is left out, in square mm.
pub const WORTH: f64 = 100.0;

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The side of a triangle that goes on behind each side; `NONE` where the surface is open.
/// Side k of triangle n is 3 n + k and goes from its corner k to the next one.
pub fn mates(points: &[Vec3], triangles: &[[u32; 3]]) -> Vec<u32> {
    let mut sides: Vec<(u32, u32, bool, u32)> = (0u32..).zip(triangles).flat_map(|(n, t)| (0..3).map(move |k| (n * 3 + k as u32, t[k], t[(k + 1) % 3]))).map(|(s, a, b)| (a.min(b), a.max(b), a > b, s)).collect();
    sides.par_sort_unstable();
    let mut mates = vec![NONE; sides.len()];
    let mut join = |a: u32, b: u32| (mates[a as usize], mates[b as usize]) = (b, a);
    for same in sides.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        match same {
            [_] => {}
            [(_, _, false, a), (_, _, true, b)] => join(*a, *b),
            _ => {
                // More than two meet here. Seen along the edge upwards, going round to the left,
                // a triangle that uses the edge downwards has the inside of the thing behind it,
                // up to the next one that uses it upwards. Those two belong together.
                let (low, high) = (points[same[0].0 as usize], points[same[0].1 as usize]);
                let axis = minus(high, low);
                let axis = axis.map(|v| v / length(axis).max(1e-12));
                let out = |side: u32| -> Vec3 {
                    let d = minus(points[triangles[side as usize / 3][(side as usize % 3 + 2) % 3] as usize], low);
                    std::array::from_fn(|k| d[k] - dot(d, axis) * axis[k])
                };
                let x = out(same[0].3);
                let y = cross(axis, x);
                let mut round: Vec<(f64, bool, u32)> = same.iter().map(|s| (dot(out(s.3), y).atan2(dot(out(s.3), x)), s.2, s.3)).collect();
                round.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
                let mut waiting: Vec<u32> = Vec::new();
                let mut done: Vec<u32> = Vec::new();
                for &(_, down, side) in round.iter().chain(&round) {
                    if done.contains(&side) || waiting.contains(&side) {
                        continue;
                    }
                    if down {
                        waiting.push(side);
                    } else if let Some(other) = waiting.pop() {
                        join(other, side);
                        done.extend([other, side]);
                    }
                }
            }
        }
    }
    mates
}

/// Gives every fan of triangles a corner of its own, and every edge not more than two triangles.
/// Corners that were one stay in the same place, or go `apart` by this share of the way to those
/// around. In the same place, a few edges can keep more than two triangles.
pub fn untangled(mut shape: Shape, apart: f64) -> Shape {
    // Two triangles on the same corners are nothing when they face opposite ways, and one too
    // many when they face the same way. Only for printing does the first matter.
    let mut same: Vec<([u32; 3], bool, u32)> = (0u32..).zip(&shape.triangles).map(|(n, t)| { let mut s = *t; s.sort_unstable(); (s, s == *t || s == [t[1], t[2], t[0]] || s == [t[2], t[0], t[1]], n) }).collect();
    same.par_sort_unstable();
    let mut left = vec![true; shape.triangles.len()];
    for some in same.chunk_by(|a, b| a.0 == b.0) {
        let (one, other) = (some.iter().filter(|s| s.1).count(), some.iter().filter(|s| !s.1).count());
        let flat = some[0].0[0] == some[0].0[1] || some[0].0[1] == some[0].0[2];
        let both = apart == 0.0 || one != other;
        let mut keep = [!flat && both && (apart == 0.0 || one > other), !flat && both && (apart == 0.0 || other > one)];
        for s in some {
            left[s.2 as usize] = std::mem::take(&mut keep[usize::from(!s.1)]);
        }
    }
    let mut stays = left.iter();
    shape.triangles.retain(|_| *stays.next().unwrap());

    let mates = mates(&shape.points, &shape.triangles);
    // Corner k of triangle n is 3 n + k; those of one fan become one.
    let mut fan: Vec<u32> = (0..mates.len() as u32).collect();
    let next = |s: u32| if s % 3 == 2 { s - 2 } else { s + 1 };
    for (s, &m) in (0u32..).zip(&mates).filter(|(s, m)| **m != NONE && s < *m) {
        for (a, b) in [(s, next(m)), (next(s), m)] {
            let (a, b) = (root(&mut fan, a), root(&mut fan, b));
            fan[b as usize] = a;
        }
    }
    let mut number = vec![NONE; fan.len()];
    let mut from = Vec::new();
    let mut triangles = Vec::with_capacity(shape.triangles.len());
    for (n, t) in shape.triangles.iter().enumerate() {
        triangles.push(std::array::from_fn(|k| {
            let r = root(&mut fan, (n * 3 + k) as u32) as usize;
            if number[r] == NONE {
                number[r] = from.len() as u32;
                from.push(t[k]);
            }
            number[r]
        }));
    }
    let mut uses = vec![0u32; shape.points.len()];
    from.iter().for_each(|&i| uses[i as usize] += 1);
    // What was one corner of several fans goes a little way into each.
    let mut pull = vec![([0.0; 3], 0.0); from.len()];
    for t in &triangles {
        let t: &[u32; 3] = t;
        for k in 0..3 {
            let sum = &mut pull[t[k] as usize];
            for o in [t[(k + 1) % 3], t[(k + 2) % 3]] {
                let p = shape.points[from[o as usize] as usize];
                (0..3).for_each(|i| sum.0[i] += p[i]);
                sum.1 += 1.0;
            }
        }
    }
    let points = from.iter().zip(&pull).map(|(&i, (sum, n))| {
        let p = shape.points[i as usize];
        if uses[i as usize] < 2 { p } else { std::array::from_fn(|k| p[k] + (sum[k] / n - p[k]) * apart) }
    });
    let mut out = Shape { points: points.collect(), looks: from.iter().map(|&i| shape.looks[i as usize]).collect(), triangles };

    // Two fans can share both ends of an edge and still be two surfaces there. For printing one
    // of them gets a corner in the middle of it. (With both triangles of a flap there, which
    // only stay otherwise, that would never end.)
    if apart == 0.0 {
        return out;
    }
    loop {
        let n = out.triangles.len() as u32;
        let mut sides: Vec<(u32, u32, u32)> = (0..n * 3).map(|s| { let t = out.triangles[s as usize / 3]; let (a, b) = (t[s as usize % 3], t[(s as usize + 1) % 3]); (a.min(b), a.max(b), s) }).collect();
        sides.par_sort_unstable();
        let many: Vec<&[(u32, u32, u32)]> = sides.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).filter(|s| s.len() > 2).collect();
        if many.is_empty() {
            return out;
        }
        let pairs = self::mates(&out.points, &out.triangles);
        let mut touched = HashSet::new();
        for same in many {
            let side = same[0].2;
            let both: Vec<u32> = [side, pairs[side as usize]].into_iter().filter(|&s| s != NONE).collect();
            if both.iter().any(|s| touched.contains(&(s / 3))) {
                continue;
            }
            let (a, b) = (same[0].0 as usize, same[0].1 as usize);
            let apex: Vec<Vec3> = both.iter().map(|&s| out.points[out.triangles[s as usize / 3][(s as usize % 3 + 2) % 3] as usize]).collect();
            let middle: Vec3 = std::array::from_fn(|k| (out.points[a][k] + out.points[b][k]) / 2.0);
            let new = out.points.len() as u32;
            out.points.push(std::array::from_fn(|k| middle[k] + (apex.iter().map(|p| p[k]).sum::<f64>() / apex.len() as f64 - middle[k]) * apart));
            out.looks.push(std::array::from_fn(|k| (out.looks[a][k] + out.looks[b][k]) / 2.0));
            for s in both {
                let (t, k) = (s as usize / 3, s as usize % 3);
                let old = out.triangles[t];
                touched.insert(s / 3);
                out.triangles[t][(k + 1) % 3] = new;
                let mut other = old;
                other[k] = new;
                out.triangles.push(other);
            }
        }
    }
}

/// Which piece each corner belongs to.
pub fn pieces(shape: &Shape) -> Vec<u32> {
    let mut piece: Vec<u32> = (0..shape.points.len() as u32).collect();
    for t in &shape.triangles {
        let a = root(&mut piece, t[0]);
        for &o in &t[1..] {
            let b = root(&mut piece, o);
            piece[b as usize] = a;
        }
    }
    (0..piece.len() as u32).map(|i| root(&mut piece, i)).collect()
}

/// The sum of something over the triangles of each piece.
pub fn sums(shape: &Shape, piece: &[u32], of: impl Fn([Vec3; 3]) -> f64) -> HashMap<u32, f64> {
    let mut sums = HashMap::new();
    for t in &shape.triangles {
        *sums.entry(piece[t[0] as usize]).or_default() += of(t.map(|i| shape.points[i as usize]));
    }
    sums
}

/// Leaves out small loose pieces. Returns how many of those were more than crumbs, and the share
/// of the surface all of them had.
pub fn without_loose(shape: &mut Shape) -> (usize, f64) {
    let piece = pieces(shape);
    let area = sums(shape, &piece, |[a, b, c]| length(cross(minus(b, a), minus(c, a))) / 2.0);
    let largest = area.values().copied().fold(0.0, f64::max);
    shape.triangles.retain(|t| area[&piece[t[0] as usize]] >= LOOSE * largest);
    let out = || area.values().filter(|a| **a < LOOSE * largest);
    (out().filter(|a| **a > WORTH).count(), out().sum::<f64>() / area.values().sum::<f64>().max(1e-12))
}

/// A watertight mesh of this one, with a flat cover on every hole. Small loose pieces are left
/// out, as `without_loose` tells. `go` can stop it.
pub fn closed(shape: Shape, go: &mut dyn FnMut(f64) -> Result<(), String>) -> Result<(Shape, usize, f64), String> {
    go(0.0)?;
    let mut shape = untangled(shape, APART);
    go(0.5)?;
    let (pieces_out, left_out) = without_loose(&mut shape);
    let piece = pieces(&shape);

    go(0.7)?;
    let mates = mates(&shape.points, &shape.triangles);
    // The sides the filling has, by where they start: each open one the other way round.
    let mut onward: HashMap<u32, u32> = HashMap::new();
    for (s, _) in mates.iter().enumerate().filter(|m| *m.1 == NONE) {
        let t = shape.triangles[s / 3];
        onward.insert(t[(s % 3 + 1) % 3], t[s % 3]);
    }
    let on_rim: HashSet<u32> = onward.keys().copied().collect();
    let opened: HashSet<u32> = on_rim.iter().map(|&c| piece[c as usize]).collect();
    // Edges there are between corners of rims; the filling may not use those again.
    let mut taken: HashSet<(u32, u32)> = HashSet::new();
    let mut ways: HashMap<u32, Vec3> = HashMap::new();
    for t in shape.triangles.iter().filter(|t| t.iter().any(|c| on_rim.contains(c))) {
        let [a, b, c] = t.map(|i| shape.points[i as usize]);
        let n = cross(minus(b, a), minus(c, a));
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if on_rim.contains(&a) {
                let way = ways.entry(a).or_default();
                (0..3).for_each(|i| way[i] += n[i]);
                if on_rim.contains(&b) {
                    taken.insert((a.min(b), a.max(b)));
                }
            }
        }
    }
    let mut starts: Vec<u32> = onward.keys().copied().collect();
    starts.sort_unstable();
    for start in starts {
        let mut rim = Vec::new();
        let mut at = start;
        while let Some(next) = onward.remove(&at) {
            rim.push(at);
            at = next;
        }
        if rim.len() < 3 {
            continue;
        }
        let points: Vec<Vec3> = rim.iter().map(|&c| shape.points[c as usize]).collect();
        let around = (0..points.len()).map(|i| length(minus(points[i], points[(i + 1) % points.len()]))).sum();
        let facing = |i: usize| ways.get(&rim[i]).copied().unwrap_or_default();
        let (new, left) = ears(&points, around, facing, |a, b| taken.insert((rim[a].min(rim[b]), rim[a].max(rim[b]))));
        shape.triangles.extend(new.into_iter().map(|t| t.map(|i| rim[i])));
        // Where every way across was taken, a corner in the middle has free ways to all.
        if left.len() > 2 {
            let n = left.len() as f64;
            let middle = shape.points.len() as u32;
            shape.points.push(std::array::from_fn(|k| left.iter().map(|&i| points[i][k]).sum::<f64>() / n));
            shape.looks.push(std::array::from_fn(|k| left.iter().map(|&i| shape.looks[rim[i] as usize][k]).sum::<f32>() / n as f32));
            (0..left.len()).for_each(|i| shape.triangles.push([rim[left[i]], rim[left[(i + 1) % left.len()]], middle]));
        }
    }
    go(0.9)?;
    // A hollow seen from its inside only comes out inside out.
    let piece = pieces(&shape);
    let volume = sums(&shape, &piece, |[a, b, c]| dot(a, cross(b, c)) / 6.0);
    let opened: HashSet<u32> = opened.into_iter().map(|c| piece[c as usize]).collect();
    for t in &mut shape.triangles {
        let p = piece[t[0] as usize];
        if opened.contains(&p) && volume[&p] < 0.0 {
            t.swap(1, 2);
        }
    }
    Ok((used(shape), pieces_out, left_out))
}

/// Without the corners that no triangle has.
pub fn used(shape: Shape) -> Shape {
    let mut number = vec![NONE; shape.points.len()];
    let mut out = Shape::default();
    for t in &shape.triangles {
        out.triangles.push(t.map(|c| {
            let n = &mut number[c as usize];
            if *n == NONE {
                *n = out.points.len() as u32;
                out.points.push(shape.points[c as usize]);
                out.looks.push(shape.looks[c as usize]);
            }
            *n
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fewer::flaws;
    use crate::fewer::tests::{block, volume};

    fn shape(points: &[Vec3], triangles: &[[u32; 3]]) -> Shape {
        Shape { points: points.to_vec(), looks: vec![[1.0; 4]; points.len()], triangles: triangles.to_vec() }
    }

    /// Two cubes side by side, as `closed` gets them, with `shift` between them.
    fn cubes(shift: [u32; 3]) -> Shape {
        let mut points: Vec<Vec3> = Vec::new();
        let mut triangles = Vec::new();
        for by in [[0; 3], shift] {
            let at: Vec<u32> = (0..8u32)
                .map(|i| {
                    let p = [i & 1, i >> 1 & 1, i >> 2].iter().zip(by).map(|(a, b)| f64::from(a + b)).collect::<Vec<_>>();
                    let p = [p[0], p[1], p[2]];
                    points.iter().position(|q| *q == p).unwrap_or_else(|| { points.push(p); points.len() - 1 }) as u32
                })
                .collect();
            for [a, b, c, d] in [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]] {
                triangles.extend([[a, b, c], [a, c, d]].map(|t: [usize; 3]| t.map(|i| at[i])));
            }
        }
        shape(&points, &triangles)
    }

    #[test]
    fn things_that_touch_are_told_apart() {
        for (shift, flawed) in [([1, 1, 1], false), ([1, 1, 0], true), ([0, 1, 1], true)] {
            let two = cubes(shift);
            assert_eq!(flaws(&two.triangles) > 0, flawed);
            let whole = closed(two.clone(), &mut |_| Ok(())).unwrap().0;
            assert_eq!((flaws(&whole.triangles), whole.points.len()), (0, 16), "{shift:?}");
            println!("{shift:?}: volume {:.3}", volume(&whole));
            // Less than the two cubes, by a little at each corner they shared.
            assert!((1.6..2.0).contains(&volume(&whole)));
            let mut pieces = pieces(&whole);
            pieces.sort_unstable();
            pieces.dedup();
            assert_eq!(pieces.len(), 2);
        }
    }

    #[test]
    fn a_flap_on_an_edge_does_no_harm() {
        let points = [[0.0, 0.0, 1.0], [0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]];
        let flap = shape(&points, &[[2, 0, 1], [0, 2, 1], [1, 2, 4], [2, 1, 3]]);
        assert_eq!(untangled(flap.clone(), 0.0).triangles.len(), 4);
        let whole = closed(flap, &mut |_| Ok(())).unwrap().0;
        assert!(whole.triangles.len() >= 4 && flaws(&whole.triangles) == 0);
    }

    #[test]
    fn open_things_are_closed_and_crumbs_left_out() {
        let whole = block(0.5, 0.02);
        let (size, count) = (volume(&whole), whole.triangles.len());
        // No bottom, two holes in the top that touch at a corner, and a crumb.
        let mut open = whole.clone();
        let middle = |t: &[u32; 3]| -> Vec3 { std::array::from_fn(|k| t.iter().map(|&i| whole.points[i as usize][k]).sum::<f64>() / 3.0) };
        open.triangles.retain(|t| {
            let [x, y, z] = middle(t);
            !(z < 0.1 || z > 9.9 && ((5.0..7.0).contains(&x) && (5.0..7.0).contains(&y) || (7.0..9.0).contains(&x) && (7.0..9.0).contains(&y)))
        });
        let first = open.points.len() as u32;
        open.points.extend([[40.0, 0.0, 0.0], [41.0, 0.0, 0.0], [40.0, 1.0, 0.0]]);
        open.looks.extend([[0.0; 4]; 3]);
        open.triangles.push([first, first + 1, first + 2]);
        assert!(flaws(&open.triangles) > 100);
        let (again, pieces, left_out) = closed(open, &mut |_| Ok(())).unwrap();
        assert!(pieces == 0 && left_out > 0.0 && left_out < 0.001);
        println!("volume {size:.1} then {:.1}, {count} triangles then {}", volume(&again), again.triangles.len());
        assert!(flaws(&again.triangles) == 0 && (volume(&again) / size - 1.0).abs() < 0.01);
        assert!(again.points.iter().all(|p| p[0] < 31.0));
        // What is closed already stays as it is.
        let same = closed(whole.clone(), &mut |_| Ok(())).unwrap().0;
        assert_eq!((same.points.len(), same.triangles.len()), (whole.points.len(), count));
    }

    #[test]
    fn a_hollow_seen_from_inside_is_not_inside_out() {
        let mut hollow = block(0.5, 0.0);
        hollow.triangles.iter_mut().for_each(|t| t.swap(1, 2));
        hollow.triangles.retain(|t| t.iter().any(|&i| hollow.points[i as usize][2] < 9.9));
        let whole = closed(hollow, &mut |_| Ok(())).unwrap().0;
        assert!(flaws(&whole.triangles) == 0 && volume(&whole) > 5900.0);
    }
}
