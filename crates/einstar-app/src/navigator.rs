//! What stands in a corner of the 3D view and turns it: the axes, or a solid body with arrows
//! around it. Both, and what can be set about them, are as in SolidCraft; the arrows are drawn as
//! in its `crates/ui-egui/src/icons/navigation.rs` and stand where its
//! `crates/ui-egui/src/navigator_controls.rs` has them (MIT OR Apache-2.0).

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};
use std::f64::consts::PI;
use std::sync::Arc;

use egui::{pos2, vec2, Color32, Id, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};
use serde_json::{json, Map, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::view_compass::{self, Compass, Drag, ViewAction, ViewAxes};
use solidcraft_ui_kit::{self as ui_kit, icons, BackingTooltipExt as _, Item, Menu};

use crate::body::{Body, Drawn, Paint};
use crate::camera::{cross, dot, Axes, Camera, V3};

/// Half the room the axes take, and the body with its arrows.
const AXES: f32 = 49.5;
const SOLID: f32 = 56.0;
/// The body and its arrows are laid out on a square of 164, in which the body fills this radius.
const SCALE: f32 = 2.0 * SOLID / 164.0;
const RADIUS: f32 = 69.28;
/// With Shift the arrows turn by a tenth.
const QUARTER: f64 = PI / 2.0;
const SPEEDS: std::ops::RangeInclusive<f64> = 0.5..=3.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

pub const CORNERS: [(Corner, &str, &str); 4] =
    [(Corner::TopLeft, "top_left", "Top left"), (Corner::TopRight, "top_right", "Top right"), (Corner::BottomLeft, "bottom_left", "Bottom left"), (Corner::BottomRight, "bottom_right", "Bottom right")];

/// What can be set.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The body in place of the axes.
    pub solid: bool,
    pub corner: Corner,
    pub turn_around: bool,
    pub arrows: bool,
    pub home: bool,
    pub back_arrows: bool,
    pub back_rolls: bool,
    /// Choosing a view also shows everything.
    pub fit: bool,
    /// Views are gone to rather than jumped to, and how fast.
    pub glide: bool,
    pub speed: f64,
    /// The body is the scan that was kept for it, not the cube; and it has the scan's colours.
    pub scan: bool,
    pub own_colors: bool,
    pub body: Option<Arc<Body>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            solid: false,
            corner: Corner::default(),
            turn_around: true,
            arrows: true,
            home: true,
            back_arrows: false,
            back_rolls: false,
            fit: false,
            glide: true,
            speed: 1.0,
            scan: false,
            own_colors: true,
            body: None,
        }
    }
}

