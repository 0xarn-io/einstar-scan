//! A report card of the scan: a few lines in plain words, each with a mark and with what helps.
//! The numbers are those of model.check and scan.advice. It says what was measured, and no more: good is
//! only what was measured to be so, and where nothing wrong was found, that alone is said, as a fact.

use std::collections::HashMap;

use super::*;
use crate::edit::Scaled;
use crate::frames::{Notes, Recording};
use crate::planes::cross;
use crate::{cover, thin};
use crate::refine::between;

/// Finding gaps takes longer than one try of scan.advice on a large scan, in seconds.
pub(super) const LOOKING: Duration = Duration::from_secs(40);
/// It is good when no more than the first share of the points is seen too seldom. Of ordinary scans up to
/// the second is. From the third on it is rough all over.
const SELDOM: [f64; 3] = [0.1, 0.38, 0.6];
/// The same for the share of frames without a place.
const ASTRAY: [f64; 3] = [0.0, 0.1, 0.35];
/// How far surfaces seen from different places lie apart after refining, in mm, where all fits. Beyond the
/// second they did not hold still.
const MOVED: [f64; 2] = [0.5, 1.2];
/// Of what was scanned, this share has to be seen well for a good word.
const WELL: f64 = 0.8;
/// When more of its surface than this was not scanned, a closed mesh is worth a look.
const FILLED: f64 = 0.05;
/// Surface is filled in where no scanned point is this near: so many times as far as those are apart,
/// or the corners of the mesh. Smoothing moves it less.
const NEAR: [f64; 2] = [3.0, 1.5];

pub fn gives() -> Value {
    let mut line = at_least(json!({
        "id": choice(&["covered", "fine", "place", "colours", "mesh", "size"], "What it is about"),
        "mark": choice(&["good", "fact", "look", "bad", "unknown"], "good was measured to be so, fact is only told and judges nothing, look is worth a look, bad should be mended, unknown cannot be told"),
        "title": { "type": "string" },
        "say": typed("string", "For the person, in plain words"),
        "fact": typed("string", "The same without what to do about it"),
        "mend": { "type": ["string", "null"], "description": "The command that helps. null when nothing needs help, or only the person can, by scanning more" },
    }));
    line["properties"]["at"] = numbers(3, "Only when it is about one place: where that is, as the scan is shown, to show it with window.view");
    at_least(json!({ "version": typed("integer", "The model it is about"), "lines": { "type": "array", "items": line } }))
}

/// What the person can do about a line, at its end. Whoever only reads about the scan does not need it.
const AGAIN: &str = ". Scan it again";
const MORE: &str = ". Go over the object once more";
const PRINTS: &str = ". A 3D printer needs a closed one";

struct Line {
    id: &'static str,
    title: &'static str,
    mark: &'static str,
    say: String,
    mend: Option<&'static str>,
    at: Option<Vec3>,
}

/// The mark for a share of which little is good.
fn marked(share: f64, [good, usual, bad]: [f64; 3]) -> &'static str {
    if share <= good { "good" } else if share <= usual { "fact" } else if share < bad { "look" } else { "bad" }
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
    if !say.starts_with("No gaps") || say.contains("too little") {
        return line("look", say, None);
    }
    let Some(well) = v["well_share"].as_f64().filter(|w| *w > 0.0) else { return line("fact", say, None) };
    let mark = if say == thin::WELL && well >= WELL { "good" } else { "fact" };
    line(mark, &format!("{say}. {} % of what was scanned was seen well, {} times or more", percent(well), cover::ENOUGH), None)
}

/// From the `seen` of model.check, and how far 95 of 100 points are from the mesh.
fn fine(spacing: f64, seen: &Value, off: Option<f64>) -> Line {
    let line = |mark, say| Line { id: "fine", title: "Fine", mark, say, mend: None, at: None };
    let Some(little) = seen["little_share"].as_f64() else { return line("unknown", format!("A point every {spacing} mm")) };
    let mark = marked(little, SELDOM);
    let close = off.filter(|v| *v >= 0.005).map_or(String::new(), |off| format!(". 95 % lie within {off:.2} mm of the mesh"));
    let say = match mark {
        "good" | "fact" => format!("A point every {spacing} mm. {} % of them were seen at least 3 times{close}", percent(1.0 - little)),
        _ => format!("A point every {spacing} mm. {} % of them were seen less than 3 times{close}{MORE}", percent(little)),
    };
    line(mark, say)
}

