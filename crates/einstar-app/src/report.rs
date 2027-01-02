//! The report card: how good the scan is, in a few lines of plain words that the program gives.
//! A press on a line goes to what helps.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use egui::{pos2, vec2, Color32, FontId, Painter, Pos2, Sense, Shape, Stroke, Ui};
use serde_json::{json, Value};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, type_face, BackingTooltipExt as _, StatusTone};

use crate::status::Status;
use crate::themes::{self, readable};
use crate::Host;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    /// It is being worked on.
    Now,
    Good,
    Look,
    Bad,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
struct Line {
    id: String,
    mark: Mark,
    title: String,
    say: String,
    /// The command that helps.
    mend: Option<String>,
}

/// Good, look or bad, as the program says it.
pub fn read_mark(v: &Value) -> Mark {
    match v.as_str() {
        Some("good") => Mark::Good,
        Some("look") => Mark::Look,
        Some("bad") => Mark::Bad,
        _ => Mark::Unknown,
    }
}

fn lines(v: &Value) -> Vec<Line> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    v["lines"].as_array().into_iter().flatten().map(|l| Line { id: text(&l["id"]), mark: read_mark(&l["mark"]), title: text(&l["title"]), say: text(&l["say"]), mend: l["mend"].as_str().map(str::to_string) }).collect()
}

/// Not a command: only the person can scan more.
const MORE: &str = "more";

impl Line {
    fn helps(&self) -> Option<&str> {
        let more = matches!(self.mark, Mark::Look | Mark::Bad) && ["covered", "fine", "place"].contains(&self.id.as_str());
        self.mend.as_deref().or(more.then_some(MORE))
    }
}

/// Where a press on a line goes: the workspace, its tab, and what the tip says.
pub fn way(mend: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match mend {
        "scan.check" => ("scanning", "scan", "Shows the gaps on the scan"),
        MORE => ("scanning", "scan", "Goes to Scanning, to scan more"),
        "scan.refine" => ("processing", "points", "Goes to Points, where Refine is"),
        "model.table" => ("processing", "points", "Goes to Points, where Hide Table is"),
        "model.mesh" => ("processing", "mesh", "Goes to Mesh, to make one"),
        "mesh.problems" => ("processing", "edit", "Goes to Edit, where Find Problems is"),
        _ => return None,
    })
}

type Answer = (String, Result<Value, String>);

pub struct Report {
    /// What the scan was like when it was asked for.
    asked: Option<String>,
    told: Option<Result<Vec<Line>, String>>,
    waits: bool,
    answers: (Sender<Answer>, Receiver<Answer>),
}

impl Default for Report {
    fn default() -> Self {
        Report { asked: None, told: None, waits: false, answers: channel() }
    }
}

/// Anything that can change what the card says changes this.
fn state(s: &Status) -> String {
    let s = &s.scan;
    let mesh = s.mesh.as_ref().map(|m| (m.current, m.shown, m.triangles));
    format!("{:?}", (s.start, s.model, s.frames, s.cuts, s.no_table, mesh, s.refined, s.edit.as_ref().map(|e| (e.done, e.undone))))
}

impl Report {
    /// Asks for it anew when the scan has changed. Only called while the card can be seen.
    pub fn follow(&mut self, host: &Arc<dyn Host>, ctx: &egui::Context, status: &Status) {
        while let Ok((of, answer)) = self.answers.1.try_recv() {
            self.waits = false;
            if self.asked.as_ref() == Some(&of) {
                self.told = Some(answer.map(|v| lines(&v)));
            }
        }
        let now = state(status);
        if self.waits || status.scan.on || status.scan.job.is_some() || !status.some() || self.asked.as_ref() == Some(&now) {
            return;
        }
        (self.asked, self.waits) = (Some(now.clone()), true);
        let (host, out, ctx) = (host.clone(), self.answers.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _unused = out.send((now, host.ask("model.report", &json!({}))));
            ctx.request_repaint();
        });
    }

    /// Shows the card. Gives the command that helps with the line that was pressed.
    pub fn panel(&self, ui: &mut Ui, status: &Status) -> Option<String> {
        let t = Tokens::get();
        let say = |ui: &mut Ui, text: &str| _ = ui_kit::status_line(ui, text, StatusTone::Dim);
        match &self.told {
            _ if !status.some() => say(ui, "Open a saved scan, or scan something first."),
            _ if status.scan.on => say(ui, "Pause the scan first. Then this says how good it is."),
            None => say(ui, "Looking at the scan\u{2026}"),
            Some(Err(why)) => themes::status_line(ui, &format!("{why}."), StatusTone::Warning),
            Some(Ok(lines)) => {
                let pressed = lines.iter().filter(|l| line(ui, l)).last().and_then(|l| l.helps().map(str::to_string));
                if self.waits || status.scan.job.is_some() {
                    ui.add_space(t.space_6);
                    say(ui, "The scan is changing. This is of a moment ago.");
                }
                return pressed;
            }
        }
        None
    }
}

