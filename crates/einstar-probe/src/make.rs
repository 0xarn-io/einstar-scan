//! "Make mesh": turns the scan as it stands into a mesh of its own, with settings of its own.
//! The points stay what they were, so it can be made again another way at any time.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::Vec3;
use crate::closed;
use crate::fewer::{self, Fewer, Shape};
use crate::finish::{length, minus, Cut, Finish, Holes};
use crate::frames::{self, numbers, pose_from, pose_json, Notes, Recording};
use crate::gpu::Card;
use crate::markers::Ticked;
use crate::mesh::{folded, position, Mesh};
use crate::parts::{aside, next_version, Model};
use crate::planes::cross;
use crate::refine::{self, Progress, STOPPED};
use crate::scan::Scan;
use crate::smooth::{self, Smooth};
use crate::stickers::Sticker;
use crate::tidy;
use crate::tight::{self, Stand};
use crate::track::Pose;
use crate::volume::{cube_id, Corner, Volume, GRID, PARTS};

/// Distances between points that can be asked for, in mm.
pub const DETAIL: [f64; 2] = [0.2, 3.0];
/// So many points are enough to say how close the mesh is to them.
const MEASURED: usize = 500_000;
/// Further away from a point, in mm, the mesh has nothing there.
const NOTHING_THERE: f64 = 10.0;
pub const FILE: &str = "mesh.bin";
const MAGIC: &[u8; 8] = b"EINMESH1";

/// What becomes of the holes and the loose bits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    /// Everything stays as it was scanned.
    Open,
    /// Loose bits go, open edges are tidied, and small holes are filled.
    #[default]
    Clean,
    /// One closed surface around each piece: every hole is filled.
    Watertight,
    /// Every hole is filled as well as it goes. Could be chosen before there were kinds.
    Filled,
}

const KINDS: [(&str, Kind); 3] = [("open", Kind::Open), ("clean", Kind::Clean), ("watertight", Kind::Watertight)];

impl Kind {
    pub fn named(name: &str) -> Option<Self> {
        KINDS.iter().find(|k| k.0 == name).map(|k| k.1)
    }

    pub fn name(self) -> Option<&'static str> {
        KINDS.iter().find(|k| k.1 == self).map(|k| k.0)
    }

    /// The same as it was said before there were kinds.
    fn of(holes: Holes, closed: bool) -> Self {
        match holes {
            _ if closed => Kind::Watertight,
            Holes::Keep => Kind::Open,
            Holes::Small => Kind::Clean,
            Holes::All => Kind::Filled,
        }
    }

    /// Which holes are filled when it is not closed as a whole.
    fn holes(self) -> Holes {
        match self {
            Kind::Open | Kind::Watertight => Holes::Keep,
            Kind::Clean => Holes::Small,
            Kind::Filled => Holes::All,
        }
    }
}

/// How a mesh is to be made.
#[derive(Clone, Debug, PartialEq)]
pub struct Make {
    /// Distance between its points in mm; that of the scan if none is given.
    pub detail: Option<f64>,
    pub kind: Kind,
    pub smooth: Smooth,
    /// At most about so many triangles.
    pub triangles: Option<usize>,
    /// As few triangles as keep the shape within so many mm.
    pub within: Option<f64>,
}

/// What can be asked for: numbers of triangles, and distances in mm.
pub const TRIANGLES: [u64; 2] = [100, 50_000_000];
pub const WITHIN: [f64; 2] = [0.005, 5.0];

impl Default for Make {
    fn default() -> Self {
        Make { detail: None, kind: Kind::Clean, smooth: Smooth::Light, triangles: None, within: None }
    }
}

impl Make {
    /// Only what can be chosen: the window offers the settings that are named here.
    pub fn json(&self) -> Value {
        let mut all = json!({ "detail_mm": self.detail, "type": self.kind.name(), "smooth": self.smooth.name(), "triangles": self.triangles, "within_mm": self.within });
        if self.kind.name().is_none() {
            (all["holes"], all["closed"]) = (json!(self.kind.holes().name()), json!(false));
        }
        all
    }

