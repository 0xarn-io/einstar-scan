//! The four live pictures as they are shown, and what the depth picture tells.

use std::collections::VecDeque;
use std::sync::Arc;

use egui::{Color32, ColorImage};
use serde_json::Value;

use crate::camera::{add, cross, length, place, turn, unit, M4, V3};

/// One picture as the scanner program gives it. Depth is in 0.1 mm, 2 bytes per pixel, the
/// infrared ones have 1 and the colour one 3.
pub struct Raw {
    pub view: usize,
    pub frame: u32,
    pub size: [usize; 2],
    pub data: Arc<Vec<u8>>,
    pub geometry: Value,
}

/// How a depth picture lies in space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub f: f64,
    pub cx: f64,
    pub cy: f64,
    /// Where the scanner was in the model, if that is known.
    pub place: Option<M4>,
    pub color: ColorCamera,
}

/// The colour camera, seen from the depth picture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColorCamera {
    /// Row by row.
    pub turn: [[f64; 3]; 3],
    pub shift: V3,
    pub f: [f64; 2],
    pub center: [f64; 2],
    pub distortion: [f64; 5],
    pub size: [f64; 2],
}

fn numbers<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let list: Vec<f64> = v.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
    list.try_into().ok()
}

impl Geometry {
    pub fn read(v: &Value) -> Option<Self> {
        let c = &v["color"];
        Some(Geometry {
            f: v["f"].as_f64()?,
            cx: v["cx"].as_f64()?,
            cy: v["cy"].as_f64()?,
            place: numbers(&v["place"]),
            color: ColorCamera {
                turn: [numbers(&c["rotation"][0])?, numbers(&c["rotation"][1])?, numbers(&c["rotation"][2])?],
                shift: numbers(&c["translation"])?,
                f: numbers(&c["f"])?,
                center: numbers(&c["center"])?,
                distortion: numbers(&c["distortion"])?,
                size: numbers(&c["size"])?,
            },
        })
    }
}

/// A depth picture with all that is needed to show it in space.
#[derive(Clone)]
pub struct Depth {
    pub z: Arc<Vec<u16>>,
    pub size: [usize; 2],
    pub geometry: Geometry,
    /// Nearest and farthest of its colours, in mm.
    pub colours: [f64; 2],
    /// The colour picture taken with it.
    pub picture: Option<Arc<ColorImage>>,
    /// Middle of what is seen, in the scanner's space.
    pub middle: Option<V3>,
}

impl Depth {
    /// Middle of the known depths in a small square around a place in the picture, given in
    /// parts of its width and height; in mm.
    pub fn distance(&self, at: [f64; 2]) -> Option<f64> {
        let [w, h] = self.size;
        let (cx, cy) = ((at[0] * w as f64) as usize, (at[1] * h as f64) as usize);
        let mut near: Vec<u16> = (cy.saturating_sub(4)..(cy + 5).min(h))
            .flat_map(|y| (cx.saturating_sub(4)..(cx + 5).min(w)).map(move |x| y * w + x))
            .map(|i| self.z[i])
            .filter(|&z| z > 0)
            .collect();
        near.sort_unstable();
        (near.len() > 8).then(|| f64::from(near[near.len() / 2]) / 10.0)
    }
}

/// A sticker or a tag on the colour picture, in parts of its width and height.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// The middle of a sticker, or the corners of a tag.
    pub at: Vec<[f64; 2]>,
    /// Of a sticker: its outer edge, as it lies in the picture.
    pub edge: Vec<[f64; 2]>,
    /// The number of a tag.
    pub id: Option<u64>,
    /// The scan knows it.
    pub known: bool,
}

/// None when they were not looked for.
pub fn marks(v: &Value) -> Vec<Mark> {
    let all = |kind: &str| v[kind].as_array().cloned().unwrap_or_default();
    let known = |m: &Value| m["known"] == true;
    let dots = all("stickers").into_iter().filter_map(|m| Some(Mark { at: vec![numbers(&m["picture"])?], edge: m["outline"].as_array()?.iter().map(numbers).collect::<Option<_>>()?, id: None, known: known(&m) }));
    let tags = all("tags").into_iter().filter_map(|m| {
        let at = m["picture"].as_array()?.iter().map(numbers).collect::<Option<_>>()?;
        Some(Mark { at, edge: Vec::new(), id: m["id"].as_u64(), known: known(&m) })
    });
    dots.chain(tags).collect()
}

