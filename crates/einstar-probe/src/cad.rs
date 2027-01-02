//! Reads a design of SolidCraft, or a STEP file, as a model to compare with. Both hold exact
//! shapes and no triangles, so the command line that comes with an installed SolidCraft makes
//! them. It gets a copy in a folder of its own: what it writes never lies beside the file.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::calibration::Vec3;
use crate::finish::minus;
use crate::planes::cross;
use crate::refine::{Progress, STOPPED};
use crate::solidcraft;
use crate::track::dot;

/// The ends of the names of files that are read this way.
pub const KINDS: [&str; 4] = ["sc", "solidcraft", "step", "stp"];
/// How far the triangles may be from the exact shape, in mm: far less than a scan is off.
const CHORD: &str = "0.02";
/// A large design is built up step by step, which can take minutes.
const LONGEST: Duration = Duration::from_secs(600);

/// A face as it was designed.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)] // Until fitted shapes are checked against them.
pub struct Face {
    pub body: String,
    pub name: String,
    /// What it is exactly, in the space of the file and in mm: `type` is plane (point, normal),
    /// cylinder (origin, axis, radius), cone (apex, axis, half_angle), sphere (center, radius),
    /// torus, nurbs or other.
    pub surface: Value,
    /// Its triangles in the reference.
    pub triangles: std::ops::Range<usize>,
}

#[derive(Debug, Default)]
pub struct Design {
    pub points: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    pub faces: Vec<Face>,
}

fn step(kind: &str) -> bool {
    matches!(kind, "step" | "stp")
}

/// The program that reads such a file, or what to do without it.
pub fn reader(kind: &str) -> Result<PathBuf, String> {
    solidcraft::find().map(|p| p.with_file_name("solidcraft-cli.exe")).filter(|p| p.is_file()).ok_or_else(|| {
        let what = if step(kind) { "STEP files" } else { "SolidCraft designs" };
        format!("{what} can be read only with SolidCraft on this computer, and it was not found. Save the part as STL or 3MF in your CAD program, with a deviation of 0.01 mm")
    })
}

/// A new folder for one file, which goes with all that is in it.
struct Aside(PathBuf);

impl Aside {
    fn new() -> Result<Self, String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("einstar-cad-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        // Not one that is there already: everything in it is deleted afterwards.
        std::fs::create_dir(&dir).map_err(|e| format!("There is no place for a copy of the file: {e}"))?;
        Ok(Aside(dir))
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        let _unused = std::fs::remove_dir_all(&self.0);
    }
}

pub fn read(file: &Path, kind: &str, progress: Progress) -> Result<Design, String> {
    let program = reader(kind)?;
    let aside = Aside::new()?;
    let at = |name: &str| aside.0.join(name);
    let (copy, design, out) = (at(&format!("model.{kind}")), at("design.sc"), at("model.json"));
    std::fs::copy(file, &copy).map_err(|e| format!("The file cannot be read: {e}"))?;
    let until = Instant::now() + LONGEST;
    let mut go = |args: &[&std::ffi::OsStr]| {
        let mut c = Command::new(&program);
        c.args(args).current_dir(&aside.0);
        run(c, &at("said.txt"), until, progress)
    };
    let from = if step(kind) {
        go(&["run".as_ref(), copy.as_ref(), "--save".as_ref(), design.as_ref(), "--quiet".as_ref()])?;
        &design
    } else {
        &copy
    };
    go(&["export-snapshot".as_ref(), from.as_ref(), "--out".as_ref(), out.as_ref(), "--tolerance".as_ref(), CHORD.as_ref()])?;
    let size = std::fs::metadata(&out).map_err(|_| "SolidCraft made nothing of this file".to_string())?.len();
    if size > 2 * crate::reference::LARGEST {
        return Err("This design has too many faces to compare with. Save it as STL with fewer triangles".into());
    }
    let text = std::fs::read(&out).map_err(|e| format!("What SolidCraft made of the file cannot be read: {e}"))?;
    from_snapshot(&text)
}

