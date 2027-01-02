//! A report card of the scan: a few lines in plain words, each with a mark and with what helps.
//! The numbers are those of model.check and scan.advice.

use super::*;
use crate::frames::{Notes, Recording};
use crate::refine::between;

/// Finding gaps takes longer than one try of scan.advice on a large scan, in seconds.
pub(super) const LOOKING: Duration = Duration::from_secs(40);
/// Of ordinary scans up to this share of the points is seen too seldom. From the second on it is rough all over.
const SELDOM: [f64; 2] = [0.38, 0.6];
/// The same for the share of frames without a place.
const ASTRAY: [f64; 2] = [0.1, 0.35];
/// Surfaces seen from different places that lie further apart than this after refining, in mm, did not hold still.
const MOVED: f64 = 1.2;

pub fn gives() -> Value {
    let mut line = at_least(json!({
        "id": choice(&["covered", "fine", "place", "colours", "mesh", "size"], "What it is about"),
        "mark": choice(&["good", "look", "bad", "unknown"], "look is worth a look, bad should be mended, unknown cannot be told"),
        "title": { "type": "string" },
        "say": typed("string", "For the person, in plain words"),
        "mend": { "type": ["string", "null"], "description": "The command that helps. null when nothing needs help, or only the person can, by scanning more" },
    }));
    line["properties"]["at"] = numbers(3, "Only when it is about one place: where that is, as the scan is shown, to show it with window.view");
    at_least(json!({ "version": typed("integer", "The model it is about"), "lines": { "type": "array", "items": line } }))
}

struct Line {
    id: &'static str,
    title: &'static str,
    mark: &'static str,
    say: String,
    mend: Option<&'static str>,
    at: Option<Vec3>,
}

/// The mark for a share of which little is good.
fn marked(share: f64, [good, bad]: [f64; 2]) -> &'static str {
    if share <= good { "good" } else if share < bad { "look" } else { "bad" }
}

fn percent(share: f64) -> f64 {
    (share * 100.0).round()
}

/// From what scan.advice says.
fn covered(told: Result<&Value, &str>) -> Line {
    let line = |mark, say: &str, mend| Line { id: "covered", title: "Covered", mark, say: say.into(), mend, at: None };
    let v = match told {
        Ok(v) => v,
        Err(why) => return line("unknown", why, None),
    };
    let say = v["advice"].as_str().unwrap_or_default();
    let spots = v["spots"].as_array().map_or(&[][..], Vec::as_slice);
    if !spots.is_empty() {
        let large = spots.iter().any(|s| s["large"] == true);
        // The largest one.
        let at = spots.iter().find(|s| !large || s["large"] == true).and_then(|s| point::<3>(&s["at"]));
        return Line { at, ..line(if large { "bad" } else { "look" }, say, Some("scan.check")) };
    }
    // Otherwise a whole side is missing, or there is too little to tell.
    let well = say.starts_with("No gaps") && !say.contains("too little");
    line(if well { "good" } else { "look" }, say, None)
}

/// From the `seen` of model.check, and how far 95 of 100 points are from the mesh.
fn fine(spacing: f64, seen: &Value, off: Option<f64>) -> Line {
    let line = |mark, say| Line { id: "fine", title: "Fine", mark, say, mend: None, at: None };
    let Some(little) = seen["little_share"].as_f64() else { return line("unknown", format!("A point every {spacing} mm")) };
    let mark = marked(little, SELDOM);
    let mut say = match mark {
        "good" => format!("A point every {spacing} mm, and most were seen often enough"),
        _ => format!("A point every {spacing} mm, but {} % were seen too seldom and are rough. Go over the object once more", percent(little)),
    };
    if let Some(off) = off.filter(|v| *v >= 0.005) {
        say += &format!(". Nearly all lie within {off:.2} mm of the mesh");
    }
    line(mark, say)
}

