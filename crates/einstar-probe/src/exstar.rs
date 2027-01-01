//! Opens projects of EXStar, the scanner's own program, and saves scans as such. The files
//! themselves are the business of the crate `exstar-files`; EXStar's are only ever read.
//!
//! A project can be opened in three ways. `import` makes one scan of our own from its frames,
//! which can be refined and continued like any other. `import_each` makes one of each scan in
//! the project, and tells where it lies. `finished` takes the mesh EXStar made
//! of it, to look at, measure and save.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use exstar_files as files;
use rayon::prelude::*;
use serde_json::{json, Value};
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use crate::calibration::{self, mul, Calibration, Camera, Vec3};
use crate::capture::{self, HEIGHT, WIDTH};
use crate::depth::{self, cores, Live};
use crate::frames::{self, Frame, Notes, Recording};
use crate::gpu::Card;
use crate::live;
use crate::markers::Ticked;
use crate::mesh::{direction, folded, position, Mesh};
use crate::parts::Model;
use crate::refine::{self, Progress, STOPPED};
use crate::scan::{half_size, Scan, LITTLE, PICTURE, RANGE};
use crate::track::{Pose, Surface};
use crate::upright;
use crate::volume::{Corner, GRID, PARTS};

/// Most points shown of a model.
const CORNERS: usize = 8_000_000;

/// Where EXStar's smaller depth image lies in ours. With that its lens is the same as in
/// EXStar's own scans, to 0.3 pixels.
const AT: (usize, usize) = (79, 32);
/// EXStar's own scans have no depth beyond this, in mm.
const FARTHEST: f32 = 604.0;
/// Finer than this a scan soon has no room on the graphics card, and the depth images do
/// not show more anyway. EXStar's own spacing is often 0.1 mm.
const FINEST: f64 = 0.5;

pub const NO_CALIBRATION: &str = "An EXStar project needs the scanner's calibration. Connect the scanner and start the program again first";
const READING: &str = "Reading the EXStar project";

fn ours(p: &files::Pose) -> Pose {
    Pose { r: p.r, t: p.t }
}

/// Whether it can be the place of something: a turn and a shift of less than 100 m.
fn sound(p: &files::Pose) -> bool {
    let turn = (0..3).all(|a| (0..3).all(|b| {
        let along: f64 = (0..3).map(|k| p.r[a][k] * p.r[b][k]).sum();
        (along - f64::from(u8::from(a == b))).abs() < 0.01
    }));
    turn && p.t.iter().all(|v| v.abs() < 1e5)
}

/// Where EXStar keeps its own projects nothing is written.
fn away_from_exstar(folder: &Path) -> Result<(), String> {
    // Also when a link leads there.
    let real = folder.ancestors().find_map(|p| p.canonicalize().ok());
    if [Some(folder), real.as_deref()].into_iter().flatten().flatten().any(|name| name.eq_ignore_ascii_case("EXStar")) {
        return Err("EXStar keeps its own projects here. Choose another folder".into());
    }
    files::write::away_from_scans(folder)
}

/// Whether a new project can be written to this folder.
pub fn free(out: &Path) -> Result<(), String> {
    let full = std::path::absolute(out).map_err(|e| format!("{}: {e}", out.display()))?;
    if full.exists() {
        return Err("There is something with this name already. Choose a new folder".into());
    }
    away_from_exstar(full.parent().ok_or("not a folder name")?)
}

/// What a grey level looks like after `capture::balance`, by colour.
fn curves() -> [[u8; 256]; 3] {
    let mut levels: Vec<u8> = (0..=255).flat_map(|v| [v; 3]).collect();
    capture::balance(&mut levels);
    std::array::from_fn(|k| std::array::from_fn(|v| levels[3 * v + k]))
}

/// The other way round: what the camera would have reported. Our scans keep that.
fn camera_levels() -> [[u8; 256]; 3] {
    curves().map(|curve| std::array::from_fn(|want| (0..=255u8).min_by_key(|&v| curve[usize::from(v)].abs_diff(want as u8)).unwrap()))
}

/// A photo of a project the way our scans keep them: half the size, and as the camera saw it.
fn photo(jpeg: &[u8], levels: &[[u8; 256]; 3]) -> Option<Vec<u8>> {
    // A damaged one must not ask for more memory than a photo needs.
    let options = DecoderOptions::default().set_max_width(WIDTH).set_max_height(HEIGHT);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    let full = decoder.decode().ok()?;
    if decoder.dimensions()? != (WIDTH, HEIGHT) || full.len() != WIDTH * HEIGHT * 3 {
        return None;
    }
    let (w, h) = PICTURE;
    let mut out = Vec::with_capacity(w * h * 3);
    for i in 0..w * h {
        let at = 3 * (i / w * 2 * WIDTH + i % w * 2);
        for k in 0..3 {
            let four = [0, 3, 3 * WIDTH, 3 * WIDTH + 3].map(|step| u32::from(full[at + step + k]));
            out.push(levels[k][(four.iter().sum::<u32>() / 4) as usize]);
        }
    }
    Some(out)
}

/// One scan of a project, ready to be read.
struct Part {
    /// What EXStar calls it, mostly `Project1` or so.
    name: String,
    frames: files::Frames,
    /// Its own, but no finer than `FINEST`.
    spacing: f64,
    /// The project's space from the scan's.
    place: Pose,
    camera: Camera,
    /// Whether that is really where the colour camera was.
    seen: bool,
}

/// The scans of a project, each with its place in it.
fn parts(file: &Path) -> Result<Vec<Part>, String> {
    files::Group::open(file)?.scans.into_iter().map(|(project, place)| {
        if !sound(&place) {
            return Err("the project does not say where its scans belong".into());
        }
        let frames = project.frames()?;
        let spacing = project.setting("DIS")?.and_then(|v| v.parse::<f64>().ok()).map_or(FINEST, |own| own.max(FINEST));
        // Without colour it is not needed, so it may be missing.
        let color = project.calibration().ok().and_then(|c| Some((c.color.lens, c.color_from_depth()?))).filter(|(lens, seat)| lens[0] > 0.0 && lens[1] > 0.0 && sound(seat));
        let seen = color.is_some();
        let ([fx, fy, cx, cy], seat) = color.unwrap_or(([1.0, 1.0, 0.0, 0.0], files::Pose::default()));
        // EXStar has already straightened its photos.
        let camera = Camera { fx, fy, cx, cy, dist: [0.0; 5], r: seat.r, t: seat.t };
        let name = project.file("x").file_stem().unwrap_or_default().to_string_lossy().into_owned();
        Ok(Part { name, frames, spacing, place: ours(&place), camera, seen })
    }).collect()
}

/// What the scan will be called: folders of EXStar are mostly called `ProjectGroup_1` or so,
/// and only the one above says what it is.
fn name(file: &Path) -> String {
    let name = |p: Option<&Path>| p.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
    let folder = file.parent();
    let parts = [name(folder.and_then(Path::parent)), name(folder).or(name(Some(&file.with_extension(""))))];
    format!("{} (EXStar)", parts.into_iter().flatten().collect::<Vec<_>>().join(" - "))
}

/// The space from `low` to `high` that nearly all of the points are in: a few stray ones must
/// not make the grid coarse.
fn extent(points: &mut [[f32; 3]]) -> Option<(Vec3, Vec3)> {
    let last = points.len().checked_sub(1)?;
    let aside = last / 2000;
    let sides: [(f64, f64); 3] = std::array::from_fn(|k| {
        let mut at = |i: usize| f64::from(points.select_nth_unstable_by(i, |a, b| a[k].total_cmp(&b[k])).1[k]);
        (at(aside), at(last - aside))
    });
    Some((sides.map(|s| s.0), sides.map(|s| s.1)))
}