/// Runs it to its end, and ends it when that takes too long or nobody wants it any more.
fn run(mut c: Command, said: &Path, until: Instant, progress: Progress) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(NO_WINDOW);
    }
    // Into a file: a pipe that nobody empties would stop it.
    let words = std::fs::File::create(said).map_err(|e| format!("There is no place for a copy of the file: {e}"))?;
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(words).spawn().map_err(|e| format!("SolidCraft cannot be started: {e}"))?;
    let why = loop {
        match child.try_wait() {
            Ok(Some(done)) if done.success() => return Ok(()),
            Ok(Some(_)) => {
                let words = std::fs::read(said).unwrap_or_default();
                return Err(refused(&String::from_utf8_lossy(&words), said.parent()));
            }
            Ok(None) => {}
            Err(e) => break format!("SolidCraft does not answer: {e}"),
        }
        if !progress("Reading the design with SolidCraft", 0.0) {
            break STOPPED.into();
        }
        if Instant::now() > until {
            break "SolidCraft needs more than 10 minutes for this file. Save it as STL or 3MF from your CAD program".into();
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _unused = child.kill();
    let _unused = child.wait();
    Err(why)
}

/// What it said last, without the folder of the copy, which means nothing to anyone.
fn refused(words: &str, folder: Option<&Path>) -> String {
    const MOST: usize = 200;
    let said = words.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("it did not say why");
    let mut said = said.trim_start_matches("error: ").to_string();
    if let Some(folder) = folder {
        said = said.replace(&format!("{}{}", folder.display(), std::path::MAIN_SEPARATOR), "");
    }
    if said.chars().count() > MOST {
        said = said.chars().take(MOST).chain(['…']).collect();
    }
    format!("SolidCraft cannot read this file ({}). Save it as STL or STEP from your CAD program", said.trim_end_matches('.'))
}

/// From what `export-snapshot` writes. Fields are only ever added to it.
fn from_snapshot(text: &[u8]) -> Result<Design, String> {
    let damaged = || "What SolidCraft made of the file cannot be read. Save it as STL from your CAD program".to_string();
    let mut all: Value = serde_json::from_slice(text).map_err(|_| damaged())?;
    if all["unit"] != "mm" {
        return Err(damaged());
    }
    let mut made = Design::default();
    for body in all["bodies"].as_array_mut().ok_or_else(damaged)? {
        let first = made.points.len();
        let points: Vec<Vec3> = serde_json::from_value(body["positions"].take()).map_err(|_| damaged())?;
        made.points.extend(points);
        let words = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let name = words(&body["name"]);
        for face in body["faces"].as_array_mut().ok_or_else(damaged)? {
            let begin = made.triangles.len();
            let triangles: Vec<[u32; 3]> = serde_json::from_value(face["triangles"].take()).map_err(|_| damaged())?;
            for t in triangles {
                let t = t.map(|i| first + i as usize);
                if t.iter().any(|&i| i >= made.points.len()) {
                    return Err(damaged());
                }
                let [a, b, c] = t.map(|i| made.points[i]);
                let n = cross(minus(b, a), minus(c, a));
                // A reference leaves out those without a surface; the faces count without them.
                if dot(n, n) > 0.0 {
                    made.triangles.push(t.map(|i| i as u32));
                }
            }
            made.faces.push(Face { body: name.clone(), name: words(&face["name"]), surface: face["surface"].take(), triangles: begin..made.triangles.len() });
        }
    }
    if made.triangles.is_empty() {
        return Err("There is no solid in this design to compare with".into());
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot() -> Value {
        // Two bodies: a corner of a block, and a single triangle with one that has no surface.
        json!({ "schema": 1, "unit": "mm", "bodies": [
            { "name": "Block", "closed": false, "positions": [[0, 0, 0], [10, 0, 0], [10, 10, 0], [0, 10, 0], [0, 0, 5]], "faces": [
                { "name": "top", "surface": { "type": "plane", "point": [0, 0, 0], "normal": [0, 0, 1] }, "triangles": [[0, 1, 2], [0, 2, 3]] },
                { "name": "side", "surface": { "type": "cylinder", "origin": [0, 0, 0], "axis": [0, 0, 1], "radius": 2.5 }, "triangles": [[0, 1, 4]] } ] },
            { "name": "Pin", "closed": false, "positions": [[20, 0, 0], [21, 0, 0], [20, 1, 0]], "faces": [
                { "name": "end", "surface": { "type": "other" }, "triangles": [[0, 0, 1], [0, 1, 2]] } ] },
        ] })
    }

    #[test]
    fn a_design_keeps_what_its_faces_are() {
        let d = from_snapshot(snapshot().to_string().as_bytes()).unwrap();
        assert_eq!((d.points.len(), d.triangles.len(), d.faces.len()), (8, 4, 3));
        assert!(d.faces[1].surface["radius"] == 2.5 && d.faces[1].triangles == (2..3) && d.faces[1].body == "Block");
        // The second body's numbers follow those of the first.
        assert!(d.faces[2].triangles == (3..4) && d.triangles[3] == [5, 6, 7]);
        let r = crate::reference::Reference::new(d.points, d.triangles, 1.0).unwrap();
        assert_eq!(r.triangles.len(), d.faces.last().unwrap().triangles.end);
    }

    #[test]
    fn damaged_or_empty_designs_are_refused() {
        for text in ["", "{}", r#"{"unit":"mm","bodies":[{"name":"a"}]}"#, r#"{"unit":"inch","bodies":[]}"#, r#"{"unit":"mm","bodies":[{"positions":[[0,0,0]],"faces":[{"triangles":[[0,1,2]]}]}]}"#] {
            assert!(from_snapshot(text.as_bytes()).unwrap_err().contains("Save it as STL"), "{text}");
        }
        assert!(from_snapshot(br#"{"unit":"mm","bodies":[]}"#).unwrap_err().contains("no solid"));
    }

    #[test]
    fn says_what_it_was_told_and_the_way_out() {
        let folder = Path::new("C:/Temp/einstar-cad-1-0");
        let said = refused("loading\nerror: C:/Temp/einstar-cad-1-0\\model.step: invalid input: not a STEP file.\n\n", Some(folder));
        assert_eq!(said, "SolidCraft cannot read this file (model.step: invalid input: not a STEP file). Save it as STL or STEP from your CAD program");
        assert!(refused("", None).contains("did not say why") && refused(&"x".repeat(900), None).len() < 400);
    }

    #[test]
    fn without_solidcraft_it_says_what_to_do() {
        // Tests find none, wherever they run.
        let why = reader("stp").unwrap_err();
        assert!(why.contains("STEP files") && why.contains("Save the part as STL"), "{why}");
        assert!(reader("sc").unwrap_err().contains("SolidCraft designs"));
    }

    #[test]
    #[cfg(windows)]
    fn it_ends_when_told_and_leaves_nothing() {
        let aside = Aside::new().unwrap();
        let (dir, said) = (aside.0.clone(), aside.0.join("said.txt"));
        let wait = || {
            let mut c = Command::new("ping");
            c.args(["-n", "30", "127.0.0.1"]);
            c
        };
        let (began, soon) = (Instant::now(), Instant::now() + Duration::from_secs(60));
        let mut asked = 0;
        assert_eq!(run(wait(), &said, soon, &mut |_, _| { asked += 1; asked < 3 }).unwrap_err(), STOPPED);
        assert!(run(wait(), &said, Instant::now(), &mut |_, _| true).unwrap_err().contains("10 minutes"));
        assert!(began.elapsed() < Duration::from_secs(10));
        let mut fails = Command::new("cmd");
        fails.args(["/C", "echo error: this is why 1>&2 & exit 3"]);
        assert!(run(fails, &said, soon, &mut |_, _| true).unwrap_err().contains("(this is why)"));
        drop(aside);
        assert!(!dir.exists());
    }
}
