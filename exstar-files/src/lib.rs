//! Reads scans saved by EXStar 1.2.2 for the Einstar. Files are only ever read.
//!
//! The layouts were worked out from saved scans; `README.md` describes them.
//! Lengths are in mm. A pose maps a column vector: `r * p + t`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub type Vec3 = [f64; 3];
pub type Mat3 = [[f64; 3]; 3];

/// Size of the depth images.
pub const WIDTH: usize = 640;
pub const HEIGHT: usize = 512;
const PIXELS: usize = WIDTH * HEIGHT;
/// Depth and mask, at the end of every frame.
const IMAGES: usize = PIXELS * 5;
/// Where the first frame starts.
const FIRST_FRAME: u64 = 0xA0_0000;
/// Section offsets in a frame count from here.
const SECTIONS_FROM: usize = 0x28;
const MARKER: usize = 118;
/// The largest frame seen has 3.4 MB; a damaged length must not fill the memory.
const LONGEST: u64 = 64 << 20;
/// "No depth" is stored as zero or as a tiny number.
const NEAREST: f32 = 1.0;

/// Endings of the files that belong to a scan.
const ENDINGS: [&str; 5] = ["ir_E10_prj", "data_base", "data_tb", "data_cm", "data_fusion"];
const GROUP: &str = "sln_E10_ir";

fn ends_in(path: &Path, endings: &[&str]) -> bool {
    path.extension().is_some_and(|e| endings.iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// Whether the file belongs to a scan or a group of scans.
pub fn is_part_of_scan(path: &Path) -> bool {
    ends_in(path, &ENDINGS) || ends_in(path, &[GROUP])
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub r: Mat3,
    pub t: Vec3,
}

impl Default for Pose {
    fn default() -> Self {
        Pose { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] }
    }
}

impl Pose {
    pub fn turn(&self, p: Vec3) -> Vec3 {
        self.r.map(|row| row[0] * p[0] + row[1] * p[1] + row[2] * p[2])
    }

    pub fn apply(&self, p: Vec3) -> Vec3 {
        let q = self.turn(p);
        std::array::from_fn(|k| q[k] + self.t[k])
    }
}

/// Of the depth image, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
}

/// A round sticker, from the scanner's view.
#[derive(Clone, Copy, Debug)]
pub struct Marker {
    pub at: Vec3,
    pub normal: Vec3,
    /// Its place in the left and right infrared pictures, in full-size pixels.
    pub pixels: [[f64; 2]; 2],
}

pub struct Frame {
    /// EXStar's own number for it, from 1.
    pub id: u32,
    /// The project's space from the scanner's view.
    pub pose: Pose,
    pub lens: Lens,
    /// 0 where unknown.
    pub depth: Vec<f32>,
    /// 1 where the pixel was left out of the finished model.
    pub mask: Vec<u8>,
    pub markers: Vec<Marker>,
    /// The colour picture, only in scans with colour and not in every frame.
    pub jpeg: Option<Vec<u8>>,
}

impl Frame {
    /// The depth image as points in the project's space.
    pub fn points(&self) -> Vec<Vec3> {
        let l = &self.lens;
        let known = self.depth.iter().enumerate().filter(|(_, z)| **z > 0.0);
        known
            .map(|(i, &z)| {
                let (u, v, z) = ((i % WIDTH) as f64, (i / WIDTH) as f64, f64::from(z));
                self.pose.apply([(u - l.cx) * z / l.fx, (v - l.cy) * z / l.fy, z])
            })
            .collect()
    }
}

/// One scan. Its files share a name and differ in the ending.
#[derive(Clone, Debug)]
pub struct Project {
    /// Without the ending.
    base: PathBuf,
}

impl Project {
    /// Takes any of the scan's files.
    pub fn open(path: &Path) -> Result<Self, String> {
        if !ends_in(path, &ENDINGS) {
            return Err(format!("{}: not a file of an EXStar scan", path.display()));
        }
        if !path.is_file() {
            return Err(format!("{}: there is no such file", path.display()));
        }
        Ok(Project { base: path.with_extension("") })
    }

    pub fn file(&self, ending: &str) -> PathBuf {
        // The name itself may have dots.
        let mut path = self.base.clone().into_os_string();
        path.push(".");
        path.push(ending);
        path.into()
    }

    /// A value of the project file, such as `FRAMES` or `DIS`.
    pub fn setting(&self, name: &str) -> Result<Option<String>, String> {
        Ok(tag(&read_text(&self.file("ir_E10_prj"))?, name).map(str::to_owned))
    }

    pub fn frames(&self) -> Result<Frames, String> {
        Frames::open(&self.file("data_base"), self.lens())
    }

    pub fn model(&self) -> Result<Model, String> {
        Model::open(&self.file("data_tb"))
    }