/// Makes a scan of our own in a new folder in `scans` from the frames of a project. What was
/// cut away in EXStar stays out, unless the `whole` is wanted. `markers` are the kinds it is
/// to look for. Also says what became of it.
pub fn import(file: &Path, scans: &Path, whole: bool, markers: &Ticked, progress: Progress) -> Result<(PathBuf, Value), String> {
    away_from_exstar(&std::path::absolute(scans).map_err(|e| format!("{}: {e}", scans.display()))?)?;
    let parts = parts(file)?;
    if parts.iter().all(|p| p.frames.is_empty()) {
        return Err(NO_FRAMES.into());
    }
    bring(&parts, scans, &name(file), whole, markers, progress).map(|(dir, _, report)| (dir, report))
}

const NO_FRAMES: &str = "this project has no frames, only what EXStar made of them";
const NOTHING: &str = "the frames of this project show nothing";
const NOWHERE: &str = "the project does not say where its frames belong";

/// Makes a scan of our own of each scan in a project, in a folder of its own in `folder`. With
/// each comes what EXStar calls it, and its place: from the space its poses are in to the one
/// that all scans of the project share. It fits the poses as they are saved now: opening or
/// refining the scan may shift them, and whoever keeps the place has to follow that. All or
/// nothing: unless all goes well, none stays. Those with nothing to show are left out, and the
/// report says which and why.
#[allow(dead_code)] // Until projects open groups.
pub fn import_each(file: &Path, folder: &Path, whole: bool, markers: &Ticked, progress: Progress) -> Result<(Vec<(PathBuf, String, Pose)>, Value), String> {
    away_from_exstar(&std::path::absolute(folder).map_err(|e| format!("{}: {e}", folder.display()))?)?;
    let mut parts = parts(file)?;
    let all: usize = parts.iter().map(|p| p.frames.len()).sum();
    if all == 0 {
        return Err(parts.iter().find_map(|p| p.frames.problem.clone()).unwrap_or(NO_FRAMES.into()));
    }
    let (mut made, mut reports, mut left_out): (Vec<(PathBuf, String, Pose)>, _, _) = (Vec::new(), Vec::new(), Vec::new());
    let mut before = 0;
    for part in &mut parts {
        let (n, place) = (part.frames.len(), std::mem::take(&mut part.place));
        let share = |here: f64| (before as f64 + here * n as f64) / all as f64;
        // Each in a space of its own.
        let done = if n == 0 { Err(NOTHING.into()) } else { bring(std::slice::from_ref(part), folder, &part.name, whole, markers, &mut |what, here| progress(what, share(here))) };
        match done {
            Ok((dir, middle, mut report)) => {
                report["name"] = json!(part.name);
                reports.push(report);
                made.push((dir, part.name.clone(), place.after(&middle.inverse()).cleaned()));
            }
            Err(e) if e == NOTHING || e == NOWHERE => left_out.push(json!({ "name": part.name, "why": part.frames.problem.as_ref().unwrap_or(&e) })),
            Err(e) => {
                made.iter().for_each(|m| frames::discard(&m.0));
                return Err(e);
            }
        }
        before += n;
    }
    if made.is_empty() {
        return Err(left_out[0]["why"].as_str().unwrap_or(NOTHING).into());
    }
    Ok((made, json!({ "scans": reports, "left_out": left_out })))
}

