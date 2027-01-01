//! How often and how well each place of the model was seen, in small cells of space. Tells
//! when an area is done, and where another pass would help.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use crate::calibration::{mul, Vec3};
use crate::finish::{length, minus};
use crate::track::{Pose, Surface};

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

    /// Counts what a depth image taken from there shows. Returns the share of what it points
    /// at, the middle of the image, that has been seen well often enough.
    pub fn add(&mut self, surface: &Surface, pose: &Pose) -> f64 {
        self.frame += 1;
        self.last = Some(*pose);
        self.moved = self.moved.max(length(minus(pose.t, *self.first.get_or_insert(pose.t))));
        let ((w, h), [f, cx, cy]) = (surface.size, surface.lens);
        let (mut all, mut done) = (0usize, 0usize);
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
                if (w / 4..w * 3 / 4).contains(&x) && (h / 4..h * 3 / 4).contains(&y) {
                    all += 1;
                    done += usize::from(cell.well >= ENOUGH);
                    if cell.pointed != self.frame {
                        cell.pointed = self.frame;
                        cell.aimed = cell.aimed.saturating_add(1);
                    }
                }
            }
        }
        // A few specks are no area.
        if all * 10 < w / 2 * h / 2 / (STEP * STEP) { 0.0 } else { done as f64 / all as f64 }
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
    fn an_area_is_done_after_enough_good_looks() {
        let mut cover = Cover::default();
        let shares: Vec<f64> = (0..40).map(|i| cover.add(&surface(&place(f64::from(i) * 0.1), i), &place(f64::from(i) * 0.1))).collect();
        assert!(shares[13] == 0.0 && shares[39] > 0.6, "{shares:?}");
        // The table was seen from 320 mm, facing up, which is where y gets less.
        let (_, cell) = cover.cells().filter(|(p, c)| p[1].abs() < CELL && c.looks > 10).max_by_key(|c| c.1.looks).unwrap();
        assert!((150.0..420.0).contains(&cell.away) && cell.facing[1] < 0.0, "{} {:?}", cell.away, cell.facing);
        // From the other side it is new.
        let other = place(150.0);
        assert!(cover.add(&surface(&other, 99), &other) < 0.6);
    }

    /// It is done with every frame.
    #[test]
    fn takes_little_time() {
        let (mut cover, seen) = (Cover::default(), surface(&place(0.0), 1));
        let begun = std::time::Instant::now();
        (0..100).for_each(|i| { cover.add(&seen, &place(f64::from(i))); });
        let each = begun.elapsed().as_secs_f64() * 10.0;
        println!("{each:.2} ms a frame, {} cells", cover.len());
        assert!(each < 5.0, "{each} ms");
    }
}
