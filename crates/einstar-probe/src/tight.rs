//! The watertight type of a mesh: a new closed surface that lies on the scanned one and goes
//! smoothly across what was not scanned, without running through itself.

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::closed::{closed, without_loose, LOOSE};
use crate::dfm::{looks, usual_step};
use crate::fewer::Shape;
use crate::finish::{length, minus};
use crate::make::Tree;
use crate::planes::cross;
use crate::refine::STOPPED;
use crate::solid::solid;
use crate::volume::{GRID, PARTS};

/// The new surface holds the scanned one when no more than this share of it is further away than
/// half a step. A sheet seen from one side has no inside, for one.
const LOST: f64 = 0.01;
/// Where the new surface could only be coarser than so many times the distance between points, it
/// would lose detail, as on something large.
const COARSE: f64 = 2.0;
/// So many places are looked at for that.
const PLACES: usize = 200_000;

/// A watertight mesh of this one. Small loose pieces are left out; also returns how many of those
/// were more than crumbs, the share of the surface all of them had, and what someone should know,
/// as when it had to be closed with flat covers instead. `go` can stop it.
pub fn tight(mut shape: Shape, spacing: f64, go: &mut (dyn FnMut(f64) -> Result<(), String> + Send)) -> Result<(Shape, usize, f64, Option<String>), String> {
    go(0.0)?;
    let before = shape.clone();
    let (pieces, share) = without_loose(&mut shape);
    let (points, triangles) = (&shape.points, &shape.triangles);
    let area: f64 = triangles.par_iter().map(|t| { let p = t.map(|c| points[c as usize]); length(cross(minus(p[1], p[0]), minus(p[2], p[0]))) / 2.0 }).sum();
    let step = usual_step(area, spacing);
    let large = step > COARSE * spacing;
    let new = if large { None } else { new(&shape, spacing, step, &mut |share| go(0.9 * share).is_ok())? };
    let told = told(new.is_some(), step, spacing);
    match new {
        Some(new) => Ok((new, pieces, share, told)),
        None => closed(before, &mut |share| go(0.9 + 0.1 * share)).map(|(shape, pieces, share)| (shape, pieces, share, told)),
    }
}

/// What someone should know about the way it was closed.
fn told(smooth: bool, step: f64, spacing: f64) -> Option<String> {
    let flat = "The holes were closed with flat covers, which may run through the surface.";
    match smooth {
        false if step > COARSE * spacing => Some(format!("{flat} Smooth covers would cost detail on something this large: the points of the mesh would be {step:.1} mm apart instead of {spacing}.")),
        false => Some(format!("{flat} That is done where a smooth cover does not work out, as when one side was hardly scanned.")),
        true if step > 1.01 * usual_step(0.0, spacing) => Some(format!("This is large, so the points of the mesh are about {step:.1} mm apart instead of {spacing}. Small detail may be lost.")),
        true => None,
    }
}

