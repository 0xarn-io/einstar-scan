//! How good is the depth right now? Answered by looking at anything flat: how far its points
//! scatter, where depth is missing, and whether something flat comes out flat.

use std::path::Path;

use serde_json::{json, Value};

use crate::board::solved;
use crate::calibration::{Calibration, Vec3};
use crate::check::{median, rows_apart, turned};
use crate::depth::{self, fit_tilt, Live, USUAL_TILT};
use crate::planes::{self, cross, normalize};
use crate::track::dot;

/// Frames looked at: the first ones show how the cameras have shifted, as when scanning starts.
const FRAMES: usize = 5;
/// The scatter is taken from areas this many pixels wide: what bends slower is the thing's own shape.
const AREA: usize = 32;
/// The scatter of a good picture, in pixels of disparity. Measured on a desk 27 to 70 cm away: 0.016 to 0.022.
const USUAL: f64 = 0.02;
/// What scatters less than this, in mm, is good at any distance.
const FINE: f64 = 0.03;
/// Gaps in a row up to this many pixels are missing depth; wider ones may be things that stand on it.
const GAP: usize = 40;
/// Something this small, in pixels, says nothing about bending.
const LARGE: usize = 30_000;
/// How far a flat thing may seem to bend, as a multiple of what `planes` takes for flat.
const BENT: f64 = 6.0;
/// A step between two pixels side by side, in mm, that is none of bending.
const STEP: f64 = 0.4;

/// What a flat thing shows.
#[derive(Debug)]
pub struct Flat {
    pub distance: f64,
    pub size: [f64; 2],
    /// Scatter of the points around the surface, in mm, and what a good picture has there.
    pub noise: f64,
    pub usual: f64,
    /// Share of the pixels on the thing that have no depth.
    pub holes: f64,
    /// Share of it that lies in wide places without depth.
    pub patches: f64,
    /// How far it is from flat from one end to the other, in mm, where it is large enough to tell.
    pub bow: Option<f64>,
}

/// Measures the largest flat thing in each of `frames` by itself, as the scanner may move, and takes
/// the middle of it. `reach` is focal length times the distance between the cameras: what one pixel
/// of disparity means in depth follows from it.
pub fn measure(frames: &[Vec<Option<Vec3>>], width: usize, reach: f64) -> Option<Flat> {
    let mut all: Vec<Flat> = frames.iter().filter_map(|f| one(f, width, reach)).collect();
    all.sort_by(|a, b| a.bow.unwrap_or(-1.0).total_cmp(&b.bow.unwrap_or(-1.0)));
    let noise = median(&mut all.iter().map(|f| f.noise).collect::<Vec<_>>())?;
    let mean = |of: fn(&Flat) -> f64| all.iter().map(of).sum::<f64>() / all.len() as f64;
    let (holes, patches) = (mean(|f| f.holes), mean(|f| f.patches));
    Some(Flat { noise, holes, patches, ..all.swap_remove(all.len() / 2) })
}

