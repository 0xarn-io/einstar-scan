//! Lays one thing on another by up to three shapes named as datums, in the order a drawing gives
//! them: the first is met exactly, the second as far as the first leaves it free, the third as
//! far as both do. What none of them says stays as it was.

use crate::calibration::{mul, Vec3};
use crate::finish::{length, minus};
use crate::planes::{cross, normalize};
use crate::shapes::{beside, Form, Kind};
use crate::track::{dot, Pose};

/// Two directions closer than this count as the same one, as the cosine: 30 degrees.
const ALIKE: f64 = 0.866;
/// What is still left of a direction beside the others has to be at least this.
const LEFT: f64 = 0.5;
/// Places closer together than this, in mm, tell no direction.
const APART: f64 = 1.0;
/// A datum that leans more than this from how it should stand, in degrees, was not meant so.
const LEANS: f64 = 15.0;
const ALL: [Vec3; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    /// It stands otherwise to the ones before than it should, by this many degrees.
    Leans(f64),
    /// The ones before say already all that it could.
    Nothing,
}

#[derive(Clone, Debug)]
pub struct Laid {
    pub place: Pose,
    /// For each datum how far it leans from where it should face. None for a sphere.
    pub leaning: Vec<Option<f64>>,
    /// Nothing says how it is turned about the direction of the first one, or at all.
    pub turns: bool,
    /// The directions in which a datum says where it is.
    held: Vec<Vec3>,
}

impl Laid {
    /// Whether it could still be shifted this way.
    pub fn slides(&self, way: Vec3) -> bool {
        length(beyond(way, &self.held)) > 0.1
    }

    pub fn whole(&self) -> bool {
        !self.turns && self.held.len() == 3
    }
}

fn along(p: Vec3, way: Vec3, far: f64) -> Vec3 {
    std::array::from_fn(|k| p[k] + way[k] * far)
}

/// What is left of a direction beside these, which are square to each other.
fn beyond(way: Vec3, others: &[Vec3]) -> Vec3 {
    others.iter().fold(way, |w, o| along(w, *o, -dot(w, *o)))
}

/// Turns what lies there about an axis through a place.
fn turned(place: &Pose, axis: Vec3, angle: f64, around: Vec3) -> Pose {
    let r = crate::depth::rotation(axis.map(|v| v * angle));
    let moved = mul(&r, around);
    Pose { r, t: minus(around, moved) }.after(place)
}

fn round(f: &Form) -> bool {
    matches!(f.kind, Kind::Cylinder | Kind::Cone)
}

/// Where each datum is. An axis is somewhere else at every height when it leans a little, so it
/// counts where it meets the face it stands on, or beside the first axis.
fn places(all: &[Form]) -> Vec<Vec3> {
    all.iter().enumerate().map(|(k, f)| {
        let stands = |g: &&Form| dot(g.way, f.way).abs() > LEFT;
        let on = all.iter().filter(|g| g.kind == Kind::Plane).find(stands).or_else(|| all[..k].iter().filter(|g| round(g)).find(stands));
        match on.filter(|_| round(f)) {
            Some(g) => along(f.at, f.way, dot(minus(g.at, f.at), g.way) / dot(f.way, g.way)),
            None => f.at,
        }
    }).collect()
}

/// From one to the other: as far as it is square to this direction, if there is one.
fn between(a: Vec3, b: Vec3, beside: Option<Vec3>) -> Option<Vec3> {
    Some(beyond(minus(b, a), beside.as_slice())).filter(|d| length(*d) >= APART)
}

