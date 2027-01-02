//! How often and how well each place of the model was seen, in small cells of space. Tells
//! where another pass would help.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use crate::calibration::{mul, Vec3};
use crate::finish::{length, minus};
use crate::track::{dot, Pose, Surface};

/// How wide a cell is, in mm.
pub const CELL: f64 = 8.0;
/// Every so many pixels, across and down, one is looked at.
const STEP: usize = 8;
/// Between these distances, in mm, and at least this squarely, a place is seen well. Farther
/// away depth is noisy, and at a slant it is, too.
const WELL: [f64; 2] = [180.0, 550.0];
const SQUARE: f32 = 0.5;
/// Seen well so often, the noise is gone and more looks add little.
pub const ENOUGH: u16 = 15;
/// From between these distances, in mm, and this squarely, one looks into a gap.
const INTO: [f64; 2] = [180.0, 600.0];
const STRAIGHT: f64 = 0.6;
/// What the scanner pointed at less often than this share of the most is the room around the object.
const OBJECT: u32 = 4;
/// What was seen less often than this may be noise, and hides nothing behind it.
const SOLID: u16 = 3;

#[derive(Clone, Copy, Default)]
pub struct Cell {
    /// The last frame that counted, and the last that pointed at it.
    frame: u32,
    pointed: u32,
    /// How often it was seen, and how often of that well.
    pub looks: u16,
    pub well: u16,
    /// How often the scanner pointed at it.
    pub aimed: u16,
    /// The shortest distance it was seen from, in mm, and how squarely at best, 0 to 1.
    pub away: f32,
    pub square: f32,
    /// Which way the surface faces, added up.
    pub facing: [f32; 3],
}

/// Cells are looked up thousands of times a frame. Their numbers need no better mixing.
#[derive(Clone, Default)]
pub struct Mix(u64);

impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _: &[u8]) {
        unreachable!("only numbers of cells")
    }
    fn write_u64(&mut self, n: u64) {
        let n = n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = n ^ n >> 32;
    }
}

/// Places are in the space of the grid, in mm.
#[derive(Clone, Default)]
pub struct Cover {
    cells: HashMap<u64, Cell, BuildHasherDefault<Mix>>,
    frame: u32,
    /// Where the last frame was taken from.
    pub last: Option<Pose>,
    /// Where every frame was taken from, and the lens and size of its depth image.
    views: Vec<Pose>,
    lens: ([f64; 3], (usize, usize)),
    /// Where the scanner was first, and how far from there it has been, in mm.
    first: Option<Vec3>,
    pub moved: f64,
}

const SIDE: f64 = (1u64 << 20) as f64;

fn number(p: Vec3) -> u64 {
    p.iter().fold(0, |n, v| n << 21 | (v / CELL + SIDE).clamp(0.0, SIDE * 2.0 - 1.0) as u64)
}

fn middle(n: u64) -> Vec3 {
    [42, 21, 0].map(|k| ((n >> k & 0x1f_ffff) as f64 - SIDE + 0.5) * CELL)
}

impl Cover {
    pub fn clear(&mut self) {
        *self = Cover::default();
    }

    /// Counts what a depth image taken from there shows.
    pub fn add(&mut self, surface: &Surface, pose: &Pose) {
        self.frame += 1;
        self.last = Some(*pose);
        self.views.push(*pose);
        self.lens = (surface.lens, surface.size);
        self.moved = self.moved.max(length(minus(pose.t, *self.first.get_or_insert(pose.t))));
        let ((w, h), [f, cx, cy]) = (surface.size, surface.lens);
        for y in (STEP / 2..h).step_by(STEP) {
            for x in (STEP / 2..w).step_by(STEP) {
                let i = y * w + x;
                let (z, square) = (f64::from(surface.depth[i]), surface.facing[i]);
                if z <= 0.0 || square <= 0.0 {
                    continue;
                }
                let ray = [(x as f64 - cx) / f * z, (y as f64 - cy) / f * z, z];
                let cell = self.cells.entry(number(pose.apply(ray))).or_default();
                if cell.frame != self.frame {
                    cell.frame = self.frame;
                    cell.looks = cell.looks.saturating_add(1);
                    if (WELL[0]..WELL[1]).contains(&z) && square >= SQUARE {
                        cell.well = cell.well.saturating_add(1);
                    }
                    cell.away = if cell.looks == 1 { z as f32 } else { cell.away.min(z as f32) };
                    cell.square = cell.square.max(square);
                    let n = mul(&pose.r, surface.normals[i].map(f64::from));
                    (0..3).for_each(|k| cell.facing[k] += n[k] as f32);
                }
                // The middle of the image is what the scanner points at.
                if (w / 4..w * 3 / 4).contains(&x) && (h / 4..h * 3 / 4).contains(&y) && cell.pointed != self.frame {
                    cell.pointed = self.frame;
                    cell.aimed = cell.aimed.saturating_add(1);
                }
            }
        }
    }

