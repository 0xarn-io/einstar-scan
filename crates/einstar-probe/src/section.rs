//! Where a flat plane cuts the surface: its outline with lengths, and as a DXF drawing for CAD.

use std::collections::HashMap;
use std::fmt::Write as _;

use rayon::prelude::*;

use crate::calibration::Vec3;

/// The two directions of the drawing for a cut across x, y and up, so that it is seen from the
/// right, from the front and from above.
const ACROSS: [[usize; 2]; 3] = [[1, 2], [0, 2], [0, 1]];

pub struct Line {
    /// In mm, in the plane of the cut.
    pub points: Vec<[f64; 2]>,
    /// It comes back to where it began; the first point is not there twice.
    pub closed: bool,
}

impl Line {
    fn pairs(&self) -> impl Iterator<Item = [[f64; 2]; 2]> + '_ {
        let n = self.points.len();
        (0..if self.closed { n } else { n.saturating_sub(1) }).map(move |i| [self.points[i], self.points[(i + 1) % n]])
    }

    pub fn length(&self) -> f64 {
        self.pairs().map(|[a, b]| (b[0] - a[0]).hypot(b[1] - a[1])).sum()
    }

    /// Negative for the one way round, positive for the other.
    fn area(&self) -> f64 {
        self.pairs().map(|[a, b]| (a[0] * b[1] - b[0] * a[1]) / 2.0).sum()
    }
}

/// The lines where the surface crosses `at` on this axis, the longest first.
pub fn cut(corners: &[Vec3], triangles: &[[u32; 3]], axis: usize, at: f64) -> Vec<Line> {
    // A corner that lies in the plane counts as above it, so that every triangle is crossed
    // on two edges or on none.
    let above: Vec<bool> = corners.par_iter().map(|c| c[axis] >= at).collect();
    let edge = |a: u32, b: u32| u64::from(a.min(b)) << 32 | u64::from(a.max(b));
    // From the edge where one goes up to the one where one comes down again. The triangle next
    // to it goes along that edge the other way, so there it is an up one, and they form a chain.
    let mut steps: Vec<(u64, u64)> = triangles
        .par_iter()
        .filter_map(|t| {
            let (mut up, mut down) = (None, None);
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                match (above[a as usize], above[b as usize]) {
                    (false, true) => up = Some(edge(a, b)),
                    (true, false) => down = Some(edge(a, b)),
                    _ => {}
                }
            }
            up.zip(down)
        })
        .collect();
    steps.sort_unstable();
    let mut ends: HashMap<u64, usize> = HashMap::new();
    for s in &steps {
        *ends.entry(s.1).or_default() += 1;
    }
    // Open lines first, from where nothing leads to, or the loops would take their middle.
    let first: Vec<usize> = (0..steps.len()).filter(|&i| !ends.contains_key(&steps[i].0)).chain(0..steps.len()).collect();
    let place = |key: u64| {
        let (a, b) = (corners[(key >> 32) as usize], corners[(key & 0xffff_ffff) as usize]);
        let share = ((at - a[axis]) / (b[axis] - a[axis])).clamp(0.0, 1.0);
        ACROSS[axis].map(|k| a[k] + (b[k] - a[k]) * share)
    };
    let mut used = vec![false; steps.len()];
    let mut lines = Vec::new();
    for start in first {
        if used[start] {
            continue;
        }
        let (mut keys, mut now) = (vec![steps[start].0], start);
        let closed = loop {
            used[now] = true;
            let to = steps[now].1;
            if to == keys[0] {
                break true;
            }
            keys.push(to);
            let from = steps.partition_point(|s| s.0 < to);
            match (from..steps.len()).take_while(|&i| steps[i].0 == to).find(|&i| !used[i]) {
                Some(next) => now = next,
                None => break false,
            }
        };
        let mut points: Vec<[f64; 2]> = keys.into_iter().map(place).collect();
        let same = |a: &[f64; 2], b: &[f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-6;
        points.dedup_by(|a, b| same(a, b));
        while closed && points.len() > 1 && same(&points[0], &points[points.len() - 1]) {
            points.pop();
        }
        if points.len() > if closed { 2 } else { 1 } {
            lines.push(Line { points, closed });
        }
    }
    lines.sort_by(|a, b| b.length().total_cmp(&a.length()));
    lines
}

/// What the lines enclose, without the holes in it. None where the outline is not closed.
pub fn area(lines: &[Line]) -> Option<f64> {
    (!lines.is_empty() && lines.iter().all(|l| l.closed)).then(|| lines.iter().map(Line::area).sum::<f64>().abs())
}

/// The lowest and the highest place of all lines.
pub fn bounds(lines: &[Line]) -> Option<[[f64; 2]; 2]> {
    lines.iter().flat_map(|l| &l.points).fold(None, |all: Option<[[f64; 2]; 2]>, p| {
        let [low, high] = all.unwrap_or([*p; 2]);
        Some([[low[0].min(p[0]), low[1].min(p[1])], [high[0].max(p[0]), high[1].max(p[1])]])
    })
}

/// A point in space that lies in the cut.
pub fn in_space([a, b]: [f64; 2], axis: usize, at: f64) -> Vec3 {
    let mut p = [at; 3];
    (p[ACROSS[axis][0]], p[ACROSS[axis][1]]) = (a, b);
    p
}

