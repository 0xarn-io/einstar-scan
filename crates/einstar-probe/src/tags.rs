//! Finds printed tags that carry a number (AprilTag family 36h11) in a picture, and draws
//! sheets of them to print.
//!
//! The numbers' patterns are those of the AprilTag project, Copyright (C) 2013-2016, The
//! Regents of The University of Michigan, BSD 2-Clause License, see LICENSE-apriltag. How
//! they are found here was written for this program.

use rayon::prelude::*;

/// A tag in a picture. Pixel centres are at whole numbers.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    pub id: u16,
    /// Of the black square: top left, top right, bottom right and bottom left as printed,
    /// whichever way it is turned.
    pub corners: [[f64; 2]; 4],
    /// Squares of the pattern that were read wrongly; up to `WRONG`.
    pub fixed: u8,
}

/// Squares along one side: the pattern, and the black square with its border.
const INNER: usize = 6;
const OUTER: usize = 8;
/// Tags differ in 11 squares at least. With two wrong ones hardly anything else passes.
const WRONG: u32 = 2;
/// A smaller black square cannot be read, in pixels along its side.
const SMALLEST: f64 = 14.0;
/// Contrast below this is noise.
const CONTRAST: u8 = 14;

struct Grey<'a> {
    size: (usize, usize),
    data: &'a [u8],
}

