//! Which face of a design a shape in the scan is, and what that face should be like.

use std::f64::consts::TAU;

use serde_json::{json, Value};

use crate::cad::Face;
use crate::calibration::Vec3;
use crate::finish::{length, minus};
use crate::make::nearest;
use crate::planes::{cross, normalize};
use crate::reference::Reference;
use crate::shapes::{beside, Fitted, Form, Kind};
use crate::track::{dot, Pose};

/// A face further away than this, or leaning more, is another one.
const REACH: f64 = 3.0;
const LEANING: f64 = 10.0;
/// So much of the shape has to lie on the face, of what was seen of it.
const SHARE: f64 = 0.3;
/// Another face that lies there nearly as well leaves it open which one is meant.
const CLOSE: f64 = 0.9;

/// The face of a design that a shape was made from.
#[derive(Clone, Debug, PartialEq)]
pub struct Should {
    /// The name of the design's file, of the body and of the face.
    pub file: String,
    pub body: String,
    pub face: String,
    /// In the same space as the shape.
    pub form: Form,
    /// How far it was from there in mm, and how many degrees it leaned, as the two lay together
    /// when that was looked at. None once the shape was measured anew.
    pub aside: Option<[f64; 2]>,
}

fn along(p: Vec3, way: Vec3, far: f64) -> Vec3 {
    std::array::from_fn(|k| p[k] + way[k] * far)
}

fn leaning(a: Vec3, b: Vec3) -> f64 {
    length(cross(a, b)).atan2(dot(a, b).abs()).to_degrees()
}

/// What the face is exactly. None for surfaces that no shape can be.
fn form(face: &Face, r: &Reference) -> Option<Form> {
    let place = |k: &str| -> Option<Vec3> { face.surface[k].as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?.try_into().ok() };
    let (kind, at, way) = match face.surface["type"].as_str()? {
        "plane" => (Kind::Plane, place("point")?, place("normal")?),
        "cylinder" => (Kind::Cylinder, place("origin")?, place("axis")?),
        "cone" => (Kind::Cone, place("apex")?, place("axis")?),
        "sphere" => (Kind::Sphere, place("center")?, [0.0; 3]),
        _ => return None,
    };
    let way = if kind == Kind::Sphere { way } else { normalize(way) };
    let triangles = r.triangles.get(face.triangles.clone())?;
    let corners = |t: &[u32; 3]| t.map(|i| r.points[i as usize]);
    let slope = if kind == Kind::Cone {
        // Its corners lie on it, and the one furthest from the tip tells best how wide it gets.
        let p = triangles.iter().flat_map(corners).max_by(|a, b| length(minus(*a, at)).total_cmp(&length(minus(*b, at))))?;
        let z = dot(minus(p, at), way);
        length(minus(minus(p, at), way.map(|v| v * z))) / z
    } else {
        0.0
    };
    let radius = if matches!(kind, Kind::Cylinder | Kind::Sphere) { face.surface["radius"].as_f64()? } else { 0.0 };
    let mut form = Form { kind, at, way, radius, slope, hollow: false };
    // The triangles say which side is outside.
    let out: f64 = triangles.iter().map(corners).map(|[a, b, c]| {
        let middle = std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0);
        dot(cross(minus(b, a), minus(c, a)), form.off(middle).1)
    }).sum();
    if out < 0.0 {
        if kind == Kind::Plane { form.way = way.map(|v| -v) } else { form.hollow = true }
    }
    [form.radius, form.slope, out].iter().chain(&form.at).chain(&form.way).all(|v| v.is_finite()).then_some(form)
}

/// The same surface, told from the place on it or on its axis that is nearest to the shape's,
/// and the same way along the axis. So the two can be compared number by number.
fn from_there(design: &Form, shape: &Form) -> Form {
    let d = *design;
    match d.kind {
        Kind::Sphere => d,
        Kind::Plane => Form { at: along(shape.at, d.way, dot(minus(d.at, shape.at), d.way)), ..d },
        Kind::Cylinder | Kind::Cone => {
            let z = dot(minus(shape.at, d.at), d.way);
            let turned = if dot(d.way, shape.way) < 0.0 { -1.0 } else { 1.0 };
            Form { at: along(d.at, d.way, z), way: d.way.map(|v| v * turned), radius: d.radius + d.slope * z, slope: d.slope * turned, ..d }
        }
    }
}

