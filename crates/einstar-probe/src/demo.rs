//! Makes the recording that the pictures of the program in `docs/pictures` are taken with: a
//! made-up bracket on a table, as the scanner's three cameras would see it on a way round it. So no
//! picture shows anybody's room or things. How: `docs/pictures/README.md`.

use std::path::{Path, PathBuf};

use crate::calibration::{matmul, mul, transpose, Calibration, Camera, Vec3};
use crate::capture::{write_png, HEIGHT, WIDTH};
use crate::depth::rotation;
use crate::refine::spread;
use crate::solve;
use crate::track::Pose;

/// Pictures on the way round, a little more than a centimetre apart.
const STEPS: usize = 150;

fn length(v: Vec3) -> f64 {
    v.iter().map(|v| v * v).sum::<f64>().sqrt()
}

fn block(p: Vec3, middle: Vec3, half: Vec3, round: f64) -> f64 {
    let d: Vec3 = std::array::from_fn(|k| (p[k] - middle[k]).abs() - half[k] + round);
    length(d.map(|v| v.max(0.0))) + d.iter().copied().fold(f64::NEG_INFINITY, f64::max).min(0.0) - round
}

/// Upright, from the table up to `top`, with its edge rounded.
fn post(p: Vec3, at: [f64; 2], radius: f64, top: f64) -> f64 {
    let d = [(p[0] - at[0]).hypot(p[2] - at[1]) - radius + 1.0, p[1] - top + 1.0];
    d[0].max(0.0).hypot(d[1].max(0.0)) + d[0].max(d[1]).min(0.0) - 1.0
}

/// Both together, with a fillet between them.
fn joined(a: f64, b: f64, fillet: f64) -> f64 {
    let h = (fillet - (a - b).abs()).max(0.0) / fillet;
    a.min(b) - h * h * fillet / 4.0
}

/// How far a point is from the bracket, in mm; y is up here and the table at 0. As it is `made` it
/// is not quite as it was drawn, or a comparison of the two would show nothing.
fn bracket(p: Vec3, made: bool) -> f64 {
    let off = f64::from(u8::from(made));
    let plate = block(p, [0.0, 4.0, 0.0], [54.0, 4.0, 33.0], 2.0);
    let boss = post(p, [-16.0, 0.0], 21.0, 46.0 - 0.7 * off);
    // A rib that falls from the boss to the end of the plate.
    let slope = (p[0] * 0.66 + p[1] * 0.75) - 36.0;
    let rib = block(p, [18.0, 22.0, 0.0], [30.0, 20.0, 4.0 + 0.3 * off], 0.5).max(slope);
    let whole = joined(joined(plate, boss, 5.0), rib, 4.0);
    let bore = (p[0] + 16.0).hypot(p[2]) - 12.5;
    let bore = bore.max(32.0 - p[1]);
    let holes = [[-43.0, -22.0], [-43.0, 22.0], [43.0, -22.0], [43.0 + 0.8 * off, 22.0]].map(|h| (p[0] - h[0]).hypot(p[2] - h[1]) - 6.5);
    holes.iter().fold(whole.max(-bore), |d, h| d.max(-h))
}

/// The same with the table, in the space the scanner moves in: y points down there.
fn scene(p: Vec3) -> f64 {
    (-p[1]).min(bracket([p[0], -p[1], p[2]], true))
}

/// Not the numbers of any scanner.
fn cameras() -> Calibration {
    let camera = |place: Vec3, degrees: f64, f: f64| {
        let r = transpose(&rotation([0.0, degrees.to_radians(), 0.0]));
        Camera { fx: f, fy: f, cx: 640.0, cy: 512.0, dist: [0.0; 5], t: mul(&r, place.map(|v| -v)), r }
    };
    Calibration { ir_left: camera([-80.0, 0.0, 0.0], 11.0, 1200.0), ir_right: camera([80.0, 0.0, 0.0], -11.0, 1200.0), color: camera([0.0, -30.0, 0.0], 0.0, 1150.0) }
}

/// Where the scanner is at each step: round the bracket, in the middle from higher up.
fn way(step: usize) -> Pose {
    let share = step as f64 / (STEPS - 1) as f64;
    let (around, down) = ((share * 340.0).to_radians(), (34.0 + 22.0 * (share * std::f64::consts::PI).sin()).to_radians());
    let r = matmul(&rotation([0.0, around, 0.0]), &rotation([-down, 0.0, 0.0]));
    Pose { r, t: std::array::from_fn(|k| [0.0, -15.0, 0.0][k] - 340.0 * r[k][2]) }
}

