//! Model files for other programs: GLB and OBJ with a picture on the surface, 3MF for printing.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::bake::{self, Baked, Shape};
use crate::calibration::{mul, Vec3};
use crate::finish::Finish;
use crate::commands::{FORMATS, KINDS};
use crate::frames::{self, Notes, Recording};
use crate::live::{self, Job, Shared};
use crate::parts::{self, Model};
use crate::gpu::Card;
use crate::make::Made;
use crate::mesh::{direction, root, Mesh};
use crate::planes::cross;
use crate::refine::{self, STOPPED};
use crate::scan::{Scan, RANGE};
use crate::track::{dot, Pose};

/// One file or several that belong together, by their endings. The first is the one to open.
pub type Files = Vec<(&'static str, Vec<u8>)>;

/// A mesh as plain numbers.
pub struct Plain {
    /// In the space of the frames' places.
    points: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[u8; 3]>,
    triangles: Vec<[u32; 3]>,
}

impl Plain {
    pub fn new(mesh: &Mesh, spacing: f64) -> Self {
        Plain {
            points: mesh.positions(spacing).into_iter().map(|p| p.map(|v| v as f32)).collect(),
            normals: mesh.corners.iter().map(direction).collect(),
            colors: mesh.corners.iter().map(|c| { let [r, g, b, _] = c[2].to_le_bytes(); [r, g, b] }).collect(),
            triangles: mesh.triangles.clone(),
        }
    }

    pub fn shape(&self) -> Shape<'_> {
        Shape { points: &self.points, colors: &self.colors, triangles: &self.triangles }
    }

    fn colored(&self) -> bool {
        self.colors.iter().any(|c| *c != [0; 3])
    }
}

fn jpeg(baked: &Baked) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, 93);
    // Without this, colours run over from one piece into the next.
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
    encoder.encode(&baked.rgb, baked.size.0 as u16, baked.size.1 as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| format!("the picture could not be made: {e}"))?;
    Ok(out)
}

/// The first line of our materials, to know files we wrote from others.
const OURS: &str = "# Einstar Scan";

/// Whether the material and picture beside this OBJ can be replaced: there are none, or they
/// come from an earlier export. Without this OBJ they belong to another one, such as
/// "a_b.obj" for "a b.obj", or one that got a new name.
pub fn replaceable(obj: &Path) -> bool {
    let (material, picture) = (beside(obj, "mtl"), beside(obj, "jpg"));
    !material.exists() && !picture.exists() || obj.exists() && std::fs::read(material).is_ok_and(|m| m.starts_with(OURS.as_bytes()))
}

/// OBJ with its material and picture, which are found by `name`.
pub fn obj(plain: &Plain, level: &Pose, baked: &Baked, name: &str) -> Result<Files, String> {
    // Not every program can handle spaces in these names.
    let name: String = name.chars().map(|c| if c.is_whitespace() { '_' } else { c }).collect();
    let mut out = Vec::with_capacity(plain.points.len() * 120);
    let line = "writing to memory";
    writeln!(out, "# millimetres\nmtllib {name}.mtl\no scan").expect(line);
    for p in &plain.points {
        let [x, y, z] = level.apply(p.map(f64::from));
        writeln!(out, "v {x:.3} {y:.3} {z:.3}").expect(line);
    }
    for n in &plain.normals {
        let [i, j, k] = mul(&level.r, n.map(f64::from));
        writeln!(out, "vn {i:.3} {j:.3} {k:.3}").expect(line);
    }
    for ([u, v], _) in &baked.places {
        // OBJ counts from the bottom.
        writeln!(out, "vt {u:.6} {:.6}", 1.0 - v).expect(line);
    }
    writeln!(out, "usemtl scan\ns 1").expect(line);
    for (t, c) in plain.triangles.iter().zip(&baked.corners) {
        let ([a, b, c], [i, j, k]) = (t.map(|v| v + 1), c.map(|v| v + 1));
        writeln!(out, "f {a}/{i}/{a} {b}/{j}/{b} {c}/{k}/{c}").expect(line);
    }
    let material = format!("{OURS}\nnewmtl scan\nKa 1.000 1.000 1.000\nKd 1.000 1.000 1.000\nKs 0.000 0.000 0.000\nd 1.0\nillum 1\nmap_Kd {name}.jpg\n");
    Ok(vec![("obj", out), ("mtl", material.into_bytes()), ("jpg", jpeg(baked)?)])
}