/// Makes one scan called `name` from the frames of these. Also gives how far everything was
/// moved to lie in the middle of the grid.
fn bring(parts: &[Part], scans: &Path, name: &str, whole: bool, markers: &Ticked, progress: Progress) -> Result<(PathBuf, Pose, Value), String> {
    let mut problems: Vec<String> = parts.iter().filter_map(|p| p.frames.problem.clone()).collect();
    let mut spacing = parts.iter().map(|p| p.spacing).fold(FINEST, f64::max);
    // For each the frames in those before it, and the highest number they can have.
    let (mut first, mut all, mut number) = (Vec::new(), 0, 0);
    for (k, p) in parts.iter().enumerate() {
        first.push((all, number));
        all += p.frames.len();
        if k + 1 < parts.len() {
            number += last_number(&p.frames)?;
        }
    }

    let levels = camera_levels();
    let (photos, unreadable, cut) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let (blind, adrift) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let some = Mutex::new(Vec::new());
    let make = |k: usize| -> Result<Option<Frame>, String> {
        let n = first.partition_point(|f| f.0 <= k) - 1;
        let (part, (before, number)) = (&parts[n], first[n]);
        // The last one can have been cut off by a crash; `problem` tells about those.
        let from = part.frames.read(k - before)?;
        let l = from.lens;
        if (l.fx - l.fy).abs() > 0.005 * l.fx {
            return Err(format!("frame {k} was taken with a lens that does not fit"));
        }
        if !sound(&from.pose) {
            adrift.fetch_add(1, Ordering::Relaxed);
            return Ok(None);
        }
        let size = Live::SIZE;
        let mut depth = vec![0; size.0 * size.1];
        let pose = part.place.after(&ours(&from.pose)).cleaned();
        let (mut known, mut left_out, mut few) = (0, 0, Vec::new());
        for (i, (&z, &mask)) in from.depth.iter().zip(&from.mask).enumerate().filter(|(_, (z, _))| **z > 0.0 && **z < 6500.0) {
            if mask != 0 && !whole {
                left_out += 1;
                continue;
            }
            let (x, y) = (i % files::WIDTH, i / files::WIDTH);
            depth[(y + AT.1) * size.0 + x + AT.0] = (z * 10.0).round() as u16;
            known += 1;
            if x % 24 == 0 && y % 24 == 0 {
                let z = f64::from(z);
                few.push(pose.apply([(x as f64 - l.cx) * z / l.fx, (y as f64 - l.cy) * z / l.fy, z]).map(|v| v as f32));
            }
        }
        cut.fetch_add(left_out, Ordering::Relaxed);
        if known == 0 {
            return Ok(None);
        }
        some.lock().unwrap().extend(few);
        let color = from.jpeg.as_ref().and_then(|jpeg| {
            if !part.seen {
                blind.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            let rgb = photo(jpeg, &levels);
            if rgb.is_some() { &photos } else { &unreadable }.fetch_add(1, Ordering::Relaxed);
            rgb
        });
        Ok(Some(Frame {
            id: number + from.id,
            run: 0,
            pose: Some(pose),
            lens: [(l.fx + l.fy) / 2.0, l.cx + AT.0 as f64, l.cy + AT.1 as f64],
            camera: part.camera.clone(),
            size,
            depth,
            color,
        }))
    };
    let (mut used, mut moved) = (0, Pose::default());
    let settle = |recording: &Recording| {
        used = recording.len();
        let (low, high) = extent(&mut some.lock().unwrap()).ok_or(NOTHING)?;
        // The whole of it has to fit into the grid, with some room around it to go on.
        let side = (0..3).map(|k| high[k] - low[k]).fold(0.0, f64::max) * 1.05 + 20.0;
        let steps = (GRID - 1) as f64;
        spacing = spacing.max((side / steps * 10.0).ceil() / 10.0);
        let middle = Pose { t: std::array::from_fn(|k| (spacing * steps - low[k] - high[k]) / 2.0), ..Pose::default() };
        moved = middle;
        let poses: Vec<Option<Pose>> = recording.poses(&Notes::default()).iter().map(|p| p.as_ref().map(|p| middle.after(p))).collect();
        Ok(Notes { spacing: Some(spacing), range: Some(RANGE), level: Some(stand(recording, &poses)?), markers: Some(markers.clone()), poses, ..Notes::default() })
    };
    let dir = frames::write(scans, name, all, make, settle, &mut |share| progress(READING, share))
        .map_err(|e| if e == NOTHING && adrift.load(Ordering::Relaxed) > 0 { NOWHERE.into() } else { e })?;
    for (n, what) in [
        (unreadable.load(Ordering::Relaxed), "photos cannot be read"),
        (blind.into_inner(), "photos were left out, as the project does not say where the colour camera was"),
        (adrift.into_inner(), "frames were left out, as the project does not say where they belong"),
    ] {
        if n > 0 {
            problems.push(format!("{n} {what}"));
        }
    }
    let report = json!({
        "scan": dir, "scans": parts.len(), "frames": all, "used": used, "photos": photos.into_inner(), "spacing_mm": spacing,
        "unreadable_photos": unreadable.into_inner(), "pixels_cut_away_in_exstar": cut.into_inner(), "problems": problems,
    });
    Ok((dir, moved, report))
}

fn last_number(frames: &files::Frames) -> Result<u32, String> {
    frames.len().checked_sub(1).map_or(Ok(0), |last| frames.read(last).map(|f| f.id))
}

/// How the model stands, by the first frame that shows enough. Building it shows better.
pub fn stand(recording: &Recording, poses: &[Option<Pose>]) -> Result<(Pose, bool), String> {
    for (i, pose) in poses.iter().enumerate() {
        let frame = recording.read(i)?;
        let surface = Surface::new(&frame.depth, frame.size, frame.lens, RANGE, cores());
        if let (Some(middle), Some(pose)) = (surface.middle_of(LITTLE), pose) {
            let (level, table) = surface.level(middle);
            return Ok((level.after(&pose.inverse()), table));
        }
    }
    Err("the frames of this project show nothing".into())
}

/// Points and triangles in the project's space, from all of its scans.
#[derive(Default)]
struct Raw {
    points: Vec<[f32; 3]>,
    /// The direction the surface faces and its colour, packed as in `Corner`.
    looks: Vec<(u32, u32)>,
    triangles: Vec<[u32; 3]>,
}

/// The mesh EXStar made of a project, or all of them put together. Larger ones than our own
/// program can make are thinned out.
pub fn finished(file: &Path, version: u64, progress: Progress) -> Result<Model, String> {
    const AT_ONCE: usize = 4 << 20;
    let group = files::Group::open(file)?;
    let mut models = Vec::new();
    for (project, place) in &group.scans {
        // Not every scan was finished.
        if project.file("data_tb").is_file() {
            if !sound(place) {
                return Err("the project does not say where its scans belong".into());
            }
            models.push((project.model()?, ours(place)));
        }
    }
    let points: usize = models.iter().map(|m| m.0.points).sum();
    let triangles: usize = models.iter().map(|m| m.0.triangles).sum();
    if points == 0 {
        return Err("EXStar has not made a finished model of this project yet".into());
    }
    let mut done = 0;
    let mut step = |more: usize| {
        done += more;
        if progress(READING, done as f64 / (points + triangles) as f64) { Ok(()) } else { Err(STOPPED.to_string()) }
    };
    let mut raw = Raw::default();
    raw.points.try_reserve_exact(points)
        .and_then(|()| raw.looks.try_reserve_exact(points))
        .and_then(|()| raw.triangles.try_reserve_exact(triangles))
        .map_err(|_| "there is not enough memory for this model")?;
    for (model, place) in &mut models {
        for from in (0..model.points).step_by(AT_ONCE) {
            let n = AT_ONCE.min(model.points - from);
            let corners = model.corners(from, n)?;
            if !corners.par_iter().all(|p| p.iter().all(|v| v.abs() < 1e5)) {
                return Err("the model is damaged: some of its points are nowhere".into());
            }
            let normals = if model.has_normals() { model.normals(from, n)? } else { vec![[0.0, 0.0, 1.0]; n] };
            let colors = if model.has_colors() { model.colors(from, n)? } else { vec![[0.0; 3]; n] };
            raw.points.par_extend(corners.par_iter().map(|p| place.apply(p.map(f64::from)).map(|v| v as f32)));
            raw.looks.par_extend(normals.par_iter().zip(&colors).map(|(n, c)| {
                let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u32);
                (folded(mul(&place.r, n.map(f64::from)).map(|v| v as f32)), r | g << 8 | b << 16)
            }));
            step(n)?;
        }
    }
    let thin = Thin::new(&raw.points, CORNERS);
    let mut first = 0;
    for (model, _) in &mut models {
        for from in (0..model.triangles).step_by(AT_ONCE) {
            let n = AT_ONCE.min(model.triangles - from);
            raw.triangles.par_extend(model.triangles(from, n)?.into_par_iter().map(|t| t.map(|i| thin.number(i as usize + first))).filter(|[a, b, c]| a != b && b != c && a != c));
            step(n)?;
        }
        first += model.points;
    }
    let up = group.scans.iter().find_map(|(project, place)| {
        let first = project.frames().ok()?.read(0).ok()?;
        Some(ours(place).after(&ours(&first.pose)))
    });
    Ok(placed(&thin.kept(&raw), raw.triangles, up.unwrap_or_default(), version))
}

/// Puts the points into a grid and the model upright. `first` is where the scan began.
fn placed(points: &[([f32; 3], (u32, u32))], triangles: Vec<[u32; 3]>, first: Pose, version: u64) -> Model {
    let (corners, spacing, [low, high]) = gridded(points, 0.1);
    let first = Pose { t: std::array::from_fn(|k| first.t[k] - f64::from(low[k])), ..first };
    // The upper side of the picture, until the model shows better.
    let above = first.r.map(|row| -row[1]);
    let r = upright::axes(above, &first);
    let middle: Vec3 = std::array::from_fn(|k| f64::from(high[k] - low[k]) / 2.0);
    let level = Pose { r, t: mul(&r, middle).map(|v| -v) };
    let level = upright::better(&corners, spacing, above, &first, &level, false).map_or(level, |l| l.0);
    Model::finished(Mesh { corners, triangles }, spacing, level, version)
}

/// Points with the way they face and their colour as corners of a grid that begins at the
/// lowest of them: these, its spacing, which is `least` or more, and the lowest and the
/// highest place.
pub fn gridded(points: &[([f32; 3], (u32, u32))], least: f64) -> (Vec<Corner>, f64, [[f32; 3]; 2]) {
    let (low, high) = points.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(low, high), (p, _)| {
        (std::array::from_fn(|k| low[k].min(p[k])), std::array::from_fn(|k| high[k].max(p[k])))
    });
    let side = (0..3).map(|k| f64::from(high[k] - low[k])).fold(0.0, f64::max);
    // How exactly the points are kept hangs on this, to 1/32 of it, and how big they are drawn.
    let spacing = (side / (GRID - 1) as f64).max(least);
    let scale = PARTS as f64 / spacing;
    let corners: Vec<Corner> = points
        .par_iter()
        .map(|(p, (facing, color))| {
            let [x, y, z]: [u32; 3] = std::array::from_fn(|k| (f64::from(p[k] - low[k]) * scale).round() as u32);
            // Seen well enough, as nothing tells otherwise.
            [x & 0xffff | y << 16, z & 0xffff | facing << 16, *color, 4 | x >> 16 << 8 | y >> 16 << 16 | z >> 16 << 24]
        })
        .collect();
    (corners, spacing, [low, high])
}

/// Keeps one point per small cube when there are too many.
struct Thin {
    /// The number each point gets, and which points stay. None when all do.
    kept: Option<(Vec<u32>, Vec<u32>)>,
}