    /// What is left out is as in `default`. The error is for the user.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let mut make = Make::default();
        let (mut kind, mut holes, mut closed) = (None, None, None);
        for (name, v) in v.as_object().ok_or("the settings of a mesh have to be named")? {
            match name.as_str() {
                "detail_mm" if v.is_null() => make.detail = None,
                "detail_mm" => {
                    let mm = v.as_f64().filter(|d| (DETAIL[0]..=DETAIL[1]).contains(d));
                    make.detail = Some(mm.ok_or_else(|| format!("the detail of a mesh is from {} to {} mm", DETAIL[0], DETAIL[1]))?);
                }
                "type" if v.is_null() => {}
                "type" => kind = Some(v.as_str().and_then(Kind::named).ok_or("the type of a mesh can be: open, clean, watertight")?),
                // As it was said before there was a type.
                "holes" => holes = Some(v.as_str().and_then(Holes::named).ok_or("holes can be: keep, small, all")?),
                "smooth" => make.smooth = v.as_str().and_then(Smooth::named).ok_or("smoothing can be: off, light, strong")?,
                "closed" => closed = Some(v.as_bool().ok_or("closed is either on or off")?),
                "triangles" if v.is_null() => make.triangles = None,
                "triangles" => {
                    let n = v.as_u64().filter(|n| (TRIANGLES[0]..=TRIANGLES[1]).contains(n));
                    make.triangles = Some(n.ok_or_else(|| format!("the number of triangles is a whole number from {} to {}", TRIANGLES[0], TRIANGLES[1]))? as usize);
                }
                "within_mm" if v.is_null() => make.within = None,
                "within_mm" => {
                    let mm = v.as_f64().filter(|d| (WITHIN[0]..=WITHIN[1]).contains(d));
                    make.within = Some(mm.ok_or_else(|| format!("the shape can be kept within {} to {} mm", WITHIN[0], WITHIN[1]))?);
                }
                other => return Err(format!("a mesh has no setting called {other}")),
            }
        }
        if holes.is_some() || closed.is_some() {
            let said = Kind::of(holes.unwrap_or(Holes::Small), closed.unwrap_or(false));
            if kind.is_some_and(|k| k != said) {
                return Err("choose the type of the mesh alone; holes or closed say otherwise".into());
            }
            kind = Some(said);
        }
        make.kind = kind.unwrap_or_default();
        if make.triangles.is_some() && make.within.is_some() {
            return Err("choose either a number of triangles or how closely the shape is kept, not both".into());
        }
        Ok(make)
    }
}

/// How far the scanned points are from the mesh, in mm.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Apart {
    /// Half of them are closer than this, and 95 of 100 closer than that.
    pub half: f64,
    pub most: f64,
    pub worst: f64,
}

/// A mesh that was made, and what it was made of.
pub struct Made {
    pub make: Make,
    pub model: Arc<Model>,
    /// Where the frames were, as the program levelled them, which is the same for every detail.
    pub places: Vec<Option<Pose>>,
    /// What was left out of it.
    pub cuts: Vec<Cut>,
    pub no_table: bool,
    pub apart: Apart,
    pub seconds: f64,
    /// What someone should know about it, right after it was made.
    pub told: Option<String>,
}

impl Made {
    /// For the page and the window. `current` and `shown` are for `Joining` to say.
    pub fn json(&self, current: bool, shown: bool) -> Value {
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        json!({
            "settings": self.make.json(), "detail_mm": self.model.spacing, "corners": self.model.corners, "triangles": self.model.triangles,
            "current": current, "shown": shown, "seconds": round(self.seconds),
            "apart_mm": { "half": round(self.apart.half), "most": round(self.apart.most), "worst": round(self.apart.worst) },
        })
    }

    /// The same mesh after an edit.
    pub fn with(&self, model: Arc<Model>) -> Self {
        Made { make: self.make.clone(), model, places: self.places.clone(), cuts: self.cuts.clone(), no_table: self.no_table, apart: self.apart, seconds: self.seconds, told: None }
    }

    /// Whether the same was left out.
    pub fn cut_as(&self, finish: &Finish) -> bool {
        self.cuts == finish.cuts && self.no_table == finish.no_table
    }

    /// Whether the frames still are where they were.
    pub fn fits(&self, places: &[Option<Pose>]) -> bool {
        // Writing numbers down and reading them again can change the last digit.
        let near = |a: &Pose, b: &Pose| a.t.iter().chain(a.r.iter().flatten()).zip(b.t.iter().chain(b.r.iter().flatten())).all(|(a, b)| (a - b).abs() < 1e-6);
        // Frames that found no place may have come since.
        self.places.len() <= places.len()
            && places[self.places.len()..].iter().all(Option::is_none)
            && self.places.iter().zip(places).all(|(a, b)| match (a, b) {
                (Some(a), Some(b)) => near(a, b),
                (a, b) => a.is_none() && b.is_none(),
            })
    }

    /// Puts it beside the frames.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let (mesh, m) = (self.model.mesh(), &self.model);
        let head = json!({
            "settings": self.make.json(), "spacing_mm": m.spacing, "level": pose_json(&m.base), "corners": mesh.corners.len(), "triangles": mesh.triangles.len(),
            "places": self.places.iter().map(|p| p.as_ref().map(pose_json)).collect::<Vec<_>>(),
            "finish": Finish { cuts: self.cuts.clone(), no_table: self.no_table, ..Finish::default() }.json(),
            "apart_mm": [self.apart.half, self.apart.most, self.apart.worst], "seconds": self.seconds,
        })
        .to_string();
        let mut out = Vec::with_capacity(12 + head.len() + mesh.corners.len() * 16 + mesh.triangles.len() * 12);
        out.extend(MAGIC);
        out.extend((head.len() as u32).to_le_bytes());
        out.extend(head.as_bytes());
        mesh.corners.iter().flatten().chain(mesh.triangles.iter().flatten()).for_each(|v| out.extend(v.to_le_bytes()));
        // The one there was stays whole until this one is.
        let (file, new) = (dir.join(FILE), dir.join("mesh.bin.new"));
        let write = || {
            let mut to = std::fs::File::create(&new)?;
            to.write_all(&out)?;
            to.sync_all()?;
            drop(to);
            std::fs::rename(&new, &file)
        };
        write().inspect_err(|_| std::fs::remove_file(&new).unwrap_or_default()).map_err(|e: std::io::Error| frames::reason(&e))
    }

    /// The one beside the frames, if there is one. `stickers` are those of the scan.
    pub fn load(dir: &Path, stickers: Vec<Sticker>) -> Result<Option<Self>, String> {
        Self::open(dir, stickers).map_err(|e| format!("{}: {e}", dir.join(FILE).display()))
    }

    /// The same, and the error is `InvalidData` when it could be read and is damaged.
    pub fn open(dir: &Path, stickers: Vec<Sticker>) -> std::io::Result<Option<Self>> {
        let mut data = Vec::new();
        match std::fs::File::open(dir.join(FILE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            other => other.and_then(|mut f| f.read_to_end(&mut data))?,
        };
        read(&data, stickers).map(Some).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "The mesh is damaged; make it again"))
    }
}