/// GLB, the one-file form of glTF 2.0: in metres and with y up, as that asks for. With a
/// picture or else with a colour for every point.
pub fn glb(plain: &Plain, level: &Pose, baked: Option<&Baked>) -> Result<Vec<u8>, String> {
    let turned = |[x, y, z]: [f64; 3]| [x as f32, z as f32, -y as f32];
    // Where the picture is cut, a point is there once for every piece.
    let used: Vec<u32> = match baked {
        Some(b) => b.places.iter().map(|p| p.1).collect(),
        None => (0..plain.points.len() as u32).collect(),
    };
    let points: Vec<[f32; 3]> = used.iter().map(|&i| turned(level.apply(plain.points[i as usize].map(f64::from)).map(|v| v / 1000.0))).collect();
    let (low, high) = points.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(l, h), p| (std::array::from_fn(|k| l[k].min(p[k])), std::array::from_fn(|k| h[k].max(p[k]))));
    let mut data: Vec<u8> = Vec::new();
    let (mut views, mut accessors) = (Vec::new(), Vec::new());
    let mut add = |bytes: Vec<u8>, target: Option<u32>, kind: Value| -> usize {
        let mut view = json!({ "buffer": 0, "byteOffset": data.len(), "byteLength": bytes.len() });
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        data.extend(bytes);
        data.resize(data.len().next_multiple_of(4), 0);
        views.push(view);
        if !kind.is_null() {
            let mut kind = kind;
            kind["bufferView"] = json!(views.len() - 1);
            accessors.push(kind);
            return accessors.len() - 1;
        }
        views.len() - 1
    };
    const FLOAT: u32 = 5126;
    const CORNERS: Option<u32> = Some(34962);
    let bytes = |v: &[[f32; 3]]| -> Vec<u8> { v.iter().flatten().flat_map(|v| v.to_le_bytes()).collect() };
    let mut attributes = json!({});
    attributes["POSITION"] = json!(add(bytes(&points), CORNERS, json!({ "componentType": FLOAT, "count": points.len(), "type": "VEC3", "min": low, "max": high })));
    // These have to be exactly one long.
    let normals: Vec<[f32; 3]> = used
        .iter()
        .map(|&i| {
            let n = mul(&level.r, plain.normals[i as usize].map(f64::from));
            let long = dot(n, n).sqrt();
            turned(if long > 1e-9 { n.map(|v| v / long) } else { [0.0, 0.0, 1.0] })
        })
        .collect();
    attributes["NORMAL"] = json!(add(bytes(&normals), CORNERS, json!({ "componentType": FLOAT, "count": points.len(), "type": "VEC3" })));
    let mut material = json!({ "name": "scan", "doubleSided": true, "pbrMetallicRoughness": { "metallicFactor": 0.0, "roughnessFactor": 1.0 } });
    let mut picture = None;
    if let Some(b) = baked {
        let at: Vec<u8> = b.places.iter().flat_map(|p| p.0).flat_map(f32::to_le_bytes).collect();
        attributes["TEXCOORD_0"] = json!(add(at, CORNERS, json!({ "componentType": FLOAT, "count": points.len(), "type": "VEC2" })));
        material["pbrMetallicRoughness"]["baseColorTexture"] = json!({ "index": 0 });
        picture = Some(add(jpeg(b)?, None, Value::Null));
    } else if plain.colored() {
        // Colours of points are in linear light here, unlike those of pictures.
        let light: [u16; 256] = std::array::from_fn(|v| {
            let v = v as f64 / 255.0;
            ((if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }) * 65535.0).round() as u16
        });
        let colors: Vec<u8> = plain.colors.iter().flat_map(|c| [light[usize::from(c[0])], light[usize::from(c[1])], light[usize::from(c[2])], u16::MAX]).flat_map(u16::to_le_bytes).collect();
        attributes["COLOR_0"] = json!(add(colors, CORNERS, json!({ "componentType": 5123, "normalized": true, "count": points.len(), "type": "VEC4" })));
    }
    let mut part = json!({ "attributes": attributes, "material": 0, "mode": 4 });
    let triangles = baked.map_or(&plain.triangles, |b| &b.corners);
    if triangles.is_empty() {
        part["mode"] = json!(0);
    } else {
        let numbers: Vec<u8> = triangles.iter().flatten().flat_map(|i| i.to_le_bytes()).collect();
        part["indices"] = json!(add(numbers, Some(34963), json!({ "componentType": 5125, "count": triangles.len() * 3, "type": "SCALAR" })));
    }
    let mut head = json!({
        "asset": { "version": "2.0", "generator": "Einstar Scan" },
        "scene": 0, "scenes": [{ "nodes": [0] }], "nodes": [{ "name": "scan", "mesh": 0 }],
        "meshes": [{ "name": "scan", "primitives": [part] }], "materials": [material],
        "accessors": accessors, "bufferViews": views, "buffers": [{ "byteLength": data.len() }],
    });
    if let Some(view) = picture {
        head["images"] = json!([{ "bufferView": view, "mimeType": "image/jpeg" }]);
        head["samplers"] = json!([{ "magFilter": 9729, "minFilter": 9729, "wrapS": 33071, "wrapT": 33071 }]);
        head["textures"] = json!([{ "source": 0, "sampler": 0 }]);
    }
    let mut head = head.to_string().into_bytes();
    head.resize(head.len().next_multiple_of(4), b' ');
    let all = 12 + 8 + head.len() + 8 + data.len();
    let all = u32::try_from(all).map_err(|_| "This model is too large for a GLB file")?;
    let mut out = Vec::with_capacity(all as usize);
    out.extend(b"glTF");
    for v in [2, all, head.len() as u32, 0x4e4f_534a] {
        out.extend(v.to_le_bytes());
    }
    out.extend(head);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(0x004e_4942u32.to_le_bytes());
    out.extend(data);
    Ok(out)
}

/// Triangles in which every edge belongs to two at most, turned the same way, and what is
/// left out of that.
pub struct Sound {
    pub points: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// Edges that only one triangle has: the surface is not closed there.
    pub open: usize,
    /// Which of the points before each one is, or between which two it lies.
    pub from: Vec<[u32; 2]>,
}

/// Without triangles that are flat, and without those that lie back to back on another one,
/// together with that: filling holes folds the skin there, and nothing is in between. What was
/// closed stays closed.
pub fn without_doubles(triangles: &[[u32; 3]]) -> Vec<[u32; 3]> {
    // Each from its lowest point on, so that only the way round is left to tell them apart.
    let mut order: Vec<([u32; 3], bool, u32)> = triangles
        .par_iter()
        .enumerate()
        .filter(|(_, t)| t[0] != t[1] && t[1] != t[2] && t[2] != t[0])
        .map(|(i, t)| {
            let low = (0..3).min_by_key(|&k| t[k]).unwrap_or(0);
            let [a, b, c] = [0, 1, 2].map(|k| t[(low + k) % 3]);
            ([a, b.min(c), b.max(c)], b < c, i as u32)
        })
        .collect();
    order.par_sort_unstable();
    let mut left: Vec<u32> = Vec::with_capacity(order.len());
    for same in order.chunk_by(|a, b| a.0 == b.0) {
        let (one, other) = same.split_at(same.partition_point(|t| !t.1));
        let gone = one.len().min(other.len());
        left.extend(one[gone..].iter().chain(&other[gone..]).map(|t| t.2));
    }
    left.par_sort_unstable();
    left.iter().map(|&i| triangles[i as usize]).collect()
}

