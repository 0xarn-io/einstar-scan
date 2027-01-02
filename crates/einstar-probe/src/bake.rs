//! A picture for the surface, put together from the colour photos a scan keeps.
//!
//! Every triangle gets the photo that shows it best, but neighbours rather share one: where
//! two photos meet, small errors show. What one photo shows in one piece is cut out of it as
//! it is, so nothing gets blurred. The brightness of the pieces is then evened out: coarse
//! shades come from the colours the model has, which are an average over all photos, and only
//! the detail from the photo.

use rayon::prelude::*;

use crate::calibration::{Camera, Vec3};
use crate::capture;
use crate::depth::cores;
use crate::frames::Recording;
use crate::planes::cross;
use crate::refine::{Progress, STOPPED};
use crate::scan::{half_size, PICTURE};
use crate::track::{dot, Pose};

/// A surface in the space the frames' places are in, with a colour for every point. Black
/// means that the colour is not known.
pub struct Shape<'a> {
    pub points: &'a [[f32; 3]],
    pub colors: &'a [[u8; 3]],
    pub triangles: &'a [[u32; 3]],
}

/// The picture, and where each corner of each triangle is in it.
pub struct Baked {
    pub size: (usize, usize),
    pub rgb: Vec<u8>,
    /// From the left and from the top, 0 to 1, and the point of the surface that is there.
    pub places: Vec<([f32; 2], u32)>,
    /// As many as there are triangles; numbers of `places`.
    pub corners: Vec<[u32; 3]>,
    /// How many photos are used.
    pub photos: usize,
    /// Pieces cut out of photos.
    pub pieces: usize,
    /// Triangles no photo shows; they have the colours of their corners.
    pub unseen: usize,
}

pub const NO_PHOTOS: &str = "This scan has no colour photos. Save the model without them";
/// Photos kept at most.
const MOST: usize = 400;
/// Of photos taken from nearly the same place the sharpest is used: mm and degrees.
const SAME_PLACE: (f64, f64) = (25.0, 7.0);
/// Photos considered for every triangle.
const CHOICES: usize = 10;
/// What it costs when neighbours have different photos. The worst photo instead of the best
/// costs 1 per triangle.
const SEAM: f32 = 1.0;
/// Pieces with fewer triangles than this go to a neighbour if its photo shows them, too.
const SMALL: usize = 40;
/// Pixels of the photo around a piece.
const MARGIN: usize = 4;
/// Shades coarser than about this many pixels come from the model.
const COARSE: usize = 9;
/// Graphics cards take pictures up to this size.
const WIDEST: usize = 16384;
/// Around every triangle that no photo shows.
const CELL: usize = 4;
const NONE: u16 = u16::MAX;

/// One colour photo.
struct Photo {
    to_camera: Pose,
    lens: Camera,
    rgb: Vec<u8>,
    /// Nothing farther away than this can be seen in a pixel, in tenths of a millimetre.
    near: Vec<u16>,
    /// Compared with the other photos; 1 is the sharpest.
    sharp: f32,
}

/// How much of what a picture shows is fine detail. Little when the scanner was moving fast.
fn sharpness(rgb: &[u8], (w, h): (usize, usize)) -> f32 {
    let grey = |x: usize, y: usize| f32::from(rgb[3 * (y * w + x) + 1]);
    let (mut fine, mut coarse) = (0.0, 0.0);
    for y in (8..h - 8).step_by(3) {
        for x in (8..w - 8).step_by(3) {
            let v = grey(x, y);
            fine += (grey(x + 1, y) - v).abs() + (grey(x, y + 1) - v).abs();
            coarse += (grey(x + 6, y) - v).abs() + (grey(x, y + 6) - v).abs();
        }
    }
    fine / (coarse + (w * h) as f32 * 0.05)
}

/// Where a point of the camera's view shows; none close to the edge or behind.
pub fn pixel(lens: &Camera, q: Vec3) -> Option<(f32, f32)> {
    if q[2] < 50.0 {
        return None;
    }
    // Far outside, the lens formula folds back into the picture.
    let (x, y) = (q[0] / q[2] * lens.fx + lens.cx, q[1] / q[2] * lens.fy + lens.cy);
    let (w, h) = (PICTURE.0 as f64, PICTURE.1 as f64);
    if x < -0.3 * w || y < -0.3 * h || x > 1.3 * w || y > 1.3 * h {
        return None;
    }
    let (u, v) = lens.project(q);
    (u >= 2.0 && v >= 2.0 && u < w - 3.0 && v < h - 3.0).then_some((u as f32, v as f32))
}

/// Between four pixels.
fn sample(rgb: &[f32], w: usize, h: usize, u: f32, v: f32) -> [f32; 3] {
    let (u, v) = (u.clamp(0.0, (w - 1) as f32), v.clamp(0.0, (h - 1) as f32));
    let (x, y) = ((u as usize).min(w.saturating_sub(2)), (v as usize).min(h.saturating_sub(2)));
    let (fx, fy) = (u - x as f32, v - y as f32);
    let (right, below) = (usize::from(w > 1), if h > 1 { w } else { 0 });
    std::array::from_fn(|k| {
        let at = |i: usize| rgb[3 * i + k];
        let i = y * w + x;
        (at(i) * (1.0 - fx) + at(i + right) * fx) * (1.0 - fy) + (at(i + below) * (1.0 - fx) + at(i + below + right) * fx) * fy
    })
}

