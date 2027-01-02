//! Finds flat faces in a depth map and measures them: size, flatness, the angle
//! between faces, and the distance between parallel ones (a box's height above
//! the table it stands on).

use serde_json::{json, Value};

use crate::calibration::Vec3;

const MAX_PLANES: usize = 6;
const MIN_POINTS: usize = 1500;
const TRIALS: usize = 1500;

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn normalize(v: Vec3) -> Vec3 {
    let n = dot(v, v).sqrt();
    v.map(|x| x / n)
}

pub struct Plane {
    /// Unit normal, pointing towards the scanner.
    pub normal: Vec3,
    pub centre: Vec3,
    pub rms: f64,
    pub size: [f64; 2],
    /// The face runs into the edge of the view, so its size is a lower bound.
    pub cut_off: bool,
    pub pixels: Vec<usize>,
}

/// Depth noise grows with the square of distance.
pub fn tolerance(z: f64) -> f64 {
    (z / 400.0).powi(2).max(0.4)
}

/// Direction of least spread: the smallest eigenvector, by Jacobi rotations.
pub fn fit(points: &[Vec3]) -> (Vec3, Vec3) {
    let n = points.len() as f64;
    let centre: Vec3 = std::array::from_fn(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
    let mut a = [[0.0; 3]; 3];
    for p in points {
        let d = sub(*p, centre);
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] += d[i] * d[j];
            }
        }
    }
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..20 {
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if a[p][q] == 0.0 {
                continue;
            }
            let (s, c) = (0.5 * (2.0 * a[p][q]).atan2(a[q][q] - a[p][p])).sin_cos();
            for k in 0..3 {
                let (x, y) = (a[k][p], a[k][q]);
                (a[k][p], a[k][q]) = (c * x - s * y, s * x + c * y);
            }
            for k in 0..3 {
                let (x, y) = (a[p][k], a[q][k]);
                (a[p][k], a[q][k]) = (c * x - s * y, s * x + c * y);
                let (x, y) = (v[k][p], v[k][q]);
                (v[k][p], v[k][q]) = (c * x - s * y, s * x + c * y);
            }
        }
    }
    let least = (0..3).min_by(|&i, &j| a[i][i].total_cmp(&a[j][j])).unwrap();
    let normal = normalize([v[0][least], v[1][least], v[2][least]]);
    // The scanner looks along +z, so a normal facing it has negative z.
    (centre, if normal[2] > 0.0 { normal.map(|x| -x) } else { normal })
}

/// Largest connected group of pixels in `inlier`.
fn largest_region(inlier: &[bool], width: usize) -> Vec<usize> {
    let mut left = inlier.to_vec();
    let mut best = Vec::new();
    for start in 0..left.len() {
        if !std::mem::take(&mut left[start]) {
            continue;
        }
        let mut region = vec![start];
        let mut next = 0;
        while next < region.len() {
            let i = region[next];
            next += 1;
            let x = i % width;
            let around = [
                (x > 0).then(|| i - 1),
                (x + 1 < width).then(|| i + 1),
                i.checked_sub(width),
                Some(i + width).filter(|&j| j < left.len()),
            ];
            for j in around.into_iter().flatten() {
                if std::mem::take(&mut left[j]) {
                    region.push(j);
                }
            }
        }
        if region.len() > best.len() {
            best = region;
        }
    }
    best
}