    /// Some frames have no lens of their own. The calibration file has it for the
    /// full-size pictures, twice as large.
    fn lens(&self) -> Result<Lens, String> {
        let path = self.file("data_cm");
        let mut head = [0; 32];
        File::open(&path).and_then(|mut f| f.read_exact(&mut head)).map_err(|e| at(&path, &e))?;
        let [cx, cy, fx, fy] = std::array::from_fn(|k| f64_at(&head, 8 * k).unwrap_or(0.0) / 2.0);
        usable(Lens { fx, fy, cx, cy }).ok_or_else(|| at(&path, &"has no usable lens"))
    }
}

/// Scans that were aligned with each other.
pub struct Group {
    /// Each with the group's space from its own.
    pub scans: Vec<(Project, Pose)>,
}

impl Group {
    /// Takes a group file, or a single scan as a group of one.
    pub fn open(path: &Path) -> Result<Self, String> {
        if !ends_in(path, &[GROUP]) {
            return Ok(Group { scans: vec![(Project::open(path)?, Pose::default())] });
        }
        let text = read_text(path)?;
        let folder = path.parent().unwrap_or(Path::new(""));
        let damaged = || at(path, &"the group is damaged or unfinished");
        let list = tag(&text, "projects").ok_or_else(damaged)?;
        let mut scans = Vec::new();
        for part in list.split("<project>").skip(1) {
            let part = part.split_once("</project>").ok_or_else(damaged)?.0;
            let name = tag(part, "path").ok_or_else(damaged)?.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
            // A group lies in one folder with its scans; anything else is not EXStar's.
            if Path::new(&name).file_name().is_none_or(|n| *n != *name) {
                return Err(at(path, &format!("{name} is not the name of a scan in the same folder")));
            }
            let rt = tag(part, "rt").ok_or_else(damaged)?;
            let number = |name: String| -> Result<f64, String> {
                let value = tag(rt, &name).and_then(|v| v.parse().ok()).filter(|v: &f64| v.is_finite());
                value.ok_or_else(|| at(path, &format!("{name} is missing or not a number")))
            };
            let mut pose = Pose::default();
            for (i, row) in pose.r.iter_mut().enumerate() {
                for (j, value) in row.iter_mut().enumerate() {
                    *value = number(format!("rot{i}{j}"))?;
                }
                pose.t[i] = number(format!("tran0{i}"))?;
            }
            scans.push((Project::open(&folder.join(name))?, pose));
        }
        if scans.is_empty() {
            return Err(at(path, &"the group has no scans"));
        }
        Ok(Group { scans })
    }
}

/// The depth images of a scan, read one at a time.
pub struct Frames {
    path: PathBuf,
    file: File,
    /// For frames without their own, or why there is none.
    lens: Result<Lens, String>,
    /// Offset and size of each.
    blocks: Vec<(u64, usize)>,
    /// Why there may be more frames than could be found.
    pub problem: Option<String>,
}

