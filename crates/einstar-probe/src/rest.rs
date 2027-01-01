//! Notices a scanner that lies still. Frames of it add nothing, and the lights need not be
//! full on while nobody holds it.
//!
//! The depth images tell: a hand never holds so still that most of one stays as it was for a
//! second, in any of the scans there are. Going round above a flat table, or a turntable before
//! a fixed scanner, can look like that, too, so the scanner must not have got anywhere either.

use std::time::{Duration, Instant};

use crate::track::Pose;

/// So long without a move, and the scanner lies.
const STILL: Duration = Duration::from_secs(4);
/// So long with nothing to see is as good as lying: it points into the room, or at a table
/// that is too close.
const BLIND: Duration = Duration::from_secs(10);
/// After so long without an image nobody knows whether it moved meanwhile.
const GAP: Duration = Duration::from_secs(1);
/// Every so many pixels, across and down, one is compared.
const STEP: usize = 8;
/// This share of the pixels has to stay. Lying before a view that is hard to see it is at least
/// 0.84. In a hand it never was so much for longer than two seconds.
const SAME: f64 = 0.78;
/// Once it lies, a passing hand is not enough to go on; picking it up changes everything.
const MOVED: f64 = 0.25;
/// So many images in a row have to show that.
const SURE: usize = 2;
/// On a turntable the scanner stays where it is, which never changes so much. What fills much of
/// the image does, and for longer than a hand that passes by. A small object does not: then
/// scanning has to be paused and begun again.
const LONGER: Duration = Duration::from_millis(1500);
/// Following it is never so bad that a scanner that lies seems to go this far meanwhile, in mm
/// and degrees.
const AWAY: (f64, f64) = (3.0, 0.5);
/// With fewer pixels than this share there is nothing to see.
const NOTHING: f64 = 0.01;

/// The time. Tests have their own, or they would depend on how busy the computer is.
pub fn now() -> Instant {
    #[cfg(test)]
    return tests::CLOCK.get().unwrap_or_else(Instant::now);
    #[cfg(not(test))]
    Instant::now()
}

/// A few pixels of a depth image, in tenths of a millimetre, 0 where unknown.
type Few = Vec<u16>;

#[derive(Default)]
pub struct Rest {
    /// The image that the ones since then look like, and when it came.
    held: Option<(Few, Instant)>,
    /// Where the scanner was found first since then.
    at: Option<Pose>,
    /// When the last image came.
    last: Option<Instant>,
    lies: bool,
    /// How many images in a row say that it was picked up.
    moved: usize,
    /// Since when it no longer looks as it did when it lay down.
    other: Option<Instant>,
}

/// The share of pixels that did not change, and the share there is of either image. At the edges
/// ever other pixels are known, also when nothing moves, so only those known in both count,
/// unless these are few.
fn same(a: &Few, b: &Few) -> (f64, f64) {
    let (mut same, mut any, mut all) = (0usize, 0usize, [0usize; 2]);
    for (&a, &b) in a.iter().zip(b) {
        if a > 0 || b > 0 {
            any += 1;
            // Noise grows with the square of the distance.
            let allowed = 4.0 + 10.0 * (f64::from(a) / 4000.0).powi(2);
            all = [all[0] + usize::from(a > 0), all[1] + usize::from(b > 0)];
            same += usize::from(a > 0 && b > 0 && f64::from(a.abs_diff(b)) < allowed);
        }
    }
    let (both, all) = (all[0] + all[1] - any, all[0].max(all[1]));
    (same as f64 / if 2 * both >= all { both } else { all }.max(1) as f64, any as f64 / a.len().max(1) as f64)
}

impl Rest {
    /// Forgets what was seen: the next images are of something else.
    pub fn clear(&mut self) {
        *self = Rest::default();
    }

    /// Looks at the next depth image, of this width, for what lies between these distances in
    /// mm. Returns whether the scanner lies still.
    pub fn look(&mut self, depth: &[u16], width: usize, [near, far]: [f64; 2], now: Instant) -> bool {
        let seen = (near * 10.0) as u16..=(far * 10.0).min(65535.0) as u16;
        let few: Few = depth.chunks(width * STEP).flat_map(|rows| rows[..width.min(rows.len())].iter().step_by(STEP)).map(|z| if seen.contains(z) { *z } else { 0 }).collect();
        if self.last.replace(now).is_some_and(|t| now.duration_since(t) > GAP) && !self.lies {
            self.held = None;
        }
        let Some((held, since)) = &self.held else {
            (self.held, self.at) = (Some((few, now)), None);
            return false;
        };
        let (same, any) = same(held, &few);
        let blind = any < NOTHING;
        if self.lies {
            self.moved = if !blind && same < MOVED { self.moved + 1 } else { 0 };
            self.other = if !blind && same < SAME { self.other.or(Some(now)) } else { None };
            if self.moved < SURE && self.other.is_none_or(|t| now.duration_since(t) < LONGER) {
                return true;
            }
            self.clear();
            self.held = Some((few, now));
        } else if blind || same >= SAME {
            self.lies = now.duration_since(*since) >= if blind { BLIND } else { STILL };
        } else {
            (self.held, self.at) = (Some((few, now)), None);
        }
        self.lies
    }