/// Places all over the shape as far as it was found, with the way it faces there.
fn samples(f: &Fitted) -> Vec<(Vec3, Vec3)> {
    let form = &f.form;
    let steps = |n: usize| (0..n).map(move |i| (i as f64 + 0.5) / n as f64 - 0.5);
    let round = |n: usize| (0..n).map(move |i| (i as f64 / n as f64 * TAU).sin_cos());
    let places: Vec<Vec3> = match form.kind {
        Kind::Plane => {
            let (u, v) = (f.along, cross(form.way, f.along));
            steps(8).flat_map(|a| steps(8).map(move |b| along(along(form.at, u, a * f.size[0]), v, b * f.size[1]))).collect()
        }
        Kind::Cylinder | Kind::Cone => {
            let [u, v] = beside(form.way);
            steps(6).flat_map(|a| {
                let z = a * f.size[0];
                let r = form.radius + form.slope * z;
                round(24).map(move |(s, c)| along(along(along(form.at, form.way, z), u, c * r), v, s * r))
            }).collect()
        }
        Kind::Sphere => steps(8).flat_map(|a| {
            let (z, flat) = (2.0 * a, (1.0 - 4.0 * a * a).sqrt());
            round(16).map(move |(s, c)| along(form.at, [c * flat, s * flat, z], form.radius))
        }).collect(),
    };
    places.into_iter().map(|p| (p, form.off(p).1)).collect()
}

/// Finds the face of the design that this shape was made from. `place` is how the design lies in
/// the space of the shape. Fails with why there is none.
pub fn find(shape: &Fitted, r: &Reference, place: &Pose, file: &str) -> Result<Should, String> {
    let kind = shape.form.kind;
    let back = place.inverse();
    // Everything in the space of the design, where its triangles are.
    let here = Fitted { form: shape.form.moved_by(&back), along: Pose { t: [0.0; 3], ..back }.apply(shape.along), ..shape.clone() };
    let spots = samples(&here);
    // A hole or a post is often designed as two halves, and a face can be cut in parts.
    let mut alike: Vec<(Form, Vec<&Face>)> = Vec::new();
    for face in &r.faces {
        let Some(design) = form(face, r).filter(|d| d.kind == kind && d.hollow == here.form.hollow) else { continue };
        let design = from_there(&design, &here.form);
        let leans = if kind == Kind::Sphere { 0.0 } else { leaning(design.way, here.form.way) };
        // Two faces of a wall have the same direction and face away from each other.
        let other_side = kind == Kind::Plane && dot(design.way, here.form.way) < 0.0;
        let far = spots.iter().map(|(p, _)| design.off(*p).0.abs()).sum::<f64>() / spots.len() as f64;
        if leans > LEANING || other_side || far > REACH {
            continue;
        }
        let same = |d: &Form| {
            let apart = if kind == Kind::Plane { dot(minus(d.at, design.at), d.way).abs() } else { length(minus(d.at, design.at)) };
            apart < 1e-3 && (d.radius - design.radius).abs() < 1e-3 && (d.slope - design.slope).abs() < 1e-5 && (kind == Kind::Sphere || leaning(d.way, design.way) < 1e-3)
        };
        match alike.iter_mut().find(|(d, _)| same(d)) {
            Some((_, faces)) => faces.push(face),
            None => alike.push((design, vec![face])),
        }
    }
    // How much of the shape lies on each, where nearer counts for more.
    let mut lie: Vec<(f64, f64, Form, &Face)> = alike.iter().filter_map(|(design, faces)| {
        let (mut count, mut close, mut of) = (0.0, 0.0, vec![0usize; faces.len()]);
        for (p, _) in &spots {
            let to = |face: &Face| r.triangles[face.triangles.clone()].iter().map(|t| length(minus(nearest(*p, t.map(|i| r.points[i as usize])), *p))).fold(f64::INFINITY, f64::min);
            let (k, far) = faces.iter().map(|f| to(f)).enumerate().min_by(|a, b| a.1.total_cmp(&b.1))?;
            if far <= REACH {
                of[k] += 1;
                count += 1.0;
                close += 1.0 - far / REACH;
            }
        }
        let most = (0..faces.len()).max_by_key(|k| of[*k])?;
        let n = spots.len() as f64;
        Some((count / n, close / n, *design, faces[most]))
    }).collect();
    let seen = if kind == Kind::Plane { 1.0 } else { shape.seen.clamp(0.0, 1.0) };
    lie.retain(|l| l.0 >= SHARE * seen && l.0 > 0.0);
    lie.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (_, close, design, face) = *lie.first().ok_or_else(|| format!("The design has no {} there", kind.name()))?;
    if lie.get(1).is_some_and(|l| l.1 > CLOSE * close) {
        return Err("Two faces of the design lie there, and it cannot be told which one this is".into());
    }
    let design = design.moved_by(place);
    let d = minus(shape.form.at, design.at);
    let aside = if kind == Kind::Plane { dot(d, design.way) } else { length(d) };
    let leans = if kind == Kind::Sphere { 0.0 } else { leaning(design.way, shape.form.way) };
    Ok(Should { file: file.into(), body: face.body.clone(), face: face.name.clone(), form: design, aside: Some([aside, leans]) })
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0 + 0.0
}