/// Where surfaces touch along an edge or in a point, each gets points of its own. Programs
/// for printing call a model broken otherwise.
pub fn apart(points: &[[f32; 3]], triangles: &[[u32; 3]]) -> Sound {
    let triangles = without_doubles(triangles);
    // Low point, high point, and the corner it starts at.
    let mut edges: Vec<(u32, u32, u32)> = triangles
        .par_iter()
        .enumerate()
        .flat_map_iter(|(i, t)| (0..3).map(move |k| { let (a, b) = (t[k], t[(k + 1) % 3]); (a.min(b), a.max(b), (i * 3 + k) as u32) }))
        .collect();
    edges.par_sort_unstable();
    let corner = |c: u32| triangles[c as usize / 3][c as usize % 3];
    let after = |c: u32| c - c % 3 + (c + 1) % 3;
    let mut same: Vec<u32> = (0..triangles.len() as u32 * 3).collect();
    // Both triangles have the edge, one this way and one that.
    let mut link = |a: u32, b: u32| {
        for (x, y) in [(a, after(b)), (after(a), b)] {
            let (x, y) = (root(&mut same, x), root(&mut same, y));
            same[y as usize] = x;
        }
    };
    let mut open = 0;
    // Where more than two meet, those that belong together, or one twice that is alone.
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    for edge in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        let (low, high) = (edge[0].0, edge[0].1);
        if let [a, b] = edge && corner(a.2) != corner(b.2) {
            link(a.2, b.2);
            continue;
        }
        // Several around the edge: those with the inside between them belong together.
        let at = |i: u32| points[i as usize].map(f64::from);
        let side = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] { std::array::from_fn(|k| b[k] - a[k]) };
        let along = side(at(low), at(high));
        let long = dot(along, along).sqrt().max(1e-12);
        let along = along.map(|v| v / long);
        let start = side(at(low), at(corner(after(after(edge[0].2)))));
        let across = cross(along, start);
        let mut round: Vec<(f64, bool, u32)> = edge
            .iter()
            .map(|e| {
                let to = side(at(low), at(corner(after(after(e.2)))));
                let up = cross(along, to);
                let turn = (dot(cross(across, up), along)).atan2(dot(across, up));
                (turn, corner(e.2) == low, e.2)
            })
            .collect();
        round.sort_by(|a, b| a.0.total_cmp(&b.0));
        let n = round.len();
        // Those next to each other first. What is around them, or lies on top of them, belongs
        // together in turn, so that only what has no partner at all stays alone.
        while let Some(i) = (0..round.len()).find(|&i| !round[i].1 && round[(i + 1) % round.len()].1) {
            let (a, b) = (round[i].2, round[(i + 1) % round.len()].2);
            link(a, b);
            pairs.push((a, b));
            round.retain(|r| r.2 != a && r.2 != b);
        }
        let alone: Vec<u32> = round.iter().map(|r| r.2).collect();
        open += alone.len();
        if n > 1 {
            pairs.extend(alone.iter().map(|&c| (c, c)));
        }
    }
    let mut number = vec![u32::MAX; same.len()];
    let (mut made, mut from) = (Vec::new(), Vec::new());
    let mut out = triangles.clone();
    for c in 0..same.len() as u32 {
        let r = root(&mut same, c) as usize;
        if number[r] == u32::MAX {
            number[r] = made.len() as u32;
            made.push(points[corner(c) as usize]);
            from.push([corner(c); 2]);
        }
        out[c as usize / 3][c as usize % 3] = number[r];
    }
    // Two pairs can still have both ends of an edge in common, when their surfaces join
    // further along. All but one get a point of their own in the middle of it.
    let ends = |c: u32| { let (a, b) = (out[c as usize / 3][c as usize % 3], out[c as usize / 3][(c as usize + 1) % 3]); (a.min(b), a.max(b)) };
    pairs.sort_unstable_by_key(|p| (ends(p.0), *p));
    let mut middle = std::collections::BTreeMap::new();
    for same in pairs.chunk_by(|a, b| ends(a.0) == ends(b.0)) {
        for &(a, b) in &same[1..] {
            // In two halves it is open in both.
            open += usize::from(a == b);
            let (p, q) = ends(a);
            from.push([from[p as usize][0], from[q as usize][0]]);
            let (p, q) = (made[p as usize], made[q as usize]);
            middle.extend([(a, made.len() as u32), (b, made.len() as u32)]);
            made.push(std::array::from_fn(|k| (p[k] + q[k]) / 2.0));
        }
    }
    let split: std::collections::BTreeSet<u32> = middle.keys().map(|c| c / 3).collect();
    for t in split {
        let corners = out[t as usize];
        let mut round: Vec<(u32, bool)> = (0..3).flat_map(|k| [Some((corners[k as usize], false)), middle.get(&(t * 3 + k)).map(|m| (*m, true))]).flatten().collect();
        // All from such a point, so that no triangle is flat.
        let first = round.iter().position(|c| c.1).expect("one was added");
        round.rotate_left(first);
        let fan: Vec<[u32; 3]> = (1..round.len() - 1).map(|i| [round[0].0, round[i].0, round[i + 1].0]).collect();
        out[t as usize] = fan[0];
        out.extend(&fan[1..]);
    }
    Sound { points: made, triangles: out, open, from }
}

/// 3MF for slicers: the shape in mm, and a colour for each point where there are any. Programs
/// that know no colours leave those out.
pub fn threemf(plain: &Plain, level: &Pose) -> Result<(Vec<u8>, usize), String> {
    written(&plain.points, plain.colored().then_some(&plain.colors[..]), &plain.triangles, level, true)
}

/// 3MF for CAD programs: not moved onto a printer's plate, so that it lies where the model does.
pub fn threemf_as_it_lies(points: &[Vec3], triangles: &[[u32; 3]], level: &Pose) -> Result<Vec<u8>, String> {
    let points: Vec<[f32; 3]> = points.iter().map(|p| p.map(|v| v as f32)).collect();
    written(&points, None, triangles, level, false).map(|f| f.0)
}

