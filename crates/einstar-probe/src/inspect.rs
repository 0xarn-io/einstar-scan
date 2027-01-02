//! What somebody measures on a scan, kept with it in a file of its own, so that it is there
//! again when the scan is opened. Nothing here changes the scan.
//!
//! Kept are the places that were pressed and what was asked for, beside what was found. So
//! everything can be measured again when the scan has changed.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::calibration::Vec3;
use crate::dims::{self, Wanted, What};
use crate::live::Joining;
use crate::parts::Model;
use crate::project;
use crate::shapes::{self, Ask, Dot, Fitted, Form, Kind};
use crate::track::Pose;

/// Lies beside the frames.
pub const FILE: &str = "inspection.json";
/// All the files that can be there because of this.
pub const FILES: [&str; 3] = [FILE, "inspection.json.new", "inspection.json.bad"];
/// More are of no use to anybody, and the state has to stay small.
pub const MOST: usize = 200;

/// A shape somebody asked for. Places are in the grid of the scan, which stays as it is when
/// the scan is put upright.
#[derive(Clone)]
pub struct Shape {
    pub id: u64,
    pub name: String,
    pub kind: Kind,
    places: Vec<Vec3>,
    near: Option<f64>,
    grow: bool,
    within: Option<f64>,
    /// What was found last, or why it is not there any more.
    pub found: Result<Fitted, String>,
}

/// A dimension somebody asked for.
#[derive(Clone)]
pub struct Dimension {
    pub id: u64,
    pub name: String,
    pub what: What,
    /// The shapes it is between, or the one it is of.
    pub of: Vec<u64>,
    pub wanted: Option<Wanted>,
}

pub use crate::report::Table;

/// All that is measured on a scan.
#[derive(Clone, Default)]
pub struct Kept {
    /// Counts the changes.
    pub version: u64,
    /// The model all of it was measured on. None after opening a scan.
    of: Option<u64>,
    next: u64,
    pub shapes: Vec<Shape>,
    pub dimensions: Vec<Dimension>,
}

fn moved(f: &Fitted, pose: &Pose) -> Fitted {
    Fitted { form: f.form.moved_by(pose), along: Pose { t: [0.0; 3], ..*pose }.apply(f.along), ..f.clone() }
}

impl Shape {
    fn ask(&self, level: &Pose) -> Ask {
        Ask { kind: self.kind, at: self.places.iter().map(|p| level.apply(*p)).collect(), near: self.near, grow: self.grow, within: self.within }
    }

    /// As it lies in the levelled space.
    pub fn fitted(&self, level: &Pose) -> Result<Fitted, &str> {
        self.found.as_ref().map(|f| moved(f, level)).map_err(String::as_str)
    }

    pub fn json(&self, level: &Pose) -> Value {
        let mut v = match self.fitted(level) {
            Ok(f) => f.json(),
            Err(why) => json!({ "kind": self.kind.name(), "lost": why }),
        };
        (v["id"], v["name"]) = (json!(self.id), json!(self.name));
        v
    }

    /// For the file, with every digit.
    fn kept(&self) -> Value {
        json!({
            "id": self.id, "name": self.name, "kind": self.kind.name(), "places": self.places, "near_mm": self.near, "grow": self.grow, "within_mm": self.within,
            "found": self.found.as_ref().ok().map(|f| json!({
                "at": f.form.at, "way": f.form.way, "radius": f.form.radius, "slope": f.form.slope, "hollow": f.form.hollow, "points": f.points, "scatter": f.scatter,
                "uneven": f.uneven, "most": f.most, "size": f.size, "along": f.along, "seen": f.seen, "sure": f.sure, "sure_way": f.sure_way,
            })),
            "lost": self.found.as_ref().err(),
        })
    }

