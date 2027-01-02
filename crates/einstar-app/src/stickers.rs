//! Small pictures of the stickers and tags the program can look for, and the list to tick
//! them in. A picture is found faster than a name, and its size next to the others says more
//! than a number.

use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, type_face, BackingTooltipExt as _, StatusTone};

use crate::{themes::readable, Marker};

/// The first tags of the family 36h11, row by row from the top left, the highest bit first; 1 is white.
const PATTERNS: [u64; 7] = [0xd5d628584, 0xd97f18b49, 0xdd280910e, 0xe479e9c98, 0xebcbca822, 0xf31dab3ac, 0x056a5d085];
/// How much wider a sticker is than its white dot.
const RING: f32 = 1.7;
/// About how wide a picture is; a row is filled with them.
const TILE: f32 = 52.0;
const PAPER: f32 = 52.0;
/// So that the widest still leaves white around it; the pictures are the same for all widths.
const POINTS_PER_MM: f32 = 0.88;
const GAP: f32 = 6.0;

/// What a kind looks like: whether it is a tag, and how wide it is in mm.
fn look(id: &str) -> Option<(bool, f32)> {
    let (what, size) = id.split_once('-')?;
    let size = size.parse().ok().filter(|s| *s > 0.0)?;
    match what {
        "dots" => Some((false, size)),
        "tags" => Some((true, size)),
        _ => None,
    }
}

/// The size in words, and what the name adds to it: "Stickers, 6 mm (Shining3D)".
fn caption(name: &str) -> (&str, &str) {
    let size = name.split_once(", ").map_or(name, |n| n.1);
    size.split_once(" (").map_or((size, ""), |(size, more)| (size, more.trim_end_matches(')')))
}

fn sticker(p: &Painter, at: Pos2, dot: f32) {
    p.circle_filled(at, dot * RING / 2.0, Color32::BLACK);
    p.circle_filled(at, dot / 2.0, Color32::WHITE);
}

fn tag(p: &Painter, at: Pos2, side: f32, pattern: u64) {
    // In one mesh: single squares would show thin lines between them.
    let mut mesh = egui::Mesh::default();
    let (corner, step) = (at - Vec2::splat(side / 2.0), side / 8.0);
    mesh.add_colored_rect(Rect::from_min_size(corner, Vec2::splat(side)), Color32::BLACK);
    for k in (0..36).filter(|k| pattern >> (35 - k) & 1 == 1) {
        let cell = corner + vec2((k % 6 + 1) as f32, (k / 6 + 1) as f32) * step;
        mesh.add_colored_rect(Rect::from_min_size(cell, Vec2::splat(step)), Color32::WHITE);
    }
    p.add(egui::Shape::mesh(mesh));
}

fn picture(p: &Painter, at: Pos2, id: &str, points_per_mm: f32, pattern: usize) {
    match look(id) {
        Some((true, size)) => tag(p, at, size * points_per_mm, PATTERNS[pattern % PATTERNS.len()]),
        Some((false, size)) => sticker(p, at, size * points_per_mm),
        None => {}
    }
}

