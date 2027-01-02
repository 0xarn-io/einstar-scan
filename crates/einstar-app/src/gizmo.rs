//! The handle in the 3D view that moves and turns: arrows along X, Y and Z, squares between two of
//! them, rings about them and a ball in the middle. It is as large on the screen from near and far.
//!
//! Adapted from SolidCraft's crates/ui-egui/src/gizmo.rs (MIT OR Apache-2.0, see
//! vendor/solidcraft/NOTICE) for this window's camera: the shapes, their sizes, what a press takes
//! and how a drag is read are the same. Unlike there, a ring seen from its edge is dragged along the
//! line it looks like, and steps are left to the caller.

use std::f64::consts::{PI, TAU};

use egui::{pos2, vec2, Align2, Color32, CursorIcon, Event, FontId, Key, PointerButton, Pos2, Shape, Stroke, StrokeKind, Ui, Vec2};
use solidcraft_theme::Tokens;

use crate::camera::{add, cross, dot, length, unit, V3};
use crate::view::View;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Handle {
    /// The arrow along X, Y or Z.
    Axis(usize),
    /// The square across that axis.
    Plane(usize),
    /// The ring about it.
    Ring(usize),
    /// Goes freely in the plane of the picture.
    Ball,
}

/// How far it was dragged since it was taken.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Move(V3),
    /// About X, Y or Z through the middle, in degrees.
    Turn(usize, f64),
}

/// What happened to it now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Did {
    Taken(Handle),
    Dragged(Change),
    Let(Change),
    /// Esc: as if it had not been taken.
    Dropped,
}

/// Arrows on the screen, in points.
const LONG: f64 = 110.0;
/// Of a ring, as a share of that.
const RING: f64 = 0.62;
/// Where an arrow that points at the eye is drawn: up and to the left.
const HEAD_ON: Vec2 = Vec2::new(-std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2);
/// A ring seen flatter than this, as a sine, is dragged along its line.
const EDGE_ON: f64 = 0.15;
/// A square smaller than this on the screen, in points squared, is not there. Seen straight it has 484.
const FLAT: f32 = 50.0;
const DIRS: [V3; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
const BALL: Color32 = Color32::from_gray(235);
const RIM: Color32 = Color32::from_gray(60);

#[derive(Clone, Copy, Debug)]
struct Grab {
    handle: Handle,
    /// Where the middle was drawn, and how far that is from where it is.
    middle: V3,
    off: V3,
    /// Where it was taken: in its plane, or how far along its axis.
    at: V3,
    along: f64,
    /// Of a ring: the last angle seen, and how far it was turned so far.
    last: f64,
    turned: f64,
    /// What is read from the screen only: where it was pressed, which way it goes, and how much each
    /// point is, in mm or in radians.
    flat: Option<(Pos2, Vec2, f64)>,
}

#[derive(Default)]
pub struct Gizmo {
    grab: Option<Grab>,
    /// Under the pointer.
    over: Option<Handle>,
    /// Where the pointer was last.
    seen: Option<Pos2>,
}

/// Whether the button was not let go by a hand. When a press is lost, as another window came in front,
/// the kit lets it go for us so far away that it is no click (`release_lost_presses` in its window_chrome.rs).
fn lost(events: &[Event], seen: Option<Pos2>) -> bool {
    let away = |from: Pos2, to: Pos2| (to - from - Vec2::splat(1000.0)).length() < 1.0;
    let Some(up) = events.iter().position(|e| matches!(e, Event::PointerButton { button: PointerButton::Primary, pressed: false, .. })) else { return false };
    let moved = |e: &Event| if let Event::PointerMoved(p) = e { Some(*p) } else { None };
    let mut before = events[..up].iter().rev().filter_map(moved);
    let Some(at) = before.next() else { return false };
    // From where it was, or from where the next press is.
    before.next().or(seen).is_some_and(|p| away(p, at)) || events[up..].iter().find_map(moved).is_some_and(|p| away(p, at))
}

struct Shapes {
    /// Which, its two ends, and whether it points at the eye.
    arrows: Vec<(usize, Pos2, Pos2, bool)>,
    squares: Vec<(usize, Vec<Pos2>)>,
    rings: Vec<(usize, Vec<Pos2>)>,
    ball: Pos2,
}

/// Along the two axes across this one, right-handed.
fn across(axis: usize) -> [V3; 2] {
    [DIRS[(axis + 1) % 3], DIRS[(axis + 2) % 3]]
}

/// How many mm a point of the screen is, there.
pub fn scale(view: &View, at: V3) -> Option<f64> {
    let (a, b) = (view.on_screen(at)?, view.on_screen(add(at, view.camera.axes().right, 1.0))?);
    let wide = f64::from(a.distance(b));
    (wide > 1e-9).then(|| 1.0 / wide)
}

/// How far from a line between two points.
fn beside(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * t).distance(p)
}

