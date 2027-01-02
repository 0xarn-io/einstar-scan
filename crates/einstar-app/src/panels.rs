//! The panels beside the 3D view: moved by their header, docked at the sides or left floating,
//! folded, closed and opened again. SolidCraft's own panel system does all of that; this file
//! tells it which panels there are, and keeps how they are arranged.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use egui::{pos2, Rect, Ui};
use serde_json::Value;
use solidcraft_panel_layout::*;
use solidcraft_theme::Tokens;
use solidcraft_ui_kit as ui_kit;
use ui_kit::panel_runtime::*;
use ui_kit::SHELL_GAP;

/// The panels there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Project,
    /// What one sets in Scanning, in Processing and in Inspection.
    Settings,
    Process,
    Measure,
    /// What is being done now in place of these, such as calibrating.
    Task,
    Assistant,
    Pictures,
}

pub const ALL: &[Which] = &[Which::Project, Which::Settings, Which::Process, Which::Measure, Which::Task, Which::Assistant, Which::Pictures];

/// The weight of a floating panel whose height was set by hand. Only at the sides does a weight
/// do anything, and there it begins with 1.
const BY_HAND: f32 = 2.0;

/// The button in the header of the assistant.
const NEW_TALK: &str = "new-chat";

impl Which {
    /// Under this name it is kept, too, so it has to stay the same.
    pub fn id(self) -> &'static str {
        match self {
            Which::Project => "project",
            Which::Settings => "settings",
            Which::Process => "process",
            Which::Measure => "measure",
            Which::Task => "task",
            Which::Pictures => "pictures",
            Which::Assistant => "assistant",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Which::Project => "Project",
            Which::Settings => "Scan settings",
            Which::Process => "Points",
            Which::Measure => "Measure",
            Which::Task => "Task",
            Which::Pictures => "Live pictures",
            Which::Assistant => "Assistant",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Which::Project => "folder",
            Which::Settings => "sliders",
            Which::Process => "points",
            Which::Measure => "measure",
            Which::Task => "target",
            Which::Pictures => "camera",
            Which::Assistant => "assistant",
        }
    }

    /// Where it is in the beginning, in which column there, and how wide that is.
    fn place(self) -> (Zone, &'static str, f32) {
        match self {
            Which::Assistant => (Zone::Right, "assistant", 320.0),
            Which::Pictures => (Zone::Right, "pictures", 300.0),
            _ => (Zone::Left, "project", 250.0),
        }
    }

    /// It takes all the height there is and scrolls by itself.
    fn fills(self) -> bool {
        self == Which::Assistant
    }

    /// The assistant needs room for a whole question, and for the warning under the message box,
    /// every other panel for a row under its header.
    fn least_height(self) -> f32 {
        let t = Tokens::get();
        if self.fills() { 300.0 } else { t.form_header_height + t.control_height }
    }

    fn instance(self) -> InstanceId {
        InstanceId(self.id().into())
    }

    fn kind(self) -> PanelKind {
        PanelKind(format!("einstar.{}", self.id()))
    }

    fn of(instance: &InstanceId) -> Option<Which> {
        ALL.iter().copied().find(|w| w.id() == instance.0)
    }
}

/// How high the content of a panel was at which width of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Extent {
    width: f32,
    height: f32,
}

