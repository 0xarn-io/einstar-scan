//! The commands that work the surface of the mesh anew: what is chosen, or all of it when
//! nothing is. See `rework`.

use super::editing::{gives, long_work, places, said};
use super::*;
use crate::brush::Does;
use crate::fewer::Fewer;
use crate::rework::Reworked;

/// The command behind a short way of the page and the window, without its "/edit/".
pub fn id(short: &str) -> Option<&'static str> {
    ["mesh.smooth", "mesh.fewer", "mesh.more", "mesh.flatten", "mesh.spikes", "mesh.even", "mesh.thicken", "mesh.hollow", "mesh.turn_over", "mesh.brush", "mesh.push", "mesh.sharpen", "mesh.scale", "mesh.keep", "mesh.repair_all", "mesh.remove_loose"].into_iter().find(|id| id.strip_prefix("mesh.") == Some(short))
}

pub fn reworked() -> Value {
    let mut all = gives();
    all["properties"]["note"] = typed("string", "What the person should know about it; the window says it too");
    all["properties"]["before"] = typed("integer", "Triangles there were in the part that was worked on");
    all["properties"]["after"] = typed("integer", "And how many there are in it now");
    all
}

fn told(r: Reworked) -> Value {
    json!({ "before": r.before, "after": r.after })
}

pub fn smooth_takes() -> Value {
    object(
        json!({
            "mm": named("Ripples up to", number(0.2, 50.0, "What goes up and down within this width is evened out, what is larger stays. 3 unless given")),
            "keep_edges": named("Keep edges", typed("boolean", "Sharp edges stay sharp; true unless given. false evens them out as well")),
        }),
        &[],
    )
}

pub fn smooth(env: &Env, p: &Value) -> Answer {
    let (mm, edges) = (p["mm"].as_f64().unwrap_or(3.0), p["keep_edges"] != false);
    long_work(env, "Smoothing", move |w, go| w.smoothed(mm, edges, go).map(told).map_err(said))
}

pub fn fewer_takes() -> Value {
    object(
        json!({
            "keep_percent": named("Keep", number(0.1, 99.0, "So many of a hundred triangles are left, about. 50 unless one of these is given")),
            "triangles": whole(1, i64::MAX, "Or so many in all in the part that is worked on"),
            "within_mm": number(0.005, 20.0, "Or as few as keep the surface within this distance of where it is"),
        }),
        &[],
    )
}

pub fn fewer(env: &Env, p: &Value) -> Answer {
    let (percent, count, within) = (p["keep_percent"].as_f64(), p["triangles"].as_u64(), p["within_mm"].as_f64());
    if usize::from(percent.is_some()) + usize::from(count.is_some()) + usize::from(within.is_some()) > 1 {
        return no(Kind::Bad, "This says in more than one way how many are to stay", "Give one of keep_percent, triangles and within_mm");
    }
    long_work(env, "Taking triangles away", move |w, go| {
        let now = if w.count == 0 { w.live } else { w.count };
        let how = match (count, within) {
            (Some(n), _) => Fewer::Count(n as usize),
            (_, Some(mm)) => Fewer::Within(mm),
            _ => Fewer::Count((now as f64 * percent.unwrap_or(50.0) / 100.0).round().max(1.0) as usize),
        };
        w.fewer(how, go).map(told).map_err(said)
    })
}

pub fn more_takes() -> Value {
    object(json!({ "mm": named("Longest side", number(0.02, 100.0, "Triangles are divided until no side is longer than this. Unless given, each becomes about four")) }), &[])
}

pub fn more_gives() -> Value {
    let mut all = reworked();
    all["properties"]["mm"] = typed("number", "No side is longer than this now, but for those that other triangles share");
    all
}

pub fn more(env: &Env, p: &Value) -> Answer {
    let mm = p["mm"].as_f64();
    long_work(env, "Dividing triangles", move |w, go| {
        let (r, mm) = w.more(mm, go).map_err(said)?;
        let mut all = told(r);
        all["mm"] = json!((mm * 1000.0).round() / 1000.0);
        Ok(all)
    })
}

