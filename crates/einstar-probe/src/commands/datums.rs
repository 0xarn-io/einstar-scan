//! The commands that lay the scan on its axes, or a design on the scan, by shapes that were
//! fitted to it: the datums of a drawing.

use std::sync::{Mutex, PoisonError};

use super::inspecting::{design, look, no_design, work, NO_SHAPE};
use super::position::{self, FACES};
use super::*;
use crate::compare::{Ask, Told};
use crate::datums::{goals, lay, Laid, Why};
use crate::inspect::{Datum, Kept};
use crate::shapes::{Fitted, Form, Kind as Shape};

/// A direction less sure than this, in degrees, is none to lay anything by.
const SURE: f64 = 1.0;
const NO_DATUMS: &str = "No shape is named as a datum yet";
const NO_DATUMS_HINT: &str = "Say which, or name them with shape.datums";

fn datums(least: usize, doc: &str) -> Value {
    object(
        json!({
            "datums": list(
                object(
                    json!({
                        "shape": whole(1, i64::MAX, "Number of the shape, as shape.list gives it"),
                        "face": choice(&FACES.map(|f| f.0), "For a plane: what that face becomes. The nearest as it lies now, unless given"),
                        "along": choice(&AXES, "For a cylinder or cone: the axis it will lie along. For one that is parallel to one before it, and for a sphere: the axis along which the line from there to here will go. The nearest as it lies now, unless given"),
                    }),
                    &["shape"],
                ),
                least, 3, doc,
            ),
        }),
        if least == 0 { &["datums"] } else { &[] },
    )
}

pub fn name_takes() -> Value {
    datums(0, "A, B and C of the drawing, in that order. None forgets them")
}

pub fn name_gives() -> Value {
    at_least(json!({ "datums": { "type": "array" } }))
}

pub fn align_takes() -> Value {
    datums(1, "A, B and C of the drawing, in that order. Usual are three faces, or the bottom and two holes. They are kept as the datums, as with shape.datums; those are taken when this is left out")
}

/// What was asked for, if anything was.
fn given(p: &Value) -> Result<Option<Vec<Datum>>, Refusal> {
    let Some(all) = p["datums"].as_array() else { return Ok(None) };
    let all: Vec<Datum> = all.iter().filter_map(|d| {
        Some(Datum { shape: d["shape"].as_u64()?, becomes: d["face"].as_str().or(d["along"].as_str()).map(str::to_string) })
    }).collect();
    twice(&all.iter().map(|d| d.shape).collect::<Vec<_>>())?;
    Ok(Some(all))
}

/// Where each is to face or to go, if that was said and it is something it can.
fn asks(datums: &[Datum], shapes: &[(String, Shape)]) -> Result<Vec<Option<Vec3>>, Refusal> {
    datums.iter().zip(shapes).map(|(d, (name, kind))| {
        let Some(word) = &d.becomes else { return Ok(None) };
        let way = if *kind == Shape::Plane {
            FACES.iter().find(|f| word == f.0).map(|f| f.1)
        } else {
            AXES.iter().position(|a| word == a).map(|k| std::array::from_fn(|i| if i == k { 1.0 } else { 0.0 }))
        };
        if way.is_none() { no(Kind::Bad, format!("This is not what {name} can become"), "face is for a plane, along for all others") } else { Ok(way) }
    }).collect()
}

/// Keeps these as the datums, if they are not already.
fn keep(kept: &mut Kept, datums: &[Datum]) {
    if kept.datums != datums {
        kept.datums = datums.to_vec();
        kept.version += 1;
    }
}

/// Says which shapes are the datums, and moves nothing.
pub fn name(env: &Env, p: &Value) -> Answer {
    let datums = given(p)?.unwrap_or_default();
    work(env, |kept, _, _| {
        let Some(shapes) = datums.iter().map(|d| kept.shapes.iter().find(|s| s.id == d.shape).map(|s| (s.name.clone(), s.kind))).collect::<Option<Vec<_>>>() else {
            return no(Kind::Missing, NO_SHAPE, "shape.list gives the numbers");
        };
        asks(&datums, &shapes)?;
        keep(kept, &datums);
        Ok(json!({ "datums": kept.datums_told() }))
    })
}

pub fn align_gives() -> Value {
    let mut gives = position::gives();
    gives["properties"]["datums"] = json!({ "type": "array", "items": at_least(json!({
        "name": { "type": "string" },
        "leaning_degrees": { "type": ["number", "null"], "description": "How far it is from square or parallel to the ones before it. It was not bent to fit, so this is an error of the part, or of the scan" },
    })) });
    gives["properties"]["open"] = json!({ "type": "array", "items": { "type": "string" }, "description": "What no datum sets, so that it stayed as it was: shifts along x, y, z, and turn" });
    gives
}