/// A short hole tells well where it is and badly which way it goes. So what is not `sure` takes
/// its direction from what comes before it: that of one of them, or square to two. Each keeps the
/// middle of what was seen. `sure` is the give or take of each direction in degrees, None when
/// that is good enough. Fails with the first that nothing before it gives a direction.
pub fn steady(all: &mut [Form], sure: &[Option<f64>]) -> Result<(), usize> {
    for (k, give) in sure.iter().enumerate() {
        let Some(give) = give.filter(|_| all[k].kind != Kind::Sphere) else { continue };
        let mut ways: Vec<Vec3> = all[..k].iter().filter(|f| f.kind != Kind::Sphere).map(|f| f.way).collect();
        if let [a, b] = ways[..] {
            ways.extend(Some(cross(a, b)).filter(|c| length(*c) > LEFT).map(normalize));
        }
        let along = |w: &Vec3| dot(*w, all[k].way);
        let Some(way) = ways.into_iter().max_by(|a, b| along(a).abs().total_cmp(&along(b).abs())) else { return Err(k) };
        // One that surely goes another way is not meant to be parallel.
        if along(&way).abs() < (LEANS + give).to_radians().cos().max(ALIKE) {
            return Err(k);
        }
        let sign = along(&way).signum();
        all[k].way = way.map(|v| v * sign);
    }
    Ok(())
}

/// Lays the shapes `from` on the shapes `to`, one on the other. `start` is how it lies now.
/// Fails with which of them does not fit, and why.
pub fn lay(from: &[Form], to: &[Form], start: &Pose) -> Result<Laid, (usize, Why)> {
    let (here, there) = (places(from), places(to));
    let mut place = *start;
    // The first direction, about which the second one turns it.
    let (mut first, mut turns) = (None::<Vec3>, true);
    let mut held: Vec<Vec3> = Vec::new();
    let mut says = vec![false; from.len()];
    for k in 0..from.len() {
        let mut ways: Vec<(Vec3, Vec3)> = Vec::new();
        if from[k].kind != Kind::Sphere {
            ways.push((mul(&place.r, from[k].way), to[k].way));
        }
        if from[k].kind != Kind::Plane {
            for j in (0..k).filter(|j| from[*j].kind != Kind::Plane) {
                let (a, b) = (between(place.apply(here[j]), place.apply(here[k]), first), between(there[j], there[k], first));
                ways.extend(a.zip(b).map(|(a, b)| (normalize(a), normalize(b))));
            }
        }
        let pivot = place.apply(here[0]);
        for (a, b) in ways {
            if !turns {
                break;
            }
            let Some(up) = first else {
                place = crate::placing::bring(a, b, pivot).after(&place);
                (first, says[k]) = (Some(b), true);
                // Another way of this datum would have to be looked at from there.
                break;
            };
            let goal = beyond(b, &[up]);
            if length(goal) < LEFT {
                continue;
            }
            let now = beyond(a, &[up]);
            if length(now) < LEFT {
                return Err((k, Why::Leans(dot(a, b).clamp(-1.0, 1.0).acos().to_degrees())));
            }
            place = turned(&place, up, dot(up, cross(now, goal)).atan2(dot(now, goal)), pivot);
            (turns, says[k]) = (false, true);
        }
    }
    for k in 0..from.len() {
        let ways = match from[k].kind {
            Kind::Plane => vec![to[k].way],
            Kind::Sphere => ALL.to_vec(),
            _ => beside(to[k].way).to_vec(),
        };
        for way in ways {
            let way = beyond(way, &held);
            if length(way) < LEFT {
                continue;
            }
            let way = normalize(way);
            place.t = along(place.t, way, dot(way, minus(there[k], place.apply(here[k]))));
            held.push(way);
            says[k] = true;
        }
    }
    let leaning: Vec<Option<f64>> = from.iter().zip(to).map(|(f, t)| {
        let way = mul(&place.r, f.way);
        (f.kind != Kind::Sphere).then(|| length(cross(way, t.way)).atan2(dot(way, t.way)).to_degrees())
    }).collect();
    if let Some(k) = (0..from.len()).find(|k| leaning[*k].is_some_and(|d| d > LEANS)) {
        return Err((k, Why::Leans(leaning[k].unwrap_or(0.0))));
    }
    match says.iter().position(|s| !s) {
        Some(k) => Err((k, Why::Nothing)),
        None => Ok(Laid { place: place.cleaned(), leaning, turns, held }),
    }
}

/// The direction of an axis nearest to this one, without those that are taken.
fn nearest(way: Vec3, taken: &[usize]) -> (usize, Vec3) {
    let k = (0..3).filter(|k| !taken.contains(k)).max_by(|a, b| way[*a].abs().total_cmp(&way[*b].abs())).unwrap_or(0);
    (k, ALL[k].map(|v| v * if way[k] < 0.0 { -1.0 } else { 1.0 }))
}