impl Settings {
    fn flags(&mut self) -> [(&'static str, &mut bool); 10] {
        [
            ("solid", &mut self.solid),
            ("turn_around", &mut self.turn_around),
            ("arrows", &mut self.arrows),
            ("home", &mut self.home),
            ("back_arrows", &mut self.back_arrows),
            ("back_rolls", &mut self.back_rolls),
            ("fit", &mut self.fit),
            ("glide", &mut self.glide),
            ("scan", &mut self.scan),
            ("own_colors", &mut self.own_colors),
        ]
    }

    /// Only what is otherwise than in the beginning.
    pub fn write(&self) -> Value {
        let (mut now, mut born) = (self.clone(), Settings::default());
        let mut all = Map::new();
        for ((key, now), (_, born)) in now.flags().into_iter().zip(born.flags()) {
            if now != born {
                all.insert(key.into(), json!(now));
            }
        }
        if let Some((_, id, _)) = CORNERS.iter().find(|c| c.0 == self.corner && c.0 != Corner::default()) {
            all.insert("corner".into(), json!(id));
        }
        if self.speed != 1.0 {
            all.insert("speed".into(), json!(self.speed));
        }
        if let Some(body) = &self.body {
            all.insert("body".into(), json!(body.written()));
        }
        Value::Object(all)
    }

    /// Takes over what was written; what makes no sense stays as it is.
    pub fn read(&mut self, v: &Value) {
        for (key, now) in self.flags() {
            *now = v[key].as_bool().unwrap_or(*now);
        }
        if let Some(c) = CORNERS.iter().find(|c| v["corner"] == c.1) {
            self.corner = c.0;
        }
        self.speed = v["speed"].as_f64().filter(|s| SPEEDS.contains(s)).unwrap_or(self.speed);
        if let Some(body) = v["body"].as_str().and_then(Body::read) {
            self.body = Some(Arc::new(body));
        }
        self.scan &= self.body.is_some();
    }

    /// How long going to a view takes, in seconds.
    pub fn time(&self) -> f64 {
        if self.glide { 0.35 / self.speed } else { 0.0 }
    }

    /// Half the room it takes, across and down.
    pub fn half(&self) -> f32 {
        if self.solid { SOLID } else { AXES }
    }

    /// Where its middle is, in the part of the view that no card covers.
    pub fn place(&self, free: Rect, gap: f32) -> Pos2 {
        let r = free.shrink(self.half() + gap);
        match self.corner {
            Corner::TopLeft => r.left_top(),
            Corner::TopRight => r.right_top(),
            Corner::BottomLeft => r.left_bottom(),
            Corner::BottomRight => r.right_bottom(),
        }
    }

    /// The same, but beside or under the panels that float in its corner, where there is room.
    pub fn clear(&self, free: Rect, gap: f32, floating: &[Rect]) -> Pos2 {
        let (corner, room, off) = (self.place(free, gap), free.shrink(self.half() + gap), self.half() + gap);
        let (mut across, mut down) = (vec![corner.x], vec![corner.y]);
        for r in floating {
            across.extend([r.left() - off, r.right() + off]);
            down.extend([r.top() - off, r.bottom() + off]);
        }
        let places = across.iter().flat_map(|x| down.iter().map(|y| Pos2::new(*x, *y)));
        let fits = |p: &Pos2| *p == corner || room.contains(*p);
        let seen = |p: &Pos2| floating.iter().all(|r| !r.intersects(Rect::from_center_size(*p, Vec2::splat(2.0 * off - 1.0))));
        places.filter(|p| fits(p) && seen(p)).min_by(|a, b| a.distance(corner).total_cmp(&b.distance(corner))).unwrap_or(corner)
    }

    /// The pointer there is not for the 3D view.
    pub fn covers(&self, centre: Pos2, p: Pos2) -> bool {
        if self.solid { Rect::from_center_size(centre, Vec2::splat(2.0 * SOLID)).contains(p) } else { p.distance(centre) <= AXES + 24.0 }
    }
}

/// What was pressed.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// A drag of so many points.
    Drag(f64, f64),
    /// Looks along an axis, from its end.
    Axis(V3),
    /// Looks straight at a side.
    Side(V3),
    /// Turns about the picture's right, its up and towards the viewer.
    Turn(V3),
    Home,
    /// From the menu: the axes or the body, a corner, the scan that is open as the body, Preferences.
    Solid(bool),
    Corner(Corner),
    UseScan,
    Preferences,
}

struct Shown {
    body: Arc<Body>,
    axes: Axes,
    drawn: Drawn,
    paint: Option<Paint>,
    picture: Option<egui::TextureHandle>,
}

#[derive(Default)]
pub struct Navigator {
    drag: Drag,
    cube: Option<Arc<Body>>,
    shown: Option<Shown>,
}

impl Navigator {
    /// Draws it, and tells what was pressed on it. `free` is false while something else is open.
    pub fn show(&mut self, ui: &mut Ui, set: &Settings, axes: Axes, centre: Pos2, free: bool) -> Option<Act> {
        let hover = ui.input(|i| i.pointer.hover_pos()).filter(|p| free && set.covers(centre, *p));
        let hover = hover.filter(|p| ui.ctx().layer_id_at(*p).is_none_or(|l| l == ui.layer_id()));
        let radius = if set.solid { RADIUS * SCALE } else { AXES };
        let turned = view_compass::orbit(ui, &mut self.drag, hover.is_some(), |p| p.distance(centre) <= radius);
        // Under everything else that can be pressed, it takes the right button.
        let whole = Rect::from_center_size(centre, Vec2::splat(2.0 * set.half()));
        let under = ui.interact(whole, Id::unique("navigator"), Sense::click());
        let pressed = if set.solid { self.solid(ui, set, &axes, centre, hover, turned.orbiting) } else { compass(ui, set, &axes, centre, hover, turned.orbiting) };
        let chosen = Menu::context_items(&under, &menu(set)).and_then(|item| chosen(&item.id));
        turned.step.map(|s| Act::Drag(s.dx, s.dy)).or(pressed).or(chosen)
    }