/// One kind to tick: its picture on paper and its size.
fn tile(ui: &mut Ui, kind: &Marker, on: bool, pattern: usize, room: Vec2) -> Response {
    let t = Tokens::get();
    let (rect, response) = ui.allocate_exact_size(room, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, &kind.name));
    let p = ui.painter();
    let paper = Rect::from_min_size(rect.min, vec2(room.x, PAPER));
    // What is not looked for steps back.
    let fill = match (on, response.hovered()) {
        (true, _) => Color32::from_rgb(240, 242, 246),
        (false, true) => Color32::from_rgb(176, 182, 192),
        (false, false) => Color32::from_rgb(142, 149, 161),
    };
    p.rect_filled(paper, t.radius_md, fill);
    picture(p, paper.center(), &kind.id, POINTS_PER_MM, pattern);
    if on {
        p.rect_stroke(paper, t.radius_md, Stroke::new(2.0, readable(t.form_primary, t.dialog_body, 2.5)), StrokeKind::Outside);
        let at = paper.right_top() + vec2(-3.0, 3.0);
        p.circle(at, 8.5, t.form_primary_fill, Stroke::new(1.5, Color32::WHITE));
        p.line(vec![at + vec2(-3.6, 0.2), at + vec2(-1.0, 2.8), at + vec2(3.8, -2.6)], Stroke::new(1.8, readable(Color32::WHITE, t.form_primary_fill, 3.0)));
    }
    if response.has_focus() {
        p.rect_stroke(paper.expand(3.0), t.radius_md, Stroke::new(1.5, t.text), StrokeKind::Outside);
    }
    let (size, more) = caption(&kind.name);
    let font = if on { type_face::semibold(t.font_small) } else { FontId::proportional(t.font_small) };
    p.text(paper.center_bottom() + vec2(0.0, 6.0), Align2::CENTER_TOP, size.replace(" to ", "–"), font, if on { t.text } else { t.text_dim });
    p.text(paper.center_bottom() + vec2(0.0, 21.0), Align2::CENTER_TOP, more, FontId::proportional(t.font_small), t.text_dim);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).backing_on_hover_text(&kind.about)
}

/// What was asked for in the list.
#[derive(Default)]
pub struct Asked {
    /// A kind, and whether to look for it.
    pub tick: Option<(String, bool)>,
    /// A sheet of this kind of tags, this many mm wide.
    pub print: Option<(String, f64)>,
}

/// The list. `sheet` is the kind of tags to print and `first` the number to begin with.
pub fn list(ui: &mut Ui, kinds: &[Marker], ticked: &[String], sheet: &mut Option<usize>, first: &mut u64, saving: bool) -> Asked {
    let mut asked = Asked { tick: tiles(ui, kinds, ticked), print: None };
    ui.add_space(8.0);
    ui_kit::status_line(ui, "If you untick a kind, the scan forgets where it saw them until you refine it.", StatusTone::Dim);
    let tags: Vec<&Marker> = kinds.iter().filter(|k| look(&k.id).is_some_and(|l| l.0)).collect();
    if !tags.is_empty() {
        // The size that is looked for is most likely the one to print.
        let at = sheet.get_or_insert_with(|| tags.iter().position(|k| ticked.contains(&k.id)).unwrap_or(0));
        let sizes: Vec<&str> = tags.iter().map(|k| caption(&k.name).0).collect();
        ui.add_space(8.0);
        ui_kit::section_heading(ui, "Print numbered tags");
        ui_kit::row(ui, "Size", |ui| ui_kit::dropdown(ui, "sheet", at, &sizes));
        ui_kit::row(ui, "First number", |ui| ui_kit::number_field(ui, first, 0..=586, 1.0, "")).backing_on_hover_text("No number may be used twice around an object, so let a second sheet begin where the first one ended");
        ui.add_enabled_ui(!saving, |ui| {
            if ui_kit::button(ui, "Save as PDF…", ui_kit::Button::Normal).clicked()
                && let Some(kind) = tags.get(*at)
                && let Some((_, size)) = look(&kind.id)
            {
                asked.print = Some((kind.id.clone(), f64::from(size)));
            }
        });
    }
    asked
}

/// The tags there are: their id, how large they are in words, and in mm.
pub fn tags(kinds: &[Marker]) -> impl Iterator<Item = (&str, &str, f64)> {
    kinds.iter().filter_map(|k| look(&k.id).filter(|l| l.0).map(|l| (k.id.as_str(), caption(&k.name).0, f64::from(l.1))))
}