pub fn flatten(env: &Env, _: &Value) -> Answer {
    long_work(env, "Flattening", |w, _| w.flattened().map(told).map_err(said))
}

pub fn spikes_takes() -> Value {
    object(json!({ "mm": number(0.05, 50.0, "Only what sticks out by more than this. Unless given, what sticks out far more than is usual there") }), &[])
}

pub fn spikes_gives() -> Value {
    let mut all = reworked();
    all["properties"]["spikes"] = typed("integer", "How many were taken back. With none the mesh stays as it is, and there is nothing to undo");
    all
}

pub fn spikes(env: &Env, p: &Value) -> Answer {
    let mm = p["mm"].as_f64();
    long_work(env, "Looking for spikes", move |w, go| {
        let (r, count) = w.despiked(mm, go).map_err(said)?;
        let mut all = told(r);
        all["spikes"] = json!(count);
        if count == 0 {
            all["note"] = json!("Nothing there sticks out like a needle.");
        }
        Ok(all)
    })
}

pub fn even_takes() -> Value {
    object(json!({ "mm": named("Side", number(0.02, 100.0, "About how long the sides of the triangles become. Unless given, as long as they are now on average")) }), &[])
}

pub fn even_gives() -> Value {
    let mut all = reworked();
    all["properties"]["mm"] = typed("number", "About how long a side is now");
    all
}

pub fn even(env: &Env, p: &Value) -> Answer {
    let mm = p["mm"].as_f64();
    long_work(env, "Making triangles even", move |w, go| {
        let (r, mm) = w.evened(mm, go).map_err(said)?;
        let mut all = told(r);
        all["mm"] = json!((mm * 1000.0).round() / 1000.0);
        Ok(all)
    })
}

pub fn thicken_takes() -> Value {
    object(
        json!({
            "mm": named("Wall", number(0.1, 100.0, "How thick")),
            "outwards": typed("boolean", "The wall goes in front of the surface. Otherwise it goes behind it, and what was measured stays the outside"),
        }),
        &["mm"],
    )
}

pub fn thicken_gives() -> Value {
    let mut all = reworked();
    all["properties"]["crossing"] = typed("integer", "Pairs of triangles that run through each other all the same. They are marked in the window then, and mesh.repair may mend them");
    all["properties"]["thinnest_mm"] = typed("number", "How thick the wall is where it is thinnest. In bends narrower than the wall it is as thick as there is room");
    all["properties"]["thinner_percent"] = typed("number", "How much of the wall is thinner than asked for");
    all
}

pub fn thicken(env: &Env, p: &Value) -> Answer {
    let mm = p["mm"].as_f64().unwrap_or_default() * if p["outwards"] == true { -1.0 } else { 1.0 };
    long_work(env, "Thickening", move |w, go| {
        let (r, wall) = w.thickened(mm, go).map_err(said)?;
        let round = |v: f64| (v * 100.0).round() / 100.0;
        let mut all = told(r);
        (all["crossing"], all["thinnest_mm"], all["thinner_percent"]) = (json!(wall.crossing), json!(round(wall.thinnest)), json!(round(wall.thinner)));
        let mut note = String::new();
        if wall.thinnest < 0.95 * mm.abs() {
            note = format!("In narrow bends there is no room for the whole wall: it is thinner on {} % of the surface, {:.1} mm at the thinnest.", if wall.thinner < 1.0 { "less than 1".into() } else { format!("{:.0}", wall.thinner) }, wall.thinnest);
        }
        if wall.crossing > 0 {
            // So that nobody prints it without knowing.
            w.watched = true;
            note += " It still runs through itself where marks are. Repair those places before you print it.";
        }
        if !note.is_empty() {
            all["note"] = json!(note.trim_start());
        }
        Ok(all)
    })
}

