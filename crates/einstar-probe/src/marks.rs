//! What the interfaces are told about stickers and tags: those in view and those a scan knows.

use serde_json::{json, Value};

use crate::calibration::{mul, Camera, Vec3};
use crate::capture::{HEIGHT, WIDTH};
use crate::stickers::{across, Sticker, TAG};

/// How many are in view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Count {
    pub stickers: usize,
    pub tags: usize,
    /// How many of them the scan knows.
    pub known: usize,
}

/// A sticker, or the four corners of a tag with its number.
enum Mark<'a> {
    Dot(&'a Sticker, bool),
    Tag(u16, [&'a Sticker; TAG], bool),
}

/// How wide the white dot and the black ring around it are on stickers as sold, in mm.
const SOLD: [[f64; 2]; 7] = [[3.0, 6.0], [5.0, 10.0], [6.0, 10.0], [8.0, 14.0], [10.0, 16.0], [12.0, 20.0], [25.0, 40.0]];

/// How far the black ring reaches from the middle of a sticker. Only its dot is measured, and that
/// a little large as it is so bright; the ring is as wide as it is sold.
fn edge(dot: f64) -> f64 {
    let off = |size: &[f64; 2]| (size[0] - 2.0 * dot).abs();
    SOLD.iter().min_by(|a, b| off(a).total_cmp(&off(b))).expect("there are some")[1] / 2.0
}

/// Points along the outer edge of a sticker's ring.
fn outline(s: &Sticker) -> [Vec3; 24] {
    let (u, v) = across(s.facing);
    std::array::from_fn(|n| {
        let (up, side) = (n as f64 / 24.0 * std::f64::consts::TAU).sin_cos();
        std::array::from_fn(|k| s.at[k] + edge(s.radius) * (u[k] * side + v[k] * up))
    })
}

/// Puts the corners of the tags together. The second entry says whether the scan knows it.
fn marks(all: &[(Sticker, bool)]) -> Vec<Mark<'_>> {
    all.iter()
        .filter_map(|(s, known)| match s.code {
            None => Some(Mark::Dot(s, *known)),
            Some(code) if usize::from(code) % TAG == 0 => {
                let corner = |k: u16| all.iter().find(|o| o.0.code == Some(code + k));
                let four = [corner(0)?, corner(1)?, corner(2)?, corner(3)?];
                Some(Mark::Tag(code / TAG as u16, four.map(|c| &c.0), four.iter().all(|c| c.1)))
            }
            Some(_) => None,
        })
        .collect()
}

pub fn count(all: &[(Sticker, bool)]) -> Count {
    marks(all).iter().fold(Count { stickers: 0, tags: 0, known: 0 }, |n, m| match m {
        Mark::Dot(_, known) => Count { stickers: n.stickers + 1, known: n.known + usize::from(*known), ..n },
        Mark::Tag(_, _, known) => Count { tags: n.tags + 1, known: n.known + usize::from(*known), ..n },
    })
}

fn short(p: Vec3) -> Vec3 {
    p.map(|v| (v * 100.0).round() / 100.0)
}

/// Where those in view are from the scanner, in mm, and in the picture of the colour camera, in
/// parts of its width and height.
pub fn in_view(all: &[(Sticker, bool)], camera: &Camera) -> Value {
    let part = |v: f64| (v * 1e5).round() / 1e5;
    let seen = |p: Vec3| -> Vec3 { let q = mul(&camera.r, p); std::array::from_fn(|k| q[k] + camera.t[k]) };
    let picture = |p: Vec3| { let (u, v) = camera.project(seen(p)); [part((u + 0.5) / WIDTH as f64), part((v + 0.5) / HEIGHT as f64)] };
    list(all, |mark, v| match mark {
        Mark::Dot(s, known) => {
            v["picture"] = json!(picture(s.at));
            v["picture_radius"] = json!(part(s.radius * camera.fx / seen(s.at)[2] / WIDTH as f64));
            v["outline"] = json!(outline(s).map(picture));
            v["known"] = json!(known);
        }
        Mark::Tag(_, corners, known) => {
            v["picture"] = json!(corners.map(|c| picture(c.at)));
            v["known"] = json!(known);
        }
    })
}

/// Those a scan knows, in the space they are given in.
pub fn known(all: &[Sticker]) -> Value {
    list(&all.iter().map(|s| (*s, true)).collect::<Vec<_>>(), |_, _| {})
}

fn list(all: &[(Sticker, bool)], more: impl Fn(&Mark, &mut Value)) -> Value {
    let (mut stickers, mut tags) = (Vec::new(), Vec::new());
    for mark in marks(all) {
        let mut v = match &mark {
            Mark::Dot(s, _) => json!({ "at": short(s.at), "facing": short(s.facing), "radius_mm": (s.radius * 100.0).round() / 100.0, "edge_mm": (edge(s.radius) * 100.0).round() / 100.0 }),
            Mark::Tag(id, corners, _) => json!({ "id": id, "corners": corners.map(|c| short(c.at)) }),
        };
        more(&mark, &mut v);
        if matches!(mark, Mark::Dot(..)) { stickers.push(v) } else { tags.push(v) }
    }
    json!({ "stickers": stickers, "tags": tags })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::Pose;

    #[test]
    fn tags_are_told_as_a_whole() {
        let at = |at: Vec3, radius: f64, code: Option<u16>| Sticker { at, facing: [0.0, 0.0, -1.0], radius, code };
        let mut all = vec![(at([0.0, 0.0, 400.0], 3.0, None), true), (at([40.0, 0.0, 400.0], 3.0, None), false)];
        for (k, [x, y]) in [[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]].into_iter().enumerate() {
            all.push((at([x, y, 400.0], 0.0, Some(17 * 4 + k as u16)), true));
        }
        // One of which a corner is not known, and one of which a corner is missing.
        all.extend((0..4).map(|k| (at([0.0; 3].map(|v| v + 300.0), 0.0, Some(5 * 4 + k)), k != 2)));
        all.extend((0..3).map(|k| (at([300.0; 3], 0.0, Some(9 * 4 + k)), true)));
        assert_eq!(count(&all), Count { stickers: 2, tags: 2, known: 2 });
        let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 639.5, cy: 511.5, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let v = in_view(&all, &camera);
        let first = &v["stickers"][0];
        assert_eq!((&first["picture"], &first["picture_radius"], &first["known"]), (&json!([0.5, 0.5]), &json!(0.00586), &json!(true)));
        // The ring is 10 mm wide where the dot is 6 mm, and 400 mm away that is 25 pixels.
        for p in first["outline"].as_array().unwrap() {
            let (x, y) = ((p[0].as_f64().unwrap() - 0.5) * WIDTH as f64, (p[1].as_f64().unwrap() - 0.5) * HEIGHT as f64);
            assert!((x.hypot(y) - 12.5).abs() < 0.05, "{x} {y}");
        }
        assert_eq!((&v["tags"][0]["id"], &v["tags"][0]["known"], &v["tags"][1]["known"]), (&json!(17), &json!(true), &json!(false)));
        assert_eq!(v["tags"][0]["picture"][2], json!([0.53906, 0.54883]));
        assert_eq!(known(&[all[0].0])["stickers"][0], json!({ "at": [0.0, 0.0, 400.0], "facing": [0.0, 0.0, -1.0], "radius_mm": 3.0, "edge_mm": 5.0 }));
    }
}