/// A sticker or a tag of the finished model, in mm.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    /// The middle of a sticker, or the corners of a tag.
    pub at: Vec<V3>,
    pub facing: V3,
    /// Of a sticker: from the middle to its outer edge.
    pub radius: f64,
    /// The number of a tag.
    pub id: Option<u64>,
    /// The scan knows it.
    pub known: bool,
}

impl Spot {
    /// The same in the space that `to` leads to.
    pub fn moved(&self, to: &M4) -> Self {
        Spot { at: self.at.iter().map(|a| place(to, *a)).collect(), facing: turn(to, self.facing), ..self.clone() }
    }

    /// So many points around the middle of a sticker, flat on its surface, at a part of the way
    /// to its edge.
    pub fn around(&self, points: u32, part: f64) -> impl Iterator<Item = V3> {
        let (middle, n, radius) = (self.at[0], self.facing, self.radius * part);
        let u = unit(cross(n, if n[0].abs() < 0.7 * length(n) { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
        let v = unit(cross(n, u));
        (0..points).map(move |k| {
            let (up, side) = (f64::from(k) / f64::from(points) * std::f64::consts::TAU).sin_cos();
            add(add(middle, u, radius * side), v, radius * up)
        })
    }
}

/// Where the scan should be better, found after a pause.
#[derive(Clone, Debug, PartialEq)]
pub struct Thin {
    /// The model it was found on.
    pub version: u64,
    pub advice: String,
    /// The places, and in a few words what is wrong there.
    pub spots: Vec<(Spot, &'static str)>,
}

pub fn thin(v: &Value) -> Option<Thin> {
    let spots = v["spots"].as_array()?.iter().filter_map(|s| {
        let why = match s["kind"].as_str()? {
            "hole" => "Nothing seen here",
            "far" => "Seen from too far away",
            "slant" => "Seen only at a slant",
            _ => "Seen too little",
        };
        Some((Spot { at: vec![numbers(&s["at"])?], facing: numbers(&s["facing"])?, radius: s["radius_mm"].as_f64()?, id: None, known: true }, why))
    });
    Some(Thin { version: v["version"].as_u64()?, advice: v["advice"].as_str()?.into(), spots: spots.collect() })
}

pub fn spots(v: &Value) -> Vec<Spot> {
    let all = |kind: &str| v[kind].as_array().cloned().unwrap_or_default();
    // Those of a model are all known, and nothing is said about it.
    let known = |m: &Value| m["known"] != false;
    let dots = all("stickers").into_iter().filter_map(|m| Some(Spot { at: vec![numbers(&m["at"])?], facing: numbers(&m["facing"])?, radius: m["edge_mm"].as_f64()?, id: None, known: known(&m) }));
    let tags = all("tags").into_iter().filter_map(|m| {
        let at: Vec<V3> = m["corners"].as_array()?.iter().map(numbers).collect::<Option<_>>()?;
        let [a, b, .., d] = at[..] else { return None };
        // The corners go round as one looks at the tag, with y down the picture.
        let (u, v): (V3, V3) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| d[k] - a[k]));
        let facing = [v[1] * u[2] - v[2] * u[1], v[2] * u[0] - v[0] * u[2], v[0] * u[1] - v[1] * u[0]];
        Some(Spot { at, facing, radius: 0.0, id: m["id"].as_u64(), known: known(&m) })
    });
    dots.chain(tags).collect()
}

/// How far to hold the scanner. Closer than 230 mm it loses sight of the object easily; noise
/// grows with the square of the distance.
pub fn advice(mm: usize) -> &'static str {
    match mm {
        0..230 => "too close",
        230..280 => "a little close",
        280..550 => "good",
        550..700 => "a little far",
        _ => "too far",
    }
}

/// What the depth pictures showed so far, so that colours and advice do not flicker.
#[derive(Default)]
pub struct Pictures {
    /// The latest colour pictures; depth arrives later than the one taken with it.
    colors: VecDeque<(u32, Arc<ColorImage>)>,
    range: Option<[f64; 2]>,
    /// The last frame in which stickers and tags were looked for.
    marked: Option<u32>,
}

/// What a new depth picture gives.
pub struct Seen {
    pub image: ColorImage,
    pub depth: Option<Depth>,
    /// Share of pixels with a depth.
    pub found: f64,
    /// The middle distance within the range in use, in mm.
    pub middle: Option<usize>,
}

impl Pictures {
    pub fn forget_colors(&mut self) {
        self.colors.clear();
        self.marked = None;
    }

