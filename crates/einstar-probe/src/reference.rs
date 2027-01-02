//! Reads a model of how something should be from a file of another program: STL, OBJ, PLY or
//! 3MF, and with SolidCraft installed also its designs and STEP. Only its surface counts.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use crate::cad;
use crate::calibration::Vec3;
use crate::finish::minus;
use crate::planes::{cross, normalize};
use crate::refine::Progress;
use crate::thing::Spot;
use crate::track::dot;

/// A surface in mm, its triangles counter-clockwise seen from outside.
#[derive(Clone, Debug, Default)]
pub struct Reference {
    pub points: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    /// Every edge has a triangle on both sides.
    pub closed: bool,
    /// How long a unit of its file was taken to be, in mm.
    pub unit: f64,
    /// What its faces were designed as. Empty for files that hold only triangles.
    #[allow(dead_code)] // Until fitted shapes are checked against them.
    pub faces: Vec<cad::Face>,
}

/// How long a unit is, in mm.
pub const UNITS: [(&str, f64); 4] = [("mm", 1.0), ("cm", 10.0), ("m", 1000.0), ("inch", 25.4)];

/// A larger file, or what is packed in it, would take too much memory. An STL of this size has
/// 10 million triangles.
pub const LARGEST: u64 = 1 << 29;
/// More points or triangles than this would, too, however small the file is.
const MOST_POINTS: usize = 40_000_000;
const MOST_TRIANGLES: usize = 20_000_000;
/// No thing is larger than this or further away from 0, in mm.
const FURTHEST: f64 = 1e6;

fn few(points: usize, triangles: usize) -> Result<(), String> {
    if points > MOST_POINTS || triangles > MOST_TRIANGLES { Err("it has more than 20 million triangles. Save it with fewer".into()) } else { Ok(()) }
}

/// Whether a file can be a reference, as far as its name and size tell; its kind.
pub fn readable(file: &Path) -> Result<String, String> {
    let kind = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match kind.as_str() {
        "stl" | "obj" | "ply" | "3mf" => {}
        k if cad::KINDS.contains(&k) => _ = cad::reader(k)?,
        "iges" | "igs" => return Err("IGES cannot be read. Save the part as STL or 3MF in your CAD program, with a deviation of 0.01 mm".into()),
        _ => return Err("A reference has to be an STL, OBJ, PLY or 3MF file, or with SolidCraft installed a STEP file or a design of it".into()),
    }
    let size = std::fs::metadata(file).map_err(|e| format!("The file cannot be opened: {e}"))?.len();
    if size > LARGEST {
        return Err("The file is larger than 512 MB. Save it with fewer triangles".into());
    }
    Ok(kind)
}

/// Reads a file. `unit` is the length of its unit in mm; without it 3MF says it itself, and
/// the others count as mm. A design always does.
pub fn read(file: &Path, unit: Option<f64>, progress: Progress) -> Result<Reference, String> {
    let kind = readable(file)?;
    if cad::KINDS.contains(&kind.as_str()) {
        let design = cad::read(file, &kind, progress)?;
        return Ok(Reference { faces: design.faces, ..Reference::new(design.points, design.triangles, 1.0)? });
    }
    let data = std::fs::read(file).map_err(|e| format!("The file cannot be read: {e}"))?;
    let (points, triangles, own) = match kind.as_str() {
        "stl" => stl(&data).map(|(p, t)| (p, t, 1.0)),
        "obj" => obj(&data).map(|(p, t)| (p, t, 1.0)),
        "ply" => ply(&data).map(|(p, t)| (p, t, 1.0)),
        _ => threemf(&data),
    }
    .map_err(|e| format!("This {} file cannot be read: {e}", kind.to_uppercase()))?;
    Reference::new(points, triangles, unit.unwrap_or(own))
}

type Surface = (Vec<Vec3>, Vec<[u32; 3]>);