fn written(points: &[[f32; 3]], colors: Option<&[[u8; 3]]>, triangles: &[[u32; 3]], level: &Pose, plate: bool) -> Result<(Vec<u8>, usize), String> {
    let sound = apart(points, triangles);
    if sound.triangles.is_empty() {
        return Err("This mesh encloses nothing that could be printed".into());
    }
    let points: Vec<[f64; 3]> = sound.points.iter().map(|p| level.apply(p.map(f64::from))).collect();
    let low = points.iter().fold([f64::MAX; 3], |l, p| std::array::from_fn(|k| l[k].min(p[k])));
    // On the plate, and not beside it.
    let [x, y, z] = low.map(|v| if plate && v.is_finite() && v < f64::MAX { -v } else { 0.0 });
    let mut model = Vec::with_capacity(points.len() * 50 + sound.triangles.len() * 45);
    let line = "writing to memory";
    // Each colour once. In steps of 4, which nobody sees, or there would be a colour for every point.
    let mut number = vec![0u32; points.len()];
    let mut group = String::new();
    if let Some(colors) = colors {
        let mut known: std::collections::HashMap<[u8; 3], u32> = std::collections::HashMap::new();
        group = "<m:colorgroup id=\"2\">\n".into();
        for (number, [a, b]) in number.iter_mut().zip(&sound.from) {
            let (a, b) = (colors[*a as usize], colors[*b as usize]);
            let mixed: [u8; 3] = std::array::from_fn(|k| (((u32::from(a[k]) + u32::from(b[k])) / 2 + 2).min(255) / 4 * 4) as u8);
            // Black is where the colour is not known.
            let color = if a == [0; 3] || b == [0; 3] { [172; 3] } else { mixed };
            let next = known.len() as u32;
            *number = *known.entry(color).or_insert_with(|| {
                group += &format!("<m:color color=\"#{:02X}{:02X}{:02X}\"/>\n", color[0], color[1], color[2]);
                next
            });
        }
        group += "</m:colorgroup>\n";
    }
    write!(
        model,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\" xmlns:m=\"http://schemas.microsoft.com/3dmanufacturing/material/2015/02\">\n\
         <metadata name=\"Application\">Einstar Scan</metadata>\n<resources>{group}<object id=\"1\" type=\"model\" name=\"scan\"><mesh>\n<vertices>\n"
    )
    .expect(line);
    for [x, y, z] in &points {
        writeln!(model, "<vertex x=\"{x:.4}\" y=\"{y:.4}\" z=\"{z:.4}\"/>").expect(line);
    }
    model.extend(b"</vertices>\n<triangles>\n");
    for [a, b, c] in &sound.triangles {
        if group.is_empty() {
            writeln!(model, "<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>").expect(line);
        } else {
            let [i, j, k] = [a, b, c].map(|p| number[*p as usize]);
            writeln!(model, "<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\" pid=\"2\" p1=\"{i}\" p2=\"{j}\" p3=\"{k}\"/>").expect(line);
        }
    }
    write!(model, "</triangles>\n</mesh></object></resources>\n<build><item objectid=\"1\" transform=\"1 0 0 0 1 0 0 0 1 {x:.4} {y:.4} {z:.4}\"/></build>\n</model>\n").expect(line);
    const TYPES: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/></Types>\n";
    const LINKS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Target=\"/3D/3dmodel.model\" Id=\"rel0\" Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel\"/></Relationships>\n";
    let file = zip(&[("[Content_Types].xml", TYPES.as_bytes()), ("_rels/.rels", LINKS.as_bytes()), ("3D/3dmodel.model", &model)])?;
    Ok((file, sound.open))
}

/// A zip file.
pub fn zip(files: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    let large = |n: usize| u32::try_from(n).map_err(|_| "This model is too large for a 3MF file".to_string());
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let mut sum = flate2::Crc::new();
        sum.update(data);
        let mut packer = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::new(4));
        let packed = packer.write_all(data).and_then(|()| packer.finish()).map_err(|e| e.to_string())?;
        // Version, flags, deflate, the time (none: 1 Jan 1980), check sum, sizes, lengths of names.
        let mut head = Vec::new();
        for v in [20u16, 0, 8, 0, 0x21] {
            head.extend(v.to_le_bytes());
        }
        for v in [sum.sum(), large(packed.len())?, large(data.len())?] {
            head.extend(v.to_le_bytes());
        }
        head.extend((name.len() as u16).to_le_bytes());
        head.extend(0u16.to_le_bytes());
        let at = large(out.len())?;
        list.extend(0x0201_4b50u32.to_le_bytes());
        list.extend(20u16.to_le_bytes());
        list.extend(&head);
        list.extend([0u8; 10]);
        list.extend(at.to_le_bytes());
        list.extend(name.as_bytes());
        out.extend(0x0403_4b50u32.to_le_bytes());
        out.extend(head);
        out.extend(name.as_bytes());
        out.extend(packed);
    }
    let (at, size, n) = (large(out.len())?, large(list.len())?, files.len() as u16);
    out.extend(list);
    out.extend(0x0605_4b50u32.to_le_bytes());
    for v in [0, 0, n, n] {
        out.extend(v.to_le_bytes());
    }
    out.extend(size.to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    Ok(out)
}

/// What goes into the file or files of one kind, and what there is to say about them.
/// `photos` puts the colour photos of the scan on the surface of a GLB or OBJ; when that is
/// left open, a GLB has them if it can. `name` is the file's, without its ending. `off` says when
/// it is not wanted any more.
pub fn filed(shared: &Shared, scans: &Path, m: &Model, kind: &str, photos: Option<bool>, name: &str, off: &(dyn Fn() -> bool + Sync)) -> Result<(Files, Value), String> {
    filed_part(shared, scans, m, m.mesh(), kind, photos, name, off)
}

/// The same for `mesh`, which is a part of this model.
#[allow(clippy::too_many_arguments)]
pub fn filed_part(shared: &Shared, scans: &Path, m: &Model, mesh: &Mesh, kind: &str, photos: Option<bool>, name: &str, off: &(dyn Fn() -> bool + Sync)) -> Result<(Files, Value), String> {
    if photos == Some(true) && !matches!(kind, "glb" | "obj") {
        return Err("Only GLB and OBJ can take the photos".into());
    }
    if mesh.corners.is_empty() {
        return Err("There is nothing left of the model to save".into());
    }
    let mut told = json!({});
    if let Some((kind, write)) = FORMATS.iter().find(|k| k.0 == kind).filter(|_| photos != Some(true)) {
        return Ok((vec![(kind, write(mesh, m.spacing, &m.level))], told));
    }
    let plain = Plain::new(mesh, m.spacing);
    if kind == "3mf" {
        let (file, open) = threemf(&plain, &m.level)?;
        told["open_edges"] = json!(open);
        return Ok((vec![("3mf", file)], told));
    }
    if kind != "glb" && kind != "obj" {
        return Err("This kind of file is not known".into());
    }
    let baked = match photos {
        Some(false) => None,
        // Stopped or not the time for it: then there is no file either.
        _ => match pictured(shared, scans, m, &plain, off)? {
            Ok(b) => Some(b),
            Err(e) if photos.is_some() => return Err(e),
            Err(e) => {
                told["without_photos"] = json!(e);
                None
            }
        },
    };
    let (baked, baking) = baked.unzip();
    if let Some(b) = &baked {
        told["picture"] = about(b);
    }
    let files = match &baked {
        Some(b) if kind == "obj" => obj(&plain, &m.level, b, name)?,
        b => vec![("glb", glb(&plain, &m.level, b.as_ref())?)],
    };
    if baking.is_some_and(|b| !b.goes_on("Saving the file", 1.0)) {
        return Err(NOT_SAVED.into());
    }
    Ok((files, told))
}

