//! The watertight type of a mesh: a new closed surface that lies on the scanned one and goes
//! smoothly across what was not scanned, without running through itself.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use crate::calibration::Vec3;
use crate::closed::{closed, without_loose, LOOSE};
use crate::dfm::{foot_of, looks, usual_step, Foot};
use crate::fewer::Shape;
use crate::finer::finer;
use crate::finish::{length, minus, Cut};
use crate::make::Tree;
use crate::planes::cross;
use crate::refine::STOPPED;
use crate::slim::crossed;
use crate::solid::solid;
use crate::track::Pose;
use crate::volume::{GRID, PARTS};

/// When more than this share of the scanned surface is not on the new one, that is told.
const LOST: f64 = 0.01;
/// So many places are looked at for that.
const PLACES: usize = 200_000;
/// Something large is made coarser first, and then gets the detail back where it was scanned. So
/// often edges are divided for that, until they are so many times as long as the distance between
/// points.
const DIVIDED: usize = 4;
const LONG: f64 = 2.0;
/// So often a spot is smoothed that runs through itself.
const SMOOTHED: usize = 6;
/// Parts that are thin can be lost when the first steps are wider than so many times that.
const COARSE: f64 = 2.0;

/// How the thing stands.
#[derive(Default)]
pub struct Stand {
    /// From where its points are to the levelled space.
    pub level: Pose,
    /// The height of the table, when that was taken away.
    pub table: Option<f64>,
    pub cuts: Vec<Cut>,
}

/// A watertight mesh of this one. Small loose pieces are left out; also returns how many of those
/// were more than crumbs, the share of the surface all of them had, and what someone should know
/// about it. `go` can stop it.
pub fn tight(mut shape: Shape, spacing: f64, stand: &Stand, go: &mut (dyn FnMut(f64) -> Result<(), String> + Send)) -> Result<(Shape, usize, f64, Option<String>), String> {
    go(0.0)?;
    let before = shape.clone();
    let (pieces, share) = without_loose(&mut shape);
    if let Some((new, told)) = new(&shape, spacing, stand, &mut |share| go(0.9 * share).is_ok())? {
        return Ok((new, pieces, share, told));
    }
    // There is no inside, or no room around it.
    let (shape, pieces, share) = closed(before, &mut |share| go(0.9 + 0.1 * share))?;
    Ok((shape, pieces, share, Some("The holes were closed with flat covers, which may run through the surface: smooth ones did not work out here.".into())))
}

/// Puts corners at whole steps, as they are kept. Where the surface would run through itself by
/// that, which is rare, it is smoothed first.
fn settled(points: &mut [Vec3], triangles: &[[u32; 3]], step: f64) {
    for tried in 0..=SMOOTHED {
        points.par_iter_mut().for_each(|p| *p = p.map(|v| (v / step).round() * step));
        let bad: HashSet<u32> = if tried == SMOOTHED { HashSet::new() } else { crossed(points, triangles, step).into_iter().flat_map(|n| triangles[n as usize]).collect() };
        if bad.is_empty() {
            return;
        }
        let mut around: HashMap<u32, (Vec3, f64)> = HashMap::new();
        for t in triangles.iter().filter(|t| t.iter().any(|c| bad.contains(c))) {
            let middle: Vec3 = std::array::from_fn(|k| t.iter().map(|c| points[*c as usize][k]).sum::<f64>() / 3.0);
            for c in t.iter().filter(|c| bad.contains(c)) {
                let sum = around.entry(*c).or_default();
                *sum = (std::array::from_fn(|k| sum.0[k] + middle[k]), sum.1 + 1.0);
            }
        }
        around.into_iter().for_each(|(c, (sum, n))| points[c as usize] = sum.map(|v| v / n));
    }
}