impl Reference {
    pub fn new(points: Vec<Vec3>, triangles: Vec<[u32; 3]>, unit: f64) -> Result<Self, String> {
        if triangles.iter().flatten().any(|&i| i as usize >= points.len()) {
            return Err("The file is damaged: a triangle has a corner that is not there".into());
        }
        // Points at the same place are one.
        let mut number: HashMap<[u64; 3], u32> = HashMap::new();
        let mut kept: Vec<Vec3> = Vec::new();
        let mut of = vec![u32::MAX; points.len()];
        let mut out = Vec::with_capacity(triangles.len());
        for t in triangles {
            let t = t.map(|i| {
                if of[i as usize] == u32::MAX {
                    // 0.0 also for -0.0.
                    let p = points[i as usize].map(|v| v * unit + 0.0);
                    of[i as usize] = *number.entry(p.map(f64::to_bits)).or_insert_with(|| {
                        kept.push(p);
                        kept.len() as u32 - 1
                    });
                }
                of[i as usize]
            });
            let [a, b, c] = t.map(|i| kept[i as usize]);
            let n = cross(minus(b, a), minus(c, a));
            if !n.iter().all(|v| v.is_finite()) {
                return Err("The file is damaged: some of its numbers are none".into());
            }
            if dot(n, n) > 0.0 {
                out.push(t);
            }
        }
        if kept.iter().flatten().any(|v| v.abs() > FURTHEST) {
            return Err("The model reaches further than 1 km. Is its file in another unit, or damaged?".into());
        }
        if out.is_empty() {
            return Err("There is no surface in the file, only points or nothing at all".into());
        }
        let mut made = Reference { points: kept, triangles: out, closed: false, unit, faces: Vec::new() };
        let mut edges: Vec<(u32, u32, bool)> = made.triangles.iter().flat_map(|&[a, b, c]| [(a, b), (b, c), (c, a)]).map(|(a, b)| (a.min(b), a.max(b), a < b)).collect();
        edges.sort_unstable();
        let lone: usize = edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).map(|same| same.len().abs_diff(2 * same.iter().filter(|e| e.2).count())).sum();
        made.closed = lone == 0;
        // Some programs turn everything inside out. An open surface does not tell.
        if made.closed && made.volume() < 0.0 {
            made.triangles.iter_mut().for_each(|t| t.swap(1, 2));
        }
        Ok(made)
    }

    /// What it encloses, in cubic mm; below 0 if it is inside out.
    fn volume(&self) -> f64 {
        let first = self.points[self.triangles[0][0] as usize];
        self.triangles.iter().map(|t| t.map(|i| minus(self.points[i as usize], first))).map(|[a, b, c]| dot(a, cross(b, c)) / 6.0).sum()
    }

    /// Its size along the three axes.
    pub fn size(&self) -> Vec3 {
        let ends = self.triangles.iter().flatten().map(|&i| self.points[i as usize]).fold([[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]], |e, p| [std::array::from_fn(|k| e[0][k].min(p[k])), std::array::from_fn(|k| e[1][k].max(p[k]))]);
        minus(ends[1], ends[0])
    }

    /// Spots all over the surface, no further apart than about `step` mm unless they would be
    /// too many.
    pub fn spots(&self, step: f64) -> Vec<Spot> {
        const MOST: f64 = 1.5e6;
        // Long thin triangles take more than their area tells.
        let most = (4.0 * MOST) as usize + 2 * self.triangles.len();
        let normal = |[a, b, c]: [Vec3; 3]| cross(minus(b, a), minus(c, a));
        let size = |v: Vec3| dot(v, v).sqrt();
        let all = || self.triangles.iter().map(|t| t.map(|i| self.points[i as usize]));
        let mut step = step.max((all().map(|t| size(normal(t)) / 2.0).sum::<f64>() / MOST).sqrt());
        loop {
            match self.spotted(step, most) {
                Some(out) => return out,
                None => step *= 2.0,
            }
        }
    }

    /// None if they are more than `most`.
    fn spotted(&self, step: f64, most_of_all: usize) -> Option<Vec<Spot>> {
        let normal = |[a, b, c]: [Vec3; 3]| cross(minus(b, a), minus(c, a));
        let size = |v: Vec3| dot(v, v).sqrt();
        let (mut out, mut left) = (Vec::new(), Vec::new());
        for t in self.triangles.iter().map(|t| t.map(|i| self.points[i as usize])) {
            let facing = normalize(normal(t));
            left.push(t);
            // In halves across the longest side until they are small.
            while let Some([a, b, c]) = left.pop() {
                if out.len() > most_of_all {
                    return None;
                }
                let long = [size(minus(b, a)), size(minus(c, b)), size(minus(a, c))];
                let most = long.into_iter().fold(0.0, f64::max);
                if most <= step {
                    out.push(Spot { at: std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0), facing });
                    continue;
                }
                let [a, b, c] = if long[0] == most { [a, b, c] } else if long[1] == most { [b, c, a] } else { [c, a, b] };
                let half = std::array::from_fn(|k| (a[k] + b[k]) / 2.0);
                left.extend([[a, half, c], [half, b, c]]);
            }
        }
        Some(out)
    }
}

fn stl(data: &[u8]) -> Result<Surface, String> {
    let count = data.get(80..84).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    let mut add = |p: [Vec3; 3]| {
        let first = points.len() as u32;
        points.extend(p);
        triangles.push([first, first + 1, first + 2]);
    };
    // Binary ones may begin with "solid", too; their length tells.
    let whole = count.is_some_and(|n| data.len() >= 84 + 50 * n && (n > 0 || data.len() == 84));
    let text = data.trim_ascii_start().starts_with(b"solid") && data.windows(5).take(4096).any(|w| w == b"facet");
    if count.is_some_and(|n| data.len() == 84 + 50 * n) || whole && !text {
        for t in data[84..].chunks_exact(50).take(count.unwrap_or(0)) {
            add(std::array::from_fn(|i| std::array::from_fn(|k| number(&t[12 + 12 * i + 4 * k..]))));
        }
        return Ok((points, triangles));
    }
    if !text {
        return Err("it is cut off or not an STL".into());
    }
    let text = String::from_utf8_lossy(data);
    let mut words = text.split_ascii_whitespace();
    let mut corners: Vec<Vec3> = Vec::new();
    while let Some(word) = words.next() {
        match word {
            "vertex" => corners.push(three(&mut words)?),
            "endfacet" => add(std::mem::take(&mut corners).try_into().map_err(|_| "a facet does not have three corners")?),
            _ => {}
        }
    }
    if corners.is_empty() { Ok((points, triangles)) } else { Err("it is cut off".into()) }
}