    fn read(v: &Value) -> Option<Self> {
        let list = |v: &Value| -> Option<Vec<f64>> { v.as_array()?.iter().map(Value::as_f64).collect() };
        let place = |v: &Value| -> Option<Vec3> { list(v)?.try_into().ok() };
        let kind = Kind::named(v["kind"].as_str()?)?;
        let f = &v["found"];
        let found = if f.is_object() {
            let number = |name: &str| f[name].as_f64();
            Ok(Fitted {
                form: Form { kind, at: place(&f["at"])?, way: place(&f["way"])?, radius: number("radius")?, slope: number("slope")?, hollow: f["hollow"] == true },
                points: f["points"].as_u64()? as usize, scatter: number("scatter")?, most: number("most")?, size: list(&f["size"])?.try_into().ok()?,
                along: place(&f["along"])?, seen: number("seen")?, sure: number("sure")?, sure_way: number("sure_way")?,
                uneven: [f["uneven"][0].as_f64(), f["uneven"][1].as_f64()],
            })
        } else {
            Err(v["lost"].as_str()?.to_string())
        };
        Some(Shape {
            id: v["id"].as_u64()?, name: v["name"].as_str()?.into(), kind, places: v["places"].as_array()?.iter().map(place).collect::<Option<_>>()?,
            near: v["near_mm"].as_f64(), grow: v["grow"] != false, within: v["within_mm"].as_f64(), found,
        })
    }
}

impl Dimension {
    fn kept(&self) -> Value {
        json!({ "id": self.id, "name": self.name, "what": self.what.name(), "of": self.of, "nominal": self.wanted.map(|w| w.nominal), "limits": self.wanted.map(|w| w.limits) })
    }

    fn read(v: &Value) -> Option<Self> {
        let limits = || Some([v["limits"][0].as_f64()?, v["limits"][1].as_f64()?]);
        Some(Dimension {
            id: v["id"].as_u64()?, name: v["name"].as_str()?.into(), what: What::named(v["what"].as_str()?)?,
            of: v["of"].as_array()?.iter().map(Value::as_u64).collect::<Option<_>>()?,
            wanted: v["nominal"].as_f64().map(|nominal| Some(Wanted { nominal, limits: limits()? })).unwrap_or(None),
        })
    }
}

impl Kept {
    /// What a dimension comes out as now, in the levelled space.
    pub fn measure(&self, d: &Dimension, level: &Pose) -> Result<dims::Value, String> {
        let of: Vec<Fitted> = d.of.iter().map(|id| {
            let s = self.shapes.iter().find(|s| s.id == *id).ok_or("A shape it belongs to was deleted")?;
            s.fitted(level).map_err(|_| format!("{} is not found any more", s.name))
        }).collect::<Result<_, String>>()?;
        dims::measure(d.what, &of.iter().collect::<Vec<_>>(), d.wanted.map(|w| w.nominal))
    }

    pub fn told_of(&self, d: &Dimension, level: &Pose) -> Value {
        let mut v = json!({ "id": d.id, "name": d.name, "what": d.what.name(), "of": d.of, "unit": d.what.unit() });
        if let Some(w) = d.wanted {
            (v["nominal"], v["limits"]) = (json!(w.nominal), json!(w.limits));
        }
        let mm = |v: f64| (v * 1000.0).round() / 1000.0 + 0.0;
        match self.measure(d, level) {
            Ok(m) => {
                (v["value"], v["give_or_take"], v["ends"]) = (json!(mm(m.value)), json!(mm(m.sure)), json!(m.ends.map(|e| e.map(mm))));
                if let Some(w) = d.wanted {
                    (v["off"], v["verdict"]) = (json!(mm(m.value - w.nominal)), json!(m.against(&w).name()));
                }
            }
            Err(why) => v["lost"] = json!(why),
        }
        v
    }