/// What the panels have to know of each other and of the window.
#[derive(Default)]
struct Shared {
    /// Those that have something to show now.
    offered: Vec<Which>,
    extents: Vec<(Which, Extent)>,
    /// What is being done: the title and the icon of its panel.
    task: Option<[&'static str; 2]>,
    /// The same for the panels of Processing and Inspection, each of which shows two things.
    process: Option<[&'static str; 2]>,
    measure: Option<[&'static str; 2]>,
    /// Whether there is a conversation to put away, and that it is to be.
    talk: bool,
    new_talk: bool,
}

impl Shared {
    fn face(&self, which: Which) -> [&'static str; 2] {
        let own = match which {
            Which::Task => self.task,
            Which::Process => self.process,
            Which::Measure => self.measure,
            _ => None,
        };
        own.unwrap_or([which.title(), which.icon()])
    }
}

pub struct Panels {
    runtime: PanelRuntime,
    host: WorkspacePanelHost,
    shared: Rc<RefCell<Shared>>,
    parts: Parts,
    /// The arrangement that was given to keep, and its revision.
    kept: (u64, Layout),
    /// What went wrong last, so that it is told once.
    told: Option<PanelError>,
    /// The panel that was held when this picture began.
    held: Option<InstanceId>,
    /// Those to open as soon as no other card is in their place.
    later: Vec<Which>,
}

/// What the panel system asks for and these panels do not need: they are drawn by the window,
/// which sends its commands by itself.
#[derive(Default)]
struct Parts {
    native: InAppNativeAdapter,
    models: NoModels,
    commands: NoCommands,
    local: Local,
}

impl Parts {
    fn split(&mut self) -> (&mut InAppNativeAdapter, ContentServices<'_>) {
        (&mut self.native, ContentServices { models: &self.models, commands: &mut self.commands, local: &mut self.local })
    }
}

impl Panels {
    /// `saved` is what [`Panels::changed`] gave once. What makes no sense in it is left out.
    pub fn new(saved: Option<&Value>) -> Panels {
        let begun = saved.and_then(|v| arranged(v).ok()).and_then(|layout| Panels::with(layout).ok());
        begun.or_else(|| beginning().and_then(Panels::with).ok()).expect("the arrangement in the beginning is a good one")
    }

    fn with(layout: Layout) -> PanelResult<Panels> {
        let capabilities = InAppNativeAdapter.capabilities();
        let environment = RuntimeEnvironment {
            workspace: layout.workspace.clone(),
            document: None,
            window: HostId::new("window")?,
            viewport: ViewportId::new("view")?,
            direction: Direction::Ltr,
            motion: Motion::Animated,
        };
        let mut runtime = PanelRuntime::new(LayoutService::new(registry(true)?, layout, capabilities)?, environment)?;
        let shared = Rc::new(RefCell::new(Shared { offered: ALL.to_vec(), ..Default::default() }));
        for which in ALL.iter().copied() {
            let shared = shared.clone();
            let create = Box::new(move |_: &PanelInstance, _: &ContentOwner| Ok(Box::new(Controller { which, shared: shared.clone() }) as Box<dyn PanelController>));
            runtime.register(which.kind(), ControllerBinding { ownership: Ownership::Workspace, create })?;
        }
        let mut options = HostOptions { content_header_height: 0.0, ..Default::default() };
        options.geometry.default_opaque = false;
        options.metrics.footer_height = 0.0;
        // A low floating panel would become one row that has no place for what is in it.
        options.metrics.inline_max_height = 0.0;
        let mut host = WorkspacePanelHost::new(options)?;
        host.set_live_drag(true);
        host.set_float_on_empty_drop(true);
        host.set_wide_grab(true);
        host.set_gap(SHELL_GAP)?;
        let kept = (0, runtime.layout().layout().clone());
        let mut panels = Panels { runtime, host, shared, parts: Parts::default(), kept, told: None, held: None, later: Vec::new() };
        // Those that came with a newer version than the one that kept this.
        for which in ALL.iter().copied().filter(|w| panels.runtime.layout().layout().instance(&w.instance()).is_err()).collect::<Vec<_>>() {
            let destination = Some(panels.beside_others(which)?);
            panels.apply(Mutation::Open { kind: which.kind(), instance: which.instance(), destination })?;
        }
        panels.kept = (panels.revision(), panels.runtime.layout().layout().clone());
        Ok(panels)
    }

    /// Where a new panel begins: under those that are there already, if there are any. The
    /// assistant has a column of its own at the edge of the window.
    fn beside_others(&self, which: Which) -> PanelResult<Destination> {
        let (zone, column, width) = which.place();
        let (new_section, size) = (SectionId::new(format!("panel-{}", which.id()))?, Size { width, height: 320.0 });
        let sections = &self.runtime.layout().layout().sections;
        if which == Which::Assistant
            && let Some(first) = sections.iter().find(|s| s.location.zone() == zone)
        {
            let new_column = Some(ColumnId(format!("panel-column-{column}")));
            return Ok(Destination::Relative { section: first.id.clone(), placement: RelativePlacement::BeforeColumn, new_section, new_column, size });
        }
        Ok(match sections.iter().rfind(|s| s.location.zone() == zone && !s.tabs.contains(&Which::Assistant.instance())) {
            Some(last) => Destination::Relative { section: last.id.clone(), placement: RelativePlacement::Below, new_section, new_column: None, size },
            None => Destination::NewSection { section: new_section, index: sections.len(), location: SectionLocation::Dock { zone }, size },
        })
    }

    fn revision(&self) -> u64 {
        self.runtime.layout().inspect().revision
    }

    fn apply(&mut self, mutation: Mutation) -> PanelResult<()> {
        self.ask(LayoutAction::Apply { expected_revision: Some(self.revision()), mutations: vec![mutation] })
    }

    fn ask(&mut self, action: LayoutAction) -> PanelResult<()> {
        let (native, mut services) = self.parts.split();
        let reply = self.runtime.dispatch(action, native, &mut services)?;
        self.host.note_reply(&reply);
        Ok(())
    }

    fn tell(&mut self, result: PanelResult<()>) {
        if let Err(why) = result
            && self.told.as_ref() != Some(&why)
        {
            eprintln!("The panels: {:?}: {}", why.rule, why.detail);
            self.told = Some(why);
        }
    }

    /// At the start of every picture, before any other window takes the keys.
    pub fn begin(&mut self, ctx: &egui::Context) {
        ui_kit::Container::begin_host_windows(ctx);
        // Esc leaves a panel where it was while it is dragged, and closes its menu.
        if self.host.wants_escape(&self.runtime) && ui_kit::Container::reserve_host_escape(ctx) {
            self.host.request_escape();
        }
    }

    /// What is being done now has its own title and icon. It is unfolded when it begins.
    pub fn set_task(&mut self, face: Option<[&'static str; 2]>) {
        if std::mem::replace(&mut self.shared.borrow_mut().task, face) == face || face.is_none() {
            return;
        }
        self.unfold(Which::Task);
    }

    #[cfg(test)]
    pub fn fold(&mut self, which: Which) {
        let section = self.runtime.layout().layout().containing(&which.instance()).unwrap().id.clone();
        let result = self.apply(Mutation::Collapse { section, collapsed: true });
        self.tell(result);
    }

    #[cfg(test)]
    pub fn is_folded(&self, which: Which) -> bool {
        self.runtime.layout().layout().containing(&which.instance()).unwrap().collapsed
    }

    pub fn unfold(&mut self, which: Which) {
        let layout = self.runtime.layout().layout();
        let folded = layout.containing(&which.instance()).ok().filter(|s| s.collapsed).map(|s| s.id.clone());
        if let Some(section) = folded {
            let result = self.apply(Mutation::Collapse { section, collapsed: false });
            self.tell(result);
        }
    }

    pub fn set_face(&mut self, which: Which, face: [&'static str; 2]) {
        let mut shared = self.shared.borrow_mut();
        match which {
            Which::Process => shared.process = Some(face),
            Which::Measure => shared.measure = Some(face),
            _ => {}
        }
    }

    /// Whether the assistant has a conversation that can be put away.
    pub fn set_talk(&mut self, some: bool) {
        self.shared.borrow_mut().talk = some;
    }

    /// Whether a new conversation was asked for in the header, once.
    pub fn new_talk(&mut self) -> bool {
        std::mem::take(&mut self.shared.borrow_mut().new_talk)
    }

    /// Where a panel is, if it is to be seen.
    pub fn place(&self, which: Which) -> Option<Rect> {
        let frame = self.host.frame()?;
        frame.layout.sections.iter().find(|s| s.instance == which.instance()).map(|s| egui_rect(s.outer))
    }

    /// Moves a bar that lies over the view sideways, off the panels that float there. None when
    /// there is no room for it in `free`.
    pub fn beside(&self, bar: Rect, free: Rect) -> Option<Rect> {
        let in_way: Vec<_> = self.floating().into_iter().filter(|r| r.intersects(bar.with_min_x(free.left()).with_max_x(free.right()))).collect();
        let sides = in_way.iter().flat_map(|r| [r.left() - SHELL_GAP - bar.width(), r.right() + SHELL_GAP]);
        let places = std::iter::once(bar.left()).chain(sides).map(|x| bar.translate(egui::vec2(x - bar.left(), 0.0)));
        let fits = |b: &Rect| *b == bar || b.left() >= free.left() && b.right() <= free.right();
        let places = places.filter(|b| fits(b) && !in_way.iter().any(|r| r.intersects(*b)));
        places.min_by(|a, b| (a.left() - bar.left()).abs().total_cmp(&(b.left() - bar.left()).abs()))
    }

    /// Where those are that float over the view.
    pub fn floating(&self) -> Vec<Rect> {
        let sections = self.host.frame().into_iter().flat_map(|f| &f.layout.sections);
        sections.filter(|s| s.zone == Zone::Floating).map(|s| egui_rect(s.outer)).collect()
    }

    /// How wide the column is that a panel stands in, if it stands at a side.
    pub fn width(&self, which: Which) -> Option<f32> {
        let layout = self.runtime.layout().layout();
        let column = layout.containing(&which.instance()).ok()?.column.as_ref()?;
        layout.column(column).ok().map(|c| c.width)
    }

    pub fn set_width(&mut self, which: Which, width: f32) {
        if self.width(which).is_none_or(|now| now == width) {
            return;
        }
        let column = self.runtime.layout().layout().containing(&which.instance()).ok().and_then(|s| s.column.clone());
        if let Some(column) = column {
            let result = self.apply(Mutation::SetColumnWidth { column, width });
            self.tell(result);
        }
    }

    /// Whether two panels stand in one column.
    pub fn together(&self, one: Which, other: Which) -> bool {
        let layout = self.runtime.layout().layout();
        let column = |which: Which| layout.containing(&which.instance()).ok().and_then(|s| s.column.clone());
        column(one).is_some() && column(one) == column(other)
    }

    /// Finds the places of the panels: inside of `room`, and off what stands in `taken`. Returns
    /// what those at the sides leave of `room`. Only those `offered` are there.
    pub fn prepare(&mut self, ctx: &egui::Context, view: Rect, room: Rect, taken: &[Rect], offered: &[Which]) -> Rect {
        self.shared.borrow_mut().offered = offered.to_vec();
        let taken: Vec<_> = taken.iter().map(|r| r.intersect(view)).filter(|r| r.is_positive()).map(logical_rect).collect();
        // Before the window has its size there may be no room at all.
        let room = Rect::from_min_max(room.min, room.max.max(room.min + egui::Vec2::splat(Tokens::get().space_16)));
        self.host.note_egui_context(ctx, false);
        self.held = self.host.interaction().move_source().cloned();
        let result = self.fit();
        self.tell(result);
        let result = (|| {
            let (_, mut services) = self.parts.split();
            self.runtime.update(&mut services)?;
            // Only now it knows which of them are there.
            for which in offered.iter().copied().filter(|w| self.later.contains(w)).collect::<Vec<_>>() {
                self.set_open(which, true);
                self.unfold(which);
            }
            self.reconcile()?;
            self.host.capture_reservations(&self.runtime, &DirectLayoutStore)?;
            self.host.prepare_in_domain(&self.runtime, logical_rect(view), logical_rect(room), &taken)
        })();
        if result.is_err() {
            let (_, mut services) = self.parts.split();
            let _unused = self.runtime.mount_in_app(&ResolvedLayout::default(), &mut EmptyPanelHost, &mut services);
        }
        self.tell(result);
        let (mut left, mut right) = (room.left(), room.right());
        if let Some(frame) = self.host.frame() {
            for s in &frame.layout.sections {
                let at = egui_rect(s.outer);
                match s.zone {
                    Zone::Left => left = left.max(at.right() + SHELL_GAP),
                    Zone::Right => right = right.min(at.left() - SHELL_GAP),
                    _ => {}
                }
            }
        }
        Rect::from_min_max(pos2(left, room.top()), pos2(right.max(left), room.bottom()))
    }

    /// Takes over what has changed since, such as which panels there are and how high they want
    /// to be.
    fn reconcile(&mut self) -> PanelResult<()> {
        let before = self.revision();
        let environment = self.runtime.environment().clone();
        let (_, mut services) = self.parts.split();
        self.runtime.reconcile_context(environment, &mut services)?;
        if self.revision() != before {
            self.host.invalidate_geometry();
            self.host.reconcile_scope(&self.runtime);
        }
        self.host.capture_metrics(&self.runtime, &self.parts.models)
    }

    /// Whether a panel takes what the pointer does now, rather than the view behind it.
    pub fn under_pointer(&self, ctx: &egui::Context) -> bool {
        // Also where it was pressed when it has left the window since.
        let at = ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()).or(i.pointer.press_origin()));
        let over = at.zip(self.host.frame()).is_some_and(|(at, frame)| frame.layout.consumes_pointer(Point { x: at.x, y: at.y }));
        over || self.host.interaction().is_captured()
    }

    /// Draws the panels; `draw` what is in each.
    pub fn show(&mut self, ui: &mut Ui, draw: &mut dyn FnMut(Which, &mut Ui)) {
        let places = self.host.prepared_geometry();
        let result = (|| {
            self.reconcile()?;
            if self.host.frame().is_none() {
                let Some((view, room, taken)) = places else { return Ok(()) };
                self.host.prepare_in_domain(&self.runtime, view, room, &taken)?;
                ui.ctx().request_repaint();
            }
            let (native, mut services) = self.parts.split();
            let mut content = Content { shared: &self.shared, draw };
            self.host.show_deferred_with_content(ui, &mut self.runtime, native, &mut services, &mut content)
        })();
        self.tell(result);
    }

    /// Does what was asked of the panels. After everything else is drawn, as what lies over a
    /// panel takes the press.
    pub fn finish(&mut self, ui: &mut Ui) {
        if !self.host.has_pending() {
            return;
        }
        let before = self.revision();
        let layout = self.runtime.layout().layout().clone();
        let places: Vec<_> = self.host.frame().iter().flat_map(|f| &f.layout.sections).map(|s| (s.instance.clone(), egui_rect(s.outer))).collect();
        let pointer = ui.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
        let result = self.reconcile().and_then(|()| {
            let (native, mut services) = self.parts.split();
            self.host.finish(ui, &mut self.runtime, native, &mut services, &mut DirectLayoutStore)
        });
        self.tell(result);
        let result = self.settle(&layout, &places, pointer);
        self.tell(result);
        if self.revision() != before {
            ui.ctx().request_repaint();
        }
    }

    /// A floating panel is as high as what is in it, as at the sides, until that is set by hand.
    fn fit(&mut self) -> PanelResult<()> {
        if self.host.interaction().is_captured() || self.host.has_pending() {
            return Ok(());
        }
        let mut now = self.runtime.layout().layout().clone();
        let chrome = HostMetrics::default().header_height + inset();
        for section in now.sections.iter_mut().filter(|s| floats(s) && !s.collapsed && s.weight != BY_HAND) {
            let Some(which) = Which::of(&section.active).filter(|w| !w.fills()) else { continue };
            let extent = self.shared.borrow().extents.iter().find(|e| e.0 == which).map(|e| e.1);
            let Some(extent) = extent.filter(|e| (e.width - section.size.width).abs() < 0.5) else { continue };
            section.size.height = (chrome + extent.height).clamp(which.least_height(), MAX_LOGICAL);
            for instance in now.instances.iter_mut().filter(|i| section.tabs.contains(&i.id)) {
                instance.memory.size = section.size;
            }
        }
        self.replace(now)
    }

    fn replace(&mut self, layout: Layout) -> PanelResult<()> {
        if layout == *self.runtime.layout().layout() {
            return Ok(());
        }
        self.ask(LayoutAction::Replace { expected_revision: Some(self.revision()), layout })
    }

    /// A panel that was moved floats as high as it stood, and beside others at a side all are as
    /// high as what is in them again. By itself the layout gives it a fixed height and share.
    /// `places` is where the panels stood.
    fn settle(&mut self, before: &Layout, places: &[(InstanceId, Rect)], pointer: Option<egui::Pos2>) -> PanelResult<()> {
        let mut now = self.runtime.layout().layout().clone();
        let old = |section: &Section| before.containing(&section.active).ok();
        let stood = |id: &InstanceId| places.iter().find(|p| p.0 == *id).map(|p| p.1);
        // Let go over its own header, it was not to go anywhere.
        if let Some(held) = self.held.take()
            && now.containing(&held).is_ok_and(floats)
            && before.containing(&held).is_ok_and(|o| !floats(o))
            && let (Some(stood), Some(pointer)) = (stood(&held), pointer)
            && stood.with_max_y(stood.top() + HostMetrics::default().header_height).expand(SHELL_GAP).contains(pointer)
        {
            return self.replace(before.clone());
        }
        let joined: BTreeSet<_> = now.sections.iter().filter(|s| old(s).is_none_or(|o| o.column != s.column)).filter_map(|s| s.column.clone()).collect();
        for section in &mut now.sections {
            if section.column.as_ref().is_some_and(|c| joined.contains(c)) {
                section.weight = 1.0;
            }
            if floats(section) {
                let by_hand = old(section).is_some_and(|o| floats(o) && (o.weight == BY_HAND || o.size.height != section.size.height));
                section.weight = if by_hand { BY_HAND } else { 1.0 };
                if old(section).is_some_and(|o| !floats(o) && !o.collapsed)
                    && let Some(stood) = stood(&section.active)
                {
                    section.size.height = stood.height();
                }
            }
            for instance in now.instances.iter_mut().filter(|i| section.tabs.contains(&i.id)) {
                (instance.memory.weight, instance.memory.size) = (section.weight, section.size);
            }
        }
        self.replace(now)
    }

    pub fn is_open(&self, which: Which) -> bool {
        self.later.contains(&which) || self.runtime.layout().layout().instance(&which.instance()).is_ok_and(|i| i.requested_open)
    }

    /// Where it was before, if it had been closed.
    pub fn set_open(&mut self, which: Which, open: bool) {
        self.later.retain(|w| *w != which);
        if open && !self.is_open(which) && !self.shared.borrow().offered.contains(&which) {
            self.later.push(which);
        } else if open != self.is_open(which) {
            let (kind, instance) = (which.kind(), which.instance());
            let result = self.apply(if open { Mutation::Open { kind, instance, destination: None } } else { Mutation::Close { instance } });
            self.tell(result);
        }
    }

    /// All panels as in the beginning.
    pub fn reset(&mut self) {
        let revision = self.revision();
        let result = beginning().and_then(|layout| self.ask(LayoutAction::Replace { expected_revision: Some(revision), layout }));
        self.tell(result);
    }

    /// The arrangement to keep, if it is another one than before.
    pub fn changed(&mut self) -> Option<Value> {
        let (revision, service) = (self.revision(), self.runtime.layout());
        if self.kept.0 == revision {
            return None;
        }
        self.kept.0 = revision;
        // The revision also changes with which panels there are to see.
        if self.kept.1 == *service.layout() {
            return None;
        }
        self.kept.1 = service.layout().clone();
        let bytes = encode(&LayoutEnvelope::new(service.layout().clone()), service.registry());
        bytes.ok().and_then(|b| serde_json::from_slice(&b).ok())
    }
}

fn floats(section: &Section) -> bool {
    matches!(section.location, SectionLocation::Floating { .. })
}

/// What a panel takes above and below its content, besides the header.
fn inset() -> f32 {
    Tokens::get().space_2 * 2.0
}

/// The arrangement in what was kept.
fn arranged(saved: &Value) -> PanelResult<Layout> {
    let bytes = serde_json::to_vec(saved).map_err(|e| error(Rule::Schema, e.to_string()))?;
    // 0.6.3 had the assistant under the pictures, which is not allowed any more.
    let mut layout = decode(&bytes, &registry(false)?, &beginning()?)?.envelope.layout;
    if validate(&layout, &registry(true)?).is_err() {
        assistant_to_the_edge(&mut layout);
    }
    Ok(layout)
}

/// Gives the assistant the first column at its side, and one of its own if it shares one.
fn assistant_to_the_edge(layout: &mut Layout) {
    let id = Which::Assistant.instance();
    let Some(at) = layout.sections.iter().position(|s| s.tabs.contains(&id)) else { return };
    let mut section = layout.sections.remove(at);
    let Some(old) = layout.columns.iter().position(|c| Some(&c.id) == section.column.as_ref()) else {
        layout.sections.insert(at, section);
        return;
    };
    let column = if layout.sections.iter().any(|s| s.column == section.column) {
        let (_, name, width) = Which::Assistant.place();
        Column { id: ColumnId(format!("panel-column-{name}")), zone: layout.columns[old].zone, width }
    } else {
        layout.columns.remove(old)
    };
    (section.column, section.size.width) = (Some(column.id.clone()), column.width);
    for instance in layout.instances.iter_mut().filter(|i| section.tabs.contains(&i.id)) {
        let memory = &mut instance.memory;
        (memory.section_index, memory.column_index, memory.size) = (0, 0, section.size);
        (memory.column, memory.column_width) = (section.column.clone(), Some(column.width));
    }
    layout.columns.insert(0, column);
    layout.sections.insert(0, section);
}

/// `pinned`: the assistant is always the outermost at its side, as in SolidCraft.
fn registry(pinned: bool) -> PanelResult<PanelRegistry> {
    let mut registry = PanelRegistry::default();
    for which in ALL.iter().copied() {
        let (default_zone, _, width) = which.place();
        registry.register(PanelSpec {
            kind: which.kind(),
            title_key: format!("einstar.panel.{}", which.id()),
            icon: which.icon().into(),
            allowed_zones: BTreeSet::from([Zone::Left, Zone::Right, Zone::Floating]),
            default_zone,
            min_size: Size { width: 240.0, height: which.least_height() },
            default_size: Size { width, height: 320.0 },
            max_size: Size { width: MAX_LOGICAL, height: MAX_LOGICAL },
            edge_rule: if pinned && which == Which::Assistant { EdgeRule::PinOuter } else { EdgeRule::None },
            surface: PanelSurface::Translucent,
            features: PanelFeatures { popout: false, hot_closable: true, ..Default::default() },
            side_height_policy: if which.fills() { SideHeightPolicy::Fill } else { SideHeightPolicy::Content },
            fixed_bottom_height: None,
            bottom_always_open: false,
            header_actions: match which {
                Which::Assistant => vec![HeaderActionSpec { id: ControlId(NEW_TALK.into()), label_key: "einstar.panel.new_talk".into(), icon: "fresh".into() }],
                _ => Vec::new(),
            },
            text_heavy: which.fills(),
        })?;
    }
    Ok(registry)
}

/// The arrangement in the beginning.
fn beginning() -> PanelResult<Layout> {
    let registry = registry(true)?;
    let mut layout = Layout::empty(WorkspaceId::new("scan")?);
    for which in ALL.iter().copied() {
        let (zone, column, width) = which.place();
        let id = which.instance();
        let size = Size { width, height: registry.get(&which.kind())?.default_size.height };
        let section = SectionId::new(format!("panel-{}", which.id()))?;
        let column = ColumnId(format!("panel-column-{column}"));
        if !layout.columns.iter().any(|c| c.id == column) {
            layout.columns.push(Column { id: column.clone(), zone, width });
        }
        let location = SectionLocation::Dock { zone };
        let memory = PlacementMemory {
            section: section.clone(),
            location: location.clone(),
            section_index: layout.sections.len(),
            tab_index: 0,
            size,
            collapsed: false,
            column: Some(column.clone()),
            column_index: layout.columns.iter().filter(|c| c.zone == zone).position(|c| c.id == column).unwrap_or(0),
            column_width: Some(width),
            weight: 1.0,
            preferred_extent: None,
            extent_priority: 0,
        };
        layout.sections.push(Section {
            id: section,
            location,
            tabs: vec![id.clone()],
            active: id.clone(),
            size,
            collapsed: false,
            column: Some(column),
            weight: 1.0,
            preferred_extent: None,
            extent_priority: 0,
        });
        layout.instances.push(PanelInstance { id, kind: which.kind(), requested_open: true, memory });
    }
    normalize_column_widths(&mut layout, &registry)?;
    validate(&layout, &registry)?;
    Ok(layout)
}

/// Draws what is in a panel, which only the window can, and measures it.
struct Content<'a> {
    shared: &'a RefCell<Shared>,
    draw: &'a mut dyn FnMut(Which, &mut Ui),
}

impl FramePanelContent for Content<'_> {
    fn render(&mut self, slot: ContentSlot, ui: &mut Ui, context: &PanelContext, _: &mut dyn PanelController, _: &mut ContentServices<'_>) -> PanelResult<()> {
        let Some(which) = Which::of(&context.instance).filter(|_| slot == ContentSlot::Body) else { return Ok(()) };
        let margin = egui::Margin::symmetric(Tokens::get().space_12 as i8, Tokens::get().space_8 as i8);
        if which.fills() {
            egui::Frame::NONE.inner_margin(margin).show(ui, |ui| (self.draw)(which, ui));
            return Ok(());
        }
        let top = ui.cursor().top();
        // Another task begins at its top.
        let salt = self.shared.borrow().task.filter(|_| which == Which::Task);
        // There is more than one sees: the bar is there before the pointer is over the panel.
        ui.spacing_mut().scroll.dormant_handle_opacity = 0.5;
        let shown = egui::ScrollArea::vertical().id_salt(salt).auto_shrink([false, true]).show(ui, |ui| {
            egui::Frame::NONE.inner_margin(margin).show(ui, |ui| (self.draw)(which, ui));
        });
        // While it is dragged it is not where it will be.
        if !context.preview_geometry {
            let height = (shown.inner_rect.top() - top + shown.content_size.y).ceil();
            let extent = Extent { width: context.outer.size.width, height };
            let extents = &mut self.shared.borrow_mut().extents;
            if !extents.contains(&(which, extent)) {
                extents.retain(|e| e.0 != which);
                extents.push((which, extent));
                ui.ctx().request_repaint();
            }
        }
        Ok(())
    }
}

struct Controller {
    which: Which,
    shared: Rc<RefCell<Shared>>,
}

impl PanelController for Controller {
    fn availability(&self, _: &ContentOwner, _: &dyn PanelModels) -> Availability {
        if self.shared.borrow().offered.contains(&self.which) {
            Availability::Available
        } else {
            Availability::Unavailable { reason: "Another card is in its place now".into() }
        }
    }