fn number(b: &[u8]) -> f64 {
    f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn three<'a>(words: &mut impl Iterator<Item = &'a str>) -> Result<Vec3, String> {
    let mut p = [0.0; 3];
    for v in &mut p {
        let word = words.next().ok_or("it is cut off")?;
        *v = word.parse().map_err(|_| format!("\"{}\" is no number", short(word)))?;
    }
    Ok(p)
}

fn short(word: &str) -> String {
    word.chars().take(20).collect()
}

/// Faces with any number of corners, on their way to triangles.
#[derive(Default)]
struct Faces {
    triangles: Vec<[u32; 3]>,
    /// The corners of those with more than three, one after the other, and where each ends.
    corners: Vec<u32>,
    ends: Vec<usize>,
}

impl Faces {
    fn add(&mut self, corners: &[u32]) -> Result<(), String> {
        match corners {
            [] | [_] | [_, _] => {}
            [a, b, c] => self.triangles.push([*a, *b, *c]),
            more => {
                self.corners.extend(more);
                self.ends.push(self.corners.len());
            }
        }
        few(0, self.triangles.len() + self.corners.len())
    }

    /// Cuts them into triangles, once all points are known.
    fn cut(mut self, points: &[Vec3]) -> Result<Vec<[u32; 3]>, String> {
        // So many looks at a point; only a file made to take long needs more.
        let (mut from, mut looks) = (0, 2_000_000_000_u64);
        for end in self.ends {
            let corners = &self.corners[from..end];
            from = end;
            let p = corners.iter().map(|&i| points.get(i as usize).copied()).collect::<Option<Vec<_>>>().ok_or("a face has a corner that is not there")?;
            cut_up(&p, &mut looks, |t| self.triangles.push(t.map(|i| corners[i])))?;
        }
        Ok(self.triangles)
    }
}

/// Cuts a flat polygon into triangles. One with a notch must not get surface across it.
fn cut_up(p: &[Vec3], looks: &mut u64, mut out: impl FnMut([usize; 3])) -> Result<(), String> {
    let n = p.len();
    let way = (1..n - 1).map(|i| cross(minus(p[i], p[0]), minus(p[i + 1], p[0]))).fold([0.0; 3], |s: Vec3, c| std::array::from_fn(|k| s[k] + c[k]));
    // Seen along the axis it faces most, counter-clockwise.
    let axis = (0..3).max_by(|&a, &b| way[a].abs().total_cmp(&way[b].abs())).unwrap_or(0);
    let (u, v) = if way[axis] > 0.0 { ((axis + 1) % 3, (axis + 2) % 3) } else { ((axis + 2) % 3, (axis + 1) % 3) };
    let flat: Vec<[f64; 2]> = p.iter().map(|p| [p[u], p[v]]).collect();
    let turn = |a: usize, b: usize, c: usize| (flat[b][0] - flat[a][0]) * (flat[c][1] - flat[a][1]) - (flat[b][1] - flat[a][1]) * (flat[c][0] - flat[a][0]);
    // What counts as straight on.
    let least = 1e-9 * way[axis].abs();
    if (0..n).all(|i| turn(i, (i + 1) % n, (i + 2) % n) >= -least) {
        (2..n).for_each(|i| out([0, i - 1, i]));
        return Ok(());
    }
    let mut left: Vec<usize> = (0..n).collect();
    // Corners that stick out are cut off as long as nothing else of the polygon is there; flat
    // ones only when there are no others.
    let (mut at, mut missed, mut flat_too) = (0, 0, false);
    while left.len() > 3 {
        let m = left.len();
        let [a, b, c] = [at % m, (at + 1) % m, (at + 2) % m].map(|k| left[k]);
        let size = turn(a, b, c);
        let mut clear = size > least || flat_too && size >= -least;
        if clear && size > least {
            *looks = looks.checked_sub(m as u64).ok_or("its faces have too many corners. Save it with triangles")?;
            clear = !left.iter().any(|&i| ![a, b, c].iter().any(|&k| flat[k] == flat[i]) && turn(a, b, i) >= 0.0 && turn(b, c, i) >= 0.0 && turn(c, a, i) >= 0.0);
        } else {
            *looks = looks.checked_sub(1).ok_or("its faces have too many corners. Save it with triangles")?;
        }
        if clear {
            out([a, b, c]);
            left.remove((at + 1) % m);
            (missed, flat_too) = (0, false);
            at %= m - 1;
        } else {
            at = (at + 1) % m;
            missed += 1;
            if missed > m {
                if flat_too {
                    return Err("one of its faces crosses itself. Save it with triangles".into());
                }
                (missed, flat_too) = (0, true);
            }
        }
    }
    out([left[0], left[1], left[2]]);
    Ok(())
}