pub fn hollow_takes() -> Value {
    object(json!({ "mm": named("Wall", number(0.1, 100.0, "How thick the wall is that stays")) }), &["mm"])
}

pub fn hollow(env: &Env, p: &Value) -> Answer {
    let mm = p["mm"].as_f64().unwrap_or_default();
    long_work(env, "Hollowing", move |w, go| w.hollowed(mm, go).map(told).map_err(said))
}

pub fn turn_over(env: &Env, _: &Value) -> Answer {
    long_work(env, "Turning over", |w, _| w.turned_over().map(told).map_err(said))
}

pub fn brush_takes() -> Value {
    object(
        json!({
            "does": choice(&["smooth", "flatten", "push"], "smooth: evens out ripples narrower than the brush, edges too; flatten: draws the surface towards flat there; push: moves it out by mm, or in"),
            "points": list(numbers(3, "x, y, z in mm"), 1, 10_000, "The line the brush goes along, on the mesh or up to its radius away from it, as the scan is shown"),
            "lines": list(list(numbers(3, "x, y, z in mm"), 1, 10_000, "As points"), 1, 1000, "Instead of points: several lines that are one stroke. Where they cross, it counts once"),
            "pixels": list(numbers(2, "x, y"), 1, 1000, "Instead of points, with picture"),
            "picture": whole(1, i64::MAX, "Number of the picture the pixels are in"),
            "radius_mm": named("Radius", number(0.05, 500.0, "How far the brush reaches around the line: most in the middle, nothing at its edge")),
            "strength": named("Strength", number(0.01, 1.0, "1 unless given")),
            "mm": named("Push by", number(-100.0, 100.0, "With push: out by so much, or in when it is below 0")),
        }),
        &["does", "radius_mm"],
    )
}

pub fn brush(env: &Env, p: &Value) -> Answer {
    let (radius, strength) = (p["radius_mm"].as_f64().unwrap_or(5.0), p["strength"].as_f64().unwrap_or(1.0));
    let does = match (p["does"].as_str(), p["mm"].as_f64()) {
        (Some("push"), Some(mm)) if mm != 0.0 => Does::Push(mm),
        (Some("push"), _) => return no(Kind::Bad, "This does not say how far the surface is to be pushed", "Give mm, below 0 for in"),
        (_, Some(_)) => return no(Kind::Bad, "A distance goes only with pushing", "mm goes with does: push"),
        (Some("flatten"), _) => Does::Flatten,
        _ => Does::Smooth,
    };
    let several: Vec<Vec<Vec3>> = p["lines"].as_array().into_iter().flatten().map(points).collect();
    let lines = match (several.is_empty(), p["points"].is_null() && p["pixels"].is_null()) {
        (true, _) => vec![places(env, p)?],
        (false, true) => several,
        _ => return no(Kind::Bad, "This gives the stroke in two ways", "Give lines, points or pixels"),
    };
    long_work(env, "Brushing", move |w, go| w.brushed(&lines, radius, does, strength, go).map(told).map_err(said))
}

pub fn sharpen(env: &Env, _: &Value) -> Answer {
    long_work(env, "Sharpening edges", |w, go| w.sharpened(go).map(told).map_err(said))
}

pub fn push_takes() -> Value {
    object(json!({ "mm": named("By", number(-100.0, 100.0, "Out by so much, or in when it is below 0")) }), &["mm"])
}

pub fn push(env: &Env, p: &Value) -> Answer {
    let mm = p["mm"].as_f64().unwrap_or_default();
    long_work(env, "Pushing", move |w, go| {
        let (r, crossing) = w.pushed(mm, go).map_err(said)?;
        let mut all = told(r);
        all["crossing"] = json!(crossing);
        Ok(all)
    })
}