impl Frames {
    fn open(path: &Path, lens: Result<Lens, String>) -> Result<Self, String> {
        let mut file = File::open(path).map_err(|e| at(path, &e))?;
        let size = file.metadata().map_err(|e| at(path, &e))?.len();
        let mut blocks = Vec::new();
        // Also a scan without frames has the space before them.
        let mut problem = (size < FIRST_FRAME).then(|| at(path, &"the start is damaged or unfinished"));
        let mut here = FIRST_FRAME;
        while here < size {
            let mut head = [0; 16];
            file.seek(SeekFrom::Start(here)).map_err(|e| at(path, &e))?;
            let length = match file.read_exact(&mut head) {
                Ok(()) if head.starts_with(b"BLOCK\x04") => u64_at(&head, 8).unwrap_or(0),
                _ => 0,
            };
            if length <= IMAGES as u64 || length > LONGEST.min(size - here) {
                problem = Some(at(path, &format!("frame {} is damaged or unfinished", blocks.len())));
                break;
            }
            blocks.push((here, length as usize));
            here += length;
        }
        Ok(Frames { path: path.to_owned(), file, lens, blocks, problem })
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn read(&mut self, index: usize) -> Result<Frame, String> {
        let &(start, length) = self
            .blocks
            .get(index)
            .ok_or_else(|| at(&self.path, &format!("there is no frame {index}, only {}", self.blocks.len())))?;
        let mut data = vec![0; length];
        self.file.seek(SeekFrom::Start(start)).and_then(|_| self.file.read_exact(&mut data)).map_err(|e| at(&self.path, &e))?;
        let (mut frame, own) = frame(&data).ok_or_else(|| at(&self.path, &format!("frame {index} is damaged")))?;
        frame.lens = own.map_or_else(|| self.lens.clone(), Ok)?;
        Ok(frame)
    }
}

/// The frame, and its lens if it has one.
fn frame(d: &[u8]) -> Option<(Frame, Option<Lens>)> {
    // Sections: 1 markers, 2 pose, 3 picture, 6 number.
    let section = |k: usize| usize::try_from(u64_at(d, 0x29 + 8 * k)?).ok()?.checked_add(SECTIONS_FROM);
    let numbers = |from: usize, step: usize| f64_at(d, from.checked_add(8 * step)?).filter(|v| v.is_finite());

    let marks = section(1)?;
    // Sections start with 1 if they are there. If not, what follows is not cleared.
    let count = match u32_at(d, marks)? {
        1 => usize::try_from(u64_at(d, marks.checked_add(4)?)?).ok()?,
        _ => 0,
    };
    if count > d.len() / MARKER {
        return None;
    }
    let mut markers = Vec::with_capacity(count);
    for k in 0..count {
        let m = marks + 12 + MARKER * k;
        markers.push(Marker {
            at: [numbers(m, 0)?, numbers(m, 1)?, numbers(m, 2)?],
            normal: [numbers(m, 3)?, numbers(m, 4)?, numbers(m, 5)?],
            pixels: [[numbers(m + 86, 0)?, numbers(m + 86, 1)?], [numbers(m + 86, 2)?, numbers(m + 86, 3)?]],
        });
    }

    let place = section(2)?;
    (u32_at(d, place)? == 1).then_some(())?;
    let place = place.checked_add(4)?;
    let mut pose = Pose::default();
    for (i, row) in pose.r.iter_mut().enumerate() {
        for (j, value) in row.iter_mut().enumerate() {
            // Stored for row vectors.
            *value = numbers(place, 3 * j + i)?;
        }
        pose.t[i] = numbers(place, 9 + i)?;
    }

    let picture = section(3)?;
    let there = u32_at(d, picture)? == 1;
    let picture = d.get(picture..section(4)?).filter(|_| there).unwrap_or_default();
    let jpeg = picture.windows(3).position(|w| w == [0xff, 0xd8, 0xff]).map(|start| picture[start..].to_vec());

    let images = d.len().checked_sub(IMAGES)?;
    let l = images.checked_sub(56)?;
    let own = usable(Lens { fx: f64_at(d, l)?, fy: f64_at(d, l + 8)?, cx: f64_at(d, l + 16)?, cy: f64_at(d, l + 24)? });
    let (depth, mask) = d[images..].split_at(PIXELS * 4);
    let frame = Frame {
        id: u32_at(d, section(6)?.checked_add(4)?)?,
        pose,
        lens: Lens { fx: 0.0, fy: 0.0, cx: 0.0, cy: 0.0 },
        depth: floats(depth).map(|z| if z > NEAREST && z.is_finite() { z } else { 0.0 }).collect(),
        mask: mask.to_vec(),
        markers,
        jpeg,
    };
    Some((frame, own))
}

/// The finished mesh EXStar made of a scan. Its parts are read when asked for: the
/// largest scans take gigabytes.
pub struct Model {
    path: PathBuf,
    file: File,
    pub points: usize,
    pub triangles: usize,
    /// Where each part starts; not all scans have every part.
    corners_at: u64,
    normals_at: Option<u64>,
    colors_at: Option<u64>,
    triangles_at: u64,
}

impl Model {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path).map_err(|e| at(path, &e))?;
        let size = file.metadata().map_err(|e| at(path, &e))?.len();
        let head = part(&mut file, size, 0, 21).unwrap_or_default();
        if !head.starts_with(b"\x03\0\0\x001.0\0\xff\xff\xff\xff\x04\0\0\0v2.") || !matches!(head[19], b'1' | b'2') {
            return Err(at(path, &"not a model of a known version"));
        }
        let mut here = 21;
        let sections = sections(&mut file, size, &mut here).ok_or_else(|| at(path, &"the model is damaged or unfinished"))?;
        let [corners, normals, colors, triangles] = sections;
        let same = |(count, start): (usize, u64)| match count {
            0 => Ok(None),
            n if n == corners.0 => Ok(Some(start)),
            _ => Err(at(path, &"the model's parts do not match")),
        };
        Ok(Model {
            path: path.to_owned(),
            file,
            points: corners.0,
            triangles: triangles.0,
            corners_at: corners.1,
            normals_at: same(normals)?,
            colors_at: same(colors)?,
            triangles_at: triangles.1,
        })
    }

    pub fn has_normals(&self) -> bool {
        self.normals_at.is_some()
    }

    pub fn has_colors(&self) -> bool {
        self.colors_at.is_some()
    }

    pub fn corners(&mut self, first: usize, count: usize) -> Result<Vec<[f32; 3]>, String> {
        self.triples(self.corners_at, self.points, first, count, f32::from_le_bytes)
    }

    pub fn normals(&mut self, first: usize, count: usize) -> Result<Vec<[f32; 3]>, String> {
        let start = self.normals_at.ok_or_else(|| at(&self.path, &"the model has no normals"))?;
        self.triples(start, self.points, first, count, f32::from_le_bytes)
    }

    /// Red, green and blue from 0 to 1.
    pub fn colors(&mut self, first: usize, count: usize) -> Result<Vec<[f32; 3]>, String> {
        let start = self.colors_at.ok_or_else(|| at(&self.path, &"the model has no colours"))?;
        self.triples(start, self.points, first, count, f32::from_le_bytes)
    }

    pub fn triangles(&mut self, first: usize, count: usize) -> Result<Vec<[u32; 3]>, String> {
        let found = self.triples(self.triangles_at, self.triangles, first, count, u32::from_le_bytes)?;
        if found.iter().flatten().any(|&i| i as usize >= self.points) {
            return Err(at(&self.path, &"a triangle uses a point that does not exist"));
        }
        Ok(found)
    }

    fn triples<T>(&mut self, start: u64, all: usize, first: usize, count: usize, read: fn([u8; 4]) -> T) -> Result<Vec<[T; 3]>, String> {
        if first.checked_add(count).is_none_or(|end| end > all) {
            return Err(at(&self.path, &format!("there are only {all} of these")));
        }
        let mut raw = vec![0; count * 12];
        let from = SeekFrom::Start(start + 12 * first as u64);
        self.file.seek(from).and_then(|_| self.file.read_exact(&mut raw)).map_err(|e| at(&self.path, &e))?;
        let values = raw.as_chunks::<4>().0.as_chunks::<3>().0;
        Ok(values.iter().map(|v| v.map(read)).collect())
    }
}