fn obj(data: &[u8]) -> Result<Surface, String> {
    let text = String::from_utf8_lossy(data);
    let (mut points, mut faces, mut corners) = (Vec::new(), Faces::default(), Vec::new());
    // A line that ends in \ goes on.
    let text = if text.contains("\\\n") || text.contains("\\\r\n") { text.replace("\\\r\n", " ").replace("\\\n", " ").into() } else { text };
    for line in text.lines() {
        let mut words = line.split_ascii_whitespace();
        match words.next() {
            Some("v") => {
                points.push(three(&mut words)?);
                few(points.len(), 0)?;
            }
            Some("f") => {
                corners.clear();
                for word in words.take_while(|w| !w.starts_with('#')) {
                    let i: i64 = word.split('/').next().and_then(|i| i.parse().ok()).ok_or_else(|| format!("\"{}\" is no corner", short(word)))?;
                    // Below 0 they count back from the last one.
                    let i = if i < 0 { points.len() as i64 + i } else { i - 1 };
                    corners.push(u32::try_from(i).map_err(|_| "a face has a corner that is not there")?);
                }
                faces.add(&corners)?;
            }
            _ => {}
        }
    }
    let triangles = faces.cut(&points)?;
    Ok((points, triangles))
}

/// The kinds of numbers in a PLY file and how many bytes they have.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Whole(usize, bool),
    Real(usize),
}

impl Kind {
    fn named(name: &str) -> Result<Self, String> {
        Ok(match name {
            "char" | "int8" => Kind::Whole(1, true),
            "uchar" | "uint8" => Kind::Whole(1, false),
            "short" | "int16" => Kind::Whole(2, true),
            "ushort" | "uint16" => Kind::Whole(2, false),
            "int" | "int32" => Kind::Whole(4, true),
            "uint" | "uint32" => Kind::Whole(4, false),
            "float" | "float32" => Kind::Real(4),
            "double" | "float64" => Kind::Real(8),
            _ => return Err(format!("it has an unknown kind of number, {}", short(name))),
        })
    }

    fn read(self, data: &mut &[u8], large_first: bool) -> Result<f64, String> {
        let (Kind::Whole(n, _) | Kind::Real(n)) = self;
        let (now, rest) = data.split_at_checked(n).ok_or("it is cut off")?;
        *data = rest;
        // To the end of eight bytes, the smallest first.
        let mut b = [0u8; 8];
        (0..n).for_each(|i| b[i] = now[if large_first { n - 1 - i } else { i }]);
        let bits = u64::from_le_bytes(b);
        Ok(match self {
            Kind::Real(4) => f64::from(f32::from_bits(bits as u32)),
            Kind::Real(_) => f64::from_bits(bits),
            Kind::Whole(n, true) => {
                let up = 64 - 8 * n as u32;
                ((bits << up) as i64 >> up) as f64
            }
            Kind::Whole(..) => bits as f64,
        })
    }
}

fn ply(data: &[u8]) -> Result<Surface, String> {
    let end = data.windows(10).take(1 << 16).position(|w| w == b"end_header").ok_or("its beginning is missing")?;
    let head = String::from_utf8_lossy(&data[..end]);
    let after = data[end..].iter().position(|&b| b == b'\n').ok_or("it is cut off")?;
    let mut rest = &data[end + after + 1..];
    // Name, how many, and of each the kind of number and for lists the one that tells how many.
    type Property = (String, Kind, Option<Kind>);
    let (mut format, mut elements): (_, Vec<(String, usize, Vec<Property>)>) = (String::new(), Vec::new());
    for line in head.lines() {
        let words: Vec<&str> = line.split_ascii_whitespace().collect();
        match words[..] {
            ["format", kind, ..] => format = kind.into(),
            ["element", name, count] => elements.push((name.into(), count.parse().map_err(|_| "its beginning is damaged")?, Vec::new())),
            ["property", "list", count, kind, name] => elements.last_mut().ok_or("its beginning is damaged")?.2.push((name.into(), Kind::named(kind)?, Some(Kind::named(count)?))),
            ["property", kind, name] => elements.last_mut().ok_or("its beginning is damaged")?.2.push((name.into(), Kind::named(kind)?, None)),
            _ => {}
        }
    }
    let text = format == "ascii";
    if !text && format != "binary_little_endian" && format != "binary_big_endian" {
        return Err("it is written in an unknown way".into());
    }
    let words = if text { String::from_utf8_lossy(rest) } else { "".into() };
    let mut words = words.split_ascii_whitespace();
    let mut next = |kind: Kind| -> Result<f64, String> {
        if text {
            let word = words.next().ok_or("it is cut off")?;
            word.parse().map_err(|_| format!("\"{}\" is no number", short(word)))
        } else {
            kind.read(&mut rest, format == "binary_big_endian")
        }
    };
    let (mut points, mut faces, mut corners) = (Vec::new(), Faces::default(), Vec::new());
    for (name, count, properties) in &elements {
        if properties.is_empty() {
            continue;
        }
        for _ in 0..*count {
            let mut p = [f64::NAN; 3];
            corners.clear();
            for (property, kind, list) in properties {
                let many = if let Some(count) = list { next(*count)? as usize } else { 1 };
                let ours = name == "face" && (property == "vertex_indices" || property == "vertex_index");
                for _ in 0..many {
                    let v = next(*kind)?;
                    if ours {
                        few(0, corners.len())?;
                        corners.push(if v >= 0.0 { v as u32 } else { u32::MAX });
                    } else if let (true, Some(k)) = (name == "vertex", ["x", "y", "z"].iter().position(|n| n == property)) {
                        p[k] = v;
                    }
                }
            }
            match name.as_str() {
                "vertex" => {
                    points.push(p);
                    few(points.len(), 0)?;
                }
                "face" => faces.add(&corners)?,
                _ => {}
            }
        }
    }
    let triangles = faces.cut(&points)?;
    Ok((points, triangles))
}