    /// Keeps another dimension if it can be measured. Returns its number.
    pub fn dimension(&mut self, what: What, of: Vec<u64>, wanted: Option<Wanted>, name: Option<String>, level: &Pose) -> Result<u64, String> {
        let name = name.unwrap_or_else(|| {
            let word = ["Distance", "Angle", "Diameter", "Flatness", "Roundness", "Cylindricity"][what as usize];
            (1..).map(|n| format!("{word} {n}")).find(|n| self.dimensions.iter().all(|d| d.name != *n)).expect("one is free")
        });
        let new = Dimension { id: self.next + 1, name, what, of, wanted };
        self.measure(&new, level)?;
        self.dimensions.push(new);
        (self.next, self.version) = (self.next + 1, self.version + 1);
        Ok(self.next)
    }

    /// The dimensions as a table that spreadsheets open.
    pub fn csv(&self, scan: &str, level: &Pose) -> Vec<u8> {
        // Text that begins like a formula would be worked out there.
        let cell = |text: &str| format!("\"{}{}\"", if text.starts_with(['=', '+', '-', '@']) { "'" } else { "" }, text.replace('"', "\"\""));
        let number = |v: &Value| v.as_f64().map_or(String::new(), |v| v.to_string());
        let mut out = String::from("\u{feff}Name,Kind,Of,Unit,Nominal,Lower limit,Upper limit,Measured,Give or take,Off,Result\r\n");
        for d in &self.dimensions {
            let v = self.told_of(d, level);
            let of: Vec<&str> = d.of.iter().filter_map(|id| self.shapes.iter().find(|s| s.id == *id)).map(|s| s.name.as_str()).collect();
            let row = [
                cell(&d.name), cell(d.what.name()), cell(&of.join(" / ")), d.what.unit().into(), number(&v["nominal"]), number(&v["limits"][0]), number(&v["limits"][1]),
                number(&v["value"]), number(&v["give_or_take"]), number(&v["off"]), cell(v["verdict"].as_str().or(v["lost"].as_str()).unwrap_or_default()),
            ];
            out += &(row.join(",") + "\r\n");
        }
        out += "\r\nName,Kind,Points,Scatter mm,Diameter mm,Give or take mm,Seen degrees,Hole\r\n";
        for s in &self.shapes {
            let v = s.json(level);
            let row = [
                cell(&s.name), cell(s.kind.name()), number(&v["points"]), number(&v["scatter_mm"]), number(&v["diameter_mm"]), number(&v["give_or_take_mm"]), number(&v["seen_degrees"]),
                if v["hollow"] == true { "yes".into() } else { v["lost"].as_str().map(cell).unwrap_or_default() },
            ];
            out += &(row.join(",") + "\r\n");
        }
        out += &format!("\r\n{}\r\n{}\r\n", cell(&format!("Scan: {scan}")), cell("Measured with a handheld scanner, good to about 0.1 mm at best. Not a certified measurement."));
        out.into_bytes()
    }

