//! The 3D view: where it looks from, what is drawn on it and how the pointer moves it. The
//! same behaviour as on the web page, which follows SolidCraft: the wheel zooms to the pointer,
//! dragging turns about the point under it, Home and End show everything.

use std::sync::Arc;

use egui::{Key, PointerButton, Pos2, Rect, Response};

use crate::camera::{add, along_axis, length, place, turn, unit, Camera, Move, Sight, HOME, HOME_LIVE, M4, UPRIGHT, V3, TOP};
use crate::crop::{self, Crop};
use crate::pictures::Depth;
use crate::scene::{both, Colours, Look, Model, Scene, WHOLE};
use crate::status::Ask;
use crate::sketch::{Drawn, Shape, Sketch, Stage, Strokes};
use crate::spacemouse::Push;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Cut,
    Measure,
    /// Lays a shape through the scan where it is pressed.
    Fit,
    /// Marks places on two scans.
    Match,
    /// These choose parts of the mesh: painting, drawing around, and pressing a place.
    Brush,
    Lasso,
    Area,
    Piece,
    /// Lays a strip across a hole between two places.
    Bridge,
    /// Takes the place that is to be the zero point.
    Zero,
}

impl Tool {
    /// Whether it is one of those that choose.
    pub fn chooses(self) -> bool {
        matches!(self, Tool::Brush | Tool::Lasso | Tool::Area | Tool::Piece | Tool::Bridge)
    }
}

struct Grip {
    button: PointerButton,
    from: Pos2,
    last: Pos2,
    /// The point of the scene that was pressed, if there was one.
    touched: Option<V3>,
    /// What the view turns about, or what stays under the pointer.
    point: V3,
    pan: bool,
    /// It was a drag, wherever it ends.
    far: bool,
}

/// Where the model is divided to look inside: across an axis, at so many mm, and which side of that
/// is left out, 1 or −1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slice {
    pub axis: usize,
    pub at: f64,
    pub side: f64,
}

/// What is this close to where the scanner is pointed, in mm, is taken for the object, too: a part of
/// something big that it has only just come to.
const AIM: f64 = 150.0;

pub struct View {
    pub camera: Camera,
    pub colours: Colours,
    pub tool: Option<Tool>,
    /// What is being drawn, and with which shape the next one is.
    sketch: Option<Sketch>,
    /// When its last corner was pressed.
    pressed_at: f64,
    pub shape: Shape,
    /// What the brush went over that cuts, and how far it reaches to each side, in mm.
    pub strokes: Strokes,
    pub radius: f64,
    /// The cut leaves what is inside of the outline, rather than what is outside.
    pub inside: bool,
    /// It takes only what is seen, not what lies behind.
    pub front: bool,
    /// The points measured between.
    pub ends: Vec<V3>,
    /// A place of the model that was pressed with `Match` in hand, until it is taken.
    pub pressed: Option<V3>,
    /// What the brush went over since it was last asked; None is where there was nothing.
    pub painted: Vec<Option<V3>>,
    /// A new stroke began with that.
    pub begins: bool,
    /// Where the brush is while it paints, and what it is held over otherwise.
    painting: Option<Pos2>,
    pub over: Option<V3>,
    /// Ctrl was held when this began: it takes away.
    pub away: bool,
    /// The picture on the screen still shows the model before.
    undrawn: bool,
    /// The model the state tells of is put in full view once it is there, whatever was done to the camera since.
    fresh: bool,
    /// The model has colours that tell its parts apart.
    pub tinted: bool,
    /// The colours of the model tell how thick its walls are.
    pub walls: bool,
    /// Where the scans are that are shown beside the model.
    pub beside: Option<[V3; 2]>,
    /// They are to be read off a scale.
    pub even: bool,
    /// Looks from where the scanner is.
    pub held: bool,
    /// The space is the model's rather than the scanner's.
    pub joining: bool,
    /// Where the scanner is in the model, if known.
    place: Option<M4>,
    /// The last frame could be placed.
    following: bool,
    /// Middle of what is seen, in the scanner's space.
    middle: Option<V3>,
    /// Keep everything in view until the user moves the camera.
    auto: bool,
    moving: Option<Move>,
    grip: Option<Grip>,
    /// The point the wheel zooms to, until the pointer moves.
    anchor: Option<V3>,
    /// While the cap of the 3D mouse is pushed: the point it turns about, or none for the middle of
    /// the view, wherever that goes.
    capped: Option<Option<V3>>,
    depth: Option<Depth>,
    /// The camera of the picture on the screen.
    drawn: Option<Camera>,
    /// When the camera last moved, and how coarse the picture on the screen is.
    moved: f64,
    enough: f64,
    model: Option<Arc<Model>>,
    pub dirty: bool,
    /// The table's grid is drawn.
    pub grid: bool,
    /// The table it stands for is known; else it lies under all of the model.
    pub table: bool,
    /// How long it takes to go to a view that was chosen, in seconds.
    pub glide: f64,
    /// What was not scanned well enough is to be marked on the model.
    pub lacking: bool,
    /// About where the object is, and how far it reaches from there.
    pub object: Option<(V3, f64)>,
    /// Without perspective.
    pub flat: bool,
    /// Half of the model is left out, to look inside.
    pub slice: Option<Slice>,
    /// The box that is being laid round what is to stay.
    pub crop: Option<Crop>,
    /// The box is worked on. Else it waits, unseen, until what is done in between is over.
    pub boxing: bool,
    /// Which way the wheel zooms, 1 or −1.
    pub wheel: f64,
    rect: Rect,
    /// The part of it that no card covers.
    pub free: Rect,
}

