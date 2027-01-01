//! The commands that clean the points: small pieces that lie apart are found, shown, and deleted.

use std::sync::Arc;

use super::*;
use crate::compare::Basis;
use crate::stray::Stray;

pub fn find_takes() -> Value {
    object(
        json!({
            "mm": number(0.01, 1000.0, "Pieces smaller than this across; 5 unless given"),
            "hide": typed("boolean", "Instead: no longer marks those found last"),
            "most": whole(0, 2000, "How many to list; 20 unless given"),
        }),
        &[],
    )
}

pub fn find_gives() -> Value {
    at_least(json!({
        "pieces": typed("integer", "How many"), "points": typed("integer", "How many points they have together"),
        "list": list(at_least(json!({ "at": numbers(3, "Where, in the levelled space"), "mm": typed("number", "Across it"), "points": { "type": "integer" } })), 0, 2000, "Those with the most points first"),
    }))
}

pub fn find(env: &Env, p: &Value) -> Answer {
    if p["hide"] == true {
        env.shared.update(|s| s.joining.stray = None);
        return Ok(json!({ "pieces": 0, "points": 0, "list": [] }));
    }
    let able = |s: &State| {
        changeable(s)?;
        if s.joining.on { no(Kind::Conflict, "Small pieces are looked for in a scan that is not growing. Pause it first", "scan.pause") } else { Ok(()) }
    };
    able(&env.shared.lock())?;
    catch_up(env)?;
    let (model, basis) = {
        let model = env.shared.model();
        let s = env.shared.lock();
        able(&s)?;
        let Some(model) = model.filter(|m| s.joining.model.as_ref().is_some_and(|now| now.version == m.version)) else { return no(Kind::Conflict, BUILDS, WAIT) };
        (model, Basis::of(&s.joining))
    };
    if model.mesh().corners.is_empty() {
        return no(Kind::Conflict, EMPTY, EMPTY_HINT);
    }
    let found = Stray::find(&model.mesh().corners, model.spacing, &model.level, p["mm"].as_f64().unwrap_or(5.0), model.version, basis);
    let Some(found) = found else { return no(Kind::Bad, "Pieces under this size are a large part of the scan. Choose a smaller size", "mm") };
    called_off(env)?;
    let answer = json!({ "pieces": found.pieces.len(), "points": found.points, "list": found.list(p["most"].as_u64().unwrap_or(20) as usize) });
    env.shared.update(|s| s.joining.stray = Some(Arc::new(found)));
    Ok(answer)
}

pub fn delete_gives() -> Value {
    at_least(json!({ "cuts": typed("integer", "How many cuts there are now; this is the last"), "pieces": typed("integer", "How many went"), "points": typed("integer", "How many points") }))
}

pub fn delete(s: &mut State, _: &Path, _: &Value) -> Answer {
    changeable(s)?;
    let j = &mut s.joining;
    let Some(found) = j.stray.clone() else { return no(Kind::Conflict, "No small pieces have been looked for", "model.stray") };
    if !j.stray_now() {
        return no(Kind::Conflict, "The scan has changed since. Look for small pieces again", "model.stray");
    }
    if found.pieces.is_empty() {
        return no(Kind::Conflict, "There are no pieces of this size to delete", "model.stray with a larger mm");
    }
    j.finish.cuts.push(Cut::Pieces(found.places()));
    j.stray = None;
    Ok(json!({ "cuts": j.finish.cuts.len(), "pieces": found.pieces.len(), "points": found.points }))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::commands::tests::Rig;
    use crate::parts::Model;

    /// The plate, with a crumb of four points above it and a lone one.
    pub fn littered(version: u64) -> Model {
        let plate = crate::picture::tests::plate();
        let mut mesh = crate::mesh::Mesh { corners: plate.mesh().corners.clone(), triangles: Vec::new() };
        let at = |v: u32| v * 32;
        for (x, y, z) in [(110, 110, 30), (111, 110, 30), (110, 111, 30), (111, 111, 30), (130, 130, 40)] {
            mesh.corners.push([at(x) | at(y) << 16, at(z) | 0x8080 << 16, 0xff, 40]);
        }
        mesh.corners.sort_by_key(crate::volume::cube_id);
        let mut model = Model::of(mesh, 1.0);
        (model.version, model.frames) = (version, 1);
        model
    }

    #[test]
    fn small_pieces_are_marked_deleted_and_brought_back() {
        let rig = Rig::new("stray");
        rig.shared.lock().joining.model = Some(Arc::new(littered(7)));
        assert_eq!(rig.run("model.delete_stray", json!({}), false).unwrap_err().hint, "model.stray");
        let v = rig.run("model.stray", json!({}), false).unwrap();
        assert_eq!((&v["pieces"], &v["points"], &v["list"][0]["points"]), (&json!(2), &json!(5), &json!(4)), "{v}");
        let seen = rig.seen()["scan"]["stray"].clone();
        assert_eq!((&seen["pieces"], &seen["mm"]), (&json!(2), &json!(5.0)));
        // A smaller size finds the lone point only.
        assert_eq!(rig.run("model.stray", json!({ "mm": 1 }), false).unwrap()["points"], 1);
        rig.run("model.stray", json!({ "hide": true }), false).unwrap();
        assert!(rig.seen()["scan"]["stray"].is_null());

        // What is cut away meanwhile makes the marks old.
        rig.run("model.stray", json!({}), false).unwrap();
        rig.run("model.table", json!({ "hide": true }), false).unwrap();
        assert!(rig.seen()["scan"]["stray"].is_null());
        assert!(rig.run("model.delete_stray", json!({}), false).unwrap_err().why.contains("changed since"));
        rig.run("model.table", json!({ "hide": false }), false).unwrap();

        let v = rig.run("model.delete_stray", json!({}), false).unwrap();
        assert_eq!((&v["cuts"], &v["points"]), (&json!(1), &json!(5)));
        let finish = rig.shared.lock().joining.finish.clone();
        let model = littered(7);
        let left = crate::finish::Finish { points: true, ..finish }.build(model.mesh().corners.clone(), 1.0, &model.level, false);
        assert_eq!(left.corners.len(), 41 * 41);
        assert!(rig.seen()["scan"]["stray"].is_null());
        assert_eq!(rig.run("model.uncut", json!({}), false).unwrap()["cuts"], 0);
    }
}