impl Should {
    pub fn moved_by(&self, pose: &Pose) -> Self {
        Should { form: self.form.moved_by(pose), ..self.clone() }
    }

    /// The shape as it should be, to measure it like the one that was found.
    pub fn ideal(&self, shape: &Fitted) -> Fitted {
        Fitted { form: from_there(&self.form, &shape.form), ..shape.clone() }
    }

    /// What it should be and how far the shape is from that, for people and programs.
    pub fn json(&self, shape: &Fitted) -> Value {
        let ideal = self.ideal(shape).form;
        let mut v = json!({ "file": self.file, "body": self.body, "face": self.face });
        if ideal.kind != Kind::Plane {
            (v["diameter_mm"], v["off_mm"]) = (json!(round(2.0 * ideal.radius)), json!(round(2.0 * (shape.form.radius - ideal.radius))));
        }
        if ideal.kind == Kind::Cone {
            let angle = |f: &Form| 2.0 * f.slope.abs().atan().to_degrees();
            (v["angle_degrees"], v["angle_off_degrees"]) = (json!(round(angle(&ideal))), json!(round(angle(&shape.form) - angle(&ideal))));
        }
        if let Some([mm, leans]) = self.aside {
            v["aside_mm"] = json!(round(mm));
            if ideal.kind != Kind::Sphere {
                v["leaning_degrees"] = json!(round(leans));
            }
        }
        v
    }

    /// For the file, with every digit.
    pub fn kept(&self) -> Value {
        let f = &self.form;
        json!({ "file": self.file, "body": self.body, "face": self.face, "at": f.at, "way": f.way, "radius": f.radius, "slope": f.slope, "hollow": f.hollow, "aside": self.aside })
    }