/// Held while a mesh is saved with its scan and until the program knows that it is, so that an older
/// one never takes the place of a newer one.
pub fn saving() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a file holds that begins with this: what is said about a mesh, and the mesh.
pub fn unpacked(data: &[u8], magic: &[u8]) -> Option<(Value, Mesh)> {
    let rest = data.strip_prefix(magic)?;
    let (size, rest) = rest.split_at_checked(4)?;
    let (head, rest) = rest.split_at_checked(u32::from_le_bytes(size.try_into().ok()?) as usize)?;
    let head: Value = serde_json::from_slice(head).ok()?;
    let count = |name: &str| head[name].as_u64().and_then(|n| usize::try_from(n).ok());
    let (corners, triangles) = rest.split_at_checked(count("corners")?.checked_mul(16)?)?;
    if triangles.len() != count("triangles")?.checked_mul(12)? {
        return None;
    }
    let word = |b: &[u8]| u32::from_le_bytes(b.try_into().expect("four bytes"));
    let corners: Vec<Corner> = corners.chunks_exact(16).map(|c| std::array::from_fn(|k| word(&c[k * 4..][..4]))).collect();
    let triangles: Vec<[u32; 3]> = triangles.chunks_exact(12).map(|t| std::array::from_fn(|k| word(&t[k * 4..][..4]))).collect();
    if triangles.iter().flatten().any(|&i| i as usize >= corners.len()) {
        return None;
    }
    Some((head, Mesh { corners, triangles }))
}

fn read(data: &[u8], stickers: Vec<Sticker>) -> Option<Made> {
    let (head, mesh) = unpacked(data, MAGIC)?;
    let spacing = head["spacing_mm"].as_f64().filter(|s| (0.1..=10.0).contains(s))?;
    let (finish, [half, most, worst]) = (Finish::from_json(&head["finish"]), numbers(&head["apart_mm"])?);
    let level = pose_from(&head["level"])?;
    let mut model = aside(|| Model::finished(mesh, spacing, level, next_version()));
    model.stickers = stickers;
    Some(Made {
        make: Make::from_json(&head["settings"]).ok()?,
        model: Arc::new(model),
        places: head["places"].as_array()?.iter().map(pose_from).collect(),
        cuts: finish.cuts,
        no_table: finish.no_table,
        apart: Apart { half, most, worst },
        seconds: head["seconds"].as_f64()?,
        told: None,
    })
}

/// Where the frames are in the levelled space.
pub fn places(recording: &Recording, notes: &Notes, level: &Pose) -> Vec<Option<Pose>> {
    recording.poses(notes).iter().map(|p| p.as_ref().map(|p| level.after(p))).collect()
}

