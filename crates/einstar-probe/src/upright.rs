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

/// Up to this height, in mm, something may still be the table.
pub const FLOOR: f64 = 2.5;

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

impl Flat {
    /// Takes it to height 0.
    fn level(&self) -> Pose {
        Pose { r: axes(self.up, &Pose::default()), t: [0.0, 0.0, -dot(self.up, self.middle)] }
    }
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

/// Whether height 0 of `level` is a table: something stands on it, next to nothing is shortly
/// below it, and it reaches beyond what stands on it. A flat side of the object itself fails one
/// of these. `some` are directions and places. What was a table before, `held`, stays one a
/// little longer, so that it does not come and go.
pub fn stands(some: &[(Vec3, Vec3)], level: &Pose, held: bool) -> bool {
    /// Further down there can be a floor, or the knees of whoever sits at the table.
    const NEAR: f64 = 100.0;
    /// Something on it shows at these heights. What is only higher up hangs on a wall.
    const FOOT: std::ops::Range<f64> = 2.0 * FLOOR..30.0;
    /// Ways to look from its middle.
    const WAYS: usize = 32;
    let more = if held { 1.5 } else { 1.0 };
    let all: Vec<(f64, Vec3)> = some.iter().map(|s| (dot(s.0, level.r[2]), level.apply(s.1))).collect();
    let on: Vec<Vec3> = all.iter().filter(|(facing, p)| p[2].abs() < FLOOR && *facing > 0.9).map(|a| a.1).collect();
    // What faces down shortly below it is the other side of a plate.
    let below = all.iter().filter(|(facing, p)| p[2] > -NEAR && (p[2] < -3.0 * FLOOR || p[2] < -1.2 * FLOOR && *facing < -0.7)).count();
    let foot = all.iter().filter(|(_, p)| FOOT.contains(&p[2])).count();
    if on.len() < 30 || (on.len() as f64) < some.len() as f64 * LARGE || below as f64 * 2.0 > on.len() as f64 * more || (foot as f64) * 250.0 * more < some.len() as f64 {
        return false;
    }
    // The sunken face of an object has its rim all around it.
    let middle = [0, 1].map(|k| {
        let mut v: Vec<f64> = on.iter().map(|p| p[k]).collect();
        *v.select_nth_unstable_by(on.len() / 2, f64::total_cmp).1
    });
    let seen = |p: &Vec3| {
        let (x, y) = (p[0] - middle[0], p[1] - middle[1]);
        ((y.atan2(x) / std::f64::consts::TAU).rem_euclid(1.0) * WAYS as f64) as usize % WAYS
    };
    let far = |p: &Vec3| (p[0] - middle[0]).hypot(p[1] - middle[1]);
    // The farthest things that stand on it, each way. One or two alone may be noise.
    let mut last = [[0.0f64; 3]; WAYS];
    for (_, p) in all.iter().filter(|(_, p)| FOOT.contains(&p[2])) {
        let last = &mut last[seen(p)];
        last[2] = last[2].max(far(p));
        last.sort_by(|a, b| b.total_cmp(a));
    }
    // Real tables have a third or more of them out there, and such a face next to none.
    on.iter().filter(|p| far(p) > last[seen(p)][2]).count() * 10 > on.len()
}

/// Where the model should stand, from grid space, when that is clearly another place than
/// `now`, and whether that is a table; `table` tells that about `now`. Only whether it is one may
/// change when it has to `stay`, as something was drawn on the model as it stands.
/// `above` is the average upper side of the pictures and `first` is where the scan began.
pub fn better(corners: &[Corner], spacing: f64, above: Vec3, first: &Pose, (now, table): (&Pose, bool), stay: bool) -> Option<(Pose, bool)> {
    let some: Vec<(Vec3, Vec3)> = corners
        .iter()
        .step_by((corners.len() / SAMPLES).max(1))
        .map(|c| (direction(c).map(f64::from), position(c, spacing)))
        .collect();
    if some.is_empty() {
        return None;
    }
    let holds = stands(&some, now, table);
    let here = || (holds != table).then_some((*now, holds));
    if stay {
        return here();
    }
    let found: Vec<Flat> = directions(&some).into_iter().map(|up| judge(&some, spacing, above, up, None)).filter(|f| f.weight > 0.0).collect();
    let most = |flats: Vec<Flat>| flats.into_iter().max_by(|a, b| a.weight.total_cmp(&b.weight));
    // A table comes before anything else that is flat.
    let tables = found.iter().map(|f| exact(&some, spacing, *f)).filter(|f| stands(&some, &f.level(), false)).collect();
    let (best, sure) = match (most(tables), most(found)) {
        (Some(table), _) => (table, true),
        (None, Some(flat)) => (exact(&some, spacing, flat), false),
        _ => return here(),
    };
    let same = dot(now.r[2], best.up) > SAME;
    if best.weight < CLEAR || holds && !sure || same && holds == sure && now.apply(best.middle)[2].abs() < thick(spacing) {
        return here();
    }
    // Two that are nearly as likely must not take turns.
    if holds == sure && best.weight < 1.5 * judge(&some, spacing, above, now.r[2], Some(-now.t[2])).weight {
        return here();
    }
    // It keeps facing the way it does, unless that has to change.
    let r = if same { now.r } else { axes(best.up, first) };
    // What was in the middle stays there.
    let middle = now.inverse().t;
    Some((Pose { r, t: [-dot(r[0], middle), -dot(r[1], middle), -dot(r[2], best.middle)] }, sure))
}

/// Where the large flat parts of `some`, directions and places, would lie at height 0; the most
/// likely thing to stand on first.
pub fn flats(some: &[(Vec3, Vec3)], spacing: f64) -> Vec<Pose> {
    let some: Vec<(Vec3, Vec3)> = some.iter().step_by((some.len() / SAMPLES).max(1)).copied().collect();
    let mut found: Vec<Flat> = directions(&some).into_iter().map(|up| judge(&some, spacing, [0.0; 3], up, None)).filter(|f| f.weight > 0.0).collect();
    found.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    found.into_iter().map(|f| {
        exact(&some, spacing, f).level()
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
                if let Some(better) = scan.upright(&corners, false) {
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
                let (level, table) = better(&corners, 1.0, [0.0; 3], &first, (&now, true), false).expect("another place");
                assert!(table && level.r[2][2] > 0.99 && level.apply([50.0, 30.0, 50.0])[2].abs() < 1.0, "{tilt}: {level:?}");
                assert!(better(&corners, 1.0, [0.0; 3], &first, (&level, true), false).is_none(), "{tilt}: changes again");
            }
        }
    }

    #[test]
    fn without_a_table_nothing_is_taken_for_one() {
        let now = Pose::default();
        assert!(better(&[], 1.0, [0.0; 3], &now, (&now, false), false).is_none());
        let found = better(&sides(0.0), 1.0, [0.0; 3], &now, (&now, false), false);
        assert!(found.is_none_or(|(_, table)| !table), "{found:?}");
    }

    /// A block that stands on height 50, its sides and its top, without what it stands on.
    fn block(at: [f64; 2], size: Vec3) -> Vec<Corner> {
        let ([x, y], [a, b, c]) = (at, size);
        let mut corners = sheet([x, y, 50.0 + c], [a, 0.0, 0.0], [0.0, b, 0.0], [0.0, 0.0, 1.0]);
        corners.extend(sheet([x, y, 50.0], [a, 0.0, 0.0], [0.0, 0.0, c], [0.0, -1.0, 0.0]));
        corners.extend(sheet([x, y + b, 50.0], [a, 0.0, 0.0], [0.0, 0.0, c], [0.0, 1.0, 0.0]));
        corners.extend(sheet([x, y, 50.0], [0.0, b, 0.0], [0.0, 0.0, c], [-1.0, 0.0, 0.0]));
        corners.extend(sheet([x + a, y, 50.0], [0.0, b, 0.0], [0.0, 0.0, c], [1.0, 0.0, 0.0]));
        corners
    }

    /// Whether the flat part at this height counts as a table after a look at all of it, when it
    /// was one before, and where the model stands then.
    fn looked_at(corners: &[Corner], height: f64, stay: bool) -> (Pose, bool) {
        let now = Pose { t: [0.0, 0.0, -height], ..Pose::default() };
        better(corners, 1.0, [0.0; 3], &Pose::default(), (&now, true), stay).unwrap_or((now, true))
    }

    #[test]
    fn a_side_of_the_object_is_no_table() {
        let floor = |low: f64, size: f64| sheet([low, low, 50.0], [size, 0.0, 0.0], [0.0, size, 0.0], [0.0, 0.0, 1.0]);
        // A small thing on a large table, which may have an edge with something far below.
        let mut desk = floor(10.0, 200.0);
        desk.extend(block([90.0, 90.0], [20.0, 20.0, 25.0]));
        assert!(looked_at(&desk, 50.0, false).1);
        desk.extend(sheet([10.0, 10.0, 20.0], [200.0, 0.0, 0.0], [0.0, 0.0, 30.0], [0.0, -1.0, 0.0]));
        assert!(looked_at(&desk, 50.0, false).1);
        // The top of a block, bare and with a knob on it.
        let mut lid = block([40.0, 40.0], [120.0, 100.0, 40.0]);
        assert!(!looked_at(&lid, 90.0, false).1);
        lid.extend(block([90.0, 80.0], [20.0, 20.0, 50.0]));
        assert!(!looked_at(&lid, 90.0, false).1);
        // A tray: nothing is below its bottom, but its rim goes all around.
        let mut tray = floor(40.0, 120.0);
        tray.extend(block([40.0, 40.0], [120.0, 120.0, 15.0]).into_iter().filter(|c| position(c, 1.0)[2] < 64.9));
        assert!(!looked_at(&tray, 50.0, false).1);
        // A sheet with nothing on it.
        assert!(!looked_at(&floor(40.0, 120.0), 50.0, false).1);
    }

    #[test]
    fn only_whether_it_is_a_table_changes_under_a_cut() {
        let mut all = sheet([10.0, 10.0, 50.0], [200.0, 0.0, 0.0], [0.0, 200.0, 0.0], [0.0, 0.0, 1.0]);
        all.extend(block([70.0, 70.0], [80.0, 80.0, 60.0]));
        // The top was taken for the table.
        for stay in [true, false] {
            let (level, table) = looked_at(&all, 110.0, stay);
            assert_eq!((level.t[2].round(), table), if stay { (-110.0, false) } else { (-50.0, true) });
        }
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
        let (level, _) = better(&corners, 1.0, [0.0; 3], &first, (&now, false), false).expect("another place");
        assert!(level.r[2][2] > 0.9998, "{level:?}");
    }

    #[test]
    fn a_large_table_counts_for_more_than_a_wall_though_upside_down() {
        // A quarter wall and half table; the pictures' upper side points down.
        assert!(weight(0.5, [0.0, 0.0, 1.0], [0.0, 0.5, -0.4]) > weight(0.2, [0.0, 1.0, 0.0], [0.0, 0.4, -0.4]));
    }
}
