//! The dotted board that comes with the scanner, found in a picture: which dot is which, and
//! where its middle is to a small part of a pixel.
//!
//! Its front has white dots in black rings, 5 columns by 8 rows. Three of them are big, and
//! a fourth big one stands between two rows; that shows which way up the board lies.

use crate::calibration::Vec3;
use crate::capture::{HEIGHT, WIDTH};

/// Rows and columns are this far apart, in mm; measured, see the test on real pictures.
pub const PITCH: [f64; 2] = [28.0, 28.0];
const COLUMNS: usize = 5;
const ROWS: usize = 8;
/// Column and row of the big dots.
const BIG: [[f64; 2]; 4] = [[3.0, 2.0], [3.0, 4.0], [3.0, 5.0], [1.0, 3.5]];
/// How many dots there are.
pub const DOTS: usize = COLUMNS * ROWS + 1;
/// Fewer known dots than this are not trusted.
pub const FEWEST: usize = 10;

/// Column and row of a dot by its number.
pub fn place(id: usize) -> [f64; 2] {
    if id == DOTS - 1 { BIG[3] } else { [(id % COLUMNS) as f64, (id / COLUMNS) as f64] }
}

fn is_big(id: usize) -> bool {
    BIG.contains(&place(id))
}

/// Where a dot is on the board in mm, from the middle of the grid. The board looks along -z.
pub fn point(id: usize) -> Vec3 {
    let [c, r] = place(id);
    [(c - (COLUMNS - 1) as f64 / 2.0) * PITCH[0], (r - (ROWS - 1) as f64 / 2.0) * PITCH[1], 0.0]
}

/// Radius of the white dot in mm; measured as well.
pub fn radius(id: usize) -> f64 {
    if is_big(id) { 3.15 } else { 1.55 }
}

/// A dot in a picture.
#[derive(Clone, Copy, Debug)]
pub struct Dot {
    /// Middle of the ellipse its edge makes, in pixels.
    pub at: [f64; 2],
    /// Half of its mean width in the picture.
    pub radius: f64,
}

/// A dot of the board in a picture, by number.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    pub id: usize,
    pub at: [f64; 2],
}

struct Picture<'a>(&'a [u8]);

