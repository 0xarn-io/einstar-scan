//! Triangles between the mesh corners the graphics card found, and mesh files.

use crate::calibration::{mul, Vec3};
use crate::track::Pose;
use crate::volume::{steps, Corner, GRID, PARTS};

/// Loose pieces with fewer triangles than this are noise: about a third of a square centimetre with
/// fine detail, and never fewer than 400.
pub fn smallest_piece(spacing: f64) -> u32 {
    (100.0 / (spacing * spacing)).clamp(400.0, 1e6) as u32
}

/// The corners alone, without triangles, are the point cloud.
#[derive(Default)]
pub struct Mesh {
    pub corners: Vec<Corner>,
    pub triangles: Vec<[u32; 3]>,
}

/// Grid cube a corner lies in.
fn cube(c: &Corner) -> [usize; 3] {
    steps(c).map(|v| v as usize / PARTS)
}

/// The one that stands for all that are joined with `i`.
pub fn root(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        parent[i as usize] = parent[parent[i as usize] as usize];
        i = parent[i as usize];
    }
    i
}

impl Mesh {
    /// Joins the corners of the four cubes around every grid edge the surface crosses.
    pub fn new(corners: Vec<Corner>, spacing: f64) -> Self {
        const NONE: u32 = u32::MAX;
        // Corner numbers sorted by layer, by counting.
        let mut start = vec![0usize; GRID + 1];
        for c in &corners {
            start[cube(c)[2] + 1] += 1;
        }
        for z in 0..GRID {
            start[z + 1] += start[z];
        }
        let mut order = vec![0u32; corners.len()];
        let mut fill = start.clone();
        for (i, c) in (0u32..).zip(&corners) {
            let slot = &mut fill[cube(c)[2]];
            order[*slot] = i;
            *slot += 1;
        }
        let mut triangles = Vec::with_capacity(corners.len() * 2);
        // Corner number by cube, for this layer and the one before, where there are any, with
        // room for the neighbours before the first.
        let mut span = [[usize::MAX, 0]; 2];
        for c in &corners {
            for (s, v) in span.iter_mut().zip(cube(c)) {
                *s = [s[0].min(v), s[1].max(v + 1)];
            }
        }
        let first = span.map(|s| s[0].saturating_sub(1));
        let [width, height] = [0, 1].map(|k| span[k][1].saturating_sub(first[k]));
        let place = |x: usize, y: usize| (y - first[1]) * width + x - first[0];
        let mut here = vec![NONE; width * height];
        let mut before = here.clone();
        for z in 0..GRID {
            std::mem::swap(&mut here, &mut before);
            // Take out the layer before the last one, which was in this table.
            for &i in &order[start[z.saturating_sub(2)]..start[z.saturating_sub(1)]] {
                let [x, y, _] = cube(&corners[i as usize]);
                here[place(x, y)] = NONE;
            }
            let layer = &order[start[z]..start[z + 1]];
            for &i in layer {
                let [x, y, _] = cube(&corners[i as usize]);
                here[place(x, y)] = i;
            }
            for &i in layer {
                let c = &corners[i as usize];
                let [x, y, _] = cube(c);
                if x == 0 || y == 0 {
                    continue;
                }
                let at = |table: &[u32], x: usize, y: usize| table[place(x, y)];
                let rings = [
                    [at(&before, x, y - 1), at(&before, x, y), at(&here, x, y), at(&here, x, y - 1)],
                    [at(&before, x - 1, y), at(&here, x - 1, y), at(&here, x, y), at(&before, x, y)],
                    [at(&here, x - 1, y - 1), at(&here, x, y - 1), at(&here, x, y), at(&here, x - 1, y)],
                ];
                for (axis, [p, q, r, s]) in rings.into_iter().enumerate() {
                    let crossing = c[2] >> (24 + 2 * axis) & 3;
                    if crossing == 0 || [p, q, r, s].contains(&NONE) {
                        continue;
                    }
                    // Outside is where the distance is positive; triangles face it.
                    triangles.extend(if crossing == 2 { [[p, q, r], [p, r, s]] } else { [[p, r, q], [p, s, r]] });
                }
            }
        }
        let mut mesh = Mesh { corners, triangles };
        mesh.drop_small_pieces(smallest_piece(spacing));
        mesh
    }

    fn drop_small_pieces(&mut self, least: u32) {
        let mut parent: Vec<u32> = (0..self.corners.len() as u32).collect();
        for t in &self.triangles {
            let a = root(&mut parent, t[0]);
            for &other in &t[1..] {
                let b = root(&mut parent, other);
                parent[b as usize] = a;
            }
        }
        let mut size = vec![0u32; self.corners.len()];
        for t in &self.triangles {
            size[root(&mut parent, t[0]) as usize] += 1;
        }
        self.triangles.retain(|t| size[root(&mut parent, t[0]) as usize] >= least);
        self.drop_unused();
    }