    fn update(&mut self, _: &ContentOwner, _: &mut ContentServices<'_>) -> PanelResult<()> {
        Ok(())
    }

    fn presentation(&self) -> PanelPresentation {
        let shared = self.shared.borrow();
        let [title, icon] = shared.face(self.which);
        let actions = match self.which {
            Which::Assistant => vec![RuntimeAction {
                id: ControlId(NEW_TALK.into()),
                label: "New conversation".into(),
                enabled: shared.talk,
                disabled_reason: (!shared.talk).then(|| "There is no conversation yet".into()),
                pressed: None,
            }],
            _ => Vec::new(),
        };
        PanelPresentation { title: title.into(), icon: icon.into(), status: None, attention: false, actions, menu_heading: None }
    }

    fn measure(&self, _: &ContentOwner, _: &dyn PanelModels, spec: &PanelSpec) -> PanelResult<Arc<dyn HostContentMetrics>> {
        let extent = self.shared.borrow().extents.iter().find(|e| e.0 == self.which).map(|e| e.1);
        Ok(Arc::new(Metrics { extent, inset: inset(), policy: spec.side_height_policy }))
    }

    fn prepare_lifecycle(&self, _: &LifecycleEvent) -> PanelResult<()> {
        Ok(())
    }

    fn lifecycle(&mut self, _: &LifecycleEvent) {}