impl View {
    pub fn new() -> Self {
        View {
            camera: Camera::new(),
            colours: Colours::Plain,
            tool: None,
            sketch: None,
            pressed_at: f64::NEG_INFINITY,
            shape: Shape::default(),
            strokes: Strokes::default(),
            radius: 5.0,
            inside: false,
            front: false,
            ends: Vec::new(),
            pressed: None,
            painted: Vec::new(),
            begins: false,
            painting: None,
            over: None,
            away: false,
            tinted: false,
            walls: false,
            beside: None,
            even: false,
            undrawn: false,
            fresh: false,
            held: false,
            joining: false,
            place: None,
            following: true,
            middle: None,
            auto: true,
            moving: None,
            grip: None,
            anchor: None,
            capped: None,
            depth: None,
            drawn: None,
            moved: f64::NEG_INFINITY,
            enough: 0.0,
            model: None,
            dirty: true,
            grid: true,
            table: false,
            glide: 0.35,
            lacking: false,
            object: None,
            flat: false,
            slice: None,
            crop: None,
            boxing: false,
            wheel: 1.0,
            rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(1.0, 1.0)),
            free: Rect::from_min_size(Pos2::ZERO, egui::vec2(1.0, 1.0)),
        }
    }

    pub fn depth(&self) -> Option<&Depth> {
        self.depth.as_ref()
    }

    fn aspect(&self) -> f64 {
        f64::from(self.rect.width().max(1.0)) / f64::from(self.rect.height().max(1.0))
    }

    /// Everything there is to see, as a middle and a radius.
    fn floor(&self) -> f64 {
        let low = self.model.as_ref().and_then(|m| m.bounds).map_or(0.0, |[low, _]| low[2]);
        if self.table { 0.0 } else { low.min(0.0) }
    }

    /// The box round all models that are shown.
    pub fn bounds(&self) -> Option<[V3; 2]> {
        let all = [self.model.as_ref().and_then(|m| m.bounds), self.beside.filter(|_| !self.tinted)];
        all.into_iter().flatten().reduce(both).filter(|_| self.joining)
    }

    /// A view of a box without a picture, for trying what lies over it.
    #[cfg(test)]
    pub fn of_a_box() -> Self {
        let mut v = View::new();
        v.rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        (v.free, v.joining, v.beside) = (v.rect, true, Some([[0.0; 3], [100.0, 80.0, 60.0]]));
        v.glide = 0.0;
        v.fit(0.0);
        v
    }

    /// Leaves out the half in front, across an axis; the same axis again shows all of it.
    pub fn look_inside(&mut self, axis: usize) {
        let was = self.slice.take().is_some_and(|s| s.axis == axis);
        if let (false, Some([a, b])) = (was, self.bounds()) {
            let front = self.camera.axes().back[axis] >= 0.0;
            self.slice = Some(Slice { axis, at: (a[axis] + b[axis]) / 2.0, side: if front { 1.0 } else { -1.0 } });
        }
        self.dirty = true;
    }

    /// Divides it just above its lowest place, and leaves out what is below.
    pub fn cut_low(&mut self) {
        self.slice = self.bounds().map(|[a, b]| Slice { axis: 2, at: (a[2] * 10.0 + b[2] - a[2]).round() / 10.0, side: -1.0 });
        self.dirty = true;
    }

    /// Leaves out the other half instead.
    pub fn other_side(&mut self) {
        if let Some(s) = &mut self.slice {
            s.side = -s.side;
        }
        self.dirty = true;
    }

    /// Moves the place where it is divided, but not out of the model.
    pub fn slide(&mut self, mm: f64) {
        if let (Some([a, b]), Some(s)) = (self.bounds(), &mut self.slice) {
            s.at = (s.at + mm).clamp(a[s.axis], b[s.axis]);
            self.dirty = true;
        }
    }

    /// The corners of the model's box where it is divided.
    pub fn divided(&self) -> Option<[V3; 4]> {
        let ([a, b], s) = (self.bounds()?, self.slice?);
        let (u, v) = ((s.axis + 1) % 3, (s.axis + 2) % 3);
        Some([(0, 0), (1, 0), (1, 1), (0, 1)].map(|(i, j)| {
            let mut p = [s.at; 3];
            (p[u], p[v]) = ([a, b][i][u], [a, b][j][v]);
            p
        }))
    }

    /// The half left out now: what lies farther along the first three than the last.
    pub fn open(&self) -> Option<[f64; 4]> {
        self.slice.filter(|_| self.joining).map(|s| {
            let mut open = [0.0, 0.0, 0.0, s.at * s.side];
            open[s.axis] = s.side;
            open
        })
    }

    /// It is left out now, to look inside.
    pub fn left_out(&self, p: V3) -> bool {
        self.joining && self.slice.is_some_and(|s| (p[s.axis] - s.at) * s.side > 0.0)
    }

    fn extent(&self) -> Option<(V3, f64)> {
        if let Some([a, b]) = self.bounds() {
            return Some(([0, 1, 2].map(|k| (a[k] + b[k]) / 2.0), (length(add(b, a, -1.0)) / 2.0).max(20.0)));
        }
        let middle = self.middle?;
        let at = self.place.filter(|_| self.joining).unwrap_or(UPRIGHT);
        Some((place(&at, middle), middle[2] * 0.42))
    }

    /// There is nothing to see but the table's grid: no model, and no picture of the scanner yet.
    pub fn empty(&self) -> bool {
        self.model.is_none() && self.beside.is_none() && self.middle.is_none()
    }

    fn framed(&self, angles: (f64, f64)) -> Camera {
        // About as much of the empty table as an object takes.
        let empty = self.empty().then_some(([0.0; 3], 150.0));
        match self.extent().or(empty) {
            Some((middle, radius)) => {
                // Between the cards there is less room than in the whole picture.
                let size = self.free.size().max(egui::vec2(50.0, 50.0));
                let larger = f64::from((self.rect.height() / size.y).max(1.0));
                let mut camera = Camera { flat: self.flat, ..Camera::framed(angles, middle, radius * larger, f64::from(size.x / size.y)) };
                // In the middle of that room, which is mostly not the middle of the picture.
                let [right, down] = self.aside();
                camera.pan(right, down, middle);
                camera
            }
            None => Camera { yaw: angles.0, pitch: angles.1, ..self.camera },
        }
    }

    /// How far the middle of the room between the cards is from the middle of the picture, to the
    /// right and down, in parts of the picture's height.
    fn aside(&self) -> [f64; 2] {
        if self.free.width() < 50.0 || self.free.height() < 50.0 {
            return [0.0; 2];
        }
        let d = (self.free.center() - self.rect.center()) / self.rect.height().max(1.0);
        [f64::from(d.x), f64::from(d.y)]
    }

    /// A small picture of the model as it is first shown; None if it is not all there yet.
    pub fn portrait(&self, scene: &mut Scene, size: [u32; 2]) -> Option<egui::ColorImage> {
        let [a, b] = self.model.as_ref()?.bounds?;
        let whole = length(add(b, a, -1.0)) / 2.0;
        // Mostly the table is wider than what stands on it.
        let radius = if self.table { (whole * 0.7).max(b[2]) } else { whole }.max(20.0);
        let camera = Camera::framed(HOME, [0, 1, 2].map(|k| (a[k] + b[k]) / 2.0), radius, f64::from(size[0]) / f64::from(size[1]));
        let mut with = |colours| scene.snap(&Look { camera: &camera, colours, size, live: None, marking: false, grid: false, floor: 0.0, used: [0.0, 1000.0], scanner: None, enough: 1.3 });
        // In its own colours, unless one would hardly see it.
        with(Colours::Camera).filter(|p| !dark(p)).or_else(|| with(Colours::Plain))
    }

    /// From where the model is seen, in the words of the program's own pictures of it: turned to
    /// the right of the front and up, in degrees, and how much fits across. Null without one, and
    /// while the view is the scanner's.
    pub fn seen(&self) -> serde_json::Value {
        let c = &self.camera;
        if c.held.is_some() || self.model.as_ref().is_none_or(|m| m.bounds.is_none()) {
            return serde_json::Value::Null;
        }
        let yaw = -c.yaw.to_degrees();
        let across = 2.0 * c.distance * (crate::camera::FOV / 2.0).tan() * self.aspect();
        serde_json::json!({ "yaw": yaw - 360.0 * (yaw / 360.0).round(), "pitch": c.pitch.to_degrees(), "centre": c.target, "width_mm": across.clamp(1.0, 100_000.0) })
    }

    fn start(&self) -> Camera {
        self.framed(if self.joining || self.empty() { HOME } else { HOME_LIVE })
    }

    fn go(&mut self, to: Camera, now: f64, time: f64) {
        self.pass(Move::new(self.camera, to, now, time), time);
    }

    fn pass(&mut self, way: Move, time: f64) {
        if time > 0.0 {
            self.moving = Some(way);
        } else {
            (self.camera, self.moving) = (way.end(), None);
        }
        self.dirty = true;
    }

    pub fn home(&mut self, now: f64) {
        self.hold(false);
        self.auto = true;
        self.go(self.start(), now, self.glide);
    }

    pub fn fit(&mut self, now: f64) {
        self.hold(false);
        self.auto = true;
        self.go(Camera { roll: self.camera.roll, ..self.framed((self.camera.yaw, self.camera.pitch)) }, now, self.glide);
    }

    /// Looks as an agent asked to: at all of the model, or at a spot with so many mm across.
    pub fn look(&mut self, ask: &Ask, now: f64) {
        self.hold(false);
        self.auto = false;
        let angles = (-ask.yaw.to_radians(), ask.pitch.to_radians().clamp(-TOP, TOP));
        let to = match ask.centre {
            Some(spot) => Camera::at_spot(angles, spot, ask.width, self.aspect()),
            None => self.framed(angles),
        };
        self.go(to, now, 0.5);
    }

    /// Something else is drawn from now on: what is being pressed does not count on it, and it is
    /// put in full view.
    pub fn changed(&mut self) {
        self.hold(false);
        self.fresh = true;
        self.drop_press();
    }

    /// The model the state tells of is here.
    pub fn arrived(&mut self, now: f64) {
        if std::mem::take(&mut self.fresh) {
            self.drop_press();
            (self.auto, self.moving) = (true, None);
            if !self.held {
                self.go(self.start(), now, 0.5);
            }
        }
    }

    /// Forgets a press that was meant for another model.
    pub fn drop_press(&mut self) {
        (self.grip, self.pressed) = (None, None);
    }

    /// Looks along an axis, seen from the end that `direction` points to. `fit` shows everything.
    pub fn snap(&mut self, direction: V3, fit: bool, now: f64) {
        self.hold(false);
        let (yaw, pitch) = along_axis(direction);
        let to = if fit { self.framed((yaw, pitch)) } else { self.camera.turned_to(&Camera { yaw, pitch, roll: 0.0, ..self.camera }, self.camera.amid(self.aside())) };
        self.go(to, now, self.glide);
    }

    /// Looks straight at a side.
    pub fn face(&mut self, direction: V3, fit: bool, now: f64) {
        self.leave(now, fit, |from| from.from_side(direction));
    }

    /// Turns the view as a whole about the picture's right, its up and towards the viewer. Presses
    /// that come quickly add up.
    pub fn turn_by(&mut self, turn: V3, fit: bool, now: f64) {
        let aside = self.aside();
        self.leave(now, fit, |from| {
            let mut to = *from;
            match turn {
                // A small step to the side keeps a level view level.
                [0.0, side, 0.0] if from.roll == 0.0 && side.abs() < 1.0 => to.yaw -= side,
                _ => to.turn_in_view(turn, from.amid(aside)),
            }
            to
        });
    }

    /// Goes to a view that is made from the one there is, or the one it is on the way to.
    fn leave(&mut self, now: f64, fit: bool, make: impl Fn(&Camera) -> Camera) {
        let end = self.moving.as_ref().map(|m| (m.end(), m.turns()));
        self.taken(now);
        let to = make(&end.map_or(self.camera, |e| e.0));
        if fit || end.is_some_and(|e| !e.1) {
            // It also goes elsewhere, so there is no point that could stay.
            let to = if fit { Camera { roll: to.roll, ..self.framed((to.yaw, to.pitch)) } } else { to };
            return self.go(to, now, self.glide);
        }
        // About the middle of what there is to see, which stays where it is in the picture.
        let pivot = self.extent().map_or(self.camera.target, |e| e.0);
        let to = self.camera.turned_to(&to, pivot);
        self.pass(Move::round(self.camera, to, pivot, now, self.glide), self.glide);
    }

    /// Turns the view about the middle of what there is to see, by a drag of so many points.
    pub fn turn(&mut self, dx: f64, dy: f64, now: f64) {
        self.taken(now);
        let about = self.extent().map_or(self.camera.target, |e| e.0);
        self.camera.orbit(dx * 0.008, dy * 0.008, about);
        self.dirty = true;
    }

    /// Goes as the cap of a 3D mouse is pushed: as far in a second as SolidCraft's view does.
    pub fn drive(&mut self, push: Option<Push>, scene: &Scene, now: f64) {
        let Some(push) = push else {
            self.capped = None;
            return;
        };
        self.taken(now);
        // It stays the same for as long as the cap is pushed: what comes to the middle meanwhile
        // must not catch the view.
        let about = self.capped.unwrap_or_else(|| {
            let (middle, size) = self.extent().unwrap_or((self.camera.target, f64::INFINITY));
            if push.traced {
                return Some(self.pick(self.free.center(), scene).unwrap_or(middle));
            }
            // The middle of the view, unless that was moved away from all there is.
            (length(add(self.camera.amid(self.aside()), middle, -1.0)) > size).then_some(middle)
        });
        self.capped = Some(about);
        self.push(push, about);
    }

    /// The button is held to draw an outline.
    pub fn drawing(&self) -> bool {
        self.stage() == Some(Stage::Held)
    }

    /// How far the outline is, if there is one.
    pub fn stage(&self) -> Option<Stage> {
        let painted = (!self.strokes.lines.is_empty()).then_some(Stage::Closed);
        self.sketch.as_ref().map(|s| s.stage).or(painted)
    }

    /// The tool in hand paints.
    pub fn brushes(&self) -> bool {
        self.tool == Some(Tool::Brush) || self.cuts_by_brush()
    }

    pub fn cuts_by_brush(&self) -> bool {
        self.tool == Some(Tool::Cut) && self.shape == Shape::Brush
    }

    /// What one draws with. The mesh is not painted with this brush but with its own.
    pub fn shape(&self) -> Shape {
        if self.shape == Shape::Brush && !self.cuts_by_brush() { Shape::default() } else { self.shape }
    }

    /// The outline on the screen, with the pointer as the next corner while some are to come.
    pub fn outline(&self, pointer: Option<Pos2>) -> Option<(Vec<Pos2>, Stage)> {
        let sketch = self.sketch.as_ref()?;
        let mut line = sketch.line(|p| self.on_screen(p));
        line.extend(pointer.filter(|_| sketch.stage == Stage::Open));
        Some((line, sketch.stage))
    }

    pub fn drop_drawn(&mut self) {
        (self.sketch, self.strokes) = (None, Strokes::default());
    }

    /// What was drawn, to be used now.
    pub fn take_drawn(&mut self) -> Option<Drawn> {
        let strokes = std::mem::take(&mut self.strokes);
        if !strokes.lines.is_empty() {
            return Some(Drawn::Strokes(strokes));
        }
        self.sketch.take()?.outline().map(Drawn::Outline)
    }

    /// Nothing more is added. Cutting waits for a yes, so that one can look from other sides
    /// first; choosing can be changed afterwards and does not.
    fn close(&mut self) -> Option<Drawn> {
        if self.tool != Some(Tool::Cut) {
            return self.take_drawn();
        }
        self.sketch.take_if(|s| s.outline().is_none());
        if let Some(s) = &mut self.sketch {
            s.stage = Stage::Closed;
        }
        None
    }

    fn begin(&mut self, at: Pos2, touched: Option<V3>) {
        let through = touched.or(self.extent().map(|e| e.0)).unwrap_or(self.camera.target);
        self.sketch = Some(Sketch::new(self.shape(), self.camera, self.aspect(), through, self.relative(at)));
    }

    /// A press that did not turn the view sets a corner, or closes the outline: on its first
    /// corner, or the second of two presses at one place.
    fn corner(&mut self, at: Pos2, now: f64, touched: Option<V3>) -> Option<Drawn> {
        // Not as egui counts: for it the second press is the third when the corner before was quick.
        let twice = now - std::mem::replace(&mut self.pressed_at, now) < 0.4;
        let Some((line, Stage::Open)) = self.outline(None) else {
            self.begin(at, touched);
            return None;
        };
        let near = |p: Option<&Pos2>| p.is_some_and(|p| p.distance(at) < 8.0);
        if line.len() > 2 && (near(line.first()) || twice && near(line.last())) {
            return self.close();
        }
        // The second press at one place is no corner of its own.
        if !near(line.last()) {
            let (at, camera, aspect) = (self.relative(at), self.camera, self.aspect());
            self.sketch.as_mut()?.corner(&camera, aspect, at);
        }
        None
    }

    fn push(&mut self, push: Push, about: Option<V3>) {
        let aside = self.aside();
        let c = &mut self.camera;
        let [right, near, down] = push.shift.map(|v| v * push.seconds);
        c.pan(right * 0.6, down * 0.6, about.unwrap_or(c.target));
        c.zoom((-near * 1.5).exp(), c.amid(aside));
        let about = about.unwrap_or(c.amid(aside));
        let [tilt, turn, lean] = push.turn.map(|v| v * 2.0 * push.seconds);
        if push.level {
            c.orbit(turn + lean, tilt, about);
            // What it leans from before goes, quickly but not at once.
            let left = c.roll * (-8.0 * push.seconds).exp();
            c.turn_in_view([0.0, 0.0, if left.abs() < 1e-4 { -c.roll } else { left - c.roll }], about);
        } else {
            c.turn_in_view([-tilt, -turn, lean], about);
        }
        self.anchor = None;
        self.dirty = true;
    }

    /// Looks from where the scanner is, or lets go of it.
    pub fn hold(&mut self, now: bool) {
        if now == self.held {
            return;
        }
        self.held = now;
        self.moving = None;
        if now {
            self.pick_up(None);
            self.auto = false;
        } else {
            self.camera.let_go();
        }
        self.dirty = true;
    }

    /// Takes a tool in hand, or puts it away.
    pub fn pick_up(&mut self, tool: Option<Tool>) {
        if tool.is_some() {
            self.hold(false);
        }
        self.tool = tool;
        self.drop_drawn();
        (self.painting, self.over) = (None, None);
        if tool != Some(Tool::Measure) {
            self.ends.clear();
        }
    }

    /// The user moves the camera from now on.
    pub fn taken(&mut self, now: f64) {
        self.hold(false);
        self.auto = false;
        if let Some(m) = self.moving.take() {
            self.camera = m.at(now).0;
        }
    }

    /// The brush is down.
    pub fn paints(&self) -> bool {
        self.painting.is_some()
    }

    /// Another session begins.
    pub fn restart(&mut self) {
        self.middle = None;
        self.depth = None;
        self.dirty = true;
        self.auto |= !self.joining && !self.held;
    }

    /// Another scan: what was measured on the last one means nothing any more.
    pub fn forget(&mut self) {
        self.ends.clear();
        self.pick_up(None);
        (self.slice, self.crop) = (None, None);
        self.place = None;
        self.dirty = true;
    }

    /// Whether the space is the model's; changing over starts with a fresh view.
    pub fn join(&mut self, now: bool) {
        if now == self.joining {
            return;
        }
        self.joining = now;
        self.place = None;
        self.auto = true;
        self.moving = None;
        if !self.held {
            self.camera = self.start();
        }
        self.dirty = true;
    }

    pub fn set_model(&mut self, model: Option<Arc<Model>>, now: f64) {
        // What was drawn on a model that stood another way fits no more.
        if let (Some(a), Some(b)) = (&self.model, &model)
            && a.level.iter().zip(&b.level).any(|(a, b)| (a - b).abs() > 1e-6)
        {
            self.ends.clear();
            self.drop_drawn();
        }
        if self.tool == Some(Tool::Match) {
            self.drop_press();
        }
        self.model = model;
        (self.dirty, self.undrawn) = (true, true);
        // Keeps everything in view while the user leaves the camera alone.
        if self.model.is_some() && self.auto && self.moving.is_none() && !self.held {
            self.go(self.start(), now, 0.5);
        }
    }

    /// Other scans are shown beside the model now, there.
    pub fn show_beside(&mut self, bounds: Option<[V3; 2]>, now: f64) {
        (self.beside, self.dirty) = (bounds, true);
        if bounds.is_some() && self.auto && self.moving.is_none() && !self.held {
            self.go(self.start(), now, 0.5);
        }
    }

    /// Takes over the latest depth picture.
    pub fn show(&mut self, depth: Depth) {
        self.following = depth.geometry.place.is_some();
        if self.following {
            self.place = depth.geometry.place;
        }
        // The view follows the middle of what is seen.
        if let Some(now) = depth.middle {
            let first = self.middle.is_none();
            let before = self.middle.unwrap_or(now);
            let middle = add(before, add(now, before, -1.0), 0.1);
            self.middle = Some(middle);
            if !self.joining && !self.held {
                if first && self.auto {
                    self.camera = self.start();
                } else if self.auto && self.moving.is_none() {
                    self.camera = Camera { roll: self.camera.roll, ..self.framed((self.camera.yaw, self.camera.pitch)) };
                } else if self.grip.is_none() {
                    self.camera.target = add(self.camera.target, turn(&UPRIGHT, add(middle, before, -1.0)), 1.0);
                }
            }
        }
        self.depth = Some(depth);
        self.dirty = true;
    }

    fn relative(&self, p: Pos2) -> [f64; 2] {
        [f64::from((p.x - self.rect.left()) / self.rect.width()) * 2.0 - 1.0, 1.0 - f64::from((p.y - self.rect.top()) / self.rect.height()) * 2.0]
    }

    /// The point of the scene under the pointer.
    /// The model there is now is the one on the screen.
    pub fn shown(&self) -> bool {
        self.model.is_some() && !self.undrawn
    }

    pub fn pick(&self, p: Pos2, scene: &Scene) -> Option<V3> {
        let (camera, size) = (self.drawn.as_ref()?, scene.picture()?.1);
        let at = [f64::from((p.x - self.rect.left()) / self.rect.width()) * f64::from(size[0]), f64::from((p.y - self.rect.top()) / self.rect.height()) * f64::from(size[1])];
        scene.pick(at, camera)
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// What lies under a point of the screen: from where on, and which way, as long as 1.
    pub fn ray(&self, p: Pos2) -> (V3, V3) {
        let (at, away) = (self.relative(p), self.camera.away());
        let [near, far] = [0.5, 1.0].map(|k| self.camera.along(at, away * k, self.aspect()));
        (near, unit(add(far, near, -1.0)))
    }

    /// Where a point of the space is on the screen.
    pub fn on_screen(&self, p: V3) -> Option<Pos2> {
        let m = self.camera.view(self.aspect());
        let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
        let [x, y, _] = place(&m, p).map(|v| v / w);
        (w > 0.0).then(|| self.rect.min + egui::vec2((x as f32 + 1.0) / 2.0 * self.rect.width(), (1.0 - y as f32) / 2.0 * self.rect.height()))
    }

    /// What the pointer and the keys do to the view this time, unless something else lies under
    /// the pointer. Gives an outline once it is drawn.
    pub fn handle(&mut self, response: &Response, rect: Rect, scene: &Scene, covered: bool) -> Option<Drawn> {
        self.react(response, rect, &|v, at| v.pick(at, scene), covered)
    }

    fn react(&mut self, response: &Response, rect: Rect, pick: &dyn Fn(&Self, Pos2) -> Option<V3>, covered: bool) -> Option<Drawn> {
        self.rect = rect;
        let ctx = &response.ctx;
        let now = ctx.input(|i| i.time);
        let mut done = None;
        let (pointer, shift, command, alt) = ctx.input(|i| (i.pointer.clone(), i.modifiers.shift, i.modifiers.command, i.modifiers.alt));
        // Also where it was pressed when it has left the window since.
        let at = pointer.interact_pos().unwrap_or(rect.center());
        let over = response.contains_pointer() && !covered;
        let buttons = [PointerButton::Primary, PointerButton::Secondary, PointerButton::Middle];

        if pointer.delta() != egui::Vec2::ZERO {
            self.anchor = None;
        }
        if over && self.grip.is_none() && !self.drawing() && self.painting.is_none() && let Some(button) = buttons.into_iter().find(|b| pointer.button_pressed(*b)) {
            self.taken(now);
            let at = pointer.press_origin().unwrap_or(at);
            // Turning the view between two corners does not change what the outline is for.
            if self.stage() != Some(Stage::Open) {
                self.away = command;
            }
            // With Alt the left button turns, whatever is in hand.
            let plain = button == PointerButton::Primary && !shift && !alt;
            let draws = matches!(self.tool, Some(Tool::Cut | Tool::Lasso));
            if draws {
                // Enter and Esc are for the outline, not for the button pressed before.
                ctx.memory_mut(|m| if let Some(id) = m.focused() { m.surrender_focus(id) });
            }
            // A place counts only for the model it was pressed on.
            let touch = |v: &Self| pick(v, at).filter(|_| !matches!(v.tool, Some(Tool::Match | Tool::Zero)) || !v.undrawn);
            if draws && plain && !matches!(self.shape(), Shape::Polygon | Shape::Brush) {
                self.begin(at, pick(self, at));
            } else if self.brushes() && plain && let Some(first) = touch(self) {
                // Beside the mesh there is nothing to paint on, and a drag turns the view.
                (self.painting, self.begins) = (Some(at), true);
                self.painted = vec![Some(first)];
            } else {
                let touched = touch(self);
                let point = touched.or(self.extent().map(|e| e.0)).unwrap_or(self.camera.target);
                self.grip = Some(Grip { button, from: at, last: at, touched, point, pan: button == PointerButton::Middle || shift, far: false });
            }
        }
        if self.drawing() {
            let (at, camera, aspect) = (self.relative(at), self.camera, self.aspect());
            if let Some(s) = &mut self.sketch {
                s.follow(&camera, aspect, at);
            }
            if !pointer.primary_down() {
                done = self.close();
            }
        }
        if let Some(from) = self.painting {
            // A fast pointer makes wide steps.
            let steps = (from.distance(at) / 8.0).ceil().min(12.0) as usize;
            for k in 1..=steps {
                let point = pick(self, from + (at - from) * (k as f32 / steps as f32));
                self.painted.push(point);
            }
            self.painting = pointer.primary_down().then_some(at);
        }
        if self.brushes() && self.grip.is_none() {
            if !over {
                self.over = None;
            } else if let Some(last) = self.painted.last() {
                self.over = *last;
            } else if pointer.delta() != egui::Vec2::ZERO {
                self.over = pick(self, at);
            }
        }
        if self.cuts_by_brush() {
            if std::mem::take(&mut self.begins) {
                self.strokes.lift();
            }
            for at in std::mem::take(&mut self.painted) {
                match at {
                    Some(at) => self.strokes.reach(self.radius, at),
                    None => self.strokes.lift(),
                }
            }
        }
        if let Some(mut grip) = self.grip.take() {
            let d = at - grip.last;
            if d != egui::Vec2::ZERO {
                if grip.pan {
                    let high = f64::from(rect.height().max(1.0));
                    self.camera.pan(f64::from(d.x) / high, f64::from(d.y) / high, grip.point);
                } else {
                    self.camera.orbit(f64::from(d.x) * 0.008, f64::from(d.y) * 0.008, grip.point);
                }
                grip.last = at;
                grip.far |= grip.from.distance(at) >= 4.0;
                self.dirty = true;
            }
            if pointer.button_down(grip.button) {
                self.grip = Some(grip);
            } else if matches!(self.tool, Some(Tool::Measure | Tool::Fit | Tool::Match | Tool::Area | Tool::Piece | Tool::Bridge | Tool::Zero)) && !grip.pan && grip.button == PointerButton::Primary && !grip.far && let Some(point) = grip.touched {
                // A press that did not turn the view marks a point.
                if self.tool != Some(Tool::Measure) {
                    self.pressed = Some(point);
                } else {
                    if self.ends.len() == 2 {
                        self.ends.clear();
                    }
                    self.ends.push(point);
                }
            } else if matches!(self.tool, Some(Tool::Cut | Tool::Lasso)) && self.shape() == Shape::Polygon && !grip.pan && !alt && grip.button == PointerButton::Primary && !grip.far {
                done = self.corner(at, now, grip.touched);
            }
        }
        if over {
            // One notch of the wheel is 1; a touchpad gives parts of it.
            let lines: f32 = ctx.input(|i| {
                let step = |e: &egui::Event| match e {
                    egui::Event::MouseWheel { unit, delta, .. } => match unit {
                        egui::MouseWheelUnit::Point => delta.y / 50.0,
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.y,
                    },
                    _ => 0.0,
                };
                i.events.iter().map(step).sum()
            });
            if lines != 0.0 && self.grip.is_none() {
                self.taken(now);
                let anchor = self.anchor.or_else(|| pick(self, at)).unwrap_or_else(|| self.camera.along(self.relative(at), self.camera.away(), self.aspect()));
                self.anchor = Some(anchor);
                self.camera.zoom(1.12f64.powf(-self.wheel * f64::from(lines).clamp(-5.0, 5.0)), anchor);
                self.dirty = true;
            }
            if self.tool.is_none() && response.double_clicked_by(PointerButton::Primary) || response.double_clicked_by(PointerButton::Middle) {
                self.home(now);
            }
        }
        done.or(self.keys(ctx, now))
    }

    fn keys(&mut self, ctx: &egui::Context, now: f64) -> Option<Drawn> {
        // A field being typed in keeps its keys.
        if ctx.egui_wants_keyboard_input() {
            return None;
        }
        // Taken, so that they do nothing else beside.
        let taken = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        if let Some(stage) = self.stage() {
            if taken(Key::Escape) {
                self.drop_drawn();
            } else if stage != Stage::Held && taken(Key::Enter) {
                if stage == Stage::Closed {
                    return self.take_drawn();
                }
                // With too few corners it waits for more.
                if self.sketch.as_ref().is_some_and(|s| s.outline().is_some()) {
                    return self.close();
                }
            } else if stage == Stage::Open && taken(Key::Backspace) {
                self.sketch.take_if(|s| !s.step_back());
            }
        }
        let pressed = |key| ctx.input(|i| i.key_pressed(key));
        if pressed(Key::Home) {
            self.home(now);
        }
        if pressed(Key::End) {
            self.fit(now);
        }
        for (key, yaw, pitch) in [(Key::ArrowLeft, -0.1, 0.0), (Key::ArrowRight, 0.1, 0.0), (Key::ArrowUp, 0.0, 0.1), (Key::ArrowDown, 0.0, -0.1)] {
            if pressed(key) {
                self.taken(now);
                self.camera.orbit(yaw, pitch, self.camera.amid(self.aside()));
                self.dirty = true;
            }
        }
        if pressed(Key::Escape) && self.boxing && self.crop.take().is_some() {
            self.dirty = true;
        }
        if pressed(Key::Escape) && self.tool.is_some_and(|t| t != Tool::Match && !t.chooses()) {
            self.pick_up(None);
        }
        None
    }

    /// What was not scanned well enough is marked now. Not where colours tell something else, nor
    /// while one looks inside and sees the inside of everything.
    pub fn marks_lacking(&self) -> bool {
        self.lacking && self.joining && self.model.is_some() && self.slice.is_none() && !self.even && !self.walls && !self.tinted && matches!(self.colours, Colours::Plain | Colours::Camera)
    }

    /// Moves the camera along and draws if anything changed. Whether there is more to come.
    pub fn draw(&mut self, scene: &mut Scene, size: [u32; 2], now: f64, lights: bool, scan: (bool, [f64; 2])) -> bool {
        let mut more = false;
        if let Some(m) = &self.moving {
            let (camera, arrived) = m.at(now);
            self.camera = camera;
            self.dirty = true;
            more = !arrived;
            if arrived {
                self.moving = None;
            }
        }
        if self.empty() && self.auto && self.moving.is_none() && !self.held {
            let home = self.start();
            self.dirty |= home != self.camera;
            self.camera = home;
        }
        if self.held && self.dirty
            && let Some(d) = &self.depth
            && let Some(at) = if self.joining { self.place } else { Some(UPRIGHT) }
        {
            let g = &d.geometry;
            let sight = Sight { at: &at, joining: self.joining, f: g.f, cx: g.cx, cy: g.cy, size: d.size.map(|v| v as f64), distance: self.middle.map_or(300.0, |m| m[2]) };
            more |= self.camera.follow(&sight);
        }
        // However it was made.
        self.camera.flat = self.flat;
        // Drawn finer once nothing has moved for a moment. While scanning it stays coarser, as
        // the scanning needs the graphics card too.
        if self.drawn.is_some_and(|d| d != self.camera) {
            self.moved = now;
        }
        // Measuring needs the exact points.
        let measuring = matches!(self.tool, Some(Tool::Measure | Tool::Fit | Tool::Match | Tool::Zero));
        let coarse = !measuring && (scan.0 || now - self.moved < 0.2);
        let enough = if measuring { 0.0 } else if coarse { 2.6 } else { 1.3 };
        self.dirty |= enough < self.enough;
        let resized = scene.picture().is_none_or(|(_, now)| now != size);
        if self.dirty || resized {
            let marking = self.joining && self.model.is_some();
            scene.alone = self.tinted || !self.joining;
            scene.cut = self.open().unwrap_or(WHOLE);
            scene.lacking = self.marks_lacking();
            let aim = self.place.as_ref().zip(self.middle).filter(|_| scan.0).map(|(at, m)| (place(at, m), AIM));
            scene.about = [self.object, aim].map(|ball| ball.map_or([0.0; 4], |([x, y, z], reach)| [x, y, z, reach]));
            scene.crop = self.crop.as_ref().filter(|_| self.boxing).map_or(crop::NOTHING, Crop::numbers);
            let live = if self.joining { self.place.filter(|_| self.following) } else { Some(UPRIGHT) };
            scene.draw(&Look {
                camera: &self.camera,
                colours: if self.even || self.walls { Colours::Even } else if self.tinted { Colours::Camera } else { self.colours },
                size,
                live: live.as_ref().filter(|_| !marking || lights),
                marking,
                // In the scanner's own space it is not known where the table is.
                grid: self.grid && (self.joining || self.empty()),
                floor: self.floor(),
                used: scan.1,
                scanner: self.place.as_ref().filter(|_| self.joining && scan.0).map(|p| (p, !self.following)),
                enough,
            });
            self.enough = enough;
            self.drawn = Some(self.camera);
            (self.dirty, self.undrawn) = (more, false);
        }
        // Without a model there is nothing to draw finer.
        more || coarse && !scan.0 && self.model.is_some()
    }

    pub fn distance_between(&self) -> Option<V3> {
        match self.ends[..] {
            [a, b] => Some(add(b, a, -1.0).map(f64::abs)),
            _ => None,
        }
    }
}