impl Grey<'_> {
    /// Brightness between pixels, if it is inside the picture.
    fn at(&self, [x, y]: [f64; 2]) -> Option<f64> {
        let (w, h) = self.size;
        if !(x >= 0.0 && y >= 0.0 && x < (w - 1) as f64 && y < (h - 1) as f64) {
            return None;
        }
        let (i, fx, fy) = (y as usize * w + x as usize, x.fract(), y.fract());
        let p = |k: usize| f64::from(self.data[i + k]);
        Some((p(0) * (1.0 - fx) + p(1) * fx) * (1.0 - fy) + (p(w) * (1.0 - fx) + p(w + 1) * fx) * fy)
    }

    /// Which pixels are dark next to brighter ones nearby.
    fn dark(&self) -> Vec<bool> {
        const TILE: usize = 4;
        let (w, h) = self.size;
        let (tw, th) = (w.div_ceil(TILE), h.div_ceil(TILE));
        let mut range = vec![(u8::MAX, 0u8); tw * th];
        for (y, row) in self.data.chunks_exact(w).enumerate() {
            for (tile, part) in range[y / TILE * tw..][..tw].iter_mut().zip(row.chunks(TILE)) {
                for &v in part {
                    *tile = (tile.0.min(v), tile.1.max(v));
                }
            }
        }
        let limits: Vec<u8> = (0..tw * th).map(|i| {
            let (x, y) = (i % tw, i / tw);
            let mut all = (u8::MAX, 0u8);
            for j in y.saturating_sub(1)..(y + 2).min(th) {
                for t in &range[j * tw + x.saturating_sub(1)..j * tw + (x + 2).min(tw)] {
                    all = (all.0.min(t.0), all.1.max(t.1));
                }
            }
            // Even areas have no dark pixels.
            if all.1 - all.0 < CONTRAST { 0 } else { all.0 + (all.1 - all.0) / 2 }
        }).collect();
        let mut out = Vec::with_capacity(w * h);
        for (y, row) in self.data.chunks_exact(w).enumerate() {
            let limits = &limits[y / TILE * tw..][..tw];
            out.extend(row.iter().enumerate().map(|(x, &v)| v < limits[x / TILE]));
        }
        out
    }

    /// The outlines of connected dark areas large enough to be a tag: the first and last
    /// pixel of every row they cover.
    fn areas(&self) -> Vec<Vec<[f64; 2]>> {
        let (w, h) = self.size;
        let dark = self.dark();
        fn root(owner: &mut [usize], mut i: usize) -> usize {
            while owner[i] != i {
                owner[i] = owner[owner[i]];
                i = owner[i];
            }
            i
        }
        // Dark runs of every row: from, to, row.
        let mut runs: Vec<(usize, usize, usize)> = Vec::new();
        let mut owner: Vec<usize> = Vec::new();
        let mut above = 0..0;
        for y in 0..h {
            let line = &dark[y * w..][..w];
            let first = runs.len();
            let (mut x, mut k) = (0, above.start);
            while let Some(from) = line[x..].iter().position(|&d| d).map(|d| x + d) {
                let to = line[from..].iter().position(|&d| !d).map_or(w, |d| from + d);
                let id = runs.len();
                runs.push((from, to, y));
                owner.push(id);
                while k < above.end && runs[k].1 <= from {
                    k += 1;
                }
                let mut j = k;
                while j < above.end && runs[j].0 < to {
                    let (p, q) = (root(&mut owner, j), root(&mut owner, id));
                    owner[p.max(q)] = p.min(q);
                    j += 1;
                }
                x = to;
            }
            above = first..runs.len();
        }
        // Left, right, top and bottom of every area.
        let mut boxes = vec![(usize::MAX, 0, usize::MAX, 0); runs.len()];
        for (i, &(from, to, y)) in runs.iter().enumerate() {
            let b = &mut boxes[root(&mut owner, i)];
            *b = (b.0.min(from), b.1.max(to), b.2.min(y), b.3.max(y + 1));
        }
        // Turned by 45 degrees it is wider, never narrower. One cut off by the border of the
        // picture has no four corners.
        let fits = |b: &(usize, usize, usize, usize)| b.0 > 0 && b.1 < w && b.2 > 0 && b.3 < h && b.1 - b.0 >= SMALLEST as usize / 2 && b.3 - b.2 >= SMALLEST as usize / 2;
        let mut place = vec![usize::MAX; runs.len()];
        let mut out: Vec<Vec<[f64; 2]>> = Vec::new();
        for (i, &(from, to, y)) in runs.iter().enumerate() {
            let r = root(&mut owner, i);
            if boxes[r].0 == usize::MAX || !fits(&boxes[r]) {
                continue;
            }
            if place[r] == usize::MAX {
                place[r] = out.len();
                out.push(Vec::new());
            }
            out[place[r]].extend([[from as f64, y as f64], [to as f64 - 1.0, y as f64]]);
        }
        out
    }

    /// The straight line along the edge between two corners, dark on its right: a point on
    /// it and the way it goes. `deep` is how far the tag reaches from there.
    fn edge(&self, a: [f64; 2], b: [f64; 2], deep: f64) -> Option<([f64; 2], [f64; 2])> {
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        let way = [(b[0] - a[0]) / length, (b[1] - a[1]) / length];
        // Towards the outside.
        let out = [way[1], -way[0]];
        // Not past the border, nor past the white around it.
        let reach = (deep / OUTER as f64 * 0.7).clamp(1.2, 6.0);
        let count = (length as usize).clamp(8, 48);
        let mut points: Vec<[f64; 2]> = Vec::with_capacity(count);
        for k in 0..count {
            let along = length * (0.08 + 0.84 * (k as f64 + 0.5) / count as f64);
            let look = |t: f64| self.at([a[0] + way[0] * along + out[0] * t, a[1] + way[1] * along + out[1] * t]);
            let (Some(inside), Some(outside)) = (look(-reach), look(reach)) else { continue };
            if outside - inside < f64::from(CONTRAST) * 0.7 {
                continue;
            }
            // Where the brightness is halfway.
            let half = (inside + outside) / 2.0;
            let (mut t, mut before) = (-reach, inside);
            while t < reach {
                t += 0.25;
                let Some(v) = look(t) else { break };
                if v >= half {
                    let t = t - 0.25 * (v - half) / (v - before).max(1e-9);
                    points.push([a[0] + way[0] * along + out[0] * t, a[1] + way[1] * along + out[1] * t]);
                    break;
                }
                before = v;
            }
        }
        // A line through the points, then again without those that lie off.
        let mut line = None;
        for limit in [f64::MAX, 0.8, 0.4] {
            if let Some((on, way)) = line {
                let ([x, y], [u, v]): ([f64; 2], [f64; 2]) = (on, way);
                let off = |p: &[f64; 2]| ((p[0] - x) * v - (p[1] - y) * u).abs();
                points.retain(|p| off(p) < limit);
            }
            if points.len() < 5 {
                return None;
            }
            let n = points.len() as f64;
            let on = [0, 1].map(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
            let sum = |f: &dyn Fn(f64, f64) -> f64| points.iter().map(|p| f(p[0] - on[0], p[1] - on[1])).sum::<f64>();
            let turn = (2.0 * sum(&|x, y| x * y)).atan2(sum(&|x, y| x * x - y * y)) / 2.0;
            line = Some((on, [turn.cos(), turn.sin()]));
        }
        line
    }

    /// Whether something is drawn inside, which is quick to see: keyboards and grilles have
    /// many dark squares with nothing in them.
    fn marked(&self, corners: &[[f64; 2]; 4]) -> bool {
        let Some(to) = Flat::onto(corners) else { return false };
        let all = || (0..INNER * INNER).filter_map(|k| self.at(to.at([k % INNER, k / INNER].map(|v| (v as f64 + 1.5) / OUTER as f64))));
        let (low, high) = all().fold((f64::MAX, 0.0f64), |m, v| (m.0.min(v), m.1.max(v)));
        high - low > f64::from(CONTRAST) * 0.5 && all().filter(|&v| v > (low + high) / 2.0).count() > 3
    }

    /// Follows the four edges closely, for better corners.
    fn sharpen(&self, corners: [[f64; 2]; 4]) -> Option<[[f64; 2]; 4]> {
        let mut corners = corners;
        for _ in 0..2 {
            let mut lines = [([0.0; 2], [0.0; 2]); 4];
            for k in 0..4 {
                let (a, b) = (corners[k], corners[(k + 1) % 4]);
                let off = |p: [f64; 2]| ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / (b[0] - a[0]).hypot(b[1] - a[1]);
                lines[k] = self.edge(a, b, off(corners[(k + 2) % 4]).min(off(corners[(k + 3) % 4])))?;
            }
            let old = corners;
            for k in 0..4 {
                let ((p, u), (q, v)) = (lines[(k + 3) % 4], lines[k]);
                let cross = u[0] * v[1] - u[1] * v[0];
                if cross.abs() < 0.1 {
                    return None;
                }
                let t = ((q[0] - p[0]) * v[1] - (q[1] - p[1]) * v[0]) / cross;
                corners[k] = [p[0] + u[0] * t, p[1] + u[1] * t];
                if (corners[k][0] - old[k][0]).hypot(corners[k][1] - old[k][1]) > 6.0 {
                    return None;
                }
            }
        }
        Some(corners)
    }

    /// The number of the tag with these corners, how it is turned, and what was wrong.
    fn read(&self, corners: &[[f64; 2]; 4]) -> Option<(u16, usize, u8)> {
        let to = Flat::onto(corners)?;
        let step = 1.0 / OUTER as f64;
        // The middle of a square, a little blurred against noise.
        let look = |x: usize, y: usize| -> Option<f64> {
            let mut sum = 0.0;
            for (dx, dy) in [(0.0, 0.0), (0.2, 0.2), (-0.2, 0.2), (0.2, -0.2), (-0.2, -0.2)] {
                sum += self.at(to.at([(x as f64 - 0.5 + dx) * step, (y as f64 - 0.5 + dy) * step]))?;
            }
            Some(sum / 5.0)
        };
        // Counted from the white square outside: the light may fall unevenly, so black and
        // white are taken from both sides of the border.
        let (mut black, mut white) = (Slope::default(), Slope::default());
        let last = OUTER + 1;
        let mut border = Vec::with_capacity(4 * OUTER);
        for i in 1..=OUTER {
            for (x, y) in [(i, 1), (i, OUTER), (1, i), (OUTER, i)] {
                let v = look(x, y)?;
                border.push((x, y, v));
                black.add(x, y, v);
            }
            for (x, y) in [(i, 0), (i, last), (0, i), (last, i)] {
                // Past the edge of the picture there is nothing to see, which does not matter.
                if let Some(v) = look(x, y) {
                    white.add(x, y, v);
                }
            }
        }
        let (black, white) = (black.solve()?, white.solve()?);
        let middle = |x: usize, y: usize| {
            let at = |s: &[f64; 3]| s[0] + s[1] * x as f64 + s[2] * y as f64;
            (at(&black), at(&white))
        };
        if border.iter().any(|&(x, y, _)| { let (b, w) = middle(x, y); w - b < f64::from(CONTRAST) * 0.7 }) {
            return None;
        }
        if border.iter().filter(|&&(x, y, v)| { let (b, w) = middle(x, y); v > (b + w) / 2.0 }).count() > 3 {
            return None;
        }
        let mut code = 0u64;
        for y in 0..INNER {
            for x in 0..INNER {
                let (b, w) = middle(x + 2, y + 2);
                code = code << 1 | u64::from(look(x + 2, y + 2)? > (b + w) / 2.0);
            }
        }
        for turn in 0..4 {
            let found = CODES.iter().position(|c| (c ^ code).count_ones() <= WRONG);
            if let Some(id) = found {
                return Some((id as u16, turn, (CODES[id] ^ code).count_ones() as u8));
            }
            code = turned(code);
        }
        None
    }
}