/// A drawing in mm of the oldest kind that is still in use, which every CAD program reads.
pub fn dxf(lines: &[Line]) -> Vec<u8> {
    let mut out = String::from("0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1009\n9\n$INSUNITS\n70\n4\n9\n$MEASUREMENT\n70\n1\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n");
    for l in lines {
        write!(out, "0\nPOLYLINE\n8\n0\n66\n1\n70\n{}\n10\n0.0\n20\n0.0\n30\n0.0\n", u8::from(l.closed)).ok();
        for [x, y] in &l.points {
            write!(out, "0\nVERTEX\n8\n0\n10\n{x:.5}\n20\n{y:.5}\n30\n0.0\n").ok();
        }
        out.push_str("0\nSEQEND\n8\n0\n");
    }
    out.push_str("0\nENDSEC\n0\nEOF\n");
    out.replace('\n', "\r\n").into_bytes()
}

/// How large the surface is, and the space inside if it is closed, in mm² and mm³.
pub fn surface_and_volume(corners: &[Vec3], triangles: &[[u32; 3]], closed: bool) -> (f64, Option<f64>) {
    // From a place near by, as far ones would cost digits.
    let from = corners.first().copied().unwrap_or_default();
    let (area, volume) = triangles
        .par_iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| std::array::from_fn::<f64, 3, _>(|k| corners[i as usize][k] - from[k]));
            let (u, v): (Vec3, Vec3) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            (n.iter().map(|v| v * v).sum::<f64>().sqrt() / 2.0, (0..3).map(|k| a[k] * n[k]).sum::<f64>() / 6.0)
        })
        .reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    (area, (closed && !triangles.is_empty()).then_some(volume.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block with its corner at 0, its outsides outward, or inward for a hollow.
    fn block(size: Vec3, from: Vec3, inward: bool, corners: &mut Vec<Vec3>, triangles: &mut Vec<[u32; 3]>) {
        let n = corners.len() as u32;
        corners.extend((0..8).map(|i| std::array::from_fn::<f64, 3, _>(|k| from[k] + if i >> k & 1 == 1 { size[k] } else { 0.0 })));
        for [a, b, c, d] in [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]] {
            for t in [[a, b, c], [a, c, d]] {
                let t = t.map(|i: u32| i + n);
                triangles.push(if inward { [t[0], t[2], t[1]] } else { t });
            }
        }
    }

    #[test]
    fn a_block_with_a_hollow() {
        let (mut corners, mut triangles) = Default::default();
        block([40.0, 30.0, 20.0], [0.0; 3], false, &mut corners, &mut triangles);
        block([10.0, 10.0, 10.0], [5.0; 3], true, &mut corners, &mut triangles);
        let (area, volume) = surface_and_volume(&corners, &triangles, true);
        assert!((area - 5800.0).abs() < 1e-6 && (volume.unwrap() - 23000.0).abs() < 1e-6, "{area} {volume:?}");
        for (axis, size, filled) in [(0, [30.0, 20.0], 500.0), (1, [40.0, 20.0], 700.0), (2, [40.0, 30.0], 1100.0)] {
            let lines = cut(&corners, &triangles, axis, 10.0);
            assert_eq!(lines.iter().map(|l| l.closed).collect::<Vec<_>>(), [true, true]);
            assert!((lines[0].length() - 2.0 * (size[0] + size[1])).abs() < 1e-9 && (lines[1].length() - 40.0).abs() < 1e-9);
            assert!((super::area(&lines).unwrap() - filled).abs() < 1e-9);
            assert_eq!(bounds(&lines), Some([[0.0; 2], size]));
        }
        // Beside it there is nothing, and right through its corners there is one clean line.
        assert!(cut(&corners, &triangles, 2, 21.0).is_empty() && super::area(&[]).is_none());
        let edge = cut(&corners, &triangles, 2, 20.0);
        assert_eq!((edge.len(), edge[0].closed, edge[0].length()), (1, true, 140.0));
    }

    #[test]
    fn an_open_surface_gives_an_open_line() {
        // A strip along x that stands upright.
        let corners: Vec<Vec3> = (0..5).flat_map(|i| [[f64::from(i) * 10.0, 3.0, 0.0], [f64::from(i) * 10.0, 3.0, 8.0]]).collect();
        let triangles: Vec<[u32; 3]> = (0..4).flat_map(|i| [[2 * i, 2 * i + 2, 2 * i + 1], [2 * i + 1, 2 * i + 2, 2 * i + 3]]).collect();
        let lines = cut(&corners, &triangles, 2, 2.0);
        assert_eq!((lines.len(), lines[0].closed), (1, false));
        assert!((lines[0].length() - 40.0).abs() < 1e-9 && area(&lines).is_none());
        assert_eq!(surface_and_volume(&corners, &triangles, false), (320.0, None));
        let text = String::from_utf8(dxf(&lines)).unwrap();
        assert_eq!((text.matches("VERTEX").count(), text.matches("POLYLINE").count()), (lines[0].points.len(), 1));
        assert!(text.ends_with("0\r\nEOF\r\n") && text.contains("70\r\n0\r\n10"));
    }

    #[test]
    fn lies_where_it_was_cut() {
        for axis in 0..3 {
            let p = in_space([1.0, 2.0], axis, 9.0);
            assert_eq!((p[axis], ACROSS[axis].map(|k| p[k])), (9.0, [1.0, 2.0]));
        }
    }
}
