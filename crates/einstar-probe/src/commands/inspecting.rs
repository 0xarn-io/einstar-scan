//! The commands that measure on a scan what a drawing of it would say: shapes laid through it.
//! What they find is kept with the scan, and the scan itself never changes.

use std::sync::{Arc, Mutex, PoisonError};

use super::*;
use crate::dims::{Wanted, What};
use crate::inspect::{Kept, Table, MOST};
use crate::parts::aside;
use crate::shapes::{self, Ask, Dot};

pub(super) const NO_SHAPE: &str = "There is no such shape";

/// Everything here reads what there is, changes it and writes it down, so one after another.
static WORKING: Mutex<()> = Mutex::new(());

/// Does something with what is measured on the scan, after measuring again what was measured
/// on another state of it. What comes out is kept with the scan and shown.
pub(super) fn work(env: &Env, what: impl FnOnce(&mut Kept, &Model, &[Dot]) -> Answer + Send) -> Answer {
    let _one = WORKING.lock().unwrap_or_else(PoisonError::into_inner);
    if env.shared.lock().joining.on {
        return no(Kind::Conflict, "Scanning is on. Pause first", "scan.pause");
    }
    catch_up(env)?;
    let (model, before, start, name) = {
        let s = env.shared.lock();
        alone(&s)?;
        let j = &s.joining;
        let Some(model) = j.model.clone() else { return no(Kind::Conflict, "There is no model yet. Scan something or open a saved scan", "") };
        (model, j.inspect.clone(), j.start, name_of(j).cloned())
    };
    if model.mesh().corners.is_empty() {
        return no(Kind::Conflict, EMPTY, EMPTY_HINT);
    }
    let mut kept = (*before).clone();
    let (answer, changed) = aside(|| {
        let dots = shapes::dots(&model);
        let other = !kept.current(&model) && kept.again(&model, &dots);
        let version = kept.version;
        let answer = what(&mut kept, &model, &dots);
        (answer, other || kept.version != version)
    });
    let answer = answer?;
    called_off(env)?;
    // A finished model of EXStar has no folder here; what is measured on it goes with it.
    if let Some(dir) = name.filter(|_| changed).and_then(|n| frames::find(env.scans, &n)) {
        let _one = project::alone();
        kept.save(&dir).or_else(|e| no(Kind::Conflict, format!("This could not be saved with the scan: {e}"), ""))?;
    }
    let mut left = false;
    env.shared.update(|s| {
        left = s.joining.start != start;
        if !left {
            s.joining.inspect = Arc::new(kept);
        }
    });
    if left { no(Kind::Conflict, "Another scan was opened meanwhile", "") } else { Ok(answer) }
}

/// The comparison with a design whose faces are known, if there is one on the scan now.
pub(super) fn design(env: &Env) -> Option<Comparing> {
    let s = env.shared.lock();
    s.joining.comparing.clone().filter(|c| c.current(&s.joining) && c.laid().is_some_and(|(r, _)| !r.faces.is_empty()))
}

/// Looks for these shapes on the design, and returns those that are not there with why.
pub(super) fn look(kept: &mut Kept, ids: &[u64], c: &Comparing, model: &Model) -> Vec<(u64, String)> {
    let Some((r, place)) = c.laid() else { return Vec::new() };
    let file = c.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Both as the program levelled it, wherever the scan was moved to since.
    kept.to_design(ids, r, place, &file, &model.base)
}

fn title(p: &Value) -> Result<Option<String>, Refusal> {
    let Some(text) = p["name"].as_str().map(str::trim) else { return Ok(None) };
    if text.is_empty() || text.chars().count() > 60 || text.chars().any(char::is_control) {
        return no(Kind::Bad, "This name cannot be used. Take one of up to 60 letters", "");
    }
    Ok(Some(text.into()))
}

fn shape_schema() -> Value {
    at_least(json!({
        "id": typed("integer", "Its number, which stays"), "name": { "type": "string" },
        "kind": choice(&shapes::Kind::ALL.map(shapes::Kind::name), "at, in mm as the scan is shown, is the middle of a plane or a sphere, and the middle of the axis as far as it was seen. lost, instead of numbers: why it is not found any more since the scan has changed. Otherwise points it rests on, scatter_mm (root mean square of their distances from it), most_mm (95 % are closer). plane: facing, along, size_mm. cylinder and cone: axis, diameter_mm (at the middle), length_mm, seen_degrees of 360, hollow for a hole; cone also tip and angle_degrees in all. sphere: diameter_mm, seen_share. give_or_take_mm is an estimate for the diameter, never under 0.1, as the scanner is not better. design, if it was checked with one: file, body and face, the diameter_mm it should have and how far it is off_mm (above 0: larger), for a cone also angle_degrees and angle_off_degrees, and how far it lies aside_mm from that face (of a plane above 0: outside) and is leaning_degrees. Those two also depend on how the scan and the design were laid together, and are missing once the scan has changed"),
    }))
}