/// Side lengths of the smallest rectangle around the face, longest first.
pub fn rectangle(points: &[Vec3], centre: Vec3, normal: Vec3) -> [f64; 2] {
    let u = normalize(cross(normal, if normal[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    let v = cross(normal, u);
    let flat: Vec<(f64, f64)> = points.iter().map(|p| sub(*p, centre)).map(|d| (dot(d, u), dot(d, v))).collect();
    let extent = |c: f64, s: f64| {
        let mut along: Vec<f64> = flat.iter().map(|(x, y)| c * x + s * y).collect();
        along.sort_by(f64::total_cmp);
        // Ignore the outermost 0.1% on each side: stray edge pixels.
        let skip = along.len() / 1000;
        along[along.len() - 1 - skip] - along[skip]
    };
    let mut best = [f64::INFINITY; 2];
    for degrees in 0..90 {
        let (s, c) = f64::from(degrees).to_radians().sin_cos();
        let (a, b) = (extent(c, s), extent(-s, c));
        if a * b < best[0] * best[1] {
            best = [a.max(b), a.min(b)];
        }
    }
    best
}

/// Extracts the dominant flat faces, largest first. `edge` marks pixels at the
/// border of the area both cameras see.
pub fn find(points: &[Option<Vec3>], edge: &[bool], width: usize) -> Vec<Plane> {
    let mut free: Vec<bool> = points.iter().map(Option::is_some).collect();
    let mut planes = Vec::new();
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    while planes.len() < MAX_PLANES {
        let left: Vec<usize> = (0..points.len()).filter(|&i| free[i]).collect();
        if left.len() < MIN_POINTS {
            break;
        }
        let sample: Vec<Vec3> = left.iter().step_by((left.len() / 3000).max(1)).map(|&i| points[i].unwrap()).collect();
        let mut best = (0, [0.0; 3], [0.0; 3]);
        for _ in 0..TRIALS {
            let [a, b, c] = std::array::from_fn(|_| sample[random(sample.len())]);
            let n = cross(sub(b, a), sub(c, a));
            if dot(n, n) < 1.0 {
                continue;
            }
            let n = normalize(n);
            let count = sample.iter().filter(|p| dot(sub(**p, a), n).abs() < tolerance(p[2])).count();
            if count > best.0 {
                best = (count, a, n);
            }
        }
        let (mut centre, mut normal) = (best.1, best.2);
        let mut region = Vec::new();
        for _ in 0..4 {
            let inlier: Vec<bool> = (0..points.len())
                .map(|i| free[i] && points[i].is_some_and(|p| dot(sub(p, centre), normal).abs() < tolerance(p[2])))
                .collect();
            region = largest_region(&inlier, width);
            if region.len() < MIN_POINTS {
                break;
            }
            let near: Vec<Vec3> = region.iter().map(|&i| points[i].unwrap()).collect();
            (centre, normal) = fit(&near);
        }
        if region.len() < MIN_POINTS {
            break;
        }
        let near: Vec<Vec3> = region.iter().map(|&i| points[i].unwrap()).collect();
        // Retire everything close to this plane, so its fringe is not found again.
        for i in left {
            if points[i].is_some_and(|p| dot(sub(p, centre), normal).abs() < 2.5 * tolerance(p[2])) {
                free[i] = false;
            }
        }
        planes.push(Plane {
            rms: (near.iter().map(|p| dot(sub(*p, centre), normal).powi(2)).sum::<f64>() / near.len() as f64).sqrt(),
            size: rectangle(&near, centre, normal),
            cut_off: region.iter().filter(|&&i| edge[i]).count() > 20,
            normal,
            centre,
            pixels: region,
        });
    }
    planes.sort_by_key(|p| std::cmp::Reverse(p.pixels.len()));
    planes
}

pub fn report(planes: &[Plane]) -> Value {
    let round = |v: f64| (v * 100.0).round() / 100.0;
    let faces: Vec<Value> = planes
        .iter()
        .enumerate()
        .map(|(i, p)| {
            json!({
                "face": i,
                "points": p.pixels.len(),
                "distance_mm": round(p.centre[2]),
                "flatness_rms_mm": round(p.rms),
                "size_mm": p.size.map(round),
                "cut_off_by_view": p.cut_off,
            })
        })
        .collect();
    let mut pairs = Vec::new();
    for (i, a) in planes.iter().enumerate() {
        for (j, b) in planes.iter().enumerate().skip(i + 1) {
            let angle = dot(a.normal, b.normal).clamp(-1.0, 1.0).acos().to_degrees();
            let mut v = json!({ "faces": [i, j], "angle_deg": round(angle) });
            if angle < 3.0 {
                // Measured along each normal at the other face's centre, then averaged.
                let step = sub(b.centre, a.centre);
                v["separation_mm"] = json!(round((dot(step, a.normal).abs() + dot(step, b.normal).abs()) / 2.0));
            }
            pairs.push(v);
        }
    }
    json!({ "faces": faces, "pairs": pairs })
}
