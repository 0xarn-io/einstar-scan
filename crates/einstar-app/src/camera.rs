//! Where the 3D view looks from. The world is in mm with z up, and the numbers are the same as
//! on the web page, so that both show the same picture.

use std::f64::consts::PI;

pub type V3 = [f64; 3];
/// Column by column.
pub type M4 = [f64; 16];

pub fn add(a: V3, b: V3, k: f64) -> V3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}
pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn length(a: V3) -> f64 {
    dot(a, a).sqrt()
}
pub fn unit(a: V3) -> V3 {
    let l = length(a);
    if l > 0.0 { a.map(|v| v / l) } else { a }
}
fn mix(a: V3, b: V3, k: f64) -> V3 {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * k)
}
/// A direction turned as `m` turns it.
pub fn turn(m: &M4, v: V3) -> V3 {
    [0, 1, 2].map(|i| m[i] * v[0] + m[4 + i] * v[1] + m[8 + i] * v[2])
}
pub fn place(m: &M4, p: V3) -> V3 {
    let t = turn(m, p);
    [0, 1, 2].map(|i| t[i] + m[12 + i])
}
pub fn multiply(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|i| (0..4).map(|k| a[k * 4 + i % 4] * b[(i / 4) * 4 + k]).sum())
}

/// The scanner looks along its z with y down; without a model, that is forward and up.
pub const UPRIGHT: M4 = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0];
/// Height of the view, as an angle.
pub const FOV: f64 = 0.61;
/// From where a model is shown at first: yaw and pitch.
pub const HOME: (f64, f64) = (-0.4, 0.6155);
/// Without a model the view starts nearly where the scanner is, as only that side is seen.
pub const HOME_LIVE: (f64, f64) = (-0.3, 0.2);
/// How close to straight up or down the view may get.
const TOP: f64 = PI / 2.0 - 1e-4;
/// Closest and farthest the eye may be from what it looks at.
const DISTANCE: std::ops::RangeInclusive<f64> = 8.0..=5000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axes {
    pub right: V3,
    pub up: V3,
    /// Towards the viewer.
    pub back: V3,
}

/// The view from the scanner itself, which can also lean sideways.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Held {
    pub axes: Axes,
    /// Half the width and height of what the scanner sees, at distance 1.
    pub half: [f64; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub target: V3,
    pub yaw: f64,
    pub pitch: f64,
    pub distance: f64,
    pub held: Option<Held>,
}

/// What the scanner's own view needs to know.
pub struct Sight<'a> {
    /// Where the scanner is.
    pub at: &'a M4,
    /// How it lies in the world is known only with a model.
    pub joining: bool,
    pub f: f64,
    pub cx: f64,
    pub cy: f64,
    pub size: [f64; 2],
    /// Distance to the middle of what it sees.
    pub distance: f64,
}

impl Camera {
    pub fn new() -> Self {
        Camera { target: [0.0, 300.0, 0.0], yaw: HOME.0, pitch: HOME.1, distance: 600.0, held: None }
    }

    pub fn axes(&self) -> Axes {
        if let Some(h) = self.held {
            return h.axes;
        }
        let ((sy, cy), (sp, cp)) = (self.yaw.sin_cos(), self.pitch.sin_cos());
        let (right, back) = ([cy, -sy, 0.0], [-sy * cp, -cy * cp, sp]);
        Axes { right, up: cross(back, right), back }
    }

    pub fn eye(&self) -> V3 {
        add(self.target, self.axes().back, self.distance)
    }

    /// Half the width and height of the view at distance 1, for its width over its height.
    pub fn slope(&self, aspect: f64) -> [f64; 2] {
        let t = match self.held {
            Some(h) => h.half[1].max(h.half[0] / aspect) * 1.08,
            None => (FOV / 2.0).tan(),
        };
        [t * aspect, t]
    }

    /// The nearest and farthest distance that is drawn.
    pub fn clip(&self) -> [f64; 2] {
        [self.distance * 0.02, self.distance * 20.0 + 1000.0]
    }

    /// From the world to the picture, −1 to 1 across and up. Depth runs from 1 at the nearest
    /// to 0 at the farthest, which keeps it exact far away.
    pub fn view(&self, aspect: f64) -> M4 {
        let (Axes { right, up, back }, e) = (self.axes(), self.eye());
        let ([sx, sy], [n, f]) = (self.slope(aspect), self.clip());
        let look = [
            right[0], up[0], back[0], 0.0, right[1], up[1], back[1], 0.0, right[2], up[2], back[2], 0.0,
            -dot(right, e), -dot(up, e), -dot(back, e), 1.0,
        ];
        multiply(&[1.0 / sx, 0.0, 0.0, 0.0, 0.0, 1.0 / sy, 0.0, 0.0, 0.0, 0.0, n / (f - n), -1.0, 0.0, 0.0, n * f / (f - n), 0.0], &look)
    }