/// In points of the screen squared.
fn area(corners: &[Pos2]) -> f32 {
    let next = corners.iter().cycle().skip(1);
    corners.iter().zip(next).map(|(a, b)| a.x * b.y - b.x * a.y).sum::<f32>().abs() / 2.0
}

fn inside(p: Pos2, corners: &[Pos2]) -> bool {
    let sides = corners.iter().zip(corners.iter().cycle().skip(1)).map(|(a, b)| (*b - *a).rot90().dot(p - *a));
    let (mut left, mut right) = (false, false);
    sides.for_each(|s| (left, right) = (left || s < -1e-6, right || s > 1e-6));
    corners.len() > 2 && !(left && right)
}

/// Where the eye's line through that point of the screen meets a plane.
fn on_plane(view: &View, p: Pos2, through: V3, normal: V3) -> Option<V3> {
    let (from, way) = view.ray(p);
    let steep = dot(way, normal);
    (steep.abs() > 1e-9).then(|| add(from, way, dot(add(through, from, -1.0), normal) / steep))
}

/// How far along an axis that line comes nearest to it.
fn on_axis(view: &View, p: Pos2, through: V3, axis: V3) -> Option<f64> {
    let (from, way) = view.ray(p);
    let (apart, b) = (add(through, from, -1.0), dot(axis, way));
    let steep = 1.0 - b * b;
    (steep > 1e-6).then(|| (b * dot(way, apart) - dot(axis, apart)) / steep)
}

/// Where a place on a ring is, as an angle.
fn angle_of(at: V3, middle: V3, axis: usize) -> f64 {
    let (from, [a, b]) = (add(at, middle, -1.0), across(axis));
    dot(from, b).atan2(dot(from, a))
}

fn shapes(view: &View, middle: V3, rings: bool) -> Option<Shapes> {
    let long = scale(view, middle)? * LONG;
    let ball = view.on_screen(middle)?;
    let mut s = Shapes { arrows: Vec::new(), squares: Vec::new(), rings: Vec::new(), ball };
    for (k, way) in DIRS.iter().enumerate() {
        let Some((a, b)) = view.on_screen(add(middle, *way, 0.18 * long)).zip(view.on_screen(add(middle, *way, long))) else { continue };
        if f64::from(a.distance(b)) < LONG * 0.82 / 6.0 {
            s.arrows.push((k, ball + HEAD_ON * (0.18 * LONG) as f32, ball + HEAD_ON * LONG as f32, true));
        } else {
            s.arrows.push((k, a, b, false));
        }
    }
    for k in 0..3 {
        let [a, b] = across(k);
        let on = |x: f64, y: f64| view.on_screen(add(add(middle, a, x * long), b, y * long));
        let corners: Vec<_> = [(0.25, 0.25), (0.45, 0.25), (0.45, 0.45), (0.25, 0.45)].into_iter().filter_map(|(x, y)| on(x, y)).collect();
        // Seen from its edge it is a line, and would take the presses of what lies along it.
        if corners.len() == 4 && area(&corners) > FLAT {
            s.squares.push((k, corners));
        }
        let round: Vec<_> = (0..=64).map(|i| f64::from(i) / 64.0 * TAU).filter_map(|t| on(RING * t.cos(), RING * t.sin())).collect();
        if rings && round.len() > 2 {
            s.rings.push((k, round));
        }
    }
    Some(s)
}

