//! Choosing what has the colour of a place, and what lies at a sharp bend.

use rayon::prelude::*;

use crate::edit::Work;

impl Work {
    fn colour(&self, slot: u32) -> [f64; 3] {
        let all = self.triangles[slot as usize].map(|c| self.corners[c as usize][2]);
        [0, 8, 16].map(|by| all.iter().map(|c| f64::from(c >> by & 0xff)).sum::<f64>() / 3.0)
    }

    /// What has the colour there is at one of these triangles, give or take so many hundredths:
    /// what hangs together with it, or all there is.
    pub fn alike(&self, seeds: &[u32], tolerance: f64, everywhere: bool) -> Vec<u32> {
        // What each place looks like, each look once.
        let (mut likes, mut open) = (Vec::new(), Vec::new());
        for &seed in seeds {
            // One triangle may be a speck.
            let mut near = vec![seed];
            for _ in 0..2 {
                near.extend(near.iter().flat_map(|&n| self.beside(n)).collect::<Vec<_>>());
                near.sort_unstable();
                near.dedup();
            }
            let mut each: Vec<[f64; 3]> = near.iter().map(|&n| self.colour(n)).collect();
            let like: [f64; 3] = std::array::from_fn(|k| {
                each.sort_by(|a, b| a[k].total_cmp(&b[k]));
                each[each.len() / 2][k]
            });
            let steps = like.map(|v| (v / 4.0).round() * 4.0);
            if seeds.len() < 20 { likes.push(like) } else if !likes.contains(&steps) { likes.push(steps) }
            open.extend(near);
        }
        let most = (tolerance / 100.0 * 255.0).powi(2) * 3.0;
        let same = |n: u32| {
            let c = self.colour(n);
            likes.iter().any(|like| (0..3).map(|k| (c[k] - like[k]).powi(2)).sum::<f64>() <= most)
        };
        if everywhere {
            return self.slots().filter(|&n| same(n)).collect();
        }
        let (mut seen, mut picked) = (vec![false; self.triangles.len()], Vec::new());
        open.retain(|&n| !std::mem::replace(&mut seen[n as usize], true));
        while let Some(n) = open.pop() {
            if same(n) {
                picked.push(n);
                open.extend(self.beside(n).filter(|&b| !std::mem::replace(&mut seen[b as usize], true)));
            }
        }
        picked.par_sort_unstable();
        picked
    }

    /// Triangles with one beside them that faces another way by more than so many degrees.
    pub fn bent(&self, degrees: f64) -> Vec<u32> {
        let least = degrees.to_radians().cos();
        self.slots().filter(|&n| {
            let way = self.facing(n);
            self.beside(n).any(|b| (0..3).map(|k| way[k] * self.facing(b)[k]).sum::<f64>() < least)
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::edit::tests::{sheet, work};

    #[test]
    fn a_colour_is_chosen_where_it_hangs_together_or_everywhere() {
        // Grey, with two red places.
        let mut mesh = sheet(60);
        for (i, c) in (0u32..).zip(&mut mesh.corners) {
            let (x, y) = (i % 60, i / 60);
            let red = (10..20).contains(&y) && ((10..20).contains(&x) || (40..50).contains(&x));
            c[2] = if red { 200 | 30 << 8 | 30 << 16 } else { 0x0080_8080 + (x % 3) * 0x0002_0202 };
        }
        let w = work(mesh, None);
        let in_red = w.slots_at([15, 15]);
        let one = w.alike(&[in_red], 10.0, false);
        assert!((162..=242).contains(&one.len()), "{}", one.len());
        assert_eq!(w.alike(&[in_red], 10.0, true).len(), 2 * one.len());
        let grey = w.alike(&[w.slots_at([30, 30])], 10.0, false);
        assert!(grey.len() > 6000 && grey.iter().all(|n| one.binary_search(n).is_err()), "{}", grey.len());
        assert_eq!(w.alike(&[in_red], 100.0, false).len(), 59 * 59 * 2);
    }

    impl crate::edit::Work {
        /// A triangle at this corner of a sheet with 60 corners on each side.
        fn slots_at(&self, [x, y]: [u32; 2]) -> u32 {
            (y * 59 + x) * 2
        }
    }
}
