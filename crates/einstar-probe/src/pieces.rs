//! The loose pieces of a mesh, and a chosen part of it by itself.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::edit::{Work, KEEP};
use crate::finish::{length, minus};
use crate::history::Change;
use crate::mesh::Mesh;
use crate::planes::cross;

/// One loose piece, in the levelled space.
pub struct Piece {
    pub triangles: usize,
    pub area: f64,
    /// How far it reaches along the three directions.
    pub size: Vec3,
    /// A place on it.
    pub at: Vec3,
    largest: f64,
}

impl Work {
    /// All loose pieces, the one with the largest surface first.
    pub fn loose_pieces(&mut self) -> Vec<Piece> {
        let pieces = self.pieces();
        let mut all: HashMap<u32, (Piece, [Vec3; 2])> = HashMap::new();
        for n in self.slots().collect::<Vec<_>>() {
            let t = self.triangles[n as usize];
            let p = t.map(|c| self.level.apply(self.point(c)));
            let area = length(cross(minus(p[1], p[0]), minus(p[2], p[0]))) / 2.0;
            let (piece, [low, high]) = all
                .entry(pieces[t[0] as usize])
                .or_insert_with(|| (Piece { triangles: 0, area: 0.0, size: [0.0; 3], at: p[0], largest: 0.0 }, [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]]));
            (piece.triangles, piece.area) = (piece.triangles + 1, piece.area + area);
            if area > piece.largest {
                (piece.largest, piece.at) = (area, std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0));
            }
            for p in p {
                (0..3).for_each(|k| (low[k], high[k]) = (low[k].min(p[k]), high[k].max(p[k])));
            }
        }
        let mut list: Vec<(u32, Piece)> = all.into_iter().map(|(n, (piece, [low, high]))| (n, Piece { size: minus(high, low), ..piece })).collect();
        list.sort_by(|a, b| b.1.area.total_cmp(&a.1.area).then(a.0.cmp(&b.0)));
        list.into_iter().map(|p| p.1).collect()
    }

    /// Takes all away that is not chosen.
    pub fn keep(&mut self) -> Result<(), String> {
        match self.all_chosen().len() {
            0 => return Err("nothing of the mesh is chosen".into()),
            n if n == self.live => return Err("all of the mesh is chosen, so there is nothing to take away".into()),
            _ => {}
        }
        let gone = self.slots().filter(|&n| !self.chosen[n as usize]).collect();
        self.edit(Change { name: KEEP.into(), gone, ..Change::default() })
    }

    /// What is chosen, as a mesh of its own.
    pub fn chosen_mesh(&self) -> Mesh {
        let mut mesh = Mesh::default();
        let mut number: HashMap<u32, u32> = HashMap::new();
        for n in self.all_chosen() {
            let t = self.triangles[n as usize].map(|c| {
                *number.entry(c).or_insert_with(|| {
                    mesh.corners.push(self.corners[c as usize]);
                    mesh.corners.len() as u32 - 1
                })
            });
            mesh.triangles.push(t);
        }
        mesh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::tests::work;
    use crate::edit::How;
    use crate::problems::tests::ball;

    #[test]
    fn pieces_are_listed_kept_and_taken_out() {
        let mut mesh = Mesh::default();
        ball(&mut mesh, [100.0, 100.0, 100.0], 3.0, 4);
        ball(&mut mesh, [140.0, 100.0, 100.0], 10.0, 8);
        let mut w = work(mesh, None);
        let all = w.loose_pieces();
        assert_eq!(all.iter().map(|p| p.triangles).collect::<Vec<_>>(), [768, 192]);
        assert!((all[0].size[0] - 20.0).abs() < 0.5 && (all[1].size[2] - 6.0).abs() < 0.3, "{:?} {:?}", all[0].size, all[1].size);
        assert!(w.keep().is_err());
        let pieces = w.pieces();
        let of = |w: &Work, n: u32| pieces[w.triangles[n as usize][0] as usize];
        let small: Vec<u32> = w.slots().filter(|&n| of(&w, n) == of(&w, 0)).collect();
        w.take(&small, How::Replace);
        let part = w.chosen_mesh();
        assert_eq!((small.len(), part.triangles.len(), part.corners.len()), (192, 192, 98));
        w.keep().unwrap();
        assert_eq!((w.live, w.loose_pieces().len()), (192, 1));
        w.go_to(0).unwrap();
        assert_eq!((w.live, w.all_chosen()), (960, small));
        let every: Vec<u32> = w.slots().collect();
        w.take(&every, How::Replace);
        assert!(w.keep().is_err());
    }
}
