//! Makes an edge sharp again that the scanner rounded off. Over the strip that is chosen, the
//! surfaces on both sides go on as they were, until they meet.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::calibration::Vec3;
use crate::finish::{length, minus};

/// Surfaces that face the same way, give or take so many degrees, are one.
const SAME: f64 = 30.0;

/// A place on a surface, and the way it faces there.
pub type Side = (Vec3, Vec3);

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `sides` has what is beyond the strip, for the corners at its border.
pub fn sharpened(points: &[Vec3], triangles: &[[u32; 3]], held: &[bool], sides: &[Option<Side>]) -> Vec<Vec3> {
    // Which corner of the border is closest to each, along the surface, and how far that is.
    let mut beside: Vec<Vec<u32>> = vec![Vec::new(); points.len()];
    for t in triangles {
        (0..3).for_each(|k| beside[t[k] as usize].extend([t[(k + 1) % 3], t[(k + 2) % 3]]));
    }
    let mut closest: Vec<(f64, u32)> = vec![(f64::INFINITY, 0); points.len()];
    let mut next = BinaryHeap::new();
    // Steps of a millionth of a mm can be put in order.
    for i in (0..points.len() as u32).filter(|&i| sides[i as usize].is_some()) {
        closest[i as usize] = (0.0, i);
        next.push(Reverse((0u64, i)));
    }
    while let Some(Reverse((far, i))) = next.pop() {
        let (now, from) = closest[i as usize];
        if far > (now * 1e6) as u64 {
            continue;
        }
        for &j in &beside[i as usize] {
            let to = now + length(minus(points[j as usize], points[i as usize]));
            if to < closest[j as usize].0 {
                closest[j as usize] = (to, from);
                next.push(Reverse(((to * 1e6) as u64, j)));
            }
        }
    }
    // Each triangle goes on with the surface it is closest to.
    let mut meets: Vec<Vec<Side>> = vec![Vec::new(); points.len()];
    for t in triangles {
        let near = t.map(|i| closest[i as usize]).into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).filter(|n| n.0.is_finite());
        if let Some(side) = near.and_then(|n| sides[n.1 as usize]) {
            t.iter().for_each(|&i| meets[i as usize].push(side));
        }
    }
    (0..points.len()).map(|i| {
        if held[i] {
            return points[i];
        }
        let shift = to_all(points[i], &meets[i]);
        // Surfaces that hardly cross meet far away.
        if length(shift) > closest[i].0 { points[i] } else { std::array::from_fn(|k| points[i][k] + shift[k]) }
    }).collect()
}

/// The shortest way from a point to where these surfaces meet.
fn to_all(p: Vec3, sides: &[Side]) -> Vec3 {
    let mut kinds: Vec<(Vec3, Vec<Side>)> = Vec::new();
    for s in sides {
        match kinds.iter_mut().find(|k| dot(k.0, s.1) >= SAME.to_radians().cos()) {
            Some(k) => k.1.push(*s),
            None => kinds.push((s.1, vec![*s])),
        }
    }
    kinds.truncate(3);
    let rows: Vec<(Vec3, f64)> = kinds.iter().map(|(_, all)| {
        let n: Vec3 = std::array::from_fn(|k| all.iter().map(|s| s.1[k]).sum());
        let off = all.iter().map(|s| dot(minus(s.0, p), s.1)).sum::<f64>() / all.len() as f64;
        (n.map(|v| v / length(n).max(1e-12)), off)
    }).collect();
    // The way is made of their normals: as much of each as gets to all of them.
    let count = rows.len();
    let mut m = [[0.0; 4]; 3];
    for a in 0..count {
        (0..count).for_each(|b| m[a][b] = dot(rows[a].0, rows[b].0));
        m[a][3] = rows[a].1;
    }
    for a in 0..count {
        let Some(best) = (a..count).max_by(|x, y| m[*x][a].abs().total_cmp(&m[*y][a].abs())).filter(|x| m[*x][a].abs() > 1e-3) else { return [f64::INFINITY; 3] };
        m.swap(a, best);
        for b in (0..count).filter(|b| *b != a) {
            let by = m[b][a] / m[a][a];
            (0..4).for_each(|k| m[b][k] -= by * m[a][k]);
        }
    }
    let much: Vec<f64> = (0..count).map(|a| m[a][3] / m[a][a]).collect();
    std::array::from_fn(|k| (0..count).map(|a| much[a] * rows[a].0[k]).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surfaces_meet_where_they_would() {
        let (floor, wall, back) = (([5.0, 5.0, 1.0], [0.0, 0.0, 1.0]), ([2.0, 7.0, 7.0], [1.0, 0.0, 0.0]), ([9.0, 3.0, 9.0], [0.0, 1.0, 0.0]));
        assert_eq!(to_all([0.0; 3], &[floor, floor]), [0.0, 0.0, 1.0]);
        assert_eq!(to_all([0.0; 3], &[floor, wall, floor]), [2.0, 0.0, 1.0]);
        assert_eq!(to_all([0.0; 3], &[floor, wall, back]), [2.0, 3.0, 1.0]);
    }
}