/// How much of a surface with these looks is made up.
fn guessed(shape: &Shape) -> f64 {
    let (new, all) = shape.triangles.par_iter().map(|t| {
        let a = area(t.map(|c| shape.points[c as usize]));
        (if t.iter().all(|c| shape.looks[*c as usize][3] == 0.0) { a } else { 0.0 }, a)
    }).reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    new / all.max(1e-12)
}

/// What someone should know about it: how much is made up, how much of the scan is not on it, and
/// how coarse it was made first.
fn told(guessed: f64, lost: f64, step: f64, spacing: f64) -> Option<String> {
    let percent = |share: f64| (share * 100.0).round();
    let mut all = Vec::new();
    if guessed > 0.5 {
        all.push(format!("{} % of its surface is filled in, not scanned. Scan the other side as well.", percent(guessed)));
    } else if guessed >= 0.01 {
        all.push(format!("{} % of its surface is filled in, not scanned.", percent(guessed)));
    }
    if lost > LOST {
        all.push(format!("{} % of what was scanned did not fit a closed body and was left out.", percent(lost).max(1.0)));
    }
    if step > COARSE * spacing {
        all.push(format!("This is large: parts thinner than about {step:.1} mm may be missing."));
    }
    (!all.is_empty()).then(|| all.join(" "))
}

fn area([a, b, c]: [Vec3; 3]) -> f64 {
    length(cross(minus(b, a), minus(c, a))) / 2.0
}