pub fn scale_takes() -> Value {
    object(
        json!({
            "percent": named("To", number(1.0, 10_000.0, "Of the size it has now. 102 makes it 2 % larger")),
            "xyz_percent": list(json!({ "type": "number", "minimum": 1, "maximum": 10_000 }), 3, 3, "Instead of percent, one for each of x, y and z, as the scan is shown"),
            "to_mm": number(0.1, 10_000.0, "Instead of percent: how long it becomes along `along`, and the rest with it"),
            "along": choice(&["longest", "x", "y", "z"], "Which length to_mm is; the longest of the three unless given")
        }),
        &[],
    )
}

pub fn scale_gives() -> Value {
    let mut all = reworked();
    all["properties"]["size_mm"] = numbers(3, "How long the mesh is now along x, y and z");
    all
}

pub fn scale(env: &Env, p: &Value) -> Answer {
    let (percent, each, to) = (p["percent"].as_f64(), point::<3>(&p["xyz_percent"]), p["to_mm"].as_f64());
    if usize::from(percent.is_some()) + usize::from(each.is_some()) + usize::from(to.is_some()) != 1 {
        return no(Kind::Bad, "It has to be said once how large it should be", "Give percent, xyz_percent or to_mm");
    }
    if to.is_none() && !p["along"].is_null() {
        return no(Kind::Bad, "A direction goes only with a length", "along goes with to_mm");
    }
    let along = match p["along"].as_str() { Some("x") => Some(0), Some("y") => Some(1), Some("z") => Some(2), _ => None };
    long_work(env, "Scaling", move |w, go| {
        let by = match (percent, each, to) {
            (Some(all), ..) => [all / 100.0; 3],
            (_, Some(each), _) => each.map(|v| v / 100.0),
            (.., to) => {
                let size = w.size();
                let long = along.map_or(size.into_iter().fold(0.0, f64::max), |k: usize| size[k]);
                if long <= 0.0 {
                    return no(Kind::Conflict, "The mesh has no length in that direction", "Give another one, or percent");
                }
                [to.unwrap_or_default() / long; 3]
            }
        };
        let (r, size) = w.scaled(by, go).map_err(said)?;
        let mut all = told(r);
        all["size_mm"] = json!(size.map(|v| (v * 100.0).round() / 100.0));
        Ok(all)
    })
}

pub fn repair_all_takes() -> Value {
    object(
        json!({
            "loose_mm": named("Loose bits under", number(0.0, 1000.0, "Takes loose pieces away that are smaller across than this, never the largest; 5 unless given")),
            "holes_mm": named("Holes up to", number(0.0, 1e5, "Closes holes up to this long around; 10 unless given. Larger ones may be where the scan ends")),
        }),
        &[],
    )
}

pub fn repair_all_gives() -> Value {
    let mut all = gives();
    for (key, doc) in [
        ("bad", "Bad spots that were mended: folded, thin, doubled and crossing triangles"),
        ("holes", "Holes that were closed"),
        ("loose", "Loose pieces that were taken away"),
        ("bad_left", "Bad spots that stay. They and the next two are marked in the window"),
        ("holes_left", "Holes there are still; mesh.problems lists them"),
        ("loose_left", "Loose bits there are still"),
    ] {
        all["properties"][key] = typed("integer", doc);
    }
    all["properties"]["note"] = typed("string", "The same in words, as the window says it");
    all
}

pub fn repair_all(env: &Env, p: &Value) -> Answer {
    let (loose, holes) = (p["loose_mm"].as_f64().unwrap_or(5.0), p["holes_mm"].as_f64().unwrap_or(10.0));
    long_work(env, "Repairing the mesh", move |w, go| {
        let done = w.tidied_up(loose, holes, go).map_err(said)?;
        w.watched |= done.bad_left + done.holes_left + done.loose_left > 0;
        Ok(json!({
            "bad": done.bad, "holes": done.holes, "loose": done.loose, "bad_left": done.bad_left, "holes_left": done.holes_left,
            "loose_left": done.loose_left, "note": done.said(),
        }))
    })
}

