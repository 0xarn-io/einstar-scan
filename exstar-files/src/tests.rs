use super::*;

#[path = "../tests/samples/mod.rs"]
mod samples;
use samples::{frame as block, group, model, put, Folder, PICTURE, PLACE, STAY, STICKERS, TURN};

fn frames(folder: &Folder, blocks: &[Vec<u8>]) -> Frames {
    Project::open(&folder.scan("Project1", blocks)).unwrap().frames().unwrap()
}

#[test]
fn frames_are_placed_in_the_project() {
    let folder = Folder::new("frame");
    let frames = frames(&folder, &[block(true), block(false)]);
    assert_eq!((frames.len(), frames.problem.as_ref()), (2, None));
    let f = frames.read(0).unwrap();
    // The second pixel is 50 right of the centre at 200 mm with a lens of 500: x = 20.
    assert_eq!(f.points(), [[10.0, 20.0, 32.0], [10.0, 40.0, 230.0]]);
    assert_eq!((f.id, f.mask.iter().position(|&m| m == 1)), (5, Some(7)));
    assert_eq!(f.jpeg.unwrap()[..4], [0xff, 0xd8, 0xff, 7]);
    let m = &f.markers;
    assert_eq!((m.len(), m[0].at, m[0].normal), (2, [0.0, 1.0, 2.0], [3.0, 4.0, 5.0]));
    assert_eq!((m[1].at, m[1].pixels), ([10.0, 11.0, 12.0], [[200.0, 201.0], [202.0, 203.0]]));
    // Without a lens of its own, the calibration's is halved.
    assert_eq!(frames.read(1).unwrap().lens, Lens { fx: 600.0, fy: 600.0, cx: 150.0, cy: 250.0 });
    assert!(frames.read(2).is_err());
}

#[test]
fn the_calibration_is_only_needed_without_an_own_lens() {
    let folder = Folder::new("calibration");
    let path = folder.scan("Project1", &[block(true), block(false)]);
    std::fs::remove_file(path.with_extension("data_cm")).unwrap();
    let frames = Project::open(&path).unwrap().frames().unwrap();
    assert_eq!(frames.read(0).unwrap().lens.fx, 500.0);
    assert!(frames.read(1).err().unwrap().contains("data_cm"));
}

#[test]
fn absent_sections_hold_leftovers() {
    let folder = Folder::new("absent");
    let mut without = block(true);
    put(&mut without, STICKERS, 0u32.to_le_bytes());
    put(&mut without, STICKERS + 4, 0x38u64.to_le_bytes());
    put(&mut without, PICTURE, 0u32.to_le_bytes());
    let mut lost = block(true);
    put(&mut lost, PLACE, 0u32.to_le_bytes());
    // Something in the list that is always empty: the images are not where they should be.
    let mut other = block(true);
    let end = other.len();
    put(&mut other, end - 640 * 512 - 16, 1u64.to_le_bytes());
    let frames = frames(&folder, &[without, lost, other]);
    let f = frames.read(0).unwrap();
    assert!(f.markers.is_empty() && f.jpeg.is_none());
    assert!(frames.read(1).is_err() && frames.read(2).is_err());
}

#[test]
fn damaged_frames_are_reported() {
    let folder = Folder::new("cut");
    let mut cut = block(true);
    cut.truncate(5000);
    let mut short = block(true);
    put(&mut short, 8, 100u64.to_le_bytes());
    let mut long = block(true);
    put(&mut long, 8, (1u64 << 40).to_le_bytes());
    for bad in [cut, short, long] {
        let found = frames(&folder, &[block(true), bad]);
        assert!(found.len() == 1 && found.problem.is_some());
    }
    // Section offsets and counts that point outside must not crash.
    for (at, value) in [(0x31, u64::MAX), (0x31, 1 << 40), (0x39, u64::MAX - 0x28), (STICKERS + 4, u64::MAX), (0x41, 1 << 40)] {
        let mut bad = block(true);
        put(&mut bad, at, value.to_le_bytes());
        assert!(frames(&folder, &[bad]).read(0).is_err(), "{at:#x} {value:#x}");
    }
}

