//! Where the scan stands and how its axes lie. What a person does to that is one more step on top
//! of how the program levelled the scan, so no model is built anew; see `placing`.

use super::*;
use crate::parts::aside;
use crate::placing::{around, bring, bring_level, centre, shift, square, turn, Height};
use crate::planes::normalize;
use crate::shapes::{self, Ask};

const HEIGHTS: [&str; 3] = ["stand", "middle", "keep"];
const ABOUT: [&str; 2] = ["middle", "zero"];
/// What a flat face can become, and where it faces then. Front is what one sees looking along y.
pub(super) const FACES: [(&str, Vec3); 6] = [("bottom", [0.0, 0.0, -1.0]), ("top", [0.0, 0.0, 1.0]), ("front", [0.0, -1.0, 0.0]), ("back", [0.0, 1.0, 0.0]), ("left", [-1.0, 0.0, 0.0]), ("right", [1.0, 0.0, 0.0])];
/// A direction that is less sure than this, in degrees, is none to set the axes by.
const SURE: f64 = 1.0;
/// From the zero point, in mm. What is further away can no longer be drawn exactly.
const FAR: f64 = 100_000.0;
const STEP: f64 = 10_000.0;

/// Whether the scan may be moved now.
pub(super) fn movable(s: &State) -> Result<(), Refusal> {
    changeable(s)?;
    let j = &s.joining;
    if j.on {
        return no(Kind::Conflict, "Pause scanning first", "scan.pause");
    }
    // Places that were pressed for those are of where the scan is now.
    if j.comparison() || j.editing.busy() {
        return no(Kind::Conflict, BUSY, WAIT);
    }
    if j.model.is_none() {
        return if j.busy() || j.frames > 0 { no(Kind::Conflict, BUILDS, WAIT) } else { no(Kind::Conflict, "There is no model yet. Scan something or open a saved scan", "") };
    }
    Ok(())
}

/// Puts the scan there. Where it is already, nothing is done.
fn put(s: &mut State, what: &str, place: Pose) -> Answer {
    if place.t.iter().any(|t| t.abs() > FAR) {
        return no(Kind::Bad, "That is too far away from the zero point", format!("At most {} m", FAR / 1000.0));
    }
    if place != s.joining.finish.placing.now() {
        s.joining.put(what, place);
    }
    Ok(s.joining.finish.placing.told())
}

/// What a move is called among the steps.
fn said(by: Vec3) -> String {
    let some: Vec<_> = (0..3).filter(|k| by[*k] != 0.0).collect();
    match some[..] {
        [k] => format!("Moved {} mm along {}", round(by[k]), AXES[k]),
        _ => format!("Moved by {} mm", by.map(|v| round(v).to_string()).join(", ")),
    }
}

/// The table can be known and still be in the model.
fn with_table(j: &Joining, m: &Model) -> bool {
    m.table && !j.finish.no_table
}

fn told_box(told: &mut Value, [low, high]: [Vec3; 2]) {
    told["low_mm"] = json!(low.map(round));
    told["size_mm"] = json!([0, 1, 2].map(|k| round(high[k] - low[k])));
    told["middle_mm"] = json!([0, 1, 2].map(|k| round((low[k] + high[k]) / 2.0)));
}

/// Looks at all of the scan to find out where it is to go. `find` gets the box around it, the
/// place it has now and whether there is a table.
fn moved(env: &Env, what: &str, find: impl Fn([Vec3; 2], &Pose, bool) -> Pose + Sync) -> Answer {
    found(env, what, |m, cut, now, table| match around(m, cut) {
        Some(bounds) => Ok(find(bounds, now, table)),
        None => no(Kind::Conflict, "Nothing is left of the scan", "model.uncut or model.table bring back what was hidden"),
    })
}

/// The same with the model itself; the first bool tells that its table is still in it.
pub(super) fn found(env: &Env, what: &str, find: impl Fn(&Model, bool, &Pose, bool) -> Result<Pose, Refusal> + Sync) -> Answer {
    movable(&env.shared.lock())?;
    catch_up(env)?;
    // Somebody else may move it meanwhile, or leave it.
    for _ in 0..3 {
        let (model, start, now, table, cut) = {
            let s = env.shared.lock();
            movable(&s)?;
            let j = &s.joining;
            let model = j.the_mesh().or(j.model.as_ref()).expect("there is one").clone();
            (model, j.start, j.finish.placing.now(), j.table, with_table(j, j.model.as_ref().expect("there is one")))
        };
        let place = aside(|| find(&model, cut, &now, table))?;
        let mut answer = None;
        env.shared.update(|s| {
            let j = &s.joining;
            if j.start == start && j.finish.placing.now() == now {
                answer = Some(movable(s).and_then(|()| put(s, what, place)));
            }
        });
        if let Some(answer) = answer {
            return answer;
        }
    }
    no(Kind::Conflict, "The scan was moved or left meanwhile. Try again", "")
}

pub fn gives() -> Value {
    at_least(json!({
        "placed": typed("boolean", "It stands somewhere else than the program put it"),
        "place": numbers(16, "4x4 matrix, column by column, from where the program put it to where it is"),
        "undo": { "type": ["string", "null"], "description": "What scan.position_undo would take back" }, "redo": { "type": ["string", "null"] },
    }))
}

pub fn read_gives() -> Value {
    at_least(json!({
        "placed": { "type": "boolean" }, "place": numbers(16, "4x4 matrix, column by column, from where the program put it to where it is"),
        "undo": { "type": ["string", "null"] }, "redo": { "type": ["string", "null"] },
        "low_mm": numbers(3, "Corner of the box around the scan, without single points far from it and without the table"),
        "size_mm": numbers(3, "Along x, y and z"), "middle_mm": numbers(3, "Of that box"),
        "ready": typed("boolean", "The model shows all that was scanned and chosen"),
    }))
}

pub fn read(env: &Env, _: &Value) -> Answer {
    let (model, _, ready) = the_model(env, None)?;
    let (mut told, cut) = {
        let j = &env.shared.lock().joining;
        (j.finish.placing.told(), j.model.as_ref().is_some_and(|m| with_table(j, m)))
    };
    told["place"] = json!(placing::columns(&model.place));
    told["ready"] = json!(ready);
    if let Some(bounds) = aside(|| around(&model, cut)) {
        told_box(&mut told, bounds);
    }
    Ok(told)
}