    /// Where the scanner was when the last image was taken.
    pub fn place(&mut self, pose: &Pose) {
        let (shift, turn) = self.at.get_or_insert(*pose).distance(pose);
        if shift > AWAY.0 || turn > AWAY.1 {
            self.clear();
        }
    }

    /// What `look` said last.
    pub fn lies(&self) -> bool {
        self.lies
    }

    /// When the image came that all since then look like.
    pub fn since(&self) -> Option<Instant> {
        self.held.as_ref().map(|h| h.1)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    thread_local!(pub static CLOCK: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) });

    /// So much later, for this thread.
    pub fn later(by: Duration) {
        CLOCK.set(Some(now() + by));
    }
    use crate::scan::tests::{photograph, place};

    const WIDTH: usize = crate::depth::Live::SIZE.0;
    const ALL: [f64; 2] = [0.0, 1000.0];

    /// Higher up than `place`, in mm.
    fn lifted(degrees: f64, up: f64) -> Pose {
        place(degrees).after(&Pose { t: [0.0, 0.0, -up], ..Pose::default() })
    }

    /// Shows one image every 90 ms; how many of them were taken while it lay.
    fn show(rest: &mut Rest, clock: &mut Instant, images: impl Iterator<Item = Vec<u16>>) -> usize {
        images
            .filter(|z| {
                *clock += Duration::from_millis(90);
                rest.look(z, WIDTH, ALL, *clock)
            })
            .count()
    }

    #[test]
    fn lying_still_is_noticed_and_so_is_being_picked_up() {
        let (mut rest, mut now) = (Rest::default(), Instant::now());
        // Each with its own noise.
        let still = |from: u32, n: u32| (from..from + n).map(|i| photograph(&place(5.0), true, i));
        assert_eq!(show(&mut rest, &mut now, still(0, 44)), 0);
        assert_eq!(show(&mut rest, &mut now, still(50, 10)), 9);
        // Someone passes by: a third of the picture changes, and back.
        let hand = |mut z: Vec<u16>| {
            z.chunks_mut(WIDTH).for_each(|row| row[..WIDTH / 3].fill(2500));
            z
        };
        assert_eq!(show(&mut rest, &mut now, still(60, 5).map(hand)), 5);
        // Picked up: one image can be damaged, two in a row are a move.
        assert_eq!(show(&mut rest, &mut now, (1..=30).map(|i| photograph(&lifted(5.0, 4.0 * f64::from(i)), true, 100 + i))), 1);
    }

    #[test]
    fn much_that_changes_for_long_is_noticed() {
        let (mut rest, mut now) = (Rest::default(), Instant::now());
        let still = |from: u32, n: u32| (from..from + n).map(|i| photograph(&place(5.0), true, i));
        // A big object before the scanner turns: half the image changes, the rest stays.
        let turning = |(i, mut z): (usize, Vec<u16>)| {
            z.chunks_mut(WIDTH).for_each(|row| row[..WIDTH / 2].fill(2500 + 20 * i as u16));
            z
        };
        assert!(show(&mut rest, &mut now, still(0, 60)) > 0 && rest.lies());
        assert_eq!(show(&mut rest, &mut now, still(60, 10).enumerate().map(turning)), 10);
        // It looked as before in between, so that was only someone passing.
        assert_eq!(show(&mut rest, &mut now, still(70, 2)), 2);
        assert!((16..=18).contains(&show(&mut rest, &mut now, still(72, 40).enumerate().map(turning))));
    }

    #[test]
    fn slow_scanning_is_not_lying() {
        let (mut rest, mut now) = (Rest::default(), Instant::now());
        // Seldom does a hand go slower than 3 mm a second.
        assert_eq!(show(&mut rest, &mut now, (0..100).map(|i| photograph(&lifted(0.0, f64::from(i) * 0.3), true, i))), 0);
        // Round a table at the same height most of the image stays.
        let (mut rest, mut lay) = (Rest::default(), 0);
        for i in 0..100 {
            let at = place(f64::from(i) * 0.1);
            lay += show(&mut rest, &mut now, std::iter::once(photograph(&at, true, i)));
            rest.place(&at);
        }
        assert_eq!(lay, 0);
    }

    #[test]
    fn time_without_images_does_not_count() {
        let (mut rest, mut now) = (Rest::default(), Instant::now());
        let still = |from: u32, n: u32| (from..from + n).map(|i| photograph(&place(5.0), true, i));
        assert_eq!(show(&mut rest, &mut now, still(0, 20)), 0);
        now += Duration::from_secs(5);
        assert_eq!(show(&mut rest, &mut now, still(20, 44)), 0);
        assert_eq!(show(&mut rest, &mut now, still(70, 10)), 9);
        // Once it lies, it goes on lying.
        now += Duration::from_secs(5);
        assert_eq!(show(&mut rest, &mut now, still(80, 3)), 3);
    }

    #[test]
    fn nothing_to_see_takes_longer() {
        let (mut rest, mut now) = (Rest::default(), Instant::now());
        let nothing = |n: usize| std::iter::repeat_n(vec![0; WIDTH * crate::depth::Live::SIZE.1], n);
        assert_eq!(show(&mut rest, &mut now, nothing(100)), 0);
        assert!(show(&mut rest, &mut now, nothing(30)) > 10);
        assert_eq!(show(&mut rest, &mut now, (0..5).map(|i| photograph(&place(0.0), true, i))), 1);
    }
}