/// Calls `paint` for the pixels whose middle lies in a triangle, with the shares of its corners.
pub fn fill(t: [[f32; 2]; 3], (w, h): (usize, usize), mut paint: impl FnMut(usize, [f32; 3])) {
    let [a, b, c] = t;
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
    if area.abs() < 1e-9 {
        return;
    }
    let range = |k: usize, most: usize| {
        let (low, high) = (a[k].min(b[k]).min(c[k]).ceil().max(0.0), a[k].max(b[k]).max(c[k]).floor());
        if high < low { 0..0 } else { low as usize..(high as usize + 1).min(most) }
    };
    let (columns, rows) = (range(0, w), range(1, h));
    for y in rows {
        for x in columns.clone() {
            let (px, py) = (x as f32, y as f32);
            let one = ((b[0] - px) * (c[1] - py) - (c[0] - px) * (b[1] - py)) / area;
            let two = ((c[0] - px) * (a[1] - py) - (a[0] - px) * (c[1] - py)) / area;
            let three = 1.0 - one - two;
            if one >= -1e-4 && two >= -1e-4 && three >= -1e-4 {
                paint(y * w + x, [one, two, three]);
            }
        }
    }
}

/// The smallest of each pixel and those next to it.
fn least((w, h): (usize, usize), data: &[u16]) -> Vec<u16> {
    let rows: Vec<u16> = (0..w * h).map(|i| (i.saturating_sub(usize::from(i % w > 0))..=i + usize::from(i % w + 1 < w)).map(|j| data[j]).min().unwrap()).collect();
    (0..w * h).map(|i| rows[i].min(if i >= w { rows[i - w] } else { u16::MAX }).min(if i + w < w * h { rows[i + w] } else { u16::MAX })).collect()
}

/// Photos from places that are apart, the sharpest from each: where the scanner was, the number
/// of the frame, and how sharp it is. `poses` are the places of the frames.
pub fn apart(recording: &Recording, poses: &[Option<Pose>], progress: Progress) -> Result<Vec<(Pose, usize, f32)>, String> {
    const READING: &str = "Choosing photos";
    let all: Vec<usize> = (0..recording.len().min(poses.len())).filter(|&i| poses[i].is_some() && recording.has_color(i)).collect();
    // One group for each place, and the sharpest photo in it.
    let mut groups: Vec<(Pose, usize, f32)> = Vec::new();
    for (n, part) in all.chunks(cores() * 4).enumerate() {
        if !progress(READING, (n * cores() * 4) as f64 / all.len() as f64) {
            return Err(STOPPED.into());
        }
        let sharp: Vec<Option<f32>> = part.par_iter().map(|&i| recording.read(i).map(|f| f.color.filter(|c| c.len() == PICTURE.0 * PICTURE.1 * 3).map(|c| sharpness(&c, PICTURE)))).collect::<Result<_, _>>()?;
        for (&i, sharp) in part.iter().zip(sharp) {
            let (Some(pose), Some(sharp)) = (poses[i], sharp) else { continue };
            let same = groups.iter_mut().find(|g| {
                let (shift, turn) = g.0.distance(&pose);
                shift < SAME_PLACE.0 && turn < SAME_PLACE.1
            });
            match same {
                Some(g) if g.2 < sharp => (g.1, g.2) = (i, sharp),
                Some(_) => {}
                None => groups.push((pose, i, sharp)),
            }
        }
    }
    if groups.is_empty() {
        return Err(NO_PHOTOS.into());
    }
    // So many places: evenly over the scan, as the way there tells.
    let every = groups.len().div_ceil(MOST);
    Ok(groups.chunks(every).map(|g| *g.iter().max_by(|a, b| a.2.total_cmp(&b.2)).unwrap()).collect())
}

/// Reads the photos that show the most. `poses` are the places of the frames.
fn photos(recording: &Recording, poses: &[Option<Pose>], shape: &Shape, progress: Progress) -> Result<Vec<Photo>, String> {
    let chosen = apart(recording, poses, &mut *progress)?;
    let mut sorted: Vec<f32> = chosen.iter().map(|g| g.2).collect();
    sorted.sort_by(f32::total_cmp);
    let best = sorted[sorted.len() * 9 / 10].max(1e-6);
    let mut out = Vec::with_capacity(chosen.len());
    for part in chosen.chunks(cores()) {
        if !progress("Reading photos", out.len() as f64 / chosen.len() as f64) {
            return Err(STOPPED.into());
        }
        let read = |&(_, i, sharp): &(Pose, usize, f32)| -> Result<Photo, String> {
            let frame = recording.read(i)?;
            let from = poses[i].unwrap();
            let to_color = Pose { r: frame.camera.r, t: frame.camera.t };
            let lens = half_size(&frame.camera);
            let mut photo = Photo { to_camera: to_color.after(&from.inverse()), lens, rgb: frame.color.unwrap(), near: Vec::new(), sharp: (sharp / best).clamp(0.05, 1.0) };
            capture::balance(&mut photo.rgb);
            photo.near = nearest(&photo, shape);
            obstacles(&mut photo, &to_color, &frame.depth, frame.size, frame.lens);
            photo.near = least(PICTURE, &photo.near);
            Ok(photo)
        };
        out.extend(part.par_iter().map(read).collect::<Result<Vec<_>, _>>()?);
    }
    Ok(out)
}

/// How far away the surface is in every pixel of a photo.
fn nearest(photo: &Photo, shape: &Shape) -> Vec<u16> {
    let mut near = vec![u16::MAX; PICTURE.0 * PICTURE.1];
    let at: Vec<Option<([f32; 2], f32)>> = shape
        .points
        .iter()
        .map(|p| {
            let q = photo.to_camera.apply(p.map(f64::from));
            // A little outside counts, too: the triangle may reach in.
            pixel(&photo.lens, q).map(|(u, v)| ([u, v], q[2] as f32))
        })
        .collect();
    for t in shape.triangles {
        let [Some(a), Some(b), Some(c)] = t.map(|i| at[i as usize]) else { continue };
        fill([a.0, b.0, c.0], PICTURE, |i, [x, y, z]| near[i] = near[i].min(((a.1 * x + b.1 * y + c.1 * z) * 10.0).min(65000.0) as u16));
    }
    near
}