fn hit(s: &Shapes, p: Pos2) -> Option<Handle> {
    if s.ball.distance(p) < 9.0 {
        return Some(Handle::Ball);
    }
    if let Some((k, ..)) = s.arrows.iter().find(|(_, a, b, _)| beside(p, *a, *b) < 6.0) {
        return Some(Handle::Axis(*k));
    }
    if let Some((k, _)) = s.squares.iter().find(|(_, q)| inside(p, q)) {
        return Some(Handle::Plane(*k));
    }
    // From some sides two rings lie nearly on each other: the nearer one takes the press.
    let near = |line: &[Pos2]| line.windows(2).map(|w| beside(p, w[0], w[1])).fold(f32::MAX, f32::min);
    s.rings.iter().map(|(k, line)| (*k, near(line))).filter(|r| r.1 < 5.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|r| Handle::Ring(r.0))
}

/// How far it goes to be in reach: nowhere while its middle is in the picture, else to the place
/// free of panels that is nearest to it.
fn into_view(view: &View, middle: V3) -> V3 {
    let at = view.on_screen(middle);
    if at.is_some_and(|p| view.rect().contains(p)) {
        return [0.0; 3];
    }
    let room = view.free;
    let inner = room.shrink2((room.size() * 0.5).min(Vec2::splat(LONG as f32)));
    let goal = at.map_or(room.center(), |p| inner.clamp(p));
    on_plane(view, goal, view.camera.target, view.camera.axes().back).map_or([0.0; 3], |q| add(q, middle, -1.0))
}

impl Gizmo {
    pub fn held(&self) -> bool {
        self.grab.is_some()
    }

    /// Whether the pointer is for it, and not for the view.
    pub fn busy(&self) -> bool {
        self.grab.is_some() || self.over.is_some()
    }

    /// Lets go of it without a word.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Where it is drawn for something whose middle is there, and whether it can turn: away from its
    /// middle, which is then out of sight, it only moves.
    fn stand(view: &View, middle: V3) -> (V3, bool) {
        let off = into_view(view, middle);
        (add(middle, off, 1.0), off == [0.0; 3])
    }