    /// The same for a page to print: the dimensions, and the shapes they are of. Without what
    /// there is none of. Only signs that the fonts of a PDF have.
    pub fn tables(&self, level: &Pose) -> Vec<Table> {
        let first = |word: &str| word.chars().take(1).flat_map(char::to_uppercase).chain(word.chars().skip(1)).collect::<String>();
        let heads = |all: &[&str]| all.iter().map(|h| h.to_string()).collect::<Vec<_>>();
        let plus = |v: f64| format!("{:+.2}", v + 0.0);
        let mut out = Vec::new();
        if !self.dimensions.is_empty() {
            // What the verdict alone leaves open is told under the table.
            let (mut form, mut open) = (false, String::new());
            let rows = self.dimensions.iter().map(|d| {
                let unit = if d.what == What::Angle { "°" } else { " mm" };
                let of: Vec<&str> = d.of.iter().filter_map(|id| self.shapes.iter().find(|s| s.id == *id)).map(|s| s.name.as_str()).collect();
                let one_limit = d.what.form();
                form |= one_limit;
                let should = d.wanted.map_or("-".into(), |w| match w.limits {
                    [_, high] if one_limit => format!("at most {high:.2}{unit}"),
                    [low, high] if low == -high => format!("{:.2} ±{high:.2}{unit}", w.nominal),
                    [low, high] => format!("{:.2} {} {}{unit}", w.nominal, plus(high), plus(low)),
                });
                let (found, off, right) = match self.measure(d, level) {
                    Err(why) => {
                        open += &format!(" {}: {why}.", d.name);
                        ("-".into(), "-".into(), None)
                    }
                    Ok(m) => {
                        let right = d.wanted.and_then(|w| match m.against(&w) {
                            dims::Verdict::Right => Some(true),
                            dims::Verdict::Wrong => Some(false),
                            _ => {
                                open += &format!(" {}: too close to the limit to tell.", d.name);
                                None
                            }
                        });
                        (format!("{:.2} ±{:.2}{unit}", m.value, m.sure), d.wanted.filter(|_| !one_limit).map_or("-".into(), |w| format!("{}{unit}", plus(m.value - w.nominal))), right)
                    }
                };
                (vec![d.name.clone(), first(d.what.name()), of.join(", "), should, found, off], right)
            }).collect();
            let more = if form { " Flatness, roundness and cylindricity hold some of the scanner's own scatter, so they come out a little too large." } else { "" };
            out.push(Table {
                title: "Dimensions".into(), head: heads(&["Name", "What", "Of", "Should be", "Measured", "Off"]), rows,
                note: format!("Measured with a handheld scanner, good to about 0.1 mm at best. Not a certified measurement.{more}{open}"),
            });
        }
        if !self.shapes.is_empty() {
            let rows = self.shapes.iter().map(|s| {
                let mut row = vec![s.name.clone(), first(s.kind.name())];
                match s.fitted(level) {
                    Err(why) => row.extend([why.to_string(), "-".into(), "-".into(), "-".into()]),
                    Ok(f) => {
                        let size = if s.kind == Kind::Plane { format!("{:.1} × {:.1} mm", f.size[0], f.size[1]) } else { format!("Ø {:.2} ±{:.2} mm", 2.0 * f.form.radius, f.sure) };
                        if f.form.hollow {
                            row[1] += ", hollow";
                        }
                        let seen = if s.kind == Kind::Plane { "-".into() } else { format!("{:.0} %", 100.0 * f.seen) };
                        row.extend([size, f.points.to_string(), format!("{:.2} mm", f.scatter), seen]);
                    }
                }
                (row, None)
            }).collect();
            out.push(Table {
                title: "Shapes".into(), head: heads(&["Name", "Kind", "Size", "Points", "Scatter", "Seen"]), rows,
                note: "Scatter: how far the points lie from the shape, as a mean square. Seen: the share of the way round, or of the whole ball, that was scanned.".into(),
            });
        }
        out
    }