pub fn centre_takes() -> Value {
    object(json!({ "height": named("Height", choice(&HEIGHTS, "stand: the lowest point, or the table it stood on, at height 0; that is usual. middle: its middle at 0. keep: as it is")) }), &[])
}

pub fn centred(env: &Env, p: &Value) -> Answer {
    let height = match p["height"].as_str() {
        Some("middle") => Height::Middle,
        Some("keep") => Height::Keep,
        _ => Height::Stand,
    };
    moved(env, "Centred", |bounds, now, table| shift(centre(bounds, now, table, height)).after(now))
}

pub fn shift_takes() -> Value {
    let mm = |title: &str| named(title, number(-STEP, STEP, "mm"));
    object(json!({ "x": mm("Along x"), "y": mm("Along y"), "z": mm("Up") }), &[])
}

pub fn shifted(s: &mut State, _: &Path, p: &Value) -> Answer {
    movable(s)?;
    let by = ["x", "y", "z"].map(|k| p[k].as_f64().unwrap_or(0.0));
    if by == [0.0; 3] {
        return no(Kind::Bad, "This does not say how far to move it", "Give x, y or z in mm");
    }
    let place = shift(by).after(&s.joining.finish.placing.now());
    put(s, &said(by), place)
}

pub fn turn_takes() -> Value {
    object(
        json!({
            "about": named("About", choice(&AXES, "Axis to turn about; z is up")),
            "degrees": named("Degrees", number(-360.0, 360.0, "Counter-clockwise for someone who looks along the axis towards zero: 90 about z takes x to y")),
            "around": choice(&ABOUT, "middle of the scan, unless given, or the zero point"),
            "at": numbers(3, "Instead of around: x, y, z in mm of the place to turn about, as the scan is shown"),
            "version": typed("integer", "With at: of the model that place was chosen on, to be sure"),
            "x": number(-STEP, STEP, "mm to move it along x after the turn, as one step with it"),
            "y": number(-STEP, STEP, "The same along y"),
            "z": number(-STEP, STEP, "The same upwards"),
        }),
        &["about", "degrees"],
    )
}

pub fn turned(env: &Env, p: &Value) -> Answer {
    let (about, degrees) = (p["about"].as_str().unwrap_or_default(), p["degrees"].as_f64().unwrap_or(0.0));
    let axis = AXES.iter().position(|a| *a == about).unwrap_or(2);
    let (zero, by) = (p["around"] == "zero", ["x", "y", "z"].map(|k| p[k].as_f64().unwrap_or(0.0)));
    let what = if by == [0.0; 3] { format!("Turned {degrees}° about {about}") } else { format!("Turned {degrees}° about {about} and moved") };
    if !p["at"].is_null() {
        if !p["around"].is_null() {
            return no(Kind::Bad, "This gives two places to turn about", "Give either around or at");
        }
        let Some(at) = point::<3>(&p["at"]) else { return no(Kind::Bad, "This is not a place", "x, y, z in mm") };
        let mut answer = None;
        env.shared.update(|s| {
            answer = Some(movable(s).and_then(|()| {
                if p["version"].as_u64().is_some_and(|v| !s.joining.stands(v)) {
                    return no(Kind::Conflict, STALE, "It was moved or is another scan now; choose the place again");
                }
                let place = shift(by).after(&turn(axis, degrees, at)).after(&s.joining.finish.placing.now());
                put(s, &what, place)
            }));
        });
        return answer.unwrap_or_else(|| no(Kind::Conflict, "The scan was moved or left meanwhile. Try again", ""));
    }
    moved(env, &what, |[low, high], now, _| {
        let around = if zero { [0.0; 3] } else { std::array::from_fn(|k| (low[k] + high[k]) / 2.0) };
        shift(by).after(&turn(axis, degrees, around)).after(now)
    })
}

pub fn squared(env: &Env, _: &Value) -> Answer {
    found(env, "Squared", |m, cut, now, _| {
        let Some(degrees) = square(m, cut) else { return no(Kind::Conflict, "It is about as wide in every direction, so its sides do not tell how to turn it", "scan.turn by any angle") };
        let middle = around(m, cut).map_or([0.0; 3], |[low, high]| std::array::from_fn(|k| (low[k] + high[k]) / 2.0));
        // Less than this is only the scatter of the scan.
        Ok(if degrees.abs() < 0.01 { *now } else { turn(2, degrees, middle).after(now) })
    })
}

pub fn axes_takes() -> Value {
    object(
        json!({
            "at": numbers(3, "x, y, z in mm, as the model stands now: a place on a flat face or a cylinder, or where an edge begins"),
            "face": named("Face", choice(&FACES.map(|f| f.0), "What the flat face at that place becomes. bottom also brings it to height 0")),
            "along": named("Along", choice(&AXES, "Instead of face: the axis which the cylinder at that place, or the edge, will lie along")),
            "to": numbers(3, "With along: where the edge ends, as from at to there it will point along the axis. Without this there has to be a cylinder"),
            "version": typed("integer", "Of the model that place was chosen on, to be sure"),
        }),
        &["at"],
    )
}

pub fn axes_gives() -> Value {
    let mut gives = gives();
    gives["properties"]["turned_degrees"] = typed("number", "How far it was turned");
    gives["properties"]["points"] = json!({ "type": ["integer", "null"], "description": "On how many points the face or cylinder rests; null for an edge" });
    gives["properties"]["sure_degrees"] = json!({ "type": ["number", "null"], "description": "Give or take for its direction" });
    gives
}