    /// The point `depth` away from the eye, at a place in the picture from −1 to 1.
    pub fn along(&self, at: [f64; 2], depth: f64, aspect: f64) -> V3 {
        let (Axes { right, up, back }, [sx, sy]) = (self.axes(), self.slope(aspect));
        add(add(add(self.eye(), back, -depth), right, at[0] * sx * depth), up, at[1] * sy * depth)
    }

    /// How far away a depth drawn by `view` is; None where nothing was drawn.
    pub fn depth(&self, drawn: f64) -> Option<f64> {
        let [n, f] = self.clip();
        (drawn > 0.0).then(|| n * f / (n + drawn * (f - n)))
    }

    /// Turns by angles about a point, which stays where it is in the picture.
    pub fn orbit(&mut self, dyaw: f64, dpitch: f64, about: V3) {
        let (from, a) = (add(about, self.target, -1.0), self.axes());
        let keep = [dot(from, a.right), dot(from, a.up), dot(from, a.back)];
        self.yaw += dyaw;
        self.pitch = (self.pitch + dpitch).clamp(-TOP, TOP);
        let now = self.axes();
        self.target = add(add(add(about, now.right, -keep[0]), now.up, -keep[1]), now.back, -keep[2]);
    }

    /// Moves so that the point that was gripped stays under the pointer; `dx` and `dy` are in
    /// parts of the view's height, y down.
    pub fn pan(&mut self, dx: f64, dy: f64, gripped: V3) {
        let a = self.axes();
        let away = (self.distance - dot(add(gripped, self.target, -1.0), a.back)).max(self.distance * 0.02);
        let size = 2.0 * self.slope(1.0)[1] * away;
        self.target = add(add(self.target, a.right, -dx * size), a.up, dy * size);
    }

    /// Comes closer to a point, or goes away from it.
    pub fn zoom(&mut self, factor: f64, anchor: V3) {
        self.target = add(anchor, add(self.target, anchor, -1.0), factor);
        self.distance *= factor;
        // Very close, move ahead instead of shrinking the view to nothing.
        let least = *DISTANCE.start();
        if self.distance < least {
            self.target = add(self.target, self.axes().back, self.distance - least);
            self.distance = least;
        }
        self.distance = self.distance.min(*DISTANCE.end());
    }

    /// Looks at a ball so that all of it is in the picture.
    pub fn framed((yaw, pitch): (f64, f64), middle: V3, radius: f64, aspect: f64) -> Self {
        Camera { target: middle, yaw, pitch, distance: radius / (FOV / 2.0).sin() * (1.0 / aspect).max(1.0) * 0.95, held: None }
    }

    /// Leaves the scanner's view, staying where it was but upright.
    pub fn let_go(&mut self) {
        if let Some(h) = self.held.take() {
            let b = h.axes.back;
            (self.yaw, self.pitch) = ((-b[0]).atan2(-b[1]), b[2].clamp(-1.0, 1.0).asin().clamp(-TOP, TOP));
            self.distance *= h.half[0].max(h.half[1]) / (FOV / 2.0).tan();
        }
    }

    /// Follows the scanner: looks through the middle of its image, a little smoothed because
    /// hands are not steady. Whether there is still some way to go.
    pub fn follow(&mut self, s: &Sight) -> bool {
        let [w, h] = s.size;
        let back = unit(turn(s.at, [(w / 2.0 - s.cx) / s.f, (h / 2.0 - s.cy) / s.f, 1.0]).map(|v| -v));
        // Up stays up, however the scanner is held. Looking straight down there is no up; the
        // view then keeps the way it had.
        let held = turn(s.at, [1.0, 0.0, 0.0]);
        let flat = |v: V3| unit(add(v, back, -dot(v, back)));
        let level = match self.held {
            _ if !s.joining => held,
            _ if back[2].abs() < 0.95 => unit(cross([0.0, 0.0, 1.0], back)),
            Some(before) => flat(before.axes.right),
            None => flat(held),
        };
        let eye = [s.at[12], s.at[13], s.at[14]];
        let before = self.held.filter(|_| length(add(eye, self.eye(), -1.0)) < 150.0).map(|h| (self.eye(), h.axes.back, h.axes.right, self.distance));
        let k = if before.is_some() { 0.3 } else { 1.0 };
        let (from, from_back, from_right, from_distance) = before.unwrap_or((eye, back, level, s.distance));
        let (e, b) = (mix(from, eye, k), unit(mix(from_back, back, k)));
        let r = if dot(from_right, level) < -0.8 { level } else { mix(from_right, level, k) };
        let right = unit(add(r, b, -dot(r, b)));
        let distance = from_distance + (s.distance - from_distance) * k;
        // Room for all the scanner sees, also when it is held sideways.
        let along = dot(right, held).abs().min(1.0);
        let over = (1.0 - along * along).sqrt();
        let half = [(along * w + over * h) / 2.0 / s.f, (over * w + along * h) / 2.0 / s.f];
        let axes = Axes { right, up: cross(b, right), back: b };
        *self = Camera { target: add(e, b, -distance), distance, held: Some(Held { axes, half }), yaw: 0.0, pitch: 0.0 };
        length(add(eye, e, -1.0)) > 0.1 || dot(b, back) < 0.999_999
    }
}