    /// What was kept with the scan in this folder. Nothing when there is no such file. One that
    /// cannot be read is put aside and not written over.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let file = dir.join(FILE);
        let text = match std::fs::read(&file) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Kept::default()),
            other => other.map_err(|e| format!("{}: {e}", file.display()))?,
        };
        let read = |v: Value| -> Option<Self> {
            let shapes = v["shapes"].as_array()?.iter().map(Shape::read).collect::<Option<Vec<_>>>()?;
            // A file from before there were dimensions has none.
            let dimensions = v["dimensions"].as_array().into_iter().flatten().map(Dimension::read).collect::<Option<Vec<_>>>()?;
            // Each is worked out again and again, so more than can be made here would stop everything.
            if shapes.len() > MOST || dimensions.len() > MOST || dimensions.iter().any(|d| d.of.len() > 2) {
                return None;
            }
            Some(Kept { version: 1, of: None, next: v["next"].as_u64()?, shapes, dimensions })
        };
        match serde_json::from_slice(&text).ok().and_then(read) {
            Some(kept) => Ok(kept),
            None => {
                _ = std::fs::rename(&file, dir.join(FILES[2]));
                Err("What was measured on this scan could not be read, and was put aside".into())
            }
        }
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let v = json!({ "format": 1, "next": self.next, "shapes": self.shapes.iter().map(Shape::kept).collect::<Vec<_>>(), "dimensions": self.dimensions.iter().map(Dimension::kept).collect::<Vec<_>>() });
        project::put(&dir.join(FILE), &v)
    }

    /// Measured on this model, and nothing has changed since.
    pub fn current(&self, model: &Model) -> bool {
        self.of == Some(model.version) || self.shapes.is_empty()
    }

    /// Measures everything again on another model. Whatever is not found keeps its place in the
    /// list with why. Returns whether anything came out otherwise than before.
    pub fn again(&mut self, model: &Model, dots: &[Dot]) -> bool {
        let (back, mut changed) = (model.level.inverse(), false);
        for s in &mut self.shapes {
            let found = shapes::fit(dots, model.spacing, &s.ask(&model.level)).map(|f| moved(&f, &back));
            let same = match (&s.found, &found) {
                (Ok(a), Ok(b)) => a.points == b.points && (a.form.radius - b.form.radius).abs() < 1e-6 && (0..3).all(|k| (a.form.at[k] - b.form.at[k]).abs() < 1e-6),
                (a, b) => a == b,
            };
            if !same {
                s.found = found;
                changed = true;
            }
        }
        self.of = Some(model.version);
        self.version += 1;
        changed
    }

    /// Lays another shape through the scan and keeps it. Returns its number.
    pub fn add(&mut self, model: &Model, dots: &[Dot], ask: Ask, name: Option<String>) -> Result<u64, String> {
        let found = shapes::fit(dots, model.spacing, &ask)?;
        let back = model.level.inverse();
        self.next += 1;
        let name = name.unwrap_or_else(|| {
            let word = ["Plane", "Cylinder", "Sphere", "Cone"][ask.kind as usize];
            (1..).map(|n| format!("{word} {n}")).find(|n| self.shapes.iter().all(|s| s.name != *n)).expect("one is free")
        });
        self.shapes.push(Shape {
            id: self.next, name, kind: ask.kind, places: ask.at.iter().map(|p| back.apply(*p)).collect(), near: ask.near, grow: ask.grow, within: ask.within,
            found: Ok(moved(&found, &back)),
        });
        (self.of, self.version) = (Some(model.version), self.version + 1);
        Ok(self.next)
    }

    /// For the window and the page, in the space the model is shown in. Null while there is
    /// nothing, or no model yet to say how that lies.
    pub fn json(kept: &Arc<Kept>, j: &Joining) -> Value {
        match &j.model {
            Some(m) if !kept.shapes.is_empty() || !kept.dimensions.is_empty() => kept.told(m),
            _ => Value::Null,
        }
    }

    pub fn told(&self, m: &Model) -> Value {
        json!({ "version": self.version, "current": self.current(m), "shapes": self.shapes.iter().map(|s| s.json(&m.level)).collect::<Vec<_>>(), "dimensions": self.dimensions.iter().map(|d| self.told_of(d, &m.level)).collect::<Vec<_>>() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn more_than_can_be_made_here_is_put_aside() {
        let dir = std::env::temp_dir().join(format!("einstar-inspect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let one = |of: usize| json!({ "id": 1, "name": "D", "what": "diameter", "of": vec![1; of], "nominal": null, "limits": null });
        for (dimensions, good) in [(vec![one(1); MOST], true), (vec![one(1); MOST + 1], false), (vec![one(3)], false)] {
            std::fs::write(dir.join(FILE), json!({ "next": 2, "shapes": [], "dimensions": dimensions }).to_string()).unwrap();
            assert_eq!(Kept::load(&dir).is_ok(), good);
            assert_eq!(dir.join(FILES[2]).exists(), !good);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
