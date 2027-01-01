//! Works out which way is up, however the scanner was held. It has no sensor for that, so the
//! model itself has to tell: what people scan stands on something flat.

use crate::calibration::Vec3;
use crate::volume::Corner;
use crate::mesh::{direction, position};
use crate::planes::{self, cross, normalize};
use crate::track::{dot, Pose};

/// Directions no further apart than this belong to the same flat surface: 10 degrees.
const SAME: f64 = 0.985;
/// Directions that less of the model faces than this say nothing.
const LARGE: f64 = 0.05;
/// What everything stands on counts for at least this much; see `judge`.
const CLEAR: f64 = 0.012;
/// So many corners are enough to tell.
const SAMPLES: usize = 10_000;

/// Something flat in the model that it may stand on.
#[derive(Clone, Copy, Debug)]
struct Flat {
    up: Vec3,
    /// Its middle, in grid space.
    middle: Vec3,
    /// The share of the model below it.
    below: f64,
    /// Which one is the most likely.
    weight: f64,
}

/// How much something flat of this size counts. `above` is the upper side of the picture: a
/// hint, as the scanner is held upright more often than not, but no more than that.
pub fn weight(size: f64, up: Vec3, above: Vec3) -> f64 {
    size * (1.0 + 0.5 * dot(up, above))
}

/// Axes with `up` as the third. The second leads away from whoever holds the scanner, so
/// turning it around its own axis makes no difference.
pub fn axes(up: Vec3, from: &Pose) -> [Vec3; 3] {
    let flat = |v: Vec3| -> Vec3 { std::array::from_fn(|k| v[k] - up[k] * dot(v, up)) };
    let ahead = flat(from.r.map(|row| row[2]));
    // Straight down there is no ahead; the upper side of the picture is, then.
    let ahead = normalize(if dot(ahead, ahead) > 0.04 { ahead } else { flat(from.r.map(|row| -row[1])) });
    [cross(ahead, up), ahead, up]
}

/// Heights no further apart than this belong to the same flat surface.
fn thick(spacing: f64) -> f64 {
    5.0f64.max(3.0 * spacing)
}

/// How likely the model stands on something flat that faces `up`, at the best height or at
/// about the given one. `some` are places on the model with the directions they face,
/// `above` the average upper side of the pictures.
fn judge(some: &[(Vec3, Vec3)], spacing: f64, above: Vec3, up: Vec3, at: Option<f64>) -> Flat {
    let sorted = |mut v: Vec<f64>| -> Vec<f64> {
        v.sort_by(f64::total_cmp);
        v
    };
    let (all, thick) = (some.len() as f64, thick(spacing));
    let facing = || some.iter().filter(|s| dot(s.0, up) > SAME);
    let every = sorted(some.iter().map(|s| dot(s.1, up)).collect());
    let heights = sorted(facing().map(|s| dot(s.1, up)).filter(|h| at.is_none_or(|at| (h - at).abs() < thick)).collect());
    let mut best = Flat { up, middle: [0.0; 3], below: 1.0, weight: 0.0 };
    let (mut lowest, mut end) = (0.0, 0);
    for (i, height) in heights.iter().enumerate() {
        while end < heights.len() && heights[end] < height + thick {
            end += 1;
        }
        // The lid of a box is flat too, and so are its sides, but most of it is behind them.
        // Below a desk there can be a floor.
        let below = every.partition_point(|h| *h < height - thick) as f64 / all;
        let weight = (end - i) as f64 / all * (1.3 - below);
        if below < 0.6 && weight > best.weight {
            (best.below, best.weight, lowest) = (below, weight, *height);
        }
    }
    if best.weight > 0.0 {
        let points: Vec<Vec3> = facing().map(|s| s.1).filter(|p| (lowest..lowest + thick).contains(&dot(*p, up))).collect();
        best.middle = planes::fit(&points).0;
    }
    // Things stand straight up from it: walls, screens, the sides of boxes and bottles.
    let beside = some.iter().filter(|s| dot(s.0, up).abs() < 0.1).count() as f64 / all;
    best.weight = weight(best.weight, up, above) * (0.03 + beside);
    best
}