/// What was in front when the photo was taken, such as a hand, but is not in the model.
fn obstacles(photo: &mut Photo, to_color: &Pose, depth: &[u16], (w, _): (usize, usize), [f, cx, cy]: [f64; 3]) {
    /// What the depth may be off, in mm.
    const OFF: f64 = 4.0;
    for (i, &z) in depth.iter().enumerate().filter(|d| *d.1 > 0) {
        let z = f64::from(z) / 10.0;
        let q = to_color.apply([((i % w) as f64 - cx) * z / f, ((i / w) as f64 - cy) * z / f, z]);
        if let Some((u, v)) = pixel(&photo.lens, q) {
            let at = &mut photo.near[(v + 0.5) as usize * PICTURE.0 + (u + 0.5) as usize];
            *at = (*at).min(((q[2] + OFF) * 10.0).min(65000.0) as u16);
        }
    }
}

/// Whether nothing is in front of a triangle that the photo sees under this angle.
fn open(photo: &Photo, q: [Vec3; 3], facing: f64) -> bool {
    q.iter().all(|q| {
        // Across one pixel a slanted surface gets this much farther away.
        let slope = (1.0 - facing * facing).max(0.0).sqrt() / facing * q[2] / photo.lens.fx;
        pixel(&photo.lens, *q).is_some_and(|(u, v)| {
            let near = photo.near[(v + 0.5) as usize * PICTURE.0 + (u + 0.5) as usize];
            near == u16::MAX || q[2] <= f64::from(near) / 10.0 + 1.0 + 2.0 * slope
        })
    })
}

/// Whether a photo shows a triangle at all, and not something else at that place. On a rough
/// surface single triangles face anywhere, and what is around them counts more.
fn shows(photo: &Photo, shape: &Shape, t: &[u32; 3]) -> bool {
    let q = t.map(|i| photo.to_camera.apply(shape.points[i as usize].map(f64::from)));
    q.iter().all(|q| q[2] >= 50.0) && open(photo, q, 0.8) && q.iter().zip(t).all(|(q, &i)| {
        let (Some((u, v)), color) = (pixel(&photo.lens, *q), shape.colors[i as usize]) else { return false };
        let at = 3 * ((v + 0.5) as usize * PICTURE.0 + (u + 0.5) as usize);
        color == [0; 3] || (0..3).all(|k| color[k].abs_diff(photo.rgb[at + k]) < 50)
    })
}

/// How well a photo shows a triangle, 0 if it does not: pixels per square millimetre, less
/// where it is unsharp, too bright, or not what the other photos show.
fn quality(photo: &Photo, corners: [Vec3; 3], normal: Vec3, color: Option<[f32; 3]>) -> f32 {
    let q = corners.map(|p| photo.to_camera.apply(p));
    let middle: Vec3 = std::array::from_fn(|k| (q[0][k] + q[1][k] + q[2][k]) / 3.0);
    if middle[2] < 50.0 {
        return 0.0;
    }
    let facing = -dot(crate::calibration::mul(&photo.to_camera.r, normal), middle) / dot(middle, middle).sqrt();
    if facing < 0.15 {
        return 0.0;
    }
    let scale = photo.lens.fx / middle[2];
    if !open(photo, q, facing) {
        return 0.0;
    }
    let (u, v) = pixel(&photo.lens, middle).unwrap_or((2.0, 2.0));
    let at = 3 * ((v + 0.5) as usize * PICTURE.0 + (u + 0.5) as usize);
    let shown = [0, 1, 2].map(|k| f32::from(photo.rgb[at + k]));
    let glare = if shown.iter().all(|v| *v > 250.0) { 0.2 } else { 1.0 };
    let odd = color.map_or(0.0, |c| (0..3).map(|k| (c[k] - shown[k]).abs()).fold(0.0, f32::max) / 50.0);
    (scale * scale * facing) as f32 * photo.sharp * glare / (1.0 + odd * odd)
}

/// The photos that show a triangle best and what each of them costs.
#[derive(Clone, Copy)]
struct Choices([(u16, f32); CHOICES]);

/// The triangles across the three edges of each; `u32::MAX` where there is none or more
/// than one.
fn neighbours(triangles: &[[u32; 3]]) -> Vec<[u32; 3]> {
    let mut edges: Vec<(u32, u32, u32)> = triangles
        .par_iter()
        .enumerate()
        .flat_map_iter(|(i, t)| (0..3).map(move |k| { let (a, b) = (t[k], t[(k + 1) % 3]); (a.min(b), a.max(b), i as u32 * 3 + k as u32) }))
        .collect();
    edges.par_sort_unstable();
    let mut next = vec![[u32::MAX; 3]; triangles.len()];
    for same in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        if let [a, b] = same {
            next[a.2 as usize / 3][a.2 as usize % 3] = b.2 / 3;
            next[b.2 as usize / 3][b.2 as usize % 3] = a.2 / 3;
        }
    }
    next
}