/// Whether what stands before the ground of a picture is too dark to be seen in a small one.
fn dark(picture: &egui::ColorImage) -> bool {
    let bright = |c: &egui::Color32| u64::from(c.r().max(c.g()).max(c.b()));
    let (count, sum) = picture.pixels.iter().filter(|c| Some(*c) != picture.pixels.first()).fold((0, 0), |(n, sum), c| (n + 1, sum + bright(c)));
    sum < 75 * count
}

#[cfg(test)]
mod tests {
    use egui::pos2;

    use super::*;

    #[test]
    fn half_of_the_model_is_left_out() {
        let mut v = View::new();
        v.look_inside(0);
        assert!(v.slice.is_none(), "there is nothing yet");
        (v.joining, v.beside) = (true, Some([[0.0; 3], [100.0, 50.0, 20.0]]));
        v.look_inside(2);
        // Seen from above, the upper half goes.
        assert_eq!(v.slice, Some(Slice { axis: 2, at: 10.0, side: 1.0 }));
        assert!(v.left_out([0.0, 0.0, 11.0]) && !v.left_out([0.0, 0.0, 9.0]));
        v.slide(500.0);
        assert!(v.slice.unwrap().at == 20.0 && v.divided().unwrap()[2] == [100.0, 50.0, 20.0]);
        v.other_side();
        assert!(v.left_out([0.0, 0.0, 9.0]) && !v.left_out([0.0, 0.0, 21.0]));
        v.look_inside(1);
        assert_eq!(v.slice.map(|s| (s.axis, s.at)), Some((1, 25.0)));
        v.look_inside(1);
        assert!(v.slice.is_none());
    }