    /// Leaves out corners nothing uses any more. The others stay in order: how holes are filled
    /// depends on it.
    pub fn drop_unused(&mut self) {
        let mut number = vec![0u32; self.corners.len()];
        self.triangles.iter().flatten().for_each(|&c| number[c as usize] = 1);
        let mut kept = 0;
        for n in &mut number {
            if *n == 0 {
                *n = u32::MAX;
            } else {
                *n = kept;
                kept += 1;
            }
        }
        self.triangles.iter_mut().flatten().for_each(|c| *c = number[*c as usize]);
        let mut used = number.iter().map(|&n| n != u32::MAX);
        self.corners.retain(|_| used.next().unwrap());
    }

    /// Corner positions in grid space, in millimetres.
    pub fn positions(&self, spacing: f64) -> Vec<Vec3> {
        self.corners.iter().map(|c| position(c, spacing)).collect()
    }

    /// Binary PLY with normals, colours and how well each point was seen, in millimetres:
    /// 1 for every frame taken squarely from 300 mm. `level` takes grid space to
    /// the space of the file.
    pub fn ply(&self, spacing: f64, level: &Pose) -> Vec<u8> {
        let mut out = format!(
            "ply\nformat binary_little_endian 1.0\ncomment millimetres\nelement vertex {}\nproperty float x\nproperty float y\nproperty float z\n\
             property float nx\nproperty float ny\nproperty float nz\nproperty uchar red\nproperty uchar green\nproperty uchar blue\n\
             property float quality\n",
            self.corners.len()
        );
        // Programs take a file without faces for a point cloud.
        if !self.triangles.is_empty() {
            out += &format!("element face {}\nproperty list uchar int vertex_indices\n", self.triangles.len());
        }
        out += "end_header\n";
        let mut out = out.into_bytes();
        for (p, c) in self.positions(spacing).into_iter().zip(&self.corners) {
            let normal = mul(&level.r, direction(c).map(f64::from));
            for v in level.apply(p).into_iter().chain(normal) {
                out.extend((v as f32).to_le_bytes());
            }
            out.extend(&c[2].to_le_bytes()[..3]);
            out.extend(((c[3] & 0xff) as f32 / 4.0).to_le_bytes());
        }
        for t in &self.triangles {
            out.push(3);
            t.iter().for_each(|i| out.extend(i.to_le_bytes()));
        }
        out
    }

    /// OBJ with normals, and colours after the positions as most programs read them.
    pub fn obj(&self, spacing: f64, level: &Pose) -> Vec<u8> {
        use std::io::Write;
        let mut out = b"# millimetres\n".to_vec();
        for (p, c) in self.positions(spacing).into_iter().zip(&self.corners) {
            let [x, y, z] = level.apply(p);
            let [r, g, b, _] = c[2].to_le_bytes().map(|v| f32::from(v) / 255.0);
            let [i, j, k] = mul(&level.r, direction(c).map(f64::from));
            writeln!(out, "v {x:.3} {y:.3} {z:.3} {r:.3} {g:.3} {b:.3}\nvn {i:.3} {j:.3} {k:.3}").expect("writing to memory");
        }
        for t in &self.triangles {
            let [a, b, c] = t.map(|i| i + 1);
            writeln!(out, "f {a}//{a} {b}//{b} {c}//{c}").expect("writing to memory");
        }
        out
    }

    /// The corners as plain text, a line each: x y z in millimetres, red green blue from 0 to
    /// 255 if the scan has colours, and the normal. In CloudCompare's order and, as not every
    /// program skips comments, without any.
    pub fn asc(&self, spacing: f64, level: &Pose) -> Vec<u8> {
        use std::io::Write;
        let colored = self.corners.iter().any(|c| c[2] & 0xff_ffff != 0);
        let mut out = Vec::with_capacity(self.corners.len() * 56);
        for (p, c) in self.positions(spacing).into_iter().zip(&self.corners) {
            let [x, y, z] = level.apply(p);
            write!(out, "{x:.3} {y:.3} {z:.3}").expect("writing to memory");
            if colored {
                let [r, g, b, _] = c[2].to_le_bytes();
                write!(out, " {r} {g} {b}").expect("writing to memory");
            }
            let [i, j, k] = mul(&level.r, direction(c).map(f64::from));
            writeln!(out, " {i:.4} {j:.4} {k:.4}").expect("writing to memory");
        }
        out
    }