    fn render(&mut self, _: ContentSlot, _: &mut Ui, _: &PanelContext, _: &mut ContentServices<'_>) -> PanelResult<()> {
        Err(error(Rule::Lifecycle, "the window draws what is in a panel"))
    }

    fn action(&mut self, _: &ContentOwner, action: &ControlId, _: &mut ContentServices<'_>) -> PanelResult<()> {
        self.shared.borrow_mut().new_talk |= action.0 == NEW_TALK;
        Ok(())
    }
}

/// How high a panel wants to be: as high as its content, once that was measured at this width.
#[derive(Debug)]
struct Metrics {
    extent: Option<Extent>,
    inset: f32,
    policy: SideHeightPolicy,
}

impl HostContentMetrics for Metrics {
    fn measure(&self, request: &ContentMeasureRequest) -> PanelResult<SideContentMeasure> {
        let extent = self.extent.filter(|e| (e.width - request.width).abs() < 0.5);
        let needed_height = extent.map_or(MAX_LOGICAL, |e| (request.chrome_height + e.height + self.inset).min(MAX_LOGICAL));
        Ok(SideContentMeasure { request: request.clone(), needed_height, policy: self.policy })
    }

    fn revision(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.extent.map(|e| (e.width.to_bits(), e.height.to_bits())).hash(&mut hash);
        self.inset.to_bits().hash(&mut hash);
        hash.finish()
    }
}

#[derive(Default)]
struct NoModels;

impl PanelModels for NoModels {
    fn read(&self, _: &ContentOwner, _: &str) -> PanelResult<Value> {
        Err(error(Rule::MissingTarget, "the window reads what it needs by itself"))
    }
}

#[derive(Default)]
struct NoCommands;

impl ContentCommandSink for NoCommands {
    fn execute(&mut self, _: &ContentOwner, _: &str, _: Value) -> PanelResult<Value> {
        Err(error(Rule::Capability, "the window sends its commands by itself"))
    }
}

/// Which panel has the keys.
#[derive(Default)]
struct Local {
    keyboard: Option<(LocalScope, InstanceId)>,
}

impl PanelLocalServices for Local {
    fn request(&mut self, scope: &LocalScope, request: LocalRequest) -> PanelResult<()> {
        scope.validate()?;
        request.validate()?;
        match request {
            LocalRequest::KeyboardOwner { instance, .. } => {
                if self.keyboard.as_ref().is_some_and(|(s, owner)| s == scope && *owner != instance) {
                    return Err(error(Rule::Lifecycle, "another panel has the keys"));
                }
                self.keyboard = Some((scope.clone(), instance));
            }
            LocalRequest::ReleaseKeyboard { instance } => self.release(scope, &instance),
            LocalRequest::Overlay { .. } | LocalRequest::ClearOverlays { .. } => {}
            _ => return Err(error(Rule::Capability, "the window does this by itself")),
        }
        Ok(())
    }