impl Thin {
    fn new(points: &[[f32; 3]], most: usize) -> Self {
        // About the distance between neighbours at first, in mm.
        let mut size = 0.1f32;
        if points.len() <= most {
            return Thin { kept: None };
        }
        loop {
            let cube = |p: &[f32; 3]| p.iter().fold(0u64, |key, v| key << 21 | ((v / size).floor() as i64 & 0x1f_ffff) as u64);
            let mut order: Vec<(u64, u32)> = points.par_iter().enumerate().map(|(i, p)| (cube(p), i as u32)).collect();
            order.par_sort_unstable();
            let n = 1 + order.par_windows(2).filter(|w| w[0].0 != w[1].0).count();
            if n <= most {
                let (mut numbers, mut stay) = (vec![0; points.len()], Vec::with_capacity(n));
                for part in order.chunk_by(|a, b| a.0 == b.0) {
                    part.iter().for_each(|p| numbers[p.1 as usize] = stay.len() as u32);
                    stay.push(part[0].1);
                }
                return Thin { kept: Some((numbers, stay)) };
            }
            // A surface has four times fewer cubes when they are twice as large.
            size *= (n as f32 / most as f32).sqrt().max(1.02) * 1.01;
        }
    }

    fn number(&self, i: usize) -> u32 {
        self.kept.as_ref().map_or(i as u32, |k| k.0[i])
    }

    fn kept(&self, raw: &Raw) -> Vec<([f32; 3], (u32, u32))> {
        let one = |i: usize| (raw.points[i], raw.looks[i]);
        match &self.kept {
            Some((_, stay)) => stay.par_iter().map(|&i| one(i as usize)).collect(),
            None => (0..raw.points.len()).into_par_iter().map(one).collect(),
        }
    }
}

/// Offline: makes a scan of a project and says what became of it.
pub fn run(file: &Path, scans: &Path, whole: bool) -> Result<Value, String> {
    let scans = std::path::absolute(scans).map_err(|e| format!("{}: {e}", scans.display()))?;
    // So that nothing half done stays behind after Ctrl+C.
    live::catch_exit();
    import(&locate(file)?, &scans, whole, &Ticked::load(&scans), &mut |_, _| !live::quitting()).map(|(_, report)| report)
}

/// The part of our depth image that EXStar's holds. At its edges hardly anything is known:
/// a few in a hundred of the depths are lost.
fn cropped(depth: &[u16], size: (usize, usize)) -> Vec<f32> {
    let rows = depth.chunks_exact(size.0).skip(AT.1).take(files::HEIGHT);
    rows.flat_map(|row| &row[AT.0..AT.0 + files::WIDTH]).map(|&z| f32::from(z) / 10.0).collect()
}

/// A photo as EXStar keeps it: full size, balanced, straightened with the camera's own lens.
fn jpeg(rgb: &[u8], camera: &Camera) -> Result<Vec<u8>, String> {
    if rgb.len() != PICTURE.0 * PICTURE.1 * 3 {
        return Err("a colour picture has the wrong size".into());
    }
    let mut rgb = rgb.to_vec();
    capture::balance(&mut rgb);
    let half = half_size(camera);
    let mut out = vec![0; WIDTH * HEIGHT * 3];
    for (i, pixel) in out.chunks_exact_mut(3).enumerate() {
        let (u, v) = ((i % WIDTH) as f64, (i / WIDTH) as f64);
        let (x, y) = half.project([(u - camera.cx) / camera.fx, (v - camera.cy) / camera.fy, 1.0]);
        if !(0.0..(PICTURE.0 - 1) as f64).contains(&x) || !(0.0..(PICTURE.1 - 1) as f64).contains(&y) {
            continue;
        }
        let at = 3 * (y as usize * PICTURE.0 + x as usize);
        let (fx, fy) = (x.fract(), y.fract());
        for (k, value) in pixel.iter_mut().enumerate() {
            let p = |step: usize| f64::from(rgb[at + step + k]);
            let row = 3 * PICTURE.0;
            *value = ((p(0) * (1.0 - fx) + p(3) * fx) * (1.0 - fy) + (p(row) * (1.0 - fx) + p(row + 3) * fx) * fy).round() as u8;
        }
    }
    let mut packed = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut packed, 95);
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::F_2_2);
    encoder.encode(&out, WIDTH as u16, HEIGHT as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| format!("packing a photo: {e}"))?;
    Ok(packed)
}

/// When the scan was taken, as EXStar writes it. Our folders are called like that.
fn taken(dir: &Path) -> String {
    let time = |name: &str| -> Option<String> {
        let name: String = name.chars().take(19).collect();
        let fits = name.chars().count() == 19 && name.chars().zip("0000-00-00 00-00-00".chars()).all(|(c, like)| if like == '0' { c.is_ascii_digit() } else { c == like });
        fits.then(|| format!("{}{}", &name[..11], name[11..].replace('-', ":")))
    };
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    time(&name).or_else(|| time(&frames::time_name())).unwrap_or_else(|| "2000-01-01 00:00:00".into())
}

/// Saves one of our scans as a new project of EXStar in the folder `out`, which must not be
/// there yet. `calib` is the scanner's: a project holds its cameras. Returns the file to open
/// in EXStar, and what was written.
pub fn export(scan: &mut Scan, dir: &Path, calib: &Calibration, out: &Path, progress: Progress) -> Result<(PathBuf, Value), String> {
    let (file, mut report) = export_each(scan, &[(dir.into(), String::new(), Pose::default())], calib, out, progress)?;
    let mut only = report["scans"][0].take();
    only["project"] = json!(file);
    only.as_object_mut().map(|o| (o.remove("name"), o.remove("title")));
    Ok((file, only))
}

/// Saves several of our scans as one new project of EXStar. With the folder of each comes what
/// it is called here, for the report, and its place: from the space of its poses as they are
/// saved to one that all share. The first one is not moved in EXStar. All or nothing.
pub fn export_each(scan: &mut Scan, scans: &[(PathBuf, String, Pose)], calib: &Calibration, out: &Path, progress: Progress) -> Result<(PathBuf, Value), String> {
    free(out)?;
    // In EXStar's own projects these are the same for all scans. The finest keeps all detail.
    let (mut spacing, mut color, mut starts) = (f64::INFINITY, false, Vec::new());
    for (dir, title, _) in scans {
        let (recording, notes) = (Recording::open(dir)?, Notes::load(dir)?);
        let poses = recording.poses(&notes);
        spacing = spacing.min(notes.detail());
        color |= poses.iter().enumerate().any(|(i, p)| p.is_some() && recording.has_color(i));
        // EXStar's space of a scan is where its first frame was taken from. Read here, as
        // building the model moves the poses.
        starts.push(poses.into_iter().flatten().next().ok_or_else(|| match title.as_str() {
            "" => "this scan has no frames with a place".to_string(),
            title => format!("{title} has no frames with a place"),
        })?);
    }
    let mut writer: Option<files::write::Writer> = None;
    let (mut reports, mut first) = (Vec::new(), None);
    for (k, (dir, title, place)) in scans.iter().enumerate() {
        let from = place.after(&starts[k]);
        let first: Pose = *first.get_or_insert(from);
        let settings = files::write::Settings { created: taken(dir), spacing, color };
        let begin = |writer: &mut Option<files::write::Writer>| -> Result<(), String> {
            match writer {
                Some(w) => w.begin(settings, theirs(first.inverse().after(&from).cleaned())),
                None => files::write::Writer::create(out, settings).map(|w| *writer = Some(w)),
            }
        };
        let share = |here: f64| (k as f64 + here) / scans.len() as f64;
        let mut report = add_scan(scan, dir, calib, color, &mut writer, begin, &mut |what, here| progress(what, share(here)))?;
        (report["name"], report["title"]) = (json!(if k == 0 { "Project1".into() } else { format!("Project1_{k}") }), json!(title));
        reports.push(report);
    }
    let file = writer.ok_or("there is no scan to save")?.close()?;
    Ok((file.clone(), json!({ "project": file, "scans": reports })))
}