#[test]
fn a_scan_without_frames_is_not_a_damaged_one() {
    let folder = Folder::new("none");
    let found = frames(&folder, &[]);
    assert!(found.is_empty() && found.problem.is_none());
    let path = folder.write("Project1.data_base", [0; 5000]);
    let found = Project::open(&path).unwrap().frames().unwrap();
    assert!(found.is_empty() && found.problem.is_some());
}

#[test]
fn models_are_read_in_parts() {
    let folder = Folder::new("model");
    let mut m = Model::open(&folder.write("a.data_tb", model("v2.2", false, &["weight"]))).unwrap();
    assert_eq!((m.points, m.triangles, m.has_normals(), m.has_colors()), (3, 1, true, false));
    assert_eq!(m.corners(1, 2).unwrap(), [[3.0, 4.0, 5.0], [6.0, 7.0, 8.0]]);
    assert_eq!(m.normals(0, 1).unwrap(), [[10.0, 11.0, 12.0]]);
    assert_eq!(m.triangles(0, 1).unwrap(), [[0, 1, 2]]);
    assert!(m.corners(2, 2).is_err() && m.colors(0, 1).is_err());
    for extras in [&[][..], &["meshid", "weight"]] {
        let mut m = Model::open(&folder.write("b.data_tb", model("v2.1", true, extras))).unwrap();
        assert_eq!((m.colors(2, 1).unwrap(), m.triangles), (vec![[1.0; 3]], 1));
    }
    assert!(Model::open(&folder.write("c.data_tb", model("v3.0", true, &[]))).is_err());
}

#[test]
fn damaged_models_are_refused() {
    let folder = Folder::new("broken");
    let good = model("v2.2", false, &["weight"]);
    let triangles = good.len() - 54;
    for cut in [0, 10, 21, 40, 120, triangles - 1] {
        assert!(Model::open(&folder.write("a.data_tb", &good[..cut])).is_err(), "cut at {cut}");
    }
    let mut far = good.clone();
    put(&mut far, triangles - 4, 3u32.to_le_bytes());
    assert!(Model::open(&folder.write("a.data_tb", far)).unwrap().triangles(0, 1).is_err());
}

#[test]
fn groups_place_their_scans() {
    let folder = Folder::new("group");
    folder.write("A.ir_E10_prj", "<A><DIS> 0.5 </DIS></A>");
    folder.write("B & C.ir_E10_prj", "");
    let path = folder.write("G.sln_E10_ir", group(&[("A.ir_E10_prj", STAY), ("B &amp; C.ir_E10_prj", TURN)]));
    let scans = Group::open(&path).unwrap().scans;
    assert_eq!(scans[1].1.apply([1.0, 2.0, 3.0]), [3.0, 1.0, 3.0]);
    assert_eq!((scans.len(), scans[0].0.setting("DIS").unwrap().as_deref()), (2, Some("0.5")));
}

#[test]
fn damaged_groups_are_refused() {
    let folder = Folder::new("half");
    folder.write("A.ir_E10_prj", "");
    let good = group(&[("A.ir_E10_prj", STAY), ("A.ir_E10_prj", TURN)]);
    for cut in (0..good.find("</projects>").unwrap()).step_by(7) {
        assert!(Group::open(&folder.write("G.sln_E10_ir", &good[..cut])).is_err(), "cut at {cut}");
    }
    let outside = std::env::temp_dir().join("A.ir_E10_prj");
    for bad in [&[][..], &[("A.ir_E10_prj", "")], &[("A.ir_E10_prj", "<rot00>x</rot00>")], &[(outside.to_str().unwrap(), STAY)], &[("..\\A.ir_E10_prj", STAY)]] {
        assert!(Group::open(&folder.write("G.sln_E10_ir", group(bad))).is_err(), "{bad:?}");
    }
}

#[test]
fn names_may_have_dots() {
    let folder = Folder::new("dots");
    folder.write("Part.data_tb", model("v2.1", false, &[]));
    folder.write("Part.v2.data_tb", model("v2.1", true, &[]));
    let part = Project::open(&folder.0.join("Part.v2.data_tb")).unwrap();
    assert!(part.model().unwrap().has_colors());
}