/// None when it would not hold what was scanned.
fn new(shape: &Shape, spacing: f64, step: f64, go: &mut dyn FnMut(f64) -> bool) -> Result<Option<Shape>, String> {
    let (points, triangles) = (&shape.points, &shape.triangles);
    let at = |t: &[u32; 3]| t.map(|c| points[c as usize]);
    let made = match solid(points, triangles, step, None, Some(LOOSE), &mut |share| go(0.8 * share)) {
        Ok(made) => made.ok_or(STOPPED)?,
        // It encloses nothing.
        Err(_) => return Ok(None),
    };
    let most = ((GRID * PARTS - 1) as f64) * spacing / PARTS as f64;
    if made.points.iter().flatten().any(|v| !(0.0..=most).contains(v)) {
        return Ok(None);
    }
    let tree = Tree::new(&made.points, &made.triangles);
    let some: Vec<&[u32; 3]> = triangles.iter().step_by(triangles.len() / PLACES + 1).collect();
    let middle = |t: &[u32; 3]| -> Vec3 { let p = at(t); std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0) };
    let lost = some.par_iter().filter(|t| tree.distance(middle(t), step) > step / 2.0).count();
    if lost as f64 > LOST * some.len() as f64 {
        return Ok(None);
    }
    if !go(0.9) {
        return Err(STOPPED.into());
    }
    let looks = looks(points, triangles, &made.points, step, |c| shape.looks[c as usize]).into_iter().map(|l| l.0).collect();
    Ok(Some(Shape { points: made.points, looks, triangles: made.triangles }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;
    use crate::problems::tests::ball;

    fn of(mesh: Mesh) -> Shape {
        crate::make::shape_of(mesh, 0.5)
    }

    fn volumes(shape: &Shape) -> Vec<f64> {
        let piece = crate::closed::pieces(shape);
        let sums = crate::closed::sums(shape, &piece, |[a, b, c]| crate::track::dot(a, cross(b, c)) / 6.0);
        let mut all: Vec<f64> = sums.into_values().collect();
        all.sort_by(f64::total_cmp);
        all
    }

    #[test]
    fn what_is_open_is_closed_and_all_that_counts_stays() {
        // A ball without its top and with a hollow, another one beside it, and a crumb.
        let mut mesh = Mesh::default();
        ball(&mut mesh, [60.0; 3], 20.0, 40);
        let p = mesh.positions(0.5);
        mesh.triangles.retain(|t| t.iter().all(|&c| p[c as usize][2] < 75.0));
        let first = mesh.triangles.len();
        ball(&mut mesh, [60.0, 60.0, 50.0], 6.0, 20);
        mesh.triangles[first..].iter_mut().for_each(|t| t.swap(1, 2));
        ball(&mut mesh, [110.0, 60.0, 60.0], 10.0, 30);
        ball(&mut mesh, [110.0, 90.0, 60.0], 1.5, 10);
        let (shape, _, share, told) = tight(of(mesh), 0.5, &mut |_| Ok(())).unwrap();
        assert_eq!(told, None);
        assert!(crate::fewer::flaws(&shape.triangles) == 0 && share > 0.001 && share < 0.01, "{share}");
        let found = volumes(&shape);
        let whole = |r: f64| r.powi(3) * std::f64::consts::PI * 4.0 / 3.0;
        // The cap that was missing is 5 mm high, and the cover lies somewhere in it.
        let cap = std::f64::consts::PI * 25.0 * (20.0 - 5.0 / 3.0);
        assert!(found.len() == 3 && (found[0] + whole(6.0)).abs() < 0.03 * whole(6.0) && (found[1] - whole(10.0)).abs() < 0.02 * whole(10.0), "{found:?}");
        assert!(found[2] > whole(20.0) - 1.2 * cap && found[2] < whole(20.0), "{found:?}");
        // Most of the cover is made up.
        assert!(shape.points.iter().zip(&shape.looks).any(|(p, l)| length(minus(*p, [60.0, 60.0, 75.0])) < 3.0 && l[3] == 0.0));
    }

    #[test]
    fn a_sheet_keeps_its_surface() {
        let side = 40u32;
        let corners: Vec<Vec3> = (0..side * side).map(|i| [20.0 + f64::from(i % side), 20.0 + f64::from(i / side), 30.0 + f64::from(i % 3) * 0.1]).collect();
        let triangles: Vec<[u32; 3]> = (0..side * side).filter(|i| i % side + 1 < side && i / side + 1 < side).flat_map(|i| [[i, i + 1, i + side], [i + 1, i + side + 1, i + side]]).collect();
        let count = triangles.len();
        let sheet = Shape { looks: vec![[128.0; 4]; corners.len()], points: corners, triangles };
        let (shape, _, _, told) = tight(sheet, 0.5, &mut |_| Ok(())).unwrap();
        assert!(told.unwrap().ends_with("hardly scanned.") && shape.triangles.len() > count && crate::fewer::flaws(&shape.triangles) == 0);
    }

    #[test]
    fn something_large_keeps_its_detail() {
        // Its surface has 0.2 square metres, and no top.
        let mut mesh = Mesh::default();
        ball(&mut mesh, [200.0; 3], 130.0, 60);
        let p = mesh.positions(0.5);
        mesh.triangles.retain(|t| t.iter().all(|&c| p[c as usize][2] < 310.0));
        let all: std::collections::HashSet<[i64; 3]> = p.iter().filter(|p| p[2] < 300.0).map(|p| p.map(|v| (v * 64.0).round() as i64)).collect();
        let (shape, _, _, told) = tight(of(mesh), 0.5, &mut |_| Ok(())).unwrap();
        assert!(told.as_ref().unwrap().contains("something this large"), "{told:?}");
        // Every corner is where it was.
        let now: std::collections::HashSet<[i64; 3]> = shape.points.iter().map(|p| p.map(|v| (v * 64.0).round() as i64)).collect();
        assert!(crate::fewer::flaws(&shape.triangles) == 0 && all.is_subset(&now));
    }

    #[test]
    fn a_coarser_mesh_is_told() {
        assert_eq!(super::told(true, 0.75, 0.5), None);
        assert!(super::told(true, 0.9, 0.5).unwrap().contains("0.9 mm apart instead of 0.5"));
    }

    #[test]
    fn it_can_be_stopped() {
        let mut mesh = Mesh::default();
        ball(&mut mesh, [60.0; 3], 20.0, 40);
        assert_eq!(tight(of(mesh), 0.5, &mut |share| if share < 0.3 { Ok(()) } else { Err(STOPPED.into()) }).err().unwrap(), STOPPED);
    }
}