    /// Binary STL, in millimetres.
    pub fn stl(&self, spacing: f64, level: &Pose) -> Vec<u8> {
        let mut out = vec![0u8; 80];
        out.extend((self.triangles.len() as u32).to_le_bytes());
        let points: Vec<[f32; 3]> = self.positions(spacing).into_iter().map(|p| level.apply(p).map(|v| v as f32)).collect();
        for t in &self.triangles {
            // Programs work out the normals from the corners when these are 0.
            out.extend([0u8; 12]);
            t.iter().flat_map(|&i| points[i as usize]).for_each(|v| out.extend(v.to_le_bytes()));
            out.extend([0u8; 2]);
        }
        out
    }
}

/// Where a corner is in grid space, in millimetres.
pub fn position(c: &Corner, spacing: f64) -> Vec3 {
    let k = spacing / PARTS as f64;
    steps(c).map(|v| f64::from(v) * k)
}

/// Folds a direction the way `find_corners` in the shader does, for the upper half of `Corner[1]`.
pub fn folded([x, y, z]: [f32; 3]) -> u32 {
    let sum = (x.abs() + y.abs() + z.abs()).max(1e-9);
    let (x, y) = (x / sum, y / sum);
    let (x, y) = if z < 0.0 { ((1.0 - y.abs()).copysign(x), (1.0 - x.abs()).copysign(y)) } else { (x, y) };
    let [x, y] = [x, y].map(|v| ((v * 0.5 + 0.5) * 255.0).round() as u32);
    x | y << 8
}

/// Unfolds the direction the surface faces, in grid space.
pub fn direction(c: &Corner) -> [f32; 3] {
    let [x, y] = [16, 24].map(|shift| (c[1] >> shift & 0xff) as f32 / 255.0 * 2.0 - 1.0);
    let z = 1.0 - x.abs() - y.abs();
    let (x, y) = if z < 0.0 { ((1.0 - y.abs()).copysign(x), (1.0 - x.abs()).copysign(y)) } else { (x, y) };
    let length = (x * x + y * y + z * z).sqrt();
    [x / length, y / length, z / length]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_cloud_files_have_no_faces() {
        let corner = |x: u32| [x | 64 << 16, 96 | 0x8080 << 16, 0x0a_0b0c, 6];
        let cloud = Mesh { corners: vec![corner(32), corner(64)], triangles: Vec::new() };
        let split = |file: Vec<u8>| {
            let end = file.windows(11).position(|w| w == b"end_header\n").unwrap() + 11;
            (String::from_utf8(file[..end].to_vec()).unwrap(), file[end..].to_vec())
        };
        let (head, data) = split(cloud.ply(0.5, &Pose::default()));
        assert!(head.contains("element vertex 2\n") && !head.contains("face"));
        // Six numbers, a colour and the quality per point; the first is x: 32 / 32 * 0.5 mm.
        assert_eq!((data.len(), &data[..4], &data[24..27], &data[27..31]), (62, &0.5f32.to_le_bytes()[..], &[0x0c, 0x0b, 0x0a][..], &1.5f32.to_le_bytes()[..]));
        let text = String::from_utf8(cloud.asc(0.5, &Pose::default())).unwrap();
        let lines: Vec<Vec<f64>> = text.lines().map(|l| l.split(' ').map(|v| v.parse().unwrap()).collect()).collect();
        assert_eq!((lines.len(), &lines[0][..6], &lines[1][..3]), (2, &[0.5, 1.0, 1.5, 12.0, 11.0, 10.0][..], &[1.0, 1.0, 1.5][..]));
        assert!(lines.iter().all(|l| l.len() == 9 && (l[6..].iter().map(|v| v * v).sum::<f64>() - 1.0).abs() < 1e-3), "{text}");
        // Without colours there are none, instead of black.
        let grey = Mesh { corners: cloud.corners.iter().map(|c| [c[0], c[1], c[2] & 0xff00_0000, c[3]]).collect(), triangles: Vec::new() };
        assert!(String::from_utf8(grey.asc(0.5, &Pose::default())).unwrap().lines().all(|l| l.split(' ').count() == 6));
        let surface = Mesh { triangles: vec![[0, 1, 0]], ..cloud };
        let (head, data) = split(surface.ply(0.5, &Pose::default()));
        assert!(head.contains("element face 1\n"));
        assert_eq!(data.len(), 62 + 13);
        let text = String::from_utf8(surface.obj(0.5, &Pose::default())).unwrap();
        assert!(text.contains("\nv 0.500 1.000 1.500 0.047 0.043 0.039\n") && text.ends_with("\nf 1//1 2//2 1//1\n"), "{text}");
    }
}
