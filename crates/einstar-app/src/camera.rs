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
/// A direction turned about an axis of length 1, counterclockwise as seen from its end.
fn about(axis: V3, angle: f64, v: V3) -> V3 {
    let (sin, cos) = angle.sin_cos();
    add(add(v.map(|c| c * cos), cross(axis, v), sin), axis, dot(axis, v) * (1.0 - cos))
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
pub const TOP: f64 = PI / 2.0 - 1e-4;
/// Closest and farthest the eye may be from what it looks at.
const DISTANCE: std::ops::RangeInclusive<f64> = 8.0..=5000.0;
/// A flat view is one from so many times as far away, through a lens as much longer. What lies as far
/// behind the middle as the view is high looks a third of a percent smaller then.
const LONG: f64 = 200.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axes {
    pub right: V3,
    pub up: V3,
    /// Towards the viewer.
    pub back: V3,
}

impl Axes {
    fn turned(&self, axis: V3, angle: f64) -> Axes {
        Axes { right: about(axis, angle, self.right), up: about(axis, angle, self.up), back: about(axis, angle, self.back) }
    }

    /// The axis and the angle that turn these into others, the short way.
    fn way(&self, to: &Axes) -> (V3, f64) {
        let pairs = [(self.right, to.right), (self.up, to.up), (self.back, to.back)];
        // The turn as a table: row i, column j.
        let m = |i: usize, j: usize| pairs.iter().map(|(a, b)| b[i] * a[j]).sum::<f64>();
        let sine = [m(2, 1) - m(1, 2), m(0, 2) - m(2, 0), m(1, 0) - m(0, 1)];
        let angle = (length(sine) / 2.0).atan2((m(0, 0) + m(1, 1) + m(2, 2) - 1.0) / 2.0);
        if PI - angle > 1e-3 {
            return (unit(sine), angle);
        }
        // Half a turn: the axis is the only thing that stays, and `sine` is nothing.
        let k = (0..3).max_by(|a, b| m(*a, *a).total_cmp(&m(*b, *b))).unwrap_or(0);
        (unit([0, 1, 2].map(|i| m(i, k) + m(k, i) + if i == k { 2.0 } else { 0.0 })), angle)
    }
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
    /// How far the view leans sideways. Only the arrows round the navigator and a 3D mouse lean it.
    pub roll: f64,
    pub distance: f64,
    pub held: Option<Held>,
    /// Without perspective, as a drawing. The scanner's own view always has it.
    pub flat: bool,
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
        Camera { target: [0.0, 300.0, 0.0], yaw: HOME.0, pitch: HOME.1, roll: 0.0, distance: 600.0, held: None, flat: false }
    }

    pub fn axes(&self) -> Axes {
        if let Some(h) = self.held {
            return h.axes;
        }
        let ((sy, cy), (sp, cp)) = (self.yaw.sin_cos(), self.pitch.sin_cos());
        let (right, back) = ([cy, -sy, 0.0], [-sy * cp, -cy * cp, sp]);
        let level = Axes { right, up: cross(back, right), back };
        if self.roll == 0.0 { level } else { level.turned(back, self.roll) }
    }

    /// Looks along these axes.
    fn set_axes(&mut self, a: &Axes) {
        let b = a.back;
        self.pitch = b[2].clamp(-1.0, 1.0).asin();
        // Straight from above or below, the way the picture stands is all there is to tell the yaw.
        self.yaw = if b[2].abs() > 1.0 - 1e-9 { (-a.right[1]).atan2(a.right[0]) } else { (-b[0]).atan2(-b[1]) };
        self.roll = 0.0;
        let level = self.axes();
        let roll = dot(a.right, level.up).atan2(dot(a.right, level.right));
        self.roll = if roll.abs() < 1e-9 { 0.0 } else { roll };
    }

    /// Turns with everything seen about a point, which stays where it is in the picture. `turn` is
    /// about the picture's right, its up and towards the viewer, and may go over the top.
    pub fn turn_in_view(&mut self, turn: V3, pivot: V3) {
        let (angle, a) = (length(turn), self.axes());
        if !(angle > 1e-12 && angle.is_finite()) {
            return;
        }
        let axis = unit(add(add(a.right.map(|v| v * turn[0]), a.up, turn[1]), a.back, turn[2]));
        self.turn_about(axis, angle, pivot);
    }

    /// The same about an axis of the world.
    pub fn turn_about(&mut self, axis: V3, angle: f64, pivot: V3) {
        let now = self.axes().turned(axis, angle);
        self.target = add(pivot, about(axis, angle, add(self.target, pivot, -1.0)), 1.0);
        self.set_axes(&now);
    }

    /// Stands as another one does, with a point staying where it is in the picture.
    pub fn turned_to(&self, other: &Camera, pivot: V3) -> Self {
        let (axis, angle) = self.axes().way(&other.axes());
        Camera { yaw: other.yaw, pitch: other.pitch, roll: other.roll, held: None, target: add(pivot, about(axis, angle, add(self.target, pivot, -1.0)), 1.0), ..*self }
    }

    /// Looks from where a direction points to, turning the short way. Level if it was level, and
    /// along an axis of the world always square to it.
    pub fn from_side(&self, direction: V3) -> Self {
        let back = unit(direction);
        let along = back.iter().filter(|c| c.abs() > 1e-6).count() == 1;
        let (now, mut to) = (self.axes(), *self);
        to.held = None;
        if self.roll == 0.0 && back[2].abs() < 1.0 - 1e-6 {
            (to.yaw, to.pitch) = ((-back[0]).atan2(-back[1]), back[2].asin().clamp(-TOP, TOP));
            return to;
        }
        let axis = cross(now.back, back);
        let angle = length(axis).atan2(dot(now.back, back));
        let axis = if length(axis) > 1e-9 { unit(axis) } else { now.up };
        let mut right = about(axis, angle, now.right);
        if along {
            let k = (0..3).max_by(|a, b| right[*a].abs().total_cmp(&right[*b].abs())).unwrap_or(0);
            right = std::array::from_fn(|i| if i == k { right[k].signum() } else { 0.0 });
        }
        to.set_axes(&Axes { right, up: cross(back, right), back });
        to
    }

    fn is_flat(&self) -> bool {
        self.flat && self.held.is_none()
    }

    /// How far the eye is from what it looks at.
    pub fn away(&self) -> f64 {
        if self.is_flat() { self.distance * LONG } else { self.distance }
    }

    pub fn eye(&self) -> V3 {
        add(self.target, self.axes().back, self.away())
    }

    /// Half the width and height of the view at distance 1, for its width over its height.
    pub fn slope(&self, aspect: f64) -> [f64; 2] {
        let t = match self.held {
            Some(h) => h.half[1].max(h.half[0] / aspect) * 1.08,
            None if self.flat => (FOV / 2.0).tan() / LONG,
            None => (FOV / 2.0).tan(),
        };
        [t * aspect, t]
    }

    /// The nearest and farthest distance that is drawn.
    pub fn clip(&self) -> [f64; 2] {
        let far = self.distance * 20.0 + 1000.0;
        if self.is_flat() { [self.away() - far, self.away() + far] } else { [self.distance * 0.02, far] }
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

    /// Turns by angles about a point, which stays where it is in the picture. A view that leans
    /// keeps leaning, and still turns the way the pointer goes.
    pub fn orbit(&mut self, dyaw: f64, dpitch: f64, about: V3) {
        let (sin, cos) = self.roll.sin_cos();
        let (dyaw, dpitch) = (dyaw * cos + dpitch * sin, dpitch * cos - dyaw * sin);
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
        let away = (self.away() - dot(add(gripped, self.target, -1.0), a.back)).max(self.distance * 0.02);
        let size = 2.0 * self.slope(1.0)[1] * away;
        self.target = add(add(self.target, a.right, -dx * size), a.up, dy * size);
    }

    /// The point as far away as the one it looks at, but so much beside the middle of the picture,
    /// to the right and down in parts of its height.
    pub fn amid(&self, [right, down]: [f64; 2]) -> V3 {
        let mut there = *self;
        there.pan(-right, -down, self.target);
        there.target
    }

    /// Comes closer to a point, or goes away from it.
    pub fn zoom(&mut self, factor: f64, anchor: V3) {
        // No farther away than it may go, or what is seen would slide out of the picture there.
        let factor = factor.min(DISTANCE.end() / self.distance);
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
        Camera { target: middle, yaw, pitch, roll: 0.0, distance: radius / (FOV / 2.0).sin() * (1.0 / aspect).max(1.0) * 0.95, held: None, flat: false }
    }

    /// Looks at a point so that `width` mm fit across.
    pub fn at_spot((yaw, pitch): (f64, f64), spot: V3, width: f64, aspect: f64) -> Self {
        let distance = width / 2.0 / ((FOV / 2.0).tan() * aspect);
        Camera { target: spot, yaw, pitch, roll: 0.0, distance: distance.clamp(*DISTANCE.start(), *DISTANCE.end()), held: None, flat: false }
    }

    /// Leaves the scanner's view, staying where it was but upright.
    pub fn let_go(&mut self) {
        if let Some(h) = self.held.take() {
            let b = h.axes.back;
            (self.yaw, self.pitch) = ((-b[0]).atan2(-b[1]), b[2].clamp(-1.0, 1.0).asin().clamp(-TOP, TOP));
            self.roll = 0.0;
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
        *self = Camera { target: add(e, b, -distance), distance, held: Some(Held { axes, half }), yaw: 0.0, pitch: 0.0, roll: 0.0, flat: self.flat };
        length(add(eye, e, -1.0)) > 0.1 || dot(b, back) < 0.999_999
    }
}

/// A camera on its way.
pub struct Move {
    from: Camera,
    to: Camera,
    start: f64,
    time: f64,
    /// A view that leans, or goes over the top, is turned as a whole: about what and how far.
    whole: Option<(V3, f64)>,
    /// The point that stays where it is in the picture meanwhile.
    pivot: Option<V3>,
}

impl Move {
    pub fn new(from: Camera, to: Camera, now: f64, time: f64) -> Self {
        // Turn the short way round.
        let turns = ((to.yaw - from.yaw) / (2.0 * PI)).round();
        let whole = (from.roll != 0.0 || to.roll != 0.0).then(|| from.axes().way(&to.axes()));
        Move { from: Camera { yaw: from.yaw + turns * 2.0 * PI, ..from }, to, start: now, time, whole, pivot: None }
    }

    /// The same, turning all the way about one point.
    pub fn round(from: Camera, to: Camera, pivot: V3, now: f64, time: f64) -> Self {
        Move { whole: Some(from.axes().way(&to.axes())), pivot: Some(pivot), ..Move::new(from, to, now, time) }
    }

    /// It turns about one point all the way.
    pub fn turns(&self) -> bool {
        self.pivot.is_some()
    }

    /// Where it ends.
    pub fn end(&self) -> Camera {
        self.to
    }

    /// Where it is now, and whether it has arrived.
    pub fn at(&self, now: f64) -> (Camera, bool) {
        let t = ((now - self.start) / self.time).clamp(0.0, 1.0);
        let (k, a, b) = (t * t * (3.0 - 2.0 * t), &self.from, &self.to);
        if t >= 1.0 {
            return (*b, true);
        }
        let mut camera = Camera {
            target: mix(a.target, b.target, k),
            yaw: a.yaw + (b.yaw - a.yaw) * k,
            pitch: a.pitch + (b.pitch - a.pitch) * k,
            roll: 0.0,
            distance: a.distance * (b.distance / a.distance).powf(k),
            held: None,
            flat: b.flat,
        };
        if let Some((axis, angle)) = self.whole {
            camera.set_axes(&a.axes().turned(axis, angle * k));
            if let Some(pivot) = self.pivot {
                camera.target = add(pivot, about(axis, angle * k, add(a.target, pivot, -1.0)), 1.0);
            }
        }
        (camera, false)
    }
}

/// What turns and shifts back again what `m` turns and shifts.
pub fn undone(m: &M4) -> M4 {
    let t = [m[12], m[13], m[14]];
    let back = |k: usize| dot([m[4 * k], m[4 * k + 1], m[4 * k + 2]], t);
    [m[0], m[4], m[8], 0.0, m[1], m[5], m[9], 0.0, m[2], m[6], m[10], 0.0, -back(0), -back(1), -back(2), 1.0]
}

/// Degrees to the right of the front, and up, from where one sees what was moved as from these
/// before. It cannot be seen askew, so how it is turned in the picture can be another.
pub fn looking_along(by: &M4, [yaw, pitch]: [f64; 2]) -> [f64; 2] {
    let ((sy, cy), (sp, cp)) = (yaw.to_radians().sin_cos(), pitch.to_radians().sin_cos());
    let [x, y, z] = turn(by, [sy * cp, -cy * cp, sp]);
    let yaw = if x.hypot(y) > 1e-6 {
        x.atan2(-y)
    } else {
        // Straight from above or below, what is up in the picture tells it.
        let up = turn(by, [-sy * sp, cy * sp, cp]).map(|v| v * z.signum());
        (-up[0]).atan2(up[1])
    };
    [yaw.to_degrees(), z.clamp(-1.0, 1.0).asin().to_degrees()]
}

/// Yaw and pitch that look along an axis, or from a corner, seen from the end that `direction` points to.
pub fn along_axis(direction: V3) -> (f64, f64) {
    let [x, y, z] = direction;
    if x.hypot(y) < 1e-6 { (0.0, TOP * z.signum()) } else { ((-x).atan2(-y), unit(direction)[2].asin()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_moved_is_seen_as_before() {
        // A quarter turn about z, and a shift.
        let by: M4 = [0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 5.0, 6.0, 7.0, 1.0];
        let near = |a: &[f64], b: &[f64]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
        assert!(near(&multiply(&undone(&by), &by), &multiply(&by, &undone(&by))) && near(&place(&undone(&by), place(&by, [1.0, 2.0, 3.0])), &[1.0, 2.0, 3.0]));
        assert!(near(&looking_along(&by, [30.0, 20.0]), &[120.0, 20.0]) && near(&looking_along(&by, [30.0, 90.0]), &[120.0, 90.0]) && near(&looking_along(&by, [30.0, -90.0]), &[120.0, -90.0]));
        // Laid on its front: what was seen from above is seen from the front.
        let laid: M4 = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        assert!(near(&looking_along(&laid, [0.0, 90.0]), &[0.0, 0.0]));
    }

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
        let c = Camera { target: [10.0, -20.0, 30.0], yaw: 0.7, pitch: 0.4, roll: 0.3, distance: 250.0, held: None, flat: false };
        let p = c.along([0.3, -0.6], 180.0, 1.5);
        let s = on_screen(&c, p, 1.5);
        near(&s[..2], &[0.3, -0.6]);
        near(&[c.depth(s[2]).unwrap()], &[180.0]);
        assert_eq!(c.depth(0.0), None);
    }

    #[test]
    fn a_flat_view_shows_equal_lengths_equally_long() {
        let c = Camera { flat: true, ..Camera::new() };
        let long = |c: &Camera, back: f64| {
            let p = add(c.target, c.axes().back, back);
            on_screen(c, add(p, c.axes().right, 100.0), 1.5)[0] - on_screen(c, p, 1.5)[0]
        };
        assert!((long(&c, 200.0) / long(&c, -200.0) - 1.0).abs() < 0.005);
        // As large as with perspective in the middle.
        near(&[long(&c, 0.0)], &[long(&Camera { flat: false, ..c }, 0.0)]);
        let p = c.along([0.3, -0.6], c.away() - 50.0, 1.5);
        let s = on_screen(&c, p, 1.5);
        near(&s[..2], &[0.3, -0.6]);
        assert!((c.depth(s[2]).unwrap() - c.away() + 50.0).abs() < 1e-6 && (dot(add(p, c.target, -1.0), c.axes().back) - 50.0).abs() < 1e-6);
        // At both ends of the wheel what is there is drawn.
        for distance in [8.0, 5000.0] {
            let [n, f] = Camera { distance, ..c }.clip();
            assert!(n > 0.0 && n < distance * (LONG - 1.0) && f > distance * (LONG + 1.0));
        }
    }

    #[test]
    fn a_spot_fills_the_width_asked_for() {
        let c = Camera::at_spot((-PI / 2.0, 0.0), [5.0, 6.0, 7.0], 40.0, 1.6);
        // From the right: what is farther back is farther right in the picture.
        near(&on_screen(&c, [5.0, 26.0, 7.0], 1.6)[..2], &[1.0, 0.0]);
        near(&on_screen(&c, [5.0, 6.0, 7.0], 1.6)[..2], &[0.0, 0.0]);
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

    fn same(a: &Axes, b: &Axes) {
        for (a, b) in [(a.right, b.right), (a.up, b.up), (a.back, b.back)] {
            near(&a, &b);
        }
    }

    #[test]
    fn four_quarter_turns_come_back_over_the_top() {
        let pivot = [30.0, -10.0, 5.0];
        for turn in [[-PI / 2.0, 0.0, 0.0], [PI / 2.0, 0.0, 0.0], [0.0, PI / 2.0, 0.0], [0.0, 0.0, -PI / 2.0]] {
            let start = Camera::new();
            let mut c = start;
            let seen = on_screen(&c, pivot, 1.3);
            for k in 1..=4 {
                let before = c.axes();
                c.turn_in_view(turn, pivot);
                near(&on_screen(&c, pivot, 1.3), &seen);
                assert!(length(add(c.axes().right, before.right, -1.0)) + length(add(c.axes().up, before.up, -1.0)) > 1.0, "{turn:?} {k}");
            }
            same(&c.axes(), &start.axes());
            near(&c.target, &start.target);
        }
        // Upwards means that more is seen from above.
        let mut c = Camera { pitch: 0.1, ..Camera::new() };
        c.turn_in_view([-0.3, 0.0, 0.0], pivot);
        near(&[c.pitch, c.roll], &[0.4, 0.0]);
    }

    #[test]
    fn a_leaning_view_turns_the_way_the_pointer_goes() {
        // Exactly when looked at from the side. From above a step sideways counts less, as it
        // does in a level view.
        for (pitch, most) in [(0.0, 0.01), (Camera::new().pitch, 0.1)] {
            let leaning = Camera { roll: 1.2, pitch, ..Camera::new() };
            // What lies nearer than the middle moves with the pointer.
            let p = leaning.along([0.0, 0.0], 400.0, 1.0);
            let after = |dyaw, dpitch| {
                let mut c = leaning;
                c.orbit(dyaw, dpitch, c.target);
                on_screen(&c, p, 1.0)
            };
            let [x, y, _] = after(0.001, 0.0);
            assert!(x > 0.0 && y.abs() < x * most, "{pitch}: {x} {y}");
            let [x, y, _] = after(0.0, 0.001);
            assert!(y < 0.0 && x.abs() < -y * most, "{pitch}: {x} {y}");
        }
    }

    #[test]
    fn a_side_is_looked_at_squarely() {
        for roll in [0.0, 0.7, -2.5] {
            let c = Camera { roll, ..Camera::new() };
            for d in [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]] {
                let a = c.from_side(d).axes();
                assert!(dot(a.back, d) > 0.999_999, "{d:?} {roll}");
                assert!(a.right.iter().any(|v| v.abs() > 0.999_999), "{d:?} {roll} {a:?}");
                near(&cross(a.back, a.right), &a.up);
            }
            let d = unit([1.0, 2.0, 2.0]);
            assert!(dot(c.from_side(d).axes().back, d) > 0.999_999);
        }
        assert_eq!(Camera::new().from_side([1.0, 2.0, 2.0]).roll, 0.0);
    }

    #[test]
    fn a_move_arrives_and_keeps_its_pivot() {
        let (from, pivot) = (Camera::new(), [40.0, 20.0, 60.0]);
        for turn in [[0.0, PI, 0.0], [-PI / 2.0, 0.0, 0.0], [0.0, 0.0, PI / 2.0], [0.0, 0.15, 0.0]] {
            let mut to = from;
            to.turn_in_view(turn, pivot);
            let m = Move::round(from, to, pivot, 0.0, 1.0);
            let seen = on_screen(&from, pivot, 1.3);
            same(&m.at(0.0).0.axes(), &from.axes());
            for k in 0..=20 {
                let (c, arrived) = m.at(f64::from(k) / 20.0);
                near(&on_screen(&c, pivot, 1.3), &seen);
                assert_eq!(arrived, k == 20);
            }
            same(&m.at(0.999_999_9).0.axes(), &to.axes());
            assert_eq!(m.at(1.0).0, to);
        }
        // From a leaning view home: no jump at either end.
        let lean = Camera { roll: 2.0, pitch: -0.3, ..from };
        let m = Move::new(lean, from, 0.0, 1.0);
        same(&m.at(0.0).0.axes(), &lean.axes());
        same(&m.at(0.999_999_9).0.axes(), &from.axes());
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