    /// About where the object is, as a middle and how far it reaches from there: what the scanner
    /// was pointed at. Generous, as it only tells the object from the room.
    pub fn object(&self) -> Option<(Vec3, f64)> {
        let most = self.cells.values().map(|c| c.aimed).max().filter(|most| *most >= SOLID).map(u32::from)?;
        let places: Vec<Vec3> = self.cells().filter(|(_, c)| u32::from(c.aimed) * OBJECT >= most).map(|(p, _)| p).collect();
        let at = |mut all: Vec<f64>, part: f64| {
            let n = ((all.len() - 1) as f64 * part) as usize;
            *all.select_nth_unstable_by(n, f64::total_cmp).1
        };
        let middle: Vec3 = std::array::from_fn(|k| at(places.iter().map(|p| p[k]).collect(), 0.5));
        let reach = at(places.iter().map(|p| length(minus(*p, middle))).collect(), 0.9);
        Some((middle, reach + 2.0 * CELL))
    }

    /// How many frames looked straight at most of these places with nothing in between, counted
    /// up to `most`. `facing` is where the scanner has to be for that. What the frames saw there
    /// does not matter: nothing, in a gap.
    pub fn looked_into(&self, places: &[Vec3], facing: Vec3, most: usize) -> usize {
        let middle: Vec3 = std::array::from_fn(|k| places.iter().map(|p| p[k]).sum::<f64>() / places.len() as f64);
        let ([f, cx, cy], (w, h)) = self.lens;
        let inside = |v: f64, size: usize| (20.0..size as f64 - 20.0).contains(&v);
        let looks = self.views.iter().filter(|view| {
            let away = minus(view.t, middle);
            let far = length(away);
            if !(INTO[0]..INTO[1]).contains(&far) || dot(away, facing) < STRAIGHT * far {
                return false;
            }
            let back = view.inverse();
            let free = places.iter().filter(|p| {
                let q = back.apply(**p);
                q[2] > 0.0 && inside(f * q[0] / q[2] + cx, w) && inside(f * q[1] / q[2] + cy, h) && !self.hidden(**p, view.t)
            });
            2 * free.count() >= places.len()
        });
        looks.take(most).count()
    }

    /// Whether something lies between a place and the scanner, not counting what is right at it.
    fn hidden(&self, place: Vec3, from: Vec3) -> bool {
        let way = minus(from, place);
        let far = length(way);
        let steps = ((far - 60.0 - 24.0) / 6.0).max(0.0) as usize;
        (0..steps).any(|i| {
            let part = (24.0 + 6.0 * i as f64) / far;
            self.cells.get(&number(std::array::from_fn(|k| place[k] + way[k] * part))).is_some_and(|c| c.looks >= SOLID)
        })
    }

    /// What is known about the cell this place is in.
    pub fn at(&self, place: &Vec3) -> Option<&Cell> {
        self.cells.get(&number(*place))
    }