fn theirs(p: Pose) -> files::Pose {
    files::Pose { r: p.r, t: p.t }
}

/// Writes one scan into a project, which `begin` makes room for once the scan is read.
fn add_scan(
    scan: &mut Scan,
    dir: &Path,
    calib: &Calibration,
    stickers: bool,
    writer: &mut Option<files::write::Writer>,
    begin: impl FnOnce(&mut Option<files::write::Writer>) -> Result<(), String>,
    progress: Progress,
) -> Result<Value, String> {
    let recording = Recording::open(dir)?;
    // A copy: the scan itself stays as it is.
    let mut notes = Notes::load(dir)?;
    scan.range = notes.range.unwrap_or(RANGE);
    let coarse = notes.spacing.unwrap_or(1.0).max(1.0);
    // Placed in the grid as before, a frame at a time, so that nothing falls out of it.
    refine::rebuild(scan, &recording, &mut notes, coarse, &mut |what, share| progress(what, share / 2.0))?;
    // It may have had to be coarser.
    let coarse = scan.spacing();
    let corners = scan.corners()?;
    let placed: Vec<(usize, Pose)> = notes.poses.iter().enumerate().filter_map(|(i, p)| Some((i, (*p)?))).collect();
    let (first, start) = *placed.first().ok_or("this scan has no frames with a place")?;
    let back = start.inverse();

    let head = recording.read(first)?;
    // The colour camera as it was when the photos were taken. The scanner may have been
    // calibrated anew since.
    let taken_by = placed.iter().find(|p| recording.has_color(p.0)).map(|p| recording.read(p.0)).transpose()?.map(|f| f.camera);
    let color = taken_by.is_some();
    begin(writer)?;
    let writer = writer.as_mut().ok_or("nothing was begun")?;
    let far = AtomicUsize::new(0);
    let (known, all, photos) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    for (n, part) in placed.chunks(64).enumerate() {
        if !progress("Writing the EXStar project", 0.5 + (32 * n) as f64 / placed.len() as f64) {
            return Err(STOPPED.into());
        }
        let blocks = refine::spread(part.len(), |k| {
            let (i, pose) = part[k];
            let frame = recording.read(i)?;
            let range = scan.range.map(|v| v as f32);
            if frame.size != Live::SIZE {
                return Err(format!("frame {i} has another size"));
            }
            let depth = cropped(&frame.depth, frame.size);
            // What was left out by its distance is left out there as well.
            let mask: Vec<u8> = depth.iter().map(|z| u8::from(*z > 0.0 && !(range[0]..=range[1]).contains(z))).collect();
            all.fetch_add(frame.depth.iter().filter(|z| **z > 0).count(), Ordering::Relaxed);
            known.fetch_add(depth.iter().zip(&mask).filter(|(z, m)| **z > 0.0 && **m == 0).count(), Ordering::Relaxed);
            far.fetch_add(depth.iter().filter(|z| **z > FARTHEST).count(), Ordering::Relaxed);
            let [f, cx, cy] = frame.lens;
            let jpeg = frame.color.as_deref().map(|rgb| jpeg(rgb, &frame.camera)).transpose()?;
            photos.fetch_add(usize::from(jpeg.is_some()), Ordering::Relaxed);
            let frame = files::Frame {
                id: (64 * n + k + 1) as u32,
                pose: if i == first { files::Pose::default() } else { theirs(back.after(&pose).cleaned()) },
                lens: files::Lens { fx: f, fy: f, cx: cx - AT.0 as f64, cy: cy - AT.1 as f64 },
                depth,
                mask,
                // EXStar finds them in the infrared pictures, which our scans do not keep.
                markers: Vec::new(),
                jpeg,
            };
            Ok(files::write::frame(&frame, stickers))
        });
        for block in blocks {
            writer.add(&block?)?;
        }
    }

    let points = corners.iter().map(|c| {
        // Beside scans with photos, one without would be black.
        let color = if color { c[2].to_le_bytes() } else if stickers { [160; 4] } else { [0; 4] };
        files::Point {
            at: back.apply(position(c, coarse)).map(|v| v as f32),
            normal: mul(&back.r, direction(c).map(f64::from)).map(|v| v as f32),
            color: std::array::from_fn(|k| f32::from(color[k])),
            weight: ((c[3] & 0xff) as f32 / 4.0).max(1.0),
        }
    });
    let cloud = files::Cloud { frames: placed.len() as u32, points: points.collect() };
    let camera = |c: &Camera| files::Camera { lens: [c.fx, c.fy, c.cx, c.cy], distortion: c.dist, place: files::Pose { r: c.r, t: c.t } };
    let [f, cx, cy] = head.lens;
    let mut cameras = files::Calibration {
        lens: files::Lens { fx: 2.0 * f, fy: 2.0 * f, cx: 2.0 * (cx - AT.0 as f64), cy: 2.0 * (cy - AT.1 as f64) },
        color: match &taken_by {
            Some(c) => files::Camera { place: files::Pose { r: calib.color.r, t: calib.color.t }, ..camera(c) },
            None => camera(&calib.color),
        },
        left: camera(&calib.ir_left),
        right: camera(&calib.ir_right),
        color_place: taken_by.as_ref().map(|c| files::Pose { r: c.r, t: c.t }),
    };
    if stickers && !color {
        cameras.color_place = cameras.color_from_depth();
    }
    let [baseline, apart] = depth::views(calib)?;
    let known = known.into_inner();
    let views = files::write::Views { baseline, apart, known: known as u64 };
    writer.end(&cloud, &cameras, &views)?;
    let share = |n: usize, of: usize| (n as f64 / of.max(1) as f64 * 1000.0).round() / 1000.0;
    let all = all.into_inner();
    Ok(json!({
        "frames": placed.len(), "lost_frames_left_out": recording.len() - placed.len(), "photos": photos.into_inner(), "points": cloud.points.len(),
        "share_of_depth_written": share(known, all), "share_beyond_what_exstar_uses": share(far.into_inner(), all),
    }))
}

/// Offline: saves a scan as a project of EXStar.
pub fn save(dir: &Path, calibration: &Path, out: &Path) -> Result<Value, String> {
    let calib = calibration::load(calibration)?;
    let card = Card::open().map_err(|e| format!("this needs a graphics card: {e}"))?;
    live::catch_exit();
    export(&mut Scan::new(&card, 1.0)?, dir, &calib, out, &mut |_, _| !live::quitting()).map(|(_, report)| report)
}