pub fn remove_loose_takes() -> Value {
    object(json!({ "mm": named("Small is under", number(0.01, 1e4, "Pieces smaller than this across go, never the largest; 5 unless given")) }), &[])
}

pub fn remove_loose_gives() -> Value {
    let mut all = gives();
    all["properties"]["pieces"] = typed("integer", "How many were taken away. With none the mesh stays as it is, and there is nothing to undo");
    all["properties"]["left"] = typed("integer", "Loose pieces there are still beside the largest; mesh.pieces lists them");
    all["properties"]["note"] = typed("string", "The same in words, as the window says it");
    all
}

pub fn remove_loose(env: &Env, p: &Value) -> Answer {
    let mm = p["mm"].as_f64().unwrap_or(5.0);
    long_work(env, "Removing loose bits", move |w, _| {
        let (slots, pieces) = w.stray(0, mm);
        let some = |n: usize, one: &str, more: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {more}") };
        let mut note = match pieces {
            0 => format!("No loose bit is smaller than {mm} mm."),
            n => format!("{} taken away, {}.", some(n, "loose bit", "loose bits"), some(slots.len(), "triangle", "triangles")),
        };
        if pieces > 0 {
            w.edit(crate::history::Change { name: crate::edit::REMOVE_LOOSE.into(), gone: slots, ..Default::default() }).map_err(said)?;
        }
        let left = w.loose_pieces().len().saturating_sub(1);
        if left > 0 {
            note += &format!(" {} left: see Pieces.", some(left, "larger one is", "larger ones are"));
        }
        Ok(json!({ "pieces": pieces, "left": left, "note": note }))
    })
}

pub fn pieces_takes() -> Value {
    object(json!({ "most": json!({ "type": "integer", "minimum": 1, "maximum": 1000, "description": "List this many at most; 50 unless given" }) }), &[])
}

pub fn pieces_gives() -> Value {
    let mut all = gives();
    all["properties"]["pieces"] = typed("integer", "How many loose pieces the mesh has");
    all["properties"]["list"] = typed("array", "The largest first: size_mm along x, y and z, area_mm2, triangles, and at, a place on it in mm for mesh.select by piece");
    all
}

pub fn pieces(env: &Env, p: &Value) -> Answer {
    let most = p["most"].as_u64().unwrap_or(50) as usize;
    long_work(env, "", move |w, _| {
        let all = w.loose_pieces();
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        let list: Vec<Value> = all.iter().take(most).map(|p| json!({ "size_mm": p.size.map(round), "area_mm2": round(p.area), "triangles": p.triangles, "at": p.at.map(round) })).collect();
        Ok(json!({ "pieces": all.len(), "list": list }))
    })
}

pub fn keep(env: &Env, _: &Value) -> Answer {
    long_work(env, "", |w, _| w.keep().map(|()| Value::Null).map_err(said))
}

/// The kinds of files a part can be saved as. Points alone are none of them.
const PARTS: [&str; 5] = ["3mf", "stl", "ply", "obj", "glb"];

pub fn save_chosen_takes() -> Value {
    object(
        json!({
            "format": choice(&PARTS, "As for model.export"),
            "photos": typed("boolean", "GLB only: puts the scan's colour photos on it. Left out, it has them if the scan does"),
            "path": typed("string", "Full path on a drive of this computer, ending in the format; the folder must exist"),
            "overwrite": typed("boolean", "Replace the file if there is one"),
        }),
        &["format"],
    )
}

pub fn save_chosen_gives() -> Value {
    at_least(json!({ "file": typed("string", "Where it is"), "bytes": typed("integer", "Its size"), "triangles": typed("integer", "In it") }))
}