/// The kinds to tick. One that was pressed, and whether to look for it.
pub fn tiles(ui: &mut Ui, kinds: &[Marker], ticked: &[String]) -> Option<(String, bool)> {
    let mut tick = None;
    ui_kit::status_line(ui, "Tick only what is really there. Other things that look alike are then left alone. With nothing ticked, the program looks for none.", StatusTone::Dim);
    let tags: Vec<&Marker> = kinds.iter().filter(|k| look(&k.id).is_some_and(|l| l.0)).collect();
    let others: Vec<&Marker> = kinds.iter().filter(|k| !look(&k.id).is_some_and(|l| l.0)).collect();
    for (title, kinds) in [("Stickers", &others), ("Numbered tags", &tags)] {
        if kinds.is_empty() {
            continue;
        }
        ui.add_space(8.0);
        ui_kit::section_heading(ui, title);
        // Room at the edges for the line around a ticked one.
        let room = ui.available_width() - 8.0;
        let columns = ((room + GAP) / (TILE + GAP)).round().max(1.0);
        let width = ((room + GAP) / columns - GAP).floor().max(48.0);
        ui.add_space(4.0);
        for (row, some) in kinds.chunks(columns as usize).enumerate() {
            let height = PAPER + if some.iter().any(|k| !caption(&k.name).1.is_empty()) { 36.0 } else { 21.0 };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                ui.add_space(2.0);
                for (k, kind) in some.iter().enumerate() {
                    let on = ticked.contains(&kind.id);
                    if tile(ui, kind, on, row * columns as usize + k, vec2(width, height)).clicked() {
                        tick = Some((kind.id.clone(), !on));
                    }
                }
            });
        }
    }
    tick
}

/// A button that shows what is looked for; it opens the list.
pub fn chosen(ui: &mut Ui, kinds: &[Marker], ticked: &[String]) -> Response {
    let t = Tokens::get();
    let on: Vec<&Marker> = kinds.iter().filter(|k| ticked.contains(&k.id)).collect();
    let names = if on.is_empty() { "Nothing".to_string() } else { on.iter().map(|k| k.name.as_str()).collect::<Vec<_>>().join("\n") };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), t.control_height), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Look for: {names}")));
    let p = ui.painter().with_clip_rect(rect);
    p.rect(rect, t.control_radius, if response.hovered() { t.hover } else { t.dialog_body }, Stroke::new(1.0, if response.has_focus() { readable(t.form_primary, t.dialog_body, 2.5) } else { t.dialog_border }), StrokeKind::Inside);
    let font = FontId::proportional(t.font_label);
    let mut x = rect.left() + 8.0;
    if on.is_empty() {
        p.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, "Nothing", font.clone(), t.text_dim);
    }
    for (k, kind) in on.iter().enumerate() {
        // The last bit of room says how many more there are.
        if k > 0 && x > rect.right() - if k + 1 == on.len() { 64.0 } else { 90.0 } {
            p.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, format!("+{}", on.len() - k), font.clone(), t.text_dim);
            break;
        }
        let mark = Rect::from_min_size(pos2(x, rect.center().y - 8.0), Vec2::splat(16.0));
        p.rect_filled(mark, 2.0, Color32::from_rgb(240, 242, 246));
        if look(&kind.id).is_some_and(|l| l.0) { tag(&p, mark.center(), 12.0, PATTERNS[0]) } else { sticker(&p, mark.center(), 7.0) }
        let size = caption(&kind.name).0;
        x = p.text(pos2(mark.right() + 5.0, rect.center().y), Align2::LEFT_CENTER, size, font.clone(), t.text).right() + 10.0;
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand).backing_on_hover_text(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_a_kind_looks_like() {
        assert_eq!(look("dots-6"), Some((false, 6.0)));
        assert_eq!(look("tags-20"), Some((true, 20.0)));
        assert_eq!((look("balls-3"), look("dots-x"), look("dots")), (None, None, None));
        assert_eq!(caption("Stickers, 6 mm (Shining3D)"), ("6 mm", "Shining3D"));
        assert_eq!(caption("Stickers, 10 to 12 mm"), ("10 to 12 mm", ""));
        assert_eq!(caption("Something"), ("Something", ""));
    }
}