/// The same pattern after turning the tag a quarter to the left.
fn turned(code: u64) -> u64 {
    let mut out = 0;
    for y in 0..INNER {
        for x in 0..INNER {
            // What is now here was in the row `x`, that far from the right.
            let (was_x, was_y) = (INNER - 1 - y, x);
            out = out << 1 | code >> (INNER * INNER - 1 - (was_y * INNER + was_x)) & 1;
        }
    }
    out
}

/// Brightness that changes evenly over a tag.
#[derive(Default)]
struct Slope {
    a: [[f64; 6]; 6],
    b: [f64; 6],
}

impl Slope {
    fn add(&mut self, x: usize, y: usize, v: f64) {
        let row = [1.0, x as f64, y as f64];
        for i in 0..3 {
            (0..=i).for_each(|j| self.a[i][j] += row[i] * row[j]);
            self.b[i] += row[i] * v;
        }
    }

    fn solve(mut self) -> Option<[f64; 3]> {
        (3..6).for_each(|i| self.a[i][i] = 1.0);
        (0..3).for_each(|i| self.a[i][i] += 1e-6);
        crate::track::solve(&self.a, &self.b).map(|x| [x[0], x[1], x[2]])
    }
}

/// How a flat square looks in a picture.
struct Flat([f64; 8]);

impl Flat {
    /// Takes the unit square, clockwise from its top left corner, onto four corners.
    fn onto(c: &[[f64; 2]; 4]) -> Option<Flat> {
        let d = |k: usize| [c[1][k] - c[2][k], c[3][k] - c[2][k], c[0][k] - c[1][k] + c[2][k] - c[3][k]];
        let (x, y) = (d(0), d(1));
        let det = x[0] * y[1] - x[1] * y[0];
        if det.abs() < 1e-9 {
            return None;
        }
        let g = (x[2] * y[1] - x[1] * y[2]) / det;
        let h = (x[0] * y[2] - x[2] * y[0]) / det;
        Some(Flat([
            c[1][0] - c[0][0] + g * c[1][0], c[3][0] - c[0][0] + h * c[3][0], c[0][0],
            c[1][1] - c[0][1] + g * c[1][1], c[3][1] - c[0][1] + h * c[3][1], c[0][1],
            g, h,
        ]))
    }

    fn at(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let m = &self.0;
        let w = m[6] * x + m[7] * y + 1.0;
        [(m[0] * x + m[1] * y + m[2]) / w, (m[3] * x + m[4] * y + m[5]) / w]
    }
}

/// The four corners of an area, clockwise as seen, if it fills about what lies between them.
fn corners(outline: &[[f64; 2]]) -> Option<[[f64; 2]; 4]> {
    let n = outline.len() as f64;
    let middle = [0, 1].map(|k| outline.iter().map(|p| p[k]).sum::<f64>() / n);
    let far = |from: [f64; 2]| outline.iter().copied().max_by(|a, b| (a[0] - from[0]).hypot(a[1] - from[1]).total_cmp(&(b[0] - from[0]).hypot(b[1] - from[1]))).unwrap();
    // One corner is furthest from the middle, the next one across from it.
    let a = far(middle);
    let c = far(a);
    let side = |p: &[f64; 2]| (c[0] - a[0]) * (p[1] - a[1]) - (c[1] - a[1]) * (p[0] - a[0]);
    let most = outline.iter().copied().max_by(|p, q| side(p).total_cmp(&side(q)))?;
    let least = outline.iter().copied().min_by(|p, q| side(p).total_cmp(&side(q)))?;
    // y points down, so this goes round clockwise.
    let out = [a, least, c, most];
    let length = |k: usize| { let (p, q) = (out[k], out[(k + 1) % 4]); (p[0] - q[0]).hypot(p[1] - q[1]) };
    let (short, long) = (0..4).map(length).fold((f64::MAX, 0.0f64), |m, l| (m.0.min(l), m.1.max(l)));
    if short < SMALLEST * 0.4 || long < SMALLEST - 1.0 || short < 0.2 * long {
        return None;
    }
    // Every pixel of the outline lies inside, but for the roughness of the edge.
    let loose = 1.5 + 0.04 * long;
    let inside = |p: &[f64; 2]| (0..4).all(|k| {
        let (s, e) = (out[k], out[(k + 1) % 4]);
        ((e[0] - s[0]) * (p[1] - s[1]) - (e[1] - s[1]) * (p[0] - s[0])) / length(k) > -loose
    });
    (outline.iter().filter(|p| !inside(p)).count() * 50 < outline.len()).then_some(out)
}

/// Finds the tags in a grey picture of any size.
pub fn find(data: &[u8], size: (usize, usize)) -> Vec<Seen> {
    if size.0 < 16 || size.1 < 16 || data.len() != size.0 * size.1 {
        return Vec::new();
    }
    let grey = Grey { size, data };
    grey.areas().par_iter().filter_map(|outline| {
        let rough = corners(outline)?;
        if !grey.marked(&rough) {
            return None;
        }
        let found = grey.sharpen(rough)?;
        let (id, turn, fixed) = grey.read(&found)?;
        Some(Seen { id, corners: std::array::from_fn(|k| found[(k + turn) % 4]), fixed })
    }).collect()
}

/// Paper sizes are in mm: A4, upright.
const PAPER: [f64; 2] = [210.0, 297.0];
/// Kept free at the edges, where printers do not print, and below for the scale bar.
const EDGE: f64 = 12.0;
const BELOW: f64 = 30.0;
/// The other scale bar is to the right of this.
const BESIDE: f64 = 201.0;

/// Where tags lie on a printed sheet. Lengths in mm; the origin is the top left corner of
/// the first tag's black square, x to the right and y down.
#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    /// Side of the black square.
    pub size: f64,
    /// From one tag to the next.
    pub pitch: f64,
    pub columns: usize,
    pub rows: usize,
    /// The number of the first tag; they count up along the rows.
    pub first: usize,
}

