//! Runs the program itself.

use std::path::Path;
use std::process::Command;

mod samples;
use samples::{frame, group, model, put, Folder, STAY, TURN};

fn run(args: &[&Path]) -> Result<String, String> {
    let done = Command::new(env!("CARGO_BIN_EXE_exstar-files")).args(args).output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
    if done.status.success() { Ok(text(done.stdout)) } else { Err(text(done.stderr)) }
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

fn body(ply: &[u8]) -> (String, &[u8]) {
    let end = ply.windows(11).position(|w| w == b"end_header\n").unwrap() + 11;
    (String::from_utf8(ply[..end].to_vec()).unwrap(), &ply[end..])
}

#[test]
fn a_group_becomes_one_mesh() {
    let (scans, out) = (Folder::new("cli-group"), Folder::new("cli-group-out"));
    for (name, points) in [("A", 3), ("B", 3), ("Empty", 0)] {
        scans.write(&format!("{name}.ir_E10_prj"), "");
        let mut data = model("v2.1", true, &[]);
        if points == 0 {
            data = model("v2.1", true, &[])[..21].to_vec();
            data.extend([0; 12 * 4 + 4 + 54]);
        }
        scans.write(&format!("{name}.data_tb"), data);
    }
    let file = scans.write("G.sln_E10_ir", group(&[("A.ir_E10_prj", STAY), ("Empty.ir_E10_prj", STAY), ("B.ir_E10_prj", TURN)]));
    let ply = out.0.join("a.ply");
    run(&["mesh".as_ref(), &file, &ply]).unwrap();
    let data = std::fs::read(&ply).unwrap();
    let (head, data) = body(&data);
    assert!(head.contains("element vertex 6\n") && head.contains("element face 2\n"));
    let (corners, faces) = data.split_at(6 * 27);
    let floats = |i: usize| -> Vec<f32> { corners[27 * i..27 * i + 24].chunks(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect() };
    assert_eq!(floats(1), [3.0, 4.0, 5.0, 13.0, 14.0, 15.0]);
    // (3, 4) turned is (-4, 3); only the place is shifted, not the direction.
    assert_eq!(floats(4), [1.0, 3.0, 5.0, -14.0, 13.0, 15.0]);
    assert_eq!(corners[27 * 3 - 3..27 * 3], [255; 3]);
    let faces: Vec<u8> = faces.to_vec();
    let expected: Vec<u8> = [[0u32, 1, 2], [3, 4, 5]].iter().flat_map(|t| std::iter::once(3).chain(t.iter().flat_map(|i| i.to_le_bytes()))).collect();
    assert_eq!(faces, expected);
}

#[test]
fn nothing_is_replaced_or_put_with_a_scan() {
    let (scans, out) = (Folder::new("cli-safe"), Folder::new("cli-safe-out"));
    let file = scans.write("A.data_tb", model("v2.1", false, &[]));
    scans.scan("A", &[frame(true)]);
    let before = names(&scans.0);
    let kept = out.write("a.ply", "mine");
    assert!(run(&["mesh".as_ref(), &file, &kept]).is_err());
    assert_eq!(std::fs::read(&kept).unwrap(), b"mine");
    assert!(run(&["mesh".as_ref(), &file, &scans.0.join("a.ply")]).is_err());
    for folder in [scans.0.clone(), scans.0.join("new")] {
        assert!(run(&["frame".as_ref(), &file, "0".as_ref(), &folder]).is_err());
    }
    assert_eq!(names(&scans.0), before);
    for ending in ["data_cm", "data_fusion", "DATA_TB", "sln_E10_ir"] {
        let other = Folder::new(&format!("cli-safe-{ending}"));
        other.write(&format!("x.{ending}"), "");
        assert!(run(&["mesh".as_ref(), &file, &other.0.join("a.ply")]).is_err(), "{ending}");
    }
}

#[test]
fn a_failed_file_is_taken_away() {
    let (scans, out) = (Folder::new("cli-bad"), Folder::new("cli-bad-out"));
    let mut data = model("v2.1", false, &[]);
    let last = data.len() - 58;
    put(&mut data, last, 9u32.to_le_bytes());
    let file = scans.write("A.data_tb", data);
    assert!(run(&["mesh".as_ref(), &file, &out.0.join("a.ply")]).is_err());
    assert!(names(&out.0).is_empty());
}

#[test]
fn a_frame_is_written_whole_or_not_at_all() {
    let (scans, out) = (Folder::new("cli-frame"), Folder::new("cli-frame-out"));
    let file = scans.scan("A", &[frame(true)]);
    let picture = out.write("frame0.jpg", "mine");
    assert!(run(&["frame".as_ref(), &file, "0".as_ref(), &out.0]).is_err());
    assert_eq!(names(&out.0), ["frame0.jpg"]);
    std::fs::remove_file(picture).unwrap();
    run(&["frame".as_ref(), &file, "0".as_ref(), &out.0]).unwrap();
    assert_eq!(names(&out.0), ["frame0.jpg", "frame0.ply"]);
    let data = std::fs::read(out.0.join("frame0.ply")).unwrap();
    assert_eq!(body(&data).1.len(), 2 * 12);
}

#[test]
fn info_lists_what_is_wrong() {
    let scans = Folder::new("cli-info");
    scans.scan("A", &[frame(true)]);
    let file = scans.write("A.ir_E10_prj", "<P><DIS>0.5</DIS><TEX>1</TEX><SERIALCODE>private</SERIALCODE></P>");
    let info: serde_json::Value = serde_json::from_str(&run(&["info".as_ref(), &file]).unwrap()).unwrap();
    let scan = &info["scans"][0];
    assert_eq!((&scan["frames"], &scan["color"], &scan["point_spacing_mm"]), (&1.into(), &true.into(), &0.5.into()));
    assert_eq!(scan["problems"].as_array().unwrap().len(), 1);
    assert!(!info.to_string().contains("private"));
}