/// `all` frames belong to the scan, and `lost` of them are not in the model. `apart` is known after refining.
fn place(all: usize, lost: usize, refined: bool, apart: Option<f64>) -> Line {
    let line = |mark, say, mend| Line { id: "place", title: "In place", mark, say, mend, at: None };
    if let Some(apart) = apart.filter(|v| *v > MOVED[1]) {
        return line("bad", format!("Surfaces seen from different places lie {apart:.1} mm apart. That can happen when something moves during the scan{AGAIN}"), None);
    }
    let mark = marked(lost as f64 / all.max(1) as f64, ASTRAY);
    let mut say = match lost {
        0 => format!("All {all} frames are joined"),
        _ => format!("{lost} of {all} frames could not be joined and are left out"),
    };
    if let Some(apart) = apart {
        say += &format!(". Surfaces seen from different places lie {apart:.1} mm apart");
    }
    // That they are joined does not say that they fit.
    let fits = apart.is_some_and(|v| v <= MOVED[0]);
    let mark = if mark == "good" && !fits { "fact" } else { mark };
    match refined {
        true => line(mark, say, None),
        // It costs nothing but time.
        false => line(if mark == "bad" { mark } else { "look" }, format!("{say}. Refine was not done yet"), Some("scan.refine")),
    }
}

/// For a scan of which the disk lacks a part: the rest of it would be counted for all.
fn uncounted(why: &str) -> Line {
    Line { id: "place", title: "In place", mark: "unknown", say: format!("The frames cannot be counted now, as {why}"), mend: None, at: None }
}

fn colours(all: usize, with: usize) -> Line {
    let line = |mark, say| Line { id: "colours", title: "Colours", mark, say, mend: None, at: None };
    match with {
        0 => line("look", "There are none. They are taken only while the colour light is on".into()),
        n if n == all => line("good", "All frames have them".into()),
        n => line("look", format!("{n} of {all} frames have them. They are taken only while the colour light is on")),
    }
}

/// Which triangles of a mesh show what was not scanned. Those of some kinds are marked, as seen 0
/// times; the others have no scanned point near them. `scaled` is how the mesh was made larger
/// since, which the points were not. None when nothing tells, as of a model that was made elsewhere.
pub(super) fn filled_in(mesh: &Model, points: Option<&Model>, scaled: Option<&Scaled>) -> Option<Vec<bool>> {
    let (all, back) = (mesh.mesh(), mesh.level.inverse());
    let points = points.filter(|p| p.frames > 0 && !p.mesh().corners.is_empty());
    let marked = all.corners.par_iter().any(|c| c[3] & 0xff != 0);
    if points.is_none() && !marked {
        return None;
    }
    let times = scaled.and_then(Scaled::times).unwrap_or(1.0);
    let near = points.map_or(1.0, |p| times * NEAR[0] * p.spacing).max(NEAR[1] * mesh.spacing);
    let cell = |p: Vec3| p.map(|v| (v / near).floor() as i32);
    let mut scanned: HashMap<[i32; 3], Vec<Vec3>> = HashMap::new();
    for c in points.into_iter().flat_map(|p| p.mesh().corners.iter().map(move |c| p.level.apply(position(c, p.spacing)))) {
        let p = back.apply(c);
        let p = scaled.map_or(p, |s| s.done(p));
        scanned.entry(cell(p)).or_default().push(p);
    }
    let seen = |p: Vec3| {
        let [x, y, z] = cell(p);
        (0..27).any(|i| scanned.get(&[x + i % 3 - 1, y + i / 3 % 3 - 1, z + i / 9 - 1]).is_some_and(|all| all.iter().any(|q| finish::length(finish::minus(*q, p)) < near)))
    };
    Some(all.triangles.par_iter().map(|t| {
        let corners = t.map(|i| &all.corners[i as usize]);
        let p = corners.map(|c| position(c, mesh.spacing));
        marked && corners.iter().all(|c| c[3] & 0xff == 0) || !scanned.is_empty() && !seen(std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0))
    }).collect())
}

/// The share of the surface that those triangles are.
pub(super) fn share(mesh: &Model, of: &[bool]) -> f64 {
    let all = mesh.mesh();
    let (some, whole) = all.triangles.par_iter().zip(of).map(|(t, of)| {
        let p = t.map(|i| position(&all.corners[i as usize], mesh.spacing));
        let area = finish::length(cross(finish::minus(p[1], p[0]), finish::minus(p[2], p[0])));
        (if *of { area } else { 0.0 }, area)
    }).reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    some / whole.max(1e-12)
}