pub fn list_schema() -> Value {
    at_least(json!({ "shapes": { "type": "array", "items": shape_schema() } }))
}

/// All that is kept of them.
pub fn kept_schema() -> Value {
    at_least(json!({ "shapes": { "type": "array", "items": shape_schema() }, "datums": { "type": "array", "description": "Which of them are A, B and C, as shape.datums takes them" } }))
}

pub fn fit_takes() -> Value {
    object(
        json!({
            "kind": choice(&shapes::Kind::ALL.map(shapes::Kind::name), "What the surface there is a part of"),
            "points": list(numbers(3, "x, y, z in mm"), 1, 100, "Places on that surface, up to 10 mm away from it, as the scan is shown. One is enough unless the surface is interrupted"),
            "pixels": list(numbers(2, "x, y"), 1, 100, "Instead of points, with picture"),
            "picture": whole(1, i64::MAX, "Number of the picture the pixels are in"),
            "radius_mm": named("Radius", number(0.5, 500.0, "The surface surely is this shape so far around each place. Found out unless given")),
            "grow": typed("boolean", "false: only what is within radius_mm. Otherwise as far as the surface follows the shape"),
            "within_mm": named("Distance", number(0.05, 5.0, "What is farther from the shape is no part of it. 0.5 at most unless given, and less where the points scatter less")),
            "name": typed("string", "Such as Bore left. Cylinder 1 and so on unless given"),
        }),
        &["kind"],
    )
}

pub fn fit_gives() -> Value {
    shape_schema()
}

pub fn fit(env: &Env, p: &Value) -> Answer {
    let Some(kind) = p["kind"].as_str().and_then(shapes::Kind::named) else { return no(Kind::Bad, "This does not say which shape", "") };
    let (name, near) = (title(p)?, p["radius_mm"].as_f64());
    let grow = p["grow"] != false;
    if !grow && near.is_none() {
        return no(Kind::Bad, "Without growing it has to be said how far around the place the shape goes", "Give radius_mm");
    }
    let at = editing::places(env, p)?;
    let design = design(env);
    work(env, |kept, model, dots| {
        if kept.shapes.len() >= MOST {
            return no(Kind::Conflict, format!("There are {MOST} shapes already. Delete some first"), "shape.delete");
        }
        let id = kept.add(model, dots, Ask { kind, at, near, grow, within: p["within_mm"].as_f64() }, name).or_else(|e| no(Kind::Conflict, e, "Try another place, or radius_mm"))?;
        if let Some(c) = &design {
            look(kept, &[id], c, model);
        }
        Ok(kept.shapes.iter().find(|s| s.id == id).map_or(Value::Null, |s| s.json(&model.level)))
    })
}

pub fn list_shapes(env: &Env, _: &Value) -> Answer {
    work(env, |kept, model, _| Ok(kept.told(model)))
}

pub fn find(env: &Env, p: &Value) -> Answer {
    let most = p["most"].as_u64().unwrap_or(12) as usize;
    let design = design(env);
    work(env, |kept, model, dots| {
        let none = kept.shapes.is_empty();
        let ids = kept.find(model, dots, most, env.off);
        if let Some(c) = design.as_ref().filter(|_| !ids.is_empty()) {
            look(kept, &ids, c, model);
        }
        if ids.is_empty() {
            let what = if none { "No flat face, hole or round post was found that is sure enough" } else { "No flat face, hole or round post was found besides those that are there" };
            return no(Kind::Conflict, what, "shape.fit lays one where you say");
        }
        Ok(json!({ "shapes": kept.shapes.iter().filter(|s| ids.contains(&s.id)).map(|s| s.json(&model.level)).collect::<Vec<_>>() }))
    })
}

pub fn design_gives() -> Value {
    at_least(json!({
        "shapes": { "type": "array", "items": shape_schema() },
        "without": { "type": "array", "items": at_least(json!({ "id": typed("integer", "A shape that is not on the design"), "why": { "type": "string" } })) },
    }))
}