    #[test]
    fn an_empty_space_is_seen_from_home_until_there_is_something() {
        let mut v = View::new();
        let home = v.start();
        assert!(v.empty() && home.target == [0.0; 3] && (home.yaw, home.pitch) == HOME);
        v.middle = Some([0.0, 0.0, 400.0]);
        assert!(!v.empty() && v.start().yaw == HOME_LIVE.0 && v.start().target[1] == 400.0);
        v.restart();
        assert!(v.empty() && v.start() == home);
    }

    #[test]
    fn a_model_is_shown_in_the_middle_of_the_free_room() {
        let mut v = View::new();
        // The ribbon and a card at the left take more than the bar below.
        v.rect = Rect::from_min_size(pos2(0.0, 30.0), egui::vec2(1280.0, 690.0));
        v.free = Rect::from_min_max(pos2(330.0, 160.0), pos2(1268.0, 660.0));
        v.glide = 0.0;
        for (flat, tall) in [(false, 300.0), (true, 300.0), (false, 20.0)] {
            v.flat = flat;
            (v.joining, v.beside) = (true, Some([[-40.0, -40.0, 0.0], [40.0, 40.0, tall]]));
            v.fit(0.0);
            let spot = v.camera.amid(v.aside());
            let (middle, _) = v.extent().unwrap();
            for k in 0..8 {
                let corner = [if k & 1 == 0 { -40.0 } else { 40.0 }, if k & 2 == 0 { -40.0 } else { 40.0 }, if k & 4 == 0 { 0.0 } else { tall }];
                // The ball round it may go over the edge by a little.
                assert!(v.free.expand(16.0).contains(v.on_screen(corner).unwrap()), "{corner:?} of {tall}");
            }
            assert!(length(add(spot, middle, -1.0)) < 1e-6, "{spot:?}");
            assert!((v.on_screen(middle).unwrap() - v.free.center()).length() < 0.1);
            // Turned on, it stays there.
            v.turn_by([0.4, 0.0, 0.0], false, 0.0);
            v.snap([1.0, 0.0, 0.0], false, 0.0);
            assert!((v.on_screen(middle).unwrap() - v.free.center()).length() < 0.1);
        }
    }

