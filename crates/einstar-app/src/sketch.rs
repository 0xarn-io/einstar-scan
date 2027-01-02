//! Outlines drawn on the 3D view. One lies on a level through the model, facing the eye as it
//! was when the outline was begun, and goes through the model that way. So the view can turn
//! while it is drawn and after: it stays on the model.

use egui::Pos2;

use crate::camera::{add, dot, length, Axes, Camera, M4, V3};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Lasso,
    Rectangle,
    Circle,
    Polygon,
    /// Painted over with a round brush. Only to cut: the mesh has a brush of its own.
    Brush,
}

/// The name of each, which is that of its icon as well.
pub const SHAPES: [(Shape, &str, &str, &str); 5] = [
    (Shape::Lasso, "lasso", "Lasso", "Draw freely around it"),
    (Shape::Rectangle, "rectangle", "Rectangle", "Drag from one corner to the other"),
    (Shape::Circle, "circle", "Circle", "Drag from the middle outwards"),
    (Shape::Polygon, "polygon", "Polygon", "Press the corners, for straight edges"),
    (Shape::Brush, "edit", "Brush", "Paint over it"),
];

/// What the program is given.
pub struct Outline {
    pub view: M4,
    /// x and y one after the other, −1 to 1 across and up.
    pub points: Vec<f64>,
}

/// What was drawn, for the program.
pub enum Drawn {
    Outline(Outline),
    Strokes(Strokes),
}

/// What a brush went over: lines on the model, each with how far to both sides it reaches, in mm.
#[derive(Default)]
pub struct Strokes {
    pub lines: Vec<(f64, Vec<V3>)>,
    /// The next point begins a line of its own.
    apart: bool,
    points: usize,
}

impl Strokes {
    /// The program takes no more at once.
    const MOST: usize = 1000;

    pub fn full(&self) -> bool {
        self.points >= Self::MOST
    }

    /// The brush was set down, or there is nothing under it.
    pub fn lift(&mut self) {
        self.apart = true;
    }