    fn solid(&mut self, ui: &mut Ui, set: &Settings, axes: &Axes, centre: Pos2, hover: Option<Pos2>, orbiting: bool) -> Option<Act> {
        let cube = self.cube.get_or_insert_with(|| Arc::new(Body::cube()));
        let body = set.body.as_ref().filter(|_| set.scan).unwrap_or(cube).clone();
        let active = orbiting || hover.is_some();
        let (t, view) = (Tokens::get().navigator(active), Tokens::view());
        let ppp = ui.pixels_per_point();
        let dots = (2.0 * RADIUS * SCALE * ppp).ceil().max(1.0) as usize;
        if self.shown.as_ref().is_none_or(|s| !Arc::ptr_eq(&s.body, &body) || s.axes != *axes || s.drawn.dots != dots) {
            let picture = self.shown.take().and_then(|s| s.picture);
            self.shown = Some(Shown { drawn: body.drawn(axes, dots), axes: *axes, body: body.clone(), paint: None, picture });
        }
        let shown = self.shown.as_mut()?;
        let image = Rect::from_center_size(centre, Vec2::splat(shown.drawn.dots as f32 / ppp));
        let lit = hover.filter(|_| !orbiting).and_then(|p| {
            let at = (p - image.min) / image.size();
            body.side_at(&shown.drawn, at.x, at.y)
        });
        let own = set.own_colors && !body.is_cube();
        let paint = Paint { face: t.navigator_face, hover: t.navigator_hover, behind: view.viewport_top, own, faint: if active { 0.0 } else { 0.45 }, lit };
        if shown.paint != Some(paint) || shown.picture.is_none() {
            let made = body.painted(&shown.drawn, &paint);
            match &mut shown.picture {
                Some(texture) => texture.set(made, egui::TextureOptions::LINEAR),
                none => *none = Some(ui.ctx().load_texture("navigator", made, egui::TextureOptions::LINEAR)),
            }
            shown.paint = Some(paint);
        }
        let p = ui.painter().clone();
        if let Some(texture) = &shown.picture {
            p.image(texture.id(), image, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        }
        let on_screen = |v: V3| centre + vec2(dot(v, axes.right) as f32, -dot(v, axes.up) as f32) * (RADIUS * SCALE);
        let mut edges = body.edges(axes);
        // Those of the side under the pointer on top of the others.
        edges.sort_by_key(|(_, of)| lit.is_some_and(|l| of.contains(&l)));
        for (ends, of) in edges {
            let color = if lit.is_some_and(|l| of.contains(&l)) { t.accent } else { t.navigator_border };
            p.line_segment(ends.map(on_screen), Stroke::new(1.0, color));
        }
        if body.is_cube() {
            names(&p, &body, axes, &t, RADIUS * SCALE / 3f32.sqrt(), on_screen);
        }
        let mut act = None;
        if let Some(side) = lit {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if ui.input(|i| i.pointer.primary_clicked()) {
                act = body.sides.get(side).map(|s| Act::Side(*s));
            }
        }
        let fine = ui.input(|i| i.modifiers.shift);
        let step = if fine { QUARTER / 10.0 } else { QUARTER };
        let degrees = if fine { "9°" } else { "90° (Shift: 9°)" };
        let mut press = |rect: Rect, name: &str, what: Act, help: &str| {
            let r = ui.interact(rect, Id::unique(("navigator", name)), if active { Sense::click() } else { Sense::hover() });
            let r = r.backing_on_hover_text(help);
            if r.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if r.clicked() {
                act = Some(what);
            }
            r.hovered()
        };
        if set.arrows {
            for (k, (way, words)) in [(vec2(-1.0, 0.0), "left"), (vec2(1.0, 0.0), "right"), (vec2(0.0, -1.0), "up"), (vec2(0.0, 1.0), "down")].into_iter().enumerate() {
                let other = ["right", "left", "down", "up"][k];
                let (sign, words) = if set.back_arrows { (-step, other) } else { (step, words) };
                let turn = [f64::from(way.y) * sign, f64::from(way.x) * sign, 0.0];
                let at = centre + way * (74.0 * SCALE);
                let hovered = press(Rect::from_center_size(at, Vec2::splat(16.0 * SCALE).max(Vec2::splat(14.0))), words, Act::Turn(turn), &format!("Turn {words} {degrees}"));
                if active {
                    arrow(&p, at, -way * SCALE, hovered, &t);
                }
            }
            for (at, size, clockwise) in [(vec2(42.0, -72.0), vec2(40.0, 20.0), false), (vec2(72.0, -42.0), vec2(20.0, 40.0), true)] {
                let goes = clockwise != set.back_rolls;
                let words = if goes { "clockwise" } else { "counterclockwise" };
                let turn = Act::Turn([0.0, 0.0, if goes { step } else { -step }]);
                let hovered = press(Rect::from_center_size(centre + at * SCALE, size * SCALE), words, turn, &format!("Turn the picture {words} {degrees}"));
                if active {
                    curved_arrow(&p, centre + vec2(42.0, -42.0) * SCALE, clockwise, hovered, &t);
                }
            }
        }
        let corners = [(set.home, vec2(-65.0, -65.0), "home", Act::Home, "Home view"), (set.turn_around, vec2(65.0, 65.0), "turn_around", Act::Turn([0.0, PI, 0.0]), "Turn around 180°")];
        for (_, at, icon, what, help) in corners.into_iter().filter(|c| c.0) {
            let rect = Rect::from_center_size(centre + at * SCALE, Vec2::splat(26.0 * SCALE));
            let hovered = press(rect, icon, what, help);
            if active {
                if hovered {
                    p.rect_filled(rect, t.radius_sm, t.hover);
                }
                icons::paint_icon(&p, rect.shrink(1.5), icon, if hovered { 1.0 } else { 0.8 });
            }
        }
        act
    }
}

fn compass(ui: &mut Ui, set: &Settings, a: &Axes, centre: Pos2, hover: Option<Pos2>, orbiting: bool) -> Option<Act> {
    let shown = Compass {
        clip: ui.clip_rect(),
        centre,
        axes: ViewAxes { right: a.right, up: a.up, back: a.back },
        hover,
        orbiting,
        snap_hint: false,
        home_label: "Home view".into(),
        turn_around_label: set.turn_around.then(|| "Turn around 180°".into()),
    };
    view_compass::show(ui, &shown).map(|action| match action {
        ViewAction::Snap { direction, .. } => Act::Axis(direction),
        ViewAction::Home => Act::Home,
        ViewAction::TurnAround => Act::Turn([0.0, PI, 0.0]),
    })
}

/// What a right click on it offers, and the button for it.
pub fn menu(set: &Settings) -> Vec<Item> {
    let corners = CORNERS.iter().map(|(c, id, name)| Item::action(id, name, "").checked(*c == set.corner)).collect();
    vec![
        Item::action("axes", "Axes", "").checked(!set.solid),
        Item::action("solid", "Solid", "").checked(set.solid),
        Item::sep(),
        Item::submenu("corner", "Corner", "", corners),
        Item::action("use", "Use this scan as the solid", "scan"),
        Item::sep(),
        Item::action("preferences", "Navigation…", "settings"),
    ]
}

pub fn chosen(id: &str) -> Option<Act> {
    Some(match id {
        "axes" | "solid" => Act::Solid(id == "solid"),
        "use" => Act::UseScan,
        "preferences" => Act::Preferences,
        _ => Act::Corner(CORNERS.iter().find(|c| c.1 == id)?.0),
    })
}

/// The sides of the cube by name, lying flat on them. `size` is that of half a side on the screen.
fn names(p: &Painter, cube: &Body, axes: &Axes, t: &Tokens, size: f32, on_screen: impl Fn(V3) -> Pos2) {
    let atlas = p.fonts(|f| f.font_image_size());
    for (k, side) in cube.sides.iter().enumerate() {
        let facing = dot(*side, axes.back) as f32;
        if facing < 0.2 {
            continue;
        }
        let color = t.navigator_text.gamma_multiply(((facing - 0.2) * 4.0).min(1.0));
        let laid = p.layout_no_wrap(["Right", "Left", "Back", "Front", "Top", "Bottom"][k].into(), ui_kit::type_face::semibold(size * 0.46), color);
        // Upright, or as the home view and the view from below show them.
        let up = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]][k.saturating_sub(3)];
        let right = cross(up, *side);
        let middle = laid.size() / 2.0;
        for row in &laid.rows {
            let mut mesh = row.visuals.mesh.clone();
            for v in &mut mesh.vertices {
                let [x, y] = [v.pos.x + row.pos.x - middle.x, v.pos.y + row.pos.y - middle.y].map(|d| f64::from(d / size));
                v.pos = on_screen([0, 1, 2].map(|i| (side[i] + right[i] * x - up[i] * y) / 3f64.sqrt()));
                v.uv = pos2(v.uv.x / atlas[0] as f32, v.uv.y / atlas[1] as f32);
            }
            p.add(Shape::mesh(mesh));
        }
    }
    p.ctx().data_mut(|d| d.insert_temp(Id::unique("navigator names"), atlas));
}