impl Picture<'_> {
    fn at(&self, x: f64, y: f64) -> Option<f64> {
        if !(x >= 0.0 && y >= 0.0 && x < (WIDTH - 1) as f64 && y < (HEIGHT - 1) as f64) {
            return None;
        }
        let (i, fx, fy) = (y as usize * WIDTH + x as usize, x.fract(), y.fract());
        let p = |k: usize| f64::from(self.0[i + k]);
        Some((p(0) * (1.0 - fx) + p(1) * fx) * (1.0 - fy) + (p(WIDTH) * (1.0 - fx) + p(WIDTH + 1) * fx) * fy)
    }

    /// Where the picture is dark against what is around it: the rings, unless the light of
    /// the dots, which throw it straight back, has washed them out.
    fn dark(&self) -> Vec<bool> {
        const REACH: usize = 40;
        // Sums over everything above and to the left, for quick means.
        let mut sums = vec![0u32; (WIDTH + 1) * (HEIGHT + 1)];
        for y in 0..HEIGHT {
            let mut row = 0;
            for x in 0..WIDTH {
                row += u32::from(self.0[y * WIDTH + x]);
                sums[(y + 1) * (WIDTH + 1) + x + 1] = sums[y * (WIDTH + 1) + x + 1] + row;
            }
        }
        let mut dark = vec![false; WIDTH * HEIGHT];
        for y in 0..HEIGHT {
            let (top, bottom) = (y.saturating_sub(REACH), (y + REACH + 1).min(HEIGHT));
            for x in 0..WIDTH {
                let (left, right) = (x.saturating_sub(REACH), (x + REACH + 1).min(WIDTH));
                let at = |y: usize, x: usize| sums[y * (WIDTH + 1) + x];
                let sum = (at(bottom, right) + at(top, left)) - at(top, right) - at(bottom, left);
                let mean = f64::from(sum) / ((bottom - top) * (right - left)) as f64;
                // The sensor reports about 14 where there is no light.
                dark[y * WIDTH + x] = f64::from(self.0[y * WIDTH + x]) - 14.0 < 0.72 * (mean - 14.0) && mean > 24.0;
            }
        }
        dark
    }

    /// The dot whose ring fills this box.
    fn ring(&self, [left, top, right, bottom]: [usize; 4]) -> Option<Dot> {
        const RAYS: usize = 48;
        let middle = [(left + right) as f64 / 2.0, (top + bottom) as f64 / 2.0];
        let half = [(right - left + 1) as f64 / 2.0, (bottom - top + 1) as f64 / 2.0];
        let inside = self.at(middle[0], middle[1])?;
        let mut edge = Vec::with_capacity(RAYS);
        for k in 0..RAYS {
            let (s, c) = (k as f64 / RAYS as f64 * std::f64::consts::TAU).sin_cos();
            // Outwards; the box is reached at about 1, or later towards its corners.
            let step = 0.25;
            let far = (half[0] * c).hypot(half[1] * s) * 1.5 + 4.0;
            let values: Vec<f64> = (0..(far / step) as usize).map(|i| self.at(middle[0] + c * i as f64 * step, middle[1] + s * i as f64 * step)).collect::<Option<_>>()?;
            let dark = (0..values.len()).min_by(|&a, &b| values[a].total_cmp(&values[b]))?;
            if inside - values[dark] < 12.0 || values[dark] - 14.0 > 0.7 * (inside - 14.0) {
                return None;
            }
            // From the ring inwards to where the brightness is halfway to that of the dot.
            let level = (inside + values[dark]) / 2.0;
            let i = (0..dark).rev().find(|&i| values[i] >= level)?;
            let at = (i as f64 + (values[i] - level) / (values[i] - values[i + 1]).max(1e-9)) * step;
            edge.push([middle[0] + c * at, middle[1] + s * at]);
        }
        let (at, axes) = ellipse(&edge)?;
        (axes[1] > 0.2 * axes[0] && axes[1] > 1.2).then_some(Dot { at, radius: (axes[0] * axes[1]).sqrt() })
    }
}

/// Solves a small set of equations; none if they do not decide.
pub fn solved<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
    for i in 0..N {
        let pivot = (i..N).max_by(|&p, &q| a[p][i].abs().total_cmp(&a[q][i].abs()))?;
        a.swap(i, pivot);
        b.swap(i, pivot);
        if a[i][i].abs() < 1e-12 {
            return None;
        }
        for k in i + 1..N {
            let factor = a[k][i] / a[i][i];
            (i..N).for_each(|j| a[k][j] -= factor * a[i][j]);
            b[k] -= factor * b[i];
        }
    }
    for i in (0..N).rev() {
        b[i] = (b[i] - (i + 1..N).map(|j| a[i][j] * b[j]).sum::<f64>()) / a[i][i];
    }
    Some(b)
}