    /// Follows the pointer. `middle` is that of the thing; `free` tells that nothing lies over the view
    /// where the pointer is.
    pub fn follow(&mut self, ui: &Ui, view: &View, middle: V3, free: bool) -> Option<Did> {
        let ctx = ui.ctx();
        if let Some(mut grab) = self.grab {
            // Whatever else Esc does, it is not for now.
            let esc = |e: &Event| matches!(e, Event::Key { key: Key::Escape, pressed: true, .. });
            if ctx.input_mut(|i| (i.events.iter().any(esc), i.events.retain(|e| !esc(e))).0) {
                self.forget();
                return Some(Did::Dropped);
            }
            let seen = self.seen;
            if ctx.input(|i| lost(&i.events, seen)) {
                self.forget();
                return Some(Did::Dropped);
            }
            ctx.set_cursor_icon(CursorIcon::Grabbing);
            let (down, pointer, released) = ctx.input(|i| {
                // The hand may have gone on since the button was let go.
                let up = |e: &Event| match e {
                    Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, .. } => Some(*pos),
                    _ => None,
                };
                (i.pointer.primary_down(), i.pointer.latest_pos(), i.events.iter().find_map(up))
            });
            self.seen = pointer.or(seen);
            let change = grab.change(view, released.or(pointer)?);
            if down && released.is_none() {
                self.grab = Some(grab);
                return Some(Did::Dragged(change));
            }
            self.forget();
            return Some(Did::Let(change));
        }
        let (at, rings) = Self::stand(view, middle);
        let shapes = shapes(view, at, rings)?;
        // The press counts, and not where the pointer got to since.
        let (pressed, pointer) = ctx.input(|i| (i.pointer.button_pressed(PointerButton::Primary).then(|| i.pointer.press_origin()).flatten(), i.pointer.latest_pos()));
        let down = ctx.input(|i| i.pointer.any_down());
        self.over = pressed.or(pointer.filter(|_| !down)).filter(|_| free).and_then(|p| hit(&shapes, p));
        let handle = self.over?;
        ctx.set_cursor_icon(CursorIcon::Grab);
        self.seen = pointer.or(pressed);
        self.grab = Some(Grab { off: add(at, middle, -1.0), ..Grab::new(view, &shapes, handle, at, pressed?)? });
        // What was typed in before is done with.
        ctx.memory_mut(|m| if let Some(id) = m.focused() { m.surrender_focus(id) });
        Some(Did::Taken(handle))
    }

    /// Draws it there, with what is said beside the pointer while it is dragged.
    pub fn paint(&self, ui: &Ui, view: &View, middle: V3, says: Option<&str>) {
        let t = Tokens::view();
        // While it is dragged it goes with the thing, also from where it was put to be in reach.
        let (at, rings) = self.grab.map_or_else(|| Self::stand(view, middle), |g| (add(middle, g.off, 1.0), g.off == [0.0; 3]));
        let Some(s) = shapes(view, at, rings) else { return };
        let p = ui.painter();
        let hot = |h: Handle| self.grab.map(|g| g.handle).or(self.over) == Some(h);
        let color = |h: Handle, k: usize| if hot(h) { t.accent } else { t.axes()[k] };
        for (k, line) in &s.rings {
            let h = Handle::Ring(*k);
            p.add(Shape::line(line.clone(), Stroke::new(if hot(h) { 3.0 } else { 1.8 }, color(h, *k))));
        }
        for (k, corners) in &s.squares {
            let (h, k) = (Handle::Plane(*k), *k);
            p.add(Shape::convex_polygon(corners.clone(), color(h, k).gamma_multiply(if hot(h) { 0.7 } else { 0.35 }), Stroke::new(1.0, color(h, k))));
        }
        for (k, a, b, _) in &s.arrows {
            let h = Handle::Axis(*k);
            arrow(p, *a, *b, color(h, *k), hot(h));
        }
        p.circle(s.ball, 6.0, if hot(Handle::Ball) { t.accent } else { BALL }, Stroke::new(1.5, RIM));
        if let Some((says, at)) = says.zip(ui.input(|i| i.pointer.latest_pos())) {
            let t = Tokens::get();
            let laid = p.layout_no_wrap(says.into(), FontId::proportional(t.font_label), t.text);
            let size = laid.size() + vec2(16.0, 8.0);
            // On the other side of the pointer where there is no room.
            let right = at.x + 20.0 + size.x < view.free.right();
            let place = Align2::LEFT_CENTER.anchor_size(pos2(if right { at.x + 20.0 } else { at.x - 20.0 - size.x }, at.y), size);
            p.rect(place, t.radius_md, t.overlay, Stroke::new(1.0, t.border), StrokeKind::Inside);
            p.galley(place.min + vec2(8.0, 4.0), laid, t.text);
        }
    }

    /// Where a press takes that handle, for the tests.
    #[cfg(test)]
    pub fn grip(view: &View, middle: V3, handle: Handle) -> Pos2 {
        let (at, rings) = Self::stand(view, middle);
        let s = shapes(view, at, rings).unwrap();
        let center = |all: &[Pos2]| (all.iter().fold(Vec2::ZERO, |sum, p| sum + p.to_vec2()) / all.len() as f32).to_pos2();
        match handle {
            Handle::Axis(k) => s.arrows.iter().find(|a| a.0 == k).map(|(_, a, b, _)| a.lerp(*b, 0.75)),
            Handle::Plane(k) => s.squares.iter().find(|q| q.0 == k).map(|(_, q)| center(q)),
            Handle::Ring(k) => s.rings.iter().find(|r| r.0 == k).and_then(|(_, line)| line.iter().copied().find(|p| hit(&s, *p) == Some(handle))),
            Handle::Ball => Some(s.ball),
        }
        .unwrap()
    }
}