/// At the end of a picture: draws another if the letters have moved to a larger sheet since the
/// names were put on the cube, as those would show something else on it.
pub fn settle(ctx: &egui::Context) {
    let used = ctx.data_mut(|d| d.remove_temp::<[usize; 2]>(Id::unique("navigator names")));
    if used.is_some_and(|used| used != ctx.fonts(|f| f.font_image_size())) {
        ctx.request_repaint();
    }
}

fn arrow(p: &Painter, at: Pos2, way: Vec2, hover: bool, t: &Tokens) {
    let side = vec2(-way.y, way.x);
    let (fill, line) = if hover { (t.accent_soft, t.accent) } else { (t.navigator_face, t.navigator_border) };
    p.add(Shape::convex_polygon(vec![at + way * 7.0, at - way * 5.0 + side * 7.0, at - way * 5.0 - side * 7.0], fill, Stroke::new(1.0, line)));
}

fn curved_arrow(p: &Painter, at: Pos2, clockwise: bool, hover: bool, t: &Tokens) {
    let (start, end) = if clockwise { (-FRAC_PI_4 + 0.12, 0.0) } else { (-FRAC_PI_4 - 0.12, -FRAC_PI_2) };
    let points: Vec<_> = (0..=16).map(|i| at + Vec2::angled(egui::lerp(start..=end, i as f32 / 16.0)) * (32.0 * SCALE)).collect();
    let tip = points[16];
    let (fill, line) = if hover { (t.accent_soft, t.accent) } else { (t.navigator_face, t.navigator_border) };
    p.add(Shape::line(points.clone(), Stroke::new(5.0 * SCALE, line)));
    p.add(Shape::line(points, Stroke::new(3.0 * SCALE, fill)));
    arrow(p, tip, vec2(-end.sin(), end.cos()) * if clockwise { SCALE } else { -SCALE }, hover, t);
}