/// The same as a person would say it: this, that and the other.
pub(super) fn listed(all: &[&str]) -> String {
    match all {
        [] => String::new(),
        [one] => one.to_string(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// Of the surface that was not scanned.
pub(super) fn how_much(filled: f64, sides: &[&str]) -> String {
    let share = if filled < 0.01 { "Less than 1".to_string() } else { percent(filled).to_string() };
    let lie = if sides.is_empty() { String::new() } else { format!(". Large parts of that lie {}", listed(sides)) };
    format!("{share} % of the surface is filled in, not scanned{lie}")
}

/// `edges` are the open ones, their lengths and middles, the longest first; None without a mesh of the scan as it is now.
/// `filled` is the share of its surface that was not scanned, and the sides on which much of that is.
fn closed(edges: Option<&[(f64, Vec3)]>, (filled, sides): (f64, &[&str])) -> Line {
    let at = edges.and_then(|all| all.first()).map(|e| e.1);
    let line = |mark, say, mend| Line { id: "mesh", title: "Mesh", mark, say, mend, at };
    match edges {
        None => line("look", "There is none of the scan as it is now".into(), Some("model.mesh")),
        Some([]) if filled == 0.0 => line("fact", "Closed".into(), None),
        Some([]) => line(if filled > FILLED { "look" } else { "fact" }, format!("Closed. {}", how_much(filled, sides)), None),
        Some([(one, _)]) => line("look", format!("One open edge, {one:.0} mm around{PRINTS}"), Some("mesh.problems")),
        Some(all) => line("look", format!("{} open edges, the longest {:.0} mm around{PRINTS}", all.len(), all[0].0), Some("mesh.problems")),
    }
}

fn size(size: &Value, table: bool) -> Line {
    let mm = |k: usize| size[k].as_f64().unwrap_or(0.0);
    let say = format!("{:.1} × {:.1} × {:.1} mm", mm(0), mm(1), mm(2));
    match table {
        true => Line { id: "size", title: "Size", mark: "look", say: format!("{say}. The table is not hidden, and counts as far as it was not cut away"), mend: Some("model.table"), at: None },
        false => Line { id: "size", title: "Size", mark: "fact", say, mend: None, at: None },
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
    let (name, made, told, table, frames, spacing, points, scaled) = {
        let s = env.shared.lock();
        let j = &s.joining;
        let made = j.made.clone().filter(|_| j.mesh_current());
        (name_of(j).cloned(), made, j.report, j.table && !j.finish.no_table, j.frames, j.spacing, j.model.clone().filter(|_| j.frames > 0), j.editing.scaled())
    };
    let mut lines = vec![covered(gaps.as_ref().map_err(|e| e.why.as_str()))];
    // That of the points, not of a mesh made of them.
    let spacing = if frames > 0 { spacing } else { check["spacing_mm"].as_f64().unwrap_or(0.0) };
    lines.push(fine(spacing, &check["seen"], made.as_ref().map(|m| m.apart.most)));
    // A finished model of EXStar has no frames, and a scan that was not saved has no folder.
    let folder = name.filter(|_| frames > 0).and_then(|name| frames::find(env.scans, &name));
    if let Some(why) = folder.as_deref().and_then(frames::lacking) {
        lines.push(uncounted(&why));
    } else if let Some((recording, notes)) = folder.and_then(|dir| Some((Recording::open(&dir).ok()?, Notes::load(&dir).ok()?))) {
        let mine: Vec<usize> = (0..recording.len()).filter(|&i| recording.usable(i, &notes)).collect();
        // The same number as at the bottom of the window.
        let lost = mine.len().saturating_sub(frames);
        if !mine.is_empty() {
            lines.push(place(mine.len(), lost, told.is_some() || notes.poses.iter().any(Option::is_some), told.map(|r| between(r.after))));
            lines.push(colours(mine.len(), mine.iter().filter(|&&i| recording.has_color(i)).count()));
        }
    }
    let edges = made.as_ref().map(|m| {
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
    // Only a closed one is asked about.
    let filled = made.filter(|_| edges.as_ref().is_some_and(Vec::is_empty)).and_then(|m| {
        let made_up = filled_in(&m.model, points.as_deref(), scaled.as_ref())?;
        Some((share(&m.model, &made_up), packing::filled_sides(&m.model, &made_up, 0.0)))
    });
    let (filled, sides) = filled.unwrap_or_default();
    lines.push(closed(edges.as_deref(), (filled, &sides.iter().map(|s| s.0).collect::<Vec<_>>())));
    // Nothing much is under a real table; otherwise a flat side of the object was taken for one.
    let over = |k: usize| check["over_table_mm"][k].as_f64().unwrap_or(0.0);
    let stands = over(1) >= -over(0);
    lines.push(size(&check["size_mm"], table && stands));
    let told = |l: Line| {
        let mut fact = [AGAIN, MORE, PRINTS].iter().fold(&l.say[..], |say, end| say.strip_suffix(end).unwrap_or(say));
        // What scan.advice says is the finding, and then what to do.
        if l.id == "covered" && ["look", "bad"].contains(&l.mark) {
            fact = fact.split(". ").next().unwrap_or(fact);
        }
        let mut v = json!({ "id": l.id, "mark": l.mark, "title": l.title, "say": l.say, "fact": fact, "mend": l.mend });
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
        assert_eq!(told(Thin::default()), ("fact", None));
        // No gaps alone are no praise, and what was not scanned is none either.
        assert_eq!([0.79, 0.8].map(|well| told(Thin { well, ..Default::default() }).0), ["fact", "good"]);
        let below = covered(Ok(&json!({ "advice": "No gaps found. The underside was not scanned", "spots": [], "well_share": 0.9 })));
        assert_eq!((below.mark, &below.say[..]), ("fact", "No gaps found. The underside was not scanned. 90 % of what was scanned was seen well, 15 times or more"));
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
        assert_eq!(of(fine(0.5, &json!({ "little_share": 0.3 }), Some(0.1))), ("fact", None));
        assert_eq!(fine(0.5, &json!({ "little_share": 0.08 }), Some(0.1)).say, "A point every 0.5 mm. 92 % of them were seen at least 3 times. 95 % lie within 0.10 mm of the mesh");
        assert_eq!(of(fine(0.5, &json!({ "little_share": 0.7 }), None)), ("bad", None));
        assert_eq!(of(fine(0.5, &Value::Null, None)), ("unknown", None));
        assert_eq!(of(place(400, 0, true, Some(0.4))), ("good", None));
        assert_eq!([place(400, 0, true, None).mark, place(400, 0, true, Some(0.9)).mark, place(400, 9, true, Some(0.4)).mark], ["fact"; 3]);
        assert_eq!(of(place(400, 4, false, None)), ("look", Some("scan.refine")));
        assert_eq!(of(place(400, 200, true, Some(0.4))), ("bad", None));
        assert_eq!(of(place(400, 0, true, Some(2.0))), ("bad", None));
        assert_eq!(of(uncounted("its last frames are not on the disk")), ("unknown", None));
        assert_eq!((colours(9, 9).mark, colours(9, 0).mark), ("good", "look"));
        assert_eq!(of(closed(None, (0.0, &[]))), ("look", Some("model.mesh")));
        assert_eq!([0.0, 0.004, 0.04].map(|v| closed(Some(&[]), (v, &[])).mark), ["fact"; 3]);
        let filled = closed(Some(&[]), (0.214, &["on the left", "at the back", "underneath"]));
        assert!(filled.mark == "look" && filled.say == "Closed. 21 % of the surface is filled in, not scanned. Large parts of that lie on the left, at the back and underneath");
        let open = closed(Some(&[(120.0, [1.0; 3]), (8.0, [2.0; 3])]), (0.0, &[]));
        assert!(open.say.starts_with("2 open edges, the longest 120 mm") && open.at == Some([1.0; 3]));
        assert_eq!(of(size(&json!([1, 2, 3]), true)), ("look", Some("model.table")));
    }

    /// A ball 40 mm wide of which the top 12 mm were not scanned.
    #[test]
    fn what_was_filled_is_known_with_and_without_marks() {
        let ball = |leave_out: fn(Vec3) -> bool| crate::finish::tests::ball(leave_out);
        let model = |mesh: Mesh| Model::finished(mesh, 1.0, Pose { t: [9.0, 8.0, 7.0], ..Pose::default() }, crate::parts::next_version());
        // Points alone, of the corners that are left.
        let scanned = Mesh { corners: ball(|_| false).corners.into_iter().filter(|c| position(c, 1.0)[2] < 48.0).collect(), triangles: Vec::new() };
        let (whole, mut points) = (model(ball(|_| false)), model(scanned));
        points.frames = 1;
        let of = |m: &Model, p: Option<&Model>| share(m, &filled_in(m, p, None).unwrap());
        assert_eq!(of(&whole, None), 0.0);
        // A cap has the share of the surface that it has of the height.
        let found = of(&whole, Some(&points));
        assert!(found > 0.2 && found < 0.31, "{found}");
        let mut marked = ball(|_| false);
        marked.corners.iter_mut().filter(|c| position(c, 1.0)[2] > 47.9).for_each(|c| c[3] &= !0xff);
        // Nothing at all is known of a mesh that was made elsewhere.
        let mut other = ball(|_| false);
        other.corners.iter_mut().for_each(|c| c[3] &= !0xff);
        assert!(filled_in(&model(other), None, None).is_none());
        let found = of(&model(marked), None);
        assert!(found > 0.24 && found < 0.31, "{found}");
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
            assert!(!l["say"].as_str().unwrap().ends_with('.') && l["say"].as_str().unwrap().starts_with(l["fact"].as_str().unwrap()), "{l}");
        }
        rig.shared.lock().joining.on = true;
        assert_eq!(rig.run("model.report", json!({}), false).unwrap_err().hint, "scan.pause");
    }
}