const NOT_SAVED: &str = "Putting the photos on was stopped, and nothing was saved";

/// Putting photos on the model that is open. One at a time: a big scan takes much memory.
pub struct Baking<'a>(&'a Shared, u64, &'a (dyn Fn() -> bool + Sync));

impl<'a> Baking<'a> {
    /// Also for other work beside the scan that can be cancelled.
    pub fn start(shared: &'a Shared, off: &'a (dyn Fn() -> bool + Sync)) -> Result<Self, String> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let own = COUNT.fetch_add(1, Ordering::Relaxed);
        let mut free = false;
        shared.update(|s| {
            free = s.joining.baking.is_none();
            s.joining.baking.get_or_insert((own, Job { what: "Reading the photos", share: 0.0 }));
        });
        if free { Ok(Self(shared, own, off)) } else { Err("Photos are being put on a model already. Wait for it or cancel it".into()) }
    }

    /// False when it is no longer wanted.
    pub fn goes_on(&self, what: &'static str, share: f64) -> bool {
        let mut on = !live::quitting() && !(self.2)();
        self.0.update(|s| {
            // Cancel takes it away, and scanning goes first.
            on &= s.joining.baking.as_ref().is_some_and(|b| b.0 == self.1) && !s.joining.on && !s.quit;
            if on {
                s.joining.baking = Some((self.1, Job { what, share }));
            }
        });
        on
    }
}

impl Drop for Baking<'_> {
    fn drop(&mut self) {
        self.0.update(|s| {
            s.joining.baking.take_if(|b| b.0 == self.1);
        });
    }
}

/// Where the frames are in the grid of a made mesh, which can be another one than the scan's.
/// Those that came later found no place.
fn places(made: &Made, frames: usize) -> Vec<Option<Pose>> {
    let back = made.model.base.inverse();
    made.places.iter().map(|p| p.as_ref().map(|p| back.after(p))).chain(std::iter::repeat(None)).take(frames).collect()
}

/// The picture for the model that is open, or why there can be none for it. The outer error
/// is for what may go well at another time. As long as the second part is kept it can be
/// cancelled.
fn pictured<'a>(shared: &'a Shared, scans: &Path, m: &Model, plain: &Plain, off: &'a (dyn Fn() -> bool + Sync)) -> Result<Result<(Baked, Baking<'a>), String>, String> {
    if plain.triangles.is_empty() {
        return Ok(Err("Photos need a surface, and this model is only points. Make a mesh first".into()));
    }
    let (name, on) = { let s = shared.lock(); (s.joining.saved.as_ref().map(|s| s.0.clone()), s.joining.on) };
    let Some(dir) = name.and_then(|n| frames::find(scans, &n)) else { return Ok(Err("This model has no photos of its own".into())) };
    if on {
        return Err("Pause the scan first: photos are put on when it rests".into());
    }
    // The model itself can always be saved: that is the way out when the disk takes no more of the scan.
    if let Err(why) = frames::whole(&dir) {
        return Ok(Err(why));
    }
    let baking = Baking::start(shared, off)?;
    let (recording, poses) = taken(shared, &dir, m)?;
    // The photos show the thing as large as it was.
    let scaled = { let s = shared.lock(); let j = &s.joining; j.made.as_ref().filter(|made| made.model.version == m.version).and_then(|_| j.editing.scaled()) };
    let as_seen = scaled.map(|s| {
        let points: Vec<Vec3> = plain.points.iter().map(|p| p.map(f64::from)).collect();
        s.undone(&points).iter().map(|p| p.map(|v| v as f32)).collect::<Vec<_>>()
    });
    let shape = Shape { points: as_seen.as_deref().unwrap_or(&plain.points), ..plain.shape() };
    match parts::far_aside(|| bake::bake(&shape, &recording, &poses, &mut |what, share| baking.goes_on(what, share))) {
        Err(e) if e == STOPPED => Err(NOT_SAVED.into()),
        done => Ok(done.map(|b| (b, baking))),
    }
}

/// The frames of the scan in `dir`, and where each was taken in the space of `m`, which has to
/// be the model of it that is open. Fails for what may go well at another time, and when the disk
/// lacks a part of the scan: photos would be missing, or lie where their frames were before.
pub fn taken(shared: &Shared, dir: &Path, m: &Model) -> Result<(Recording, Vec<Option<Pose>>), String> {
    frames::settled().map_err(|_| "The last frames are still being saved. Try again in a moment")?;
    frames::whole(dir)?;
    let (recording, notes) = (Recording::open(dir)?, Notes::load(dir)?);
    // What was read has to belong to this model and not to what came after it: after Refine
    // the old one stays for a moment.
    let (same, made) = {
        let s = shared.lock();
        let j = &s.joining;
        let made = j.made.clone().filter(|made| j.mesh_current() && made.model.version == m.version);
        (if made.is_some() { !j.busy() } else { j.ready() && j.model.as_ref().is_some_and(|now| now.version == m.version) }, made)
    };
    if !same {
        return Err("The model is being worked on. Wait for that and try again".into());
    }
    let mut poses = recording.poses(&notes);
    if let Some(made) = made {
        poses = places(&made, poses.len());
    }
    Ok((recording, poses))
}