/// Makes a mesh of the scan, which stays as it is.
pub fn make(card: &Card, scan: &mut Scan, recording: &Recording, notes: &Notes, finish: &Finish, how: &Make, progress: Progress) -> Result<Made, String> {
    let began = Instant::now();
    let mut go = |share: f64| if progress("Making the mesh", share) { Ok(()) } else { Err(STOPPED.to_string()) };
    go(0.0)?;
    let all = |scan: &mut Scan| -> Result<Vec<Corner>, String> {
        let tiles = scan.tiles(true)?;
        let mut corners: Vec<Corner> = tiles.values().flat_map(|t| t.iter().copied()).collect();
        corners.par_sort_unstable_by_key(cube_id);
        Ok(corners)
    };
    let (level, table, spacing) = (scan.level, scan.table, scan.spacing());
    let left = Finish { points: false, holes: Holes::Keep, ..finish.clone() };
    // The points as they are shown, without the loose crumbs.
    let points = all(scan)?;
    let scanned = aside(|| left.build(points, spacing, &level, table));
    let corners_at = |mesh: &Mesh, spacing: f64, level: Pose| -> Vec<Vec3> { mesh.corners.par_iter().map(|c| level.apply(position(c, spacing))).collect() };
    let points: Vec<Vec3> = aside(|| corners_at(&scanned, spacing, level));
    let (mut mesh, mut space, mut told) = (scanned, (spacing, level), None);
    if let Some(detail) = how.detail.filter(|d| (d - spacing).abs() > 1e-6) {
        // In a grid beside the scan's, which goes on as it was.
        if !Volume::fits(card) {
            return Err("there is not enough free graphics memory for another detail. Close other programs, or use the detail of the scan".into());
        }
        let mut grid = Scan::new(card, detail)?;
        (grid.range, grid.markers) = (scan.range, Ticked::default());
        // A table that is left out takes more than half of the memory of most scans. Half of the
        // height, as depths are not exact and the surface just above it must be whole.
        let low = left.floor(detail, table).map(|f| f / 2.0);
        refine::rebuild_above(&mut grid, recording, &mut Notes { level: Some((level, table)), ..notes.clone() }, detail, low, &mut |_, share| go(0.1 + 0.7 * share).is_ok())?;
        let corners = all(&mut grid)?;
        space = (grid.spacing(), grid.level);
        if detail < spacing && space.0 >= spacing {
            return Err(format!("the graphics card has no room for this scan at {detail} mm detail. Use the {spacing} mm of the scan"));
        }
        if grid.full() {
            told = Some(format!("This scan is too big for a mesh with {detail} mm detail. It was made with {} mm.", space.0));
        } else if grid.outside() {
            told = Some(format!("With {detail} mm detail a mesh is at most {:.1} m wide. What lies further out was left out.", grid.side() / 1000.0));
        }
        drop(grid);
        go(0.8)?;
        mesh = aside(|| left.build(corners, space.0, &space.1, table));
    }
    if mesh.triangles.is_empty() {
        return Err("there is not enough surface for a mesh".into());
    }
    let begin = if how.detail.is_some() { 0.8 } else { 0.1 };
    let stand = Stand { level: space.1, table: finish.no_table.then_some(0.0), cuts: finish.cuts.clone() };
    let (mesh, more) = aside(|| shaped(mesh, space.0, how, &stand, &mut |share| go(begin + (0.9 - begin) * share)))?;
    let told = told.into_iter().chain(more).reduce(|a, b| format!("{a} {b}"));
    go(0.9)?;
    let apart = aside(|| apart(&points, &corners_at(&mesh, space.0, space.1), &mesh.triangles));
    go(0.95)?;
    let mut model = aside(|| Model::finished(mesh, space.0, space.1, next_version()));
    model.stickers = scan.known();
    Ok(Made {
        make: how.clone(),
        model: Arc::new(model),
        places: places(recording, notes, &level),
        cuts: finish.cuts.clone(),
        no_table: finish.no_table,
        apart,
        seconds: began.elapsed().as_secs_f64(),
        told,
    })
}

/// Smooths a mesh, closes it and makes do with fewer triangles, as far as that is asked for.
/// Also returns what someone should know about the result.
fn shaped(mut mesh: Mesh, spacing: f64, how: &Make, stand: &Stand, go: &mut (dyn FnMut(f64) -> Result<(), String> + Send)) -> Result<(Mesh, Vec<String>), String> {
    let (mut told, step) = (Vec::new(), spacing / PARTS as f64);
    let closing = how.kind == Kind::Watertight;
    let left_out = |pieces: usize, share: f64| (pieces > 0).then(|| format!("Loose pieces were left out, {pieces} of them larger than a square centimetre: {:.1} % of the surface in all.", share * 100.0));
    let fewer = how.triangles.map(Fewer::Count).or(how.within.map(Fewer::Within));
    if how.smooth != Smooth::Off {
        let mut shape = shape_of(mesh, spacing);
        smooth::smooth(&mut shape.points, &shape.triangles, how.smooth, step, &mut |share| go(0.3 * share))?;
        mesh = mesh_of(shape, spacing);
    }
    go(0.3)?;
    // What sticks out at a ragged edge would show on what is made up beside it.
    if how.kind == Kind::Clean || closing {
        let (tidy, pieces, share) = tidy::tidied(shape_of(mesh, spacing), spacing / 2.0);
        mesh = mesh_of(tidy, spacing);
        told.extend(left_out(pieces, share));
    }
    if let Some(most) = how.kind.holes().most() {
        mesh = crate::finish::filled(mesh, spacing, most);
    }
    if !closing && fewer.is_none() {
        return Ok((mesh, told));
    }
    let mut shape = shape_of(mesh, spacing);
    if closing {
        let (whole, pieces, share, closed_so) = tight::tight(shape, spacing, stand, &mut |share| go(0.3 + 0.4 * share))?;
        shape = whole;
        singled(&mut shape.points, step);
        told.extend(left_out(pieces, share));
        told.extend(closed_so);
    }
    let from = if closing { 0.7 } else { 0.4 };
    go(from)?;
    if let Some(fewer) = fewer {
        if !closing {
            // Where the surface touches itself, nothing could be taken away.
            shape = closed::untangled(shape, 0.0);
        }
        shape = fewer::fewer(shape, fewer, step, &mut |share| go(from + (1.0 - from) * share))?;
        if how.triangles.is_some_and(|n| shape.triangles.len() > n + n / 20) {
            told.push(format!("The shape could not be kept with so few triangles. This mesh has {}.", shape.triangles.len()));
        }
    }
    if closing {
        // Corners that came together from different sides, which is rare.
        singled(&mut shape.points, step);
    }
    Ok((mesh_of(shape, spacing), told))
}