fn one(frame: &[Option<Vec3>], width: usize, reach: f64) -> Option<Flat> {
    let face = planes::find(frame, &vec![false; frame.len()], width).into_iter().next()?;
    let (mut centre, mut normal, mut is, mut pixels) = (face.centre, face.normal, Vec::new(), Vec::new());
    // The plane found may lie along one end of something bent, and the other end is then too far off
    // it: so it is laid through all that was found, and the search goes again.
    for round in 0..3 {
        if round > 0 {
            (centre, normal) = planes::fit(&pixels.iter().filter_map(|&i: &usize| frame[i]).collect::<Vec<_>>());
        }
        // What bends away from the plane belongs to the thing as long as it goes on without a step.
        let off: Vec<Option<f64>> = frame.iter().map(|p| {
            let p = p.as_ref()?;
            Some(dot(std::array::from_fn(|k| p[k] - centre[k]), normal)).filter(|d| d.abs() < BENT * planes::tolerance(p[2]))
        }).collect();
        is = vec![false; frame.len()];
        pixels = face.pixels.iter().copied().filter(|&i| off[i].is_some()).collect();
        pixels.iter().for_each(|&i| is[i] = true);
        let mut next = 0;
        while next < pixels.len() {
            let i = pixels[next];
            next += 1;
            let Some(here) = off[i] else { continue };
            let around = [(i % width > 0).then(|| i - 1), (i % width + 1 < width).then(|| i + 1), i.checked_sub(width), Some(i + width).filter(|&j| j < is.len())];
            for j in around.into_iter().flatten() {
                if !is[j] && off[j].is_some_and(|there| (there - here).abs() < STEP) {
                    is[j] = true;
                    pixels.push(j);
                }
            }
        }
    }
    let u = normalize(cross(normal, if normal[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    let v = cross(normal, u);
    // In the plane of the thing: to its side, up, and off it.
    let on = |p: &Vec3| {
        let d = std::array::from_fn(|k| p[k] - centre[k]);
        [dot(d, u), dot(d, v), dot(d, normal)]
    };

    // Between the first and the last pixel of the thing in each row.
    let (mut inside, mut missing, mut wide) = (0usize, 0usize, 0usize);
    for (row, seen) in is.chunks(width).zip(frame.chunks(width)) {
        let (Some(a), Some(b)) = (row.iter().position(|i| *i), row.iter().rposition(|i| *i)) else { continue };
        inside += b + 1 - a;
        for gap in seen[a..=b].split(Option::is_some).map(<[_]>::len) {
            *(if gap <= GAP { &mut missing } else { &mut wide }) += gap;
        }
    }

    // A plane through each small area; the points scatter around it. Poor depth leaves many pixels out.
    let mut scatter = Vec::new();
    for y in (0..frame.len() / width).step_by(AREA) {
        for x in (0..width).step_by(AREA) {
            let near: Vec<Vec3> = (y..(y + AREA).min(frame.len() / width))
                .flat_map(|y| (y * width + x)..(y * width + (x + AREA).min(width)))
                .filter(|&i| is[i])
                .filter_map(|i| frame[i].as_ref().map(on))
                .collect();
            if near.len() * 5 < AREA * AREA * 2 {
                continue;
            }
            let (centre, normal) = planes::fit(&near);
            let off: f64 = near.iter().map(|p| dot(std::array::from_fn(|k| p[k] - centre[k]), normal).powi(2)).sum();
            scatter.push((off / near.len() as f64).sqrt());
        }
    }
    let noise = median(&mut scatter)?;

    let whole: Vec<Vec3> = pixels.iter().filter_map(|&i| frame[i]).collect();
    let size = planes::rectangle(&whole, centre, normal);
    // The evenly curved surface through all of it: how far that is from a plane, from its lowest to its highest place.
    let bow = (pixels.len() >= LARGE).then(|| {
        let scale = size[0] / 2.0;
        let terms = |[x, y, _]: Vec3| {
            let (x, y) = (x / scale, y / scale);
            [1.0, x, y, x * x, x * y, y * y]
        };
        let mut seen: Vec<Vec3> = pixels.iter().step_by(3).filter_map(|&i| frame[i].as_ref().map(on)).collect();
        seen.retain(|p| p[2].abs() < BENT * planes::tolerance(centre[2]));
        let mut c = [0.0; 6];
        // A rounded edge goes on without a step, too, but not evenly: what does not fit is left out.
        for _ in 0..4 {
            let (mut m, mut r) = ([[0.0; 6]; 6], [0.0; 6]);
            for p in &seen {
                let t = terms(*p);
                for i in 0..6 {
                    for j in 0..6 {
                        m[i][j] += t[i] * t[j];
                    }
                    r[i] += t[i] * p[2];
                }
            }
            c = solved(m, r)?;
            let off = |p: &Vec3| (p[2] - terms(*p).iter().zip(&c).map(|(t, c)| t * c).sum::<f64>()).abs();
            let limit = 4.0 * median(&mut seen.iter().map(off).collect::<Vec<_>>())?;
            seen.retain(|p| off(p) <= limit);
        }
        let surface: Vec<Vec3> = seen.iter().map(|p| [p[0], p[1], terms(*p).iter().zip(&c).map(|(t, c)| t * c).sum()]).collect();
        // Leaning is not bending.
        let (centre, normal) = planes::fit(&surface);
        let mut heights: Vec<f64> = surface.iter().map(|p| dot(std::array::from_fn(|k| p[k] - centre[k]), normal)).collect();
        heights.sort_by(f64::total_cmp);
        // The outermost hundredth of the points may be strays.
        let skip = heights.len() / 100;
        Some(heights[heights.len() - 1 - skip] - heights[skip])
    }).flatten();

    let distance = centre[2];
    Some(Flat {
        distance,
        size,
        noise,
        usual: (USUAL * distance * distance / reach).max(FINE),
        holes: missing as f64 / inside.max(1) as f64,
        patches: wide as f64 / inside.max(1) as f64,
        bow,
    })
}

/// In plain words: a title, and what to know or do.
pub fn told(flat: &Flat, apart: Option<f64>) -> Value {
    let worse = flat.noise / flat.usual;
    // A flat thing may come out this far from flat on either side without the lenses being to blame.
    let allowed = (0.002 * flat.size[0]).max(0.2);
    let bent = flat.bow.is_some_and(|b| b > 2.0 * allowed);
    let rows = apart.is_some_and(|a| a > 0.5);
    let title = match () {
        _ if rows => "The lenses may have shifted",
        _ if bent => "This comes out bent",
        _ if worse > 3.0 || flat.holes > 0.2 => "Depth is poor here",
        _ if worse > 1.7 || flat.holes > 0.05 => "Depth is fair here",
        _ => "Depth is good",
    };
    let mut text = vec![format!("{:.0} cm away, points scatter by {:.2} mm; a good picture has {:.2} mm there.", flat.distance / 10.0, flat.noise, flat.usual)];
    text.push(match flat.holes {
        h if h < 0.005 => "It has no small gaps.".into(),
        h => format!("Small gaps without depth take {:.0} % of it.", (100.0 * h).max(1.0)),
    });
    if flat.patches >= 0.01 {
        text.push(format!("Wider places without depth take {:.0} % of it: dark or shiny spots, or things that stand there.", 100.0 * flat.patches));
    }
    if worse > 1.7 || flat.holes > 0.05 {
        text.push("Shiny, very dark or very bright surfaces do that, and so does looking at them from a low angle. Try something dull and light, seen straight on.".into());
    }
    match flat.bow {
        Some(b) if bent => text.push(format!("It comes out bent by {b:.1} mm over {:.0} cm. Turn the thing by a quarter and check again: if the bend turns with it, the thing is bent; if not, calibrate.", flat.size[0] / 10.0)),
        Some(b) => text.push(format!("It is flat to {b:.1} mm over {:.0} cm.", flat.size[0] / 10.0)),
        None => text.push("It is too small in the picture to say whether the lenses still agree. Something flat that fills most of the picture shows that.".into()),
    }
    if rows {
        text.push("The two cameras do not agree on where things are. Calibrate.".into());
    }
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    json!({
        "title": title, "text": text.join(" "), "good": title == "Depth is good",
        "distance_mm": flat.distance.round(), "size_mm": flat.size.map(f64::round), "noise_mm": round(flat.noise), "usual_mm": round(flat.usual),
        "missing_percent": round(100.0 * flat.holes), "wide_gaps_percent": round(100.0 * flat.patches), "bow_mm": flat.bow.map(round), "rows_apart_px": apart.map(round),
    })
}

/// The check over a folder of captured pairs, in which the scanner looks at something flat.
pub fn run(calib: &Calibration, dir: &Path) -> Result<Value, String> {
    let stems = depth::list(dir)?;
    let pairs = stems.iter().take(FRAMES).map(|s| depth::read_pair(dir, s)).collect::<Result<Vec<_>, _>>()?;
    let mut rows = Vec::new();
    for (ir0, ir1) in &pairs {
        rows.extend(depth::sight(calib, ir0, ir1)?.rows);
    }
    let calib = turned(calib, fit_tilt(&rows, USUAL_TILT).unwrap_or_default());
    let (mut frames, mut f) = (Vec::new(), 0.0);
    rows.clear();
    for (ir0, ir1) in &pairs {
        let seen = depth::sight(&calib, ir0, ir1)?;
        rows.extend(seen.rows);
        frames.push(seen.points);
        f = seen.f;
    }
    let [baseline, _] = depth::views(&calib)?;
    let flat = measure(&frames, Live::SIZE.0, f * baseline).ok_or("Nothing flat is seen. Point the scanner at a table, a wall or a sheet of cardboard, 25 to 40 cm away.")?;
    Ok(told(&flat, rows_apart(&rows, f, [0.0; 3])))
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 360;
    const H: usize = 288;
    const F: f64 = 290.0;

    /// A flat board 300 mm away that leans by `lean`, bent by `bow` mm from its middle to its sides, with
    /// this much noise and this share of its pixels missing.
    fn board(lean: f64, bow: f64, noise: f64, holes: f64) -> Vec<Option<Vec3>> {
        let mut seed = 1u64;
        let mut random = move || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 40) as f64 / (1u64 << 24) as f64 - 0.5
        };
        (0..W * H).map(|i| {
            let (x, y) = ((i % W) as f64 - 180.0, (i / W) as f64 - 144.0);
            let z = 300.0 / (1.0 - lean * x / F) + bow * (x / 180.0).powi(2) + noise * 12f64.sqrt() * random();
            (random() + 0.5 >= holes).then_some([x * z / F, y * z / F, z])
        }).collect()
    }

    const REACH: f64 = F * 160.0;

    #[test]
    fn a_flat_thing_says_how_good_the_depth_is() {
        let good = measure(&[board(0.1, 0.0, 0.05, 0.0), board(0.1, 0.0, 0.05, 0.0)], W, REACH).unwrap();
        assert!((good.noise - 0.05).abs() < 0.01 && good.holes < 0.001 && good.patches == 0.0 && good.bow.unwrap() < 0.05, "{good:?}");
        assert!((good.size[0] - 372.0).abs() < 10.0, "{good:?}");
        assert_eq!(told(&good, Some(0.1))["title"], "Depth is good");
        // A third of it missing, evenly: poor, and not "nothing flat".
        let poor = measure(&[board(0.1, 0.0, 0.05, 0.3)], W, REACH).unwrap();
        assert!((poor.holes - 0.3).abs() < 0.03, "{poor:?}");
        assert_eq!(told(&poor, Some(0.1))["title"], "Depth is poor here");
    }

    #[test]
    fn a_wide_place_without_depth_is_said() {
        let mut glare = board(0.0, 0.0, 0.05, 0.0);
        (100..200).for_each(|y| glare[y * W + 100..y * W + 200].fill(None));
        let seen = measure(&[glare], W, REACH).unwrap();
        assert!((seen.patches - 0.096).abs() < 0.01 && seen.holes < 0.001, "{seen:?}");
        assert!(told(&seen, None)["text"].as_str().unwrap().contains("Wider places without depth take 10 %"));
    }

    #[test]
    fn a_bent_picture_of_something_flat_points_at_the_lenses() {
        let bent = measure(&[board(0.1, 3.0, 0.05, 0.0)], W, REACH).unwrap();
        assert!((bent.bow.unwrap() - 2.9).abs() < 0.5, "{bent:?}");
        assert!((bent.size[0] - 372.0).abs() < 10.0, "{bent:?}");
        assert_eq!(told(&bent, None)["title"], "This comes out bent");
        assert_eq!(told(&measure(&[board(0.1, 0.0, 0.05, 0.0)], W, REACH).unwrap(), Some(1.2))["title"], "The lenses may have shifted");
    }

    #[test]
    fn a_turning_scanner_or_one_bad_picture_bends_nothing() {
        let mut frames = vec![vec![None; W * H]];
        frames.extend((0..4).map(|k| board(0.1 + 0.01 * k as f64, 0.0, 0.05, 0.0)));
        let flat = measure(&frames, W, REACH).unwrap();
        assert!(flat.bow.unwrap() < 0.05, "{flat:?}");
        assert_eq!(told(&flat, None)["title"], "Depth is good");
    }

    #[test]
    fn nothing_flat_is_no_answer() {
        assert!(measure(&[vec![None; W * H]], W, 1.0).is_none() && measure(&[], W, 1.0).is_none());
    }
}