impl Sheet {
    /// As many tags of this size as fit on A4.
    pub fn new(size: f64, first: usize) -> Result<Self, String> {
        if !(8.0..=150.0).contains(&size) {
            return Err("Tags can be 8 to 150 mm wide".into());
        }
        // White all around is part of a tag, and there must be room to cut.
        let pitch = size + (size / 3.0).max(4.0);
        let fit = |room: f64| ((room - size) / pitch) as usize + 1;
        // The white of the last column must not reach the bar beside it.
        let (columns, rows) = (fit((PAPER[0] - 2.0 * EDGE).min(BESIDE - EDGE / 2.0 - size / OUTER as f64)), fit(PAPER[1] - 2.0 * EDGE - BELOW));
        if first.checked_add(columns * rows).is_none_or(|n| n > CODES.len()) {
            return Err(format!("There are only tags 0 to {}, and {} fit on the sheet", CODES.len() - 1, columns * rows));
        }
        Ok(Sheet { size, pitch, columns, rows, first })
    }

    /// The corners of a tag on the sheet, in the order of `Seen::corners`.
    pub fn corners(&self, id: u16) -> Option<[[f64; 2]; 4]> {
        let k = usize::from(id).checked_sub(self.first).filter(|&k| k < self.columns * self.rows)?;
        let (x, y) = ((k % self.columns) as f64 * self.pitch, (k / self.columns) as f64 * self.pitch);
        Some([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(|c| [x + c[0] * self.size, y + c[1] * self.size]))
    }

    /// Black rectangles (x, y, width, height) and texts (x, y, size, words) on the paper.
    fn drawing(&self) -> (Vec<[f64; 4]>, Vec<(f64, f64, f64, String)>) {
        let (mut black, mut texts): (Vec<[f64; 4]>, Vec<(f64, f64, f64, String)>) = (Vec::new(), Vec::new());
        let wide = |n: usize| (n - 1) as f64 * self.pitch + self.size;
        let square = self.size / OUTER as f64;
        let left = ((PAPER[0] - wide(self.columns)) / 2.0).min(BESIDE - square - wide(self.columns));
        // Between the white below one tag and the white above the next.
        let room = self.pitch - self.size - 2.0 * square;
        let font = (room / 0.75).min(2.5);
        for id in self.first..self.first + self.columns * self.rows {
            let [x, y] = self.corners(id as u16).unwrap()[0];
            let (x, y) = (x + left, y + EDGE);
            // The border, then the black squares of every row in one piece where they touch.
            let (s, far) = (self.size, self.size - square);
            black.extend([[x, y, s, square], [x, y + far, s, square], [x, y, square, s], [x + far, y, square, s]]);
            for row in 0..INNER {
                let dark = |c: usize| c < INNER && CODES[id] >> (INNER * INNER - 1 - (row * INNER + c)) & 1 == 0;
                let mut c = 0;
                while c < INNER {
                    let from = c;
                    while dark(c) {
                        c += 1;
                    }
                    if c > from {
                        black.push([x + (from + 1) as f64 * square, y + (row + 1) as f64 * square, (c - from) as f64 * square, square]);
                    }
                    c += 1;
                }
            }
            texts.push((x, y + self.size + square + room / 2.0 + font * 0.36, font, id.to_string()));
        }
        // Bars of 100 mm, across and down: printers may stretch one way only.
        let (x, y) = (EDGE + 4.0, PAPER[1] - EDGE - 8.0);
        black.extend([[x, y, 100.0, 0.3], [x, y - 2.0, 0.3, 4.3], [x + 99.7, y - 2.0, 0.3, 4.3]]);
        let (u, v) = (PAPER[0] - 6.0, PAPER[1] / 2.0 - 50.0);
        black.extend([[u, v, 0.3, 100.0], [u - 2.0, v, 4.3, 0.3], [u - 2.0, v + 99.7, 4.3, 0.3]]);
        texts.push((x, y + 6.0, 2.5, "Both bars must measure 100.0 mm from outside to outside. If not, print again at 100 % (actual size).".into()));
        texts.push((x, y - 5.0, 2.5, format!("Tags 36h11, numbers {} to {}, black square {} mm, {:.3} mm from tag to tag. Keep the white around each tag.", self.first, self.first + self.columns * self.rows - 1, self.size, self.pitch)));
        (black, texts)
    }

    pub fn svg(&self) -> String {
        let (black, texts) = self.drawing();
        let [w, h] = PAPER;
        let mut out = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}mm\" height=\"{h}mm\" viewBox=\"0 0 {w} {h}\">\n<rect width=\"{w}\" height=\"{h}\" fill=\"#fff\"/>\n<g shape-rendering=\"crispEdges\">\n");
        for [x, y, w, h] in black {
            out += &format!("<rect x=\"{x:.4}\" y=\"{y:.4}\" width=\"{w:.4}\" height=\"{h:.4}\"/>\n");
        }
        out += "</g>\n<g font-family=\"Helvetica, Arial, sans-serif\">\n";
        for (x, y, font, words) in texts {
            out += &format!("<text x=\"{x:.3}\" y=\"{y:.3}\" font-size=\"{font:.2}\">{words}</text>\n");
        }
        out + "</g>\n</svg>\n"
    }

    pub fn pdf(&self) -> Vec<u8> {
        // Points of 1/72 inch, counted from the bottom.
        const POINT: f64 = 72.0 / 25.4;
        let (black, texts) = self.drawing();
        let mut page = String::new();
        for [x, y, w, h] in black {
            page += &format!("{:.4} {:.4} {:.4} {:.4} re\n", x * POINT, (PAPER[1] - y - h) * POINT, w * POINT, h * POINT);
        }
        page += "f\nBT\n";
        for (x, y, font, words) in texts {
            page += &format!("/F {:.2} Tf 1 0 0 1 {:.3} {:.3} Tm ({words}) Tj\n", font * POINT, x * POINT, (PAPER[1] - y) * POINT);
        }
        page += "ET\n";
        let parts = [
            "<< /Type /Catalog /Pages 2 0 R /ViewerPreferences << /PrintScaling /None >> >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>", PAPER[0] * POINT, PAPER[1] * POINT),
            format!("<< /Length {} >>\nstream\n{page}endstream", page.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut out = String::from("%PDF-1.4\n");
        let mut starts = Vec::new();
        for (k, part) in parts.iter().enumerate() {
            starts.push(out.len());
            out += &format!("{} 0 obj\n{part}\nendobj\n", k + 1);
        }
        let table = out.len();
        out += &format!("xref\n0 {}\n0000000000 65535 f \n", parts.len() + 1);
        for start in starts {
            out += &format!("{start:010} 00000 n \n");
        }
        out += &format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n", parts.len() + 1);
        out.into_bytes()
    }

    /// What to know about it, for whoever prints it.
    pub fn told(&self) -> serde_json::Value {
        serde_json::json!({
            "tags": [self.first, self.first + self.columns * self.rows - 1], "size_mm": self.size, "pitch_mm": self.pitch, "columns": self.columns, "rows": self.rows,
        })
    }

    /// Writes the sheet as PDF or SVG, by the ending of the name.
    pub fn write(&self, file: &std::path::Path) -> Result<(), String> {
        let data = match file.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("svg") => self.svg().into_bytes(),
            Some("pdf") => self.pdf(),
            _ => return Err("the sheet's name must end in .pdf or .svg".into()),
        };
        std::fs::write(file, data).map_err(|e| format!("{}: {e}", file.display()))
    }
}