/// A round mark with a tick, an exclamation mark, a cross or a dash in it.
fn mark(p: &Painter, at: Pos2, mark: Mark) {
    let t = Tokens::get();
    let color = match mark {
        Mark::Now => t.form_primary,
        Mark::Good => t.form_success,
        Mark::Look => t.warning,
        Mark::Bad => t.error,
        Mark::Unknown => t.text_dim,
    };
    let fill = readable(color, t.panel, 3.0);
    p.circle_filled(at, 7.5, fill);
    let light = themes::is_dark([fill.r(), fill.g(), fill.b()]);
    let pen = Stroke::new(1.8, if light { Color32::WHITE } else { Color32::BLACK });
    let line = |points: &[[f32; 2]]| _ = p.add(Shape::line(points.iter().map(|[x, y]| at + vec2(*x, *y)).collect(), pen));
    match mark {
        Mark::Now => {
            p.circle_filled(at, 2.6, pen.color);
        }
        Mark::Good => line(&[[-3.4, 0.2], [-1.0, 2.7], [3.5, -2.5]]),
        Mark::Look => {
            line(&[[0.0, -4.0], [0.0, 1.0]]);
            p.circle_filled(at + vec2(0.0, 3.5), 1.2, pen.color);
        }
        Mark::Bad => {
            line(&[[-2.6, -2.6], [2.6, 2.6]]);
            line(&[[-2.6, 2.6], [2.6, -2.6]]);
        }
        Mark::Unknown => line(&[[-3.2, 0.0], [3.2, 0.0]]),
    }
}

/// Its mark, its title, and what it says below that. True if it was pressed.
fn line(ui: &mut Ui, l: &Line) -> bool {
    entry(ui, l.mark, &l.title, &l.say, l.helps().and_then(way).map(|w| w.2))
}

/// The same for anything that has a mark. It can be pressed if there is a tip for that.
pub fn entry(ui: &mut Ui, sign: Mark, title: &str, text: &str, way: Option<&str>) -> bool {
    let t = Tokens::get();
    let (left, right, space) = (30.0, if way.is_some() { 20.0 } else { 6.0 }, 6.0);
    let wide = ui.available_width();
    let p = ui.painter().clone();
    let room = (wide - left - right).max(40.0);
    let name = p.layout(title.to_string(), type_face::semibold(t.font_label), t.text, room);
    let say = p.layout(text.to_string(), FontId::proportional(t.font_label), readable(t.text_dim, t.panel, 4.5), room);
    let high = name.size().y + say.size().y + 2.0 * space;
    let (rect, response) = ui.allocate_exact_size(vec2(wide, high), if way.is_some() { Sense::click() } else { Sense::hover() });
    let what = if way.is_some() { egui::Role::Button } else { egui::Role::Label };
    response.widget_info(|| egui::WidgetInfo::labeled(what, ui.is_enabled(), format!("{title}: {text}")));
    if way.is_some() && (response.hovered() || response.has_focus()) {
        p.rect_filled(rect, t.control_radius, t.hover);
    }
    mark(&p, pos2(rect.left() + 14.0, rect.top() + space + name.size().y / 2.0), sign);
    let below = rect.top() + space + name.size().y;
    p.galley(pos2(rect.left() + left, rect.top() + space), name, t.text);
    p.galley(pos2(rect.left() + left, below), say, t.text_dim);
    let Some(tip) = way else { return false };
    let at = pos2(rect.right() - 10.0, rect.center().y);
    p.add(Shape::line(vec![at + vec2(-2.0, -4.0), at + vec2(2.0, 0.0), at + vec2(-2.0, 4.0)], Stroke::new(1.5, t.text_dim)));
    response.on_hover_cursor(egui::CursorIcon::PointingHand).backing_on_hover_text(tip).clicked()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn told() -> Value {
        let line = |mark: &str, title: &str, mend: Value| json!({ "id": "x", "mark": mark, "title": title, "say": "As it should be, more or less", "mend": mend });
        json!({ "version": 1, "lines": [line("good", "Size", Value::Null), line("look", "Closed", json!("model.mesh")), line("bad", "Covered", json!("scan.check")), line("unknown", "Fine", Value::Null)] })
    }

    /// With all four marks, for the test of the themes.
    pub fn example() -> Report {
        Report { told: Some(Ok(lines(&told()))), ..Default::default() }
    }

    #[test]
    fn the_lines_are_read_and_lead_somewhere() {
        let all = lines(&told());
        assert_eq!(all.iter().map(|l| l.mark).collect::<Vec<_>>(), [Mark::Good, Mark::Look, Mark::Bad, Mark::Unknown]);
        assert_eq!(all[0].mend, None);
        for l in all.iter().filter_map(|l| l.mend.as_deref()) {
            let (place, tab, _) = way(l).unwrap();
            assert!(crate::tabs::PLACES.iter().any(|p| p.id == place && p.tabs.iter().any(|t| t.0 == tab)), "{l}");
        }
        assert!(lines(&Value::Null).is_empty());
        let fine = |mark: &str| lines(&json!({ "lines": [{ "id": "fine", "mark": mark, "title": "Fine", "say": "x", "mend": null }] }))[0].helps().map(str::to_string);
        assert_eq!((fine("good"), fine("unknown"), fine("bad").as_deref()), (None, None, Some(MORE)));
    }
}