/// `flat` as exactly as its points tell, not by the directions they face: those include what
/// only slopes a little.
fn exact(some: &[(Vec3, Vec3)], spacing: f64, flat: Flat) -> Flat {
    // 3.6 degrees.
    const ALIKE: f64 = 0.998;
    let facing: Vec<Vec3> = some.iter().filter(|s| dot(s.0, flat.up) > SAME).map(|s| s.0).collect();
    let few = |n: usize| facing.iter().step_by((facing.len() / n).max(1));
    let Some(most) = few(100).copied().max_by_key(|u| few(1000).filter(|n| dot(**n, *u) > ALIKE).count()) else { return flat };
    let (mut up, mut middle) = (most, flat.middle);
    for close in [thick(spacing), 3.0f64.max(2.0 * spacing), 2.0f64.max(1.5 * spacing), 2.0f64.max(1.5 * spacing)] {
        let near = |p: Vec3| dot([p[0] - middle[0], p[1] - middle[1], p[2] - middle[2]], up).abs() < close;
        let points: Vec<Vec3> = some.iter().filter(|s| dot(s.0, up) > ALIKE && near(s.1)).map(|s| s.1).collect();
        if points.len() < 30 {
            return flat;
        }
        let (centre, normal) = planes::fit(&points);
        let normal = if dot(normal, up) < 0.0 { normal.map(|v| -v) } else { normal };
        // A narrow strip does not tell its own tilt.
        if dot(normal, flat.up) < SAME {
            return flat;
        }
        (up, middle) = (normal, centre);
    }
    Flat { up, middle, ..flat }
}

/// The directions that large parts of the model face.
fn directions(some: &[(Vec3, Vec3)]) -> Vec<Vec3> {
    let mut left: Vec<Vec3> = some.iter().map(|s| s.0).collect();
    let mut found = Vec::new();
    while found.len() < 8 && left.len() as f64 > some.len() as f64 * LARGE {
        // The one that most others share.
        let few = |n: usize| left.iter().step_by((left.len() / n).max(1));
        let near = |u: Vec3| few(1000).filter(|n| dot(**n, u) > SAME).count();
        let Some(mut up) = few(200).copied().max_by_key(|u| near(*u)) else { break };
        for _ in 0..4 {
            let sum = left.iter().filter(|n| dot(**n, up) > SAME).fold([0.0; 3], |s, n| std::array::from_fn(|k| s[k] + n[k]));
            up = normalize(sum);
        }
        let size = left.iter().filter(|n| dot(**n, up) > SAME).count();
        if (size as f64) < some.len() as f64 * LARGE {
            break;
        }
        found.push(up);
        left.retain(|n| dot(*n, up) < 0.94);
    }
    found
}

/// Where the model should stand, from grid space, when that is clearly another place than
/// `now`, and whether that is something to stand on; `table` tells that about `now`.
/// `above` is the average upper side of the pictures and `first` is where the scan began.
pub fn better(corners: &[Corner], spacing: f64, above: Vec3, first: &Pose, now: &Pose, table: bool) -> Option<(Pose, bool)> {
    let some: Vec<(Vec3, Vec3)> = corners
        .iter()
        .step_by((corners.len() / SAMPLES).max(1))
        .map(|c| (direction(c).map(f64::from), position(c, spacing)))
        .collect();
    let best = directions(&some).into_iter().map(|up| judge(&some, spacing, above, up, None)).max_by(|a, b| a.weight.total_cmp(&b.weight))?;
    let same = dot(now.r[2], best.up) > SAME;
    // With much below it, it may be the lid of something, which must not be taken for a table.
    let stands = table || best.below < 0.25;
    if best.weight < CLEAR || same && stands == table && now.apply(best.middle)[2].abs() < thick(spacing) {
        return None;
    }
    // Two that are nearly as likely must not take turns.
    if table && best.weight < 1.5 * judge(&some, spacing, above, now.r[2], Some(-now.t[2])).weight {
        return None;
    }
    let best = exact(&some, spacing, best);
    // It keeps facing the way it does, unless that has to change.
    let r = if same { now.r } else { axes(best.up, first) };
    // What was in the middle stays there.
    let middle = now.inverse().t;
    Some((Pose { r, t: [-dot(r[0], middle), -dot(r[1], middle), -dot(r[2], best.middle)] }, stands))
}