/// The files in a zip whose names end like this.
fn unzip(data: &[u8], ending: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    let broken = "it is damaged or cut off";
    let n2 = |at: usize| data.get(at..at + 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]]))).ok_or(broken);
    let n4 = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or(broken);
    // The list of files is at the end, before a comment of at most 64 KB.
    let from = data.len().saturating_sub(22 + 65_535);
    let end = data[from..].windows(4).rposition(|w| w == b"PK\x05\x06").ok_or(broken)? + from;
    let (count, mut at) = (n2(end + 10)?, n4(end + 16)?);
    let mut out = Vec::new();
    let mut room = LARGEST;
    for _ in 0..count {
        if n4(at)? != 0x0201_4b50 {
            return Err(broken.into());
        }
        let (flags, method, packed, name, extra, comment, file) = (n2(at + 8)?, n2(at + 10)?, n4(at + 20)?, n2(at + 28)?, n2(at + 30)?, n2(at + 32)?, n4(at + 42)?);
        let path = String::from_utf8_lossy(data.get(at + 46..at + 46 + name).ok_or(broken)?).replace('\\', "/");
        at += 46 + name + extra + comment;
        if !path.to_lowercase().ends_with(ending) {
            continue;
        }
        if flags & 1 != 0 {
            return Err("it is locked with a password".into());
        }
        if packed == u32::MAX as usize || file == u32::MAX as usize {
            return Err("it is too large".into());
        }
        let start = file + 30 + n2(file + 26)? + n2(file + 28)?;
        let packed = data.get(start..start + packed).ok_or(broken)?;
        let mut plain = Vec::new();
        match method {
            0 => plain.extend(packed),
            8 => {
                flate2::read::DeflateDecoder::new(packed).take(room).read_to_end(&mut plain).map_err(|_| broken)?;
            }
            _ => return Err("it is packed in an unknown way".into()),
        }
        room = room.saturating_sub(plain.len() as u64);
        if room == 0 {
            return Err("it is too large".into());
        }
        out.push((path.trim_start_matches('/').to_string(), plain));
    }
    Ok(out)
}

/// The tags of an XML file one after the other, without the spaces before their names. Closing
/// ones begin with a slash. What is between tags does not matter here.
fn tags(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        loop {
            rest = &rest[rest.find('<')? + 1..];
            if let Some(comment) = rest.strip_prefix("!--") {
                rest = &comment[comment.find("-->")? + 3..];
                continue;
            }
            let end = rest.find('>')?;
            let tag = &rest[..end];
            rest = &rest[end + 1..];
            let (name, more) = tag.split_at(tag.find(|c: char| c.is_ascii_whitespace() || c == '/' && !tag.starts_with('/')).unwrap_or(tag.len()));
            let (close, name) = name.strip_prefix('/').map_or((false, name), |n| (true, n));
            let plain = name.rsplit(':').next().unwrap_or(name);
            return Some((if close { &tag[..0] } else { plain }, if close { plain } else { more }));
        }
    })
}

/// What an attribute says, whatever prefix it has.
fn told<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = attributes;
    loop {
        let (before, after) = rest.split_once('=')?;
        let after = after.trim_ascii_start();
        let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let (value, next) = after[1..].split_once(quote)?;
        if before.trim_ascii().rsplit(|c: char| c == ':' || c.is_ascii_whitespace()).next() == Some(name) {
            return Some(value);
        }
        rest = next;
    }
}

/// Four rows of three, as 3MF writes how a part is placed. Points are rows, too.
type Placed = [[f64; 3]; 4];

const AS_IT_IS: Placed = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]];

fn placed(attributes: &str) -> Result<Placed, String> {
    let Some(text) = told(attributes, "transform") else { return Ok(AS_IT_IS) };
    let v: Vec<f64> = text.split_ascii_whitespace().filter_map(|v| v.parse().ok()).collect();
    if v.len() != 12 {
        return Err("a part is placed in an unknown way".into());
    }
    Ok(std::array::from_fn(|i| std::array::from_fn(|k| v[3 * i + k])))
}

fn put(m: &Placed, p: Vec3) -> Vec3 {
    std::array::from_fn(|k| p[0] * m[0][k] + p[1] * m[1][k] + p[2] * m[2][k] + m[3][k])
}

/// A part, and the parts it is put together of.
#[derive(Default)]
struct Part {
    points: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    parts: Vec<((String, String), Placed)>,
}