/// The project in a folder, or the file itself.
pub fn locate(path: &Path) -> Result<PathBuf, String> {
    if !path.is_dir() {
        return match path.extension() {
            _ if !path.is_file() => Err("There is no such file or folder".into()),
            Some(e) if e.eq_ignore_ascii_case("sln_E10_ir") => Ok(path.into()),
            _ => Err("This file is not an EXStar project. Choose the folder it is in".into()),
        };
    }
    let entries = std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sln_E10_ir"))).collect();
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err("There is no EXStar project in this folder".into()),
        _ => Err("There is more than one EXStar project in this folder. Choose the file of one".into()),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::depth::rotation;
    use crate::frames::Recorder;
    use crate::scan::tests::{photograph, picture_of, place, start, LENS, STICKERS};

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("einstar-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Folder(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn camera(x: f64, turn: f64) -> Camera {
        Camera { fx: 1160.0, fy: 1160.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: rotation([0.0, turn, 0.0]), t: [x, 0.0, 0.0] }
    }

    pub fn scanner() -> Calibration {
        Calibration { color: camera(-20.0, 0.0), ir_left: camera(0.0, 0.0), ir_right: camera(-160.0, 0.0) }
    }

    /// A scan around the simulated table; the third frame has no place.
    fn scan(scans: &Path, color: bool) -> PathBuf {
        let recorder = Recorder::create(scans).unwrap();
        let camera = Camera { fx: 1000.0, fy: 1000.0, ..camera(-20.0, 0.0) };
        for i in 0..8 {
            let at = place(f64::from(i) * 4.0);
            let color = (color && i % 3 == 1).then(|| picture_of(&at, &STICKERS));
            let pose = (i != 2).then_some(at);
            recorder.keep(Frame { id: 10 + i, run: 0, pose, lens: LENS, camera: camera.clone(), size: Live::SIZE, depth: photograph(&at, true, i), color }).unwrap();
        }
        recorder.settle();
        recorder.dir.clone()
    }

    #[test]
    fn photos_come_back_as_the_camera_saw_them() {
        // Bright enough that the balance leaves something to tell apart, and smooth.
        let rgb: Vec<u8> = (0..PICTURE.0 * PICTURE.1).flat_map(|i| [40 + (i % PICTURE.0 / 8) as u8, 60 + (i / PICTURE.0 / 4) as u8, 90]).collect();
        let back = photo(&jpeg(&rgb, &camera(0.0, 0.0)).unwrap(), &camera_levels()).unwrap();
        // The outermost pixels lie beyond the middle of the last ones.
        let inside = |i: usize| (2..PICTURE.0 - 2).contains(&(i / 3 % PICTURE.0)) && (2..PICTURE.1 - 2).contains(&(i / 3 / PICTURE.0));
        let most = (0..rgb.len()).filter(|&i| inside(i)).map(|i| rgb[i].abs_diff(back[i])).max();
        assert!(most <= Some(4), "{most:?}");
        assert!(photo(&[0xff, 0xd8, 0xff, 0], &camera_levels()).is_none());
    }

    #[test]
    fn a_scan_survives_the_way_through_exstar_s_files() {
        let Some(mut model) = start() else { return };
        for color in [false, true] {
            let folder = Folder::new(&format!("exstar-{color}"));
            let dir = scan(&folder.0, color);
            let before = std::fs::read(dir.join("frames.bin")).unwrap();
            let out = folder.0.join("Mine");
            // Calibrated anew since the scan.
            let mut calib = scanner();
            calib.color.fx += 40.0;
            let (file, report) = export(&mut model, &dir, &calib, &out, &mut |_, _| true).unwrap();
            assert_eq!((file.file_name().unwrap().to_str(), &report["frames"], &report["lost_frames_left_out"]), (Some("Mine.sln_E10_ir"), &json!(7), &json!(1)));
            assert!(before == std::fs::read(dir.join("frames.bin")).unwrap() && !dir.join("scan.json").exists());

            // The coarse cloud lies where the frames say, as seen from the first of them.
            let project = &files::Group::open(&file).unwrap().scans[0].0;
            let cloud = project.cloud().unwrap();
            let truth = place(0.0);
            let mut off: Vec<f64> = cloud.points.iter().map(|p| crate::scan::tests::scene(truth.apply(p.at.map(f64::from)), true).abs()).collect();
            off.sort_by(f64::total_cmp);
            assert!(off.len() > 10_000 && off[off.len() * 9 / 10] < 0.5, "{} points, {} mm off", off.len(), off[off.len() * 9 / 10]);
            let towards = cloud.points.iter().filter(|p| p.normal[2] < 0.0).count();
            assert!(towards > cloud.points.len() * 9 / 10, "the surface faces the scanner");
            let cameras = project.calibration().unwrap();
            let shot = Recording::open(&dir).unwrap().read(0).unwrap().camera;
            assert_eq!((cameras.color_place.is_some(), cameras.color.lens[0]), (color, if color { shot.fx } else { calib.color.fx }));

            let (back, report) = import(&file, &folder.0, false, &Ticked::default(), &mut |_, _| true).unwrap();
            assert_eq!((&report["used"], &report["photos"]), (&json!(7), &json!(if color { 3 } else { 0 })));
            let (old, new, notes) = (Recording::open(&dir).unwrap(), Recording::open(&back).unwrap(), Notes::load(&back).unwrap());
            let first = notes.poses[0].unwrap().after(&truth.inverse());
            for (k, i) in [0, 1, 3, 4, 5, 6, 7].into_iter().enumerate() {
                let (a, b) = (old.read(i).unwrap(), new.read(k).unwrap());
                let (shift, turn) = first.after(&a.pose.unwrap()).distance(&notes.poses[k].unwrap());
                assert!(shift < 1e-6 && turn < 1e-4 && b.id == k as u32 + 1 && a.lens.iter().zip(b.lens).all(|(a, b)| (a - b).abs() < 1e-9), "{shift} {turn}");
                let rows = |f: &Frame| cropped(&f.depth, f.size);
                assert!(rows(&a) == rows(&b));
                assert_eq!(a.color.is_some(), b.color.is_some());
            }
            // It opens like any other scan, and the whole of it lies within the grid.
            let mut notes = notes;
            let spacing = notes.spacing.unwrap();
            refine::rebuild(&mut model, &new, &mut notes, spacing, &mut |_, _| true).unwrap();
            assert_eq!(model.frames, 7);
        }
    }

    #[test]
    fn several_scans_keep_their_places_through_exstar_s_files() {
        let Some(mut model) = start() else { return };
        let folder = Folder::new("exstar-several");
        // One with photos and one without.
        let dirs = [scan(&folder.0.join("a"), true), scan(&folder.0.join("b"), false)];
        let places = [Pose { r: rotation([0.2, 0.0, 0.4]), t: [5.0, 6.0, 7.0] }, Pose { r: rotation([-0.3, 1.2, 0.0]), t: [90.0, -20.0, 30.0] }];
        let scans: Vec<_> = dirs.iter().zip(places).enumerate().map(|(k, (dir, place))| (dir.clone(), format!("Side {k}"), place)).collect();
        let mut told = Vec::new();
        let (file, report) = export_each(&mut model, &scans, &scanner(), &folder.0.join("Both"), &mut |_, share| { told.push(share); true }).unwrap();
        assert!(told.is_sorted() && [0.0, 0.25, 0.5, 0.75].iter().all(|s| told.contains(s)) && told.iter().all(|s| *s <= 1.0), "{told:?}");
        assert!(report["scans"][1]["name"] == "Project1_1" && report["scans"][1]["title"] == "Side 1" && report["scans"][1]["frames"] == 7, "{report}");
        let group = files::Group::open(&file).unwrap();
        assert!(group.scans[0].1 == files::Pose::default() && group.scans.iter().all(|s| s.0.setting("TEX").unwrap().as_deref() == Some("true")));

        // The one without photos is grey beside the other, and its colour camera is where it is.
        let grey = |k: usize| { let c: files::Cloud = group.scans[k].0.cloud().unwrap(); c.points.iter().filter(|p| p.color == [160.0; 3]).count() == c.points.len() };
        assert!(!grey(0) && grey(1));
        let at = group.scans[1].0.calibration().unwrap().color_place.unwrap();
        assert!((at.t[0] + 20.0).abs() < 1e-6, "{at:?}");

        // Opened again, every frame lies where it was, as seen from the first one.
        let back = folder.0.join(".new");
        std::fs::create_dir(&back).unwrap();
        let (made, _) = import_each(&file, &back, false, &Ticked::default(), &mut |_, _| true).unwrap();
        let all = |dir: &Path, place: &Pose| -> Vec<Pose> {
            Recording::open(dir).unwrap().poses(&Notes::load(dir).unwrap()).into_iter().flatten().map(|p| place.after(&p)).collect()
        };
        let was: Vec<Pose> = scans.iter().flat_map(|s| all(&s.0, &s.2)).collect();
        let is: Vec<Pose> = made.iter().flat_map(|m| all(&m.0, &m.2)).collect();
        assert_eq!((was.len(), is.len()), (14, 14));
        for (a, b) in was.iter().zip(&is) {
            let (far, turn) = was[0].inverse().after(a).distance(&is[0].inverse().after(b));
            assert!(far < 1e-4 && turn < 1e-4, "{far} {turn}");
        }

        // Stopped while the second one is built or written, nothing stays.
        let gone = folder.0.join("Gone");
        for stop in [0.5, 0.75] {
            assert!(export_each(&mut model, &scans, &scanner(), &gone, &mut |_, share| share < stop).is_err_and(|e| e == STOPPED) && !gone.exists());
        }
        // One without a single place is noticed before anything is done.
        let lost = scan(&folder.0.join("c"), false);
        Notes { poses: vec![None; 8], ..Notes::load(&lost).unwrap() }.save(&lost).unwrap();
        let with = [scans[0].clone(), (lost, "Lost".into(), Pose::default())];
        let refused = export_each(&mut model, &with, &scanner(), &gone, &mut |_, _| panic!("begun")).unwrap_err();
        assert!(refused.starts_with("Lost has no frames") && !gone.exists(), "{refused}");
    }

    #[test]
    fn projects_are_never_written_over_others() {
        let Some(mut model) = start() else { return };
        let folder = Folder::new("exstar-safe");
        let dir = scan(&folder.0, false);
        let taken = folder.0.join("taken");
        std::fs::create_dir(&taken).unwrap();
        let mut save = |out: &Path, go_on: bool| export(&mut model, &dir, &scanner(), out, &mut |what, _| go_on || what != "Writing the EXStar project");
        assert!(save(&taken, true).is_err());
        assert!(save(&folder.0.join("EXStar/new"), true).is_err() && !folder.0.join("EXStar").exists());
        let new = folder.0.join("new");
        assert_eq!(save(&new, false).unwrap_err(), STOPPED);
        assert!(!new.exists());
        save(&new, true).unwrap();
        assert!(save(&new, true).is_err() && save(&new.join("inside"), true).is_err());
        // Nothing stays behind of one that was stopped while it was read, either.
        let count = || std::fs::read_dir(&folder.0).unwrap().count();
        let before = count();
        assert_eq!(import(&locate(&new).unwrap(), &folder.0, false, &Ticked::default(), &mut |_, _| false).unwrap_err(), STOPPED);
        assert_eq!(count(), before);
        assert!(import(&locate(&new).unwrap(), &folder.0.join("EXStar/scans"), false, &Ticked::default(), &mut |_, _| true).is_err());
        assert!(import(&locate(&new).unwrap(), &new.join("scans"), false, &Ticked::default(), &mut |_, _| true).is_err());
        assert_eq!(count(), before);
        assert!(locate(&folder.0).is_err() && locate(&folder.0.join("nothing")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_link_does_not_lead_into_exstar_s_folder() {
        let Some(mut model) = start() else { return };
        let folder = Folder::new("exstar-link");
        let dir = scan(&folder.0, false);
        let (theirs, link) = (folder.0.join("EXStar"), folder.0.join("elsewhere"));
        std::fs::create_dir_all(theirs.join("mine")).unwrap();
        // A junction, which needs no special rights.
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&theirs).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        for out in ["new", "mine/new", "not there yet/new"] {
            let refused = free(&link.join(out)).unwrap_err();
            assert!(refused.contains("EXStar keeps its own projects here"), "{refused}");
            assert!(export(&mut model, &dir, &scanner(), &link.join(out), &mut |_, _| true).is_err());
        }
        let project = export(&mut model, &dir, &scanner(), &folder.0.join("good"), &mut |_, _| true).unwrap().0;
        assert!(import(&project, &link.join("scans"), false, &Ticked::default(), &mut |_, _| true).is_err());
        let inside = |p: &Path| std::fs::read_dir(p).unwrap().count();
        assert_eq!((inside(&theirs), inside(&theirs.join("mine"))), (1, 0));
        // Only the link goes, not what it leads to.
        std::fs::remove_dir(&link).unwrap();
    }

    #[test]
    fn what_makes_no_sense_is_left_out_and_said() {
        let folder = Folder::new("exstar-odd");
        let lens = files::Lens { fx: 1000.0, fy: 1000.0, cx: 300.0, cy: 250.0 };
        let photo = jpeg(&vec![90; PICTURE.0 * PICTURE.1 * 3], &camera(0.0, 0.0)).unwrap();
        let frame = |id: u32, pose: files::Pose| {
            let mut depth = vec![400.0; files::WIDTH * files::HEIGHT];
            depth[24 * files::WIDTH + 24] = f32::INFINITY;
            files::Frame { id, pose, lens, mask: vec![0; depth.len()], depth, markers: Vec::new(), jpeg: Some(photo.clone()) }
        };
        let nowhere = files::Pose { r: [[0.0; 3]; 3], t: [0.0; 3] };
        // Without the colour camera's lens its photos fit nowhere.
        let blind = files::Camera { lens: [0.0; 4], distortion: [0.0; 5], place: files::Pose::default() };
        let cameras = files::Calibration { lens, color: blind, left: blind, right: blind, color_place: None };
        let settings = files::write::Settings { created: "2026-12-31 18:00:00".into(), spacing: 0.5, color: true };
        let mut writer = files::write::Writer::create(&folder.0.join("odd"), settings).unwrap();
        for (id, pose) in [(1, files::Pose::default()), (2, nowhere), (3, files::Pose::default())] {
            writer.add(&files::write::frame(&frame(id, pose), true)).unwrap();
        }
        let cloud = files::Cloud { frames: 3, points: Vec::new() };
        let file = writer.finish(&cloud, &cameras, &files::write::Views { baseline: 1.0, apart: 1.0, known: 1 }).unwrap();
        let (dir, report) = import(&file, &folder.0, false, &Ticked::default(), &mut |_, _| true).unwrap();
        assert_eq!((&report["used"], &report["photos"], report["problems"].as_array().unwrap().len()), (&json!(2), &json!(0), 2), "{report}");
        let (recording, notes) = (Recording::open(&dir).unwrap(), Notes::load(&dir).unwrap());
        assert!(notes.poses.iter().flatten().all(sound_ours) && recording.read(1).unwrap().color.is_none());
    }

    /// A project of two scans as EXStar writes them, the second one turned and moved.
    fn two(folder: &Path, second: &files::Pose, empty: bool) -> PathBuf {
        let lens = files::Lens { fx: 1000.0, fy: 1000.0, cx: 300.0, cy: 250.0 };
        let out = folder.join("Two");
        for k in [2, 1] {
            let to = if k == 1 { out.clone() } else { folder.join("other") };
            let settings = files::write::Settings { created: "2026-12-31 18:00:00".into(), spacing: 0.5, color: false };
            let mut writer = files::write::Writer::create(&to, settings).unwrap();
            for i in 0..3 {
                let depth = vec![if empty && k == 2 { 0.0 } else { 300.0 + 40.0 * k as f32 }; files::WIDTH * files::HEIGHT];
                let pose = files::Pose { r: rotation([0.0, 0.1 * f64::from(i), 0.0]), t: [10.0 * f64::from(i), 5.0 * k as f64, 0.0] };
                writer.add(&files::write::frame(&files::Frame { id: i as u32 + 1, pose, lens, mask: vec![0; depth.len()], depth, markers: Vec::new(), jpeg: None }, false)).unwrap();
            }
            let blind = files::Camera { lens: [0.0; 4], distortion: [0.0; 5], place: files::Pose::default() };
            let cameras = files::Calibration { lens, color: blind, left: blind, right: blind, color_place: None };
            writer.finish(&files::Cloud { frames: 3, points: Vec::new() }, &cameras, &files::write::Views { baseline: 1.0, apart: 1.0, known: 1 }).unwrap();
        }
        for entry in std::fs::read_dir(folder.join("other")).unwrap().flatten() {
            let name = entry.file_name().into_string().unwrap();
            if let Some(ending) = name.strip_prefix("Project1.") {
                std::fs::copy(entry.path(), out.join(format!("Project2.{ending}"))).unwrap();
            }
        }
        let group = out.join("Two.sln_E10_ir");
        let text = std::fs::read_to_string(&group).unwrap();
        let (from, to) = (text.find("\t\t<project>").unwrap(), text.find("\t</projects>").unwrap());
        let mut entry = text[from..to].replace("Project1", "Project2");
        for i in 0..3 {
            for j in 0..3 {
                entry = entry.replace(&format!("<rot{i}{j}>{}<", u8::from(i == j)), &format!("<rot{i}{j}>{}<", second.r[i][j]));
            }
            entry = entry.replace(&format!("<tran0{i}>0<"), &format!("<tran0{i}>{}<", second.t[i]));
        }
        std::fs::write(&group, format!("{}{entry}{}", &text[..to], &text[to..])).unwrap();
        group
    }

    #[test]
    fn each_scan_of_a_project_comes_with_its_place() {
        let folder = Folder::new("exstar-each");
        let second = files::Pose { r: rotation([0.3, -0.5, 1.1]), t: [120.0, -30.0, 45.0] };
        let file = two(&folder.0, &second, false);
        let scans = folder.0.join(".new");
        std::fs::create_dir(&scans).unwrap();
        let mut told = Vec::new();
        let (made, report) = import_each(&file, &scans, false, &Ticked::default(), &mut |_, share| { told.push(share); true }).unwrap();
        assert_eq!(made.iter().map(|m| (m.1.as_str(), m.0 == scans.join(&m.1))).collect::<Vec<_>>(), [("Project1", true), ("Project2", true)]);
        assert!(report["left_out"] == json!([]) && report["scans"][1]["used"] == 3 && report["scans"][1]["name"] == "Project2", "{report}");
        assert!(told.is_sorted() && told.iter().all(|s| (0.0..=1.0).contains(s)));
        // Put in their places, all frames lie as in the one scan made of both, but for one shift.
        let (one, _) = import(&file, &folder.0, false, &Ticked::default(), &mut |_, _| true).unwrap();
        let merged = Notes::load(&one).unwrap().poses;
        let placed: Vec<Pose> = made.iter().flat_map(|(dir, _, place)| Notes::load(dir).unwrap().poses.into_iter().map(|p| place.after(&p.unwrap())).collect::<Vec<_>>()).collect();
        assert_eq!((merged.len(), placed.len()), (6, 6));
        let shift = merged[0].unwrap().after(&placed[0].inverse());
        assert!(shift.distance(&Pose { t: shift.t, ..Pose::default() }).1 < 1e-9);
        for (a, b) in merged.iter().zip(&placed) {
            let (far, turn) = a.unwrap().distance(&shift.after(b));
            assert!(far < 1e-6 && turn < 1e-6, "{far} {turn}");
        }
        // Each is a scan like any other, with its own frames.
        assert!(made.iter().all(|m| Recording::open(&m.0).unwrap().len() == 3));
    }

    #[test]
    fn of_single_scans_all_stay_or_none() {
        let folder = Folder::new("exstar-none");
        let file = two(&folder.0, &files::Pose::default(), true);
        let scans = folder.0.join(".new");
        std::fs::create_dir(&scans).unwrap();
        let left = || std::fs::read_dir(&scans).unwrap().count();
        // Stopped while the second one is read.
        let stopped = import_each(&file, &scans, false, &Ticked::default(), &mut |_, share| share < 0.5);
        assert!(stopped.is_err_and(|e| e == STOPPED) && left() == 0);
        // The second one shows nothing.
        let (made, report) = import_each(&file, &scans, false, &Ticked::default(), &mut |_, _| true).unwrap();
        assert!(made.len() == 1 && left() == 1 && report["left_out"] == json!([{ "name": "Project2", "why": NOTHING }]), "{report}");
        // Damaged from its first frame on is not the same as empty.
        let data = file.with_file_name("Project2.data_base");
        let bytes = std::fs::read(&data).unwrap();
        std::fs::write(&data, &bytes[..bytes.len() / 6]).unwrap();
        frames::discard(&made[0].0);
        let (_, report) = import_each(&file, &scans, false, &Ticked::default(), &mut |_, _| true).unwrap();
        assert!(report["left_out"][0]["why"].as_str().unwrap().contains("damaged"), "{report}");
    }

    fn sound_ours(p: &Pose) -> bool {
        sound(&files::Pose { r: p.r, t: p.t })
    }

    #[test]
    fn far_points_do_not_make_the_grid_coarse() {
        let mut points: Vec<[f32; 3]> = (0..10_000).map(|i| [(i % 100) as f32, (i / 100) as f32, 5.0]).collect();
        points.push([1e6, -1e6, 0.0]);
        let (low, high) = extent(&mut points).unwrap();
        assert!(low[0] >= 0.0 && high[0] <= 99.0 && low[1] >= 0.0 && high[1] <= 99.0);
        assert!(extent(&mut []).is_none());
    }

    #[test]
    fn large_models_are_thinned_evenly() {
        let points: Vec<[f32; 3]> = (0..40_000).map(|i| [(i % 200) as f32 * 0.1, (i / 200) as f32 * 0.1, 0.0]).collect();
        let thin = Thin::new(&points, 5000);
        let raw = Raw { looks: vec![(0, 0); points.len()], points, triangles: Vec::new() };
        let kept = thin.kept(&raw);
        assert!((2000..=5000).contains(&kept.len()), "{}", kept.len());
        for (i, p) in raw.points.iter().enumerate() {
            let q = kept[thin.number(i) as usize].0;
            assert!((0..3).all(|k| (p[k] - q[k]).abs() < 0.8), "{p:?} {q:?}");
        }
        assert_eq!(Thin::new(&raw.points, 40_000).number(7), 7);
    }

    #[test]
    fn models_keep_their_size_and_stand_upright() {
        // Two sides of a corner: y points down where the scan began.
        let side = |i: u32| (f64::from(i % 100) * 3.0, f64::from(i / 100) * 3.0);
        let points: Vec<_> = (0..10_000).map(|i| {
            let (x, y) = side(i);
            ([x as f32 - 500.0, 40.0, y as f32 + 300.0], (folded([0.0, -1.0, 0.0]), 0x0a_0b0c))
        }).collect();
        let model = placed(&points, vec![[0, 1, 100]], Pose::default(), 7);
        let at = model.mesh().positions(model.spacing).into_iter().map(|p| model.level.apply(p)).collect::<Vec<_>>();
        let far = |a: Vec3, b: Vec3| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt();
        assert!((far(at[0], at[9_999]) - 297.0 * 2f64.sqrt()).abs() < 0.02 && at.iter().all(|p| p[2].abs() < 0.5));
        let up = mul(&model.level.r, direction(&model.mesh().corners[5]).map(f64::from));
        assert!(up[2] > 0.99 && model.version == 7);
    }
}
