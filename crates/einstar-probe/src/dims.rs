//! Dimensions as on a drawing: the distance or the angle between two fitted shapes, or the
//! size of one, each with how sure it is, and right or wrong against a tolerance.

use crate::calibration::Vec3;
use crate::finish::{length, minus};
use crate::planes::cross;
use crate::shapes::{Fitted, Kind, SCANNER};
use crate::track::dot;

/// Two shapes that lean more than this against each other, in degrees, have no one distance.
const LEANING: f64 = 5.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Distance,
    Angle,
    Diameter,
    Flatness,
    Roundness,
    Cylindricity,
}

impl What {
    pub const ALL: [What; 6] = [What::Distance, What::Angle, What::Diameter, What::Flatness, What::Roundness, What::Cylindricity];

    pub fn name(self) -> &'static str {
        ["distance", "angle", "diameter", "flatness", "roundness", "cylindricity"][self as usize]
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.name() == name)
    }

    /// Should be zero, and has one limit only.
    pub fn form(self) -> bool {
        matches!(self, What::Flatness | What::Roundness | What::Cylindricity)
    }

    pub fn unit(self) -> &'static str {
        if self == What::Angle { "degrees" } else { "mm" }
    }
}

/// What it should be, and how far it may be off: `limits` are added to it, lowest first.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Wanted {
    pub nominal: f64,
    pub limits: [f64; 2],
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict {
    Right,
    Wrong,
    /// Nearer to a limit than the scan can tell.
    Close,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        ["right", "wrong", "too close to tell"][self as usize]
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Value {
    pub value: f64,
    /// Give or take.
    pub sure: f64,
    /// From where to where it is drawn.
    pub ends: [Vec3; 2],
}

impl Value {
    pub fn against(&self, wanted: &Wanted) -> Verdict {
        let [low, high] = wanted.limits.map(|l| wanted.nominal + l);
        // Above zero inside.
        // A form is never less than nothing.
        let room = if wanted.nominal == 0.0 && low == 0.0 { high - self.value } else { (self.value - low).min(high - self.value) };
        match () {
            () if room.abs() < self.sure => Verdict::Close,
            () if room > 0.0 => Verdict::Right,
            () => Verdict::Wrong,
        }
    }
}

/// The angle between two lines, from 0 to 90 degrees.
fn between(a: Vec3, b: Vec3) -> f64 {
    length(cross(a, b)).atan2(dot(a, b).abs()).to_degrees()
}

fn along(p: Vec3, way: Vec3, far: f64) -> Vec3 {
    std::array::from_fn(|k| p[k] + way[k] * far)
}

/// How far a place on the shape can be off so far to the side of its middle, or along its axis.
fn lever(f: &Fitted, far: f64) -> f64 {
    f.sure_way.to_radians() * far
}

/// How sure the place of a shape itself is: that of an axis or a middle as its size.
fn placed(f: &Fitted) -> f64 {
    if f.form.kind == Kind::Plane { 0.0 } else { (f.sure.powi(2) - SCANNER * SCANNER).max(0.0).sqrt() / 2.0 }
}

/// How far the scanner being off by what it is can lean a shape of this size, in degrees.
fn leaning(f: &Fitted) -> f64 {
    let long = if f.form.kind == Kind::Plane { f.size[1] } else { f.size[0] };
    f.sure_way.hypot((SCANNER / long.max(1.0)).atan().to_degrees())
}

/// Measures between these shapes: one for a diameter or the angle of a cone, else two. `wanted`
/// chooses between an angle and what is missing from it to half a turn. Fails with why not.
pub fn measure(what: What, of: &[&Fitted], wanted: Option<f64>) -> Result<Value, String> {
    let no = |why: &str| Err(why.to_string());
    match (what, of) {
        (What::Diameter, [f]) => {
            if f.form.kind == Kind::Plane {
                return no("A plane has no diameter");
            }
            let side = if f.form.kind == Kind::Sphere { [1.0, 0.0, 0.0] } else { crate::shapes::beside(f.form.way)[0] };
            Ok(Value { value: 2.0 * f.form.radius, sure: f.sure, ends: [along(f.form.at, side, -f.form.radius), along(f.form.at, side, f.form.radius)] })
        }
        (What::Angle, [f]) if f.form.kind == Kind::Cone => Ok(Value { value: 2.0 * f.form.slope.abs().atan().to_degrees(), sure: 2.0 * leaning(f), ends: [f.form.at, f.form.tip().unwrap_or(f.form.at)] }),
        (What::Angle, [a, b]) => {
            if [a, b].iter().any(|f| f.form.kind == Kind::Sphere) {
                return no("A sphere has no direction to measure an angle to");
            }
            let lines = between(a.form.way, b.form.way);
            // A plane faces square to itself, an axis goes along itself.
            let angle = if (a.form.kind == Kind::Plane) == (b.form.kind == Kind::Plane) { lines } else { 90.0 - lines };
            let angle = if wanted.is_some_and(|w| w > 90.0) { 180.0 - angle } else { angle };
            Ok(Value { value: angle, sure: leaning(a).hypot(leaning(b)), ends: [a.form.at, b.form.at] })
        }
        (What::Distance, [a, b]) => distance(a, b),
        (What::Flatness | What::Roundness | What::Cylindricity, [f]) => {
            let (kinds, k): (&[Kind], usize) = match what {
                What::Flatness => (&[Kind::Plane], 0),
                What::Cylindricity => (&[Kind::Cylinder], 0),
                _ => (&[Kind::Cylinder, Kind::Cone], 1),
            };
            if !kinds.contains(&f.form.kind) {
                return Err(format!("This is the {} of a {}, and the shape is a {}", what.name(), kinds[0].name(), f.form.kind.name()));
            }
            let value = f.uneven[k].ok_or("Too little of this surface was scanned to tell its form")?;
            Ok(Value { value, sure: SCANNER, ends: [f.form.at; 2] })
        }
        (What::Flatness | What::Roundness | What::Cylindricity, _) => no("A form is of one shape"),
        (What::Angle, _) => no("An angle needs two shapes, or one cone"),
        (What::Distance, _) => no("A distance needs two shapes"),
        (What::Diameter, _) => no("A diameter is of one shape"),
    }
}

fn distance(a: &Fitted, b: &Fitted) -> Result<Value, String> {
    let (p, q) = (a.form.at, b.form.at);
    let told = |ends: [Vec3; 2], levers: f64| Ok(Value { value: length(minus(ends[1], ends[0])), sure: SCANNER.hypot(levers).hypot(placed(a)).hypot(placed(b)), ends });
    // From a place square to a plane, or to an axis.
    let to_plane = |p: Vec3, f: &Fitted| along(p, f.form.way, -dot(minus(p, f.form.at), f.form.way));
    let to_axis = |p: Vec3, f: &Fitted| along(f.form.at, f.form.way, dot(minus(p, f.form.at), f.form.way));
    let apart = |p: Vec3, q: Vec3| length(minus(p, q));
    match (a.form.kind, b.form.kind) {
        (Kind::Plane, Kind::Plane) => {
            if between(a.form.way, b.form.way) > LEANING {
                return Err("These faces are not parallel, so there is no one distance. Measure the angle".into());
            }
            // From the middle of the smaller one, which lies over the other more likely.
            let (small, large) = if a.size[0] * a.size[1] <= b.size[0] * b.size[1] { (a, b) } else { (b, a) };
            let foot = to_plane(small.form.at, large);
            told([small.form.at, foot], lever(large, apart(foot, large.form.at)))
        }
        (Kind::Sphere, Kind::Sphere) => told([p, q], 0.0),
        (Kind::Plane, _) => {
            if b.form.kind != Kind::Sphere && 90.0 - between(a.form.way, b.form.way) > LEANING {
                return Err("This axis is not parallel to the face, so there is no one distance. Measure the angle".into());
            }
            let foot = to_plane(q, a);
            told([foot, q], lever(a, apart(foot, p)))
        }
        (_, Kind::Plane) => distance(b, a),
        (Kind::Sphere, _) => {
            let foot = to_axis(p, b);
            told([p, foot], lever(b, apart(foot, q)))
        }
        (_, Kind::Sphere) => distance(b, a),
        _ => {
            if between(a.form.way, b.form.way) <= LEANING {
                // Half way between their middles, as they are never quite parallel.
                let half: Vec3 = std::array::from_fn(|k| (p[k] + q[k]) / 2.0);
                let ends = [to_axis(half, a), to_axis(half, b)];
                return told(ends, lever(a, apart(ends[0], p)).hypot(lever(b, apart(ends[1], q))));
            }
            // Where two lines that cross come nearest to each other.
            let (u, v, d) = (a.form.way, b.form.way, minus(q, p));
            let (uv, du, dv) = (dot(u, v), dot(d, u), dot(d, v));
            let under = 1.0 - uv * uv;
            let ends = [along(p, u, (du - uv * dv) / under), along(q, v, (uv * du - dv) / under)];
            told(ends, lever(a, apart(ends[0], p)).hypot(lever(b, apart(ends[1], q))))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planes::normalize;
    use crate::shapes::Form;

    fn shape(kind: Kind, at: Vec3, way: Vec3, radius: f64) -> Fitted {
        Fitted {
            form: Form { kind, at, way: normalize(way), radius, slope: if kind == Kind::Cone { 0.5 } else { 0.0 }, hollow: false },
            points: 1000, scatter: 0.05, most: 0.1, size: [40.0, 30.0], along: [1.0, 0.0, 0.0], seen: 1.0, sure: SCANNER, sure_way: 0.05, uneven: [Some(0.3), Some(0.2)],
        }
    }

    const UP: Vec3 = [0.0, 0.0, 1.0];

    #[test]
    fn distances_between_shapes() {
        let plane = |z: f64, way: Vec3| shape(Kind::Plane, [5.0, 3.0, z], way, 0.0);
        let tube = |x: f64, y: f64, way: Vec3| shape(Kind::Cylinder, [x, y, 7.0], way, 4.0);
        let ball = |at: Vec3| shape(Kind::Sphere, at, UP, 6.0);
        let (top, right) = (plane(10.0, UP), [1.0, 0.0, 0.0]);
        for (a, b, wanted) in [
            (top.clone(), plane(-15.0, [0.0, 0.0, -1.0]), 25.0),
            (top.clone(), ball([30.0, 30.0, 22.5]), 12.5),
            (top.clone(), tube(0.0, 0.0, right), 3.0),
            (tube(0.0, 0.0, UP), tube(30.0, 40.0, [0.0, 0.0, -1.0]), 50.0),
            (tube(0.0, 0.0, UP), ball([3.0, 4.0, 90.0]), 5.0),
            (ball([1.0, 2.0, 3.0]), ball([3.0, 5.0, 9.0]), 7.0),
            // Axes that cross far from each other.
            (tube(0.0, 0.0, UP), tube(50.0, 9.0, right), 9.0),
        ] {
            for of in [[&a, &b], [&b, &a]] {
                let v = measure(What::Distance, &of, None).unwrap();
                assert!((v.value - wanted).abs() < 1e-9 && v.sure >= SCANNER && v.sure < 0.5 && (length(minus(v.ends[0], v.ends[1])) - wanted).abs() < 1e-9, "{wanted} {v:?}");
            }
        }
        for b in [plane(0.0, [1.0, 0.0, 1.0]), tube(0.0, 0.0, UP)] {
            assert!(measure(What::Distance, &[&top, &b], None).unwrap_err().contains("parallel"));
        }
        assert!(measure(What::Distance, &[&top], None).is_err() && measure(What::Diameter, &[&top], None).is_err());
    }

    #[test]
    fn angles_and_sizes() {
        let (flat, steep) = (shape(Kind::Plane, [0.0; 3], UP, 0.0), shape(Kind::Plane, [0.0; 3], [1.0, 0.0, -3f64.sqrt()], 0.0));
        let axis = shape(Kind::Cylinder, [0.0; 3], [1.0, 0.0, 3f64.sqrt()], 4.0);
        let angle = |of: &[&Fitted], wanted| measure(What::Angle, of, wanted).unwrap().value;
        assert!((angle(&[&flat, &steep], None) - 30.0).abs() < 1e-9 && (angle(&[&flat, &steep], Some(150.0)) - 150.0).abs() < 1e-9);
        assert!((angle(&[&flat, &axis], None) - 60.0).abs() < 1e-9 && (angle(&[&axis, &axis], None)).abs() < 1e-9);
        assert!((angle(&[&shape(Kind::Cone, [0.0; 3], UP, 9.0)], None) - 2.0 * 0.5f64.atan().to_degrees()).abs() < 1e-9);
        assert!(measure(What::Angle, &[&flat, &shape(Kind::Sphere, [0.0; 3], UP, 9.0)], None).is_err());
        let d = measure(What::Diameter, &[&axis], None).unwrap();
        assert!(measure(What::Flatness, &[&flat], None).unwrap().value == 0.3 && measure(What::Roundness, &[&axis], None).unwrap().value == 0.2);
        assert!(measure(What::Flatness, &[&axis], None).is_err() && measure(What::Cylindricity, &[&flat], None).is_err());
        assert!(d.value == 8.0 && (length(minus(d.ends[0], d.ends[1])) - 8.0).abs() < 1e-9);
    }

    #[test]
    fn a_tolerance_the_scan_cannot_tell_is_said_to_be_so() {
        let of = |value: f64| Value { value, sure: 0.1, ends: [[0.0; 3]; 2] }.against(&Wanted { nominal: 20.0, limits: [-0.2, 0.3] });
        assert_eq!([20.0, 20.25, 20.35, 20.45, 19.95, 19.85, 19.75, 19.65].map(of), [Verdict::Right, Verdict::Close, Verdict::Close, Verdict::Wrong, Verdict::Right, Verdict::Close, Verdict::Close, Verdict::Wrong]);
        // Of a form there is one limit, and nothing is wrong with none at all.
        let form = |value: f64| Value { value, sure: 0.1, ends: [[0.0; 3]; 2] }.against(&Wanted { nominal: 0.0, limits: [0.0, 0.3] });
        assert_eq!([0.02, 0.15, 0.25, 0.45].map(form), [Verdict::Right, Verdict::Right, Verdict::Close, Verdict::Wrong]);
        // Tighter than the scanner is: never right.
        let tight = Value { value: 20.0, sure: 0.1, ends: [[0.0; 3]; 2] }.against(&Wanted { nominal: 20.0, limits: [-0.05, 0.05] });
        assert_eq!(tight, Verdict::Close);
    }
}