/// The picture of the axes to choose them by.
pub fn axes_figure(p: &Painter, rect: Rect) {
    let a = Camera::new().axes();
    let pose = ViewAxes { right: a.right, up: a.up, back: a.back };
    let axes = view_compass::AXES.map(|(name, direction)| {
        let ([x, y], depth) = pose.pose(direction);
        ui_kit::NavigatorAxis { name, direction, screen: vec2(x as f32, y as f32), depth }
    });
    ui_kit::paint_navigation_axes(p, rect, &axes);
}

/// The same of the cube with its arrows.
pub fn solid_figure(p: &Painter, rect: Rect) {
    if !(rect.is_positive() && rect.is_finite()) {
        return;
    }
    let (p, t, axes, cube) = (p.with_clip_rect(rect.intersect(p.clip_rect())), Tokens::get(), Camera::new().axes(), Body::cube());
    let (c, size) = (rect.center(), rect.height() * 0.3);
    let on_screen = |v: V3| c + vec2(dot(v, axes.right) as f32, -dot(v, axes.up) as f32) * size;
    for side in cube.sides.iter().filter(|s| dot(**s, axes.back) > 0.0) {
        let shade = 0.66 + 0.34 * dot(*side, axes.back) as f32;
        let k = side.iter().position(|v| *v != 0.0).unwrap_or(0);
        let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(a, b)| {
            let mut v = *side;
            (v[(k + 1) % 3], v[(k + 2) % 3]) = (a, b);
            on_screen(v.map(|v| v / 3f64.sqrt()))
        });
        let [r, g, b, _] = t.navigator_face.to_array().map(|v| (f32::from(v) * shade) as u8);
        p.add(Shape::convex_polygon(corners.to_vec(), Color32::from_rgb(r, g, b), Stroke::new(1.0, t.navigator_border)));
    }
    names(&p, &cube, &axes, &t, size / 3f32.sqrt(), on_screen);
    for way in [vec2(-1.0, 0.0), vec2(1.0, 0.0), vec2(0.0, -1.0), vec2(0.0, 1.0)] {
        arrow(&p, c + way * (size * 1.22), -way * SCALE, false, &t);
    }
}