/// Where the large flat parts of `some`, directions and places, would lie at height 0; the most
/// likely thing to stand on first.
pub fn flats(some: &[(Vec3, Vec3)], spacing: f64) -> Vec<Pose> {
    let some: Vec<(Vec3, Vec3)> = some.iter().step_by((some.len() / SAMPLES).max(1)).copied().collect();
    let mut found: Vec<Flat> = directions(&some).into_iter().map(|up| judge(&some, spacing, [0.0; 3], up, None)).filter(|f| f.weight > 0.0).collect();
    found.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    found.into_iter().map(|f| {
        let f = exact(&some, spacing, f);
        Pose { r: axes(f.up, &Pose::default()), t: [0.0, 0.0, -dot(f.up, f.middle)] }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::rotation;
    use crate::scan::tests::{photograph, place, start};

    /// The scanner at the same spot, turned around its own axis.
    fn rolled(at: &Pose, degrees: f64) -> Pose {
        Pose { r: crate::calibration::matmul(&at.r, &rotation([0.0, 0.0, f64::to_radians(degrees)])), t: at.t }
    }

    #[test]
    fn stands_the_same_however_the_scanner_is_held() {
        let mut fronts = Vec::new();
        for roll in [0.0, 90.0, 180.0, -60.0] {
            let Some(mut scan) = start() else { return };
            let first = rolled(&place(0.0), roll);
            let mut from = Pose::default();
            for i in 0..12 {
                let at = rolled(&place(f64::from(i) * 3.0), roll);
                let step = scan.add(i, &photograph(&at, true, i), None).unwrap();
                assert!(step.problem.is_none(), "{roll}: {step:?}");
                if i == 0 {
                    from = step.pose.after(&first.inverse());
                }
            }
            // Even when the first picture was misleading.
            for wrong in [false, true] {
                if wrong {
                    scan.level = Pose { r: rotation([1.2, 0.3, 0.0]), t: [5.0, -80.0, 30.0] };
                }
                let corners = scan.corners().unwrap();
                if let Some(better) = scan.upright(&corners) {
                    (scan.level, scan.table) = better;
                }
                let level = scan.level.after(&from);
                // The table is at y = 0 and y points down.
                let heights = [[-90.0, 0.0, 0.0], [60.0, 0.0, 60.0], [-30.0, -50.0, 0.0]].map(|p| level.apply(p)[2]);
                println!("roll {roll}, wrong {wrong}: heights {heights:.2?}, up {:.3?}", level.r[2]);
                assert!(scan.table && heights[0].abs() < 1.0 && heights[1].abs() < 1.0 && (heights[2] - 50.0).abs() < 1.0, "{heights:?}");
                fronts.push(level.r[1]);
            }
        }
        assert!(fronts.iter().all(|f| dot(*f, fronts[0]) > 0.99), "{fronts:?}");
    }

    /// Corners all over a rectangle from `at` along `a` and `b`, facing `n`; spacing 1 mm.
    fn sheet(at: Vec3, a: Vec3, b: Vec3, n: [f64; 3]) -> Vec<Corner> {
        let pack = |v: f64| (v * crate::volume::PARTS as f64) as u32;
        let l1: f64 = n.iter().map(|v| v.abs()).sum();
        let (mut x, mut y) = (n[0] / l1, n[1] / l1);
        if n[2] < 0.0 {
            (x, y) = ((1.0 - y.abs()).copysign(x), (1.0 - x.abs()).copysign(y));
        }
        let turned = [x, y].map(|v| ((v + 1.0) / 2.0 * 255.0).round() as u32);
        let long = |v: Vec3| dot(v, v).sqrt() as usize;
        let mut corners = Vec::new();
        for i in 0..long(a) {
            for j in 0..long(b) {
                let p: Vec3 = std::array::from_fn(|k| at[k] + a[k] * i as f64 / long(a) as f64 + b[k] * j as f64 / long(b) as f64);
                corners.push([pack(p[0]) | pack(p[1]) << 16, pack(p[2]) | turned[0] << 16 | turned[1] << 24, 0, 0]);
            }
        }
        corners
    }

    /// Three sides of a box, 40 mm high, whose lid is tilted by `tilt`.
    fn sides(tilt: f64) -> Vec<Corner> {
        let mut corners = sheet([20.0, 55.0, 90.0], [100.0, 0.0, 0.0], [0.0, 60.0 * tilt.cos(), 60.0 * tilt.sin()], [0.0, -tilt.sin(), tilt.cos()]);
        corners.extend(sheet([20.0, 55.0, 50.0], [100.0, 0.0, 0.0], [0.0, 0.0, 40.0], [0.0, -1.0, 0.0]));
        corners.extend(sheet([20.0, 115.0, 50.0], [100.0, 0.0, 0.0], [0.0, 0.0, 40.0], [0.0, 1.0, 0.0]));
        corners
    }

    #[test]
    fn a_box_stands_on_the_table_and_not_on_its_lid() {
        let first = Pose::default();
        for tilt in [0.0, 0.35] {
            // No strip of the table is as large as the lid or the front.
            let mut corners = sides(tilt);
            for y in [20.0, 115.0] {
                corners.extend(sheet([20.0, y, 50.0], [100.0, 0.0, 0.0], [0.0, 35.0, 0.0], [0.0, 0.0, 1.0]));
            }
            // The first picture took the front for the table, or the lid.
            for (up, height) in [([0.0, -1.0, 0.0], -55.0), ([0.0, -tilt.sin(), tilt.cos()], 90.0 * tilt.cos() - 55.0 * tilt.sin())] {
                let now = Pose { r: axes(up, &first), t: [0.0, 0.0, -height] };
                let (level, table) = better(&corners, 1.0, [0.0; 3], &first, &now, true).expect("another place");
                assert!(table && level.r[2][2] > 0.99 && level.apply([50.0, 30.0, 50.0])[2].abs() < 1.0, "{tilt}: {level:?}");
                assert!(better(&corners, 1.0, [0.0; 3], &first, &level, true).is_none(), "{tilt}: changes again");
            }
        }
    }

    #[test]
    fn without_a_table_nothing_is_taken_for_one() {
        let now = Pose::default();
        assert!(better(&[], 1.0, [0.0; 3], &now, &now, false).is_none());
        let found = better(&sides(0.0), 1.0, [0.0; 3], &now, &now, false);
        assert!(found.is_none_or(|(_, table)| !table), "{found:?}");
    }

    #[test]
    fn slopes_do_not_tilt_the_table() {
        // A gentle slope, more than half as large as the table.
        let mut corners = sheet([20.0, 20.0, 50.0], [100.0, 0.0, 0.0], [0.0, 80.0, 0.0], [0.0, 0.0, 1.0]);
        let tilt: f64 = 0.12;
        corners.extend(sheet([20.0, 100.0, 50.0], [100.0, 0.0, 0.0], [0.0, 50.0 * tilt.cos(), 50.0 * tilt.sin()], [0.0, -tilt.sin(), tilt.cos()]));
        corners.extend(sheet([20.0, 180.0, 60.0], [100.0, 0.0, 0.0], [0.0, 0.0, 40.0], [0.0, 1.0, 0.0]));
        let first = Pose::default();
        let now = Pose { r: axes([1.0, 0.0, 0.0], &first), t: [0.0; 3] };
        let (level, _) = better(&corners, 1.0, [0.0; 3], &first, &now, false).expect("another place");
        assert!(level.r[2][2] > 0.9998, "{level:?}");
    }

    #[test]
    fn a_large_table_counts_for_more_than_a_wall_though_upside_down() {
        // A quarter wall and half table; the pictures' upper side points down.
        assert!(weight(0.5, [0.0, 0.0, 1.0], [0.0, 0.5, -0.4]) > weight(0.2, [0.0, 1.0, 0.0], [0.0, 0.4, -0.4]));
    }
}