/// The ellipse through edge points: its middle and half axes, longest first. None if the
/// points do not lie on one.
fn ellipse(edge: &[[f64; 2]]) -> Option<([f64; 2], [f64; 2])> {
    let n = edge.len() as f64;
    let from = [0, 1].map(|k| edge.iter().map(|e| e[k]).sum::<f64>() / n);
    let size = edge.iter().map(|e| (e[0] - from[0]).hypot(e[1] - from[1])).sum::<f64>() / n;
    let mut kept = vec![true; edge.len()];
    for _ in 0..3 {
        // a xx + b xy + c yy + d x + e y = 1
        let (mut m, mut v) = ([[0.0; 5]; 5], [0.0; 5]);
        let row = |e: &[f64; 2]| {
            let (x, y) = ((e[0] - from[0]) / size, (e[1] - from[1]) / size);
            [x * x, x * y, y * y, x, y]
        };
        for e in edge.iter().zip(&kept).filter(|k| *k.1).map(|k| row(k.0)) {
            for i in 0..5 {
                (0..5).for_each(|j| m[i][j] += e[i] * e[j]);
                v[i] += e[i];
            }
        }
        let [a, b, c, d, e] = solved(m, v)?;
        let det = 4.0 * a * c - b * b;
        if det <= 0.0 || a <= 0.0 {
            return None;
        }
        let (x, y) = ((b * e - 2.0 * c * d) / det, (b * d - 2.0 * a * e) / det);
        let level = 1.0 + a * x * x + b * x * y + c * y * y;
        let (mean, gap) = ((a + c) / 2.0, ((a - c).powi(2) + b * b).sqrt() / 2.0);
        let axes = [(level / (mean - gap)).sqrt() * size, (level / (mean + gap)).sqrt() * size];
        // How far each point is off, as a share of the size.
        let off: Vec<f64> = edge.iter().map(|p| {
            let r = row(p);
            ((a * r[0] + b * r[1] + c * r[2] + d * r[3] + e * r[4] - 1.0) / (2.0 * level)).abs()
        }).collect();
        let mut sorted = off.clone();
        sorted.sort_unstable_by(f64::total_cmp);
        let typical = sorted[sorted.len() / 2];
        let limit = (3.0 * typical).max(0.02);
        let now: Vec<bool> = off.iter().map(|&o| o <= limit).collect();
        let count = now.iter().filter(|&&k| k).count();
        if typical > 0.08 || count * 4 < edge.len() * 3 {
            return None;
        }
        if now == kept {
            return Some(([from[0] + x * size, from[1] + y * size], axes));
        }
        kept = now;
    }
    None
}

/// The box around every connected patch that has about the size of a dot or its ring.
fn boxes(mut patch: Vec<bool>) -> Vec<[usize; 4]> {
    let mut found = Vec::new();
    let mut region = Vec::new();
    for start in 0..patch.len() {
        if !std::mem::take(&mut patch[start]) {
            continue;
        }
        region.clear();
        region.push(start);
        let mut next = 0;
        let mut bounds = [WIDTH, HEIGHT, 0, 0];
        while next < region.len() {
            let i = region[next];
            next += 1;
            let (x, y) = (i % WIDTH, i / WIDTH);
            bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                let (Some(x), Some(y)) = (x.checked_add_signed(dx), y.checked_add_signed(dy)) else { continue };
                if x < WIDTH && y < HEIGHT && std::mem::take(&mut patch[y * WIDTH + x]) {
                    region.push(y * WIDTH + x);
                }
            }
        }
        let (w, h) = (bounds[2] - bounds[0] + 1, bounds[3] - bounds[1] + 1);
        let inside = bounds[0] > 0 && bounds[1] > 0 && bounds[2] + 1 < WIDTH && bounds[3] + 1 < HEIGHT;
        if inside && (4..=150).contains(&w) && (4..=150).contains(&h) && w < 4 * h && h < 4 * w {
            found.push(bounds);
        }
    }
    found
}

/// Every white dot with something darker all around it in the picture.
pub fn dots(grey: &[u8]) -> Vec<Dot> {
    use rayon::prelude::*;
    /// Brightness that may separate a dot from the board around it.
    const LEVELS: [u8; 4] = [235, 190, 150, 110];
    let picture = Picture(grey);
    let found: Vec<Vec<Dot>> = (0..=LEVELS.len()).into_par_iter().map(|k| {
        let patches = match k.checked_sub(1) {
            None => boxes(picture.dark()),
            // A little more than the dot, as its ring would be.
            Some(k) => boxes(grey.iter().map(|&v| v >= LEVELS[k]).collect()).into_iter().map(|[a, b, c, d]| {
                let (w, h) = ((c - a) / 3 + 2, (d - b) / 3 + 2);
                [a.saturating_sub(w), b.saturating_sub(h), c + w, d + h]
            }).collect(),
        };
        patches.into_par_iter().filter_map(|b| picture.ring(b)).collect()
    }).collect();
    let mut out: Vec<Dot> = Vec::new();
    for dot in found.into_iter().flatten() {
        if !out.iter().any(|d| (d.at[0] - dot.at[0]).hypot(d.at[1] - dot.at[1]) < d.radius.max(dot.radius)) {
            out.push(dot);
        }
    }
    out
}

