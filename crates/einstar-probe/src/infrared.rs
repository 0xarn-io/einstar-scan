//! Finds stickers and numbered tags in the left infrared picture, which the depth image is made
//! from, when there is no colour picture. So they are found with the colour light off.

use crate::capture::WIDTH;
use crate::markers::Ticked;
use crate::scan::PICTURE;
use crate::stickers::{distance, Sticker};

/// How far a pixel is smoothed, in pixels to each side.
const REACH: usize = 2;

/// The picture at half size and smoothed, in the form of a colour picture. The projected dots are
/// smaller than what is to be found, so that takes most of them away.
pub fn smooth(left: &[u8]) -> Vec<u8> {
    let (w, h) = PICTURE;
    let half: Vec<u32> = (0..w * h).map(|i| {
        let at = i / w * 2 * WIDTH + i % w * 2;
        [0, 1, WIDTH, WIDTH + 1].iter().map(|k| u32::from(left[at + k])).sum()
    }).collect();
    // First along the rows, then down the columns.
    let around = |k: usize, n: usize| k.saturating_sub(REACH)..(k + REACH + 1).min(n);
    let rows: Vec<u32> = (0..w * h).map(|i| around(i % w, w).map(|x| half[i / w * w + x]).sum()).collect();
    (0..w * h).flat_map(|i| {
        let (xs, ys) = (around(i % w, w), around(i / w, h));
        let n = (4 * xs.len() * ys.len()) as u32;
        let sum: u32 = ys.map(|y| rows[y * w + i % w]).sum();
        [((sum + n / 2) / n) as u8; 3]
    }).collect()
}

/// Those of the kinds that are looked for.
pub fn chosen(all: &[Sticker], ticked: &Ticked) -> Vec<Sticker> {
    let corner = |code: u16| all.iter().find(|s| s.code == Some(code));
    let wanted = |s: &&Sticker| match s.code {
        None => ticked.dot(2.0 * s.radius),
        Some(code) => corner(code / 4 * 4 + (code + 1) % 4).is_some_and(|next| ticked.tag(distance(s.at, next.at))),
    };
    all.iter().filter(wanted).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::HEIGHT;

    #[test]
    fn smoothing_takes_dots_away_and_keeps_the_rest() {
        // Every fifth pixel is very bright, and the right half is a third as bright.
        let left: Vec<u8> = (0..WIDTH * HEIGHT).map(|i| {
            let (x, y) = (i % WIDTH, i / WIDTH);
            let v = if (x + 2 * y) % 5 == 0 { 240 } else { 30 };
            if x < WIDTH / 2 { v } else { v / 3 }
        }).collect();
        let out = smooth(&left);
        assert_eq!(out.len(), PICTURE.0 * PICTURE.1 * 3);
        let at = |x: usize, y: usize| f64::from(out[(y * PICTURE.0 + x) * 3]);
        for y in [0, 100, PICTURE.1 - 1] {
            assert!((at(40, y) - 72.0).abs() < 3.0 && (at(PICTURE.0 - 40, y) - 24.0).abs() < 2.0, "{} {}", at(40, y), at(PICTURE.0 - 40, y));
        }
    }

    #[test]
    fn only_the_kinds_looked_for_count() {
        let at = |x: f64, y: f64, code| Sticker { at: [x, y, 300.0], facing: [0.0, 0.0, -1.0], radius: if code == None { 3.0 } else { 0.0 }, code };
        let all = [at(0.0, 0.0, Some(8)), at(20.0, 0.0, Some(9)), at(20.0, 20.0, Some(10)), at(0.0, 20.0, Some(11)), at(50.0, 0.0, None)];
        assert_eq!(chosen(&all, &Ticked::all()).len(), 5);
        assert!(chosen(&all, &Ticked::from_json(&serde_json::json!([])).unwrap()).is_empty());
    }
}