fn random(a: i64, b: i64, c: i64) -> f64 {
    let mut n = (a.wrapping_mul(73_856_093) ^ b.wrapping_mul(19_349_663) ^ c.wrapping_mul(83_492_791)) as u32;
    n = (n ^ n >> 15).wrapping_mul(0x85eb_ca6b);
    n = (n ^ n >> 13).wrapping_mul(0xc2b2_ae35);
    f64::from((n ^ n >> 16) & 0xffff) / 65535.0
}

/// The dots that the scanner throws on everything, seen in this direction from it.
fn dots(x: f64, y: f64) -> f64 {
    const APART: f64 = 0.0052;
    let (x, y) = (x / APART, y / APART);
    let (i, j) = (x.floor() as i64, y.floor() as i64);
    (0..9).map(|k| {
        let (i, j) = (i + k % 3 - 1, j + k / 3 - 1);
        let off = (x - i as f64 - random(i, j, 1)).hypot(y - j as f64 - random(i, j, 2));
        (0.35 + 0.65 * random(i, j, 3)) * (-(off / 0.3).powi(2)).exp()
    }).sum::<f64>().min(1.0)
}

/// What a camera sees from there, as the scanner sends it: the left infrared one upright, the other
/// two upside down, and the colours as a mosaic.
fn picture(all: &Calibration, which: usize, at: &Pose, seed: usize) -> Vec<u8> {
    let camera = [&all.ir_right, &all.ir_left, &all.color][which];
    let back = transpose(&camera.r);
    let from = at.apply(mul(&back, camera.t.map(|v| -v)));
    spread(HEIGHT, |row| {
        (0..WIDTH).map(|col| {
            let (x, y) = if which == 1 { (col, row) } else { (WIDTH - 1 - col, HEIGHT - 1 - row) };
            // All of a cell of the mosaic looks the same way.
            let [x, y] = if which == 2 { [x / 2 * 2, y / 2 * 2].map(|v| v as f64 + 0.5) } else { [x as f64, y as f64] };
            let [x, y] = solve::ray(camera, [x, y]);
            let way = mul(&at.r, mul(&back, [x, y, 1.0]));
            let way = way.map(|v| v / length(way));
            let on = |far: f64| -> Vec3 { std::array::from_fn(|k| from[k] + far * way[k]) };
            let mut far = 150.0;
            for _ in 0..160 {
                let d = scene(on(far));
                far += d;
                if d < 0.002 || far > 1500.0 {
                    break;
                }
            }
            let noise = 3.0 * (random((seed * 4 + which) as i64, row as i64, col as i64) - 0.5);
            if far > 1500.0 {
                return (14.0 + noise) as u8;
            }
            let p = on(far);
            let faces: Vec3 = std::array::from_fn(|k| { let mut q = p; q[k] += 0.05; let more = scene(q); q[k] -= 0.1; (more - scene(q)) / 0.1 });
            let seen = at.inverse().apply(p);
            let light = -(0..3).map(|k| faces[k] * way[k]).sum::<f64>();
            let light = light.clamp(0.05, 1.0) * (340.0 / length(seen)).powi(2);
            let value = if which < 2 {
                30.0 + light * (38.0 + 170.0 * dots(seen[0] / seen[2], seen[1] / seen[2]))
            } else {
                // The bracket is blue, the table pale with a fine grain.
                let grain = 0.9 + 0.1 * random((p[0] / 1.5).floor() as i64, (p[2] / 1.5).floor() as i64, 7);
                let paint = if -p[1] > 0.1 { [0.10, 0.28, 0.50] } else { [0.50, 0.48, 0.44].map(|v| v * grain) };
                let (red, blue) = (row % 2 == 1 && col % 2 == 1, row % 2 == 0 && col % 2 == 0);
                let (paint, gain) = if red { (paint[0], 1.87) } else if blue { (paint[2], 1.73) } else { (paint[1], 1.0) };
                12.0 + 243.0 * (paint * (0.25 + 0.75 * light)).min(1.0) / gain
            };
            (value + noise).clamp(0.0, 255.0) as u8
        }).collect::<Vec<u8>>()
    }).concat()
}