/// Where shapes of a scan belong when it is lined up by them: faces through the zero point and
/// square to an axis, holes, posts and balls on the zero point or beside it along an axis.
/// `asks` says for each which way a face is to look or an axis is to go; without that, the
/// nearest as it lies now. A post that goes the same way as one before it says with its
/// distance from that which way the line between them goes.
pub fn goals(from: &[Form], asks: &[Option<Vec3>], now: &Pose) -> Vec<Form> {
    let here = places(from);
    let mut now = *now;
    let mut taken: Vec<usize> = Vec::new();
    let mut to: Vec<Form> = Vec::new();
    let axis = |way: Vec3| nearest(way, &[]).0;
    for (k, f) in from.iter().enumerate() {
        let way = mul(&now.r, f.way);
        let mut line_up = asks[k].is_none();
        let mut goal = Form { at: [0.0; 3], ..*f };
        let same = (0..k).find(|j| f.kind != Kind::Sphere && from[*j].kind != Kind::Sphere && dot(f.way, from[*j].way).abs() > ALIKE);
        match same {
            Some(j) => {
                let sign = if dot(f.way, from[j].way) < 0.0 { -1.0 } else { 1.0 };
                goal.way = to[j].way.map(|v| v * sign);
                // A face can be asked to look the other way, and then it does not fit.
                goal.way = asks[k].filter(|_| f.kind == Kind::Plane).unwrap_or(goal.way);
            }
            None if f.kind != Kind::Sphere => {
                goal.way = asks[k].unwrap_or_else(|| nearest(way, &taken).1);
                if f.kind != Kind::Plane {
                    // An axis has no beginning. A face on it that is to look somewhere says more
                    // than how it lies now.
                    let says = from.iter().zip(asks).skip(k + 1).filter(|(g, _)| g.kind == Kind::Plane).find_map(|(g, ask)| Some(dot(g.way, f.way) * dot((*ask)?, goal.way)).filter(|v| v.abs() > LEFT));
                    if says.unwrap_or_else(|| dot(way, goal.way)) < 0.0 {
                        goal.way = goal.way.map(|v| -v);
                    }
                }
                taken.push(axis(goal.way));
            }
            None => {}
        }
        let up = taken.first().map(|k| ALL[*k]);
        let before = (0..k).find(|j| from[*j].kind != Kind::Plane).filter(|_| f.kind != Kind::Plane && taken.len() < 2 && (same.is_some() || f.kind == Kind::Sphere));
        if let Some((j, line)) = before.and_then(|j| Some((j, between(now.apply(here[j]), now.apply(here[k]), up)?))) {
            // Along the axis both have, a hole says nothing about the turn.
            let ask = asks[k].filter(|a| up.is_none_or(|u| dot(*a, u).abs() < LEFT));
            if asks[k].is_none() || ask.is_some() {
                let goes = ask.unwrap_or_else(|| nearest(line, &taken).1);
                goal.at = along(to[j].at, goes, length(line));
                taken.push(axis(goes));
                line_up = true;
            }
        }
        // It was to go another way than the one before, and there is nothing that could make it.
        if let Some(ask) = asks[k].filter(|a| !line_up && round(f) && same.is_some() && dot(*a, goal.way).abs() < LEFT) {
            goal.way = ask;
        }
        to.push(goal);
        // What comes next is looked at as it lies then.
        if let Ok(laid) = lay(&from[..=k], &to, &now) {
            now = laid.place;
        }
    }
    to
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(kind: Kind, at: Vec3, way: Vec3) -> Form {
        Form { kind, at, way: if kind == Kind::Sphere { way } else { normalize(way) }, radius: 4.0, slope: 0.0, hollow: false }
    }

    /// A block with its corner at 0: bottom, front, left side, two holes straight up, a shaft
    /// along x, and two balls.
    fn block() -> [Form; 8] {
        [
            form(Kind::Plane, [30.0, 20.0, 0.0], [0.0, 0.0, -1.0]), form(Kind::Plane, [30.0, 0.0, 9.0], [0.0, -1.0, 0.0]), form(Kind::Plane, [0.0, 20.0, 9.0], [-1.0, 0.0, 0.0]),
            form(Kind::Cylinder, [10.0, 10.0, 7.0], [0.0, 0.0, 1.0]), form(Kind::Cylinder, [50.0, 10.0, 12.0], [0.0, 0.0, 1.0]), form(Kind::Cylinder, [70.0, 20.0, 9.0], [1.0, 0.0, 0.0]),
            form(Kind::Sphere, [10.0, 10.0, 30.0], [0.0; 3]), form(Kind::Sphere, [10.0, 35.0, 30.0], [0.0; 3]),
        ]
    }

    /// How a scan of it may lie.
    fn lying() -> Pose {
        Pose { r: crate::depth::rotation([0.2, -0.15, 0.4]), t: [130.0, -45.0, 300.0] }
    }

    fn near(a: Vec3, b: Vec3, by: f64) {
        assert!(length(minus(a, b)) <= by, "{a:?} is not {b:?}");
    }

    /// The block brought back by these of its shapes, and where its corner is then.
    fn lined(which: &[usize], asks: &[Option<Vec3>]) -> (Result<Laid, (usize, Why)>, impl Fn(Vec3) -> Vec3 + use<>) {
        let (all, lies) = (block(), lying());
        let from: Vec<Form> = which.iter().map(|k| all[*k].moved_by(&lies)).collect();
        let laid = lay(&from, &goals(&from, asks, &Pose::default()), &Pose::default());
        let place = laid.as_ref().map_or(Pose::default(), |l| l.place).after(&lies);
        (laid, move |p| place.apply(p))
    }

    #[test]
    fn three_faces_set_all_of_it() {
        let (laid, at) = lined(&[0, 1, 2], &[None; 3]);
        let laid = laid.unwrap();
        assert!(laid.whole() && laid.leaning.iter().all(|l| l.unwrap() < 1e-6));
        for p in [[0.0; 3], [60.0, 0.0, 0.0], [60.0, 40.0, 18.0]] {
            near(at(p), p, 1e-9);
        }
        // Standing on its left side, with the front to the right.
        let (_, at) = lined(&[2, 1, 0], &[Some([0.0, 0.0, -1.0]), Some([1.0, 0.0, 0.0]), None]);
        near(at([60.0, 0.0, 0.0]), [0.0, 0.0, 60.0], 1e-9);
        near(at([0.0, 40.0, 0.0]), [-40.0, 0.0, 0.0], 1e-9);
    }

    #[test]
    fn a_face_and_two_holes_set_all_of_it() {
        let (laid, at) = lined(&[0, 3, 4], &[None; 3]);
        assert!(laid.unwrap().whole());
        near(at([10.0, 10.0, 0.0]), [0.0; 3], 1e-9);
        near(at([50.0, 10.0, 18.0]), [40.0, 0.0, 18.0], 1e-9);
        // The line between them along y instead, and the other way round.
        let (_, at) = lined(&[0, 3, 4], &[None, None, Some([0.0, -1.0, 0.0])]);
        near(at([50.0, 10.0, 18.0]), [0.0, -40.0, 18.0], 1e-9);
        // The holes alone leave open how high it is.
        let (laid, at) = lined(&[3, 4], &[None; 2]);
        let laid = laid.unwrap();
        assert!(!laid.turns && !laid.whole() && laid.slides([0.0, 0.0, 1.0]) && !laid.slides([1.0, 0.0, 0.0]) && !laid.slides([0.0, 1.0, 0.0]));
        let (a, b) = (at([10.0, 10.0, 3.0]), at([50.0, 10.0, 3.0]));
        assert!(a[0].hypot(a[1]) < 1e-9 && (b[0] - 40.0).abs() < 1e-9 && b[1].abs() < 1e-9 && (a[2] - b[2]).abs() < 1e-9 && a[2].abs() > 100.0);
    }

    #[test]
    fn axes_and_balls_do_too() {
        // The bottom, and a shaft along x: nothing says where along it.
        let (laid, at) = lined(&[0, 5], &[None; 2]);
        let laid = laid.unwrap();
        assert!(!laid.turns && laid.slides([1.0, 0.0, 0.0]) && !laid.slides([0.0, 1.0, 0.0]) && !laid.slides([0.0, 0.0, 1.0]));
        let p = at([0.0, 20.0, 0.0]);
        assert!(p[1].abs() < 1e-9 && p[2].abs() < 1e-9);
        // An axis first: how it lies now says which end is up, unless a face is to look somewhere.
        for (ask, up) in [(None, 1.0), (Some([0.0, 0.0, 1.0]), -1.0)] {
            let (laid, at) = lined(&[3, 0, 4], &[Some([0.0, 0.0, 1.0]), ask, Some([1.0, 0.0, 0.0])]);
            assert!(laid.unwrap().whole());
            near(at([10.0, 10.0, 18.0]), [0.0, 0.0, 18.0 * up], 1e-9);
            near(at([50.0, 10.0, 0.0]), [40.0, 0.0, 0.0], 1e-9);
        }
        // The bottom and two balls over it.
        let (laid, at) = lined(&[0, 6, 7], &[None; 3]);
        assert!(laid.unwrap().whole());
        near(at([10.0, 10.0, 0.0]), [0.0; 3], 1e-9);
        near(at([10.0, 35.0, 0.0]), [0.0, 25.0, 0.0], 1e-9);
        // Two balls alone, and it can still roll about the line between them.
        let (laid, at) = lined(&[6, 7], &[None; 2]);
        assert!(laid.unwrap().turns);
        near(at([10.0, 10.0, 30.0]), [0.0; 3], 1e-9);
        near(at([10.0, 35.0, 30.0]), [0.0, 25.0, 0.0], 1e-9);
    }

    #[test]
    fn what_is_left_open_stays() {
        let (laid, at) = lined(&[0], &[None]);
        let laid = laid.unwrap();
        assert!(laid.turns && laid.slides([1.0, 0.0, 0.0]) && laid.slides([0.0, 1.0, 0.0]) && !laid.slides([0.0, 0.0, 1.0]));
        // The middle of that face keeps its place from above.
        let (is, was) = (at([30.0, 20.0, 0.0]), lying().apply([30.0, 20.0, 0.0]));
        near(is, [was[0], was[1], 0.0], 1e-9);
    }

    #[test]
    fn the_first_comes_before_the_second() {
        let lies = lying();
        let mut all = block();
        // A front that leans by 2 degrees, and a hole that leans by 1.
        all[1].way = normalize([0.0, -1.0, 2f64.to_radians().tan()]);
        all[3].way = normalize([1f64.to_radians().tan(), 0.0, 1.0]);
        let from: Vec<Form> = [0, 1, 3].map(|k| all[k].moved_by(&lies)).to_vec();
        let laid = lay(&from, &goals(&from, &[None; 3], &Pose::default()), &Pose::default()).unwrap();
        assert!(laid.leaning[0].unwrap() < 1e-6 && (laid.leaning[1].unwrap() - 2.0).abs() < 1e-6 && (laid.leaning[2].unwrap() - 1.0).abs() < 1e-6);
        let at = laid.place.after(&lies);
        near(mul(&at.r, [0.0, 0.0, 1.0]), [0.0, 0.0, 1.0], 1e-9);
        // The hole counts where it meets the bottom, not at the middle of what was seen of it.
        let meets = at.apply([10.0 - 7.0 * 1f64.to_radians().tan(), 0.0, 0.0]);
        near(meets, [0.0; 3], 1e-9);
    }

    #[test]
    fn a_short_hole_counts_with_its_place_alone() {
        let lies = lying();
        let mut all = block();
        // The fit of both holes leans by 9 degrees, each another way, about the middle of what was seen.
        let lean = 9f64.to_radians().tan();
        (all[3].way, all[4].way) = (normalize([lean, 0.0, 1.0]), normalize([0.0, lean, -1.0]));
        let moved = |all: &[Form; 8], which: &[usize]| which.iter().map(|k| all[*k].moved_by(&lies)).collect::<Vec<Form>>();
        let unsure = Some(4.0);
        let mut from = moved(&all, &[0, 3, 4]);
        steady(&mut from, &[None, unsure, unsure]).unwrap();
        let laid = lay(&from, &goals(&from, &[None; 3], &Pose::default()), &Pose::default()).unwrap();
        assert!(laid.whole());
        let at = laid.place.after(&lies);
        near(at.apply([10.0, 10.0, 0.0]), [0.0; 3], 1e-9);
        near(at.apply([50.0, 10.0, 18.0]), [40.0, 0.0, 18.0], 1e-9);
        // Square to two faces is a direction, too.
        all[5].way = normalize([1.0, lean, 0.0]);
        let mut from = moved(&all, &[0, 1, 5]);
        steady(&mut from, &[None, None, unsure]).unwrap();
        near(from[2].way, mul(&lies.r, [1.0, 0.0, 0.0]), 1e-9);
        // Nothing before it gives this one a direction: it is the first, beside a ball, or goes another way.
        for (which, sure, k) in [(vec![3, 0], vec![unsure, None], 0), (vec![6, 3], vec![None, unsure], 1), (vec![0, 5], vec![None, unsure], 1)] {
            assert_eq!(steady(&mut moved(&all, &which), &sure), Err(k), "{which:?}");
        }
        // A hole drilled at 25 degrees is no fault of the fit.
        all[3].way = normalize([25f64.to_radians().tan(), 0.0, 1.0]);
        assert_eq!(steady(&mut moved(&all, &[0, 3]), &[None, unsure]), Err(1));
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        let says = |which: &[usize], asks: &[Option<Vec3>]| lined(which, asks).0.unwrap_err();
        // A third hole beside two, and a shaft along x after the left side and the bottom.
        assert_eq!(says(&[0, 3, 4, 3], &[None; 4]), (3, Why::Nothing));
        assert_eq!(says(&[0, 0], &[None; 2]), (1, Why::Nothing));
        // The front cannot be the bottom, too, nor the bottom look up once it looks down.
        assert!(matches!(says(&[0, 1], &[None, Some([0.0, 0.0, -1.0])]), (1, Why::Nothing | Why::Leans(_))));
        assert!(matches!(says(&[0, 0], &[Some([0.0, 0.0, -1.0]), Some([0.0, 0.0, 1.0])]), (1, Why::Leans(d)) if d > 179.0));
        // Two faces that are 60 degrees apart are not square to each other.
        let from = [form(Kind::Plane, [0.0; 3], [0.0, 0.0, -1.0]), form(Kind::Plane, [5.0; 3], [0.0, -(60f64.to_radians().sin()), -0.5])];
        assert!(matches!(lay(&from, &goals(&from, &[None; 2], &Pose::default()), &Pose::default()), Err((1, Why::Leans(d))) if (d - 30.0).abs() < 1e-6));
    }

    #[test]
    fn a_design_is_laid_by_its_own_shapes() {
        // The scan of it has its second hole 0.3 mm too far along x and its front 0.2 mm out.
        let (design, lies) = (block(), lying());
        let mut scan = design;
        scan[4].at[0] += 0.3;
        scan[1].at[1] -= 0.2;
        let scan = scan.map(|f| f.moved_by(&lies));
        // First nearly right, as it was fitted.
        let rough = Pose { r: crate::depth::rotation([0.01, 0.0, 0.01]), t: [0.4, -0.3, 0.2] }.after(&lies);
        let part = |which: &[usize], all: &[Form; 8]| which.iter().map(|k| all[*k]).collect::<Vec<_>>();
        let laid = lay(&part(&[0, 3, 4], &design), &part(&[0, 3, 4], &scan), &rough).unwrap();
        assert!(laid.whole());
        // The bottom and the first hole lie exactly on each other; the second is off alone.
        near(laid.place.apply([10.0, 10.0, 0.0]), lies.apply([10.0, 10.0, 0.0]), 1e-9);
        near(laid.place.apply([50.0, 10.0, 0.0]), lies.apply([50.0, 10.0, 0.0]), 1e-9);
        let laid = lay(&part(&[0, 1], &design), &part(&[0, 1], &scan), &rough).unwrap();
        let p = lies.inverse().after(&laid.place).apply([30.0, 0.0, 0.0]);
        assert!((p[1] + 0.2).abs() < 1e-9 && p[2].abs() < 1e-9 && !laid.whole() && laid.slides(mul(&lies.r, [1.0, 0.0, 0.0])));
    }
}