    fn release(&mut self, scope: &LocalScope, instance: &InstanceId) {
        if self.keyboard.as_ref().is_some_and(|(s, owner)| s == scope && owner == instance) {
            self.keyboard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::{vec2, Event, Modifiers, PointerButton, Pos2, RawInput};

    use super::*;

    struct Bench {
        ctx: egui::Context,
        panels: Panels,
        size: egui::Vec2,
        time: f64,
        text: String,
        free: Rect,
        offered: &'static [Which],
        /// How high the contents are.
        inside: fn(Which) -> f32,
        /// How often the view behind the panels took a press.
        behind: usize,
        /// The pointer is said to have left after each event, as in a window that is not in front.
        leaves: bool,
    }

    impl Bench {
        fn new(saved: Option<&Value>) -> Bench {
            crate::look::install();
            let ctx = egui::Context::default();
            crate::look::fonts(&ctx);
            let mut bench = Bench { ctx, panels: Panels::new(saved), size: vec2(1200.0, 800.0), time: 0.0, text: String::new(), free: Rect::NOTHING, offered: &[Which::Settings], inside: |_| 200.0, behind: 0, leaves: false };
            bench.rest();
            bench
        }

        fn run(&mut self, mut events: Vec<Event>) {
            if self.leaves && !events.is_empty() {
                events.push(Event::PointerGone);
            }
            self.time += 1.0 / 60.0;
            let whole = Rect::from_min_size(Pos2::ZERO, self.size);
            let input = RawInput { screen_rect: Some(whole), events, time: Some(self.time), focused: true, ..Default::default() };
            let Bench { ctx, panels, text, free, offered, inside, behind, .. } = self;
            let _ = ctx.run_ui(input, |ui| {
                panels.begin(ui.ctx());
                *free = panels.prepare(&ui.ctx().clone(), whole, whole.shrink(SHELL_GAP), &[], offered);
                let view = ui.interact(whole, egui::Id::unique("space"), egui::Sense::click_and_drag());
                if view.contains_pointer() && !panels.under_pointer(ui.ctx()) && ui.input(|i| i.pointer.primary_pressed()) {
                    *behind += 1;
                }
                panels.show(ui, &mut |which, ui| {
                    ui.add(egui::TextEdit::singleline(text).id(egui::Id::unique(("field", which.id()))));
                    ui.allocate_space(vec2(100.0, inside(which)));
                });
                panels.finish(ui);
            });
            assert_eq!(panels.told, None);
        }

        /// Until what moves by itself stands still.
        fn rest(&mut self) {
            for _ in 0..40 {
                self.run(vec![]);
            }
        }

        fn at(&self) -> Option<(Zone, Rect)> {
            self.panels.host.frame().unwrap().layout.sections.first().map(|s| (s.zone, egui_rect(s.outer)))
        }

        fn control(&self, wanted: impl Fn(&HostPointerTarget) -> bool) -> Pos2 {
            let controls = &self.panels.host.frame().unwrap().controls;
            let found = controls.iter().find(|c| matches!(&c.target, HostControlTarget::Pointer(t) if wanted(t)));
            egui_rect(found.expect("the control is there").bounds).center()
        }

        fn press(&mut self, pos: Pos2, pressed: bool) {
            self.run(vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
        }

        fn click(&mut self, pos: Pos2) {
            self.run(vec![Event::PointerMoved(pos)]);
            self.press(pos, true);
            self.press(pos, false);
            self.rest();
        }

        fn drag_to(&mut self, to: Pos2) {
            let from = self.control(|t| matches!(t, HostPointerTarget::Header { .. }));
            self.run(vec![Event::PointerMoved(from)]);
            self.press(from, true);
            for k in 1..=10 {
                self.run(vec![Event::PointerMoved(from + (to - from) * k as f32 / 10.0)]);
            }
            self.press(to, false);
            self.rest();
        }
    }

    #[test]
    fn it_begins_at_the_left_as_high_as_its_content() {
        let mut b = Bench::new(None);
        let (zone, at) = b.at().unwrap();
        assert_eq!((zone, at.min, at.width()), (Zone::Left, pos2(SHELL_GAP, SHELL_GAP), 250.0));
        assert!(at.height() > 200.0 && at.height() < 400.0, "{at}");
        assert_eq!(b.free.left(), at.right() + SHELL_GAP);
        for (place, over) in [(at.center(), true), (pos2(600.0, 400.0), false)] {
            b.run(vec![Event::PointerMoved(place)]);
            assert_eq!(b.panels.under_pointer(&b.ctx), over);
        }
        assert_eq!(b.panels.changed(), None, "nothing to keep yet");
    }

    #[test]
    fn two_stand_under_each_other_and_one_can_be_gone() {
        let mut b = Bench::new(None);
        let alone = b.at().unwrap();
        b.offered = &[Which::Project, Which::Settings];
        b.rest();
        let places: Vec<_> = b.panels.host.frame().unwrap().layout.sections.iter().map(|s| (s.instance.0.clone(), egui_rect(s.outer))).collect();
        assert_eq!(places.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["project", "settings"]);
        assert!(places[0].1.bottom() < places[1].1.top() && places[0].1.x_range() == places[1].1.x_range(), "{places:?}");
        b.offered = &[Which::Settings];
        b.rest();
        assert_eq!(b.at().unwrap(), alone);
    }

    /// A button closes the card that covers its panel, which was closed before that.
    #[test]
    fn one_that_is_covered_opens_when_it_can() {
        let mut b = Bench::new(None);
        b.rest();
        b.panels.set_open(Which::Settings, false);
        b.offered = &[Which::Task];
        b.rest();
        b.panels.set_open(Which::Settings, true);
        assert!(b.panels.is_open(Which::Settings) && b.panels.told.is_none());
        b.offered = &[Which::Settings];
        b.rest();
        let seen = |b: &Bench| b.panels.host.frame().unwrap().layout.sections.iter().any(|s| s.instance == Which::Settings.instance());
        assert!(seen(&b) && b.panels.later.is_empty() && b.panels.told.is_none());
        // Closed again it stays so.
        b.panels.set_open(Which::Settings, false);
        b.rest();
        assert!(!seen(&b) && !b.panels.is_open(Which::Settings));
    }

    #[test]
    fn the_one_with_little_in_it_leaves_its_room_to_the_other() {
        let mut b = Bench::new(None);
        b.offered = &[Which::Project, Which::Settings];
        b.inside = |which| if which == Which::Project { 60.0 } else { 600.0 };
        b.rest();
        let heights: Vec<_> = b.panels.host.frame().unwrap().layout.sections.iter().map(|s| s.outer.size.height).collect();
        assert!(heights[0] < 160.0 && heights[1] > 600.0, "{heights:?}");
        // With much in both, they share the room.
        b.inside = |_| 900.0;
        b.rest();
        let heights: Vec<_> = b.panels.host.frame().unwrap().layout.sections.iter().map(|s| s.outer.size.height).collect();
        assert!((heights[0] - heights[1]).abs() < 2.0 && heights[0] + heights[1] > 750.0, "{heights:?}");
    }

    /// The border between two follows the pointer from the first step on.
    #[test]
    fn the_border_between_two_does_not_jump() {
        let insides: [fn(Which) -> f32; 3] = [|w| if w == Which::Project { 60.0 } else { 600.0 }, |_| 600.0, |w| if w == Which::Project { 600.0 } else { 60.0 }];
        for inside in insides {
            let mut b = Bench::new(None);
            b.offered = &[Which::Project, Which::Settings];
            b.inside = inside;
            b.rest();
            let heights = |b: &Bench| b.panels.host.frame().unwrap().layout.sections.iter().map(|s| s.outer.size.height).collect::<Vec<_>>();
            let from = b.control(|t| matches!(t, HostPointerTarget::Sash { .. }));
            let before = heights(&b);
            b.run(vec![Event::PointerMoved(from)]);
            b.press(from, true);
            for k in 1..=10 {
                b.run(vec![Event::PointerMoved(from + vec2(0.0, 4.0 * k as f32))]);
            }
            b.press(from + vec2(0.0, 40.0), false);
            b.rest();
            let now = heights(&b);
            assert!((now[0] - before[0] - 40.0).abs() < 0.1 && (before[1] - now[1] - 40.0).abs() < 0.1, "{before:?} {now:?}");
        }
    }

    #[test]
    fn the_view_behind_gets_only_what_is_beside_the_panels() {
        for leaves in [false, true] {
            let mut b = Bench::new(None);
            b.leaves = leaves;
            b.drag_to(pos2(600.0, 300.0));
            // Only a pointer that stays can drag.
            assert_eq!((leaves, b.at().unwrap().0, b.behind), (leaves, if leaves { Zone::Left } else { Zone::Floating }, 0));
            b.click(pos2(600.0, 780.0));
            assert_eq!((leaves, b.behind), (leaves, 1));
        }
    }

    #[test]
    fn the_assistant_has_the_outer_column_for_itself() {
        let mut b = Bench::new(None);
        b.offered = &[Which::Settings, Which::Pictures, Which::Assistant];
        b.inside = |which| if which == Which::Assistant { 0.0 } else { 200.0 };
        b.rest();
        let (pictures, assistant) = (b.panels.place(Which::Pictures).unwrap(), b.panels.place(Which::Assistant).unwrap());
        assert!(pictures.height() < 300.0 && assistant.height() > 750.0 && assistant.top() == pictures.top(), "{pictures} {assistant}");
        assert!(assistant.right() == b.size.x - SHELL_GAP && pictures.right() < assistant.left() && !b.panels.together(Which::Pictures, Which::Assistant));
        // Its width is its own, and is there again when it comes back and after the next start.
        b.panels.set_width(Which::Assistant, 400.0);
        b.offered = &[Which::Settings, Which::Pictures];
        b.rest();
        assert!(b.panels.place(Which::Assistant).is_none() && b.panels.place(Which::Pictures).unwrap().right() == b.size.x - SHELL_GAP);
        b.offered = &[Which::Settings, Which::Pictures, Which::Assistant];
        b.rest();
        assert_eq!((b.panels.place(Which::Assistant).unwrap().width(), b.panels.place(Which::Pictures).unwrap().width()), (400.0, 300.0));
        // Closed by its x and opened again, as the window does it.
        b.panels.set_open(Which::Assistant, false);
        b.panels.set_open(Which::Assistant, true);
        b.rest();
        assert_eq!(b.panels.place(Which::Assistant).unwrap().width(), 400.0);
        let kept = b.panels.changed().unwrap();
        assert_eq!(Panels::new(Some(&kept)).width(Which::Assistant), Some(400.0));
        let new = |b: &Bench| b.control(|t| matches!(t, HostPointerTarget::HeaderAction { .. }));
        let at = new(&b);
        b.click(at);
        assert!(!b.panels.new_talk(), "there is none yet");
        b.panels.set_talk(true);
        b.rest();
        let at = new(&b);
        b.click(at);
        assert!(b.panels.new_talk() && !b.panels.new_talk());
    }

    /// As 0.6.3 kept it: under the pictures, in their column.
    #[test]
    fn the_assistant_leaves_the_column_of_the_pictures() {
        let mut old = beginning().unwrap();
        let column = ColumnId("panel-column-pictures".into());
        old.columns.retain(|c| c.id.0 != "panel-column-assistant");
        old.columns.iter_mut().find(|c| c.id == column).unwrap().width = 360.0;
        let at = old.sections.iter().position(|s| s.active == Which::Assistant.instance()).unwrap();
        let mut section = old.sections.remove(at);
        section.column = Some(column.clone());
        old.sections.push(section);
        for s in old.sections.iter_mut().filter(|s| s.column.as_ref() == Some(&column)) {
            s.size.width = 360.0;
        }
        for i in old.instances.iter_mut().filter(|i| [Which::Assistant, Which::Pictures].map(Which::instance).contains(&i.id)) {
            (i.memory.column, i.memory.column_width, i.memory.size.width) = (Some(column.clone()), Some(360.0), 360.0);
        }
        // Something else that was moved, to see that it stays so.
        old.sections[0].collapsed = true;
        old.instances[0].memory.collapsed = true;
        let bytes = encode(&LayoutEnvelope::new(old), &registry(false).unwrap()).unwrap();
        let now = Panels::new(Some(&serde_json::from_slice(&bytes).unwrap()));
        assert_eq!((now.width(Which::Assistant), now.width(Which::Pictures)), (Some(320.0), Some(360.0)));
        assert!(now.runtime.layout().layout().sections.iter().any(|s| s.collapsed), "the rest is as it was");
    }

    #[test]
    fn what_is_done_has_its_own_title_and_unfolds() {
        let mut b = Bench::new(None);
        b.offered = &[Which::Project, Which::Task, Which::Pictures];
        b.panels.set_task(Some(["Mesh", "mesh"]));
        b.rest();
        let title = |b: &Bench| b.panels.runtime.instance_presentation(&Which::Task.instance()).unwrap().title;
        let section = |b: &Bench| b.panels.runtime.layout().layout().containing(&Which::Task.instance()).unwrap().clone();
        assert_eq!((title(&b).as_str(), section(&b).collapsed), ("Mesh", false));
        let id = section(&b).id;
        b.panels.apply(Mutation::Collapse { section: id, collapsed: true }).unwrap();
        b.panels.set_task(Some(["Mesh", "mesh"]));
        b.rest();
        assert!(section(&b).collapsed, "the same one stays folded");
        b.panels.set_task(Some(["Calibration", "target"]));
        b.rest();
        assert_eq!((title(&b).as_str(), section(&b).collapsed), ("Calibration", false));
        // The pictures are at the other side.
        assert!(b.free.left() > 250.0 && b.free.right() < b.size.x - 270.0, "{}", b.free);
    }

    #[test]
    fn it_floats_where_it_is_dropped_and_docks_at_the_other_side() {
        let mut b = Bench::new(None);
        b.drag_to(pos2(600.0, 300.0));
        let (zone, at) = b.at().unwrap();
        assert_eq!(zone, Zone::Floating);
        assert!(at.contains(pos2(600.0, 300.0)), "{at}");
        assert_eq!(b.free.width(), b.size.x - 2.0 * SHELL_GAP, "all of the view is free beside it");
        // As it was after the next start, too.
        let kept = b.panels.changed().unwrap();
        assert_eq!(b.panels.changed(), None);
        assert_eq!(Bench::new(Some(&kept)).at().unwrap(), (zone, at));
        // A smaller window takes it along.
        b.size = vec2(700.0, 420.0);
        b.rest();
        let (zone, at) = b.at().unwrap();
        assert!(zone == Zone::Floating && Rect::from_min_size(Pos2::ZERO, b.size).contains_rect(at), "{at}");
        b.size = vec2(1200.0, 800.0);
        b.rest();
        b.drag_to(pos2(1196.0, 300.0));
        let (zone, at) = b.at().unwrap();
        assert_eq!((zone, at.right()), (Zone::Right, b.size.x - SHELL_GAP));
        assert_eq!(b.free.right(), at.left() - SHELL_GAP);
        b.panels.reset();
        b.rest();
        assert_eq!(b.at().unwrap().0, Zone::Left);
    }

    #[test]
    fn a_low_one_that_floats_has_a_header_and_a_body() {
        let mut b = Bench::new(None);
        b.inside = |_| 5.0;
        b.rest();
        let docked = b.at().unwrap().1;
        assert!(docked.height() < 88.0, "{docked}");
        // Let go where it stood, it stays there.
        b.drag_to(docked.left_top() + vec2(90.0, 20.0));
        assert_eq!(b.at().unwrap(), (Zone::Left, docked));
        b.drag_to(pos2(600.0, 300.0));
        let (zone, at) = b.at().unwrap();
        assert!(zone == Zone::Floating && (at.height() - docked.height()).abs() < 1.0, "{at} {docked}");
        let section = |b: &Bench| b.panels.host.frame().unwrap().layout.sections[0].clone();
        assert!(section(&b).header.size.height < 40.0 && section(&b).body.is_some_and(|r| r.size.height > 30.0), "{:?}", section(&b));
        // A bar that lies there makes room for it, if there is any.
        let bar = Rect::from_center_size(at.center(), vec2(200.0, 30.0));
        let aside = b.panels.beside(bar, b.free).unwrap();
        assert!(!aside.intersects(at) && b.free.contains_rect(aside) && aside.y_range() == bar.y_range(), "{aside}");
        assert_eq!((b.panels.beside(bar, at), b.panels.beside(aside, b.free)), (None, Some(aside)));
        // It grows with what is in it, also after the next start.
        b.inside = |_| 300.0;
        b.rest();
        let high = b.at().unwrap().1.height();
        assert!(high > 330.0 && high < 400.0, "{high}");
        let mut next = Bench::new(Some(&b.panels.changed().unwrap()));
        next.inside = |_| 5.0;
        next.rest();
        assert!((next.at().unwrap().1.height() - docked.height()).abs() < 1.0);
        // Until its height is set by hand: then that stays, also where it is moved to.
        let corner = b.at().unwrap().1.right_bottom() - vec2(3.0, 3.0);
        b.run(vec![Event::PointerMoved(corner)]);
        b.press(corner, true);
        (1..=10).for_each(|k| b.run(vec![Event::PointerMoved(corner - vec2(0.0, 10.0 * k as f32))]));
        b.press(corner - vec2(0.0, 100.0), false);
        b.rest();
        let low = b.at().unwrap().1.height();
        assert!((high - low - 100.0).abs() < 4.0, "{high} {low}");
        b.drag_to(pos2(500.0, 200.0));
        b.inside = |_| 500.0;
        b.rest();
        assert!((b.at().unwrap().1.height() - low).abs() < 1.0, "{}", b.at().unwrap().1);
        let next = Bench::new(Some(&b.panels.changed().unwrap()));
        assert!((next.at().unwrap().1.height() - low).abs() < 1.0);
    }

    /// As it was kept by 0.6.3, where such a panel was a single row without what is in it.
    #[test]
    fn a_floating_row_that_was_kept_becomes_a_panel() {
        let mut old = beginning().unwrap();
        let section = old.sections.iter_mut().find(|s| s.active == Which::Pictures.instance()).unwrap();
        section.location = SectionLocation::Floating { origin: Point { x: 800.0, y: 100.0 } };
        (section.column, section.weight, section.size.height) = (None, 84.0, 84.0);
        let (section, instance) = (section.clone(), old.instances.iter_mut().find(|i| i.id == Which::Pictures.instance()).unwrap());
        let memory = &mut instance.memory;
        (memory.location, memory.size, memory.weight) = (section.location, section.size, 84.0);
        // A floating panel remembers no column, nor which one it was.
        (memory.column, memory.column_width, memory.column_index) = (None, None, 0);
        let kept = encode(&LayoutEnvelope::new(old), &registry(false).unwrap()).unwrap();
        let mut b = Bench::new(Some(&serde_json::from_slice(&kept).unwrap()));
        b.offered = &[Which::Pictures];
        for (inside, least) in [(5.0, 70.0), (400.0, 430.0)] {
            b.inside = if inside < 100.0 { |_| 5.0 } else { |_| 400.0 };
            b.rest();
            let section = b.panels.host.frame().unwrap().layout.sections[0].clone();
            assert_eq!(section.zone, Zone::Floating);
            assert!(section.outer.size.height > least && section.header.size.height < 40.0 && section.body.is_some(), "{section:?}");
        }
    }

    #[test]
    fn it_folds_closes_and_comes_back() {
        let mut b = Bench::new(None);
        let before = b.at().unwrap();
        let fold = b.control(|t| matches!(t, HostPointerTarget::Collapse { .. }));
        b.click(fold);
        assert!(b.at().unwrap().1.height() < 60.0);
        let fold = b.control(|t| matches!(t, HostPointerTarget::Collapse { .. }));
        b.click(fold);
        assert_eq!(b.at().unwrap(), before);
        let close = b.control(|t| matches!(t, HostPointerTarget::Close { .. }));
        b.click(close);
        assert!(!b.panels.is_open(Which::Settings) && b.at().is_none());
        assert_eq!(b.free.width(), b.size.x - 2.0 * SHELL_GAP);
        let kept = b.panels.changed().unwrap();
        assert!(!Bench::new(Some(&kept)).panels.is_open(Which::Settings));
        b.panels.set_open(Which::Settings, true);
        b.rest();
        assert_eq!(b.at().unwrap(), before);
    }

    #[test]
    fn what_is_typed_in_it_arrives() {
        let mut b = Bench::new(None);
        let field = b.at().unwrap().1.center_top() + vec2(0.0, 50.0);
        b.click(field);
        b.run(vec![Event::Text("a".into())]);
        b.rest();
        b.run(vec![Event::Text("b".into())]);
        assert_eq!(b.text, "ab");
    }

    #[test]
    fn nonsense_and_panels_unknown_then_do_no_harm() {
        for saved in [serde_json::json!(7), serde_json::json!({ "layout": [] }), serde_json::json!({})] {
            assert_eq!(Bench::new(Some(&saved)).at().unwrap().0, Zone::Left);
        }
        // Kept by a version that knew of the first two only, and of none of them.
        let mut old = beginning().unwrap();
        for which in &ALL[2..] {
            old.instances.retain(|i| i.id != which.instance());
            old.sections.retain(|s| s.active != which.instance());
        }
        old.columns.retain(|c| old.sections.iter().any(|s| s.column.as_ref() == Some(&c.id)));
        let now = Panels::with(old).unwrap();
        let zone = |w: Which| now.runtime.layout().layout().containing(&w.instance()).unwrap().location.zone();
        for which in ALL {
            assert_eq!(zone(*which), which.place().0, "{}", which.id());
        }
        let empty = Panels::with(Layout::empty(WorkspaceId::new("scan").unwrap())).unwrap();
        assert!(ALL.iter().all(|w| empty.is_open(*w)));
    }
}