/// Numbers of its own for every place in the calibration, and cameras that stand apart.
fn cameras() -> Calibration {
    let camera = |k: f64, x: f64| Camera {
        lens: [1100.0 + k, 1101.0 + k, 640.0 + k, 512.0 + k],
        distortion: [0.1, 0.2, 0.3, 0.4, 0.5].map(|v| v + k),
        place: Pose { t: [x, k, 0.0], ..Pose::default() },
    };
    Calibration { lens: Lens { fx: 1000.0, fy: 1000.0, cx: 200.0, cy: 100.0 }, color: camera(1.0, -20.0), left: camera(2.0, 0.0), right: camera(3.0, -160.0), color_place: None }
}

fn point(k: u8) -> Point {
    let v = f32::from(k);
    Point { at: [v, v + 0.5, v + 0.25], normal: [0.0, 0.0, -1.0], color: [v, 2.0 * v, 3.0 * v], weight: v + 1.0 }
}

fn settings(color: bool) -> write::Settings {
    write::Settings { created: "2026-12-31 18:00:00".into(), spacing: 0.5, color }
}

#[test]
fn what_is_written_reads_back_the_same() {
    let folder = Folder::new("written");
    let samples = frames(&folder, &[block(true)]);
    let mut first = samples.read(0).unwrap();
    first.markers[1].id = -1;
    first.markers[0].size = [6.0, 5.9];
    first.jpeg = Some(vec![0xff, 0xd8, 0xff, 1, 2, 3, 0xff, 0xd9]);
    let plain = Frame { id: 6, pose: Pose::default(), lens: first.lens, depth: first.depth.clone(), mask: first.mask.clone(), markers: Vec::new(), jpeg: None };

    let out = Folder::new("written-out");
    let mut writer = write::Writer::create(&out.0.join("B & C"), settings(true)).unwrap();
    writer.add(&write::frame(&first, true)).unwrap();
    writer.add(&write::frame(&plain, true)).unwrap();
    let cloud = Cloud { frames: 2, points: (0..5).map(point).collect() };
    let turned = Pose { r: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], t: [7.0, 8.0, 9.0] };
    let calibration = Calibration { color_place: Some(turned), ..cameras() };
    let group = writer.finish(&cloud, &calibration, &write::Views { baseline: 160.0, apart: 600.0, known: 2 }).unwrap();

    let scans = Group::open(&group).unwrap().scans;
    assert_eq!((scans.len(), scans[0].1), (1, Pose::default()));
    let scan = &scans[0].0;
    assert_eq!((scan.cloud().unwrap(), scan.calibration().unwrap()), (cloud, calibration));
    let setting = |name| scan.setting(name).unwrap().unwrap();
    assert_eq!(["FRAMES", "POINTS", "DIS", "CALIBTIME", "SERIALCODE"].map(setting), ["2", "5", "0.5", "20261231", ""]);
    assert!(setting("PATH").ends_with("B &amp; C/"));
    let back = scan.frames().unwrap();
    assert_eq!((back.len(), back.problem.as_ref()), (2, None));
    for (i, was) in [&first, &plain].into_iter().enumerate() {
        let is = back.read(i).unwrap();
        assert_eq!((is.id, is.pose, is.lens, &is.jpeg), (was.id, was.pose, was.lens, &was.jpeg));
        assert!(is.depth == was.depth && is.mask == was.mask);
        assert_eq!(format!("{:?}", is.markers), format!("{:?}", was.markers));
    }
    // Every block carries the checksum of what follows it.
    let data = std::fs::read(scan.file("data_base")).unwrap();
    let mut here = 0;
    for _ in 0..3 {
        let size = u64_at(&data, here + 8).unwrap() as usize;
        assert_eq!(u64_at(&data, here + 16), Some(u64::from(crc32fast::hash(&data[here + 32..here + size]))));
        here = (here + size).max(FIRST_FRAME as usize);
    }
    assert_eq!((here, u64_at(&data, 0xCC)), (data.len(), Some(2)));
}