pub fn shape_of(mesh: Mesh, spacing: f64) -> Shape {
    let look = |c: &Corner| [c[2] & 0xff, c[2] >> 8 & 0xff, c[2] >> 16 & 0xff, c[3] & 0xff].map(|v| v as f32);
    Shape { points: mesh.corners.par_iter().map(|c| position(c, spacing)).collect(), looks: mesh.corners.par_iter().map(look).collect(), triangles: mesh.triangles }
}

/// Puts corners at whole steps, as they are kept, each in a place of its own: programs would
/// take those in the same place for one, and the mesh for one that is not watertight there.
pub fn singled(points: &mut [Vec3], step: f64) {
    let mut taken: HashSet<[i32; 3]> = HashSet::with_capacity(points.len());
    for p in points {
        let at = p.map(|v| (v / step).round() as i32);
        let by = |i: usize| [0, 1, -1, 2, -2][i % 5];
        let mut places = (0..125).map(|i| [at[0] + by(i), at[1] + by(i / 5), at[2] + by(i / 25)]);
        *p = places.find(|p| taken.insert(*p)).unwrap_or(at).map(|v| f64::from(v) * step);
    }
}

/// Back into the form corners are kept in, each facing the way the triangles around it do.
pub fn mesh_of(shape: Shape, spacing: f64) -> Mesh {
    let mut ways = vec![[0.0; 3]; shape.points.len()];
    for t in &shape.triangles {
        let p = t.map(|i| shape.points[i as usize]);
        let n = cross(minus(p[1], p[0]), minus(p[2], p[0]));
        let n = n.map(|v| v / length(n).max(1e-12));
        for k in 0..3 {
            // By the angle at the corner, so that it does not matter how a face is divided.
            let (a, b) = (minus(p[(k + 1) % 3], p[k]), minus(p[(k + 2) % 3], p[k]));
            let angle = length(cross(a, b)).atan2(a.iter().zip(b).map(|(a, b)| a * b).sum());
            (0..3).for_each(|i| ways[t[k] as usize][i] += n[i] * angle);
        }
    }
    let most = (GRID * PARTS - 1) as f64;
    let corner = |((p, look), way): ((&Vec3, &[f32; 4]), &Vec3)| {
        let [x, y, z] = p.map(|v| (v / spacing * PARTS as f64).round().clamp(0.0, most) as u32);
        let [r, g, b, seen] = look.map(|v| v.round().clamp(0.0, 255.0) as u32);
        let l = length(*way).max(1e-12);
        [x & 0xffff | y << 16, z & 0xffff | folded(way.map(|v| (v / l) as f32)) << 16, r | g << 8 | b << 16, seen | x >> 16 << 8 | y >> 16 << 16 | z >> 16 << 24]
    };
    Mesh { corners: shape.points.par_iter().zip(&shape.looks).zip(&ways).map(corner).collect(), triangles: shape.triangles }
}

/// How far these points are from the nearest triangle.
pub fn apart(points: &[Vec3], corners: &[Vec3], triangles: &[[u32; 3]]) -> Apart {
    let tree = Tree::new(corners, triangles);
    let every = points.len() / MEASURED + 1;
    let mut far: Vec<f64> = points.par_iter().step_by(every).map(|p| tree.distance(*p, NOTHING_THERE)).collect();
    if far.is_empty() {
        return Apart::default();
    }
    far.par_sort_unstable_by(f64::total_cmp);
    let at = |share: f64| far[((far.len() - 1) as f64 * share) as usize];
    Apart { half: at(0.5), most: at(0.95), worst: at(1.0) }
}

/// How far along a curve that fills space this is: the bits of the three coordinates, which go
/// from 0 to 1, in turns. What is close on the curve is close together.
pub fn curve(at: Vec3) -> u64 {
    let mut key = 0u64;
    for (k, v) in at.into_iter().enumerate() {
        let v = (v * 1_048_575.0) as u64;
        for bit in 0..20 {
            key |= (v >> bit & 1) << (3 * bit + k);
        }
    }
    key
}

/// Boxes around boxes around triangles, to find the nearest one quickly.
pub struct Tree<'a> {
    corners: &'a [Vec3],
    triangles: &'a [[u32; 3]],
    /// The triangles so that those next to each other are close together.
    order: Vec<u32>,
    /// Box 1 is around all; those of box n are 2 n and 2 n + 1. The last `leaves` hold
    /// `LEAF` triangles each.
    boxes: Vec<[Vec3; 2]>,
    leaves: usize,
}

const LEAF: usize = 4;
const EMPTY: [Vec3; 2] = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];

fn around(a: [Vec3; 2], b: [Vec3; 2]) -> [Vec3; 2] {
    [std::array::from_fn(|k| a[0][k].min(b[0][k])), std::array::from_fn(|k| a[1][k].max(b[1][k]))]
}