    /// Whether the colour picture is only to be shown with its stickers and tags. They are found
    /// a little later, and on a newer picture they would lie beside what they mark.
    pub fn marked(&self) -> bool {
        self.marked.is_some()
    }

    /// What was found with a depth picture, and the colour picture it was found in. None when
    /// nothing changes: some depth pictures have no colour picture, and the last marks stay then.
    pub fn marks(&mut self, raw: &Raw) -> Option<(Vec<Mark>, Option<Arc<ColorImage>>)> {
        if raw.geometry["marks"].is_object() {
            self.marked = Some(raw.frame);
            let picture = self.colors.iter().find(|c| c.0 == raw.frame).map(|c| c.1.clone());
            return Some((marks(&raw.geometry["marks"]), picture));
        }
        self.marked.take_if(|last| last.abs_diff(raw.frame) > 5).map(|_| (Vec::new(), None))
    }

    /// An overexposed pixel (255) becomes red, and dark areas brighter.
    pub fn infrared(raw: &Raw) -> ColorImage {
        let grey: [Color32; 256] = std::array::from_fn(|v| match v {
            255 => Color32::from_rgb(255, 32, 32),
            _ => Color32::from_gray(((v as f64 - 14.0).max(0.0) / 241.0).sqrt().mul_add(255.0, 0.5) as u8),
        });
        image(raw.size, raw.data.iter().map(|&v| grey[v as usize]).collect())
    }

    /// Balanced for the scanner's white light, measured on a white object. The same as in the
    /// scanner program.
    pub fn color(&mut self, raw: &Raw) -> Arc<ColorImage> {
        let lift = [1.87, 1.0, 1.73].map(|gain| -> [u8; 256] { std::array::from_fn(|v| (((v as f64 - 12.0).max(0.0) * gain / 243.0).min(1.0).sqrt() * 255.0) as u8) });
        let pixels = raw.data.chunks_exact(3).map(|p| Color32::from_rgb(lift[0][p[0] as usize], lift[1][p[1] as usize], lift[2][p[2] as usize]));
        let made = Arc::new(image(raw.size, pixels.collect()));
        self.colors.push_back((raw.frame, made.clone()));
        if self.colors.len() > 10 {
            self.colors.pop_front();
        }
        made
    }