    pub fn read(v: &Value, kind: Kind) -> Option<Self> {
        let place = |v: &Value| -> Option<Vec3> { v.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?.try_into().ok() };
        let text = |k: &str| v[k].as_str().map(str::to_string);
        Some(Should {
            file: text("file")?, body: text("body")?, face: text("face")?,
            form: Form { kind, at: place(&v["at"])?, way: place(&v["way"])?, radius: v["radius"].as_f64()?, slope: v["slope"].as_f64()?, hollow: v["hollow"] == true },
            aside: v["aside"][0].as_f64().zip(v["aside"][1].as_f64()).map(|(a, b)| [a, b]),
        })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Faces one after another, each bent from a square of 24 by 24 parts.
    fn design(faces: &[(&str, Value, &dyn Fn(f64, f64) -> Vec3)]) -> Reference {
        const N: u32 = 24;
        let (mut r, mut told) = (Reference::default(), Vec::new());
        for (name, surface, bent) in faces {
            let (first, begin) = (r.points.len() as u32, r.triangles.len());
            r.points.extend((0..=N).flat_map(|i| (0..=N).map(move |j| (i, j))).map(|(i, j)| bent(f64::from(i) / f64::from(N), f64::from(j) / f64::from(N))));
            for (i, j) in (0..N).flat_map(|i| (0..N).map(move |j| (i, j))) {
                let at = |i: u32, j: u32| first + i * (N + 1) + j;
                r.triangles.extend([[at(i, j), at(i + 1, j), at(i + 1, j + 1)], [at(i, j), at(i + 1, j + 1), at(i, j + 1)]]);
            }
            told.push(Face { body: "Part".into(), name: name.to_string(), surface: surface.clone(), triangles: begin..r.triangles.len() });
        }
        r.faces = told;
        r
    }

    /// A flat face as large as the plate the commands are tried on, this high.
    pub fn table(high: f64) -> Reference {
        design(&[("top", json!({ "type": "plane", "point": [0, 0, high], "normal": [0, 0, 1] }), &|u, v| [100.0 + 40.0 * u, 100.0 + 40.0 * v, high])])
    }

    /// A plate of 60 by 40 by 6 with a hole of 10 in two halves, a post of 10 around a place
    /// of its own, a ball of 16 and a cone.
    fn part() -> Reference {
        let round = |r: f64, from: f64, part: f64, at: [f64; 2], low: f64, high: f64, turn: f64| move |u: f64, v: f64| {
            let (s, c) = ((from + part * u * turn) * TAU).sin_cos();
            [at[0] + r * c, at[1] + r * s, low + (high - low) * v]
        };
        let hole = |from: f64| round(5.0, from, 0.5, [20.0, 20.0], 0.0, 6.0, -1.0);
        let axis = |k: &str, at: Vec3, r: f64| json!({ "type": k, "origin": at, "axis": [0, 0, 1], "radius": r });
        design(&[
            ("top", json!({ "type": "plane", "point": [0, 0, 6], "normal": [0, 0, 1] }), &|u, v| [60.0 * u, 40.0 * v, 6.0]),
            ("bottom", json!({ "type": "plane", "point": [0, 0, 0], "normal": [0, 0, -1] }), &|u, v| [60.0 * v, 40.0 * u, 0.0]),
            ("hole 1", axis("cylinder", [20.0, 20.0, 0.0], 5.0), &hole(0.5)),
            ("hole 2", axis("cylinder", [20.0, 20.0, 3.0], 5.0), &hole(1.0)),
            ("post", axis("cylinder", [45.0, 20.0, 0.0], 5.0), &round(5.0, 0.0, 1.0, [45.0, 20.0], 6.0, 26.0, 1.0)),
            ("ball", json!({ "type": "sphere", "center": [45, 20, 60], "radius": 8 }), &|u, v| {
                let ((s, c), (up, flat)) = ((u * TAU).sin_cos(), ((v - 0.5) * 3.1).sin_cos());
                [45.0 + 8.0 * flat * c, 20.0 + 8.0 * flat * s, 60.0 + 8.0 * up]
            }),
            // Tip at 100, 60 degrees in all.
            ("cone", json!({ "type": "cone", "apex": [100, 0, 0], "axis": [0, 0, 1], "half_angle": 30 }), &|u, v| {
                let ((s, c), z) = ((u * TAU).sin_cos(), 10.0 + 20.0 * v);
                let r = z * 30f64.to_radians().tan();
                [100.0 + r * c, r * s, z]
            }),
        ])
    }

    fn shape(kind: Kind, at: Vec3, way: Vec3, radius: f64, hollow: bool, size: [f64; 2]) -> Fitted {
        Fitted {
            form: Form { kind, at, way: if kind == Kind::Sphere { way } else { normalize(way) }, radius, slope: 0.0, hollow },
            points: 500, scatter: 0.05, most: 0.1, size, along: [1.0, 0.0, 0.0], seen: 1.0, sure: 0.1, sure_way: 0.1, uneven: [None; 2],
        }
    }

    fn lying(f: &Fitted, place: &Pose) -> Fitted {
        Fitted { form: f.form.moved_by(place), along: Pose { t: [0.0; 3], ..*place }.apply(f.along), ..f.clone() }
    }

    #[test]
    fn finds_the_face_a_shape_was_made_from() {
        let r = part();
        let place = Pose { r: crate::depth::rotation([0.7, -1.1, 2.0]), t: [130.0, -45.0, 300.0] };
        let look = |f: &Fitted| find(&lying(f, &place), &r, &place, "part.step").map(|s| { let told = s.json(&lying(f, &place)); (s, told) });
        let near = |v: &Value, want: f64, by: f64| assert!((v.as_f64().unwrap() - want).abs() <= by, "{v} is not {want}");

        // A little larger, aside and leaning, and with its axis the other way round.
        let hole = shape(Kind::Cylinder, [20.2, 20.0, 3.0], [0.01, 0.0, -1.0], 5.03, true, [5.0; 2]);
        let (should, told) = look(&hole).unwrap();
        assert!(should.face.starts_with("hole") && should.body == "Part" && told["file"] == "part.step", "{told}");
        near(&told["diameter_mm"], 10.0, 1e-9);
        near(&told["off_mm"], 0.06, 1e-9);
        near(&told["aside_mm"], 0.2, 0.001);
        near(&told["leaning_degrees"], 0.573, 0.001);
        // A strip of it is enough.
        let strip = Fitted { seen: 0.2, ..hole.clone() };
        assert!(look(&strip).is_ok());

        // The same size, but standing out, and much higher than the plate.
        let (should, told) = look(&shape(Kind::Cylinder, [45.0, 20.1, 15.0], [0.0, 0.0, 1.0], 4.9, false, [15.0; 2])).unwrap();
        assert_eq!(should.face, "post");
        near(&told["off_mm"], -0.2, 1e-9);

        // Both sides of the plate, which are 6 mm apart; above 0 is outside on both.
        for (face, z, way) in [("top", 6.3, 1.0), ("bottom", -0.3, -1.0)] {
            let (should, told) = look(&shape(Kind::Plane, [30.0, 10.0, z], [0.0, 0.0, way], 0.0, false, [50.0, 15.0])).unwrap();
            assert_eq!(should.face, face);
            near(&told["aside_mm"], 0.3, 1e-9);
            assert!(told["diameter_mm"].is_null());
        }
        let (_, told) = look(&shape(Kind::Sphere, [45.0, 20.0, 60.4], [0.0; 3], 8.1, false, [0.0; 2])).unwrap();
        near(&told["off_mm"], 0.2, 1e-9);
        near(&told["aside_mm"], 0.4, 1e-9);
        assert!(told["leaning_degrees"].is_null());

        // A cone is as wide as designed at that height, and steeper.
        let slope = 31f64.to_radians().tan();
        let mut cone = shape(Kind::Cone, [100.0, 0.0, 20.0], [0.0, 0.0, -1.0], 20.0 * slope, false, [18.0; 2]);
        cone.form.slope = -slope;
        let (should, told) = look(&cone).unwrap();
        assert_eq!(should.face, "cone");
        near(&told["angle_degrees"], 60.0, 1e-3);
        near(&told["angle_off_degrees"], 2.0, 1e-3);
        near(&told["diameter_mm"], 40.0 * 30f64.to_radians().tan(), 1e-3);

        // What goes into the file comes back.
        let back = Should::read(&serde_json::from_str(&should.kept().to_string()).unwrap(), Kind::Cone).unwrap();
        assert_eq!(back, should);
    }

    #[test]
    fn says_when_no_face_is_meant() {
        let (r, here) = (part(), Pose::default());
        let why = |f: Fitted| find(&f, &r, &here, "x").unwrap_err();
        let post = |r: f64, hollow: bool, at: Vec3, way: Vec3| shape(Kind::Cylinder, at, way, r, hollow, [15.0; 2]);
        let up = [0.0, 0.0, 1.0];
        // Nothing is near, it is a hole, another size, it leans, and it is above the end of it.
        for f in [
            post(5.0, false, [10.0, 80.0, 15.0], up), post(5.0, true, [45.0, 20.0, 15.0], up), post(9.0, false, [45.0, 20.0, 15.0], up),
            post(5.0, false, [45.0, 20.0, 15.0], [0.3, 0.0, 1.0]), post(5.0, false, [45.0, 20.0, 42.0], up),
        ] {
            assert!(why(f.clone()).contains("no cylinder there"), "{f:?}");
        }
        // A plane that goes on beside the plate.
        assert!(why(shape(Kind::Plane, [30.0, 120.0, 6.0], up, 0.0, false, [50.0, 15.0])).contains("no plane there"));
        // Two bodies that could both be it.
        let twice = design(&[
            ("a", json!({ "type": "plane", "point": [0, 0, 0], "normal": [0, 0, 1] }), &|u, v| [40.0 * u, 40.0 * v, 0.0]),
            ("b", json!({ "type": "plane", "point": [0, 0, 0.1], "normal": [0, 0, 1] }), &|u, v| [40.0 * u, 40.0 * v, 0.1]),
            ("waves", json!({ "type": "nurbs" }), &|u, v| [40.0 * u, 40.0 * v, 0.05]),
        ]);
        assert!(find(&shape(Kind::Plane, [20.0, 20.0, 0.05], up, 0.0, false, [30.0, 30.0]), &twice, &here, "x").unwrap_err().contains("Two faces"));
    }
}