#[cfg(test)]
mod tests {
    use egui::{Event, Modifiers, PointerButton, RawInput};

    use super::*;
    use crate::body::tests::Ball;

    const CENTRE: Pos2 = pos2(200.0, 200.0);

    fn context() -> egui::Context {
        crate::look::install();
        let ctx = egui::Context::default();
        crate::look::fonts(&ctx);
        ctx
    }

    fn run(ctx: &egui::Context, n: &mut Navigator, set: &Settings, events: Vec<Event>, modifiers: Modifiers) -> Option<Act> {
        let mut act = None;
        let events = [vec![Event::ModifiersChanged(modifiers)], events].concat();
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))), events, focused: true, ..Default::default() };
        let axes = Camera { yaw: 0.0, pitch: 0.0, ..Camera::new() }.axes();
        let _ = ctx.run_ui(input, |ui| act = n.show(ui, set, axes, CENTRE, true));
        act
    }

    /// What a click at a place does, seen from the front.
    fn click(set: &Settings, at: Vec2, modifiers: Modifiers) -> Option<Act> {
        let (ctx, mut n, at) = (context(), Navigator::default(), CENTRE + at);
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers };
        for events in [vec![Event::PointerMoved(at)], vec![], vec![button(true)]] {
            assert_eq!(run(&ctx, &mut n, set, events, modifiers), None);
        }
        run(&ctx, &mut n, set, vec![button(false)], modifiers)
    }

    #[test]
    fn the_cube_and_its_arrows_do_what_they_say() {
        let set = Settings { solid: true, ..Default::default() };
        let none = Modifiers::NONE;
        assert_eq!(click(&set, vec2(3.0, 3.0), none), Some(Act::Side([0.0, -1.0, 0.0])));
        let far = 74.0 * SCALE;
        assert_eq!(click(&set, vec2(far, 0.0), none), Some(Act::Turn([0.0, QUARTER, 0.0])));
        assert_eq!(click(&set, vec2(-far, 0.0), none), Some(Act::Turn([0.0, -QUARTER, 0.0])));
        // Up shows more of what is above: the view turns about the picture's right, backwards.
        assert_eq!(click(&set, vec2(0.0, -far), none), Some(Act::Turn([-QUARTER, 0.0, 0.0])));
        assert_eq!(click(&set, vec2(0.0, far), Modifiers::SHIFT), Some(Act::Turn([QUARTER / 10.0, 0.0, 0.0])));
        assert_eq!(click(&set, vec2(72.0, -42.0) * SCALE, none), Some(Act::Turn([0.0, 0.0, QUARTER])));
        assert_eq!(click(&set, vec2(42.0, -72.0) * SCALE, none), Some(Act::Turn([0.0, 0.0, -QUARTER])));
        assert_eq!(click(&set, vec2(-65.0, -65.0) * SCALE, none), Some(Act::Home));
        assert_eq!(click(&set, vec2(65.0, 65.0) * SCALE, none), Some(Act::Turn([0.0, PI, 0.0])));
        assert_eq!(click(&set, vec2(90.0, 0.0), none), None, "beside it");
        // The other way round, and without them.
        let back = Settings { back_arrows: true, back_rolls: true, ..set.clone() };
        assert_eq!(click(&back, vec2(far, 0.0), none), Some(Act::Turn([0.0, -QUARTER, 0.0])));
        assert_eq!(click(&back, vec2(72.0, -42.0) * SCALE, none), Some(Act::Turn([0.0, 0.0, -QUARTER])));
        let bare = Settings { arrows: false, home: false, turn_around: false, ..set };
        for at in [vec2(far, 0.0), vec2(-65.0, -65.0) * SCALE, vec2(65.0, 65.0) * SCALE] {
            assert_eq!(click(&bare, at, none), None);
        }
    }

    #[test]
    fn the_axes_do_what_they_did() {
        let set = Settings::default();
        let none = Modifiers::NONE;
        assert_eq!(click(&set, vec2(32.0, 0.0), none), Some(Act::Axis([1.0, 0.0, 0.0])));
        assert_eq!(click(&set, vec2(-37.0, -37.0), none), Some(Act::Home));
        assert_eq!(click(&set, vec2(37.0, -37.0), none), Some(Act::Turn([0.0, PI, 0.0])));
        assert_eq!(click(&Settings { turn_around: false, ..set }, vec2(37.0, -37.0), none), None);
    }

    #[test]
    fn a_drag_turns_and_presses_nothing() {
        for solid in [false, true] {
            let (ctx, mut n, set) = (context(), Navigator::default(), Settings { solid, ..Default::default() });
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            let (from, to) = (CENTRE + vec2(10.0, 14.0), CENTRE + vec2(40.0, 34.0));
            run(&ctx, &mut n, &set, vec![Event::PointerMoved(from)], Modifiers::NONE);
            run(&ctx, &mut n, &set, vec![button(from, true)], Modifiers::NONE);
            assert_eq!(run(&ctx, &mut n, &set, vec![Event::PointerMoved(to)], Modifiers::NONE), Some(Act::Drag(30.0, 20.0)), "{solid}");
            assert_eq!(run(&ctx, &mut n, &set, vec![button(to, false)], Modifiers::NONE), None, "{solid}");
        }
    }

    #[test]
    fn stands_in_any_corner() {
        let free = Rect::from_min_max(pos2(300.0, 100.0), pos2(1000.0, 700.0));
        for (corner, _, _) in CORNERS {
            for solid in [false, true] {
                let set = Settings { corner, solid, ..Default::default() };
                let c = set.place(free, 8.0);
                assert!(free.contains_rect(Rect::from_center_size(c, Vec2::splat(2.0 * set.half()))));
                assert!(set.covers(c, c) && !set.covers(c, free.center()));
                assert_eq!((c.x < 650.0, c.y < 400.0), (matches!(corner, Corner::TopLeft | Corner::BottomLeft), matches!(corner, Corner::TopLeft | Corner::TopRight)));
            }
        }
    }

    #[test]
    fn steps_aside_for_what_floats_in_its_corner() {
        let free = Rect::from_min_max(pos2(300.0, 100.0), pos2(1000.0, 700.0));
        for (corner, _, _) in CORNERS {
            for solid in [false, true] {
                let set = Settings { corner, solid, ..Default::default() };
                let own = set.place(free, 8.0);
                let far = Rect::from_center_size(free.center(), vec2(60.0, 60.0));
                assert_eq!(set.clear(free, 8.0, &[far]), own);
                let low = Rect::from_center_size(own, vec2(300.0, 84.0));
                let high = Rect::from_center_size(own, vec2(300.0, 900.0));
                for floating in [vec![low], vec![high], vec![low, high]] {
                    let c = set.clear(free, 8.0, &floating);
                    let whole = Rect::from_center_size(c, vec2(2.0, 2.0) * set.half());
                    assert!(free.contains_rect(whole) && floating.iter().all(|r| !r.intersects(whole)), "{c} {floating:?}");
                }
                assert_eq!(set.clear(free, 8.0, &[free]), own, "there is no room anywhere");
            }
        }
    }

    #[test]
    fn keeps_what_was_set_and_nothing_else() {
        assert_eq!(Settings::default().write(), json!({}));
        let body = Some(Arc::new(Body::of_scan(&Ball::new(1.0)).unwrap()));
        let set = Settings { solid: true, scan: true, corner: Corner::BottomLeft, arrows: false, fit: true, glide: false, speed: 2.0, body, ..Default::default() };
        let mut again = Settings::default();
        again.read(&set.write());
        assert_eq!(again, set);
        assert_eq!((again.time(), Settings::default().time()), (0.0, 0.35));
        // Nonsense changes nothing, and a scan that is not there is the cube.
        let mut same = Settings::default();
        same.read(&json!({ "corner": "middle", "speed": 99, "solid": "yes", "body": "AAAA", "scan": true, "home": 3 }));
        assert_eq!(same, Settings::default());
    }

    #[test]
    fn the_scan_is_drawn_and_its_sides_pressed() {
        let body = Some(Arc::new(Body::of_scan(&Ball::new(1.0)).unwrap()));
        let set = Settings { solid: true, scan: true, body, ..Default::default() };
        let Some(Act::Side(d)) = click(&set, vec2(2.0, 2.0), Modifiers::NONE) else { panic!("no side") };
        assert!(dot(d, [0.0, -1.0, 0.0]) > 0.99, "{d:?}");
    }
}