    /// The middle of every cell, and what is known about it.
    pub fn cells(&self) -> impl Iterator<Item = (Vec3, &Cell)> {
        self.cells.iter().map(|(n, c)| (middle(*n), c))
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.cells.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::{cores, Live};
    use crate::scan::tests::{photograph, place, LENS};

    fn surface(at: &Pose, seed: u32) -> Surface {
        Surface::new(&photograph(at, true, seed), Live::SIZE, LENS, [0.0, 1000.0], cores())
    }

    #[test]
    fn cells_are_found_again_where_they_are() {
        for p in [[0.5, 7.9, -0.1], [-1234.5, 3000.0, 17.0]] {
            let m = middle(number(p));
            assert!((0..3).all(|k| (m[k] - p[k]).abs() <= CELL / 2.0), "{p:?} {m:?}");
        }
    }

    #[test]
    fn counts_good_looks() {
        let mut cover = Cover::default();
        let mut add = |i: u32, at: f64| {
            cover.add(&surface(&place(at), i), &place(at));
            let aimed = cover.cells().filter(|(_, c)| c.pointed == cover.frame);
            let (all, done) = aimed.fold((0, 0), |(all, done), (_, c)| (all + 1, done + usize::from(c.well >= ENOUGH)));
            done as f64 / f64::from(all)
        };
        let shares: Vec<f64> = (0..40).map(|i| add(i, f64::from(i) * 0.1)).collect();
        assert!(shares[13] == 0.0 && shares[39] > 0.5, "{shares:?}");
        // From the other side it is new.
        assert!(add(99, 150.0) < 0.6);
        // The table was seen from 320 mm, facing up, which is where y gets less.
        let (_, cell) = cover.cells().filter(|(p, c)| p[1].abs() < CELL && c.looks > 10).max_by_key(|c| c.1.looks).unwrap();
        assert!((150.0..420.0).contains(&cell.away) && cell.facing[1] < 0.0, "{} {:?}", cell.away, cell.facing);
    }

    #[test]
    fn the_object_is_where_the_scanner_was_pointed() {
        let mut cover = Cover::default();
        assert!(cover.object().is_none());
        let flat = |z: u16| Surface::new(&vec![z * 10; Live::SIZE.0 * Live::SIZE.1], Live::SIZE, LENS, [0.0, 1000.0], cores());
        (0..20).for_each(|_| cover.add(&flat(300), &Pose::default()));
        // Now and then it looked past it, at a wall far behind.
        let wall = flat(900);
        (0..4).for_each(|_| cover.add(&wall, &Pose { t: [0.0, 0.0, 300.0], ..Pose::default() }));
        let (middle, reach) = cover.object().unwrap();
        assert!((middle[2] - 300.0).abs() < 2.0 * CELL && length(minus(middle, [0.0, 0.0, 300.0])) + reach < 300.0, "{middle:?} {reach}");
    }

    #[test]
    fn knows_what_was_looked_into() {
        let mut cover = Cover::default();
        // A wall 300 mm away, and places in front of it and behind it.
        let z = 300.0;
        let seen = Surface::new(&vec![3000; Live::SIZE.0 * Live::SIZE.1], Live::SIZE, LENS, [0.0, 1000.0], cores());
        (0..10).for_each(|_| cover.add(&seen, &Pose::default()));
        let at = |z: f64| [[0.0, 0.0, z], [5.0, 0.0, z], [0.0, 5.0, z]];
        let back = [0.0, 0.0, -1.0];
        assert_eq!(cover.looked_into(&at(z - 20.0), back, 99), 10);
        assert_eq!(cover.looked_into(&at(z - 20.0), back, 4), 4);
        assert_eq!(cover.looked_into(&at(z + 60.0), back, 99), 0, "hidden");
        assert_eq!(cover.looked_into(&at(z - 20.0), [1.0, 0.0, 0.0], 99), 0, "from the side");
        assert_eq!(cover.looked_into(&at(z - 20.0).map(|p| [p[0] + 400.0, p[1], p[2]]), back, 99), 0, "out of view");
    }

    /// It is done with every frame.
    #[test]
    fn takes_little_time() {
        let (mut cover, seen) = (Cover::default(), surface(&place(0.0), 1));
        // The one in the middle, as other programs can be in the way of some.
        let mut took: Vec<f64> = (0..100).map(|i| { let begun = std::time::Instant::now(); cover.add(&seen, &place(f64::from(i))); begun.elapsed().as_secs_f64() * 1000.0 }).collect();
        took.sort_by(f64::total_cmp);
        let each = took[50];
        println!("{each:.2} ms a frame, {} cells", cover.len());
        assert!(each < 5.0, "{each} ms");
    }
}