fn open(laid: &Laid) -> Vec<&'static str> {
    let shifts = (0..3).filter(|k| laid.slides(std::array::from_fn(|i| if i == *k { 1.0 } else { 0.0 }))).map(|k| AXES[k]);
    shifts.chain(laid.turns.then_some("turn")).collect()
}

fn twice(ids: &[u64]) -> Result<(), Refusal> {
    if (1..ids.len()).any(|k| ids[..k].contains(&ids[k])) { no(Kind::Bad, "One of them is there twice", "Choose different shapes") } else { Ok(()) }
}

fn told(laid: &Laid, names: &[String]) -> Value {
    json!(names.iter().zip(&laid.leaning).map(|(name, leans)| json!({ "name": name, "leaning_degrees": leans.map(round) })).collect::<Vec<_>>())
}

fn refused<T>((k, why): (usize, Why), names: &[String]) -> Result<T, Refusal> {
    let name = &names[k];
    match why {
        Why::Leans(degrees) => no(Kind::Conflict, format!("{name} is {degrees:.0}° away from how it would have to stand beside the ones before it"), "Choose what is square or parallel to them, or another face or axis"),
        Why::Nothing => no(Kind::Conflict, format!("{name} sets nothing that the ones before it do not set already"), "Leave it out, or choose a shape that faces another way"),
    }
}

/// These shapes as they were found, in this order.
fn chosen(kept: &Kept, ids: &[u64], base: &Pose) -> Result<Vec<(String, Fitted)>, Refusal> {
    ids.iter().map(|id| {
        let Some(s) = kept.shapes.iter().find(|s| s.id == *id) else { return no(Kind::Missing, NO_SHAPE, "shape.list gives the numbers") };
        let f = s.fitted(base).or_else(|_| no(Kind::Conflict, format!("{} is not found any more", s.name), "shape.list tells why"))?;
        if f.form.kind != Shape::Sphere && f.sure_way > SURE {
            return no(Kind::Conflict, format!("Too little of {} was scanned to tell its direction", s.name), "Choose a larger face or a longer hole");
        }
        Ok((s.name.clone(), f))
    }).collect()
}

/// Lines the scan up by shapes: one more step on top of where it stands.
pub fn align(env: &Env, p: &Value) -> Answer {
    let given = given(p)?;
    let (mut datums, mut shapes, mut base) = (Vec::new(), Vec::new(), Pose::default());
    position::movable(&env.shared.lock())?;
    work(env, |kept, model, _| {
        datums = given.clone().unwrap_or_else(|| kept.datums.clone());
        if datums.is_empty() {
            return no(Kind::Bad, NO_DATUMS, NO_DATUMS_HINT);
        }
        let ids: Vec<u64> = datums.iter().map(|d| d.shape).collect();
        (shapes, base) = (chosen(kept, &ids, &model.base)?, model.base);
        Ok(Value::Null)
    })?;
    let asks = asks(&datums, &shapes.iter().map(|(name, f)| (name.clone(), f.form.kind)).collect::<Vec<_>>())?;
    let (names, from): (Vec<String>, Vec<Form>) = shapes.into_iter().map(|(name, f)| (name, f.form)).unzip();
    let found = Mutex::new(None);
    let what = format!("Lined up by {}", names.join(", "));
    let mut answer = position::found(env, &what, |_, _, now, _| {
        // Refining puts it upright anew, and then these shapes lie elsewhere.
        if env.shared.lock().joining.model.as_ref().is_none_or(|m| m.base != base) {
            return no(Kind::Conflict, "The scan was changed meanwhile. Try again", "");
        }
        let laid = lay(&from, &goals(&from, &asks, now), now).or_else(|why| refused(why, &names))?;
        let place = laid.place;
        *found.lock().unwrap_or_else(PoisonError::into_inner) = Some(laid);
        Ok(place)
    })?;
    if let Some(laid) = found.into_inner().unwrap_or_else(PoisonError::into_inner) {
        (answer["datums"], answer["open"]) = (told(&laid, &names), json!(open(&laid)));
    }
    if given.is_some() {
        work(env, |kept, _, _| {
            keep(kept, &datums);
            Ok(Value::Null)
        })?;
    }
    Ok(answer)
}

pub fn lay_takes() -> Value {
    object(json!({ "shapes": list(whole(1, i64::MAX, ""), 1, 3, "Numbers of the shapes that are A, B and C on the drawing, in that order, as shape.list gives them. Each has to be on the design. Those of shape.datums unless given") }), &[])
}