    #[test]
    fn the_view_turns_with_an_outline_in_hand() {
        use egui::{Event, Modifiers};
        let (ctx, mut v) = (egui::Context::default(), View::new());
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 400.0));
        let now = std::cell::Cell::new(0.0);
        let frame = |v: &mut View, wait: f64, events: Vec<Event>| {
            now.set(now.get() + wait);
            let mut done = None;
            let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(now.get()), events, ..Default::default() }, |ui| {
                let response = ui.interact(screen, egui::Id::unique("space"), egui::Sense::click_and_drag());
                done = v.react(&response, screen, &|_, _| None, false);
            });
            done
        };
        let button = |at: (f32, f32), button, pressed| Event::PointerButton { pos: at.into(), button, pressed, modifiers: Modifiers::NONE };
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let drag = |v: &mut View, which, from: (f32, f32), to: (f32, f32)| {
            frame(v, 1.0, vec![Event::PointerMoved(from.into())]);
            frame(v, 0.02, vec![button(from, which, true)]);
            frame(v, 0.02, vec![Event::PointerMoved(to.into())]);
            frame(v, 0.02, vec![button(to, which, false)])
        };
        v.pick_up(Some(Tool::Cut));
        // Every other button moves the view, also before anything is drawn.
        for (which, turns) in [(PointerButton::Secondary, true), (PointerButton::Middle, false)] {
            let before = v.camera;
            assert!(drag(&mut v, which, (300.0, 200.0), (360.0, 200.0)).is_none() && v.stage().is_none());
            assert!((v.camera.yaw != before.yaw) == turns && v.camera != before, "{which:?}");
        }
        // A rectangle waits for a yes, and stays what it was while the view turns.
        v.shape = Shape::Rectangle;
        let before = v.camera;
        assert!(drag(&mut v, PointerButton::Primary, (200.0, 100.0), (600.0, 300.0)).is_none());
        assert!(v.camera == before && v.stage() == Some(Stage::Closed));
        let line = v.outline(None).unwrap().0;
        assert!(line.len() == 4 && line[2].distance(pos2(600.0, 300.0)) < 0.01);
        drag(&mut v, PointerButton::Secondary, (300.0, 200.0), (400.0, 200.0));
        assert!(v.camera != before && v.stage() == Some(Stage::Closed) && v.outline(None).unwrap().0[2].distance(line[2]) > 5.0);
        let Some(Drawn::Outline(cut)) = frame(&mut v, 0.1, vec![key(Key::Enter)]) else { panic!() };
        assert!(cut.view == before.view(v.aspect()) && v.stage().is_none() && v.tool == Some(Tool::Cut));
        // Corners by presses; a drag with the same button turns between them.
        v.shape = Shape::Polygon;
        let left = PointerButton::Primary;
        for at in [(200.0, 100.0), (500.0, 100.0)] {
            drag(&mut v, left, at, at);
        }
        let before = v.camera;
        drag(&mut v, left, (300.0, 200.0), (340.0, 200.0));
        assert!(v.camera != before && v.outline(None).unwrap().0.len() == 2);
        drag(&mut v, left, (450.0, 300.0), (450.0, 300.0));
        assert!(v.outline(None).unwrap().0[2].distance(pos2(450.0, 300.0)) < 0.01);
        for _ in 0..2 {
            frame(&mut v, 0.05, vec![button((250.0, 310.0), left, true)]);
            frame(&mut v, 0.05, vec![button((250.0, 310.0), left, false)]);
        }
        assert!(v.stage() == Some(Stage::Closed) && v.outline(None).unwrap().0.len() == 4);
        // Esc drops the outline first, and then the tool.
        frame(&mut v, 0.1, vec![key(Key::Escape)]);
        assert!(v.stage().is_none() && v.tool == Some(Tool::Cut));
        frame(&mut v, 0.1, vec![key(Key::Escape)]);
        assert!(v.tool.is_none());
        // There is nothing under this brush, so it turns the view. What it went over waits, too.
        v.pick_up(Some(Tool::Cut));
        v.shape = Shape::Brush;
        let before = v.camera;
        drag(&mut v, left, (300.0, 200.0), (340.0, 200.0));
        assert!(v.camera != before && v.stage().is_none());
        v.strokes.reach(5.0, [0.0; 3]);
        assert!(v.stage() == Some(Stage::Closed) && matches!(frame(&mut v, 0.1, vec![key(Key::Enter)]), Some(Drawn::Strokes(_))) && v.stage().is_none());
        // What is chosen with it can be changed, so that does not wait.
        v.pick_up(Some(Tool::Lasso));
        v.shape = Shape::Circle;
        assert!(drag(&mut v, left, (400.0, 200.0), (450.0, 200.0)).is_some());
    }

    #[test]
    fn a_tool_and_the_scanner_s_view_exclude_each_other() {
        let mut v = View::new();
        v.pick_up(Some(Tool::Measure));
        v.ends = vec![[0.0; 3], [3.0, -4.0, 0.0]];
        assert_eq!(v.distance_between(), Some([3.0, 4.0, 0.0]));
        v.hold(true);
        assert!(v.tool.is_none() && v.ends.is_empty());
        v.pick_up(Some(Tool::Cut));
        assert!(!v.held);
    }

    #[test]
    fn what_is_seen_goes_the_way_the_cap_is_pushed() {
        let begin = || {
            let mut v = View::new();
            v.rect = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(800.0, 400.0));
            v.camera.target = [0.0; 3];
            v
        };
        let still = Push { shift: [0.0; 3], turn: [0.0; 3], seconds: 0.05, traced: false, level: false };
        let pushed = |push: Push| {
            let mut v = begin();
            v.push(push, Some([0.0; 3]));
            v
        };
        let (near, at) = (begin().camera.axes().back.map(|v| v * 100.0), |v: &View, p| v.on_screen(p).unwrap() - pos2(400.0, 200.0));
        // A whole push for a second goes 0.6 of the height; this one is a twentieth of that.
        let d = at(&pushed(Push { shift: [1.0, 0.0, 1.0], ..still }), [0.0; 3]);
        assert!((d - egui::vec2(12.0, 12.0)).length() < 0.01, "{d:?}");
        assert!(pushed(Push { shift: [0.0, 1.0, 0.0], ..still }).camera.distance < 600.0);
        // What is nearest goes as under a drag: to the right, and down.
        for level in [false, true] {
            let d = at(&pushed(Push { turn: [0.0, 1.0, 0.0], level, ..still }), near);
            assert!(d.x > 5.0 && d.y.abs() < 2.0, "{d:?}");
            let d = at(&pushed(Push { turn: [1.0, 0.0, 0.0], level, ..still }), near);
            assert!(d.y > 5.0 && d.x.abs() < 0.1, "{d:?}");
        }
        // It may lean, until the horizon is kept level; the turning point stays all the while.
        let mut v = pushed(Push { turn: [0.0, 0.0, 1.0], ..still });
        assert!((v.camera.roll.abs() - 0.1).abs() < 1e-9);
        for _ in 0..60 {
            v.push(Push { turn: [0.3, 0.2, 0.0], level: true, ..still }, Some([0.0; 3]));
        }
        assert!(v.camera.roll == 0.0 && at(&v, [0.0; 3]).length() < 0.01, "{}", v.camera.roll);
        // Without a point of its own it turns about the middle, wherever that was moved to.
        let mut v = begin();
        v.push(Push { shift: [1.0, 0.0, 0.0], ..still }, None);
        let middle = v.camera.target;
        v.push(Push { turn: [0.5, 1.0, 0.0], ..still }, None);
        assert!(middle[0] != 0.0 && length(add(v.camera.target, middle, -1.0)) < 1e-9);
        // Pulled back for long, it stays in front of what is seen.
        for _ in 0..200 {
            v.push(Push { shift: [0.0, -1.0, 0.0], ..still }, None);
        }
        assert!(v.camera.distance == 5000.0 && length(add(v.camera.target, middle, -1.0)) < 1e-9, "{}", v.camera.distance);
    }

    #[test]
    fn a_small_step_keeps_the_view_level_and_a_lean_stays_when_all_is_shown() {
        let mut v = View::new();
        v.glide = 0.0;
        v.turn_by([0.0, 0.157, 0.0], false, 0.0);
        assert!(v.camera.roll == 0.0 && (v.camera.yaw - (View::new().camera.yaw - 0.157)).abs() < 1e-9, "{:?}", v.camera);
        v.camera.roll = 0.3;
        v.fit(1.0);
        assert!((v.camera.roll - 0.3).abs() < 1e-9, "{:?}", v.camera);
    }

    #[test]
    fn a_marked_point_is_found_on_the_screen() {
        let mut v = View::new();
        v.rect = Rect::from_min_size(pos2(100.0, 50.0), egui::vec2(800.0, 400.0));
        let p = v.camera.along(v.relative(pos2(300.0, 100.0)), 400.0, v.aspect());
        assert!(v.on_screen(p).unwrap().distance(pos2(300.0, 100.0)) < 0.01);
        assert!(v.on_screen(add(v.camera.eye(), v.camera.axes().back, 10.0)).is_none());
    }

    #[test]
    fn a_dark_picture_is_noticed() {
        let of = |grey: u8| {
            let mut pixels = vec![egui::Color32::from_rgb(46, 52, 64); 100];
            pixels[40..60].fill(egui::Color32::from_gray(grey));
            dark(&egui::ColorImage::new([10, 10], pixels))
        };
        assert!(of(35) && !of(120));
    }
}
