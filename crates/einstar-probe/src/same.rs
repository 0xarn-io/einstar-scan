//! Finds how two scans of the same object lie to each other, by the numbered tags that both
//! saw.

use std::path::Path;

use serde_json::{json, Value};

use crate::depth::cores;
use crate::frames::{Notes, Recording};
use crate::infrared::chosen;
use crate::markers::Ticked;
use crate::scan::{Scan, RANGE};
use crate::stickers::Board;
use crate::thing::Thing;
use crate::refine::{spread, Progress, STOPPED};
use crate::track::{Pose, Surface};

/// More frames only take longer.
const FRAMES: usize = 400;

/// The stickers and tags of a saved scan, in its own space, and how its files are levelled.
fn board(dir: &Path) -> Result<(Board, Option<Pose>), String> {
    crate::frames::whole(dir)?;
    let (recording, notes) = (Recording::open(dir)?, Notes::load(dir)?);
    Ok((learn(&recording, &notes, None, &mut |_, _| true)?, notes.level.is_some().then(|| notes.stands())))
}

/// The stickers and tags of a saved scan, all or only those on an object.
pub fn learn(recording: &Recording, notes: &Notes, only: Option<&Thing>, progress: Progress) -> Result<Board, String> {
    let range = notes.range.unwrap_or(RANGE);
    let markers = notes.markers.clone().unwrap_or_else(Ticked::all);
    let placed: Vec<(usize, _)> = recording.poses(notes).into_iter().enumerate().filter_map(|(i, p)| Some((i, p?))).collect();
    let mut board = Board::default();
    let picked: Vec<_> = placed.iter().step_by(placed.len().div_ceil(FRAMES).max(1)).collect();
    for (n, part) in picked.chunks(2 * cores()).enumerate() {
        if !progress("Looking for stickers and tags", (n * 2 * cores()) as f64 / picked.len() as f64) {
            return Err(STOPPED.into());
        }
        let seen = spread(part.len(), |k| {
            let frame = recording.read(part[k].0)?;
            let mut surface = Surface::new(&frame.depth, frame.size, frame.lens, range, 1);
            if let Some(thing) = only {
                let own = thing.seen(&surface, &part[k].1);
                let depth: Vec<u16> = frame.depth.iter().zip(own).map(|(z, own)| z * u16::from(own)).collect();
                surface = Surface::new(&depth, frame.size, frame.lens, range, 1);
            }
            // What infrared pictures showed is only known for the whole scan, not for one thing in it.
            let lit = if only.is_none() { chosen(&frame.stickers, &markers) } else { Vec::new() };
            Ok::<_, String>([Scan::stickers(frame.color.as_deref(), &frame.camera, &surface, &markers), lit].concat())
        });
        for (seen, (_, pose)) in seen.into_iter().zip(part) {
            board.learn(pose, &seen?);
        }
    }
    Ok(board)
}