    /// `used` are the nearest and farthest distance that go into the model.
    pub fn depth(&mut self, raw: &Raw, used: [f64; 2]) -> Seen {
        let z: Vec<u16> = raw.data.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        let mut bins = [0usize; 1100];
        let mut count = 0;
        for &v in z.iter().filter(|&&v| v > 0) {
            bins[(v as usize / 10).min(1099)] += 1;
            count += 1;
        }
        if count > 500 {
            let at = |share: f64| {
                let mut sum = 0;
                bins.iter().position(|n| {
                    sum += n;
                    sum as f64 >= count as f64 * share
                })
            };
            let low = at(0.02).unwrap_or(0) as f64;
            let now = [low, (at(0.98).unwrap_or(0) as f64).max(low + 20.0)];
            self.range = Some(self.range.map_or(now, |r| [r[0] + 0.2 * (now[0] - r[0]), r[1] + 0.2 * (now[1] - r[1])]));
        }
        let pixels = match self.range {
            // Near is red, far is blue.
            Some([near, far]) => {
                let rainbow: [Color32; 256] = std::array::from_fn(|k| {
                    let h = k as f32 / 255.0 * 4.0;
                    let ramp = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                    Color32::from_rgb(ramp(2.0 - h), ramp(h.min(4.0 - h)), ramp(h - 2.0))
                });
                let k = 255.0 / ((far - near) * 10.0);
                z.iter().map(|&v| if v == 0 { Color32::BLACK } else { rainbow[((f64::from(v) - near * 10.0) * k).clamp(0.0, 255.0) as usize] }).collect()
            }
            None => vec![Color32::BLACK; z.len()],
        };
        let used_bins = &bins[(used[0] as usize).min(1099)..=(used[1] as usize).min(1099)];
        let known: usize = used_bins.iter().sum();
        let mut sum = 0;
        let middle = used_bins.iter().position(|n| {
            sum += n;
            sum * 2 >= known
        });
        let middle = middle.filter(|_| known * 50 > z.len()).map(|i| i + used[0] as usize);
        let found = count as f64 / z.len().max(1) as f64;
        let depth = Geometry::read(&raw.geometry).zip(self.range).map(|(geometry, colours)| Depth {
            middle: centre(&z, raw.size[0], &geometry),
            z: Arc::new(z),
            size: raw.size,
            geometry,
            colours,
            picture: self.colors.iter().find(|p| p.0 == raw.frame).or(self.colors.back()).map(|p| p.1.clone()),
        });
        Seen { image: image(raw.size, pixels), depth, found, middle }
    }