/// Takes places on the grid (column, row) into the picture.
type Homography = [f64; 8];

fn apply(h: &Homography, [x, y]: [f64; 2]) -> [f64; 2] {
    let w = h[6] * x + h[7] * y + 1.0;
    [(h[0] * x + h[1] * y + h[2]) / w, (h[3] * x + h[4] * y + h[5]) / w]
}

/// The best one for some pairs of places. With few pairs it keeps parallel lines parallel.
fn homography(pairs: &[([f64; 2], [f64; 2])]) -> Option<Homography> {
    let bent = pairs.len() >= 8;
    // A weak wish for no perspective keeps it calm.
    let calm = if bent { 1e-6 } else { 1e12 };
    let (mut m, mut v) = ([[0.0; 8]; 8], [0.0; 8]);
    for &([x, y], [u, w]) in pairs {
        for (row, goal) in [([x, y, 1.0, 0.0, 0.0, 0.0, -x * u, -y * u], u), ([0.0, 0.0, 0.0, x, y, 1.0, -x * w, -y * w], w)] {
            for i in 0..8 {
                (0..8).for_each(|j| m[i][j] += row[i] * row[j]);
                v[i] += row[i] * goal;
            }
        }
    }
    (6..8).for_each(|i| m[i][i] += calm);
    solved(m, v)
}

/// Starting from two dots taken for known ones, finds the others one after another.
fn grow(dots: &[Dot], a: (usize, usize), b: (usize, usize)) -> Vec<(usize, usize)> {
    // Turned and scaled so that both fit.
    let (pa, pb) = (place(a.1), place(b.1));
    let (qa, qb) = (dots[a.0].at, dots[b.0].at);
    let (p, q) = ([pb[0] - pa[0], pb[1] - pa[1]], [qb[0] - qa[0], qb[1] - qa[1]]);
    let n = p[0] * p[0] + p[1] * p[1];
    let (c, s) = ((p[0] * q[0] + p[1] * q[1]) / n, (p[0] * q[1] - p[1] * q[0]) / n);
    let mut h = [c, -s, qa[0] - c * pa[0] + s * pa[1], s, c, qa[1] - s * pa[0] - c * pa[1], 0.0, 0.0];
    let mut known = vec![a, b];
    while known.len() < DOTS {
        // The place nearest to a known one comes next, so that little has to be guessed.
        let mut tried: Vec<(f64, usize)> = (0..DOTS).filter(|id| !known.iter().any(|k| k.1 == *id)).map(|id| {
            let at = place(id);
            let near = known.iter().map(|k| { let p = place(k.1); (p[0] - at[0]).hypot(p[1] - at[1]) }).fold(f64::MAX, f64::min);
            (near, id)
        }).collect();
        tried.sort_by(|a, b| a.0.total_cmp(&b.0));
        let found = tried.iter().find_map(|&(_, id)| {
            let at = place(id);
            let goal = apply(&h, at);
            // Half a row away there can be another dot.
            let step = [[0.5, 0.0], [0.0, 0.5]].map(|d| { let p = apply(&h, [at[0] + d[0], at[1] + d[1]]); (p[0] - goal[0]).hypot(p[1] - goal[1]) });
            let reach = step[0].min(step[1]) * if known.len() < 6 { 0.7 } else { 0.35 };
            let off = |i: usize| (dots[i].at[0] - goal[0]).hypot(dots[i].at[1] - goal[1]);
            (0..dots.len()).filter(|&i| off(i) < reach && !known.iter().any(|k| k.0 == i)).min_by(|&i, &j| off(i).total_cmp(&off(j))).map(|i| (i, id))
        });
        let Some(new) = found else { break };
        known.push(new);
        let pairs: Vec<_> = known.iter().map(|k| (place(k.1), dots[k.0].at)).collect();
        // Three in a line do not decide yet; the first guess stays until they do.
        if let Some(better) = homography(&pairs) {
            let grid = [apply(&better, [0.0, 0.0]), apply(&better, [1.0, 0.0]), apply(&better, [0.0, 1.0])];
            let (u, v) = ([grid[1][0] - grid[0][0], grid[1][1] - grid[0][1]], [grid[2][0] - grid[0][0], grid[2][1] - grid[0][1]]);
            let area = u[0] * v[1] - u[1] * v[0];
            if area > 0.15 * (u[0].hypot(u[1]) * v[0].hypot(v[1])) {
                h = better;
            }
        }
    }
    known
}