/// `all` frames belong to the scan, and `lost` of them are not in the model. `apart` is known after refining.
fn place(all: usize, lost: usize, refined: bool, apart: Option<f64>) -> Line {
    let line = |mark, say, mend| Line { id: "place", title: "In place", mark, say, mend, at: None };
    if let Some(apart) = apart.filter(|v| *v > MOVED) {
        return line("bad", format!("Surfaces seen from different places lie {apart:.1} mm apart. Something moved during the scan, so scan it again"), None);
    }
    let mark = marked(lost as f64 / all.max(1) as f64, ASTRAY);
    let say = match lost {
        0 => format!("All {all} frames found their place"),
        _ => format!("{lost} of {all} frames could not be joined and are left out"),
    };
    match refined {
        true => line(mark, say, None),
        // It costs nothing but time.
        false => line(if mark == "good" { "look" } else { mark }, format!("{say}. Refine was not done yet; it makes the scan sharper"), Some("scan.refine")),
    }
}

fn colours(all: usize, with: usize) -> Line {
    let line = |mark, say| Line { id: "colours", title: "Colours", mark, say, mend: None, at: None };
    match with {
        0 => line("look", "There are none. The colour light was off".into()),
        n if n == all => line("good", "All frames have them".into()),
        n => line("look", format!("Only {n} of {all} frames have them. The colour light was off for the others")),
    }
}

/// `edges` are the open ones, their lengths and middles, the longest first; None without a mesh of the scan as it is now.
fn closed(edges: Option<&[(f64, Vec3)]>) -> Line {
    let at = edges.and_then(|all| all.first()).map(|e| e.1);
    let line = |mark, say, mend| Line { id: "mesh", title: "Mesh", mark, say, mend, at };
    match edges {
        None => line("look", "There is none of the scan as it is now".into(), Some("model.mesh")),
        Some([]) => line("good", "Closed all round, without holes".into(), None),
        Some([(one, _)]) => line("look", format!("One open edge, {one:.0} mm around. A 3D printer needs a closed one"), Some("mesh.problems")),
        Some(all) => line("look", format!("{} open edges, the longest {:.0} mm around. A 3D printer needs a closed one", all.len(), all[0].0), Some("mesh.problems")),
    }
}

fn size(size: &Value, table: bool) -> Line {
    let mm = |k: usize| size[k].as_f64().unwrap_or(0.0);
    let say = format!("{:.1} × {:.1} × {:.1} mm", mm(0), mm(1), mm(2));
    match table {
        true => Line { id: "size", title: "Size", mark: "look", say: format!("{say}, with the table it stands on"), mend: Some("model.table"), at: None },
        false => Line { id: "size", title: "Size", mark: "good", say, mend: None, at: None },
    }
}

pub fn report(env: &Env, _: &Value) -> Answer {
    if env.shared.lock().joining.on {
        return no(Kind::Conflict, "The scan is not finished while scanning goes on. Pause it first", "scan.pause");
    }
    catch_up(env)?;
    let begun = Instant::now();
    let gaps = loop {
        called_off(env)?;
        match advice(env, &json!({})) {
            Err(e) if e.hint.starts_with("state.wait") && begun.elapsed() < LOOKING => {}
            other => break other,
        }
    };
    card(env, &gaps)
}