/// Why there is none.
pub(super) fn no_design(env: &Env) -> Answer {
    let s = env.shared.lock();
    match &s.joining.comparing {
        Some(c) if c.current(&s.joining) && c.laid().is_some() => no(Kind::Conflict, "This file holds only triangles, which do not say what its faces are", "Compare with a STEP file or a SolidCraft design"),
        Some(c) if c.current(&s.joining) => no(Kind::Conflict, "It is not clear yet how the design lies on the scan", "compare.place"),
        _ => no(Kind::Conflict, "Compare the scan with its design first: a STEP file or a SolidCraft design", "compare.open"),
    }
}

pub fn to_design(env: &Env, _: &Value) -> Answer {
    let Some(c) = design(env) else { return no_design(env) };
    work(env, |kept, model, _| {
        let ids: Vec<u64> = kept.shapes.iter().map(|s| s.id).collect();
        if ids.is_empty() {
            return no(Kind::Conflict, "No shape is fitted to this scan yet", "shape.fit");
        }
        let without = look(kept, &ids, &c, model);
        Ok(json!({ "shapes": kept.shapes.iter().map(|s| s.json(&model.level)).collect::<Vec<_>>(), "without": without.iter().map(|(id, why)| json!({ "id": id, "why": why })).collect::<Vec<_>>() }))
    })
}

pub fn rename(env: &Env, p: &Value) -> Answer {
    let Some(name) = title(p)? else { return no(Kind::Bad, "A name is needed", "") };
    work(env, |kept, model, _| {
        let Some(s) = kept.shapes.iter_mut().find(|s| p["id"] == s.id) else { return no(Kind::Missing, NO_SHAPE, "shape.list gives the numbers") };
        s.name = name;
        kept.version += 1;
        Ok(s.json(&model.level))
    })
}

