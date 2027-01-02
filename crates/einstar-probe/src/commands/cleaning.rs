//! The commands that clean the points: small pieces that lie apart, and noise, are found, shown,
//! and deleted.

use std::sync::Arc;

use super::*;
use crate::compare::Basis;
use crate::stray::Stray;

pub fn find_takes() -> Value {
    object(
        json!({
            "what": choice(&["pieces", "noise"], "pieces: those that lie apart, which is used unless given. noise: points that stick out of the surface around them and were seen little"),
            "mm": number(0.01, 1000.0, "Pieces smaller than this across, 5 unless given; or noise that sticks out by more than this, half the scan's detail unless given"),
            "hide": typed("boolean", "Instead: no longer marks those found last"),
            "most": whole(0, 2000, "How many to list; 20 unless given"),
        }),
        &[],
    )
}

pub fn find_gives() -> Value {
    at_least(json!({
        "pieces": typed("integer", "How many"), "points": typed("integer", "How many points they have together"),
        "list": list(at_least(json!({ "at": numbers(3, "Where, as the scan is shown"), "mm": typed("number", "Across it"), "points": { "type": "integer" } })), 0, 2000, "Those with the most points first. Of noise each point, with how far it sticks out as mm, the furthest first"),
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
    // Like all cuts, what is deleted is kept as if the scan had not been moved.
    let (corners, mm) = (&model.mesh().corners, p["mm"].as_f64());
    let mut found = if p["what"] == "noise" {
        let Some(found) = Stray::noise(corners, model.spacing, &model.base, mm.unwrap_or(model.spacing / 2.0), model.version, basis) else {
            return no(Kind::Bad, "Too much of the scan sticks out by this. Choose a larger limit", "mm");
        };
        found
    } else {
        let Some(found) = Stray::find(corners, model.spacing, &model.base, mm.unwrap_or(5.0), model.version, basis) else {
            return no(Kind::Bad, "Pieces under this size are a large part of the scan. Choose a smaller size", "mm");
        };
        found
    };
    found.pieces.iter_mut().for_each(|p| p.at = model.place.apply(p.at));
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
    let Some(found) = j.stray.clone() else { return no(Kind::Conflict, "Nothing has been looked for that could go", "model.stray") };
    if !j.stray_now() {
        return no(Kind::Conflict, "The scan has changed since. Look for them again", "model.stray");
    }
    if found.pieces.is_empty() {
        return no(Kind::Conflict, "Nothing was found to delete", "model.stray with another mm");
    }
    j.finish.cuts.push(Cut::Pieces(found.places()));
    j.stray = None;
    Ok(json!({ "cuts": j.finish.cuts.len(), "pieces": found.pieces.len(), "points": found.points }))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::commands::tests::Rig;
    use crate::parts::{next_version, Model};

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
    fn small_pieces_of_a_moved_scan_are_where_they_are_seen() {
        let rig = Rig::new("stray-moved");
        rig.shared.lock().joining.model = Some(Arc::new(littered(next_version())));
        let list = |rig: &Rig| rig.run("model.stray", json!({}), false).unwrap()["list"].clone();
        let before = list(&rig);
        rig.run("scan.turn", json!({ "about": "z", "degrees": 90, "around": "zero" }), false).unwrap();
        rig.run("scan.move", json!({ "x": 1000 }), false).unwrap();
        assert!(rig.seen()["scan"]["stray"].is_null());
        let after = list(&rig);
        for k in 0..2 {
            let at = |v: &Value, i: usize| v[k]["at"][i].as_f64().unwrap();
            assert!((at(&after, 0) - (1000.0 - at(&before, 1))).abs() < 0.01 && (at(&after, 1) - at(&before, 0)).abs() < 0.01, "{before} {after}");
        }
        // What goes is the same as if it had not been moved.
        rig.run("model.delete_stray", json!({}), false).unwrap();
        let finish = rig.shared.lock().joining.finish.clone();
        let model = littered(7);
        assert_eq!(crate::finish::Finish { points: true, ..finish }.build(model.mesh().corners.clone(), 1.0, &model.base, false).corners.len(), 41 * 41);
    }

    #[test]
    fn noise_of_a_moved_scan_is_where_it_is_seen() {
        let little = |version| {
            let all = littered(version);
            let corners = all.mesh().corners.iter().map(|c| [c[0], c[1], c[2], if c[1] & 0xffff > 20 * 32 { c[3] & !0xff | 4 } else { c[3] }]).collect();
            let mut model = Model::of(crate::mesh::Mesh { corners, triangles: Vec::new() }, 1.0);
            (model.version, model.frames) = (version, 1);
            model
        };
        let rig = Rig::new("noise-moved");
        rig.shared.lock().joining.model = Some(Arc::new(little(next_version())));
        let list = |rig: &Rig| rig.run("model.stray", json!({ "what": "noise" }), false).unwrap();
        let before = list(&rig);
        rig.run("scan.turn", json!({ "about": "x", "degrees": 180, "around": "zero" }), false).unwrap();
        rig.run("scan.move", json!({ "x": 1000 }), false).unwrap();
        let after = list(&rig);
        let points = before["points"].as_u64().unwrap() as usize;
        assert!(points > 0 && after["points"] == before["points"]);
        let places = |v: &Value| { let mut all: Vec<[f64; 3]> = v["list"].as_array().unwrap().iter().map(|p| point(&p["at"]).unwrap()).collect(); all.sort_by(|a, b| a.partial_cmp(b).unwrap()); all };
        let mut moved: Vec<[f64; 3]> = places(&before).iter().map(|p| [1000.0 + p[0], -p[1], -p[2]]).collect();
        moved.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!(moved.iter().flatten().zip(places(&after).iter().flatten()).all(|(a, b)| (a - b).abs() < 0.01), "{before} {after}");
        // What goes is the same as if it had not been moved.
        rig.run("model.delete_stray", json!({}), false).unwrap();
        let finish = rig.shared.lock().joining.finish.clone();
        let model = little(7);
        let left = crate::finish::Finish { points: true, ..finish }.build(model.mesh().corners.clone(), 1.0, &model.base, false);
        assert_eq!(left.corners.len(), model.corners - points);
    }

    #[test]
    fn a_box_round_a_moved_scan_takes_what_lies_outside_of_it_there() {
        let rig = Rig::new("box-moved");
        rig.shared.lock().joining.model = Some(Arc::new(littered(next_version())));
        // Askew in all directions, so that the box does not stand upright on the scan as it was.
        rig.run("scan.turn", json!({ "about": "x", "degrees": 35, "around": "zero" }), false).unwrap();
        rig.run("scan.turn", json!({ "about": "z", "degrees": 20, "around": "zero" }), false).unwrap();
        rig.run("scan.move", json!({ "x": 300, "z": -40 }), false).unwrap();
        let model = rig.shared.lock().joining.model.clone().unwrap();
        let shown: Vec<Vec3> = model.mesh().corners.iter().map(|c| model.level.apply(position(c, model.spacing))).collect();
        let middle: Vec3 = std::array::from_fn(|k| shown.iter().map(|p| p[k]).sum::<f64>() / shown.len() as f64);
        // What is red in the window: all outside of the box as it stands there.
        let inside = |p: &Vec3| (0..3).all(|k| (p[k] - middle[k]).abs() <= 9.0);
        let around = json!({ "low_mm": middle.map(|v| v - 9.0), "high_mm": middle.map(|v| v + 9.0) });
        let red = shown.iter().filter(|p| !inside(p)).count();
        let told = rig.run("model.box", json!({ "box": around }), false).unwrap();
        assert!(red > 100 && red < shown.len() && told["outside"] == red, "{told}");
        // Drawn before the scan was moved again, it is refused.
        rig.run("scan.move", json!({ "x": 1 }), false).unwrap();
        assert!(rig.run("model.cut", json!({ "box": around, "version": told["version"] }), false).is_err());
        rig.run("scan.position_undo", json!({}), false).unwrap();
        rig.run("model.cut", json!({ "box": around }), false).unwrap();
        let taken = |finish: &crate::finish::Finish| -> Vec<bool> { model.mesh().corners.iter().map(|c| finish.cuts[0].hides(model.base.apply(position(c, model.spacing)))).collect() };
        let wanted: Vec<bool> = shown.iter().map(|p| !inside(p)).collect();
        let finish = rig.shared.lock().joining.finish.clone();
        assert!(taken(&finish) == wanted);
        // It is read again as it was, and stays on the scan when that is put back.
        let read = crate::finish::Finish::from_json(&finish.json());
        assert!(read == finish && taken(&read) == wanted);
        rig.run("scan.position_reset", json!({}), false).unwrap();
        assert!(taken(&rig.shared.lock().joining.finish) == wanted);
    }

    #[test]
    fn a_box_says_what_it_takes_and_is_brought_back() {
        let rig = Rig::new("box");
        rig.shared.lock().joining.model = Some(Arc::new(littered(7)));
        let found = rig.run("model.box", json!({}), false).unwrap();
        // The plate alone, and not the crumbs high above it.
        assert_eq!((&found["outside"], &found["version"]), (&json!(5), &json!(7)), "{found}");
        assert!(rig.shared.lock().joining.finish.cuts.is_empty());
        let none = rig.run("model.box", json!({ "box": { "low_mm": [null, null, -1000], "high_mm": [null, null, null] } }), false).unwrap();
        assert_eq!(none["outside"], 0);
        // Put upright since version 3.
        rig.shared.lock().joining.turned = 5;
        let refused = rig.run("model.cut", json!({ "box": found["box"], "version": 3 }), false).unwrap_err();
        assert_eq!(refused.hint, "It was put upright or is of another scan now; ask model.box for a new one");
        assert_eq!(rig.run("model.cut", json!({ "box": found["box"], "version": 7 }), false).unwrap()["cuts"], 1);
        // It is kept with the scan as it is.
        let finish = rig.shared.lock().joining.finish.clone();
        assert!(finish.cuts.len() == 1 && crate::finish::Finish::from_json(&finish.json()) == finish);
        assert_eq!(rig.run("model.uncut", json!({}), false).unwrap()["cuts"], 0);
        // What may be left out as nothing is not listed.
        let wrong = rig.run("model.mesh", json!({ "type": "shut" }), false).unwrap_err();
        assert!(wrong.why.ends_with("must be one of open, clean, watertight"), "{}", wrong.why);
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

        // The lone points are noise as well, as far as they were seen little.
        let mut model = littered(7);
        model = Model::of(crate::mesh::Mesh { corners: model.mesh().corners.iter().map(|c| [c[0], c[1], c[2], if c[1] & 0xffff > 20 * 32 { c[3] & !0xff | 4 } else { c[3] }]).collect(), triangles: Vec::new() }, 1.0);
        (model.version, model.frames) = (7, 1);
        rig.shared.lock().joining.model = Some(Arc::new(model));
        let v = rig.run("model.stray", json!({ "what": "noise" }), false).unwrap();
        let seen = rig.seen()["scan"]["stray"].clone();
        assert!(v["points"].as_u64().is_some_and(|n| (1..=5).contains(&n)) && seen["what"] == "noise" && seen["mm"] == 0.5, "{v} {seen}");
        assert_eq!(rig.run("model.delete_stray", json!({}), false).unwrap()["cuts"], 1);
    }
}