impl Grab {
    fn new(view: &View, s: &Shapes, handle: Handle, middle: V3, from: Pos2) -> Option<Self> {
        let mut g = Grab { handle, middle, off: [0.0; 3], at: middle, along: 0.0, last: 0.0, turned: 0.0, flat: None };
        match handle {
            Handle::Axis(k) if s.arrows.iter().any(|a| a.0 == k && a.3) => g.flat = Some((from, HEAD_ON, scale(view, middle)?)),
            Handle::Axis(k) => g.along = on_axis(view, from, middle, DIRS[k])?,
            Handle::Ring(k) => {
                let toward = unit(add(view.ray(s.ball).0, middle, -1.0));
                if dot(toward, DIRS[k]).abs() < EDGE_ON {
                    // The side that faces the eye goes this way when it turns.
                    let way = add(middle, unit(cross(DIRS[k], toward)), scale(view, middle)? * 10.0);
                    g.flat = Some((from, (view.on_screen(way)? - s.ball).normalized(), 1.0 / (RING * LONG)));
                } else {
                    g.last = angle_of(on_plane(view, from, middle, DIRS[k])?, middle, k);
                }
            }
            _ => g.at = on_plane(view, from, middle, g.normal(view))?,
        }
        Some(g)
    }

    fn normal(&self, view: &View) -> V3 {
        match self.handle {
            Handle::Plane(k) => DIRS[k],
            _ => view.camera.axes().back,
        }
    }

    fn change(&mut self, view: &View, p: Pos2) -> Change {
        let flat = self.flat.map(|(from, way, each)| f64::from((p - from).dot(way)) * each);
        match self.handle {
            Handle::Axis(k) => {
                let by = flat.or_else(|| on_axis(view, p, self.middle, DIRS[k]).map(|v| v - self.along)).unwrap_or(0.0);
                Change::Move(DIRS[k].map(|v| v * by))
            }
            Handle::Ring(k) => {
                if let Some(turned) = flat {
                    self.turned = turned;
                } else if let Some(at) = on_plane(view, p, self.middle, DIRS[k]).filter(|at| length(add(*at, self.middle, -1.0)) > 1e-9) {
                    let now = angle_of(at, self.middle, k);
                    self.turned += (now - self.last + PI).rem_euclid(TAU) - PI;
                    self.last = now;
                }
                Change::Turn(k, self.turned.to_degrees())
            }
            _ => Change::Move(on_plane(view, p, self.middle, self.normal(view)).map_or([0.0; 3], |at| add(at, self.at, -1.0))),
        }
    }
}