impl<'a> Tree<'a> {
    pub fn new(corners: &'a [Vec3], triangles: &'a [[u32; 3]]) -> Self {
        let whole = corners.iter().fold(EMPTY, |b, &p| around(b, [p, p]));
        let size = (0..3).map(|k| whole[1][k] - whole[0][k]).fold(1e-9, f64::max);
        let key = |t: &[u32; 3]| curve(std::array::from_fn(|k| (t.iter().map(|&i| corners[i as usize][k]).sum::<f64>() / 3.0 - whole[0][k]) / size));
        let mut order: Vec<(u64, u32)> = triangles.par_iter().zip(0u32..triangles.len() as u32).map(|(t, i)| (key(t), i)).collect();
        order.par_sort_unstable();
        let order: Vec<u32> = order.into_iter().map(|o| o.1).collect();
        let leaves = order.len().div_ceil(LEAF).next_power_of_two();
        let mut boxes = vec![EMPTY; leaves];
        let last: Vec<[Vec3; 2]> = order.par_chunks(LEAF).map(|some| some.iter().flat_map(|&t| triangles[t as usize]).fold(EMPTY, |b, i| around(b, [corners[i as usize]; 2]))).collect();
        boxes.extend(last);
        boxes.resize(2 * leaves, EMPTY);
        for n in (1..leaves).rev() {
            boxes[n] = around(boxes[2 * n], boxes[2 * n + 1]);
        }
        Tree { corners, triangles, order, boxes, leaves }
    }

    /// From the nearest triangle, or `most` if none is closer than that.
    pub fn distance(&self, p: Vec3, most: f64) -> f64 {
        self.closest(p, most, |_| true).map_or(most, |c| c.0)
    }

    /// How far the nearest of the wanted triangles is, where on it, and its number, if one is
    /// closer than `most`.
    pub fn closest(&self, p: Vec3, most: f64, wanted: impl Fn(u32) -> bool) -> Option<(f64, Vec3, u32)> {
        let to_box = |n: usize| -> f64 { (0..3).map(|k| (self.boxes[n][0][k] - p[k]).max(p[k] - self.boxes[n][1][k]).max(0.0).powi(2)).sum() };
        let (mut best, mut found) = (most * most, None);
        let mut stack = [(0usize, 0.0f64); 64];
        let mut left = 1;
        stack[0] = (1, to_box(1));
        while left > 0 {
            left -= 1;
            let (n, far) = stack[left];
            if far >= best {
                continue;
            }
            if n >= self.leaves {
                let first = (n - self.leaves) * LEAF;
                for &t in self.order[first..(first + LEAF).min(self.order.len())].iter().filter(|t| wanted(**t)) {
                    let at = nearest(p, self.triangles[t as usize].map(|i| self.corners[i as usize]));
                    let far = minus(p, at).iter().map(|v| v * v).sum();
                    if far < best {
                        (best, found) = (far, Some((at, t)));
                    }
                }
                continue;
            }
            // The closer one comes off the stack first.
            let (a, b) = ((2 * n, to_box(2 * n)), (2 * n + 1, to_box(2 * n + 1)));
            (stack[left], stack[left + 1]) = if a.1 < b.1 { (b, a) } else { (a, b) };
            left += 2;
        }
        found.map(|(at, t)| (best.sqrt(), at, t))
    }
}

