//! Repairs all of the mesh in one go: looks for what is wrong, mends what can be mended without
//! guessing, and looks again, as one mended place can show the next.

use crate::edit::{How, Work, REPAIR_ALL};
use crate::fill::Follow;
use crate::history::Change;
use crate::mend::Go;
use crate::problems::{Problem, What};
use crate::refine::STOPPED;

/// What was done and what is left.
#[derive(Debug, Default, PartialEq, Clone, Copy)]
pub struct Tidied {
    pub holes: usize,
    pub bad: usize,
    pub loose: usize,
    pub holes_left: usize,
    pub bad_left: usize,
    pub loose_left: usize,
}

impl Tidied {
    pub fn nothing(&self) -> bool {
        self.holes + self.bad + self.loose == 0
    }

    pub fn said(&self) -> String {
        let list = |all: [(usize, &str, &str); 3]| -> String {
            let some: Vec<String> = all.iter().filter(|a| a.0 > 0).map(|(n, one, more)| format!("{n} {}", if *n == 1 { one } else { more })).collect();
            match &some[..] {
                [all @ .., last] if !all.is_empty() => format!("{} and {last}", all.join(", ")),
                _ => some.concat(),
            }
        };
        let done = list([(self.bad, "bad spot mended", "bad spots mended"), (self.holes, "small hole closed", "small holes closed"), (self.loose, "loose bit taken away", "loose bits taken away")]);
        let left = list([(self.bad_left, "bad spot", "bad spots"), (self.holes_left, "hole", "holes"), (self.loose_left, "loose bit", "loose bits")]);
        match (self.nothing(), left.is_empty()) {
            (true, true) => "Nothing is wrong with the mesh.".into(),
            (true, false) => format!("Nothing could be repaired without guessing. There are {left}, marked on the mesh."),
            (false, true) => format!("{done}. Nothing is left to repair."),
            (false, false) => format!("{done}. Left and marked on the mesh: {left}."),
        }
    }
}

impl Work {
    /// Takes loose pieces smaller than `loose` mm away, makes bad spots anew and closes holes up
    /// to `hole` mm around. Larger ones may be where the scan ends. One edit, or none when there
    /// is nothing to do.
    pub fn tidied_up(&mut self, loose: f64, hole: f64, go: Go) -> Result<Tidied, String> {
        let kept = self.several();
        match self.tidy(loose, hole, go) {
            Ok(done) if done.nothing() => self.not_done(kept).map(|()| done),
            Ok(done) => {
                self.take(&[], How::Replace);
                self.as_one(kept, REPAIR_ALL).map(|()| done)
            }
            Err(e) => self.not_done(kept).and(Err(e)),
        }
    }

    fn tidy(&mut self, loose: f64, hole: f64, go: Go) -> Result<Tidied, String> {
        if !go(0.0) {
            return Err(STOPPED.into());
        }
        let count = |all: &[Problem]| [What::Hole, What::Bad].map(|w| all.iter().filter(|p| p.what == w && (w == What::Bad || p.mm <= hole)).count());
        let first = count(&self.problems());
        let (slots, pieces) = self.stray(0, loose);
        if !slots.is_empty() {
            self.edit(Change { name: "Remove loose bits".into(), gone: slots, ..Change::default() })?;
        }
        let ways = [Follow::Curve, Follow::Slope, Follow::Flat];
        for (k, follow) in ways.into_iter().enumerate() {
            let wanted: Vec<Problem> = self.problems().iter().filter(|p| p.what == What::Bad || p.what == What::Hole && p.mm <= hole).cloned().collect();
            if wanted.is_empty() {
                break;
            }
            let (before, holds) = (wanted.len(), self.holds());
            self.repair(&wanted, follow, &mut |share| go((k as f64 + 0.9 * share) / ways.len() as f64))?;
            // Never more than there was.
            if count(&self.problems()).iter().sum::<usize>() > before {
                self.go_to(holds)?;
            }
        }
        let all = self.problems();
        let left = count(&all);
        let of = |w: What| all.iter().filter(|p| p.what == w).count();
        Ok(Tidied {
            holes: first[0].saturating_sub(left[0]),
            bad: first[1].saturating_sub(left[1]),
            loose: pieces,
            holes_left: of(What::Hole),
            bad_left: left[1],
            loose_left: of(What::Loose),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::tests::{placed, sound, work};
    use crate::finish::minus;
    use crate::problems::tests::{ball, balls, wrong_edges};

    fn on(_: f64) -> bool {
        true
    }

    #[test]
    fn one_press_mends_what_is_wrong() {
        let mut mesh = balls();
        ball(&mut mesh, [60.0, 100.0, 100.0], 1.0, 2);
        let mut w = work(mesh, None);
        // A small hole at one side, a large one at the other.
        let out = |w: &Work, at: [f64; 3], mm: f64| -> Vec<u32> { w.slots_near(at, mm) };
        for (at, mm) in [([100.0, 100.0, 120.0], 1.5), ([100.0, 100.0, 80.0], 9.0)] {
            let slots = out(&w, at, mm);
            assert!(!slots.is_empty());
            w.take(&slots, How::Replace);
            w.delete().unwrap();
        }
        let (first, holds) = (placed(w.model().mesh()), w.holds());
        let done = w.tidied_up(5.0, 20.0, &mut on).unwrap();
        println!("{done:?} {}", done.said());
        assert!(done.holes >= 1 && done.loose >= 1 && done.holes_left == 1 && done.bad_left == 0, "{done:?}");
        assert_eq!((w.holds(), w.count, w.about().undo.as_deref()), (holds + 1, 0, Some("Repair all")));
        sound(&w);
        // Again there is nothing to do, and nothing to take back.
        let again = w.tidied_up(5.0, 20.0, &mut on).unwrap();
        assert!(again.nothing() && again.holes_left == 1 && w.holds() == holds + 1, "{again:?}");
        w.go_to(holds).unwrap();
        assert!(placed(w.model().mesh()) == first && w.count == 0);
        assert_eq!(w.tidied_up(5.0, 1000.0, &mut |_| false).unwrap_err(), STOPPED);
        assert!(placed(w.model().mesh()) == first && w.holds() == holds);
        assert_eq!(w.tidied_up(5.0, 1000.0, &mut on).unwrap().holes_left, 0);
        assert_eq!(wrong_edges(w.model().mesh()), 0);
    }

    impl Work {
        fn slots_near(&self, at: [f64; 3], mm: f64) -> Vec<u32> {
            use rayon::prelude::*;
            self.slots().filter(|&n| crate::finish::length(minus(self.middle(n), at)) < mm).collect()
        }
    }

    #[test]
    fn it_says_what_it_did() {
        let t = Tidied { bad: 2, holes: 1, loose: 3, ..Tidied::default() };
        assert_eq!(t.said(), "2 bad spots mended, 1 small hole closed and 3 loose bits taken away. Nothing is left to repair.");
        assert_eq!(Tidied { holes_left: 2, ..Tidied { bad: 1, ..Tidied::default() } }.said(), "1 bad spot mended. Left and marked on the mesh: 2 holes.");
        assert_eq!(Tidied::default().said(), "Nothing is wrong with the mesh.");
    }
}