pub fn lay_gives() -> Value {
    at_least(json!({
        "queued": typed("string", "What was begun; state.wait for ready tells when it is done"),
        "datums": align_gives()["properties"]["datums"].clone(),
        "whole": typed("boolean", "They set all of it. What they leave open stays as it was"),
    }))
}

/// Lays the design the scan is compared with on these shapes.
pub fn lay_design(env: &Env, p: &Value) -> Answer {
    let mut ids: Vec<u64> = p["shapes"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    twice(&ids)?;
    let Some(c) = design(env) else { return no_design(env) };
    let Some(lies) = c.laid().map(|(_, place)| *place) else { return no_design(env) };
    let mut all = (Vec::new(), Vec::new(), Vec::new());
    work(env, |kept, model, _| {
        if ids.is_empty() {
            ids = kept.datums.iter().map(|d| d.shape).collect();
        }
        if ids.is_empty() {
            return no(Kind::Bad, NO_DATUMS, NO_DATUMS_HINT);
        }
        let shapes = chosen(kept, &ids, &model.base)?;
        // Where their faces are as the design lies now, not as it lay when they were found.
        if let Some((id, why)) = look(kept, &ids, &c, model).into_iter().next() {
            let name = kept.shapes.iter().find(|s| s.id == id).map_or("", |s| s.name.as_str());
            return no(Kind::Conflict, format!("{name}: {}{}", why[..1].to_lowercase(), &why[1..]), "Choose shapes that are on the design. shape.to_design tells which are");
        }
        for (id, (name, f)) in ids.iter().zip(shapes) {
            let Some(should) = kept.shapes.iter().find(|s| s.id == *id).and_then(|s| s.should.as_ref()) else { return no(Kind::Missing, NO_SHAPE, "") };
            all.0.push(name);
            all.1.push(should.moved_by(&model.base).ideal(&f).form);
            all.2.push(f.form);
        }
        Ok(Value::Null)
    })?;
    let (names, from, to) = all;
    let laid = lay(&from, &to, &Pose::default()).or_else(|why| refused(why, &names))?;
    let mut answer = no(Kind::Conflict, "The comparison was closed or changed meanwhile. Try again", "");
    env.shared.update(|s| {
        // Somebody else may have laid it otherwise, or begun another.
        let same = s.joining.comparing.as_ref().is_some_and(|now| now.current(&s.joining) && now.file == c.file && now.laid().is_some_and(|(_, place)| *place == lies));
        if same {
            // From the file to the scan as it stands.
            let place = s.joining.finish.placing.now().after(&laid.place).after(&lies);
            answer = changeable(s).and_then(|()| queue(s, Task::Compare(Ask::Place(Told::Datums(place))), "laying the design on the datums", false));
        }
    });
    let mut answer = answer?;
    (answer["datums"], answer["whole"]) = (told(&laid, &names), json!(laid.whole()));
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::tests::Rig;
    use super::*;
    use crate::parts::next_version;
    use crate::placing::{shift, turn};

    /// A point 200 further along each axis, as the grid has none below 0.
    fn corner(p: Vec3, n: [f64; 3]) -> crate::volume::Corner {
        let [a, b, c] = p.map(|v| ((v + 200.0) * 32.0).round() as u32);
        let fold = |v: f64| ((v / (n[0].abs() + n[1].abs() + n[2].abs()) / 2.0 + 0.5) * 255.0).round() as u32;
        [a | b << 16, c | fold(n[0]) << 16 | fold(n[1]) << 24, 0x00_00ff, 40]
    }

    /// The top of a block at z 20, its front at y 0, and two holes of 8 mm in it at x 10 and 50,
    /// y 15; all of it leans. Returns how it lies.
    fn block(rig: &Rig) -> Pose {
        let mut all = Vec::new();
        for (a, b) in (0..140).flat_map(|a| (0..60).map(move |b| (f64::from(a) / 2.0, f64::from(b) / 2.0))) {
            if [10.0, 50.0].iter().all(|x| (a - x).hypot(b - 15.0) > 4.5) {
                all.push(corner([a, b, 20.0], [0.0, 0.0, 1.0]));
            }
            if b < 20.0 {
                all.push(corner([a, 0.0, b], [0.0, -1.0, 0.0]));
            }
        }
        for (x, z, k) in [10.0, 50.0].into_iter().flat_map(|x| (0..36).flat_map(move |z| (0..60).map(move |k| (x, z, k)))) {
            let (s, c) = (f64::from(k) * 6.0).to_radians().sin_cos();
            all.push(corner([x + 4.0 * c, 15.0 + 4.0 * s, 1.0 + f64::from(z) / 2.0], [-c, -s, 0.0]));
        }
        let lies = turn(0, 7.0, [0.0; 3]).after(&turn(2, 20.0, [0.0; 3])).after(&shift([30.0, -12.0, 5.0]));
        let mut m = Model::finished(Mesh { corners: all, triangles: Vec::new() }, 1.0, lies.after(&shift([-200.0; 3])), next_version());
        m.frames = 1;
        rig.shared.lock().joining.model = Some(Arc::new(m));
        lies
    }

    /// Fits the top, the two holes and the front, which get the numbers 1 to 4.
    fn fitted(rig: &Rig, lies: &Pose) {
        for (kind, at) in [("plane", [30.0, 15.0, 20.0]), ("cylinder", [14.0, 15.0, 10.0]), ("cylinder", [54.0, 15.0, 10.0]), ("plane", [30.0, 0.0, 10.0])] {
            let found = rig.run("shape.fit", json!({ "kind": kind, "points": [lies.apply(at)] }), false).unwrap();
            assert_eq!(found["kind"], kind, "{found}");
        }
    }

    /// Where a place of the block is now.
    fn at(rig: &Rig, p: Vec3) -> Vec3 {
        rig.shared.lock().joining.model.as_ref().unwrap().level.apply(p.map(|v| v + 200.0))
    }

    fn near(a: Vec3, b: Vec3, by: f64) {
        assert!((0..3).all(|k| (a[k] - b[k]).abs() <= by), "{a:?} is not {b:?}");
    }

    #[test]
    fn a_scan_is_lined_up_by_its_shapes() {
        let rig = Rig::new("lined-up");
        let lies = block(&rig);
        fitted(&rig, &lies);
        let run = |id: &str, p: Value| rig.run(id, p, false);
        let found = run("scan.align", json!({ "datums": [{ "shape": 1, "face": "top" }, { "shape": 2 }, { "shape": 3, "along": "x" }] })).unwrap();
        assert!(found["placed"] == true && found["open"] == json!([]) && found["undo"] == "Lined up by Plane 1, Cylinder 1, Cylinder 2", "{found}");
        assert!(found["datums"].as_array().unwrap().iter().all(|d| d["leaning_degrees"].as_f64().unwrap() < 0.3), "{found}");
        near(at(&rig, [10.0, 15.0, 20.0]), [0.0; 3], 0.05);
        near(at(&rig, [50.0, 15.0, 20.0]), [40.0, 0.0, 0.0], 0.05);
        near(at(&rig, [50.0, 0.0, 0.0]), [40.0, -15.0, -20.0], 0.15);
        // The shapes went along, and the same again changes nothing worth telling.
        let shapes = run("shape.list", json!({})).unwrap();
        near(point(&shapes["shapes"][0]["facing"]).unwrap(), [0.0, 0.0, 1.0], 0.001);

        // On top of where it stands now: the front alone, which leaves the rest as it is.
        let found = run("scan.align", json!({ "datums": [{ "shape": 4, "face": "bottom" }] })).unwrap();
        assert_eq!(found["open"], json!(["x", "y", "turn"]));
        assert!((0..2).all(|k| at(&rig, [60.0 * f64::from(k), 0.0, 10.0])[2].abs() < 0.05));
        run("scan.position_undo", json!({})).unwrap();
        near(at(&rig, [50.0, 15.0, 20.0]), [40.0, 0.0, 0.0], 0.05);
        run("scan.position_undo", json!({})).unwrap();
        near(at(&rig, [50.0, 0.0, 0.0]), lies.apply([50.0, 0.0, 0.0]), 1e-6);

        // They are kept, and taken when nothing is said.
        let kept = json!([{ "shape": 4, "face": "bottom" }]);
        assert!(run("shape.list", json!({})).unwrap()["datums"] == kept && rig.seen()["scan"]["inspect"]["datums"] == kept);
        let named = json!([{ "shape": 1, "face": "top" }, { "shape": 2 }, { "shape": 3, "along": "x" }]);
        assert_eq!(run("shape.datums", json!({ "datums": named })).unwrap()["datums"], named);
        let again = Kept::load(&rig.folder.join("scans/one")).unwrap();
        assert_eq!(again.datums_told(), named);
        let level = rig.shared.lock().joining.model.as_ref().unwrap().level;
        assert!(again.tables(&level)[0].note.ends_with("Datums: A Plane 1, B Cylinder 1, C Cylinder 2."), "{:?}", again.tables(&level));
        run("scan.align", json!({})).unwrap();
        near(at(&rig, [50.0, 15.0, 20.0]), [40.0, 0.0, 0.0], 0.05);
        run("scan.position_undo", json!({})).unwrap();
        for (p, kind) in [(json!([{ "shape": 9 }]), Kind::Missing), (json!([{ "shape": 2, "face": "top" }]), Kind::Bad), (json!([{ "shape": 2 }, { "shape": 2 }]), Kind::Bad)] {
            assert_eq!(run("shape.datums", json!({ "datums": p })).unwrap_err().kind, kind, "{p}");
        }

        let before = rig.seen();
        for (p, kind, says) in [
            (json!([{ "shape": 1 }, { "shape": 9 }]), Kind::Missing, "no such shape"),
            (json!([{ "shape": 1 }, { "shape": 1 }]), Kind::Bad, "twice"),
            (json!([{ "shape": 1, "along": "x" }]), Kind::Bad, "Plane 1"),
            (json!([{ "shape": 2, "face": "top" }]), Kind::Bad, "Cylinder 1"),
            (json!([{ "shape": 1, "face": "top" }, { "shape": 4, "face": "bottom" }]), Kind::Conflict, "Plane 2 is"),
            (json!([{ "shape": 1, "face": "top" }, { "shape": 2, "along": "x" }]), Kind::Conflict, "Cylinder 1 is 90"),
        ] {
            let refused = run("scan.align", json!({ "datums": p })).unwrap_err();
            assert!(refused.kind == kind && refused.why.contains(says), "{p}: {}", refused.why);
        }
        assert_eq!(rig.seen(), before);
        // One that is deleted is no datum any more, and then there may be none.
        run("shape.delete", json!({ "ids": [2] })).unwrap();
        assert_eq!(run("shape.list", json!({})).unwrap()["datums"], json!([{ "shape": 1, "face": "top" }, { "shape": 3, "along": "x" }]));
        assert_eq!(run("shape.datums", json!({ "datums": [] })).unwrap()["datums"], json!([]));
        assert_eq!(run("scan.align", json!({})).unwrap_err().why, NO_DATUMS);
        rig.shared.lock().joining.on = true;
        assert_eq!(run("scan.align", json!({ "datums": [{ "shape": 1 }] })).unwrap_err().hint, "scan.pause");
    }

    #[test]
    fn a_design_is_laid_on_the_datums() {
        let rig = Rig::new("on-datums");
        let run = |id: &str, p: Value| rig.run(id, p, false);
        run("shape.fit", json!({ "kind": "plane", "points": [[120, 120, 10]] })).unwrap();
        assert_eq!(run("compare.datums", json!({ "shapes": [1] })).unwrap_err().hint, "compare.open");
        // The design lies 0.4 mm too low and a little turned, and the scan was moved.
        let lies = shift([0.0, 0.0, -0.4]).after(&turn(0, 0.2, [120.0, 120.0, 10.0]));
        let moved = turn(1, 90.0, [0.0; 3]);
        run("scan.turn", json!({ "about": "y", "degrees": 90, "around": "zero" })).unwrap();
        {
            let mut s = rig.shared.lock();
            let basis = compare::Basis::of(&s.joining);
            s.joining.comparing = Some(compare::tests::exchanged(crate::designed::tests::table(10.0), lies, basis));
        }
        let found = run("compare.datums", json!({ "shapes": [1] })).unwrap();
        assert!(found["whole"] == false && found["datums"][0]["name"] == "Plane 1" && found["queued"].is_string(), "{found}");
        let Some(Task::Compare(Ask::Place(Told::Datums(place)))) = rig.shared.lock().joining.tasks.pop_front() else { panic!("nothing to do") };
        // All of its top lies on the plate now, as the scan stands.
        for p in [[100.0, 100.0, 10.0], [140.0, 100.0, 10.0], [100.0, 140.0, 10.0]] {
            let back = moved.inverse().apply(place.apply(p));
            assert!((back[2] - 10.0).abs() < 1e-6 && (back[0] - p[0]).hypot(back[1] - p[1]) < 0.1, "{back:?}");
        }
        // A shape that is not on it.
        rig.shared.lock().joining.comparing = Some({
            let basis = compare::Basis::of(&rig.shared.lock().joining);
            compare::tests::exchanged(crate::designed::tests::table(40.0), Pose::default(), basis)
        });
        let refused = run("compare.datums", json!({ "shapes": [1] })).unwrap_err();
        assert!(refused.why == "Plane 1: the design has no plane there", "{}", refused.why);
    }
}