pub fn delete(env: &Env, p: &Value) -> Answer {
    let ids: Vec<u64> = p["ids"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    work(env, |kept, _, _| {
        if ids.iter().any(|id| kept.shapes.iter().all(|s| s.id != *id)) {
            return no(Kind::Missing, NO_SHAPE, "shape.list gives the numbers");
        }
        if let Some(d) = kept.dimensions.iter().find(|d| d.of.iter().any(|id| ids.contains(id))) {
            return no(Kind::Conflict, format!("The dimension {} is measured from this shape. Delete that first", d.name), "dimension.delete");
        }
        kept.forget(&ids);
        Ok(json!({ "left": kept.shapes.len() }))
    })
}

fn dimension_schema() -> Value {
    at_least(json!({
        "id": typed("integer", "Its number, which stays"), "name": { "type": "string" },
        "what": choice(&What::ALL.map(What::name), "value is in the unit that unit tells, with give_or_take, an estimate never under 0.1 mm. off is how far it is from nominal. verdict: right, wrong, or too close to tell, when it is nearer to a limit than the scan can tell. design: what it is between those faces of the design the shapes were found on. lost, instead of value: why it cannot be measured any more. ends: from where to where it goes"),
        "of": { "type": "array", "items": { "type": "integer" } },
    }))
}

pub fn dimensions_schema() -> Value {
    at_least(json!({ "dimensions": { "type": "array", "items": dimension_schema() } }))
}

pub fn dimension_gives() -> Value {
    dimension_schema()
}

fn tolerances() -> Value {
    json!({
        "nominal": named("The size it should have", number(0.0, 10_000.0, "What the drawing says. Left out for a form, which should be 0. Left out with plus given, it is taken from the design, if the shapes were found on one")),
        "plus": named("The upper tolerance", number(-1000.0, 1000.0, "How much larger it may be; what a form may be at most. 0.1 larger is 0.1")),
        "minus": named("The lower tolerance", number(-1000.0, 1000.0, "How much smaller it may be, as a positive number. As plus unless given")),
    })
}

pub fn dimension_takes() -> Value {
    let mut all = object(
        json!({
            "what": choice(&What::ALL.map(What::name), "distance and angle are between two shapes, or an angle of one cone; the others are of one. distance: between parallel faces or axes, from a face or an axis to a sphere, or between axes that cross at a distance. flatness, roundness and cylindricity tell how far apart the two are between which the surface lies"),
            "of": list(whole(1, i64::MAX, ""), 1, 2, "Numbers of the shapes, as shape.list gives them"),
            "name": typed("string", "As on the drawing. Distance 1 and so on unless given"),
        }),
        &["what", "of"],
    );
    if let (Some(all), Value::Object(more)) = (all["properties"].as_object_mut(), tolerances()) {
        all.extend(more);
    }
    all
}

pub fn change_takes() -> Value {
    let mut all = object(json!({ "id": whole(1, i64::MAX, "As dimension.list gives it"), "name": typed("string", "Up to 60 letters") }), &["id"]);
    if let (Some(all), Value::Object(more)) = (all["properties"].as_object_mut(), tolerances()) {
        all.extend(more);
    }
    all
}

/// What was asked for as nominal and tolerance, for this kind. None when nothing was.
fn wanted(what: What, p: &Value) -> Result<Option<Wanted>, Refusal> {
    let [nominal, plus, minus] = ["nominal", "plus", "minus"].map(|k| p[k].as_f64());
    match (nominal, plus) {
        (None, None) if minus.is_none() => Ok(None),
        (None | Some(0.0), Some(plus)) if what.form() && plus > 0.0 && minus.is_none() => Ok(Some(Wanted { nominal: 0.0, limits: [0.0, plus] })),
        _ if what.form() => no(Kind::Bad, "A form takes one number: how much it may be at most", "Give plus alone, above 0"),
        (Some(nominal), Some(plus)) if -minus.unwrap_or(plus) < plus => Ok(Some(Wanted { nominal, limits: [-minus.unwrap_or(plus), plus] })),
        (Some(_), Some(_)) => no(Kind::Bad, "The upper limit has to be above the lower one", "plus must be more than minus turned negative"),
        _ => no(Kind::Bad, "A tolerance needs both the size it should have and how far it may be off", "Give nominal and plus, and minus if that is not the same"),
    }
}

const NO_DIMENSION: &str = "There is no such dimension";

pub fn add_dimension(env: &Env, p: &Value) -> Answer {
    let Some(what) = p["what"].as_str().and_then(What::named) else { return no(Kind::Bad, "This does not say what to measure", "") };
    let name = title(p)?;
    let from_design = !what.form() && p["nominal"].is_null() && !p["plus"].is_null();
    let mut asked = if from_design { None } else { wanted(what, p)? };
    let of: Vec<u64> = p["of"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    work(env, |kept, model, _| {
        if of.iter().any(|id| kept.shapes.iter().all(|s| s.id != *id)) {
            return no(Kind::Missing, NO_SHAPE, "shape.list gives the numbers");
        }
        if kept.dimensions.len() >= MOST {
            return no(Kind::Conflict, format!("There are {MOST} dimensions already. Delete some first"), "dimension.delete");
        }
        if of.len() == 2 && of[0] == of[1] {
            return no(Kind::Bad, "Choose two different shapes", "");
        }
        if from_design {
            let Some(size) = kept.designed(what, &of, &model.level) else {
                return no(Kind::Bad, "A tolerance needs the size it should have, too, as these shapes were not found on a design", "Give nominal, or shape.to_design first");
            };
            let mut p = p.clone();
            p["nominal"] = json!(size);
            asked = wanted(what, &p)?;
        }
        let id = kept.dimension(what, of, asked, name, &model.level).or_else(|e| no(Kind::Conflict, e, ""))?;
        Ok(kept.dimensions.iter().find(|d| d.id == id).map_or(Value::Null, |d| kept.told_of(d, &model.level)))
    })
}

pub fn change_dimension(env: &Env, p: &Value) -> Answer {
    let name = title(p)?;
    work(env, |kept, model, _| {
        let Some(at) = kept.dimensions.iter().position(|d| p["id"] == d.id) else { return no(Kind::Missing, NO_DIMENSION, "dimension.list gives the numbers") };
        if let Some(wanted) = wanted(kept.dimensions[at].what, p)? {
            kept.dimensions[at].wanted = Some(wanted);
        }
        if let Some(name) = name {
            kept.dimensions[at].name = name;
        }
        kept.version += 1;
        Ok(kept.told_of(&kept.dimensions[at], &model.level))
    })
}

pub fn delete_dimensions(env: &Env, p: &Value) -> Answer {
    let ids: Vec<u64> = p["ids"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    work(env, |kept, _, _| {
        if ids.iter().any(|id| kept.dimensions.iter().all(|d| d.id != *id)) {
            return no(Kind::Missing, NO_DIMENSION, "dimension.list gives the numbers");
        }
        kept.dimensions.retain(|d| !ids.contains(&d.id));
        kept.version += 1;
        Ok(json!({ "left": kept.dimensions.len() }))
    })
}

/// What is measured on the scan as it is now, as tables for a page. None if there is nothing.
pub fn tables(env: &Env) -> Result<Vec<Table>, Refusal> {
    let mut made = Vec::new();
    if !env.shared.lock().joining.inspect.shapes.is_empty() {
        work(env, |kept, model, _| {
            made = kept.tables(&model.level);
            Ok(Value::Null)
        })?;
    }
    Ok(made)
}

pub fn save_table(env: &Env, p: &Value) -> Answer {
    let format = if p["format"] == "pdf" { "pdf" } else { "csv" };
    let given = asked_file(p, format)?;
    let name = name_of(&env.shared.lock().joining).cloned().unwrap_or_else(|| "scan".into());
    let mut made = None;
    work(env, |kept, model, _| {
        if kept.shapes.is_empty() {
            return no(Kind::Conflict, "Nothing is measured on this scan yet", "shape.fit, then dimension.add");
        }
        let table = match format {
            "pdf" => crate::compare::tables(&format!("Measured: {name}"), &[], &kept.tables(&model.level)),
            _ => kept.csv(&name, &model.level),
        };
        made = Some((table, kept.dimensions.len()));
        Ok(Value::Null)
    })?;
    let Some((table, rows)) = made else { return no(Kind::Conflict, "Nothing is measured on this scan yet", "") };
    Ok(json!({ "file": store(env, given, &format!("{name} measured"), &[(format, table)], p["overwrite"] == true)?[0], "dimensions": rows }))
}

#[cfg(test)]
mod tests {
    use super::super::tests::Rig;
    use super::*;
    use crate::inspect::FILE;

    #[test]
    fn shapes_are_kept_with_the_scan() {
        let rig = Rig::new("shapes");
        let (dir, run) = (rig.folder.join("scans/one"), |id: &str, p: Value| rig.run(id, p, false));
        let found = run("shape.fit", json!({ "kind": "plane", "points": [[120, 121, 12]] })).unwrap();
        assert!(found["name"] == "Plane 1" && found["facing"] == json!([0.0, 0.0, 1.0]) && found["points"] == 41 * 41 && found["size_mm"] == json!([40.0, 40.0]), "{found}");
        assert_eq!(found["at"], json!([120.0, 120.0, 10.0]));
        let named = run("shape.fit", json!({ "kind": "plane", "points": [[105, 105, 10]], "name": "Left", "radius_mm": 5, "grow": false })).unwrap();
        assert!(named["id"] == 2 && named["name"] == "Left" && named["points"].as_u64().unwrap() < 100, "{named}");
        // Nothing round is there, and nothing at all is so far away.
        for p in [json!({ "kind": "cylinder", "points": [[120, 120, 10]] }), json!({ "kind": "plane", "points": [[300, 120, 10]] })] {
            assert_eq!(run("shape.fit", p).unwrap_err().kind, Kind::Conflict);
        }
        let seen = rig.seen()["scan"]["inspect"].clone();
        assert!(seen["current"] == true && seen["shapes"] == json!([found, named]), "{seen}");

        // As when the scan is opened again.
        let again = Kept::load(&dir).unwrap();
        rig.shared.lock().joining.inspect = Arc::new(again);
        let seen = rig.seen()["scan"]["inspect"].clone();
        assert!(seen["current"] == false && seen["shapes"] == json!([found, named]), "{seen}");
        assert_eq!(run("shape.list", json!({})).unwrap()["shapes"], json!([found, named]));
        assert_eq!(rig.seen()["scan"]["inspect"]["current"], true);

        // It goes along into a copy.
        run("scan.copy", json!({ "name": "one", "to": "two" })).unwrap();
        assert_eq!(std::fs::read(rig.folder.join("scans/two").join(FILE)).unwrap(), std::fs::read(dir.join(FILE)).unwrap());

        assert_eq!(run("shape.rename", json!({ "id": 2, "name": " Right " })).unwrap()["name"], "Right");
        assert_eq!(run("shape.delete", json!({ "ids": [1, 9] })).unwrap_err().kind, Kind::Missing);
        assert_eq!(run("shape.delete", json!({ "ids": [1] })).unwrap()["left"], 1);
        let kept = Kept::load(&dir).unwrap();
        assert!(kept.shapes.len() == 1 && kept.shapes[0].name == "Right");
        // A number is never given twice.
        assert_eq!(run("shape.fit", json!({ "kind": "plane", "points": [[120, 120, 10]] })).unwrap()["id"], 3);
    }

    #[test]
    fn what_changed_is_measured_again() {
        let rig = Rig::new("reshaped");
        let run = |id: &str, p: Value| rig.run(id, p, false);
        run("shape.fit", json!({ "kind": "plane", "points": [[105, 105, 10]] })).unwrap();
        run("shape.fit", json!({ "kind": "plane", "points": [[135, 135, 10]] })).unwrap();
        // The right half is cut away, and it is put upright anew, 5 mm higher.
        let change = |higher: f64, most: f64| {
            let old = crate::picture::tests::plate();
            let corners = old.mesh().corners.iter().filter(|c| position(c, 1.0)[0] <= most).copied().collect();
            let level = Pose { t: [0.0, 0.0, higher], ..Pose::default() };
            let mut m = Model::finished(Mesh { corners, triangles: Vec::new() }, 1.0, level, crate::parts::next_version());
            (m.frames, m.finish) = (1, old.finish.clone());
            let mut s = rig.shared.lock();
            (m.asked, m.markers, m.finish) = (s.joining.asked, s.joining.markers.clone(), s.joining.finish.clone());
            s.joining.model = Some(Arc::new(m));
        };
        change(5.0, 118.0);
        let all = run("shape.list", json!({})).unwrap();
        assert!(all["shapes"][0]["at"] == json!([109.0, 120.0, 15.0]) && all["shapes"][0]["size_mm"] == json!([40.0, 18.0]), "{all}");
        assert!(all["shapes"][1]["lost"].is_string() && all["shapes"][1]["name"] == "Plane 2", "{all}");
        // The same comes back with the cut taken back.
        change(0.0, 1000.0);
        let all = run("shape.list", json!({})).unwrap();
        assert!((0..2).all(|i| all["shapes"][i]["points"] == 41 * 41 && all["shapes"][i]["at"] == json!([120.0, 120.0, 10.0])), "{all}");
    }

    #[test]
    fn a_file_that_cannot_be_read_is_put_aside() {
        let rig = Rig::new("unread");
        let dir = rig.folder.join("scans/one");
        std::fs::write(dir.join(FILE), "{ half").unwrap();
        assert!(Kept::load(&dir).is_err());
        assert_eq!(std::fs::read(dir.join("inspection.json.bad")).unwrap(), b"{ half");
        assert!(Kept::load(&dir).unwrap().shapes.is_empty());
    }

    #[test]
    fn not_while_scanning() {
        let rig = Rig::new("unshaped");
        rig.shared.lock().joining.on = true;
        assert_eq!(rig.run("shape.list", json!({}), false).unwrap_err().hint, "scan.pause");
    }

    #[test]
    fn dimensions_are_kept_and_told_right_or_wrong() {
        let rig = Rig::new("dimensions");
        let run = |id: &str, p: Value| rig.run(id, p, false);
        for at in [105, 135] {
            run("shape.fit", json!({ "kind": "plane", "points": [[at, 120, 10]] })).unwrap();
        }
        let add = |p: Value| run("dimension.add", p);
        let found = add(json!({ "what": "distance", "of": [1, 2], "nominal": 0.5, "plus": 0.2 })).unwrap();
        assert!(found["value"] == 0.0 && found["off"] == -0.5 && found["verdict"] == "wrong" && found["id"] == 3 && found["name"] == "Distance 1", "{found}");
        let flat = add(json!({ "what": "flatness", "of": [1], "plus": 0.2, "name": "=Top, \"flat\"" })).unwrap();
        assert!(flat["value"] == 0.0 && flat["verdict"] == "right", "{flat}");
        for (p, kind) in [
            (json!({ "what": "distance", "of": [1, 1] }), Kind::Bad), (json!({ "what": "distance", "of": [1] }), Kind::Conflict), (json!({ "what": "diameter", "of": [1] }), Kind::Conflict),
            (json!({ "what": "angle", "of": [1, 9] }), Kind::Missing), (json!({ "what": "angle", "of": [1, 2], "nominal": 3 }), Kind::Bad),
            (json!({ "what": "angle", "of": [1, 2], "nominal": 3, "plus": 1, "minus": -2 }), Kind::Bad), (json!({ "what": "flatness", "of": [1], "nominal": 3, "plus": 1 }), Kind::Bad),
        ] {
            assert_eq!(add(p.clone()).unwrap_err().kind, kind, "{p}");
        }
        assert_eq!(run("dimension.change", json!({ "id": 3, "nominal": 0, "plus": 0.3, "minus": 0.3, "name": "Gap" })).unwrap()["verdict"], "right");
        assert!(run("shape.delete", json!({ "ids": [1] })).unwrap_err().why.contains("Gap"));

        let listed = run("dimension.list", json!({})).unwrap();
        rig.shared.lock().joining.inspect = Arc::new(Kept::load(&rig.folder.join("scans/one")).unwrap());
        assert_eq!(run("dimension.list", json!({})).unwrap()["dimensions"], listed["dimensions"]);
        let saved = run("dimension.export", json!({})).unwrap();
        let text = String::from_utf8(std::fs::read(saved["file"].as_str().unwrap()).unwrap()).unwrap();
        assert!(text.contains("\"Gap\",\"distance\",\"Plane 1 / Plane 2\",mm,0,-0.3,0.3,0,") && text.contains("\"'=Top, \"\"flat\"\"\"") && text.contains("Not a certified"), "{text}");

        // As pages to print, without a comparison.
        let saved = run("dimension.export", json!({ "format": "pdf" })).unwrap();
        let page = std::fs::read(saved["file"].as_str().unwrap()).unwrap();
        if let Ok(out) = std::env::var("MEASURED") {
            std::fs::write(out, &page).unwrap();
        }
        let text = String::from_utf8_lossy(&page);
        assert!(saved["file"].as_str().unwrap().ends_with("one measured.pdf") && text.starts_with("%PDF") && ["(Dimensions)", "(Shapes)", "(Gap)", "(OK)"].iter().all(|w| text.contains(w)));
        assert!(run("dimension.export", json!({ "format": "pdf", "path": rig.folder.join("a.csv") })).is_err());

        // The same on a page: every row as wide as its head, and only signs a PDF can show.
        let level = rig.shared.lock().joining.model.as_ref().unwrap().level;
        let kept = rig.shared.lock().joining.inspect.clone();
        let tables = kept.tables(&level);
        assert_eq!(tables.iter().map(|t| (t.title.as_str(), t.rows.len())).collect::<Vec<_>>(), [("Dimensions", 2), ("Shapes", 2)]);
        for t in &tables {
            assert!(t.rows.iter().all(|r| r.0.len() == t.head.len()), "{t:?}");
            assert!(t.rows.iter().flat_map(|r| &r.0).chain(&t.head).chain([&t.title, &t.note]).all(|c| !c.is_empty() && c.chars().all(|c| (' '..='~').contains(&c) || ('\u{a0}'..='\u{ff}').contains(&c))), "{t:?}");
        }
        let (gap, flat) = (&tables[0].rows[0], &tables[0].rows[1]);
        assert!(gap.0[..4] == ["Gap", "Distance", "Plane 1, Plane 2", "0.00 ±0.30 mm"] && gap.0[5..] == ["+0.00 mm"] && gap.1 == Some(true), "{gap:?}");
        assert!(flat.0[3] == "at most 0.20 mm" && flat.0[5] == "-" && flat.1 == Some(true) && tables[0].note.contains("too large"), "{flat:?}");
        run("dimension.change", json!({ "id": 3, "nominal": 0.5, "plus": 0.3, "minus": 0.1, "name": "Gap" })).unwrap();
        let kept = rig.shared.lock().joining.inspect.clone();
        let gap = &kept.tables(&level)[0].rows[0];
        assert!(gap.0[3] == "0.50 +0.30 -0.10 mm" && gap.0[5..] == ["-0.50 mm"] && gap.1 == Some(false), "{gap:?}");
        run("dimension.change", json!({ "id": 3, "nominal": 0, "plus": 0.05, "minus": 0.05 })).unwrap();
        let kept = rig.shared.lock().joining.inspect.clone();
        let table = &kept.tables(&level)[0];
        assert!(table.rows[0].1.is_none() && table.note.ends_with("Gap: too close to the limit to tell."), "{table:?}");

        assert_eq!(run("dimension.delete", json!({ "ids": [3, 4] })).unwrap()["left"], 0);
        run("shape.delete", json!({ "ids": [1, 2] })).unwrap();
        assert!(rig.seen()["scan"]["inspect"].is_null());
    }

    #[test]
    fn a_design_says_what_it_should_be() {
        let rig = Rig::new("designed");
        let run = |id: &str, p: Value| rig.run(id, p, false);
        let compare = |high: f64, plain: bool| {
            let mut r = crate::designed::tests::table(high);
            if plain {
                r.faces.clear();
            }
            let mut s = rig.shared.lock();
            let basis = compare::Basis::of(&s.joining);
            s.joining.comparing = Some(compare::tests::exchanged(r, Pose::default(), basis));
        };
        let first = run("shape.fit", json!({ "kind": "plane", "points": [[105, 120, 10]] })).unwrap();
        assert!(first["design"].is_null() && rig.seen()["scan"]["inspect"]["design"].is_null(), "{first}");
        // Nothing to check it with, then a file that does not know its faces.
        assert_eq!(run("shape.to_design", json!({})).unwrap_err().hint, "compare.open");
        compare(9.6, true);
        assert!(run("shape.to_design", json!({})).unwrap_err().why.contains("only triangles"));
        let no_size = run("dimension.add", json!({ "what": "angle", "of": [1, 1], "plus": 1 })).unwrap_err();
        assert_eq!(no_size.kind, Kind::Bad);

        compare(9.6, false);
        assert!(rig.seen()["scan"]["inspect"]["design"].is_u64());
        let all = run("shape.to_design", json!({})).unwrap();
        let of = &all["shapes"][0]["design"];
        assert!(all["without"] == json!([]) && of["face"] == "top" && of["body"] == "Part" && of["aside_mm"] == 0.4 && of["leaning_degrees"] == 0.0, "{all}");
        // A new one is checked by itself.
        let second = run("shape.fit", json!({ "kind": "plane", "points": [[135, 120, 10]] })).unwrap();
        assert_eq!(second["design"]["face"], "top");
        // Also where the scan was moved to.
        run("scan.turn", json!({ "about": "x", "degrees": 90 })).unwrap();
        run("scan.move", json!({ "y": 250 })).unwrap();
        let moved = run("shape.to_design", json!({})).unwrap();
        assert!(moved["without"] == json!([]) && moved["shapes"][0]["design"] == *of, "{moved}");
        run("scan.position_reset", json!({})).unwrap();
        // The size comes from there.
        let gap = run("dimension.add", json!({ "what": "distance", "of": [1, 2], "plus": 0.3 })).unwrap();
        assert!(gap["nominal"] == 0.0 && gap["limits"] == json!([-0.3, 0.3]) && gap["design"] == 0.0 && gap["verdict"] == "right", "{gap}");

        // It stays with the scan, also without the comparison.
        rig.shared.lock().joining.comparing = None;
        rig.shared.lock().joining.inspect = Arc::new(Kept::load(&rig.folder.join("scans/one")).unwrap());
        assert_eq!(run("shape.list", json!({})).unwrap()["shapes"][0]["design"], *of);
        let level = rig.shared.lock().joining.model.as_ref().unwrap().level;
        let table = rig.shared.lock().joining.inspect.tables(&level).pop().unwrap();
        assert!(table.head[6..] == ["Design", "Off", "Aside"] && table.rows[0].0[6..] == ["-", "-", "0.40 mm"], "{table:?}");

        // A design that is elsewhere takes it away again, and says why.
        compare(30.0, false);
        let all = run("shape.to_design", json!({})).unwrap();
        assert!(all["shapes"][0]["design"].is_null() && all["without"][0]["why"].as_str().unwrap().contains("no plane there"), "{all}");
        assert!(run("dimension.add", json!({ "what": "distance", "of": [1, 2], "plus": 0.3 })).unwrap_err().hint.contains("shape.to_design"));
    }

    #[test]
    fn finds_shapes_by_itself_once() {
        let rig = Rig::new("found");
        let run = |id: &str, p: Value| rig.run(id, p, false);
        let found = run("shape.find", json!({})).unwrap();
        assert!(found["shapes"].as_array().unwrap().len() == 1 && found["shapes"][0]["name"] == "Plane 1" && found["shapes"][0]["size_mm"] == json!([40.0, 40.0]), "{found}");
        // It is there already now, also after it was measured again.
        assert_eq!(run("shape.find", json!({})).unwrap_err().kind, Kind::Conflict);
        rig.shared.lock().joining.inspect = Arc::new(Kept::load(&rig.folder.join("scans/one")).unwrap());
        assert_eq!(run("shape.list", json!({})).unwrap()["shapes"], found["shapes"]);
        run("shape.delete", json!({ "ids": [1] })).unwrap();
        assert_eq!(run("shape.find", json!({ "most": 3 })).unwrap()["shapes"][0]["id"], 2);
    }
}