fn arrow(p: &egui::Painter, a: Pos2, b: Pos2, color: Color32, hot: bool) {
    let long = a.distance(b);
    if long < 1.0 {
        return;
    }
    let way = (b - a) / long;
    let (head, side) = (12.0f32.min(long * 0.5), way.rot90());
    p.line_segment([a, b - way * head * 0.5], Stroke::new(if hot { 3.0 } else { 2.0 }, color));
    p.add(Shape::convex_polygon(vec![b + way * 2.0, b - way * head + side * head * 0.4, b - way * head - side * head * 0.4], color, Stroke::NONE));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(view: &View, handle: Handle) -> (Grab, Pos2) {
        let middle = [50.0, 40.0, 30.0];
        let s = shapes(view, middle, true).unwrap();
        let at = Gizmo::grip(view, middle, handle);
        assert_eq!(hit(&s, at), Some(handle));
        (Grab::new(view, &s, handle, middle, at).unwrap(), at)
    }

    #[test]
    fn each_part_goes_where_it_is_dragged() {
        for flat in [false, true] {
            let mut view = View::of_a_box();
            view.camera.flat = flat;
            let middle = [50.0, 40.0, 30.0];
            for k in 0..3 {
                // The pointer stays on the same place of the arrow.
                let (mut g, at) = taken(&view, Handle::Axis(k));
                let to = view.on_screen(add(middle, DIRS[k], on_axis(&view, at, middle, DIRS[k]).unwrap() + 20.0)).unwrap();
                let Change::Move(by) = g.change(&view, to) else { panic!() };
                assert!((by[k] - 20.0).abs() < 0.01 && (0..3).all(|i| i == k || by[i] == 0.0), "{k}: {by:?}");
                // A square never leaves its plane.
                let (mut g, at) = taken(&view, Handle::Plane(k));
                let Change::Move(by) = g.change(&view, at + vec2(25.0, 10.0)) else { panic!() };
                assert!(by[k].abs() < 1e-9 && length(by) > 1.0);
                // Round the ring and back again.
                let (mut g, at) = taken(&view, Handle::Ring(k));
                let start = angle_of(on_plane(&view, at, middle, DIRS[k]).unwrap(), middle, k);
                let long = scale(&view, middle).unwrap() * LONG * RING;
                let [a, b] = across(k);
                let on = |degrees: f64| {
                    let t = start + degrees.to_radians();
                    view.on_screen(add(add(middle, a, t.cos() * long), b, t.sin() * long)).unwrap()
                };
                for degrees in [0.0, 60.0, 150.0, 240.0, 330.0, 400.0, 300.0, 200.0, 100.0, -20.0] {
                    let Change::Turn(axis, turned) = g.change(&view, on(degrees)) else { panic!() };
                    assert!(axis == k && (turned - degrees).abs() < 1.0, "{k}: {turned} for {degrees}");
                }
            }
            let (mut g, at) = taken(&view, Handle::Ball);
            let Change::Move(by) = g.change(&view, at + vec2(30.0, 0.0)) else { panic!() };
            assert!(dot(by, view.camera.axes().right) > 1.0 && dot(by, view.camera.axes().back).abs() < 1e-6);
        }
    }

    #[test]
    fn from_the_front_arrows_and_rings_still_move() {
        let mut view = View::of_a_box();
        (view.camera.yaw, view.camera.pitch) = (0.0, 0.0);
        view.camera.flat = true;
        // Y points away from the eye: up and to the left is farther along it or nearer, but it goes.
        let (mut g, at) = taken(&view, Handle::Axis(1));
        let Change::Move(by) = g.change(&view, at + HEAD_ON * 40.0) else { panic!() };
        assert!(by[1] > 1.0 && by[0] == 0.0 && by[2] == 0.0);
        // The ring about Z is a level line. Its near side goes to the right when it turns onwards.
        let (mut g, at) = taken(&view, Handle::Ring(2));
        let Change::Turn(2, turned) = g.change(&view, at + vec2((RING * LONG) as f32, 0.0)) else { panic!() };
        assert!((turned.to_radians() - 1.0).abs() < 0.01, "{turned}");
    }

    #[test]
    fn out_of_sight_it_comes_to_the_edge_and_only_moves() {
        let mut view = View::of_a_box();
        let middle = [50.0, 40.0, 30.0];
        assert!(Gizmo::stand(&view, middle).1);
        view.camera.target = add(view.camera.target, view.camera.axes().right, 1000.0);
        let (at, rings) = Gizmo::stand(&view, middle);
        assert!(!rings && view.free.contains(view.on_screen(at).unwrap()));
    }
}