/// The point of a triangle that is nearest to `p`.
pub fn nearest(p: Vec3, [a, b, c]: [Vec3; 3]) -> Vec3 {
    let dot = |a: Vec3, b: Vec3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let along = |a: Vec3, d: Vec3, t: f64| -> Vec3 { std::array::from_fn(|k| a[k] + d[k] * t) };
    let (ab, ac, ap) = (minus(b, a), minus(c, a), minus(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = minus(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return along(a, ab, d1 / (d1 - d3).max(1e-300));
    }
    let cp = minus(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return along(a, ac, d2 / (d2 - d6).max(1e-300));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 >= d3 && d5 >= d6 {
        return along(b, minus(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(1e-300));
    }
    let whole = (va + vb + vc).max(1e-300);
    std::array::from_fn(|k| a[k] + ab[k] * vb / whole + ac[k] * vc / whole)
}

#[cfg(test)]
impl Made {
    /// As if it had been made with nothing left out.
    pub fn test(model: Model) -> Self {
        Made { make: Make::default(), model: Arc::new(model), places: Vec::new(), cuts: Vec::new(), no_table: false, apart: Apart::default(), told: None, seconds: 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_back_and_wrong_ones_are_refused() {
        let make = Make { detail: Some(0.3), kind: Kind::Watertight, smooth: Smooth::Light, triangles: Some(5000), within: None };
        assert_eq!(Make::from_json(&make.json()), Ok(make.clone()));
        let make = Make { triangles: None, within: Some(0.05), ..make };
        assert_eq!(Make::from_json(&make.json()), Ok(make));
        assert_eq!(Make::from_json(&json!({})), Ok(Make::default()));
        assert_eq!(Make::from_json(&Make::default().json()), Ok(Make::default()));
        // What was said before there was a type still counts, also with the same type beside it.
        for (said, kind) in [
            (json!({ "holes": "keep", "closed": false }), Kind::Open), (json!({ "holes": "small", "closed": false }), Kind::Clean), (json!({ "holes": "all" }), Kind::Filled),
            (json!({ "holes": "keep", "closed": true }), Kind::Watertight), (json!({ "closed": true, "type": "watertight" }), Kind::Watertight), (json!({ "type": "open" }), Kind::Open),
        ] {
            let make = Make::from_json(&said).unwrap();
            assert_eq!((make.kind, Make::from_json(&make.json())), (kind, Ok(make.clone())), "{said}");
        }
        assert!(Make::default().json()["type"] == "clean" && Make::default().json().get("holes").is_none());
        for wrong in [json!(null), json!({ "detail_mm": 0.1 }), json!({ "detail_mm": "fine" }), json!({ "holes": "some" }), json!({ "smooth": "much" }), json!({ "triangles": 3.5 }), json!({ "triangles": 1000, "within_mm": 0.1 }), json!({ "closed": "yes" }), json!({ "colour": 1 }), json!({ "type": "shut" }), json!({ "type": "open", "closed": true }), json!({ "type": "open", "holes": "small" })] {
            assert!(Make::from_json(&wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_mesh_is_smoothed_closed_and_made_lighter() {
        // A box of 30 x 20 x 10 mm without its bottom and with noise, in a grid of 0.5 mm.
        let (spacing, noise) = (0.5, 0.06);
        let mut shape = crate::fewer::tests::block(spacing, noise);
        shape.triangles.retain(|t| t.iter().any(|&i| shape.points[i as usize][2] > 1.0));
        shape.points.iter_mut().flatten().for_each(|v| *v = ((*v + 5.0) / spacing * PARTS as f64).round() * spacing / PARTS as f64);
        let even = |m: &Mesh| {
            // How far the corners in the middle of the top are from flat.
            let top: Vec<f64> = m.corners.iter().map(|c| position(c, spacing)).filter(|p| p[2] > 14.0 && (8.0..32.0).contains(&p[0]) && (8.0..22.0).contains(&p[1])).map(|p| p[2] - 15.0).collect();
            (top.iter().map(|v| v * v).sum::<f64>() / top.len() as f64).sqrt()
        };
        let edge = |m: &Mesh| m.corners.iter().map(|c| position(c, spacing)).map(|p| p[0].min(40.0 - p[0]) + p[2]).fold(0.0, f64::max);
        let mut before = f64::INFINITY;
        for smooth in [Smooth::Off, Smooth::Light, Smooth::Strong] {
            let how = Make { smooth, kind: Kind::Open, ..Make::default() };
            let mesh = shaped(mesh_of(shape.clone(), spacing), spacing, &how, &Stand::default(), &mut |_| Ok(())).unwrap().0;
            let worst = mesh.corners.iter().zip(&shape.points).map(|(c, p)| length(minus(position(c, spacing), *p))).fold(0.0, f64::max);
            println!("{}: {:.4} mm uneven, moved {worst:.3} mm at most, edge at {:.3}", smooth.name(), even(&mesh), edge(&mesh));
            assert!(even(&mesh) < before && worst < smooth.most() + 1e-9);
            before = 0.7 * even(&mesh);
            // The sharp edge is still one.
            assert!(edge(&mesh) > 20.0 - 0.12);
        }
        let how = Make { kind: Kind::Watertight, triangles: Some(1000), smooth: Smooth::Light, ..Make::default() };
        let mesh = shaped(mesh_of(shape, spacing), spacing, &how, &Stand::default(), &mut |_| Ok(())).unwrap().0;
        assert!(mesh.triangles.len() <= 1000 && mesh.triangles.len() > 900 && crate::fewer::flaws(&mesh.triangles) == 0);
        // Corners in one place are put beside each other.
        let mut same = vec![[1.0, 2.0, 3.0]; 20];
        singled(&mut same, 0.5);
        let places: HashSet<[i32; 3]> = same.iter().map(|p| p.map(|v| (v * 2.0) as i32)).collect();
        assert!(places.len() == 20 && same[0] == [1.0, 2.0, 3.0]);
        assert!(same.iter().flatten().zip([1.0, 2.0, 3.0].iter().cycle()).all(|(a, b)| (a - b).abs() <= 1.0));
        // Light smoothing still does something in a coarse grid, and keeps to what it says.
        let (mut coarse, step) = (crate::fewer::tests::block(2.5, 0.0), 3.0 / 32.0);
        coarse.points.iter_mut().enumerate().for_each(|(i, p)| *p = p.map(|v| (v / step + (i % 3) as f64 - 1.0).round() * step));
        let before = coarse.points.clone();
        smooth::smooth(&mut coarse.points, &coarse.triangles, Smooth::Light, step, &mut |_| Ok(())).unwrap();
        let moved: Vec<f64> = coarse.points.iter().zip(&before).map(|(a, b)| length(minus(*a, *b))).collect();
        assert!(moved.iter().any(|m| *m > 0.05) && moved.iter().all(|m| *m < 0.1 + 1e-9));
    }

    /// By hand: SCANS are folders of scans, one after the other with a ; between, and MAKE the
    /// settings to try, a list. Writes the meshes to OUT if that is given. Changes nothing else.
    #[test]
    #[ignore]
    fn measures_meshes_of_real_scans() {
        let card = Card::open().unwrap();
        let settings: Vec<Value> = serde_json::from_str(&std::env::var("MAKE").unwrap_or("[{}]".into())).unwrap();
        for dir in std::env::var("SCANS").unwrap().split(';') {
            let recording = Recording::open(Path::new(dir)).unwrap();
            let mut notes = Notes::load(Path::new(dir)).unwrap();
            let mut scan = Scan::new(&card, 1.0).unwrap();
            (scan.range, scan.markers) = (notes.range.unwrap_or(crate::scan::RANGE), Ticked::default());
            let spacing = notes.spacing.unwrap_or(1.0);
            refine::rebuild(&mut scan, &recording, &mut notes, spacing, &mut |_, _| true).unwrap();
            let points = scan.corners().unwrap().len();
            println!("{dir}: {} frames, {} mm, {points} points", scan.frames, scan.spacing());
            for how in &settings {
                let (finish, began) = (Finish::from_json(&notes.finish), Instant::now());
                let made = make(&card, &mut scan, &recording, &notes, &finish, &Make::from_json(how).unwrap(), &mut |_, share| { if std::env::var("STEPS").is_ok() { println!("    {share:.2} at {:.2} s", began.elapsed().as_secs_f64()); } true }).unwrap();
                // Programs put corners in the same place together, so that is how the edges are counted.
                let (mesh, mut same) = (made.model.mesh(), std::collections::HashMap::new());
                let count = same.len() as u32;
                let one: Vec<u32> = mesh.corners.iter().map(|c| { let n = same.len() as u32; *same.entry(crate::volume::steps(c)).or_insert(n) }).collect();
                let joined: Vec<[u32; 3]> = mesh.triangles.iter().map(|t| t.map(|i| one[i as usize])).filter(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]).collect();
                println!("  {how} {} {:?}", made.json(true, true)["apart_mm"], made.told);
                if let Ok(check) = crate::edit::Work::new(&made, None).unwrap().check_print(&crate::dfm::Limits::of(&json!(null)), &mut |_| true) {
                    println!("    {}", check["list"].as_array().unwrap().iter().map(|l| l["say"].as_str().unwrap()).collect::<Vec<_>>().join("; "));
                }
                println!("    {} corners, {} triangles, {} mm, {:.1} s, flaws {} as numbered, {} by place, {} corners in a shared place", mesh.corners.len(), mesh.triangles.len(), made.model.spacing, made.seconds, fewer::flaws(&mesh.triangles), fewer::flaws(&joined), mesh.corners.len() as u32 - same.len() as u32 - count);
                if let Ok(out) = std::env::var("PICTURES") {
                    // All of it, and its middle from close by.
                    for width in [None, Some(60.0)] {
                        let camera = crate::picture::Camera::new(30.0, 35.0, [900, 700]);
                        let drawn = crate::picture::model(&made.model, camera, None, width, crate::picture::Show::Shape).unwrap();
                        let name = format!("{}-{}-{}.png", Path::new(dir).file_name().unwrap().to_string_lossy(), how.to_string().replace(|c: char| !c.is_alphanumeric() && c != '.', "_"), if width.is_some() { "near" } else { "all" });
                        std::fs::write(Path::new(&out).join(name), drawn.png).unwrap();
                    }
                }
                if let Ok(out) = std::env::var("OUT") {
                    let name = format!("{}-{}.stl", Path::new(dir).file_name().unwrap().to_string_lossy(), how.to_string().replace(|c: char| !c.is_alphanumeric() && c != '.', "_"));
                    std::fs::write(Path::new(&out).join(name), made.model.mesh().stl(made.model.spacing, &made.model.level)).unwrap();
                }
            }
        }
    }

    #[test]
    fn the_nearest_triangle_is_found() {
        // A bumpy sheet, and points around it.
        let side = 40u32;
        let corners: Vec<Vec3> = (0..side * side).map(|i| (f64::from(i % side), f64::from(i / side))).map(|(x, y)| [x, y, (x * 0.7).sin() * 2.0 + (y * 0.4).cos()]).collect();
        let triangles: Vec<[u32; 3]> = (0..side * side).filter(|i| i % side + 1 < side && i / side + 1 < side).flat_map(|i| [[i, i + 1, i + side], [i + 1, i + side + 1, i + side]]).collect();
        let tree = Tree::new(&corners, &triangles);
        for i in 0..400 {
            let p = [f64::from(i % 20) * 2.3 - 2.0, f64::from(i / 20) * 2.1 - 1.0, f64::from(i * 7 % 11) - 5.0];
            let slow = triangles.iter().map(|t| minus(p, nearest(p, t.map(|i| corners[i as usize]))).iter().map(|v| v * v).sum::<f64>()).fold(f64::INFINITY, f64::min).sqrt();
            assert!((tree.distance(p, 100.0) - slow).abs() < 1e-9, "{p:?}");
            assert_eq!(tree.distance(p, slow / 2.0), slow / 2.0);
        }
        let apart = apart(&corners, &corners, &triangles);
        assert!(apart.worst < 1e-9);
    }
}