pub fn save_chosen(env: &Env, p: &Value) -> Answer {
    let format = p["format"].as_str().unwrap_or_default();
    let photos = p["photos"].as_bool().or((format != "glb").then_some(false));
    if photos == Some(true) && format != "glb" {
        return no(Kind::Bad, "Only GLB can take the photos of a part", "format as glb");
    }
    let given = asked_file(p, format)?;
    let mut part = None;
    long_work(env, "", |w, _| {
        part = Some((w.chosen_mesh(), w.model().clone()));
        Ok(Value::Null)
    })?;
    let Some((mesh, model)) = part.filter(|p| !p.0.triangles.is_empty()) else {
        return no(Kind::Conflict, "Nothing of the mesh is chosen", "mesh.select, for a loose piece by piece");
    };
    let name = name_of(&env.shared.lock().joining).map_or("scan".to_string(), |n| n.replace('/', " - ")) + " part";
    let (files, mut told) = export::filed_part(env.shared, env.scans, &model, &mesh, format, photos, &name, env.off).or_else(|e| no(Kind::Conflict, e, ""))?;
    let written = store(env, given, &name, &files, p["overwrite"] == true)?;
    for (key, value) in [("file", json!(written[0])), ("bytes", json!(files[0].1.len())), ("triangles", json!(mesh.triangles.len()))] {
        told[key] = value;
    }
    Ok(told)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::editing::tests::with_mesh;
    use crate::commands::tests::Rig;

    #[test]
    fn a_mesh_gets_the_length_it_should_have() {
        let rig = Rig::new("scaling");
        crate::commands::editing::tests::with_ball(&rig);
        let size = |p: Value| point::<3>(&rig.run("mesh.scale", p, false).unwrap()["size_mm"]).unwrap();
        let first = size(json!({ "percent": 110 }));
        let now = size(json!({ "to_mm": 20, "along": "y" }));
        assert!((now[1] - 20.0).abs() < 0.01 && (now[0] / now[1] - first[0] / first[1]).abs() < 0.01, "{first:?} {now:?}");
        for wrong in [json!({}), json!({ "percent": 90, "to_mm": 9 }), json!({ "percent": 90, "along": "x" })] {
            assert_eq!(rig.run("mesh.scale", wrong, false).unwrap_err().kind, Kind::Bad);
        }
    }

    #[test]
    fn a_piece_is_saved_by_itself_and_kept() {
        let rig = Rig::new("pieces");
        with_mesh(&rig);
        let run = |id: &str, p: Value| rig.run(id, p, false);
        // A strip across the middle goes, so there are two.
        run("mesh.select", json!({ "by": "box", "low_mm": [-1, -1000, -1000], "high_mm": [2, 1000, 1000] })).unwrap();
        run("mesh.delete", json!({})).unwrap();
        let v = run("mesh.pieces", json!({})).unwrap();
        assert!(v["pieces"] == 2 && v["list"].as_array().unwrap().len() == 2, "{v}");
        assert!(run("mesh.save_chosen", json!({ "format": "stl" })).is_err() && run("mesh.keep", json!({})).is_err());
        let small = v["list"][1].clone();
        assert_eq!(run("mesh.select", json!({ "by": "piece", "points": [small["at"]] })).unwrap()["chosen"], small["triangles"]);
        for format in PARTS {
            let v = run("mesh.save_chosen", json!({ "format": format })).unwrap();
            let size = std::fs::metadata(v["file"].as_str().unwrap()).unwrap().len();
            assert!(v["triangles"] == small["triangles"] && v["bytes"] == size, "{v}");
            if format == "stl" {
                assert_eq!(size, 84 + 50 * small["triangles"].as_u64().unwrap());
            }
        }
        let v = run("mesh.keep", json!({})).unwrap();
        assert!(v["triangles"] == small["triangles"] && v["undo"] == "Keep only this", "{v}");
        assert_eq!(run("mesh.pieces", json!({})).unwrap()["pieces"], 1);
    }

    #[test]
    fn loose_bits_go_in_one_step() {
        let rig = Rig::new("loosebits");
        with_mesh(&rig);
        let run = |id: &str, p: Value| rig.run(id, p, false).unwrap();
        run("mesh.select", json!({ "by": "box", "low_mm": [-1, -1000, -1000], "high_mm": [2, 1000, 1000] }));
        let parted = run("mesh.delete", json!({}))["triangles"].clone();
        let v = run("mesh.remove_loose", json!({}));
        assert!(v["pieces"] == 0 && v["left"] == 1 && v["undo"] == "Delete" && v["note"] == "No loose bit is smaller than 5 mm. 1 larger one is left: see Pieces.", "{v}");
        let v = run("mesh.remove_loose", json!({ "mm": 5000 }));
        assert!(v["pieces"] == 1 && v["left"] == 0 && v["undo"] == "Remove loose bits" && v["note"].as_str().unwrap().starts_with("1 loose bit taken away, "), "{v}");
        assert!(v["triangles"].as_u64() < parted.as_u64());
        // What came back is not chosen: the next tool would work on bits nobody sees.
        let v = run("mesh.undo", json!({}));
        assert!(v["triangles"] == parted && v["chosen"] == 0, "{v}");
    }

    #[test]
    fn a_part_is_reworked_and_taken_back() {
        let rig = Rig::new("reworking");
        with_mesh(&rig);
        let whole = 149 * 149 * 2;
        let chosen = rig.run("mesh.select", json!({ "by": "box", "low_mm": [-30, 30, 0], "high_mm": [0, 60, 100] }), false).unwrap()["chosen"].clone();
        let v = rig.run("mesh.smooth", json!({ "mm": 4 }), false).unwrap();
        assert_eq!((&v["chosen"], &v["before"], &v["after"], &v["undo"], &v["triangles"]), (&chosen, &chosen, &chosen, &json!("Smooth"), &json!(whole)));
        let v = rig.run("mesh.fewer", json!({ "keep_percent": 40 }), false).unwrap();
        assert!(v["before"] == chosen && v["after"] == v["chosen"] && v["after"].as_f64().unwrap() < chosen.as_f64().unwrap() * 0.5, "{v}");
        let fewer = v["after"].clone();
        let v = rig.run("mesh.more", json!({}), false).unwrap();
        assert!(v["before"] == fewer && v["after"].as_f64() > fewer.as_f64() && v["mm"].as_f64().unwrap() > 0.2, "{v}");
        assert_eq!(rig.run("mesh.fewer", json!({ "keep_percent": 40, "within_mm": 1 }), false).unwrap_err().kind, Kind::Bad);
        assert!(rig.run("mesh.more", json!({ "mm": 0.02 }), false).unwrap_err().why.starts_with("Sides shorter"));
        let v = rig.run("mesh.undo", json!({ "steps": 2 }), false).unwrap();
        assert!(v["triangles"] == whole && v["undo"] == "Smooth" && v["chosen"] == chosen, "{v}");
        let all = |p: Value| rig.run("mesh.select", p, false).unwrap()["chosen"].clone();
        assert_eq!(all(json!({ "by": "color", "points": [[-10, 50, 55]], "tolerance": 100 })), whole);
        assert_eq!(all(json!({ "by": "bent", "degrees": 170 })), 0);
        assert_eq!(rig.run("mesh.select", json!({ "by": "bent", "tolerance": 3 }), false).unwrap_err().kind, Kind::Bad);
        rig.run("mesh.select", json!({ "by": "box", "low_mm": [-30, 30, 0], "high_mm": [0, 60, 100] }), false).unwrap();
        // Without a choice it is the whole mesh. Smoothing that is taken back leaves what is chosen.
        rig.run("mesh.undo", json!({}), false).unwrap();
        assert_eq!(rig.seen()["scan"]["edit"]["chosen"], chosen);
        rig.run("mesh.change_selection", json!({ "to": "clear" }), false).unwrap();
        let v = rig.run("mesh.fewer", json!({ "within_mm": 0.05 }), false).unwrap();
        assert!(v["before"] == whole && v["chosen"] == 0 && v["after"] == v["triangles"] && v["after"].as_u64().unwrap() < whole as u64 / 2, "{v}");
    }
}