/// A camera on its way.
pub struct Move {
    from: Camera,
    to: Camera,
    start: f64,
    time: f64,
}

impl Move {
    pub fn new(from: Camera, to: Camera, now: f64, time: f64) -> Self {
        // Turn the short way round.
        let turns = ((to.yaw - from.yaw) / (2.0 * PI)).round();
        Move { from: Camera { yaw: from.yaw + turns * 2.0 * PI, ..from }, to, start: now, time }
    }

    /// Where it is now, and whether it has arrived.
    pub fn at(&self, now: f64) -> (Camera, bool) {
        let t = ((now - self.start) / self.time).clamp(0.0, 1.0);
        let (k, a, b) = (t * t * (3.0 - 2.0 * t), &self.from, &self.to);
        let camera = Camera {
            target: mix(a.target, b.target, k),
            yaw: a.yaw + (b.yaw - a.yaw) * k,
            pitch: a.pitch + (b.pitch - a.pitch) * k,
            distance: a.distance * (b.distance / a.distance).powf(k),
            held: None,
        };
        (camera, t >= 1.0)
    }
}

/// Yaw and pitch that look along an axis, seen from the end that `direction` points to.
pub fn along_axis(direction: V3) -> (f64, f64) {
    let [x, y, z] = direction;
    if z.abs() > 0.5 { (0.0, TOP * z.signum()) } else { ((-x).atan2(-y), 0.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on_screen(c: &Camera, p: V3, aspect: f64) -> [f64; 3] {
        let m = c.view(aspect);
        let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
        place(&m, p).map(|v| v / w)
    }
    fn near(a: &[f64], b: &[f64]) {
        assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6), "{a:?} {b:?}");
    }

    #[test]
    fn a_point_in_the_picture_is_found_again() {
        let c = Camera { target: [10.0, -20.0, 30.0], yaw: 0.7, pitch: 0.4, distance: 250.0, held: None };
        let p = c.along([0.3, -0.6], 180.0, 1.5);
        let s = on_screen(&c, p, 1.5);
        near(&s[..2], &[0.3, -0.6]);
        near(&[c.depth(s[2]).unwrap()], &[180.0]);
        assert_eq!(c.depth(0.0), None);
    }

    #[test]
    fn what_is_gripped_stays_under_the_pointer() {
        let mut c = Camera::new();
        let p = c.along([0.4, 0.2], 500.0, 1.3);
        let before = on_screen(&c, p, 1.3);
        c.orbit(0.5, -0.2, p);
        near(&on_screen(&c, p, 1.3), &before);
        c.zoom(0.7, p);
        near(&on_screen(&c, p, 1.3)[..2], &before[..2]);
        c.pan(0.1, 0.05, p);
        let after = on_screen(&c, p, 1.3);
        near(&after[..2], &[before[0] + 0.2 / 1.3, before[1] - 0.1]);
    }

    #[test]
    fn the_wheel_never_leaves_its_limits() {
        let mut c = Camera::new();
        (0..200).for_each(|_| c.zoom(0.5, [0.0; 3]));
        assert_eq!(c.distance, 8.0);
        (0..200).for_each(|_| c.zoom(2.0, [0.0; 3]));
        assert_eq!(c.distance, 5000.0);
    }

    #[test]
    fn axes_are_looked_at_from_their_ends() {
        for d in [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]] {
            let (yaw, pitch) = along_axis(d);
            assert!(dot(Camera { yaw, pitch, ..Camera::new() }.axes().back, d) > 0.999, "{d:?}");
        }
    }

    #[test]
    fn the_scanner_s_view_ends_at_the_scanner() {
        fn sight(at: &M4) -> Sight<'_> {
            Sight { at, joining: true, f: 500.0, cx: 320.0, cy: 256.0, size: [640.0, 512.0], distance: 300.0 }
        }
        let mut at = UPRIGHT;
        (at[12], at[13], at[14]) = (50.0, 60.0, 70.0);
        let s = sight(&at);
        let mut c = Camera::new();
        assert!(!c.follow(&s), "the first look jumps there");
        near(&c.eye(), &[50.0, 60.0, 70.0]);
        assert!(c.axes().up[2] > 0.999 && c.axes().back[1] < -0.999);
        at[12] = 90.0;
        let s = sight(&at);
        assert!(c.follow(&s), "then it follows smoothly");
        assert!((0..60).any(|_| !c.follow(&s)));
        c.let_go();
        assert!(c.held.is_none() && c.pitch.abs() < 1e-3);
    }
}