    pub fn reach(&mut self, radius: f64, at: V3) {
        if self.full() {
            return;
        }
        // Where it jumps it went on to something farther away.
        let far = self.lines.last().and_then(|l| l.1.last()).map(|last| length(add(at, *last, -1.0)));
        match (far, self.lines.last_mut()) {
            (Some(far), Some(line)) if !self.apart && line.0 == radius && far <= (radius * 4.0).max(15.0) => {
                // Steps this short leave the edge as even as it looks.
                if far < radius / 3.0 {
                    return;
                }
                line.1.push(at);
            }
            _ => self.lines.push((radius, vec![at])),
        }
        (self.apart, self.points) = (false, self.points + 1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// It follows the pointer until the button is let go.
    Held,
    /// More corners can be added.
    Open,
    /// It can be looked at from all sides before it is used.
    Closed,
}

pub struct Sketch {
    shape: Shape,
    pub stage: Stage,
    /// Where it was begun, and how wide the picture was for its height.
    camera: Camera,
    aspect: f64,
    /// How far from that eye it lies.
    depth: f64,
    /// Across and up, −1 to 1 as it was seen from there. Of a rectangle two opposite corners,
    /// of a circle its middle and a place on it.
    points: Vec<[f64; 2]>,
}

impl Sketch {
    pub fn new(shape: Shape, camera: Camera, aspect: f64, through: V3, at: [f64; 2]) -> Self {
        let depth = dot(add(camera.eye(), through, -1.0), camera.axes().back);
        Sketch {
            shape,
            stage: if shape == Shape::Polygon { Stage::Open } else { Stage::Held },
            camera,
            aspect,
            depth: if depth > 0.0 { depth } else { camera.distance },
            points: vec![at],
        }
    }

    /// What lies at `at` of the picture that `camera` sees, if the outline's level does.
    fn hit(&self, camera: &Camera, aspect: f64, at: [f64; 2]) -> Option<[f64; 2]> {
        if *camera == self.camera && aspect == self.aspect {
            return Some(at);
        }
        let (eye, Axes { right, up, back }) = (camera.eye(), self.camera.axes());
        let (way, from) = (add(camera.along(at, 1.0, aspect), eye, -1.0), add(eye, self.camera.eye(), -1.0));
        // Along the level there is no telling what is meant.
        let steep = dot(way, back);
        let far = (-self.depth - dot(from, back)) / steep;
        if steep.abs() < 0.05 || far <= 0.0 {
            return None;
        }
        let (p, [sx, sy]) = (add(from, way, far), self.camera.slope(self.aspect));
        Some([dot(p, right) / (sx * self.depth), dot(p, up) / (sy * self.depth)])
    }

    /// The pointer moved while the button is held.
    pub fn follow(&mut self, camera: &Camera, aspect: f64, at: [f64; 2]) {
        let Some(at) = self.hit(camera, aspect, at) else { return };
        if self.shape != Shape::Lasso {
            self.points.truncate(1);
        }
        if self.points.last() != Some(&at) {
            self.points.push(at);
        }
    }

    /// Adds a corner. Not where the level is seen from its side.
    pub fn corner(&mut self, camera: &Camera, aspect: f64, at: [f64; 2]) -> bool {
        let hit = self.hit(camera, aspect, at);
        self.points.extend(hit);
        hit.is_some()
    }

    /// Takes the last corner back. Whether any is left.
    pub fn step_back(&mut self) -> bool {
        self.points.pop();
        !self.points.is_empty()
    }

    /// Its corners in turn.
    fn corners(&self) -> Vec<[f64; 2]> {
        match (self.shape, &self.points[..]) {
            (Shape::Rectangle, &[a, b]) => vec![a, [b[0], a[1]], b, [a[0], b[1]]],
            (Shape::Circle, &[a, b]) => {
                let wide = ((b[0] - a[0]) * self.aspect).hypot(b[1] - a[1]);
                let at = |k: usize| (k as f64 / 64.0 * std::f64::consts::TAU).sin_cos();
                (0..64).map(at).map(|(s, c)| [a[0] + wide * c / self.aspect, a[1] + wide * s]).collect()
            }
            (_, points) => points.to_vec(),
        }
    }

    /// Where it is on a picture, as `on_screen` tells for a place in the space.
    pub fn line(&self, on_screen: impl Fn(V3) -> Option<Pos2>) -> Vec<Pos2> {
        self.corners().into_iter().filter_map(|p| on_screen(self.camera.along(p, self.depth, self.aspect))).collect()
    }

    /// Few enough points for the program. None if nothing is inside.
    pub fn outline(&self) -> Option<Outline> {
        let corners = self.corners();
        let (low, high) = corners.iter().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(l, h), p| ([0, 1].map(|k| l[k].min(p[k])), [0, 1].map(|k| h[k].max(p[k]))));
        let least = if self.shape == Shape::Lasso { 6 } else { 3 };
        (corners.len() >= least && (0..2).all(|k| high[k] - low[k] > 0.004)).then(|| Outline {
            view: self.camera.view(self.aspect),
            points: corners.iter().step_by(corners.len().div_ceil(300)).flatten().copied().collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: f64 = 2.0;

    fn drawn(shape: Shape, points: &[[f64; 2]]) -> Sketch {
        let camera = Camera::new();
        let mut s = Sketch::new(shape, camera, WIDE, camera.target, points[0]);
        for p in &points[1..] {
            if shape == Shape::Polygon {
                assert!(s.corner(&camera, WIDE, *p));
            } else {
                s.follow(&camera, WIDE, *p);
            }
        }
        s
    }

    #[test]
    fn a_lasso_is_thinned_and_a_press_is_none() {
        let round: Vec<_> = (0..1000).map(|i| (f64::from(i) * 0.006).sin_cos()).map(|(s, c)| [c, s]).collect();
        let outline = drawn(Shape::Lasso, &round).outline().unwrap();
        assert!((200..=300).contains(&(outline.points.len() / 2)));
        assert_eq!(outline.points[..2], [1.0, 0.0]);
        for shape in &SHAPES[..4] {
            assert!(drawn(shape.0, &[[0.1, 0.1]]).outline().is_none());
            assert!(drawn(shape.0, &[[0.1, 0.1], [0.101, 0.101]]).outline().is_none());
        }
    }

    #[test]
    fn a_stroke_ends_where_it_jumps_or_the_brush_was_lifted() {
        let mut s = Strokes::default();
        for x in 0..100 {
            s.reach(3.0, [f64::from(x) * 0.25, 0.0, 0.0]);
        }
        s.reach(3.0, [25.0, 0.0, 80.0]);
        s.lift();
        s.reach(3.0, [25.0, 0.0, 80.5]);
        s.reach(5.0, [25.0, 0.0, 84.0]);
        assert_eq!(s.lines.iter().map(|l| (l.0, l.1.len())).collect::<Vec<_>>(), [(3.0, 25), (3.0, 1), (3.0, 1), (5.0, 1)]);
        for x in 0..2000 {
            s.reach(1.0, [f64::from(x), 0.0, 0.0]);
        }
        assert!(s.full() && s.lines.iter().map(|l| l.1.len()).sum::<usize>() == 1000);
    }

    #[test]
    fn a_rectangle_and_a_circle_follow_the_pointer() {
        let r = drawn(Shape::Rectangle, &[[-0.5, 0.5], [0.9, 0.9], [0.5, -0.2]]).outline().unwrap();
        assert_eq!(r.points, [-0.5, 0.5, 0.5, 0.5, 0.5, -0.2, -0.5, -0.2]);
        // Twice as wide as high, so it looks round.
        let c = drawn(Shape::Circle, &[[0.0, 0.0], [0.25, 0.0]]).outline().unwrap();
        assert!(c.points.chunks(2).all(|p| ((p[0] * WIDE).hypot(p[1]) - 0.5).abs() < 1e-9));
    }

    #[test]
    fn corners_added_from_another_side_lie_under_the_pointer() {
        let mut s = drawn(Shape::Polygon, &[[-0.3, -0.3], [0.3, -0.3]]);
        let mut camera = Camera::new();
        let before = camera;
        camera.orbit(0.5, 0.2, camera.target);
        camera.zoom(0.8, camera.target);
        assert!(s.corner(&camera, 1.5, [0.1, 0.4]));
        // Seen from there it is where it was pressed.
        let (at, view) = (*s.points.last().unwrap(), camera.view(1.5));
        let p = before.along(at, s.depth, WIDE);
        let w = view[3] * p[0] + view[7] * p[1] + view[11] * p[2] + view[15];
        let seen = [0, 1].map(|i| (view[i] * p[0] + view[4 + i] * p[1] + view[8 + i] * p[2] + view[12 + i]) / w);
        assert!((seen[0] - 0.1).abs() < 1e-9 && (seen[1] - 0.4).abs() < 1e-9, "{seen:?}");
        // The program gets it as from where it was begun.
        let outline = s.outline().unwrap();
        assert!(outline.view == before.view(WIDE) && outline.points[..4] == [-0.3, -0.3, 0.3, -0.3]);
        // From the side of its level nothing can be added.
        let side = Camera { yaw: before.yaw + std::f64::consts::FRAC_PI_2, pitch: 0.0, ..before };
        assert!(!s.corner(&side, WIDE, [0.0, 0.0]) && s.points.len() == 3);
        assert!(s.step_back() && s.step_back() && !s.step_back());
    }
}