/// Writes files that belong together, the one to open first. What was there stays whole until
/// all the new ones are. The error is for the file named with it, or none if there is one
/// with this name that is not to be replaced.
pub fn put(files: &[(PathBuf, &[u8])], overwrite: bool) -> Result<(), (PathBuf, Option<std::io::Error>)> {
    // Names of this time alone: one that could not be put back earlier stays.
    static TIME: AtomicU64 = AtomicU64::new(0);
    let time = TIME.fetch_add(1, Ordering::Relaxed);
    let named = |file: &Path, ending: &str| PathBuf::from(format!("{}.{}-{time}.{ending}", file.display(), std::process::id()));
    let (part, old) = (|file: &Path| named(file, "part"), |file: &Path| named(file, "old"));
    let taken = || files.iter().find(|f| !overwrite && f.0.exists()).map_or(Ok(()), |f| Err((f.0.clone(), None)));
    let write = |file: &Path, data: &[u8]| {
        let mut f = std::fs::File::create(part(file))?;
        f.write_all(data)?;
        // On the disk before it takes the place of another one.
        f.sync_all()
    };
    let replace = |file: &Path| -> std::io::Result<()> {
        if file.is_dir() {
            return Err(std::io::Error::other("there is a folder with this name"));
        }
        // One alone is replaced in one go. Of several, the old ones wait beside them.
        if files.len() > 1 && file.exists() {
            std::fs::rename(file, old(file))?;
        }
        std::fs::rename(part(file), file)
    };
    let all = || {
        taken()?;
        files.iter().try_for_each(|(file, data)| write(file, data).map_err(|e| (file.clone(), Some(e))))?;
        taken()?;
        for (n, (file, _)) in files.iter().enumerate() {
            if let Err(e) = replace(file) {
                for (done, _) in &files[..n] {
                    std::fs::remove_file(done).ok();
                }
                for (file, _) in files[..=n].iter().filter(|f| old(&f.0).exists()) {
                    std::fs::rename(old(file), file).ok();
                }
                return Err((file.clone(), Some(e)));
            }
        }
        Ok(())
    };
    let done = all();
    for (file, _) in files {
        std::fs::remove_file(part(file)).ok();
        // Where it could not be put back, it is all there is of it.
        if done.is_ok() {
            std::fs::remove_file(old(file)).ok();
        }
    }
    done
}

/// Offline: writes the model of a saved scan, which stays as it is, to `out`. Its ending
/// tells the kind of file. `photos` puts the colour photos on the surface.
pub fn run(dir: &Path, out: &Path, photos: bool) -> Result<Value, String> {
    let format = out.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    if !KINDS.contains(&format.as_str()) {
        return Err("the file must end in ply, stl, obj, asc, glb or 3mf".into());
    }
    if photos && !["glb", "obj"].contains(&format.as_str()) {
        return Err("only GLB and OBJ can take a picture".into());
    }
    let others: &[&str] = if photos && format == "obj" { &["mtl", "jpg"] } else { &[] };
    if let Some(there) = [out.to_path_buf()].into_iter().chain(others.iter().map(|e| beside(out, e))).find(|f| f.exists()) {
        return Err(format!("{} is there already", there.display()));
    }
    if !std::path::absolute(out).is_ok_and(|o| o.parent().is_some_and(Path::is_dir)) {
        return Err(format!("there is no folder for {}", out.display()));
    }
    let started = std::time::Instant::now();
    let recording = Recording::open(dir)?;
    let mut notes = Notes::load(dir)?;
    let card = Card::open().map_err(|e| format!("this needs a graphics card: {e}"))?;
    let spacing = notes.detail();
    let mut scan = Scan::new(&card, spacing)?;
    scan.range = notes.range.unwrap_or(RANGE);
    let mut progress = |_: &'static str, _: f64| true;
    refine::restore(&mut scan, &recording, &mut notes, &mut progress)?;
    let (spacing, level) = (scan.spacing(), scan.level);
    let finish = Finish::from_json(&notes.finish);
    // A picture needs a surface.
    let finish = Finish { points: finish.points && !photos && format != "3mf" && format != "stl", ..finish };
    let mesh = finish.build(scan.corners()?, spacing, &level, scan.table);
    let level = finish.placing.now().after(&level);
    drop(scan);
    if mesh.corners.is_empty() {
        return Err("there is nothing in this scan to save".into());
    }
    let built = started.elapsed().as_secs_f64();
    let plain = Plain::new(&mesh, spacing);
    let mut told = json!({ "points": mesh.corners.len(), "triangles": mesh.triangles.len(), "spacing_mm": spacing });
    let baked = photos.then(|| bake::bake(&plain.shape(), &recording, &recording.poses(&notes), &mut progress)).transpose()?;
    if let Some(b) = &baked {
        told["picture"] = about(b);
    }
    let name = out.file_stem().and_then(|n| n.to_str()).unwrap_or("scan");
    let files = match (format.as_str(), &baked) {
        ("obj", Some(b)) => obj(&plain, &level, b, name)?,
        ("glb", b) => vec![("glb", glb(&plain, &level, b.as_ref())?)],
        ("3mf", _) => {
            let (file, open) = threemf(&plain, &level)?;
            told["open_edges"] = json!(open);
            vec![("3mf", file)]
        }
        (f, _) => {
            let (kind, write) = FORMATS.iter().find(|k| k.0 == f).ok_or("this kind of file is not known")?;
            vec![(*kind, write(&mesh, spacing, &level))]
        }
    };
    told["seconds"] = json!({ "model": (built * 10.0).round() / 10.0, "all": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0 });
    let written: Vec<PathBuf> = files.iter().map(|(ending, _)| beside(out, ending)).collect();
    let all: Vec<(PathBuf, &[u8])> = written.iter().cloned().zip(files.iter().map(|f| f.1.as_slice())).collect();
    put(&all, false).map_err(|(file, e)| format!("{}: {}", file.display(), e.map_or("is there already".into(), |e| e.to_string())))?;
    told["files"] = json!(written);
    Ok(told)
}

/// The file that goes with `file` and has this ending.
pub fn beside(file: &Path, ending: &str) -> PathBuf {
    match file.extension().is_some_and(|e| e.eq_ignore_ascii_case(ending)) {
        true => file.into(),
        // Spaces as in the OBJ file itself.
        false => file.with_file_name(format!("{}.{ending}", file.file_stem().unwrap_or_default().to_string_lossy().replace(char::is_whitespace, "_"))),
    }
}