/// The 587 patterns, row by row from the top left, the highest bit first; 1 is white.
const CODES: [u64; 587] = [
    0xd5d628584, 0xd97f18b49, 0xdd280910e, 0xe479e9c98, 0xebcbca822, 0xf31dab3ac, 0x056a5d085, 0x10652e1d4,
    0x22b1dfead, 0x265ad0472, 0x34fe91b86, 0x3ff962cd5, 0x43a25329a, 0x474b4385f, 0x4e9d243e9, 0x5246149ae,
    0x5997f5538, 0x683bb6c4c, 0x6be4a7211, 0x7e3158eea, 0x81da494af, 0x858339a74, 0x8cd51a5fe, 0x9f21cc2d7,
    0xa2cabc89c, 0xadc58d9eb, 0xb16e7dfb0, 0xb8c05eb3a, 0xd25ef139d, 0xd607e1962, 0xe4aba3076, 0x2dde6a3da,
    0x43d40c678, 0x5620be351, 0x64c47fa65, 0x686d7002a, 0x6c16605ef, 0x6fbf50bb4, 0x8d06d39dc, 0x9f53856b5,
    0xadf746dc9, 0xbc9b084dd, 0xd290aa77b, 0xd9e28b305, 0xe4dd5c454, 0xfad2fe6f2, 0x181a8151a, 0x26be42c2e,
    0x2e10237b8, 0x405cd5491, 0x7742eab1c, 0x85e6ac230, 0x8d388cdba, 0x9f853ea93, 0xc41ea2445, 0xcf1973594,
    0x14a34a333, 0x31eacd15b, 0x6c79d2dab, 0x73cbb3935, 0x89c155bd3, 0x8d6a46198, 0x91133675d, 0xa708d89fb,
    0xae5ab9585, 0xb9558a6d4, 0xb98743ab2, 0xd6cec68da, 0x1506bcaef, 0x4becd217a, 0x4f95c273f, 0x658b649dd,
    0xa76c4b1b7, 0xecf621f56, 0x1c8a56a57, 0x3628e92ba, 0x53706c0e2, 0x5e6b3d231, 0x7809cfa94, 0xe97eead6f,
    0x5af40604a, 0x7492988ad, 0xed5994712, 0x5eceaf9ed, 0x7c1632815, 0xc1a0095b4, 0xe9e25d52b, 0x3a6705419,
    0xa8333012f, 0x4ce5704d0, 0x508e60a95, 0x877476120, 0xa864e950d, 0xea45cfce7, 0x19da047e8, 0x24d4d5937,
    0x6e079cc9b, 0x99f2e11d7, 0x33aa50429, 0x499ff26c7, 0x50f1d3251, 0x66e7754ef, 0x96ad633ce, 0x9a5653993,
    0xaca30566c, 0xc298a790a, 0x8be44b65d, 0xdc68f354b, 0x16f7f919b, 0x4dde0e826, 0xd548cbd9f, 0xe0439ceee,
    0xfd8b1fd16, 0x76521bb7b, 0xd92375742, 0xcab16d40c, 0x730c9dd72, 0xad9ba39c2, 0xb14493f87, 0x52b15651f,
    0x185409cad, 0x77ae2c68d, 0x94f5af4b5, 0x0a13bad55, 0x61ea437cd, 0xa022399e2, 0x203b163d1, 0x7bba8f40e,
    0x95bc9442d, 0x41c0b5358, 0x8e9c6cc81, 0x0eb549670, 0x9da3a0b51, 0xd832a67a1, 0xdcd4350bc, 0x4aa05fdd2,
    0x60c7bb44e, 0x4b358b96c, 0x067299b45, 0xb9c89b5fa, 0x6975acaea, 0x62b8f7afa, 0x33567c3d7, 0xbac139950,
    0xa5927c62a, 0x5c916e6a4, 0x260ecb7d5, 0x29b7bbd9a, 0x903205f26, 0xae72270a4, 0x3d2ec51a7, 0x82ea55324,
    0x11a6f3427, 0x1ca1c4576, 0xa40c81aef, 0xbddccd730, 0x0e617561e, 0x969317b0f, 0x67f781364, 0x610912f96,
    0xb2549fdfc, 0x06e5aaa6b, 0xb6c475339, 0xc56836a4d, 0x844e351eb, 0x4647f83b4, 0x0908a04f5, 0x7f51034c9,
    0xaee537fca, 0x5e92494ba, 0xd445808f4, 0x28d68b563, 0x04d25374b, 0x2bc065f65, 0x96dc3ea0c, 0x4b2ade817,
    0x07c3fd502, 0xe768b5caf, 0x17605cf6c, 0x182741ee4, 0x62846097c, 0x72b5ebf80, 0x263da6e13, 0xfa841bcb5,
    0x7e45e8c69, 0x653c81fa0, 0x7443b5e70, 0x0a5234afd, 0x74756f24e, 0x157ebf02a, 0x82ef46939, 0x80d420264,
    0x2aeed3e98, 0xb0a1dd4f8, 0xb5436be13, 0x7b7b4b13b, 0x1ce80d6d3, 0x16c08427d, 0xee54462dd, 0x1f7644cce,
    0x9c7b5cc92, 0xe369138f8, 0x5d5a66e91, 0x485d62f49, 0xe6e819e94, 0xb1f340eb5, 0x09d198ce2, 0xd60717437,
    0x0196b856c, 0xf0a6173a5, 0x12c0e1ec6, 0x62b82d5cf, 0xad154c067, 0xce3778832, 0x6b0a7b864, 0x4c7686694,
    0x5058ff3ec, 0xd5e21ea23, 0x9ff4a76ee, 0x9dd981019, 0x1bad4d30a, 0xc601896d1, 0x973439b48, 0x1ce7431a8,
    0x57a8021d6, 0xf9dba96e6, 0x83a2e4e7c, 0x8ea585380, 0xaf6c0e744, 0x875b73bab, 0xda34ca901, 0x2ab9727ef,
    0xd39f21b9a, 0x8a10b742f, 0x5f8952dba, 0xf8da71ab0, 0xc25f9df96, 0x06f8a5d94, 0xe42e63e1a, 0xb78409d1b,
    0x792229add, 0x5acf8c455, 0x2fc29a9b0, 0xea486237b, 0xb0c9685a0, 0x1ad748a47, 0x03b4712d5, 0xf29216d30,
    0x8dad65e49, 0x0a2cf09dd, 0x0b5f174c6, 0xe54f57743, 0xb9cf54d78, 0x4a312a88a, 0x27babc962, 0xb86897111,
    0xf2ff6c116, 0x82274bd8a, 0x97023505e, 0x52d46edd1, 0x585c1f538, 0xbddd00e43, 0x5590b74df, 0x729404a1f,
    0x65320855e, 0xd3d4b6956, 0x7ae374f14, 0x2d7a60e06, 0x315cd9b5e, 0xfd36b4eac, 0xf1df7642b, 0x55db27726,
    0x8f15ebc19, 0x992f8c531, 0x62dea2a40, 0x928275cab, 0x69c263cb9, 0xa774cca9e, 0x266b2110e, 0x1b14acbb8,
    0x624b8a71b, 0x1c539406b, 0x3086d529b, 0x0111dd66e, 0x98cd630bf, 0x8b9d1ffdc, 0x72b2f61e7, 0x9ed9d672b,
    0x96cdd15f3, 0x6366c2504, 0x6ca9df73a, 0xa066d60f0, 0xe7a4b8add, 0x8264647ef, 0xaa195bf81, 0x9a3db8244,
    0x014d2df6a, 0x0b63265b7, 0x2f010de73, 0x97e774986, 0x248affc29, 0xfb57dcd11, 0x0b1a7e4d9, 0x4bfa2d07d,
    0x54e5cdf96, 0x4c15c1c86, 0xcd9c61166, 0x499380b2a, 0x540308d09, 0x8b63fe66f, 0xc81aeb35e, 0x86fe0bd5c,
    0xce2480c2a, 0x1ab29ee60, 0x8048daa15, 0xdbfeb2d39, 0x567c9858c, 0x2b6edc5bc, 0x2078fca82, 0xadacc22aa,
    0xb92486f49, 0x51fac5964, 0x691ee6420, 0xf63b3e129, 0x39be7e572, 0xda2ce6c74, 0x20cf17a5c, 0xee55f9b6e,
    0xfb8572726, 0xb2c2de548, 0xcaa9bce92, 0xae9182db3, 0x74b6e5bd1, 0x137b252af, 0x51f686881, 0xd672f6c02,
    0x654146ce4, 0xf944bc825, 0xe8327f809, 0x76a73fd59, 0xf79da4cb4, 0x956f8099b, 0x7b5f2655c, 0xd06b114a6,
    0xd0697ca50, 0x27c390797, 0xbc61ed9b2, 0xcc12dd19b, 0xeb7818d2c, 0x092fcecda, 0x89ded4ea1, 0x256a0ba34,
    0xb6948e627, 0x1ef6b1054, 0x8639294a2, 0xeda3780a4, 0x39ee2af1d, 0xcd257edc5, 0x2d9d6bc22, 0x121d3b47d,
    0x37e23f8ad, 0x119f31cf6, 0x2c97f4f09, 0xd502abfe0, 0x10bc3ca77, 0x53d7190ef, 0x90c3e62a6, 0x7e9ebf675,
    0x979ce23d1, 0x27f0c98e9, 0xeafb4ae59, 0x7ca7fe2bd, 0x1490ca8f6, 0x9123387ba, 0xb3bc73888, 0x3ea87e325,
    0x4888964aa, 0xa0188a6b9, 0xcd383c666, 0x40029a3fd, 0xe1c00ac5c, 0x39e6f2b6e, 0xde664f622, 0xe979a75e8,
    0x7c6b4c86c, 0xfd492e071, 0x8fbb35118, 0x40b4a09b7, 0xaf80bd6da, 0x70e0b2521, 0x2f5c54d93, 0x3f4a118d5,
    0x09c1897b9, 0x079776eac, 0x084b00b17, 0x3a95ad90e, 0x28c544095, 0x39d457c05, 0x7a3791a78, 0xbb770e22e,
    0x9a822bd6c, 0x68a4b1fed, 0xa5fd27b3b, 0x0c3995b79, 0xd1519dff1, 0x8e7eee359, 0xcd3ca50b1, 0xb73b8b793,
    0x57aca1c43, 0xec2655277, 0x785a2c1b3, 0x75a07985a, 0xa4b01eb69, 0xa18a11347, 0xdb1f28ca3, 0x877ec3e25,
    0x31f6341b8, 0x1363a3a4c, 0x075d8b9ba, 0x7ae0792a9, 0xa83a21651, 0x7f08f9fb5, 0x0d0cf73a9, 0xb04dcc98e,
    0xf65c7b0f8, 0x65ddaf69a, 0x2cf9b86b3, 0x14cb51e25, 0xf48027b5b, 0x0ec26ea8b, 0x44bafd45c, 0xb12c7c0c4,
    0x959fd9d82, 0xc77c9725a, 0x48a22d462, 0x8398e8072, 0xec89b05ce, 0xbb682d4c9, 0xe5a86d2ff, 0x358f01134,
    0x8556ddcf6, 0x67584b6e2, 0x11609439f, 0x08488816e, 0xaaf1a2c46, 0xf879898cf, 0x8bbe5e2f7, 0x101eee363,
    0x690f69377, 0xf5bd93cd9, 0xcea4c2bf6, 0x9550be706, 0x2c5b38a60, 0xe72033547, 0x4458b0629, 0xee8d9ed41,
    0xd2f918d72, 0x78dc39fd3, 0x8212636f6, 0x7450a72a7, 0xc4f0cf4c6, 0x367bcddcd, 0xc1caf8cc6, 0xa7f5b853d,
    0x9d536818b, 0x535e021b0, 0xa7eb8729e, 0x422a67b49, 0x929e928a6, 0x48e8aefcc, 0xa9897393c, 0x5eb81d37e,
    0x1e80287b7, 0x34770d903, 0x2eef86728, 0x59266ccb6, 0x0110bba61, 0x1dfd284ef, 0x447439d1b, 0xfece0e599,
    0x9309f3703, 0x80764d1dd, 0x353f1e6a0, 0x2c1c12dcc, 0xc1d21b9d7, 0x457ee453e, 0xd66faf540, 0x44831e652,
    0xcfd49a848, 0x9312d4133, 0x3f097d3ee, 0x8c9ebef7a, 0xa99e29e88, 0x0e9fab22c, 0x4e748f4fb, 0xecdee4288,
    0xabce5f1d0, 0xc42f6876c, 0x7ed402ea0, 0xe5c4242c3, 0xd5b2c31ae, 0x286863be6, 0x160444d94, 0x5f0f5808e,
    0xae3d44b2a, 0x9f5c5d109, 0x8ad9316d7, 0x3422ba064, 0x2fed11d56, 0xbea6e3e04, 0x04b029eec, 0x6deed7435,
    0x3718ce17c, 0x55857f5e2, 0x2edac7b62, 0x085d6c512, 0xd6ca88e0f, 0x2b7e1fc69, 0xa699d5c1b, 0xf05ad74de,
    0x4cf5fb56d, 0x5725e07e1, 0x72f18a2de, 0x1cec52609, 0x48534243c, 0x2523a4d69, 0x35c1b80d1, 0xa4d7338a7,
    0x0db1af012, 0xe61a9475d, 0x05df03f91, 0x97ae260bb, 0x32d627fef, 0xb640f73c2, 0x45a1ac9c6, 0x6a2202de1,
    0x57d3e25f2, 0x5aa9f986e, 0x0cc859d8a, 0xe3ec6cca8, 0x54e95e1ae, 0x446887b06, 0x7516732be, 0x3817ac8f5,
    0x3e26d938c, 0xaa81bc235, 0xdf387ca1b, 0x0f3a3b3f2, 0xb4bf69677, 0xae21868ed, 0x81e1d2d9d, 0xa0a9ea14c,
    0x8eee297a9, 0x4740c0559, 0xe8b141837, 0xac69e0a3d, 0x9ed83a1e1, 0x5edb55ecb, 0x07340fe81, 0x50dfbc6bf,
    0x4f583508a, 0xcb1fb78bc, 0x4025ced2f, 0x39791ebec, 0x53ee388f1, 0x7d6c0bd23, 0x93a995fbe, 0x8a41728de,
    0x2fe70e053, 0xab3db443a, 0x1364edb05, 0x47b6eeed6, 0x12e71af01, 0x52ff83587, 0x3a1575dd8, 0x3feaa3564,
    0xeacf78ba7, 0x0872b94f8, 0xda8ddf9a2, 0x9aa920d2b, 0x1f350ed36, 0x18a5e861f, 0x2c35b89c3, 0x3347ac48a,
    0x7f23e022e, 0x2459068fb, 0xe83be4b73,
];

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn code(id: usize) -> u64 {
        CODES[id]
    }

    /// How bright a tag of this pattern is at a place given in shares of its black square:
    /// None beyond the white around it.
    pub fn paint(code: u64, [x, y]: [f64; 2]) -> Option<bool> {
        let k = |v: f64| (v * OUTER as f64).floor() as i64;
        let (x, y) = (k(x), k(y));
        let n = OUTER as i64;
        if !(-1..=n).contains(&x) || !(-1..=n).contains(&y) {
            return None;
        }
        if x < 0 || y < 0 || x == n || y == n {
            return Some(true);
        }
        let inside = |v: i64| (1..n - 1).contains(&v);
        Some(inside(x) && inside(y) && code >> (35 - ((y - 1) * 6 + x - 1)) & 1 == 1)
    }

    /// A picture of one tag whose corners are there, softened like a real one, with noise.
    fn picture(id: usize, size: (usize, usize), corners: &[[f64; 2]; 4], light: [f64; 2], noise: i32, cover: f64) -> Vec<u8> {
        // From the picture back onto the tag.
        let to = Flat::onto(corners).unwrap();
        let back = |p: [f64; 2]| {
            let mut at = [0.5, 0.5];
            for _ in 0..12 {
                let (q, e) = (to.at(at), 1e-5);
                let (a, b) = (to.at([at[0] + e, at[1]]), to.at([at[0], at[1] + e]));
                let m = [[(a[0] - q[0]) / e, (b[0] - q[0]) / e], [(a[1] - q[1]) / e, (b[1] - q[1]) / e]];
                let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
                let d = [p[0] - q[0], p[1] - q[1]];
                at = [at[0] + (d[0] * m[1][1] - d[1] * m[0][1]) / det, at[1] + (m[0][0] * d[1] - m[1][0] * d[0]) / det];
            }
            at
        };
        let (w, h) = size;
        let low = corners.iter().fold([f64::MAX; 2], |m, c| [m[0].min(c[0]), m[1].min(c[1])]);
        let high = corners.iter().fold([0.0f64; 2], |m, c| [m[0].max(c[0]), m[1].max(c[1])]);
        let room = (high[0] - low[0]).max(high[1] - low[1]) * 0.3 + 3.0;
        let mut seed = 7u32 + id as u32;
        (0..w * h).map(|i| {
            let (x, y) = ((i % w) as f64, (i / w) as f64);
            let near = x > low[0] - room && x < high[0] + room && y > low[1] - room && y < high[1] + room;
            // Spread over a bit more than a pixel, as a lens does.
            let v = if near {
                (0..36).map(|k| {
                    let p = back([x + (f64::from(k % 6) - 2.5) * 0.27, y + (f64::from(k / 6) - 2.5) * 0.27]);
                    match paint(code(id), p) {
                        _ if p[0] + p[1] < cover => 0.6,
                        Some(white) => f64::from(u8::from(white)),
                        None => 0.4,
                    }
                }).sum::<f64>() / 36.0
            } else {
                0.4
            };
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            // The light falls off towards one side.
            let bright = 1.0 - 0.4 * x / w as f64;
            ((light[0] + v * (light[1] - light[0])) * bright + f64::from((seed >> 16) as i32 % (2 * noise + 1) - noise)).clamp(0.0, 255.0) as u8
        }).collect()
    }

    /// A square of `side` pixels at a place, turned, and foreshortened as when it is tilted.
    fn square(at: [f64; 2], side: f64, turn: f64, tilt: f64) -> [[f64; 2]; 4] {
        let (s, c) = turn.to_radians().sin_cos();
        let (ts, tc) = tilt.to_radians().sin_cos();
        [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]].map(|[x, y]| {
            // First turned in its own plane, then leaned back, seen from 12 sides away.
            let (x, y) = (x * c - y * s, x * s + y * c);
            let far = 1.0 + y * ts / 12.0;
            [at[0] + x * side / far, at[1] + y * tc * side / far]
        })
    }

    #[test]
    fn the_patterns_are_far_apart() {
        for (i, &a) in CODES.iter().enumerate() {
            let mut b = a;
            for turn in 0..4 {
                for (j, &c) in CODES.iter().enumerate() {
                    assert!((i == j && turn == 0) || (b ^ c).count_ones() >= 11, "{i} and {j}");
                }
                b = turned(b);
            }
            assert_eq!(a, b);
        }
    }

    #[test]
    fn reads_every_number_whichever_way_it_is_turned() {
        for id in 0..CODES.len() {
            let truth = square([60.3, 58.8], 40.0, id as f64 * 37.0, (id % 5) as f64 * 10.0);
            let seen = find(&picture(id, (120, 120), &truth, [15.0, 180.0], 3, -9.0), (120, 120));
            assert!(seen.len() == 1 && usize::from(seen[0].id) == id && seen[0].fixed == 0, "{id}: {seen:?}");
            for (a, b) in seen[0].corners.iter().zip(&truth) {
                assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 0.25, "{id}: {:?} instead of {truth:?}", seen[0].corners);
            }
        }
    }

    /// Share read right, and the usual and the largest error of a corner in pixels.
    fn reach(side: f64, tilt: f64, light: [f64; 2], noise: i32) -> (f64, f64, f64, usize) {
        let (mut errors, mut right, mut wrong) = (Vec::new(), 0, 0);
        for k in 0..60 {
            let id = k * 9 + 3;
            let truth = square([80.0 + (k % 7) as f64 * 0.15, 80.0 + (k % 11) as f64 * 0.09], side, k as f64 * 23.0, tilt);
            let seen = find(&picture(id, (160, 160), &truth, light, noise, -9.0), (160, 160));
            wrong += seen.iter().filter(|s| usize::from(s.id) != id).count();
            if let Some(s) = seen.iter().find(|s| usize::from(s.id) == id) {
                right += 1;
                errors.extend(s.corners.iter().zip(&truth).map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1])));
            }
        }
        errors.sort_by(f64::total_cmp);
        let at = |s: f64| errors.get((errors.len() as f64 * s) as usize).copied().unwrap_or(f64::NAN);
        (f64::from(right) / 60.0, at(0.5), at(0.95), wrong)
    }

    #[test]
    fn reads_small_tilted_and_noisy_tags() {
        for (side, tilt, light, noise) in [(20.0, 0.0, [15.0, 180.0], 4), (30.0, 50.0, [15.0, 180.0], 4), (30.0, 20.0, [13.0, 60.0], 3), (90.0, 60.0, [15.0, 250.0], 6)] {
            let (right, usual, most, wrong) = reach(side, tilt, light, noise);
            println!("{side} px, tilted {tilt}, light {light:?}, noise {noise}: {:.0}% read, corners off {usual:.2} px, 95% {most:.2}", right * 100.0);
            assert!(right > 0.95 && usual < 0.2 && most < 0.5 && wrong == 0);
        }
    }

    /// What can be read; run by hand.
    #[test]
    #[ignore]
    fn how_small_and_tilted() {
        for side in [14.0, 16.0, 18.0, 20.0, 30.0, 50.0] {
            for tilt in [0.0, 30.0, 45.0, 60.0, 70.0] {
                let (right, usual, most, wrong) = reach(side, tilt, [15.0, 180.0], 4);
                print!("{side} px {tilt}: {:.0}% {usual:.2} {most:.2} {wrong} | ", right * 100.0);
            }
            println!();
        }
    }

    #[test]
    fn a_covered_tag_is_not_misread() {
        // A finger over one corner: read wrongly by none, whatever is covered.
        let truth = square([80.0, 80.0], 60.0, 12.0, 20.0);
        for (k, cover) in [0.0, 0.1, 0.2, 0.4, 0.7, 1.0].into_iter().enumerate() {
            let seen = find(&picture(100 + k, (160, 160), &truth, [15.0, 180.0], 3, cover), (160, 160));
            assert!(seen.iter().all(|s| usize::from(s.id) == 100 + k), "{cover}: {seen:?}");
            assert!(cover > 0.0 || seen.len() == 1);
        }
    }

    #[test]
    fn a_sheet_can_be_read_again() {
        let sheet = Sheet::new(24.0, 0).unwrap();
        assert_eq!((sheet.columns, sheet.rows, sheet.pitch), (6, 7, 32.0));
        // Drawn at 5 pixels per mm.
        let (w, h) = (1050, 1485);
        let (black, _) = sheet.drawing();
        let mut data = vec![230u8; w * h];
        for [x, y, wide, high] in black {
            for j in (y * 5.0).round() as usize..((y + high) * 5.0).round() as usize {
                data[j * w + (x * 5.0).round() as usize..j * w + ((x + wide) * 5.0).round() as usize].fill(20);
            }
        }
        let mut seen = find(&data, (w, h));
        seen.sort_by_key(|s| s.id);
        assert_eq!(seen.iter().map(|s| usize::from(s.id)).collect::<Vec<_>>(), (0..42).collect::<Vec<_>>());
        for s in &seen {
            for (a, (b, o)) in s.corners.iter().zip(sheet.corners(s.id).unwrap().iter().zip([seen[0].corners[0]; 4])) {
                assert!((a[0] - o[0] - b[0] * 5.0).abs() < 0.2 && (a[1] - o[1] - b[1] * 5.0).abs() < 0.2, "{s:?}");
            }
        }
        assert!(Sheet::new(3.0, 0).is_err() && Sheet::new(24.0, 580).is_err());
        assert!(sheet.svg().contains("width=\"210mm\"") && sheet.pdf().starts_with(b"%PDF-1.4"));
    }
}