    /// A new session starts with nothing seen.
    pub fn restart(&mut self) {
        *self = Self::default();
    }
}

fn image(size: [usize; 2], mut pixels: Vec<Color32>) -> ColorImage {
    pixels.resize(size[0] * size[1], Color32::BLACK);
    ColorImage::new(size, pixels)
}

/// The median point of some of the picture.
fn centre(z: &[u16], width: usize, g: &Geometry) -> Option<V3> {
    let known: Vec<[f64; 3]> = z
        .iter()
        .enumerate()
        .step_by(37)
        .filter(|(_, z)| **z > 0)
        .map(|(i, z)| {
            let z = f64::from(*z) / 10.0;
            [((i % width) as f64 - g.cx) * z / g.f, ((i / width) as f64 - g.cy) * z / g.f, z]
        })
        .collect();
    (known.len() > 100).then(|| {
        [0, 1, 2].map(|k| {
            let mut v: Vec<f64> = known.iter().map(|p| p[k]).collect();
            v.sort_unstable_by(f64::total_cmp);
            v[v.len() / 2]
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_stickers_and_tags() {
        assert!(marks(&Value::Null).is_empty() && spots(&Value::Null).is_empty());
        let corners = [[0.1, 0.1], [0.2, 0.1], [0.2, 0.2], [0.1, 0.2]];
        let seen = marks(&json!({
            "stickers": [{ "picture": [0.5, 0.25], "outline": corners, "known": true }, { "picture": [0.5] }],
            "tags": [{ "id": 17, "picture": corners, "known": false }],
        }));
        assert_eq!(seen, [Mark { at: vec![[0.5, 0.25]], edge: corners.to_vec(), id: None, known: true }, Mark { at: corners.to_vec(), edge: Vec::new(), id: Some(17), known: false }]);
        // As the scanner sees a tag, with y down and z away from it: it faces the scanner.
        let square = [[0.0, 0.0, 400.0], [20.0, 0.0, 400.0], [20.0, 20.0, 400.0], [0.0, 20.0, 400.0]];
        let known = spots(&json!({ "stickers": [{ "at": [1, 2, 3], "facing": [0, 0, 1], "radius_mm": 2, "edge_mm": 3 }], "tags": [{ "id": 17, "corners": square }] }));
        assert_eq!(known[0], Spot { at: vec![[1.0, 2.0, 3.0]], facing: [0.0, 0.0, 1.0], radius: 3.0, id: None, known: true });
        assert!(known.len() == 2 && known[1].id == Some(17) && known[1].facing[2] < 0.0);
        // Seen by the scanner, which looks along y in the space shown.
        let live = spots(&json!({ "stickers": [{ "at": [10, 20, 400], "facing": [0, 0, -1], "edge_mm": 5, "known": false }] }));
        let shown = live[0].moved(&crate::camera::UPRIGHT);
        assert_eq!((shown.at[0], shown.facing.map(|v| v + 0.0), shown.known), ([10.0, 400.0, -20.0], [0.0, -1.0, 0.0], false));
    }

    #[test]
    fn marks_stay_with_their_picture_and_over_short_gaps() {
        let mut p = Pictures::default();
        let color = p.color(&Raw { frame: 7, ..raw(2, [1, 1], vec![200, 200, 200]) });
        p.color(&Raw { frame: 8, ..raw(2, [1, 1], vec![9, 9, 9]) });
        let depth = |frame, marks: Value| Raw { frame, geometry: json!({ "marks": marks }), ..raw(3, [1, 1], vec![0, 0]) };
        assert!(p.marks(&depth(6, Value::Null)).is_none() && !p.marked());
        let (found, picture) = p.marks(&depth(7, json!({ "stickers": [{ "picture": [0.5, 0.5], "outline": [] }], "tags": [] }))).unwrap();
        assert!(found.len() == 1 && Arc::ptr_eq(&picture.unwrap(), &color) && p.marked());
        // One picture without; then none any more, as when the last kind was unticked.
        assert!(p.marks(&depth(9, Value::Null)).is_none() && p.marked());
        assert!(p.marks(&depth(13, Value::Null)).unwrap().0.is_empty() && !p.marked());
    }

    fn raw(view: usize, size: [usize; 2], data: Vec<u8>) -> Raw {
        let color = json!({ "rotation": [[1, 0, 0], [0, 1, 0], [0, 0, 1]], "translation": [0, 0, 0], "f": [500, 500], "center": [50, 50], "distortion": [0, 0, 0, 0, 0], "size": [100, 100] });
        Raw { view, frame: 7, size, data: Arc::new(data), geometry: json!({ "f": 500.0, "cx": 50.0, "cy": 50.0, "color": color }) }
    }

    #[test]
    fn overexposed_pixels_stand_out() {
        let shown = Pictures::infrared(&raw(0, [3, 1], vec![0, 254, 255]));
        assert_eq!(shown.pixels, [Color32::BLACK, Color32::from_gray(254), Color32::from_rgb(255, 32, 32)]);
    }

    #[test]
    fn a_flat_wall_is_seen_where_it_is() {
        let mut p = Pictures::default();
        // Nothing on the left half, 400 mm on the right.
        let z: Vec<u8> = (0..100 * 100).flat_map(|i| if i % 100 < 50 { 0u16 } else { 4000 }.to_le_bytes()).collect();
        p.color(&raw(2, [1, 1], vec![200, 200, 200]));
        let seen = p.depth(&raw(3, [100, 100], z.clone()), [0.0, 1000.0]);
        assert_eq!((seen.found, seen.middle), (0.5, Some(400)));
        assert_eq!((seen.image.pixels[0], seen.image.pixels[99]), (Color32::BLACK, Color32::from_rgb(255, 0, 0)));
        let d = seen.depth.unwrap();
        assert!(d.picture.is_some());
        assert_eq!((d.distance([0.8, 0.5]), d.distance([0.2, 0.5])), (Some(400.0), None));
        let middle = d.middle.unwrap();
        assert!((middle[0] - 20.0).abs() < 2.0 && middle[2] == 400.0, "{middle:?}");
        // What is out of the range in use gives no advice.
        assert_eq!(p.depth(&raw(3, [100, 100], z), [0.0, 300.0]).middle, None);
    }

    #[test]
    fn colours_change_slowly() {
        let mut p = Pictures::default();
        let wall = |mm: u16| raw(3, [100, 100], (mm * 10).to_le_bytes().repeat(10_000));
        p.depth(&wall(300), [0.0, 1000.0]);
        p.depth(&wall(400), [0.0, 1000.0]);
        assert_eq!(p.range, Some([320.0, 340.0]));
    }
}