#[test]
fn several_scans_lie_in_their_places() {
    let folder = Folder::new("several");
    let turned = Pose { r: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], t: [7.25, -8.0, 1.0 / 3.0] };
    let views = write::Views { baseline: 160.0, apart: 600.0, known: 2 };
    let sample = |id: u32| Frame { id, pose: Pose::default(), lens: cameras().lens, depth: vec![300.0 + id as f32; PIXELS], mask: vec![0; PIXELS], markers: Vec::new(), jpeg: None };
    let cloud = |n: u8| Cloud { frames: u32::from(n), points: (0..n).map(point).collect() };
    let mut writer = write::Writer::create(&folder.0.join("Both"), settings(false)).unwrap();
    writer.add(&write::frame(&sample(1), false)).unwrap();
    writer.end(&cloud(1), &cameras(), &views).unwrap();
    writer.begin(settings(false), turned).unwrap();
    writer.add(&write::frame(&sample(1), false)).unwrap();
    writer.add(&write::frame(&sample(2), false)).unwrap();
    writer.end(&cloud(2), &cameras(), &views).unwrap();
    let scans = Group::open(&writer.close().unwrap()).unwrap().scans;
    assert_eq!(scans.iter().map(|s| s.1).collect::<Vec<_>>(), [Pose::default(), turned]);
    for (k, (scan, _)) in scans.iter().enumerate() {
        let name = ["Project1.ir_E10_prj", "Project1_1.ir_E10_prj"][k];
        assert_eq!((scan.setting("NAME").unwrap().unwrap().as_str(), scan.setting("FRAMES").unwrap().unwrap()), (name, (k + 1).to_string()));
        let frames = scan.frames().unwrap();
        assert_eq!((frames.len(), frames.read(k).unwrap().depth[0], scan.cloud().unwrap().points.len()), (k + 1, 301.0 + k as f32, k + 1));
    }
    // One that is not finished goes again, with all of its scans.
    let gone = folder.0.join("Gone");
    let mut writer = write::Writer::create(&gone, settings(false)).unwrap();
    writer.end(&cloud(1), &cameras(), &views).unwrap();
    writer.begin(settings(false), turned).unwrap();
    drop(writer);
    assert!(!gone.exists());
}

#[test]
fn nothing_there_is_written_over() {
    let folder = Folder::new("over");
    let scan = Folder::new("over-scan");
    scan.write("A.data_tb", "");
    let create = |path: &Path| write::Writer::create(path, settings(false)).err();
    assert!(create(&folder.0).is_some() && create(&scan.0.join("new")).is_some());
    let kept = folder.0.join("new");
    drop(write::Writer::create(&kept, settings(false)).unwrap());
    assert!(!kept.exists() && folder.0.exists(), "one that was not finished goes again");
    // But not with what someone else put there.
    let writer = write::Writer::create(&kept, settings(false)).unwrap();
    std::fs::write(kept.join("mine.txt"), "").unwrap();
    drop(writer);
    assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 1);
}

#[test]
fn the_colour_camera_can_be_worked_out() {
    let mut c = cameras();
    c.left.place.t = [0.0; 3];
    c.right.place.t = [-160.0, 0.0, 0.0];
    // The infrared cameras look straight ahead, so the depth image does as well.
    assert_eq!(c.color_from_depth(), Some(c.color.place));
    let given = Pose { t: [1.0, 2.0, 3.0], ..Pose::default() };
    assert_eq!(Calibration { color_place: Some(given), ..c }.color_from_depth(), Some(given));
}

#[test]
fn damaged_clouds_and_calibrations_are_refused() {
    let good = write::cloud(&Cloud { frames: 1, points: (0..3).map(point).collect() });
    assert!(Cloud::from_bytes(&good).is_some());
    let mut many = good.clone();
    put(&mut many, 4, u32::MAX.to_le_bytes());
    assert!(Cloud::from_bytes(&good[..good.len() - 1]).is_none() && Cloud::from_bytes(&many).is_none() && Cloud::from_bytes(&[]).is_none());
    let mut good = write::calibration(&cameras(), &write::Views { baseline: 1.0, apart: 1.0, known: 1 });
    assert!(good.len() == 692 && Calibration::from_bytes(&good).is_some() && Calibration::from_bytes(&good[..400]).is_none());
    put(&mut good, 40 * 8, f64::NAN.to_le_bytes());
    assert!(Calibration::from_bytes(&good).is_none());
}