fn threemf(data: &[u8]) -> Result<(Vec<Vec3>, Vec<[u32; 3]>, f64), String> {
    let files = unzip(data, ".model")?;
    let mut parts: HashMap<(String, String), Part> = HashMap::new();
    let (mut items, mut unit) = (Vec::new(), 1.0);
    for (path, file) in &files {
        let text = String::from_utf8_lossy(file);
        let mut now: Option<((String, String), Part)> = None;
        let elsewhere = |attributes: &str| told(attributes, "path").map_or(path.clone(), |p| p.trim_start_matches('/').to_string());
        let whole = |attributes: &str, name: &str| told(attributes, name).and_then(|v| v.trim_ascii().parse::<u32>().ok()).ok_or("a triangle is damaged");
        for (name, more) in tags(&text) {
            match name {
                "model" => {
                    // The one that says what to build also has the unit; the others are the same.
                    unit = match told(more, "unit").unwrap_or("millimeter") {
                        "micron" => 0.001,
                        "centimeter" => 10.0,
                        "inch" => 25.4,
                        "foot" => 304.8,
                        "meter" => 1000.0,
                        _ => 1.0,
                    };
                }
                "object" => now = Some(((path.clone(), told(more, "id").unwrap_or_default().into()), Part::default())),
                "" if more == "object" => parts.extend(now.take()),
                "vertex" => {
                    if let Some((_, part)) = &mut now {
                        let mut p = [0.0; 3];
                        for (v, name) in p.iter_mut().zip(["x", "y", "z"]) {
                            *v = told(more, name).and_then(|t| t.trim_ascii().parse().ok()).ok_or("a point is damaged")?;
                        }
                        part.points.push(p);
                    }
                }
                "triangle" => {
                    if let Some((_, part)) = &mut now {
                        part.triangles.push([whole(more, "v1")?, whole(more, "v2")?, whole(more, "v3")?]);
                    }
                }
                "component" => {
                    if let Some((_, part)) = &mut now {
                        part.parts.push(((elsewhere(more), told(more, "objectid").unwrap_or_default().into()), placed(more)?));
                    }
                }
                "item" => items.push(((elsewhere(more), told(more, "objectid").unwrap_or_default().to_string()), placed(more)?)),
                _ => {}
            }
        }
    }
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    // Parts within parts, how deep, and how each is placed, the innermost first.
    let mut left: Vec<((String, String), Vec<Placed>)> = items.into_iter().map(|(of, m)| (of, vec![m])).collect();
    let mut count = 0;
    while let Some((of, places)) = left.pop() {
        let part = parts.get(&of).ok_or("a part is missing")?;
        count += 1;
        if places.len() > 16 || count + left.len() + part.parts.len() > 100_000 {
            return Err("it is put together of too many parts".into());
        }
        few(points.len() + part.points.len(), triangles.len() + part.triangles.len())?;
        let first = points.len() as u32;
        points.extend(part.points.iter().map(|&p| places.iter().fold(p, |p, m| put(m, p))));
        let mirrored = places.iter().filter(|m| dot(m[0], cross(m[1], m[2])) < 0.0).count() % 2 == 1;
        if part.triangles.iter().flatten().any(|&i| i as usize >= part.points.len()) {
            return Err("a triangle has a corner that is not there".into());
        }
        triangles.extend(part.triangles.iter().map(|t| t.map(|i| i + first)).map(|[a, b, c]| if mirrored { [a, c, b] } else { [a, b, c] }));
        left.extend(part.parts.iter().map(|(of, m)| (of.clone(), std::iter::once(*m).chain(places.iter().copied()).collect())));
    }
    Ok((points, triangles, unit))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box as quads, counter-clockwise from outside.
    const QUADS: [[usize; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];

    fn corners() -> Vec<Vec3> {
        (0..8).map(|i| [f64::from(i & 1) * 10.0, f64::from(i >> 1 & 1) * 20.0, f64::from(i >> 2 & 1) * 30.0]).collect()
    }

    fn triangles() -> Vec<[u32; 3]> {
        QUADS.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).map(|t| t.map(|i| i as u32)).collect()
    }

    fn read_as(kind: &str, data: &[u8], unit: Option<f64>) -> Result<Reference, String> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let file = std::env::temp_dir().join(format!("einstar-reference-{}-{}.{kind}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::write(&file, data).unwrap();
        let r = read(&file, unit, &mut |_, _| true);
        std::fs::remove_file(&file).unwrap();
        r
    }

    fn is_the_box(r: &Reference, scale: f64) {
        assert_eq!((r.points.len(), r.triangles.len(), r.closed), (8, 12, true));
        assert!((r.volume() - 6000.0 * scale.powi(3)).abs() < 1e-3 * scale.powi(3), "{}", r.volume());
        assert!(minus(r.size(), [10.0 * scale, 20.0 * scale, 30.0 * scale]).iter().all(|v| v.abs() < 1e-4 * scale));
    }

    #[test]
    fn every_kind_of_file_gives_the_same_surface() {
        let (p, t) = (corners(), triangles());
        let mut binary = vec![0u8; 80];
        binary[..5].copy_from_slice(b"solid");
        binary.extend(12u32.to_le_bytes());
        for t in &t {
            binary.extend([0u8; 12]);
            t.iter().flat_map(|&i| p[i as usize]).for_each(|v| binary.extend((v as f32).to_le_bytes()));
            binary.extend([0u8; 2]);
        }
        is_the_box(&read_as("stl", &binary, None).unwrap(), 1.0);
        is_the_box(&read_as("STL", &binary, Some(25.4)).unwrap(), 25.4);
        assert!(read_as("stl", &binary[..400], None).is_err());

        let line = |v: &Vec3| format!("{} {} {}", v[0], v[1], v[2]);
        let facets: String = t.iter().map(|t| format!("facet normal 0 0 0\n outer loop\n{} endloop\nendfacet\n", t.iter().map(|&i| format!("  vertex {}\n", line(&p[i as usize]))).collect::<String>())).collect();
        is_the_box(&read_as("stl", format!("solid box\n{facets}endsolid box\n").as_bytes(), None).unwrap(), 1.0);

        let points: String = p.iter().map(|v| format!("v {} 0.5 0.5 0.5\n", line(v))).collect();
        let faces: String = QUADS.iter().map(|q| format!("f {}//1 {}//1 {}//1 {}//1\n", q[0] + 1, q[1] + 1, q[2] + 1, q[3] + 1)).collect();
        is_the_box(&read_as("obj", format!("# a box\n{points}{faces}").as_bytes(), None).unwrap(), 1.0);
        let back: String = QUADS.iter().map(|q| format!("f {} {} \\\n {} {}\n", q[0] as i32 - 8, q[1] as i32 - 8, q[2] as i32 - 8, q[3] as i32 - 8)).collect();
        is_the_box(&read_as("obj", format!("{points}{back}").as_bytes(), None).unwrap(), 1.0);

        let head = |format: &str| format!("ply\nformat {format} 1.0\ncomment x\nelement vertex 8\nproperty double x\nproperty uchar red\nproperty float y\nproperty float z\nelement face 6\nproperty list uchar int vertex_indices\nproperty short flags\nend_header\n");
        let rows: String = p.iter().map(|v| format!("{} 7 {} {}\n", v[0], v[1], v[2])).chain(QUADS.iter().map(|q| format!("4 {} {} {} {} -1\n", q[0], q[1], q[2], q[3]))).collect();
        is_the_box(&read_as("ply", (head("ascii") + &rows).as_bytes(), None).unwrap(), 1.0);
        for large_first in [false, true] {
            let mut out = head(if large_first { "binary_big_endian" } else { "binary_little_endian" }).into_bytes();
            let mut put = |b: &[u8]| if large_first { out.extend(b.iter().rev()) } else { out.extend(b) };
            for v in &p {
                put(&v[0].to_le_bytes());
                put(&[7]);
                put(&(v[1] as f32).to_le_bytes());
                put(&(v[2] as f32).to_le_bytes());
            }
            for q in &QUADS {
                put(&[4]);
                q.iter().for_each(|&i| put(&(i as i32).to_le_bytes()));
                put(&(-1i16).to_le_bytes());
            }
            is_the_box(&read_as("ply", &out, None).unwrap(), 1.0);
            assert!(read_as("ply", &out[..out.len() - 9], None).unwrap_err().contains("cut off"));
        }
    }

    #[test]
    fn reads_3mf_with_parts_units_and_places() {
        let points: String = corners().iter().map(|v| format!("<vertex x=\"{}\" y='{}' z=\"{}\" />", v[0], v[1], v[2])).collect();
        let faces: String = triangles().iter().map(|t| format!("<m:triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"/>", t[0], t[1], t[2])).collect();
        let model = |build: &str| format!("<?xml version=\"1.0\"?><!-- <object id=\"1\"> --><model unit=\"centimeter\" xmlns=\"x\"><resources><object id=\"1\" type=\"model\"><mesh><vertices>{points}</vertices><triangles>{faces}</triangles></mesh></object>\
             <object id=\"2\"><components><component objectid=\"1\" transform=\"-1 0 0 0 1 0 0 0 1 0 0 0\"/></components></object></resources><build>{build}</build></model>");
        // Mirrored, moved and in cm.
        let r = read_as("3mf", &packed(&model("<item objectid=\"2\" transform=\"1 0 0 0 1 0 0 0 1 5 6 7\"/>")), None).unwrap();
        is_the_box(&r, 10.0);
        let low = r.points.iter().fold([f64::MAX; 3], |l, p| std::array::from_fn(|k| l[k].min(p[k])));
        assert_eq!(low, [-50.0, 60.0, 70.0]);
        // Two of them, and a part that has itself as a part.
        assert_eq!(read_as("3mf", &packed(&model("<item objectid=\"1\"/><item objectid=\"1\" transform=\"1 0 0 0 1 0 0 0 1 50 0 0\"/>")), None).unwrap().triangles.len(), 24);
        assert!(read_as("3mf", &packed(&model("<item objectid=\"1\"/>").replace("component objectid=\"1\"", "component objectid=\"2\"").replace("<item objectid=\"1\"", "<item objectid=\"2\"")), None).is_err());
        assert!(read_as("3mf", &packed(&model("<item objectid=\"9\"/>")), None).is_err());
        let whole = packed(&model("<item objectid=\"1\"/>"));
        assert!((0..whole.len()).step_by(37).all(|n| read_as("3mf", &whole[..n], None).is_err()));
    }

    fn packed(text: &str) -> Vec<u8> {
        crate::export::zip(&[("[Content_Types].xml", b"x"), ("3D/3dmodel.model", text.as_bytes())]).unwrap()
    }

    #[test]
    fn what_would_take_too_much_is_refused() {
        // 15 levels of ten parts each would be a surface of 10^15 parts.
        let mut text = String::from("<model><resources><object id=\"0\"><mesh><vertices/><triangles/></mesh></object>");
        for k in 1..16 {
            text += &format!("<object id=\"{k}\"><components>{}</components></object>", format!("<component objectid=\"{}\"/>", k - 1).repeat(10));
        }
        text += "</resources><build><item objectid=\"15\"/></build></model>";
        assert!(read_as("3mf", &packed(&text), None).err().unwrap().contains("too many parts"));
        // One corner far away.
        let far = |x: f64| Reference::new(vec![[0.0; 3], [x, 0.0, 0.0], [0.0, 1.0, 0.0]], vec![[0, 1, 2]], 1.0);
        assert!(far(1e12).err().unwrap().contains("1 km"));
        assert!(far(1e6).unwrap().spots(0.01).len() < 12_000_000);
    }

    #[test]
    fn faces_with_a_notch_stay_open_there() {
        // A U, 3 wide and high, seen from both sides and lying in different ways.
        let u = [[0, 0], [3, 0], [3, 3], [2, 3], [2, 1], [1, 1], [1, 3], [0, 3]];
        for first in 0..8 {
            for (turned, axes) in [(false, [0, 1, 2]), (true, [0, 1, 2]), (false, [1, 2, 0]), (true, [2, 0, 1])] {
                let mut p: Vec<Vec3> = (0..8).map(|i| u[(i + first) % 8]).map(|[x, y]| { let mut p = [5.0; 3]; (p[axes[0]], p[axes[1]]) = (f64::from(x), f64::from(y)); p }).collect();
                if turned {
                    p.reverse();
                }
                let mut made = Vec::new();
                cut_up(&p, &mut 1000, |t| made.push(t.map(|i| p[i]))).unwrap();
                let (mut all, side) = (0.0, if turned { -1.0 } else { 1.0 });
                for [a, b, c] in made {
                    let size = cross(minus(b, a), minus(c, a))[axes[2]] * side / 2.0;
                    let middle = [0, 1].map(|k| (a[axes[k]] + b[axes[k]] + c[axes[k]]) / 3.0);
                    assert!(size >= 0.0 && !(middle[0] > 1.0 && middle[0] < 2.0 && middle[1] > 1.0), "{first} {turned} {axes:?}");
                    all += size;
                }
                assert!((all - 7.0).abs() < 1e-9);
            }
        }
        assert!(cut_up(&u.map(|[x, y]| [f64::from(x), f64::from(y), 0.0]), &mut 5, |_| ()).is_err());
    }

    #[test]
    fn what_is_wrong_is_said() {
        assert!(read_as("step", b"x", None).err().unwrap().contains("STL"));
        assert!(read_as("txt", b"x", None).is_err());
        assert!(read_as("obj", b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 4\n", None).err().unwrap().contains("not there"));
        assert!(read_as("obj", b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 0\n", None).is_err());
        assert!(read_as("obj", b"v 0 0 0\nv 1 0 0\n", None).err().unwrap().contains("no surface"));
        assert!(read_as("obj", b"v nan 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n", None).err().unwrap().contains("damaged"));
        // Inside out is put right when it is closed.
        let turned = triangles().into_iter().map(|[a, b, c]| [a, c, b]).collect();
        is_the_box(&Reference::new(corners(), turned, 1.0).unwrap(), 1.0);
    }

    #[test]
    fn spots_cover_all_of_it() {
        let r = Reference::new(corners(), triangles(), 1.0).unwrap();
        let spots = r.spots(1.0);
        // 2200 square mm.
        assert!((4000..20_000).contains(&spots.len()), "{}", spots.len());
        let middle = [5.0, 10.0, 15.0];
        assert!(spots.iter().all(|s| dot(minus(s.at, middle), s.facing) > 4.9));
        for side in &r.triangles {
            // Every place on it has one near.
            for (u, v) in [(0.1, 0.1), (0.8, 0.1), (0.1, 0.8), (0.33, 0.33), (0.5, 0.45)] {
                let [a, b, c] = side.map(|i| r.points[i as usize]);
                let p: Vec3 = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * u + (c[k] - a[k]) * v);
                let near = spots.iter().map(|s| minus(s.at, p)).map(|d| dot(d, d).sqrt()).fold(f64::MAX, f64::min);
                assert!(near < 0.7, "{near}");
            }
        }
    }
}