/// The dots of the board in an upright picture; none if the board is not surely there.
pub fn find(grey: &[u8]) -> Vec<Seen> {
    let dots = dots(grey);
    name(&dots)
}

/// Works out which dot is which.
fn name(dots: &[Dot]) -> Vec<Seen> {
    if !(FEWEST..400).contains(&dots.len()) {
        return Vec::new();
    }
    // A big dot is clearly bigger than most dots near it.
    let near = |i: usize| {
        let mut far: Vec<(f64, f64)> = dots.iter().enumerate().filter(|d| d.0 != i)
            .map(|(_, d)| ((d.at[0] - dots[i].at[0]).hypot(d.at[1] - dots[i].at[1]), d.radius)).collect();
        far.sort_by(|a, b| a.0.total_cmp(&b.0));
        far.truncate(6);
        far.sort_by(|a, b| a.1.total_cmp(&b.1));
        far[2].1
    };
    let bigger: Vec<f64> = (0..dots.len()).map(|i| dots[i].radius / near(i)).collect();
    let bigs: Vec<usize> = (0..dots.len()).filter(|&i| (1.3..3.0).contains(&bigger[i])).collect();
    if bigs.len() > 12 {
        return Vec::new();
    }
    let ids: Vec<usize> = (0..DOTS).filter(|&id| is_big(id)).collect();
    let mut best: (i32, Vec<(usize, usize)>) = (0, Vec::new());
    let mut second = 0;
    for &a in &bigs {
        for &b in bigs.iter().filter(|&&b| b != a) {
            for &p in &ids {
                for &q in ids.iter().filter(|&&q| q != p) {
                    let known = grow(dots, (a, p), (b, q));
                    let wrong = known.iter().filter(|(i, id)| bigs.contains(i) != is_big(*id)).count() as i32;
                    let score = known.len() as i32 - 4 * wrong;
                    // The same answer from another start is not a second one.
                    let same = known.iter().filter(|k| best.1.contains(k)).count() * 2 > known.len();
                    if score > best.0 {
                        if !same {
                            second = best.0;
                        }
                        best = (score, known);
                    } else if !same {
                        second = second.max(score);
                    }
                }
            }
        }
    }
    let (score, known) = best;
    if score < FEWEST as i32 || second * 10 > score * 7 {
        return Vec::new();
    }
    // The lens bends the grid a little, but no dot may be far off.
    let pairs: Vec<_> = known.iter().map(|k| (place(k.1), dots[k.0].at)).collect();
    let Some(h) = homography(&pairs) else { return Vec::new() };
    known.iter().filter(|(i, id)| {
        let (goal, next) = (apply(&h, place(*id)), apply(&h, { let p = place(*id); [p[0] + 1.0, p[1]] }));
        let step = (goal[0] - next[0]).hypot(goal[1] - next[1]);
        (dots[*i].at[0] - goal[0]).hypot(dots[*i].at[1] - goal[1]) < 0.12 * step && bigs.contains(i) == is_big(*id)
    }).map(|&(i, id)| Seen { id, at: dots[i].at }).collect()
}