/// The new surface, and what to know about it. None when nothing is inside of it or it has no
/// room.
fn new(shape: &Shape, spacing: f64, stand: &Stand, go: &mut dyn FnMut(f64) -> bool) -> Result<Option<(Shape, Option<String>)>, String> {
    let (lifted, triangles): (Vec<Vec3>, _) = (shape.points.par_iter().map(|p| stand.level.apply(*p)).collect(), &shape.triangles);
    let points = &lifted;
    let at = |t: &[u32; 3]| t.map(|c| points[c as usize]);
    let step = usual_step(triangles.par_iter().map(|t| area(at(t))).sum(), spacing);
    // Halfway down to the table, which cuts know at height 0.
    let cut = |c: u32| { let p = points[c as usize]; stand.cuts.iter().any(|c| c.hides([p[0], p[1], p[2] / 2.0])) };
    let (_, foot) = foot_of(points, triangles, Foot::Auto, stand.table, cut, spacing);
    let mut made = match solid(points, triangles, step, foot, Some(LOOSE), &mut |share| go(0.7 * share)) {
        Ok(made) => made.ok_or(STOPPED)?,
        // It encloses nothing.
        Err(_) => return Ok(None),
    };
    let scan = Tree::new(points, triangles);
    for n in 0..DIVIDED {
        if step <= 1.01 * usual_step(0.0, spacing) || !finer(&mut made.points, &mut made.triangles, &scan, triangles, points, LONG * spacing, step / 2.0, &mut |share| go(0.7 + 0.15 * (n as f64 + share) / DIVIDED as f64)).ok_or(STOPPED)? {
            break;
        }
    }
    let back = stand.level.inverse();
    let most = ((GRID * PARTS - 1) as f64) * spacing / PARTS as f64;
    if made.points.iter().flat_map(|p| back.apply(*p)).any(|v| !(0.0..=most).contains(&v)) {
        return Ok(None);
    }
    if !go(0.85) {
        return Err(STOPPED.into());
    }
    let tree = Tree::new(&made.points, &made.triangles);
    let some: Vec<&[u32; 3]> = triangles.iter().step_by(triangles.len() / PLACES + 1).collect();
    let middle = |t: &[u32; 3]| -> Vec3 { let p = at(t); std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0) };
    let lost = some.par_iter().filter(|t| tree.distance(middle(t), step) > step / 2.0).count() as f64 / some.len().max(1) as f64;
    if !go(0.9) {
        return Err(STOPPED.into());
    }
    let looks = looks(points, triangles, &made.points, step, |c| shape.looks[c as usize]).into_iter().map(|l| l.0).collect();
    made.points.par_iter_mut().for_each(|p| *p = back.apply(*p));
    settled(&mut made.points, &made.triangles, spacing / PARTS as f64);
    let shape = Shape { points: made.points, looks, triangles: made.triangles };
    let told = told(guessed(&shape), lost, step, spacing);
    Ok(Some((shape, told)))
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
        let (shape, _, share, told) = tight(of(mesh), 0.5, &Stand::default(), &mut |_| Ok(())).unwrap();
        assert!(told.unwrap().ends_with("not scanned."));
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

    /// The longest edge.
    fn longest(shape: &Shape) -> f64 {
        shape.triangles.iter().flat_map(|t| (0..3).map(|k| length(minus(shape.points[t[k] as usize], shape.points[t[(k + 1) % 3] as usize])))).fold(0.0, f64::max)
    }

    /// Closed, smooth, and not through itself anywhere.
    fn sound(shape: &Shape, most: f64) {
        assert_eq!(crate::fewer::flaws(&shape.triangles), 0);
        assert!(crossed(&shape.points, &shape.triangles, 0.5 / 32.0).is_empty());
        assert!(longest(shape) < most, "{}", longest(shape));
    }

    #[test]
    fn half_a_cylinder_comes_out_round() {
        // Its front with a little more than half of its lid, as a bottle on a table that was
        // scanned from one side.
        let (radius, high, side) = (20.0, 100u32, 70u32);
        let mut points: Vec<Vec3> = Vec::new();
        for z in 0..=high {
            for i in 0..=side {
                let a = f64::from(i) / f64::from(side) * std::f64::consts::PI;
                points.push([60.0 + radius * a.cos(), 60.0 + radius * a.sin(), 10.0 + f64::from(z)]);
            }
        }
        let row = side + 1;
        let mut triangles: Vec<[u32; 3]> = (0..high).flat_map(|z| (0..side).map(move |i| z * row + i)).flat_map(|c| [[c, c + 1, c + row + 1], [c, c + row + 1, c + row]]).collect();
        let top = points.len() as u32;
        points.push([60.0, 60.0, 10.0 + f64::from(high)]);
        triangles.extend((0..side).map(|i| [top, high * row + i, high * row + i + 1]));
        let sheet = Shape { looks: vec![[128.0, 128.0, 128.0, 40.0]; points.len()], points, triangles };
        let (shape, _, _, told) = tight(sheet, 0.5, &Stand::default(), &mut |_| Ok(())).unwrap();
        sound(&shape, 2.0);
        // Halfway up its back is as far from the middle as its front.
        let deep: Vec<f64> = shape.points.iter().filter(|p| (p[2] - 50.0).abs() < 10.0 && (p[0] - 60.0).abs() < 2.0 && p[1] < 60.0).map(|p| 60.0 - p[1]).collect();
        println!("the back is {:?} to {:?} deep; {told:?}", deep.iter().copied().fold(f64::INFINITY, f64::min), deep.iter().copied().fold(0.0, f64::max));
        assert!(!deep.is_empty() && deep.iter().all(|d| (15.0..26.0).contains(d)));
        // It stands flat where the scan ends, and what is told is right.
        assert!(shape.points.iter().filter(|p| (p[2] - 10.0).abs() < 0.01).count() > 500 && shape.points.iter().all(|p| p[2] > 9.9));
        let new = guessed(&shape);
        assert!((0.4..0.62).contains(&new) && told.unwrap().contains(&format!("{} % of its surface is filled in", (new * 100.0).round())), "{new}");
    }

    #[test]
    fn a_sheet_seen_from_one_side_gets_a_smooth_back() {
        // It stands upright, as a picture on a wall.
        let side = 60u32;
        let corners: Vec<Vec3> = (0..side * side).map(|i| [30.0 + f64::from(i % side), 50.0 + f64::from(i % 3) * 0.1, 30.0 + f64::from(i / side)]).collect();
        let triangles: Vec<[u32; 3]> = (0..side * side).filter(|i| i % side + 1 < side && i / side + 1 < side).flat_map(|i| [[i, i + 1, i + side], [i + 1, i + side + 1, i + side]]).collect();
        let sheet = Shape { looks: vec![[128.0; 4]; corners.len()], points: corners.clone(), triangles };
        let (shape, _, _, told) = tight(sheet, 0.5, &Stand::default(), &mut |_| Ok(())).unwrap();
        sound(&shape, 2.0);
        assert!(told.as_ref().unwrap().ends_with("Scan the other side as well.") && !told.as_ref().unwrap().contains("left out"), "{told:?}");
        // All of the sheet is still there, and its back is not far behind it.
        let tree = Tree::new(&shape.points, &shape.triangles);
        assert!(corners.iter().all(|c| tree.distance(*c, 2.0) < 0.75));
        let deep = shape.points.iter().map(|p| (p[1] - 50.0).abs()).fold(0.0, f64::max);
        println!("the sheet is {deep:.1} mm deep; {told:?}");
        assert!(deep > 3.0 && deep < 40.0, "{deep}");
    }

    #[test]
    fn something_large_keeps_its_detail() {
        // Ripples 3 mm wide and 0.3 mm deep on a ball with more than a tenth of a square metre, without
        // its top.
        let mut mesh = Mesh::default();
        ball(&mut mesh, [150.0; 3], 100.0, 165);
        let mut shape = of(mesh);
        shape.triangles.retain(|t| t.iter().all(|&c| shape.points[c as usize][2] < 240.0));
        let ripple = |p: Vec3| 0.15 * (p[0] * std::f64::consts::TAU / 3.0).sin();
        shape.points.iter_mut().for_each(|p| { let way = minus(*p, [150.0; 3]); let l = length(way); let far = ripple(*p); *p = std::array::from_fn(|k| p[k] + way[k] / l * far); });
        let old = shape.points.clone();
        let from = std::time::Instant::now();
        let (shape, _, _, told) = tight(shape, 0.3, &Stand::default(), &mut |_| Ok(())).unwrap();
        let tree = Tree::new(&shape.points, &shape.triangles);
        let mut off: Vec<f64> = old.par_iter().filter(|p| (p[2] - 150.0).abs() < 50.0).map(|p| tree.distance(*p, 2.0)).collect();
        off.par_sort_unstable_by(f64::total_cmp);
        let at = |share: f64| off[(off.len() as f64 * share) as usize];
        println!("{} triangles in {:.1} s, half within {:.3} mm, 95 % within {:.3}; {told:?}", shape.triangles.len(), from.elapsed().as_secs_f64(), at(0.5), at(0.95));
        assert_eq!(crate::fewer::flaws(&shape.triangles), 0);
        assert!(crossed(&shape.points, &shape.triangles, 0.3 / 32.0).is_empty());
        assert!(at(0.95) < 0.1, "{}", at(0.95));
    }

    #[test]
    fn what_there_is_to_know_is_told() {
        assert_eq!(told(0.0, 0.0, 0.75, 0.5), None);
        assert_eq!(told(0.3, 0.0, 0.75, 0.5).unwrap(), "30 % of its surface is filled in, not scanned.");
        assert!(told(0.62, 0.03, 1.4, 0.5).unwrap().contains("62 %") && told(0.0, 0.03, 0.75, 0.5).unwrap().starts_with("3 %"));
        assert!(told(0.0, 0.0, 1.4, 0.5).unwrap().contains("thinner than about 1.4 mm"));
    }

    #[test]
    fn it_can_be_stopped() {
        let mut mesh = Mesh::default();
        ball(&mut mesh, [60.0; 3], 20.0, 40);
        assert_eq!(tight(of(mesh), 0.5, &Stand::default(), &mut |share| if share < 0.3 { Ok(()) } else { Err(STOPPED.into()) }).err().unwrap(), STOPPED);
    }
}