/// Count and start of the corners, normals, colours and triangles.
fn sections(file: &mut File, size: u64, here: &mut u64) -> Option<[(usize, u64); 4]> {
    fn number(file: &mut File, size: u64, here: &mut u64) -> Option<u32> {
        let value = u32_at(&part(file, size, *here, 4)?, 0)?;
        *here += 4;
        Some(value)
    }
    fn skip(size: u64, here: &mut u64, by: u64) -> Option<u64> {
        let start = *here;
        *here = here.checked_add(by).filter(|end| *end <= size)?;
        Some(start)
    }
    let mut found = [(0, 0); 4];
    for section in &mut found[..3] {
        let count = number(file, size, here)?;
        *section = (count as usize, skip(size, here, 12 * u64::from(count))?);
    }
    for _ in 0..3 {
        // Never seen in use, so what would follow is not known.
        (number(file, size, here)? == 0).then_some(())?;
    }
    // Further values per point: name, value type and size in bytes.
    let (extras, more) = (number(file, size, here)?, number(file, size, here)?);
    (extras < 100 && more == 0).then_some(())?;
    for _ in 0..extras {
        let name = number(file, size, here)?;
        skip(size, here, u64::from(name) + 8)?;
        let bytes = number(file, size, here)?;
        skip(size, here, u64::from(bytes) + 12)?;
    }
    let count = number(file, size, here)?;
    for _ in 0..4 {
        (number(file, size, here)? == 0).then_some(())?;
    }
    found[3] = (count as usize, skip(size, here, 12 * u64::from(count))?);
    Some(found)
}

fn part(file: &mut File, size: u64, start: u64, length: usize) -> Option<Vec<u8>> {
    let mut data = vec![0; length];
    (start.checked_add(length as u64)? <= size).then_some(())?;
    file.seek(SeekFrom::Start(start)).ok()?;
    file.read_exact(&mut data).ok()?;
    Some(data)
}

fn usable(l: Lens) -> Option<Lens> {
    let fine = [l.fx, l.fy, l.cx, l.cy].iter().all(|v| v.is_finite()) && l.fx > 1.0 && l.fy > 1.0;
    fine.then_some(l)
}

fn bytes_at<const N: usize>(d: &[u8], at: usize) -> Option<[u8; N]> {
    d.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    bytes_at(d, at).map(u32::from_le_bytes)
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    bytes_at(d, at).map(u64::from_le_bytes)
}

fn f64_at(d: &[u8], at: usize) -> Option<f64> {
    bytes_at(d, at).map(f64::from_le_bytes)
}

fn floats(d: &[u8]) -> impl Iterator<Item = f32> + '_ {
    d.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b))
}

fn at(path: &Path, problem: &dyn std::fmt::Display) -> String {
    format!("{}: {problem}", path.display())
}

fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| at(path, &e))
}

/// What is inside the first element of this name. EXStar's own files need no more of XML.
fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = text.find(&format!("<{name}>"))? + name.len() + 2;
    let end = text[start..].find(&format!("</{name}>"))?;
    Some(text[start..start + end].trim())
}

#[cfg(test)]
mod tests;