/// In the form of the files that `--calibration` takes.
fn save_cameras(all: &Calibration, dir: &Path) {
    for (name, c, size) in [("LeftCCF.txt", &all.ir_left, 520), ("RightCCF.txt", &all.ir_right, 520), ("TexCCF.txt", &all.color, 264)] {
        let mut fields = [0.0; 32];
        (fields[0], fields[1], fields[4], fields[5]) = (c.fx, c.fy, c.cx, c.cy);
        fields[10..15].copy_from_slice(&c.dist);
        fields[20..23].copy_from_slice(&c.t);
        fields[23..32].copy_from_slice(c.r.as_flattened());
        let mut bytes: Vec<u8> = fields.iter().flat_map(|f| f.to_le_bytes()).collect();
        bytes.resize(size, 0);
        std::fs::write(dir.join(name), bytes).unwrap();
    }
}

/// The bracket as it was drawn, z up and in mm: squares where it begins, moved onto it.
fn drawn() -> Vec<[Vec3; 3]> {
    const SIZE: [i32; 3] = [116, 52, 74];
    const LOW: Vec3 = [-58.0, -2.0, -37.0];
    let at = |c: [i32; 3]| -> Vec3 { std::array::from_fn(|k| LOW[k] + f64::from(c[k])) };
    let inside = |c: [i32; 3]| bracket(at(c).map(|v| v + 0.0137), false).max(-at(c)[1] - 0.0137) < 0.0;
    let far = |p: Vec3| bracket(p, false).max(-p[1]);
    let onto = |c: [i32; 3]| -> Vec3 {
        let mut p = at(c).map(|v| v - 0.5);
        for _ in 0..12 {
            let d = far(p);
            let way: Vec3 = std::array::from_fn(|k| { let mut q = p; q[k] += 0.01; let more = far(q); q[k] -= 0.02; (more - far(q)) / 0.02 });
            let l = length(way).max(0.2);
            p = std::array::from_fn(|k| p[k] - 0.7 * d * way[k] / l);
        }
        [p[0], -p[2], p[1]]
    };
    let mut out = Vec::new();
    for (x, y, z) in (0..SIZE[0]).flat_map(|x| (0..SIZE[1]).flat_map(move |y| (0..SIZE[2]).map(move |z| (x, y, z)))) {
        let c = [x, y, z];
        for k in 0..3 {
            let mut next = c;
            next[k] += 1;
            let (here, there) = (inside(c), inside(next));
            if here == there {
                continue;
            }
            let (u, v) = ((k + 1) % 3, (k + 2) % 3);
            let corner = |a: i32, b: i32| { let mut q = next; q[u] += a; q[v] += b; onto(q) };
            let [a, b, c, d] = [corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1)];
            out.extend(if here { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] });
        }
    }
    out
}

/// Makes the recording in the folder that EINSTAR_DEMO names.
#[test]
#[ignore = "makes the recording for the pictures in docs/pictures"]
fn a_recording_of_a_made_up_bracket() {
    let dir = PathBuf::from(std::env::var("EINSTAR_DEMO").expect("EINSTAR_DEMO names a new folder"));
    for name in ["recording", "calibration", "scans"] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
    let all = cameras();
    save_cameras(&all, &dir.join("calibration"));
    assert_eq!(crate::calibration::load(&dir.join("calibration")).unwrap().ir_right.t, all.ir_right.t);
    let mut stl = vec![0; 80];
    let faces = drawn();
    stl.extend((faces.len() as u32).to_le_bytes());
    for face in &faces {
        stl.extend([0; 12]);
        stl.extend(face.as_flattened().iter().flat_map(|v| (*v as f32).to_le_bytes()));
        stl.extend([0; 2]);
    }
    std::fs::write(dir.join("bracket.stl"), stl).unwrap();
    let steps = std::env::var("EINSTAR_DEMO_STEPS").ok().and_then(|n| n.parse().ok()).unwrap_or(STEPS);
    for step in 0..steps {
        for (which, name) in ["ir0", "ir1", "color"].into_iter().enumerate() {
            write_png(&dir.join(format!("recording/{step:03}_{name}.png")), WIDTH, HEIGHT, png::ColorType::Grayscale, &picture(&all, which, &way(step), step)).unwrap();
        }
    }
}