/// Lays the axes by something on the scan: a flat face, a cylinder or an edge.
pub fn axes(env: &Env, p: &Value) -> Answer {
    let Some(at) = point::<3>(&p["at"]) else { return no(Kind::Bad, "This is not a place", "x, y, z in mm") };
    let to = point::<3>(&p["to"]);
    let face = FACES.iter().position(|f| p["face"] == f.0);
    let along = AXES.iter().position(|a| p["along"] == *a);
    if face.is_some() == along.is_some() || face.is_some() && to.is_some() {
        return no(Kind::Bad, "This does not say what goes where", "Give either face, or along and perhaps to");
    }
    if to.is_some_and(|to| (0..3).map(|k| (to[k] - at[k]).powi(2)).sum::<f64>() < 1.0) {
        return no(Kind::Bad, "These two places are too close together to tell a direction", "");
    }
    // The places belong to the scan as it stands now, even if somebody moves it meanwhile.
    let (at, to) = {
        let s = env.shared.lock();
        if p["version"].as_u64().is_some_and(|v| !s.joining.stands(v)) {
            return no(Kind::Conflict, STALE, "It was moved or is another scan now; choose the place again");
        }
        let back = s.joining.finish.placing.now().inverse();
        (back.apply(at), to.map(|to| back.apply(to)))
    };
    let what = match (face, along) {
        (Some(f), _) => format!("Set the {}", FACES[f].0),
        (_, k) => format!("Laid along {}", AXES[k.unwrap_or(0)]),
    };
    let told = Mutex::new((0.0, None));
    let mut answer = found(env, &what, |m, cut, now, _| {
        let at = now.apply(at);
        let (way, rests) = match to {
            Some(to) => {
                let to = now.apply(to);
                (normalize(std::array::from_fn(|k| to[k] - at[k])), None)
            }
            None => {
                let kind = if face.is_some() { shapes::Kind::Plane } else { shapes::Kind::Cylinder };
                let hint = if face.is_some() { "Choose a place in the middle of a larger flat face" } else { "Choose a place on a round shaft or in a hole, or give to for an edge" };
                let f = shapes::fit(&shapes::dots(m), m.spacing, &Ask { kind, at: vec![at], near: None, grow: true, within: None }).or_else(|e| no(Kind::Conflict, e, hint))?;
                if f.sure_way > SURE {
                    return no(Kind::Conflict, "Too little of it was scanned to tell its direction", hint);
                }
                (f.form.way, Some((f.points, f.sure_way, f.form.at)))
            }
        };
        let middle = around(m, cut).map_or(at, |[low, high]| std::array::from_fn(|k| (low[k] + high[k]) / 2.0));
        let by = match (face, along) {
            (Some(f), _) if f < 2 => bring(way, FACES[f].1, middle),
            (Some(f), _) => bring_level(way, FACES[f].1, middle),
            (_, k) => {
                let k = k.unwrap_or(0);
                // An axis of a cylinder has no beginning, so it goes the shorter way.
                let sign = if to.is_none() && way[k] < 0.0 { -1.0 } else { 1.0 };
                let goal = std::array::from_fn(|i| if i == k { sign } else { 0.0 });
                if k == 2 { bring(way, goal, middle) } else { bring_level(way, goal, middle) }
            }
        };
        let degrees = ((by.r[0][0] + by.r[1][1] + by.r[2][2] - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees();
        *told.lock().unwrap_or_else(PoisonError::into_inner) = (degrees, rests.map(|r| (r.0, r.1)));
        let down = match rests {
            Some((_, _, on)) if face == Some(0) => shift([0.0, 0.0, -by.apply(on)[2]]),
            _ => Pose::default(),
        };
        Ok(down.after(&by).after(now))
    })?;
    let (degrees, rests) = told.into_inner().unwrap_or_else(PoisonError::into_inner);
    answer["turned_degrees"] = json!(round(degrees));
    (answer["points"], answer["sure_degrees"]) = (json!(rests.map(|r| r.0)), json!(rests.map(|r| round(r.1))));
    Ok(answer)
}

pub fn zero_takes() -> Value {
    object(json!({ "at": numbers(3, "x, y, z in mm, as the model stands now"), "version": typed("integer", "Of the model that place was chosen on, to be sure") }), &["at"])
}

pub fn zeroed(s: &mut State, _: &Path, p: &Value) -> Answer {
    movable(s)?;
    if p["version"].as_u64().is_some_and(|v| !s.joining.stands(v)) {
        return no(Kind::Conflict, STALE, "It was moved or is another scan now; choose the place again");
    }
    let Some(at) = point::<3>(&p["at"]) else { return no(Kind::Bad, "This is not a place", "x, y, z in mm") };
    let place = shift(at.map(|v| -v)).after(&s.joining.finish.placing.now());
    put(s, "Zero point", place)
}

pub fn undone(s: &mut State, _: &Path, _: &Value) -> Answer {
    movable(s)?;
    if !s.joining.finish.placing.undo() {
        return no(Kind::Conflict, "The scan was not moved", "");
    }
    s.joining.stand();
    Ok(s.joining.finish.placing.told())
}

pub fn redone(s: &mut State, _: &Path, _: &Value) -> Answer {
    movable(s)?;
    if !s.joining.finish.placing.redo() {
        return no(Kind::Conflict, "There is no move to do again", "");
    }
    s.joining.stand();
    Ok(s.joining.finish.placing.told())
}

pub fn reset(s: &mut State, _: &Path, _: &Value) -> Answer {
    movable(s)?;
    put(s, "Back to how it was levelled", Pose::default())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::calibration::mul;
    use crate::commands::tests::Rig;
    use crate::finish::Finish;
    use crate::parts::next_version;
    use crate::placing::tests::near;

    /// With the plate, which is 40 mm wide at height 10 from x 100 and y 100 on, in parts.
    fn rig(name: &str) -> Rig {
        let rig = Rig::new(name);
        let plate = crate::picture::tests::plate();
        let mut m = Model::finished(Mesh { corners: plate.mesh().corners.clone(), triangles: plate.mesh().triangles.clone() }, 1.0, Pose::default(), next_version());
        m.frames = 1;
        rig.shared.lock().joining.model = Some(Arc::new(m));
        rig
    }

    fn model(rig: &Rig) -> Arc<Model> {
        rig.shared.lock().joining.model.clone().unwrap()
    }

    fn vec(v: &Value) -> Vec3 {
        point(v).unwrap()
    }

    fn corners(m: &Model) -> Vec<Vec3> {
        m.mesh().corners.iter().map(|c| m.level.apply(position(c, m.spacing))).collect()
    }

    #[test]
    fn a_scan_is_centred_moved_and_turned_without_being_built_anew() {
        let rig = rig("position");
        let run = |id: &str, p: Value| rig.run(id, p, false);
        let (first, whole) = (model(&rig), corners(&model(&rig)));
        let size = |ends: [Vec3; 2]| run("model.measure", json!({ "points": ends })).unwrap();
        let ends = [[100.0, 100.0, 10.0], [130.0, 140.0, 10.0]];
        assert_eq!(size(ends)["distance_mm"], 50.0);

        let v = run("scan.position", json!({})).unwrap();
        assert!(v["placed"] == false && vec(&v["middle_mm"]) == [120.0, 120.0, 10.0] && vec(&v["size_mm"]) == [40.0, 40.0, 0.0] && v["undo"].is_null(), "{v}");
        let v = run("scan.centre", json!({})).unwrap();
        assert!(v["placed"] == true && v["undo"] == "Centred");
        assert_eq!(vec(&run("scan.position", json!({})).unwrap()["middle_mm"]), [0.0; 3]);
        // Once more changes nothing.
        let version = model(&rig).version;
        run("scan.centre", json!({})).unwrap();
        assert_eq!(model(&rig).version, version);
        run("scan.move", json!({ "x": 7, "z": 3.5 })).unwrap();
        run("scan.turn", json!({ "about": "z", "degrees": 90 })).unwrap();
        run("scan.turn", json!({ "about": "x", "degrees": -30, "around": "zero" })).unwrap();

        // The same parts, and the same triangles, standing somewhere else.
        let now = model(&rig);
        assert!(now.version > first.version && now.epoch == first.epoch && now.parts.len() == first.parts.len());
        assert!(now.parts.iter().zip(&first.parts).all(|(a, b)| Arc::ptr_eq(a, b)) && std::ptr::eq(now.mesh(), first.mesh()));
        assert!(!rig.shared.lock().joining.stands(first.version) && rig.shared.lock().joining.stands(now.version) && rig.shared.lock().joining.ready());
        // The corner at x 100, y 100 goes to -20, -20, then 7 along x, a quarter round the middle
        // at 7, 0, and is tilted.
        let (s, c) = (-30f64).to_radians().sin_cos();
        let to = |p: Vec3| { let (x, y, z) = (7.0 - (p[1] - 120.0), p[0] - 120.0, 3.5); [x, y * c - z * s, y * s + z * c] };
        assert!(whole.iter().zip(corners(&now)).all(|(p, q)| near(to(*p), q)));
        let v = size(ends.map(to));
        assert!((v["distance_mm"].as_f64().unwrap() - 50.0).abs() < 0.002 && v["moved_mm"] == json!([0.0, 0.0]), "{v}");
        // Files have it there.
        let file = rig.folder.join("moved.stl");
        run("model.export", json!({ "format": "stl", "path": file })).unwrap();
        let stl = std::fs::read(&file).unwrap();
        let number = |at: usize| f64::from(f32::from_le_bytes(stl[at..at + 4].try_into().unwrap()));
        let saved: Vec<Vec3> = stl[84..].chunks_exact(50).enumerate().flat_map(|(n, _)| [0, 1, 2].map(|k| std::array::from_fn(|i| number(84 + n * 50 + 12 + k * 12 + i * 4)))).collect();
        assert_eq!(saved.len(), 3 * 40 * 40 * 2);
        for k in 0..3 {
            let most = |all: &[Vec3], way: f64| all.iter().map(|p| p[k] * way).fold(f64::MIN, f64::max);
            let moved: Vec<Vec3> = whole.iter().map(|p| to(*p)).collect();
            assert!([1.0, -1.0].into_iter().all(|way| (most(&saved, way) - most(&moved, way)).abs() < 1e-3));
        }

        // Back step by step, on again, and back to where it was in one.
        for (redo, undo) in [("Turned -30° about x", "Turned 90° about z"), ("Turned 90° about z", "Moved by 7, 0, 3.5 mm"), ("Moved by 7, 0, 3.5 mm", "Centred")] {
            let v = run("scan.position_undo", json!({})).unwrap();
            assert!(v["undo"] == undo && v["redo"] == redo, "{v}");
        }
        let v = run("scan.position_undo", json!({})).unwrap();
        assert!(v["placed"] == false && v["undo"].is_null() && corners(&model(&rig)) == whole);
        assert!(run("scan.position_undo", json!({})).is_err());
        for _ in 0..4 {
            run("scan.position_redo", json!({})).unwrap();
        }
        assert!(run("scan.position_redo", json!({})).is_err() && model(&rig).level == now.level);
        assert_eq!(run("scan.position_reset", json!({})).unwrap()["placed"], false);
        assert!(corners(&model(&rig)) == whole);
        run("scan.position_undo", json!({})).unwrap();
        assert!(model(&rig).level == now.level);

        run("scan.position_reset", json!({})).unwrap();
        let at = model(&rig).version;
        run("scan.zero", json!({ "at": [100, 140, 10], "version": at })).unwrap();
        assert!(corners(&model(&rig)).iter().any(|p| near(*p, [0.0; 3])));
        assert_eq!(run("scan.zero", json!({ "at": [0, 0, 0], "version": at })).unwrap_err().why, STALE);
        rig.shared.lock().joining.on = true;
        for id in ["scan.centre", "scan.position_undo", "scan.position_reset"] {
            assert_eq!(run(id, json!({})).unwrap_err().hint, "scan.pause");
        }
        // A new scan stands where it was begun.
        rig.shared.update(|s| { s.joining.on = false; s.begin(); });
        assert!(rig.shared.lock().joining.finish.placing == Default::default() && run("scan.centre", json!({})).is_err());
    }

    /// As the handle in the window does it.
    #[test]
    fn a_scan_is_turned_about_a_place_and_moved_in_one_step() {
        let rig = rig("position-at");
        let run = |id: &str, p: Value| rig.run(id, p, false);
        run("scan.move", json!({ "y": -40 })).unwrap();
        let (before, version) = (corners(&model(&rig)), model(&rig).version);
        let v = run("scan.turn", json!({ "about": "z", "degrees": 90, "at": [100, 60, 5], "version": version, "x": 1, "z": 2 })).unwrap();
        assert_eq!(v["undo"], "Turned 90° about z and moved");
        let to = |p: Vec3| [100.0 - (p[1] - 60.0) + 1.0, 60.0 + (p[0] - 100.0), p[2] + 2.0];
        assert!(before.iter().zip(corners(&model(&rig))).all(|(p, q)| near(to(*p), q)));
        // That place was pressed on the scan as it stood before.
        assert_eq!(run("scan.turn", json!({ "about": "z", "degrees": 5, "at": [0, 0, 0], "version": version })).unwrap_err().why, STALE);
        assert!(run("scan.turn", json!({ "about": "z", "degrees": 5, "at": [0, 0, 0], "around": "zero" })).is_err());
        let v = run("scan.position_undo", json!({})).unwrap();
        assert_eq!(v["undo"], "Moved -40 mm along y");
        assert!(before.iter().zip(corners(&model(&rig))).all(|(p, q)| near(*p, q)));
    }

    #[test]
    fn no_command_speaks_of_the_levelled_space() {
        for c in COMMANDS {
            let said = format!("{} {} {}", c.doc, (c.takes)(), (c.gives)());
            assert!(!["levelled space", "levelled model"].iter().any(|w| said.contains(w)), "{}", c.id);
        }
    }

    /// Two scans with the same mesh, the second one moved, and where it was moved to.
    fn still_and_moved(name: &str) -> ([Rig; 2], Pose) {
        let rigs = ["still", "moved"].map(|one| {
            let rig = Rig::new(&format!("{name}-{one}"));
            crate::commands::editing::tests::with_mesh(&rig);
            rig
        });
        rigs[1].run("scan.turn", json!({ "about": "x", "degrees": 90, "around": "zero" }), false).unwrap();
        rigs[1].run("scan.move", json!({ "x": 300, "y": -40, "z": 7 }), false).unwrap();
        let place = rigs[1].shared.lock().joining.finish.placing.now();
        (rigs, place)
    }

    /// Numbers are told with two digits or more.
    fn close(p: Vec3, q: Vec3) -> bool {
        (0..3).all(|k| (p[k] - q[k]).abs() < 0.03)
    }

    #[test]
    fn a_moved_mesh_is_edited_where_it_is_shown() {
        let (rigs, place) = still_and_moved("position-edit");
        // The same on both, each where it stands.
        let both = |id: &str, p: &dyn Fn(&Pose) -> Value| [(&rigs[0], Pose::default()), (&rigs[1], place)].map(|(rig, at)| rig.run(id, p(&at), false).unwrap_or_else(|e| panic!("{id}: {}", e.why)));
        let same = |id: &str, what: &str, p: &dyn Fn(&Pose) -> Value| {
            let [a, b] = both(id, p);
            assert!(a[what] == b[what] && a[what].as_u64().is_some_and(|n| n > 0), "{id} {}: {a} {b}", p(&place));
            a[what].clone()
        };
        let middle = [0.0, 50.0, 55.0];
        for (by, more) in [("near", json!({ "radius_mm": 5 })), ("flat", json!({ "degrees": 3 })), ("smooth", json!({})), ("piece", json!({})), ("color", json!({}))] {
            same("mesh.select", "chosen", &|at| { let mut p = json!({ "by": by, "points": [at.apply(middle)] }); p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); p });
        }
        same("mesh.select", "chosen", &|at| {
            let ends = [[-20.0, 30.0, 0.0], [0.0, 60.0, 100.0]].map(|p| at.apply(p));
            let end = |f: fn(f64, f64) -> f64| -> Vec3 { std::array::from_fn(|k| f(ends[0][k], ends[1][k])) };
            json!({ "by": "box", "low_mm": end(f64::min), "high_mm": end(f64::max) })
        });
        let view: [f64; 16] = std::array::from_fn(|i| match i { 0 | 5 => 0.01, 10 => 0.001, 15 => 1.0, _ => 0.0 });
        same("mesh.select", "chosen", &|at| json!({ "by": "outline", "view": placing::view_before(&view, &at.inverse()), "outline": [[-0.2, 0.3], [0.2, 0.3], [0.2, 0.6]], "through": true }));

        same("mesh.brush", "before", &|at| json!({ "does": "push", "mm": 1, "radius_mm": 6, "points": [at.apply([-25.0, 40.0, 55.0]), at.apply([-25.0, 60.0, 55.0])] }));
        same("mesh.select", "chosen", &|at| json!({ "by": "near", "points": [at.apply(middle)], "radius_mm": 8, "through": true }));
        same("mesh.delete", "triangles", &|_| json!({}));
        let [a, b] = both("mesh.problems", &|_| json!({ "what": "hole" }));
        assert!(a["holes"] == 2 && b["holes"] == 2);
        for k in 0..2 {
            assert!(close(place.apply(vec(&a["list"][k]["at"])), vec(&b["list"][k]["at"])), "{a} {b}");
        }
        same("mesh.bridge", "triangles", &|at| json!({ "from": at.apply([-10.0, 50.0, 55.0]), "to": at.apply([10.0, 50.0, 55.0]) }));
        same("mesh.fill", "triangles", &|at| json!({ "at": at.apply([0.0, 60.0, 55.0]) }));
        // What was along y is upright now.
        let sizes = [(&rigs[0], "y"), (&rigs[1], "z")].map(|(rig, along)| vec(&rig.run("mesh.scale", json!({ "to_mm": 50, "along": along }), false).unwrap()["size_mm"]));
        assert!((sizes[0][1] - 50.0).abs() < 0.03 && close([sizes[0][0], sizes[0][2], sizes[0][1]], sizes[1]), "{sizes:?}");
    }

    #[test]
    fn a_moved_scan_is_measured_where_it_is_shown() {
        let (rigs, place) = still_and_moved("position-measure");
        let both = |id: &str, p: &dyn Fn(&Pose) -> Value| [(&rigs[0], Pose::default()), (&rigs[1], place)].map(|(rig, at)| rig.run(id, p(&at), false).unwrap_or_else(|e| panic!("{id}: {}", e.why)));
        let along = |p: &Value, q: &Value| close(place.apply(vec(p)), vec(q));
        let [a, b] = both("model.measure", &|at| json!({ "points": [at.apply([-30.0, 30.0, 55.0]), at.apply([10.0, 60.0, 55.0])] }));
        assert!((a["distance_mm"].as_f64().unwrap() - b["distance_mm"].as_f64().unwrap()).abs() < 0.03 && (0..2).all(|k| along(&a["points"][k], &b["points"][k])), "{a} {b}");
        let fitted = both("shape.fit", &|at| json!({ "kind": "plane", "points": [at.apply([120.0, 121.0, 11.0])] }));
        let listed = both("shape.list", &|_| json!({})).map(|v| v["shapes"][0].clone());
        for [a, b] in [fitted, listed] {
            assert!(along(&a["at"], &b["at"]) && close(mul(&place.r, vec(&a["facing"])), vec(&b["facing"])) && a["points"] == b["points"], "{a} {b}");
        }
        for rig in &rigs {
            let mut s = rig.shared.lock();
            let version = s.joining.model.as_ref().unwrap().version;
            s.joining.thin = Some(Arc::new(crate::thin::Thin { version, ..Default::default() }));
        }
        let [a, b] = both("model.report", &|_| json!({})).map(|v| v["lines"].as_array().unwrap().iter().find(|l| l["id"] == "mesh").unwrap()["at"].clone());
        assert!(along(&a, &b), "{a} {b}");
    }

    #[test]
    fn cuts_stay_on_the_scan_when_it_is_moved() {
        let rig = rig("position-cuts");
        let run = |id: &str, p: Value| rig.run(id, p, false).unwrap();
        // What is left of the plate, in the space the program levelled it in.
        let places = || {
            let j = &rig.shared.lock().joining;
            let m = j.model.as_ref().unwrap();
            let mesh = Finish { points: true, ..j.finish.clone() }.build(m.mesh().corners.clone(), m.spacing, &m.base, false);
            mesh.positions(m.spacing)
        };
        let left = || places().into_iter().map(|p| (p[0] as i32, p[1] as i32)).collect::<Vec<_>>();
        let half = json!([[0, 0], [100, 0], [100, 200], [0, 200]]);
        let cut = |outline: &Value| {
            let picture = run("model.picture", json!({ "from": "top", "size": [200, 200] }))["picture"].clone();
            run("model.cut", json!({ "picture": picture, "outline": outline }));
            picture
        };
        cut(&half);
        let first = left();
        assert!(first.iter().all(|p| p.0 >= 120) && first.len() > 41 * 15);
        // The model has the cut in it from here on, as if it had been built.
        rig.shared.update(|s| {
            let m = s.joining.model.take().unwrap();
            let mut new = m.standing(&m.place);
            new.finish = s.joining.finish.clone();
            s.joining.model = Some(Arc::new(new));
        });
        run("scan.move", json!({ "x": 300, "y": -40 }));
        let old = run("model.picture", json!({ "from": "top", "size": [200, 200] }))["picture"].clone();
        run("scan.turn", json!({ "about": "z", "degrees": 90 }));
        assert_eq!(left(), first);
        // A quarter further round, what is on the left now was at the top before. Nothing lies
        // behind the plate, so it is the same when only what is seen goes.
        let picture = run("model.picture", json!({ "from": "top", "size": [200, 200] }))["picture"].clone();
        run("model.cut", json!({ "picture": picture, "outline": half, "only_seen": true, "open": [0, 0, 1, 500] }));
        let seen = left();
        rig.shared.update(|s| drop(s.joining.finish.cuts.pop()));
        assert_eq!(left(), first);
        cut(&half);
        let second = left();
        assert_eq!(seen, second);
        assert!(second.len() < first.len() * 6 / 10 && second.iter().all(|p| p.0 >= 120 && p.1 <= 121), "{} of {}: {second:?}", second.len(), first.len());
        // A brush paints on the scan where it is now.
        let (before, now) = (places(), rig.shared.lock().joining.finish.placing.now());
        let spot = before[before.len() / 2];
        run("model.cut", json!({ "strokes": [{ "radius_mm": 3.5, "line": [now.apply(spot)] }] }));
        let far = |p: &&Vec3| (0..3).map(|k| (p[k] - spot[k]).powi(2)).sum::<f64>().sqrt() > 3.5;
        let painted = places();
        assert!(painted.len() < before.len() && painted == before.iter().filter(far).copied().collect::<Vec<_>>(), "{} of {}", painted.len(), before.len());
        run("scan.position_reset", json!({}));
        assert_eq!(places(), painted);
        // What was drawn before it was moved is not for where it is now.
        assert_eq!(rig.run("model.cut", json!({ "picture": old, "outline": half }), false).unwrap_err().why, STALE);
    }

    #[test]
    fn the_mesh_goes_along_with_what_was_done_to_it() {
        let rig = Rig::new("position-mesh");
        crate::commands::editing::tests::with_mesh(&rig);
        let run = |id: &str, p: Value| rig.run(id, p, false).unwrap();
        let mesh = || rig.shared.lock().joining.made.clone().unwrap().model.clone();
        // The same place on the scan, where it is now.
        let here = |p: Vec3| mesh().place.apply(p);
        let near_it = |p: Vec3| json!({ "by": "near", "points": [here(p)], "radius_mm": 5 });
        let chosen = run("mesh.select", near_it([-10.0, 50.0, 55.0]))["chosen"].clone();
        assert!(chosen.as_u64().unwrap() > 300);
        run("mesh.delete", json!({}));
        let holes = || {
            let v = run("mesh.problems", json!({ "what": "hole" }));
            let at = |v: &Value| v.as_array().unwrap().iter().map(|h| vec(&h["at"])).collect::<Vec<_>>();
            let shown = at(&rig.shared.lock().joining.editing.problems()["list"]);
            (at(&v["list"]), shown)
        };
        let (before, _) = holes();
        run("scan.move", json!({ "x": 25 }));
        run("scan.turn", json!({ "about": "x", "degrees": 90 }));
        let close = |a: Vec3, b: Vec3| (0..3).all(|k| (a[k] - b[k]).abs() < 0.02);
        // Those that are marked in the window have gone along already.
        let marked = rig.shared.lock().joining.editing.problems();
        assert!(!before.is_empty() && marked["list"].as_array().unwrap().iter().zip(&before).all(|(m, b)| close(vec(&m["at"]), here(*b))), "{marked}");
        let (now, _) = holes();
        assert!(before.len() == now.len() && before.iter().zip(&now).all(|(a, b)| close(here(*a), *b)), "{before:?} {now:?}");
        // Chosen in the same place it is the same, and the hole closes there.
        assert_eq!(run("mesh.select", near_it([10.0, 50.0, 55.0]))["chosen"], { run("scan.position_undo", json!({})); run("mesh.select", near_it([10.0, 50.0, 55.0]))["chosen"].clone() });
        run("scan.position_redo", json!({}));
        let level = mesh().level;
        run("mesh.undo", json!({}));
        assert!(mesh().level == level && mesh().triangles == 149 * 149 * 2);
        run("scan.position_reset", json!({}));
        run("mesh.redo", json!({}));
        assert_eq!(mesh().place, Pose::default());
        // Each has a later number than the one before.
        let versions: Vec<u64> = ["scan.position_undo", "scan.position_redo", "scan.position_undo"].into_iter().map(|id| { run(id, json!({})); mesh().version }).collect();
        assert!(versions.is_sorted() && versions[0] < versions[1] && versions[1] < versions[2]);
        // On disk the mesh stays as the program levelled it, or it would not fit its frames.
        let made = rig.shared.lock().joining.made.clone().unwrap();
        made.save(&rig.folder.join("scans/one")).unwrap();
        let read = crate::make::Made::load(&rig.folder.join("scans/one"), Vec::new()).unwrap().unwrap();
        assert!(read.model.level == made.model.base && made.model.level != made.model.base);
    }

    #[test]
    fn stray_points_and_the_table_do_not_count() {
        let at = |v: f64| (v * 32.0) as u32;
        let corner = |x: f64, y: f64, z: f64| [at(x) | at(y) << 16, at(z) | 0x8080 << 16, 0x00_00ff, 40];
        // A table, a block on it from x 100 to 120 and y 50 to 60, 8 to 30 high, and a few specks.
        let mut all: Vec<_> = (0..200 * 200).map(|i| corner(f64::from(i % 200), f64::from(i / 200), 8.0)).collect();
        for z in 8..=30 {
            for k in 0..=20 {
                let k = f64::from(k);
                all.extend([corner(100.0 + k, 50.0, f64::from(z)), corner(100.0 + k, 60.0, f64::from(z)), corner(100.0, 50.0 + k / 2.0, f64::from(z))]);
            }
        }
        all.extend([corner(180.0, 180.0, 90.0), corner(180.0, 181.0, 90.0)]);
        let level = shift([0.0, 0.0, -8.0]);
        let m = Model::finished(Mesh { corners: all, triangles: Vec::new() }, 1.0, level, 1);
        let [low, high] = around(&m, true).unwrap();
        assert!(near([low[0], low[1], 0.0], [100.0, 50.0, 0.0]) && near([high[0], high[1], high[2]], [120.0, 60.0, 22.0]) && low[2] < 5.0, "{low:?} {high:?}");
        // It stays on its table then.
        assert_eq!(centre([low, high], &Pose::default(), true, Height::Stand), [-110.0, -55.0, 0.0]);
        assert!(around(&m, false).unwrap()[0][0] == 0.0);
    }

    #[test]
    fn shapes_fitted_to_the_scan_go_along() {
        let rig = rig("position-shapes");
        let run = |id: &str, p: Value| rig.run(id, p, false).unwrap();
        let before = run("shape.fit", json!({ "kind": "plane", "points": [[120, 120, 10]] }));
        run("scan.centre", json!({}));
        run("scan.turn", json!({ "about": "x", "degrees": 90, "around": "zero" }));
        run("scan.move", json!({ "x": 7 }));
        let seen = rig.seen()["scan"]["inspect"].clone();
        let now = &seen["shapes"][0];
        // Nothing has to be measured again for it, and its size is the same.
        assert!(seen["current"] == true && now["points"] == before["points"] && now["size_mm"] == before["size_mm"], "{seen}");
        assert!(near(vec(&now["at"]), [7.0, 0.0, 0.0]) && near(vec(&now["facing"]), [0.0, -1.0, 0.0]), "{now}");
        // Another one is laid where the scan is now.
        let other = run("shape.fit", json!({ "kind": "plane", "points": [[7, 0, 0]] }));
        assert!(near(vec(&other["at"]), [7.0, 0.0, 0.0]) && other["points"] == before["points"], "{other}");
    }

    /// A point of a wall, which faces sideways, 200 further along each axis.
    fn corner(p: Vec3, n: [f32; 2]) -> crate::volume::Corner {
        let [a, b, c] = p.map(|v| ((v + 200.0) * 32.0).round() as u32);
        let fold = |v: f32| ((v / (n[0].abs() + n[1].abs()) / 2.0 + 0.5) * 255.0).round() as u32;
        [a | b << 16, c | fold(n[0]) << 16 | fold(n[1]) << 24, 0x00_00ff, 40]
    }

    #[test]
    fn a_face_becomes_the_bottom_or_the_front() {
        let rig = rig("position-face");
        let run = |id: &str, p: Value| rig.run(id, p, false);
        // The plate faces up at height 10. As the bottom it faces down and lies at 0.
        let v = run("scan.axes", json!({ "at": [120, 120, 10], "face": "bottom" })).unwrap();
        assert!(v["undo"] == "Set the bottom" && v["turned_degrees"] == 180.0 && v["points"] == 41 * 41 && v["sure_degrees"].as_f64().unwrap() < 0.1, "{v}");
        let m = model(&rig);
        assert!(corners(&m).iter().all(|c| c[2].abs() < 1e-6) && near(mul(&m.level.r, [0.0, 0.0, 1.0]), [0.0, 0.0, -1.0]));
        // It was turned about its middle.
        let at = run("scan.position", json!({})).unwrap();
        assert!(near(vec(&at["middle_mm"]), [120.0, 120.0, 0.0]), "{at}");
        // Standing up as the front, its middle stays where it was.
        run("scan.axes", json!({ "at": at["middle_mm"], "face": "front" })).unwrap();
        assert!(near(mul(&model(&rig).level.r, [0.0, 0.0, 1.0]), [0.0, -1.0, 0.0]));
        // From there to the right side it is only turned about z.
        let v = run("scan.axes", json!({ "at": [120, 120, 0], "face": "right" })).unwrap();
        assert!(near(mul(&model(&rig).level.r, [0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]) && v["turned_degrees"] == 90.0, "{v}");
        // All of it is steps like any other.
        for _ in 0..3 {
            run("scan.position_undo", json!({})).unwrap();
        }
        assert!(model(&rig).place == Pose::default());

        // An edge points from its beginning to its end.
        let v = run("scan.axes", json!({ "at": [100, 100, 10], "to": [100, 140, 10], "along": "x" })).unwrap();
        assert!(near(mul(&model(&rig).level.r, [0.0, 1.0, 0.0]), [1.0, 0.0, 0.0]) && v["points"].is_null() && v["undo"] == "Laid along x", "{v}");

        for (p, kind) in [
            (json!({ "at": [120, 120, 10] }), Kind::Bad),
            (json!({ "at": [120, 120, 10], "face": "top", "along": "x" }), Kind::Bad),
            (json!({ "at": [120, 120, 10], "face": "top", "to": [0, 0, 0] }), Kind::Bad),
            (json!({ "at": [120, 120, 10], "to": [120, 120, 10.5], "along": "x" }), Kind::Bad),
            (json!({ "at": [500, 120, 10], "face": "top" }), Kind::Conflict),
            (json!({ "at": [120, 120, 10], "along": "x" }), Kind::Conflict),
            (json!({ "at": [120, 120, 10], "face": "top", "version": 1 }), Kind::Conflict),
        ] {
            let before = model(&rig).version;
            assert!(run("scan.axes", p.clone()).unwrap_err().kind == kind && model(&rig).version == before, "{p}");
        }
    }

    #[test]
    fn a_cylinder_is_laid_along_an_axis() {
        let rig = rig("position-cylinder");
        // Of 10 mm radius and 60 mm long, leaning by 20 degrees.
        let lean = turn(0, 20.0, [0.0; 3]);
        let all = (0..120).flat_map(|z| (0..120).map(move |k| (f64::from(z) / 2.0, f64::from(k).mul_add(3.0, 0.0).to_radians())))
            .map(|(z, a)| corner([10.0 * a.cos(), 10.0 * a.sin(), z], [a.cos() as f32, a.sin() as f32])).collect();
        let mut m = Model::finished(Mesh { corners: all, triangles: Vec::new() }, 1.0, lean.after(&shift([-200.0; 3])), next_version());
        m.frames = 1;
        rig.shared.lock().joining.model = Some(Arc::new(m));
        let way = |rig: &Rig| mul(&model(rig).level.r, [0.0, 0.0, 1.0]);
        let on = |rig: &Rig| model(rig).level.apply([210.0, 200.0, 230.0]);
        let close = |a: Vec3, b: Vec3| (0..3).all(|k| (a[k] - b[k]).abs() < 0.003);
        let v = rig.run("scan.axes", json!({ "at": on(&rig), "along": "z" }), false).unwrap();
        assert!(close(way(&rig), [0.0, 0.0, 1.0]) && (v["turned_degrees"].as_f64().unwrap() - 20.0).abs() < 0.2, "{v} {:?}", way(&rig));
        // It stands, so it has to be laid down for this.
        rig.run("scan.axes", json!({ "at": on(&rig), "along": "y" }), false).unwrap();
        assert!(close(way(&rig).map(f64::abs), [0.0, 1.0, 0.0]), "{:?}", way(&rig));
        rig.run("scan.axes", json!({ "at": on(&rig), "along": "x" }), false).unwrap();
        assert!(close(way(&rig).map(f64::abs), [1.0, 0.0, 0.0]), "{:?}", way(&rig));
    }

    #[test]
    fn a_block_is_squared_with_its_long_side_along_x() {
        // The walls of a block of 30 x 80 mm, 12 mm high.
        let mut all = Vec::new();
        let by = turn(2, 25.0, [0.0; 3]);
        for z in 0..24 {
            for (side, k) in (0..4).flat_map(|s| (0..[160, 60][s % 2]).map(move |k| (s, k))) {
                let (k, z) = (f64::from(k) / 2.0, f64::from(z) / 2.0);
                let (p, n) = [([0.0, k, z], [-1.0, 0.0, 0.0]), ([k, 80.0, z], [0.0, 1.0, 0.0]), ([30.0, k, z], [1.0, 0.0, 0.0]), ([k, 0.0, z], [0.0, -1.0, 0.0])][side];
                let n = mul(&by.r, n);
                all.push(corner(by.apply(p), [n[0] as f32, n[1] as f32]));
            }
        }
        let m = Model::finished(Mesh { corners: all, triangles: Vec::new() }, 1.0, shift([-200.0; 3]), 1);
        let degrees = square(&m, false).unwrap();
        assert!((degrees - 65.0).abs() < 0.3, "{degrees}");
        let m = m.standing(&turn(2, degrees, [0.0; 3]));
        let [low, high] = around(&m, false).unwrap();
        assert!((high[0] - low[0] - 80.0).abs() < 0.5 && (high[1] - low[1] - 30.0).abs() < 0.5 && square(&m, false).unwrap().abs() < 0.1);
    }

    /// With real scans: folders with a copy of a mesh.bin each, in the folder EINSTAR_MESHES names.
    #[test]
    #[ignore]
    fn real_scans_are_centred() {
        let Ok(folder) = std::env::var("EINSTAR_MESHES") else { return println!("not tested: no folder") };
        for dir in std::fs::read_dir(folder).unwrap().flatten() {
            let m = crate::make::Made::load(&dir.path(), Vec::new()).unwrap().unwrap().model;
            for table in [false, true] {
                let bounds = around(&m, table).unwrap();
                let all = corners(&m);
                let outer: [Vec3; 2] = [f64::min, f64::max].map(|f| std::array::from_fn(|k| all.iter().map(|p| p[k]).reduce(f).unwrap()));
                println!("{} table {table}: {bounds:.1?}\n    all {outer:.1?}, to centre {:.1?}, to square {:.1?}", dir.path().display(), centre(bounds, &Pose::default(), true, Height::Stand), square(&m, table));
            }
        }
    }

    /// How long it takes with a big one, on the processor.
    #[test]
    fn a_big_scan_is_moved_at_once() {
        let m = Model::finished(crate::edit::tests::sheet(1500), 0.1, Pose::default(), 1);
        let begun = Instant::now();
        let bounds = around(&m, true).unwrap();
        let looked = begun.elapsed();
        let begun = Instant::now();
        let moved = m.standing(&shift([1.0, 2.0, 3.0]));
        let took = begun.elapsed();
        let begun = Instant::now();
        square(&m, true);
        println!("{} corners: looked at in {looked:?}, moved in {took:?}, squared in {:?}, {bounds:?}", m.corners, begun.elapsed());
        assert!(moved.bounds.is_some());
    }
}