/// The report, with the gaps that scan.advice found.
pub(super) fn card(env: &Env, gaps: &Answer) -> Answer {
    let check = check_model(env, &json!({}))?;
    let (name, made, told, table, frames, spacing) = {
        let s = env.shared.lock();
        let j = &s.joining;
        let made = j.made.clone().filter(|_| j.mesh_current());
        (name_of(j).cloned(), made, j.report, j.table && !j.finish.no_table, j.frames, j.spacing)
    };
    let mut lines = vec![covered(gaps.as_ref().map_err(|e| e.why.as_str()))];
    // That of the points, not of a mesh made of them.
    let spacing = if frames > 0 { spacing } else { check["spacing_mm"].as_f64().unwrap_or(0.0) };
    lines.push(fine(spacing, &check["seen"], made.as_ref().map(|m| m.apart.most)));
    // A finished model of EXStar has no frames, and a scan that was not saved has no folder.
    let folder = name.filter(|_| frames > 0).and_then(|name| frames::find(env.scans, &name));
    if let Some((recording, notes)) = folder.and_then(|dir| Some((Recording::open(&dir).ok()?, Notes::load(&dir).ok()?))) {
        let mine: Vec<usize> = (0..recording.len()).filter(|&i| recording.usable(i, &notes)).collect();
        // The same number as at the bottom of the window.
        let lost = mine.len().saturating_sub(frames);
        if !mine.is_empty() {
            lines.push(place(mine.len(), lost, told.is_some() || notes.poses.iter().any(Option::is_some), told.map(|r| between(r.after))));
            lines.push(colours(mine.len(), mine.iter().filter(|&&i| recording.has_color(i)).count()));
        }
    }
    let edges = made.map(|m| {
        let (mesh, spacing) = (m.model.mesh(), m.model.spacing);
        let at = |i: u32| position(&mesh.corners[i as usize], spacing);
        let around = |rim: &Vec<u32>| {
            let long = (0..rim.len()).map(|i| finish::length(finish::minus(at(rim[i]), at(rim[(i + 1) % rim.len()])))).sum::<f64>();
            let middle = std::array::from_fn(|k| rim.iter().map(|i| at(*i)[k]).sum::<f64>() / rim.len() as f64);
            (long, m.model.level.apply(middle).map(round))
        };
        let mut all: Vec<(f64, Vec3)> = finish::rims(&finish::open_edges(mesh)).iter().map(around).collect();
        all.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        all
    });
    lines.push(closed(edges.as_deref()));
    // Nothing much is under a real table; otherwise a flat side of the object was taken for one.
    let over = |k: usize| check["over_table_mm"][k].as_f64().unwrap_or(0.0);
    let stands = over(1) >= -over(0);
    lines.push(size(&check["size_mm"], table && stands));
    let told = |l: Line| {
        let mut v = json!({ "id": l.id, "mark": l.mark, "title": l.title, "say": l.say, "mend": l.mend });
        if let Some(at) = l.at {
            v["at"] = json!(at);
        }
        v
    };
    let lines: Vec<Value> = lines.into_iter().map(told).collect();
    Ok(json!({ "version": check["version"], "lines": lines }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::tests::Rig;
    use crate::thin::Thin;

    #[test]
    fn gaps_are_told_as_they_are_found() {
        let told = |thin: Thin| {
            let line = covered(Ok(&thin.json()));
            (line.mark, line.mend)
        };
        assert_eq!(told(Thin::default()), ("good", None));
        assert_eq!(told(Thin { unseen: Some("far side"), ..Default::default() }), ("look", None));
        let spots = |large: &[bool]| json!({ "advice": "x", "spots": large.iter().enumerate().map(|(i, l)| json!({ "large": l, "at": [i, 0, 0] })).collect::<Vec<_>>() });
        assert_eq!(covered(Ok(&spots(&[false]))).mark, "look");
        let line = covered(Ok(&spots(&[false, true])));
        assert_eq!((line.mark, line.at), ("bad", Some([1.0, 0.0, 0.0])));
        assert_eq!(covered(Err("Nothing was scanned yet")).mark, "unknown");
    }

    #[test]
    fn each_line_has_its_mark_and_what_helps() {
        let of = |l: Line| (l.mark, l.mend);
        assert_eq!(of(fine(0.5, &json!({ "little_share": 0.3 }), Some(0.1))), ("good", None));
        assert_eq!(of(fine(0.5, &json!({ "little_share": 0.7 }), None)), ("bad", None));
        assert_eq!(of(fine(0.5, &Value::Null, None)), ("unknown", None));
        assert_eq!(of(place(400, 0, true, Some(0.4))), ("good", None));
        assert_eq!(of(place(400, 4, false, None)), ("look", Some("scan.refine")));
        assert_eq!(of(place(400, 200, true, Some(0.4))), ("bad", None));
        assert_eq!(of(place(400, 0, true, Some(2.0))), ("bad", None));
        assert_eq!((colours(9, 9).mark, colours(9, 0).mark), ("good", "look"));
        assert_eq!(of(closed(None)), ("look", Some("model.mesh")));
        assert_eq!(of(closed(Some(&[]))), ("good", None));
        let open = closed(Some(&[(120.0, [1.0; 3]), (8.0, [2.0; 3])]));
        assert!(open.say.starts_with("2 open edges, the longest 120 mm") && open.at == Some([1.0; 3]));
        assert_eq!(of(size(&json!([1, 2, 3]), true)), ("look", Some("model.table")));
    }

    #[test]
    fn a_moved_scan_still_has_its_table() {
        let rig = Rig::new("report-moved");
        rig.shared.lock().joining.table = true;
        rig.run("scan.move", json!({ "z": -1000 }), false).unwrap();
        {
            let mut s = rig.shared.lock();
            let version = s.joining.model.as_ref().unwrap().version;
            s.joining.thin = Some(std::sync::Arc::new(Thin { version, ..Default::default() }));
        }
        let v = rig.run("model.report", json!({}), false).unwrap();
        assert!(v["lines"].as_array().unwrap().iter().any(|l| l["id"] == "size" && l["mend"] == "model.table"), "{v}");
    }

    #[test]
    fn a_side_taken_for_a_table_is_none_wherever_the_scan_stands() {
        let rig = Rig::new("report-side");
        {
            // All of it lies 20 mm under what was taken for a table.
            let plate = crate::picture::tests::plate();
            let mesh = crate::mesh::Mesh { corners: plate.mesh().corners.clone(), triangles: plate.mesh().triangles.clone() };
            let mut m = Model::finished(mesh, 1.0, Pose { t: [0.0, 0.0, -30.0], ..Pose::default() }, crate::parts::next_version());
            m.frames = 1;
            let mut s = rig.shared.lock();
            (s.joining.table, s.joining.model) = (true, Some(std::sync::Arc::new(m)));
        }
        for moved in [false, true] {
            if moved {
                rig.run("scan.centre", json!({ "height": "middle" }), false).unwrap();
            }
            let check = rig.run("model.check", json!({}), false).unwrap();
            assert_eq!((&check["over_table_mm"], &check["low_mm"][2]), (&json!([-20.0, -20.0]), &json!(if moved { 0.0 } else { -20.0 })));
            let mut s = rig.shared.lock();
            let version = s.joining.model.as_ref().unwrap().version;
            s.joining.thin = Some(std::sync::Arc::new(Thin { version, ..Default::default() }));
            drop(s);
            let v = rig.run("model.report", json!({}), false).unwrap();
            assert!(v["lines"].as_array().unwrap().iter().any(|l| l["id"] == "size" && l["mend"].is_null()), "{v}");
        }
    }

    #[test]
    fn every_line_names_a_command_there_is() {
        let rig = Rig::new("report");
        // Gaps are found by a thread that is not there.
        {
            let mut s = rig.shared.lock();
            let version = s.joining.model.as_ref().unwrap().version;
            s.joining.thin = Some(std::sync::Arc::new(Thin { version, ..Default::default() }));
        }
        let v = rig.run("model.report", json!({}), false).unwrap();
        let lines = v["lines"].as_array().unwrap();
        assert!(lines.iter().any(|l| l["id"] == "mesh" && l["mend"] == "model.mesh"), "{v}");
        for l in lines {
            assert!(l["mend"].is_null() || COMMANDS.iter().any(|c| l["mend"] == c.id), "{l}");
            assert!(!l["say"].as_str().unwrap().ends_with('.'), "{l}");
        }
        rig.shared.lock().joining.on = true;
        assert_eq!(rig.run("model.report", json!({}), false).unwrap_err().hint, "scan.pause");
    }
}
