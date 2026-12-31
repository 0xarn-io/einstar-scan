//! `exstar-files info <file>` describes a scan or a group of scans as JSON.
//! `exstar-files mesh <file> <out.ply>` writes EXStar's mesh, a group's scans joined.
//! `exstar-files frame <file> <number> <folder>` writes one depth image and its picture.

use std::fs::{create_dir_all, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use exstar_files::{is_part_of_scan, Group, Pose, Project};
use serde_json::{json, Value};

const USAGE: &str = "exstar-files info <file>
exstar-files mesh <file> <out.ply>
exstar-files frame <file> <number, from 0> <folder>

<file> is any file of an EXStar scan, or a group (.sln_E10_ir) for info and mesh.";
/// Points or triangles held in memory at a time.
const CHUNK: usize = 1 << 20;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["info", file] => info(Path::new(file)),
        ["mesh", file, out] => mesh(Path::new(file), Path::new(out)),
        ["frame", file, number, folder] => frame(Path::new(file), number, Path::new(folder)),
        _ => Err(USAGE.into()),
    };
    match done {
        Ok(result) => {
            // Nobody may be listening any more; the work is done all the same.
            _ = writeln!(std::io::stdout(), "{result:#}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn info(path: &Path) -> Result<Value, String> {
    let scans = Group::open(path)?.scans;
    let scans: Vec<Value> = scans.iter().map(|(scan, pose)| describe(scan, pose)).collect::<Result<_, _>>()?;
    Ok(json!({ "scans": scans }))
}

fn describe(scan: &Project, pose: &Pose) -> Result<Value, String> {
    let setting = |name| scan.setting(name).map(|v| v.unwrap_or_default());
    let number = |name| setting(name).map(|v| v.parse::<f64>().ok());
    let mut problems = Vec::new();
    let frames = match scan.frames() {
        Ok(frames) => {
            problems.extend(frames.problem.clone());
            Some(frames.len())
        }
        Err(e) => {
            problems.push(e);
            None
        }
    };
    let model = match scan.model() {
        Ok(m) => json!({ "points": m.points, "triangles": m.triangles, "colors": m.has_colors() }),
        Err(e) => {
            problems.push(e);
            Value::Null
        }
    };
    Ok(json!({
        "file": scan.file("ir_E10_prj"),
        "software": setting("SOFTWARE")?,
        "point_spacing_mm": number("DIS")?,
        "color": matches!(setting("TEX")?.as_str(), "1" | "true"),
        "frames": frames,
        "model": model,
        "pose": { "r": pose.r, "t": pose.t },
        "problems": problems,
    }))
}

fn mesh(path: &Path, out: &Path) -> Result<Value, String> {
    let mut models = Vec::new();
    for (scan, pose) in Group::open(path)?.scans {
        models.push((scan.model()?, pose));
    }
    let scans = models.len();
    let points: usize = models.iter().map(|(m, _)| m.points).sum();
    let triangles: usize = models.iter().map(|(m, _)| m.triangles).sum();
    if i32::try_from(points).is_err() {
        return Err(format!("{points} points are too many for one file"));
    }
    // Only what all scans have, but an empty scan has no say in it.
    models.retain(|(m, _)| m.points > 0);
    let normals = models.iter().all(|(m, _)| m.has_normals());
    let colors = models.iter().all(|(m, _)| m.has_colors());

    let (mut f, unfinished) = new_file(out)?;
    let mut write = || -> Result<(), String> {
        let problem = |e: std::io::Error| format!("{}: {e}", out.display());
        let mut head = format!("ply\nformat binary_little_endian 1.0\nelement vertex {points}\n");
        head += "property float x\nproperty float y\nproperty float z\n";
        if normals {
            head += "property float nx\nproperty float ny\nproperty float nz\n";
        }
        if colors {
            head += "property uchar red\nproperty uchar green\nproperty uchar blue\n";
        }
        head += &format!("element face {triangles}\nproperty list uchar int vertex_indices\nend_header\n");
        f.write_all(head.as_bytes()).map_err(problem)?;
        for (model, pose) in &mut models {
            for first in (0..model.points).step_by(CHUNK) {
                let count = CHUNK.min(model.points - first);
                let corners = model.corners(first, count)?;
                let normal = if normals { model.normals(first, count)? } else { Vec::new() };
                let color = if colors { model.colors(first, count)? } else { Vec::new() };
                for (i, corner) in corners.iter().enumerate() {
                    let mut put = |p: [f64; 3]| p.iter().try_for_each(|&v| f.write_all(&(v as f32).to_le_bytes()));
                    put(pose.apply(corner.map(f64::from))).map_err(problem)?;
                    if let Some(n) = normal.get(i) {
                        put(pose.turn(n.map(f64::from))).map_err(problem)?;
                    }
                    if let Some(c) = color.get(i) {
                        f.write_all(&c.map(|v| (v * 255.0).round() as u8)).map_err(problem)?;
                    }
                }
            }
        }
        let mut before = 0;
        for (model, _) in &mut models {
            for first in (0..model.triangles).step_by(CHUNK) {
                for t in model.triangles(first, CHUNK.min(model.triangles - first))? {
                    f.write_all(&[3]).map_err(problem)?;
                    for i in t {
                        f.write_all(&(i + before).to_le_bytes()).map_err(problem)?;
                    }
                }
            }
            before += model.points as u32;
        }
        f.flush().map_err(problem)
    };
    write()?;
    drop(f);
    unfinished.keep();
    Ok(json!({ "file": out, "scans": scans, "points": points, "triangles": triangles, "colors": colors }))
}

fn frame(path: &Path, number: &str, folder: &Path) -> Result<Value, String> {
    let number: usize = number.parse().map_err(|_| format!("{number} is not a frame number"))?;
    let frame = Project::open(path)?.frames()?.read(number)?;
    away_from_scans(folder)?;
    create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let points = frame.points();
    let mut data = format!(
        "ply\nformat binary_little_endian 1.0\nelement vertex {}\nproperty float x\nproperty float y\nproperty float z\nend_header\n",
        points.len()
    )
    .into_bytes();
    data.extend(points.iter().flatten().flat_map(|&v| (v as f32).to_le_bytes()));
    // Both files or none.
    let mut files = Vec::new();
    for (ending, data) in [("ply", Some(&data)), ("jpg", frame.jpeg.as_ref())] {
        let Some(data) = data else { continue };
        let out = folder.join(format!("frame{number}.{ending}"));
        let (mut f, unfinished) = new_file(&out)?;
        f.write_all(data).and_then(|()| f.flush()).map_err(|e| format!("{}: {e}", out.display()))?;
        files.push((out, unfinished));
    }
    let files: Vec<PathBuf> = files
        .into_iter()
        .map(|(out, unfinished)| {
            unfinished.keep();
            out
        })
        .collect();
    let l = frame.lens;
    Ok(json!({
        "files": files,
        "id": frame.id,
        "points": points.len(),
        "pose": { "r": frame.pose.r, "t": frame.pose.t },
        "lens": { "fx": l.fx, "fy": l.fy, "cx": l.cx, "cy": l.cy },
        "markers": frame.markers.iter().map(|m| frame.pose.apply(m.at)).collect::<Vec<_>>(),
    }))
}

/// Takes the file away again unless it was finished.
struct Unfinished(Option<PathBuf>);

impl Unfinished {
    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Refuses a folder that holds a scan or lies inside one that does.
fn away_from_scans(folder: &Path) -> Result<(), String> {
    let full = std::path::absolute(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    for place in full.ancestors() {
        // Folders that do not exist yet hold nothing, and some system folders cannot be listed.
        let Ok(entries) = std::fs::read_dir(place) else { continue };
        if entries.flatten().any(|e| is_part_of_scan(&e.path())) {
            return Err(format!("{}: holds an EXStar scan, choose another folder", place.display()));
        }
    }
    Ok(())
}

/// Never replaces a file, and never writes next to a scan.
fn new_file(path: &Path) -> Result<(BufWriter<File>, Unfinished), String> {
    away_from_scans(path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")))?;
    let file = File::create_new(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((BufWriter::new(file), Unfinished(Some(path.to_owned()))))
}