/// Chooses a photo for every triangle so that they show them well and there are few seams:
/// neighbours tell each other what every choice would cost them, until that settles.
fn choose(choices: &[Choices], next: &[[u32; 3]], progress: Progress) -> Result<Vec<u16>, String> {
    const ROUNDS: usize = 40;
    type Told = [[f32; CHOICES]; 3];
    let mut told: Vec<Told> = vec![[[0.0; CHOICES]; 3]; choices.len()];
    let total = |i: usize, told: &[Told]| -> [f32; CHOICES] { std::array::from_fn(|c| choices[i].0[c].1 + told[i].iter().map(|m| m[c]).sum::<f32>()) };
    for round in 0..ROUNDS {
        if !progress("Choosing photos for the surface", 0.5 + 0.5 * round as f64 / ROUNDS as f64) {
            return Err(STOPPED.into());
        }
        told = (0..choices.len())
            .into_par_iter()
            .map(|i| {
                std::array::from_fn(|k| {
                    let j = next[i][k] as usize;
                    if j == u32::MAX as usize {
                        return [0.0; CHOICES];
                    }
                    // What the neighbour thinks without what this one told it.
                    let back = next[j].iter().position(|&n| n as usize == i).unwrap_or(0);
                    let sum = total(j, &told);
                    let theirs: [f32; CHOICES] = std::array::from_fn(|c| sum[c] - told[j][back][c]);
                    let least = theirs.iter().zip(&choices[j].0).filter(|c| c.1 .0 != NONE).map(|c| *c.0).fold(f32::INFINITY, f32::min);
                    if !least.is_finite() {
                        return [0.0; CHOICES];
                    }
                    std::array::from_fn(|c| {
                        let label = choices[i].0[c].0;
                        let same = choices[j].0.iter().position(|o| o.0 == label && label != NONE).map_or(f32::INFINITY, |o| theirs[o]);
                        // Half of the old keeps it from swinging.
                        0.5 * told[i][k][c] + 0.5 * (same.min(least + SEAM) - least)
                    })
                })
            })
            .collect();
    }
    let mut labels: Vec<u16> = (0..choices.len())
        .into_par_iter()
        .map(|i| {
            let sum = total(i, &told);
            (0..CHOICES).filter(|&c| choices[i].0[c].0 != NONE).min_by(|&a, &b| sum[a].total_cmp(&sum[b])).map_or(NONE, |c| choices[i].0[c].0)
        })
        .collect();
    // Where two photos are equally good, neighbours that decide at the same time can each
    // take the other one. One after the other they agree.
    for _ in 0..10 {
        let mut changed = false;
        for i in 0..labels.len() {
            let cost = |c: &(u16, f32)| c.1 + SEAM * next[i].iter().filter(|&&n| n != u32::MAX && labels[n as usize] != NONE && labels[n as usize] != c.0).count() as f32;
            let now = choices[i].0.iter().find(|c| c.0 == labels[i] && c.0 != NONE).map_or(f32::INFINITY, cost);
            let best = choices[i].0.iter().filter(|c| c.0 != NONE).min_by(|a, b| cost(a).total_cmp(&cost(b)));
            if let Some(best) = best.filter(|b| cost(b) < now - 1e-6) {
                labels[i] = best.0;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    Ok(labels)
}

/// Triangles that hang together and have the same photo, one list for each piece.
fn pieces(labels: &[u16], next: &[[u32; 3]]) -> Vec<Vec<u32>> {
    let mut done = vec![false; labels.len()];
    let mut out = Vec::new();
    for first in 0..labels.len() {
        if done[first] || labels[first] == NONE {
            continue;
        }
        done[first] = true;
        let mut piece = vec![first as u32];
        let mut at = 0;
        while at < piece.len() {
            for n in next[piece[at] as usize] {
                if n != u32::MAX && !done[n as usize] && labels[n as usize] == labels[first] {
                    done[n as usize] = true;
                    piece.push(n);
                }
            }
            at += 1;
        }
        out.push(piece);
    }
    out
}

/// Gives small pieces to the neighbour they share most edges with, if its photo shows them.
fn tidy(labels: &mut [u16], next: &[[u32; 3]], shows: impl Fn(u32, u16) -> bool) {
    for _ in 0..3 {
        let mut changed = false;
        for piece in pieces(labels, next).into_iter().filter(|p| p.len() < SMALL) {
            let own = labels[piece[0] as usize];
            let mut around: Vec<u16> = piece.iter().flat_map(|&i| next[i as usize]).filter(|&n| n != u32::MAX).map(|n| labels[n as usize]).filter(|&l| l != own && l != NONE).collect();
            around.sort_unstable();
            let mut by_share: Vec<(usize, u16)> = around.chunk_by(|a, b| a == b).map(|same| (same.len(), same[0])).collect();
            by_share.sort_unstable_by(|a, b| b.cmp(a));
            if let Some(&(_, to)) = by_share.iter().find(|(_, l)| piece.iter().all(|&i| shows(i, *l))) {
                piece.iter().for_each(|&i| labels[i as usize] = to);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// A part of a photo that becomes part of the picture.
struct Patch {
    photo: usize,
    triangles: Vec<u32>,
    /// The points used, in order, and where they are in the photo.
    points: Vec<u32>,
    places: Vec<[f32; 2]>,
    /// The first pixel of the photo and how many there are.
    first: [usize; 2],
    size: [usize; 2],
    /// Where it is in the picture.
    at: [usize; 2],
    rgb: Vec<f32>,
}

impl Patch {
    fn new(triangles: Vec<u32>, photo: usize, from: &Photo, shape: &Shape) -> Self {
        let mut points: Vec<u32> = triangles.iter().flat_map(|&t| shape.triangles[t as usize]).collect();
        points.sort_unstable();
        points.dedup();
        let places: Vec<[f32; 2]> = points
            .iter()
            .map(|&i| {
                let (u, v) = pixel(&from.lens, from.to_camera.apply(shape.points[i as usize].map(f64::from))).expect("the photo shows it");
                [u, v]
            })
            .collect();
        let most = [PICTURE.0, PICTURE.1];
        let low: [usize; 2] = std::array::from_fn(|k| (places.iter().map(|p| p[k]).fold(f32::MAX, f32::min) as usize).saturating_sub(MARGIN));
        let high: [usize; 2] = std::array::from_fn(|k| (places.iter().map(|p| p[k]).fold(0.0, f32::max) as usize + 2 + MARGIN).min(most[k]));
        let places = places.into_iter().map(|p| [p[0] - low[0] as f32, p[1] - low[1] as f32]).collect();
        Patch { photo, triangles, points, places, first: low, size: [high[0] - low[0], high[1] - low[1]], at: [0; 2], rgb: Vec::new() }
    }

    fn place(&self, point: u32) -> [f32; 2] {
        self.places[self.points.binary_search(&point).expect("a point of this piece")]
    }

    fn sample(&self, p: [f32; 2]) -> [f32; 3] {
        sample(&self.rgb, self.size[0], self.size[1], p[0], p[1])
    }

    /// Cuts the piece out and takes its coarse shades from the colours of the model.
    fn cut(&mut self, from: &Photo, shape: &Shape) {
        let [w, h] = self.size;
        self.rgb = (0..h).flat_map(|y| { let i = 3 * ((self.first[1] + y) * PICTURE.0 + self.first[0]); from.rgb[i..i + 3 * w].iter().map(|v| f32::from(*v)) }).collect();
        let mut off = vec![[0.0f32; 4]; w * h];
        for &t in &self.triangles {
            let t = shape.triangles[t as usize];
            let colors = t.map(|i| shape.colors[i as usize]);
            if colors.contains(&[0; 3]) {
                continue;
            }
            fill(t.map(|i| self.place(i)), (w, h), |i, share| {
                let model: [f32; 3] = std::array::from_fn(|k| (0..3).map(|c| f32::from(colors[c][k]) * share[c]).sum());
                off[i] = [model[0] - self.rgb[3 * i], model[1] - self.rgb[3 * i + 1], model[2] - self.rgb[3 * i + 2], 1.0];
            });
        }
        for _ in 0..3 {
            around(&mut off, w, COARSE);
        }
        for (pixel, off) in self.rgb.chunks_exact_mut(3).zip(&off) {
            if off[3] > 1e-4 {
                (0..3).for_each(|k| pixel[k] += off[k] / off[3]);
            }
        }
    }

    /// Moves the colours at these places by so much, and less and less farther away.
    fn blend(&mut self, moves: &[([f32; 2], [f32; 3])]) {
        /// Pixels until about a third is left.
        const FADE: f32 = 7.0;
        if moves.is_empty() {
            return;
        }
        let [w, h] = self.size;
        let mut by = vec![[0.0f32; 4]; w * h];
        for (p, d) in moves {
            let i = ((p[1] + 0.5) as usize).min(h - 1) * w + ((p[0] + 0.5) as usize).min(w - 1);
            (0..3).for_each(|k| by[i][k] += d[k]);
            by[i][3] += 1.0;
        }
        // How far the next such place is, by steps along rows, columns and diagonals.
        let mut far: Vec<f32> = by.iter().map(|b| if b[3] > 0.0 { 0.0 } else { f32::MAX }).collect();
        for back in [false, true] {
            for n in 0..w * h {
                let i = if back { w * h - 1 - n } else { n };
                let (x, y) = ((i % w) as isize, (i / w) as isize);
                for (dx, dy, step) in [(-1, 0, 1.0), (0, -1, 1.0), (-1, -1, 1.41), (1, -1, 1.41)] {
                    let (ax, ay) = if back { (x - dx, y - dy) } else { (x + dx, y + dy) };
                    if ax >= 0 && ay >= 0 && ax < w as isize && ay < h as isize {
                        far[i] = far[i].min(far[ay as usize * w + ax as usize] + step);
                    }
                }
            }
        }
        // Close by what is closest counts, farther away all of it together.
        let mut wide = by.clone();
        around(&mut by, w, 2);
        around(&mut by, w, 2);
        for _ in 0..3 {
            around(&mut wide, w, 8);
        }
        for (i, pixel) in self.rgb.chunks_exact_mut(3).enumerate() {
            let from = if by[i][3] > 1e-4 { &by[i] } else { &wide[i] };
            if from[3] > 1e-5 {
                let share = (-far[i] / FADE).exp();
                (0..3).for_each(|k| pixel[k] += from[k] / from[3] * share);
            }
        }
    }
}

/// Each pixel becomes the mean of all up to `r` to each side.
fn around(data: &mut [[f32; 4]], w: usize, r: usize) {
    let h = data.len() / w;
    let mut line = vec![[0.0f32; 4]; w.max(h)];
    let mut run = |first: usize, step: usize, n: usize| {
        (0..n).for_each(|i| line[i] = data[first + i * step]);
        let mut sum = [0.0f64; 4];
        let add = |sum: &mut [f64; 4], v: &[f32; 4], by: f64| (0..4).for_each(|k| sum[k] += f64::from(v[k]) * by);
        line[..r.min(n)].iter().for_each(|v| add(&mut sum, v, 1.0));
        for i in 0..n {
            if i + r < n {
                add(&mut sum, &line[i + r], 1.0);
            }
            if i > r {
                add(&mut sum, &line[i - r - 1], -1.0);
            }
            data[first + i * step] = sum.map(|v| (v.max(-1e9) / (2 * r + 1) as f64) as f32);
        }
    };
    (0..h).for_each(|y| run(y * w, 1, w));
    (0..w).for_each(|x| run(x, w, h));
}

/// Puts boxes of these sizes side by side, in rows. Returns the height used.
fn pack(sizes: &[[usize; 2]], width: usize) -> (Vec<[usize; 2]>, usize) {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_unstable_by_key(|&i| (std::cmp::Reverse(sizes[i][1]), i));
    let mut at = vec![[0; 2]; sizes.len()];
    let (mut x, mut y, mut high) = (0, 0, 0);
    for i in order {
        let [w, h] = sizes[i];
        if x + w > width {
            (x, y, high) = (0, y + high, 0);
        }
        at[i] = [x, y];
        x += w;
        high = high.max(h);
    }
    (at, y + high)
}

/// Makes the picture for a surface from the photos of `recording`, whose frames were taken
/// from `poses`.
pub fn bake(shape: &Shape, recording: &Recording, poses: &[Option<Pose>], progress: Progress) -> Result<Baked, String> {
    let photos = photos(recording, poses, shape, progress)?;
    if !progress("Choosing photos for the surface", 0.0) {
        return Err(STOPPED.into());
    }
    let mut rated: Vec<Choices> = Vec::with_capacity(shape.triangles.len());
    for some in shape.triangles.chunks(1 << 17) {
        rated.par_extend(some.par_iter().map(|t| choices(&photos, shape, t)));
        if !progress("Choosing photos for the surface", 0.5 * rated.len() as f64 / shape.triangles.len() as f64) {
            return Err(STOPPED.into());
        }
    }
    let choices = rated;
    let next = neighbours(shape.triangles);
    let mut labels = choose(&choices, &next, progress)?;
    tidy(&mut labels, &next, |i, l| shows(&photos[usize::from(l)], shape, &shape.triangles[i as usize]));
    if !progress("Putting the picture together", 0.0) {
        return Err(STOPPED.into());
    }
    let mut patches: Vec<Patch> = pieces(&labels, &next)
        .into_par_iter()
        .map(|piece| {
            let photo = usize::from(labels[piece[0] as usize]);
            let mut patch = Patch::new(piece, photo, &photos[photo], shape);
            patch.cut(&photos[photo], shape);
            patch
        })
        .collect();
    if patches.is_empty() {
        return Err("None of the colour photos shows this model".into());
    }
    if !progress("Putting the picture together", 0.3) {
        return Err(STOPPED.into());
    }
    even(&mut patches, shape, &next);
    if !progress("Putting the picture together", 0.6) {
        return Err(STOPPED.into());
    }
    let mut used: Vec<usize> = patches.iter().map(|p| p.photo).collect();
    used.sort_unstable();
    used.dedup();
    draw(shape, patches, &labels, used.len())
}

fn choices(photos: &[Photo], shape: &Shape, t: &[u32; 3]) -> Choices {
    let corners = t.map(|i| shape.points[i as usize].map(f64::from));
    let side = |a: usize, b: usize| -> Vec3 { std::array::from_fn(|k| corners[b][k] - corners[a][k]) };
    let normal = cross(side(0, 1), side(0, 2));
    let long = dot(normal, normal).sqrt();
    let mut best = [(NONE, 0.0f32); CHOICES];
    if long > 1e-9 {
        let normal = normal.map(|v| v / long);
        let colors = t.map(|i| shape.colors[i as usize]);
        let color = (!colors.contains(&[0; 3])).then(|| std::array::from_fn(|k| colors.iter().map(|c| f32::from(c[k])).sum::<f32>() / 3.0));
        for (n, photo) in photos.iter().enumerate() {
            let q = quality(photo, corners, normal, color);
            if q > best[CHOICES - 1].1 {
                let at = best.iter().position(|b| q > b.1).unwrap();
                best[at..].rotate_right(1);
                best[at] = (n as u16, q);
            }
        }
    }
    let most = best[0].1;
    Choices(best.map(|(n, q)| (n, if n == NONE { 1e6 } else { 1.0 - q / most })))
}

/// Takes the differences out that are left where two pieces meet.
fn even(patches: &mut [Patch], shape: &Shape, next: &[[u32; 3]]) {
    let mut piece_of = vec![u32::MAX; shape.triangles.len()];
    for (n, p) in patches.iter().enumerate() {
        p.triangles.iter().for_each(|&t| piece_of[t as usize] = n as u32);
    }
    type Moves = Vec<([f32; 2], [f32; 3])>;
    let all = &*patches;
    let moves: Vec<Moves> = all
        .par_iter()
        .enumerate()
        .map(|(n, patch)| {
            let mut moves = Vec::new();
            for &t in &patch.triangles {
                let corners = shape.triangles[t as usize];
                for k in 0..3 {
                    let other = next[t as usize][k];
                    if other == u32::MAX || piece_of[other as usize] == n as u32 {
                        continue;
                    }
                    let ends = [corners[k], corners[(k + 1) % 3]];
                    // No photo and no colour there.
                    if piece_of[other as usize] == u32::MAX && ends.iter().any(|&i| shape.colors[i as usize] == [0; 3]) {
                        continue;
                    }
                    let between = |p: [[f32; 2]; 2], s: f32| [p[0][0] + (p[1][0] - p[0][0]) * s, p[0][1] + (p[1][1] - p[0][1]) * s];
                    let own = ends.map(|i| patch.place(i));
                    let steps = ((own[0][0] - own[1][0]).hypot(own[0][1] - own[1][1]).ceil() as usize).clamp(1, 64);
                    let theirs = all.get(piece_of[other as usize] as usize).map(|p| (p, ends.map(|i| p.place(i))));
                    for step in 0..=steps {
                        let s = step as f32 / steps as f32;
                        let here = between(own, s);
                        let now = patch.sample(here);
                        let wanted: [f32; 3] = match &theirs {
                            Some((p, places)) => {
                                let there = p.sample(between(*places, s));
                                std::array::from_fn(|k| (now[k] + there[k]) / 2.0)
                            }
                            // Next to one that has the colours of the model.
                            None => {
                                let c = ends.map(|i| shape.colors[i as usize].map(f32::from));
                                std::array::from_fn(|k| c[0][k] + (c[1][k] - c[0][k]) * s)
                            }
                        };
                        moves.push((here, std::array::from_fn(|k| wanted[k] - now[k])));
                    }
                }
            }
            moves
        })
        .collect();
    patches.par_iter_mut().zip(moves).for_each(|(p, m)| p.blend(&m));
}

/// Lays the pieces out and draws them all into one picture.
fn draw(shape: &Shape, mut patches: Vec<Patch>, labels: &[u16], photos: usize) -> Result<Baked, String> {
    let unseen: Vec<u32> = (0..labels.len() as u32).filter(|&i| labels[i as usize] == NONE).collect();
    let sizes: Vec<[usize; 2]> = patches.iter().map(|p| p.size).collect();
    let room = sizes.iter().map(|s| s[0] * s[1]).sum::<usize>() + unseen.len() * CELL * CELL;
    let widest = sizes.iter().map(|s| s[0]).max().unwrap_or(CELL);
    let mut width = 512;
    while width < WIDEST && (width < widest || width * width < room * 11 / 10) {
        width *= 2;
    }
    let (at, high) = pack(&sizes, width);
    let across = width / CELL;
    let height = (high + unseen.len().div_ceil(across) * CELL).next_multiple_of(CELL);
    if height > WIDEST {
        return Err("This model is too large for one picture. Save it with the colours of its points instead".into());
    }
    patches.iter_mut().zip(at).for_each(|(p, at)| p.at = at);

    let mut rgb = vec![0u8; width * height * 3];
    let level = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    for p in &patches {
        for y in 0..p.size[1] {
            let to = 3 * ((p.at[1] + y) * width + p.at[0]);
            let from = &p.rgb[3 * y * p.size[0]..][..3 * p.size[0]];
            rgb[to..to + from.len()].iter_mut().zip(from).for_each(|(a, b)| *a = level(*b));
        }
    }
    let mut places = Vec::new();
    let mut corners = vec![[0u32; 3]; shape.triangles.len()];
    let size = [width as f32, height as f32];
    for p in &patches {
        let first = places.len() as u32;
        // The middle of a pixel is half a pixel from its edge.
        places.extend(p.places.iter().zip(&p.points).map(|(at, &i)| (std::array::from_fn(|k| (p.at[k] as f32 + at[k] + 0.5) / size[k]), i)));
        for &t in &p.triangles {
            corners[t as usize] = shape.triangles[t as usize].map(|i| first + p.points.binary_search(&i).unwrap() as u32);
        }
    }
    // The corners of these lie in the middle of three pixels, and a fourth makes the colours
    // run straight between them. The pixels around repeat that.
    for (n, &t) in unseen.iter().enumerate() {
        let (x, y) = (n % across * CELL, high + n / across * CELL);
        let t = t as usize;
        let c = shape.triangles[t].map(|i| shape.colors[i as usize].map(f32::from));
        for (i, j) in (0..CELL).flat_map(|j| (0..CELL).map(move |i| (i, j))) {
            let (a, b) = ((i as f32 - 1.0).clamp(0.0, 1.0), (j as f32 - 1.0).clamp(0.0, 1.0));
            let to = 3 * ((y + j) * width + x + i);
            (0..3).for_each(|k| rgb[to + k] = level(c[0][k] + (c[1][k] - c[0][k]) * a + (c[2][k] - c[0][k]) * b));
        }
        let first = places.len() as u32;
        let at = [[1.5, 1.5], [2.5, 1.5], [1.5, 2.5]];
        places.extend(at.iter().zip(shape.triangles[t]).map(|(p, i)| ([(x as f32 + p[0]) / size[0], (y as f32 + p[1]) / size[1]], i)));
        corners[t] = [first, first + 1, first + 2];
    }
    Ok(Baked { size: (width, height), rgb, places, corners, photos, pieces: patches.len(), unseen: unseen.len() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finish::Finish;
    use crate::frames::{Frame, Notes, Recorder};
    use crate::export::Plain;
    use crate::scan::tests::{photograph, picture_of, place, start, LENS, STICKERS};
    use crate::{depth, refine};

    /// A bare table with stickers: the picture has to show them where they are, and sharper
    /// than the colours of the points do.
    #[test]
    fn the_picture_shows_what_is_there() {
        let Some(mut scan) = start() else { return };
        let scans = std::env::temp_dir().join(format!("einstar-bake-{}", std::process::id()));
        let recorder = Recorder::create(&scans).unwrap();
        let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        for i in 0..12 {
            let at = place(f64::from(i) * 15.0);
            let mut color = picture_of(&at, &STICKERS);
            // The light comes from the scanner and is never the same twice.
            color.iter_mut().for_each(|v| *v = (f32::from(*v) * (1.0 - 0.03 * (i % 5) as f32)) as u8);
            recorder.keep(Frame { id: i, run: 0, pose: Some(at), lens: LENS, camera: camera.clone(), size: depth::Live::SIZE, depth: photograph(&at, false, i), color: Some(color), stickers: Vec::new() }).unwrap();
        }
        recorder.settle();
        let recording = Recording::open(&recorder.dir).unwrap();
        let mut notes = Notes::default();
        refine::rebuild(&mut scan, &recording, &mut notes, 1.0, &mut |_, _| true).unwrap();
        let mesh = Finish::default().build(scan.corners().unwrap(), scan.spacing(), &scan.level, scan.table);
        let poses = recording.poses(&notes);
        let plain = Plain::new(&mesh, scan.spacing());
        let shape = plain.shape();
        let baked = bake(&shape, &recording, &poses, &mut |_, _| true).unwrap();
        assert_eq!(bake(&shape, &recording, &poses, &mut |_, _| false).err().as_deref(), Some(STOPPED));
        assert!(bake(&shape, &recording, &vec![None; poses.len()], &mut |_, _| true).is_err());
        drop(recorder);
        std::fs::remove_dir_all(&scans).ok();
        let share = baked.unseen as f64 / shape.triangles.len() as f64;
        println!("{} photos, {} pieces, {:?} pixels, {share:.3} without", baked.photos, baked.pieces, baked.size);
        assert!(share < 0.1 && baked.photos > 2 && baked.photos <= 12);

        let to_table = place(0.0).after(&poses[0].unwrap().inverse());
        let picture: Vec<f32> = baked.rgb.iter().map(|v| f32::from(*v)).collect();
        // What the picture and the points say at the middle of every triangle close to the rim
        // of a white spot, where it is white inside and black outside.
        let (mut ours, mut points) = (Vec::new(), Vec::new());
        for (t, c) in shape.triangles.iter().zip(&baked.corners) {
            let corners = t.map(|i| to_table.apply(shape.points[i as usize].map(f64::from)));
            let middle: Vec3 = std::array::from_fn(|k| corners.iter().map(|p| p[k]).sum::<f64>() / 3.0);
            let far = STICKERS.iter().map(|s| (middle[0] - s[0]).hypot(middle[2] - s[1])).fold(f64::MAX, f64::min);
            assert!(c.iter().zip(t).all(|(p, i)| baked.places[*p as usize].1 == *i));
            let white = match far { 1.9..2.5 => 1.0, 3.5..4.1 => 0.0, _ => continue };
            let at: [f32; 2] = std::array::from_fn(|k| c.iter().map(|&i| baked.places[i as usize].0[k]).sum::<f32>() / 3.0);
            let shown = sample(&picture, baked.size.0, baked.size.1, at[0] * baked.size.0 as f32 - 0.5, at[1] * baked.size.1 as f32 - 0.5)[1];
            ours.push((white, shown));
            points.push((white, t.iter().map(|&i| f32::from(shape.colors[i as usize][1])).sum::<f32>() / 3.0));
        }
        let contrast = |v: &[(f64, f32)]| {
            let mean = |white: f64| { let of: Vec<f32> = v.iter().filter(|p| p.0 == white).map(|p| p.1).collect(); of.iter().sum::<f32>() / of.len() as f32 };
            mean(1.0) - mean(0.0)
        };
        println!("contrast at the rims: {:.0} with the picture, {:.0} with points, of {} places", contrast(&ours), contrast(&points), ours.len());
        assert!(ours.len() > 200 && contrast(&ours) > contrast(&points) * 1.05 && contrast(&ours) > 120.0);
    }

    #[test]
    fn neighbours_share_a_photo_unless_it_shows_them_badly() {
        // A strip of triangles, each next to the one before and the one after.
        let next: Vec<[u32; 3]> = (0..400u32).map(|i| [i.checked_sub(1).unwrap_or(u32::MAX), if i < 399 { i + 1 } else { u32::MAX }, u32::MAX]).collect();
        let choice = |a: (u16, f32), b: (u16, f32)| { let mut c = [(NONE, 1e6); CHOICES]; (c[0], c[1]) = (a, b); Choices(c) };
        // The best photo flickers, but hardly matters; only the last hundred need another one.
        let choices: Vec<Choices> = (0..400).map(|i| match i {
            300.. => choice((7, 0.0), (1, 0.9)),
            _ if i % 2 == 0 => choice((1, 0.0), (2, 0.1)),
            _ => choice((2, 0.0), (1, 0.1)),
        }).collect();
        let labels = choose(&choices, &next, &mut |_, _| true).unwrap();
        let found = pieces(&labels, &next);
        // One seam more than needed is fine where both photos are as good.
        assert!(found.len() <= 3 && labels[350] == 7 && labels[..295].iter().all(|l| *l != 7), "{:?}", found.iter().map(|p| (labels[p[0] as usize], p.len())).collect::<Vec<_>>());
        // A few on their own go to the neighbour, if its photo shows them.
        let mut labels: Vec<u16> = (0..400).map(|i| if (100..110).contains(&i) { 2 } else { 1 }).collect();
        tidy(&mut labels, &next, |i, l| choices[i as usize].0.iter().any(|c| c.0 == l));
        assert!(labels[..300].iter().all(|l| *l == 1));
    }

    #[test]
    fn boxes_are_packed_without_overlap() {
        let sizes: Vec<[usize; 2]> = (0..200).map(|i| [5 + i * 7 % 60, 4 + i * 13 % 50]).collect();
        let (at, high) = pack(&sizes, 256);
        let mut used = vec![false; 256 * high];
        for (at, size) in at.iter().zip(&sizes) {
            for (x, y) in (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| (x, y))) {
                assert!(!std::mem::replace(&mut used[(at[1] + y) * 256 + at[0] + x], true));
            }
        }
    }
}
