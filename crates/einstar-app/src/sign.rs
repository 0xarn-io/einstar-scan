// The program's sign as a picture: a body in a frame, on a dark tile. Its build script draws it
// for the file's own icon, too, so this needs nothing but numbers.

const TILE: [f32; 3] = [31.0, 36.0, 46.0];
const INK: [f32; 3] = [96.0, 168.0, 236.0];

/// Red, green, blue and opacity of `side` x `side` pixels, from the top left.
pub fn rgba(side: usize) -> Vec<u8> {
    let half = side as f32 / 2.0;
    // Half as wide as a line; a small picture needs thicker ones.
    let line = (0.8 / half).max(0.055);
    let length = |x: f32, y: f32| (x * x + y * y).sqrt();
    let near = |p: [f32; 2], a: [f32; 2], b: [f32; 2]| {
        let (d, q) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
        let t = ((q[0] * d[0] + q[1] * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0.0, 1.0);
        length(q[0] - d[0] * t, q[1] - d[1] * t)
    };
    let round: Vec<[f32; 2]> = (0..6).map(|k| (k as f32 + 0.5) * std::f32::consts::FRAC_PI_3).map(|a| [a.cos() * 0.37, a.sin() * 0.37]).collect();
    let pixel = |i: usize| {
        let p = [(i % side) as f32, (i / side) as f32].map(|v| (v + 0.5 - half) / half);
        let c = p.map(f32::abs);
        // How much of the pixel lies within something that is this far away.
        let share = |far: f32| (0.5 - far * half).clamp(0.0, 1.0);
        let tile = share(length((c[0] - 0.56).max(0.0), (c[1] - 0.56).max(0.0)) - 0.42);
        let frame = near(c, [0.66, 0.66], [0.36, 0.66]).min(near(c, [0.66, 0.66], [0.66, 0.36])) - line;
        let edge = (0..6).map(|k| near(p, round[k], round[(k + 1) % 6])).fold(f32::MAX, f32::min);
        let within = (0..6).all(|k| {
            let (a, b) = (round[k], round[(k + 1) % 6]);
            (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) > 0.0
        });
        let body = if within { 0.35 } else { 0.0 };
        let ink = share(frame).max(share(edge - line)).max(body);
        let [r, g, b] = std::array::from_fn(|k| (TILE[k] + (INK[k] - TILE[k]) * ink).round() as u8);
        [r, g, b, (tile * 255.0).round() as u8]
    };
    (0..side * side).flat_map(pixel).collect()
}