/// Where the first scan lies in the space of the second one.
pub fn run(dir: &Path, other: &Path) -> Result<Value, String> {
    let ((first, level), (second, other_level)) = (board(dir)?, board(other)?);
    let (pose, together, common) = first.within(&second).ok_or("The two scans have no numbered tags in common, or most of those were moved")?;
    // What is saved of a scan stands upright, which its own space does not.
    let saved = level.zip(other_level).map(|(a, b)| b.after(&pose).after(&a.inverse()).columns());
    // A single tag cannot show that it was moved in between.
    Ok(json!({ "place": pose.columns(), "place_saved": saved, "tags_together": together, "tags_in_common": common, "certain": together > 1 }))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::calibration::{mul, Camera};
    use crate::frames::{Frame, Recorder};
    use crate::markers::Ticked;
    use crate::scan::tests::{photograph, place, start, LENS};
    use crate::stickers;
    use crate::tags::tests::{code, paint};

    /// A printed tag on the table: its pattern, where, how it is turned, how wide it is.
    pub type Tag = (u64, [f64; 2], f64, f64);

    fn tag(id: usize, x: f64, z: f64, turn: f64, size: f64) -> Tag {
        (code(id), [x, z], turn, size)
    }

    /// The colour picture of a bare table with tags, as `photograph` sees it: somewhat dark,
    /// with noise.
    pub fn picture(at: &Pose, tags: &[Tag], seed: u32) -> Vec<u8> {
        let (w, h) = (640, 512);
        spread(h, |row| {
            let mut out = Vec::with_capacity(w * 3);
            let mut noise = (seed * 977 + row as u32) | 1;
            for col in 0..w {
                let sum: f64 = (0..16).map(|k| {
                    let (x, y) = (col as f64 + f64::from(k % 4) * 0.35 - 0.525, row as f64 + f64::from(k / 4) * 0.35 - 0.525);
                    let way = mul(&at.r, [(x - 319.75) / 500.0, (y - 255.75) / 500.0, 1.0]);
                    let far = -at.t[1] / way[1];
                    let on = [at.t[0] + far * way[0], at.t[2] + far * way[2]];
                    for &(code, [tx, tz], turn, size) in tags {
                        // Seen from above, x goes to the right and z up.
                        let (s, c) = turn.to_radians().sin_cos();
                        let (dx, dy) = (on[0] - tx, tz - on[1]);
                        if let Some(white) = paint(code, [(dx * c + dy * s) / size + 0.5, (dy * c - dx * s) / size + 0.5]) {
                            return if white { 170.0 } else { 18.0 };
                        }
                    }
                    80.0
                }).sum();
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                out.extend([(sum / 16.0 + f64::from((noise >> 16) % 7) - 3.0).clamp(0.0, 255.0) as u8; 3]);
            }
            out
        }).concat()
    }

    /// Moved along the table and turned about its upright axis.
    fn from(x: f64, z: f64, degrees: f64) -> Pose {
        let p = place(degrees);
        Pose { r: p.r, t: [p.t[0] + x, p.t[1], p.t[2] + z] }
    }

    pub fn four() -> Vec<Tag> {
        vec![tag(3, 0.0, 0.0, 10.0, 24.0), tag(17, 90.0, 40.0, 75.0, 24.0), tag(102, -80.0, 60.0, 200.0, 24.0), tag(586, 20.0, -90.0, 310.0, 24.0)]
    }

    /// The same look, but the patterns are none of the known ones.
    fn unknown(tags: &[Tag]) -> Vec<Tag> {
        tags.iter().map(|t| (t.0 ^ 0b1_0100_1010_0100_0001, t.1, t.2, t.3)).collect()
    }

    #[test]
    fn tags_are_placed_in_space() {
        let camera = Camera { fx: 500.0, fy: 500.0, cx: 319.75, cy: 255.75, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        for (at, size) in [(from(0.0, 0.0, 0.0), 24.0), (from(20.0, 10.0, 140.0), 16.0), (from(0.0, 0.0, 60.0), 12.0)] {
            let tags: Vec<Tag> = four().iter().map(|t| (t.0, t.1, t.2, size)).collect();
            let surface = Surface::new(&photograph(&at, false, 5), crate::depth::Live::SIZE, LENS, RANGE, 4);
            let seen = stickers::find(&picture(&at, &tags, 5), (640, 512), &camera, &surface, &Ticked::all());
            let mut worst = 0.0f64;
            for s in &seen {
                let (id, corner) = (s.code.unwrap() / 4, s.code.unwrap() % 4);
                let t = tags.iter().find(|t| t.0 == code(id.into())).unwrap();
                let (x, y) = ([-0.5, 0.5, 0.5, -0.5][usize::from(corner)] * size, [-0.5, -0.5, 0.5, 0.5][usize::from(corner)] * size);
                let (sin, cos) = t.2.to_radians().sin_cos();
                let truth = [t.1[0] + x * cos - y * sin, 0.0, t.1[1] - x * sin - y * cos];
                let p = at.apply(s.at);
                worst = worst.max((0..3).map(|k| (p[k] - truth[k]).powi(2)).sum::<f64>().sqrt());
            }
            println!("{size} mm: {} corners, at most {worst:.2} mm off", seen.len());
            assert!(seen.len() >= 12 && worst < 0.4);
        }
    }

    /// Scans a bare table from one side, looks away, and comes back turned and aside. Frames
    /// until the place is found again, and how far off it and the ten after it are.
    fn come_back(tags: &[Tag], to: &Pose) -> Option<(Option<u32>, f64)> {
        let mut scan = start()?;
        let mut first = Pose::default();
        for i in 0..12 {
            let at = from(f64::from(i), 0.0, f64::from(i) * 2.0);
            let step = scan.add(i, &photograph(&at, false, i), Some(&picture(&at, tags, i))).unwrap();
            if i == 0 {
                first = step.pose.after(&at.inverse());
            }
        }
        for i in 12..24 {
            scan.add(i, &vec![0; crate::depth::Live::SIZE.0 * crate::depth::Live::SIZE.1], None).unwrap();
        }
        let (mut found, mut off) = (None, 0.0f64);
        for i in 0..12 {
            let at = Pose { r: to.r, t: [to.t[0] + f64::from(i) * 3.0, to.t[1], to.t[2]] };
            let step = scan.add(24 + i, &photograph(&at, false, 50 + i), Some(&picture(&at, tags, 50 + i))).unwrap();
            if step.problem.is_none() {
                found = found.or(Some(i));
                off = off.max(first.after(&at).distance(&step.pose).0);
            }
        }
        Some((found, off))
    }

    #[test]
    fn a_tag_brings_the_scan_back() {
        // From the other side and far aside. One small tag tells the direction less exactly.
        for (what, tags, to, most) in [("four tags", four(), from(10.0, 5.0, 170.0), 0.5), ("one tag", four()[..1].to_vec(), from(-30.0, 20.0, 100.0), 3.0)] {
            let Some((found, off)) = come_back(&tags, &to) else { return };
            let without = come_back(&unknown(&tags), &to).unwrap();
            println!("{what}: found after {found:?} frames, at most {off:.2} mm off; the same without reading them: {:?}, {:.1} mm", without.0, without.1);
            assert!(found == Some(0) && off < most, "{what}: {found:?}, {off} mm off");
            assert!(without.0.is_none() || without.1 > 20.0, "{what} do not matter here");
        }
    }

    #[test]
    fn a_moved_or_doubled_tag_does_no_harm() {
        let Some(mut scan) = start() else { return };
        let mut tags = four();
        let mut first = Pose::default();
        for i in 0..40 {
            if i == 10 {
                tags[1].1 = [60.0, 100.0];
                tags.push(tag(3, -60.0, -60.0, 0.0, 24.0));
            }
            let at = from(f64::from(i), 0.0, f64::from(i));
            let step = scan.add(i, &photograph(&at, false, i), Some(&picture(&at, &tags, i))).unwrap();
            if i == 0 {
                first = step.pose.after(&at.inverse());
            }
            let off = first.after(&at).distance(&step.pose).0;
            assert!(step.problem.is_none() && off < 1.0, "frame {i}: {:?}, {off} mm off", step.problem);
        }
        // The moved one was learned anew, and is now as good as any.
        let at = from(40.0, 60.0, 180.0);
        let step = scan.add(80, &photograph(&at, false, 80), Some(&picture(&at, &tags[1..2], 80))).unwrap();
        let off = first.after(&at).distance(&step.pose).0;
        assert!(step.problem.is_none() && off < 2.0, "{:?}, {off} mm off", step.problem);
    }

    #[test]
    fn tags_pull_two_parts_together() {
        let Some(mut scan) = start() else { return };
        let scans = std::env::temp_dir().join(format!("einstar-tags-{}", std::process::id()));
        let recorder = Recorder::create(&scans).unwrap();
        let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        // Along the table and back; halfway the places jumped 25 mm aside.
        let truth: Vec<Pose> = (0..16).map(|i| from(0.0, 0.0, 5.0 * f64::from(if i < 8 { i } else { 15 - i }))).collect();
        for (i, at) in truth.iter().enumerate() {
            let pose = Pose { r: Pose::default().r, t: [if i < 8 { 0.0 } else { 25.0 }, 0.0, 0.0] }.after(at);
            let color = Some(picture(at, &four(), i as u32));
            recorder.keep(Frame { id: i as u32, run: 0, pose: Some(pose), lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth: photograph(at, false, i as u32), color, stickers: Vec::new() }).unwrap();
        }
        let dir = recorder.dir.clone();
        drop(recorder);
        let recording = Recording::open(&dir).unwrap();
        let mut notes = Notes::default();
        crate::refine::refine(&mut scan, &recording, &mut notes, 1.0, &mut |_, _| true).unwrap();
        let first = notes.poses[0].unwrap().after(&truth[0].inverse());
        let off = notes.poses.iter().zip(&truth).map(|(p, t)| first.after(t).distance(&p.unwrap()).0).fold(0.0f64, f64::max);
        drop(recording);
        std::fs::remove_dir_all(&scans).unwrap();
        println!("25 mm aside: {off:.2} mm left");
        assert!(off < 0.5, "{off} mm off");
    }

    /// The same picture with a pattern of random patches on the table.
    fn patterned(at: &Pose, tags: &[Tag], seed: u32) -> Vec<u8> {
        let mut rgb = picture(at, tags, seed);
        for (i, p) in rgb.chunks_exact_mut(3).enumerate() {
            let way = mul(&at.r, [((i % 640) as f64 - 319.75) / 500.0, ((i / 640) as f64 - 255.75) / 500.0, 1.0]);
            let far = -at.t[1] / way[1];
            let on = [at.t[0] + far * way[0], at.t[2] + far * way[2]];
            if tags.iter().any(|t| (on[0] - t.1[0]).hypot(on[1] - t.1[1]) < t.3) {
                continue;
            }
            let [a, b] = on.map(|v| (v / 5.0).floor() as i64 as u32);
            let mut n = a.wrapping_mul(0x9e37_79b9) ^ b.wrapping_mul(0x85eb_ca6b);
            n = (n ^ n >> 15).wrapping_mul(0x85eb_ca6b);
            n = (n ^ n >> 13).wrapping_mul(0xc2b2_ae35);
            let add = (n >> 24) as f64 / 255.0 * 80.0 - 40.0;
            p.iter_mut().for_each(|v| *v = (f64::from(*v) + add).clamp(0.0, 255.0) as u8);
        }
        rgb
    }

    #[test]
    fn a_single_moved_tag_is_not_believed_against_the_picture() {
        // Moved while it is looked at, or while the scanner looks away.
        for (away, by) in [(false, [15.0, 0.0]), (false, [60.0, 30.0]), (true, [50.0, 20.0])] {
            let Some(mut scan) = start() else { return };
            let mut tags = four()[..1].to_vec();
            let mut first = Pose::default();
            let (mut right, mut worst) = (0, 0.0f64);
            for i in 0..40 {
                if i == 12 {
                    tags[0].1 = by;
                }
                if away && (12..24).contains(&i) {
                    scan.add(i, &vec![0; crate::depth::Live::SIZE.0 * crate::depth::Live::SIZE.1], None).unwrap();
                    continue;
                }
                let at = from(f64::from(i) * 0.7, 0.0, f64::from(i));
                let step = scan.add(i, &photograph(&at, false, i), Some(&patterned(&at, &tags, i))).unwrap();
                if i == 0 {
                    first = step.pose.after(&at.inverse());
                }
                if step.problem.is_none() {
                    right += 1;
                    worst = worst.max(first.after(&at).distance(&step.pose).0);
                }
            }
            println!("moved {by:?}, looking away {away}: {right} placed, at most {worst:.2} mm off");
            assert!(worst < 2.0 && right >= if away { 24 } else { 36 });
        }
    }

    /// Saves a scan of the table that has a space of its own and stands as `level` says.
    fn save(scans: &Path, space: &Pose, level: Option<Pose>, tags: &[Tag], turn: f64) -> std::path::PathBuf {
        let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let recorder = Recorder::create(scans).unwrap();
        for i in 0..8 {
            let at = from(f64::from(i) * 4.0, 0.0, turn + f64::from(i) * 3.0);
            let frame = Frame { id: i, run: 0, pose: Some(space.after(&at)), lens: LENS, camera: camera.clone(), size: crate::depth::Live::SIZE, depth: photograph(&at, false, i), color: Some(picture(&at, tags, i)), stickers: Vec::new() };
            recorder.keep(frame).unwrap();
        }
        Notes { level: level.map(|l| (l, true)), markers: Some(Ticked::all()), ..Notes::default() }.save(&recorder.dir).unwrap();
        recorder.dir.clone()
    }

    fn spaces() -> [Pose; 2] {
        [Pose { r: crate::depth::rotation([0.3, 0.2, -1.0]), t: [100.0, 40.0, -7.0] }, Pose { r: crate::depth::rotation([-0.1, 2.0, 0.4]), t: [-9.0, 300.0, 55.0] }]
    }

    /// Two scans from other sides with two of their tags in common. Both are saved standing on
    /// the same table.
    pub fn two_scans(scans: &Path) -> [std::path::PathBuf; 2] {
        let [a, b] = spaces();
        [save(scans, &a, Some(a.inverse()), &four()[..3], 0.0), save(scans, &b, Some(b.inverse()), &four()[1..], 120.0)]
    }

    #[test]
    fn two_scans_of_the_same_thing_are_matched() {
        let scans = std::env::temp_dir().join(format!("einstar-match-{}", std::process::id()));
        let (spaces, [a, b]) = (spaces(), two_scans(&scans));
        let c = save(&scans, &spaces[1], None, &four()[3..], 0.0);
        // One of the two tags in common was moved a little.
        let mut changed = four()[1..3].to_vec();
        changed[1].1[0] += 6.0;
        let d = save(&scans, &spaces[1], None, &changed, 60.0);
        let found = run(&a, &b).unwrap();
        let none = run(&a, &c);
        let doubtful = run(&a, &d);
        let [pose, saved] = ["place", "place_saved"].map(|k| found[k].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect::<Vec<f64>>());
        std::fs::remove_dir_all(&scans).unwrap();
        let want: Vec<f64> = spaces[1].after(&spaces[0].inverse()).columns().iter().map(|&v| f64::from(v)).collect();
        // A point of the table, taken over both ways.
        let on = spaces[0].apply([30.0, 0.0, 20.0]);
        let over = |m: &[f64]| -> [f64; 3] { std::array::from_fn(|k| m[k] * on[0] + m[4 + k] * on[1] + m[8 + k] * on[2] + m[12 + k]) };
        let off = (0..3).map(|k| (over(&pose)[k] - over(&want)[k]).powi(2)).sum::<f64>().sqrt();
        println!("{} tags together, {off:.2} mm off", found["tags_together"]);
        assert!(off < 0.3 && found["tags_together"] == 2 && found["certain"] == true && none.is_err());
        assert!(doubtful.is_err(), "{doubtful:?}");
        // Both stand on the same table, so what is saved of them is not turned at all.
        assert!((0..16).all(|k| (saved[k] - f64::from(u8::from(k % 5 == 0))).abs() < if k > 11 { 0.3 } else { 0.005 }), "{saved:?}");
    }
}