pub fn about(b: &Baked) -> Value {
    json!({ "pixels": [b.size.0, b.size.1], "photos": b.photos, "pieces": b.pieces, "triangles_without": b.unseen })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The surface around cubes of 1 mm.
    fn cubes(all: &[[i32; 3]]) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        let mut faces: Vec<[[i32; 3]; 3]> = Vec::new();
        for at in all {
            for (axis, side) in (0..3).flat_map(|axis| [0, 1].map(move |side| (axis, side))) {
                let mut next = *at;
                next[axis] += side * 2 - 1;
                if all.contains(&next) {
                    continue;
                }
                let point = |u: i32, v: i32| { let mut p = [0; 3]; (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (side, u, v); std::array::from_fn(|k| p[k] + at[k]) };
                let [a, b, c, d] = [point(0, 0), point(1, 0), point(1, 1), point(0, 1)];
                faces.extend(if side == 1 { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] });
            }
        }
        let mut points: Vec<[i32; 3]> = faces.iter().flatten().copied().collect();
        points.sort_unstable();
        points.dedup();
        let triangles = faces.iter().map(|t| t.map(|p| points.binary_search(&p).unwrap() as u32)).collect();
        (points.iter().map(|p| p.map(|v| v as f32)).collect(), triangles)
    }

    /// Two that touch along an edge, and once more, farther on, in a point.
    fn touching() -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        cubes(&[[0, 0, 0], [1, 1, 0], [2, 2, 1]])
    }

    fn uses(triangles: &[[u32; 3]]) -> Vec<(u32, u32, usize)> {
        let mut edges: Vec<(u32, u32)> = triangles.iter().flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]).collect();
        let ways = { let mut e = edges.clone(); e.sort_unstable(); e.dedup(); e.len() };
        assert_eq!(ways, edges.len(), "no edge is used twice the same way");
        edges.iter_mut().for_each(|e| *e = (e.0.min(e.1), e.0.max(e.1)));
        edges.sort_unstable();
        edges.chunk_by(|a, b| a == b).map(|s| (s[0].0, s[0].1, s.len())).collect()
    }

    /// Six times what is inside.
    fn volume(s: &Sound) -> f32 {
        s.triangles.iter().map(|t| { let [a, b, c] = t.map(|i| s.points[i as usize]); a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0]) }).sum()
    }

    #[test]
    fn surfaces_that_touch_are_taken_apart() {
        let (points, triangles) = touching();
        let sound = apart(&points, &triangles);
        assert_eq!((sound.points.len(), sound.triangles.len(), sound.open), (24, 36, 0));
        assert!(uses(&sound.triangles).iter().all(|e| e.2 == 2) && (volume(&sound) - 18.0).abs() < 1e-3);
        // With a side missing the edges there are open, and nothing else changes.
        let sound = apart(&points, &triangles[2..]);
        assert_eq!((sound.triangles.len(), sound.open), (34, 4));
    }

    #[test]
    fn two_pairs_at_one_edge_get_a_point_between() {
        // Two cubes that touch along an edge, between two whole layers: round each end of the
        // edge all four surfaces hang together.
        let block: Vec<[i32; 3]> = [0, 2].into_iter().flat_map(|z| [[0, 0, z], [1, 0, z], [0, 1, z], [1, 1, z]]).chain([[0, 0, 1], [1, 1, 1]]).collect();
        let (points, triangles) = cubes(&block);
        let sound = apart(&points, &triangles);
        assert_eq!((sound.points.len(), sound.triangles.len(), sound.open), (points.len() + 1, triangles.len() + 2, 0));
        assert!(uses(&sound.triangles).iter().all(|e| e.2 == 2) && (volume(&sound) - 60.0).abs() < 1e-3);
        // One of the four at that edge is missing.
        let on = |i: u32| points[i as usize][..2] == [1.0, 1.0] && (1.0..=2.0).contains(&points[i as usize][2]);
        let gone = triangles.iter().position(|t| t.iter().filter(|i| on(**i)).count() == 2).unwrap();
        let rest: Vec<[u32; 3]> = triangles.iter().enumerate().filter(|t| t.0 != gone).map(|t| *t.1).collect();
        let sound = apart(&points, &rest);
        let used = uses(&sound.triangles);
        assert!(used.iter().all(|e| e.2 <= 2));
        assert_eq!(used.iter().filter(|e| e.2 == 1).count(), sound.open);
    }

    #[test]
    fn folds_with_nothing_in_between_are_left_out() {
        let (mut points, cube) = cubes(&[[0, 0, 0]]);
        points.push([3.0, 3.0, 3.0]);
        let [a, b, _] = cube[0];
        // A triangle that hangs on the cube, its back, and one without an area.
        let sound = apart(&points, &[&cube[..], &[[a, b, 8], [8, b, a], [a, a, b]]].concat());
        assert_eq!((sound.points.len(), sound.triangles.len(), sound.open), (8, 12, 0));
        // Without its back it stays, and is open.
        assert!(apart(&points, &[&cube[..], &[[a, b, 8]]].concat()).open > 0);
        assert!(without_doubles(&[[0, 1, 2], [2, 1, 0]]).is_empty());
    }

    #[test]
    fn surfaces_on_top_of_each_other_stay_closed() {
        // The same cube three times: six triangles at every edge, and no order between them.
        let (points, one) = cubes(&[[0, 0, 0]]);
        let sound = apart(&points, &[&one[..], &one, &one].concat());
        assert_eq!(sound.open, 0);
        assert!(uses(&sound.triangles).iter().all(|e| e.2 == 2) && (volume(&sound) - 18.0).abs() < 1e-3);
    }

    fn plate() -> Plain {
        let points = vec![[0.0, 0.0, 1.0], [10.0, 0.0, 1.0], [10.0, 20.0, 1.0], [0.0, 20.0, 1.0]];
        Plain { points, normals: vec![[0.0, 0.0, 1.0]; 4], colors: vec![[255, 0, 0], [0, 255, 0], [0, 0, 255], [9, 9, 9]], triangles: vec![[0, 1, 2], [0, 2, 3]] }
    }

    #[test]
    fn glb_files_are_in_metres_with_y_up() {
        let baked = Baked { size: (16, 16), rgb: vec![90; 768], places: [0, 1, 2, 0, 2, 3].map(|i| ([0.25, 0.5], i)).into(), corners: vec![[0, 1, 2], [3, 4, 5]], photos: 1, pieces: 2, unseen: 0 };
        for picture in [None, Some(&baked)] {
            let file = glb(&plate(), &Pose::default(), picture).unwrap();
            let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
            assert_eq!((&file[..4], number(4), number(8), number(12) % 4), (&b"glTF"[..], 2, file.len(), 0));
            let head: Value = serde_json::from_slice(&file[20..20 + number(12)]).unwrap();
            let data = &file[28 + number(12)..];
            assert_eq!((data.len(), head["buffers"][0]["byteLength"].as_u64()), (number(20 + number(12)), Some(data.len() as u64)));
            let (at, high) = (&head["accessors"][0], &head["accessors"][0]["max"]);
            assert_eq!(at["count"], if picture.is_some() { 6 } else { 4 });
            assert!((high[0].as_f64().unwrap() - 0.01).abs() < 1e-6 && (high[1].as_f64().unwrap() - 0.001).abs() < 1e-6 && high[2] == 0.0, "{high}");
            assert_eq!(head["images"].is_array(), picture.is_some());
            assert!(head["bufferViews"].as_array().unwrap().iter().all(|v| v["byteOffset"].as_u64().unwrap() % 4 == 0));
        }
    }

    #[test]
    fn a_3mf_file_lies_on_the_plate() {
        let (file, open) = threemf(&plate(), &Pose { t: [-30.0, 5.0, 7.0], ..Pose::default() }).unwrap();
        assert_eq!((&file[..4], open), (&b"PK\x03\x04"[..], 4));
        // The last of the three entries, unpacked.
        let at = file.windows(16).rposition(|w| w == b"3D/3dmodel.model").unwrap();
        let first = file.windows(16).position(|w| w == b"3D/3dmodel.model").unwrap();
        assert!(at > first);
        let size = u32::from_le_bytes(file[first - 12..first - 8].try_into().unwrap()) as usize;
        let mut text = String::new();
        std::io::Read::read_to_string(&mut flate2::read::DeflateDecoder::new(&file[first + 16..first + 16 + size]), &mut text).unwrap();
        assert!(text.contains("unit=\"millimeter\"") && text.contains("transform=\"1 0 0 0 1 0 0 0 1 30.0000 -5.0000 -8.0000\""), "{text}");
        assert_eq!((text.matches("<vertex ").count(), text.matches("<triangle ").count()), (4, 2));
        // Red, green, blue and nearly black, each at its point.
        let colors: Vec<&str> = text.split("color=\"#").skip(1).map(|c| &c[..6]).collect();
        assert_eq!(colors, ["FC0000", "00FC00", "0000FC", "080808"]);
        assert!(text.contains("v1=\"0\" v2=\"1\" v3=\"2\" pid=\"2\" p1=\"0\" p2=\"1\" p3=\"2\"") && text.find("</m:colorgroup>") < text.find("<object "), "{text}");
    }

    #[test]
    fn an_obj_finds_its_picture() {
        let baked = Baked { size: (16, 16), rgb: vec![90; 768], places: [0, 1, 2, 0, 2, 3].map(|i| ([0.25, 0.125], i)).into(), corners: vec![[0, 1, 2], [3, 4, 5]], photos: 1, pieces: 2, unseen: 0 };
        let dir = std::env::temp_dir().join(format!("einstar-obj-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("my vase é.v2.obj");
        let files = obj(&plate(), &Pose::default(), &baked, "my vase é.v2").unwrap();
        let all: Vec<(PathBuf, &[u8])> = files.iter().map(|(kind, data)| (beside(&file, kind), data.as_slice())).collect();
        assert!(replaceable(&file) && put(&all, false).is_ok());
        // From one file to the next, as other programs go.
        let named = |file: &Path, word: &str| { let text = std::fs::read_to_string(file).unwrap(); dir.join(text.lines().find_map(|l| l.strip_prefix(word)).unwrap()) };
        let material = named(&file, "mtllib ");
        assert!(!material.to_string_lossy().contains("my vase") && std::fs::read(named(&material, "map_Kd ")).unwrap().starts_with(&[0xff, 0xd8]));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("vt 0.250000 0.875000") && text.contains("f 1/4/1 3/5/3 4/6/4"), "{text}");
        // Again only when asked to, and all or none.
        assert!(matches!(put(&all, false), Err((_, None))) && replaceable(&file) && put(&all, true).is_ok());
        let lost = [(dir.join("b.obj"), &b"new"[..]), (dir.join("no folder/b.mtl"), &b"new"[..])];
        assert!(matches!(put(&lost, true), Err((_, Some(_)))) && !dir.join("b.obj").exists());
        // A folder is where the last one should go: then the first ones are as they were.
        let picture = beside(&file, "jpg");
        let was = [&file, &material].map(|f| std::fs::read(f).unwrap());
        std::fs::remove_file(&picture).unwrap();
        std::fs::create_dir(&picture).unwrap();
        let new = [(file.clone(), &b"new"[..]), (material.clone(), b"new"), (picture.clone(), b"new")];
        assert!(matches!(put(&new, true), Err((f, Some(_))) if f == picture));
        assert_eq!([&file, &material].map(|f| std::fs::read(f).unwrap()), was);
        std::fs::remove_dir(&picture).unwrap();
        assert!(put(&new, true).is_ok() && std::fs::read(&picture).unwrap() == b"new");
        // Another OBJ whose material would have the same name.
        assert!(!replaceable(&dir.join("my_vase é.v2.obj")));
        std::fs::write(&material, "newmtl of someone else").unwrap();
        assert!(!replaceable(&file));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3, "nothing is left over");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_made_mesh_has_its_own_places() {
        let model = |t: [f64; 3]| Model::finished(Mesh::default(), 0.5, Pose { t, ..Pose::default() }, 1);
        let mut made = Made::test(model([-10.0, 0.0, 0.0]));
        made.places = vec![Some(Pose { t: [1.0, 2.0, 3.0], ..Pose::default() }), None];
        // From the levelled space back into the grid of the mesh, and one frame that came later.
        let found: Vec<_> = places(&made, 3).iter().map(|p| p.as_ref().map(|p| p.t)).collect();
        assert_eq!(found, [Some([11.0, 2.0, 3.0]), None, None]);
        assert_eq!(places(&made, 1).len(), 1);
    }

    #[test]
    fn a_cancelled_picture_does_not_come_back() {
        let shared = Shared::new();
        let first = Baking::start(&shared, &|| false).unwrap();
        assert!(first.goes_on("a", 0.1) && Baking::start(&shared, &|| false).is_err() && first.goes_on("a", 0.2));
        // What Cancel does; then the next one begins before the first has noticed.
        shared.update(|s| s.joining.baking = None);
        let second = Baking::start(&shared, &|| false).unwrap();
        assert!(!first.goes_on("a", 0.3) && second.goes_on("b", 0.1));
        drop(first);
        assert!(second.goes_on("b", 0.2));
        shared.update(|s| s.joining.on = true);
        assert!(!second.goes_on("b", 0.3));
        drop(second);
        assert!(shared.lock().joining.baking.is_none());
    }
}
