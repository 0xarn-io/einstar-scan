//! What is new: the versions of the program and what each brought, from CHANGELOG.md.

use egui::{RichText, ScrollArea, Ui};
use solidcraft_theme::Tokens;
use solidcraft_ui_kit::{self as ui_kit, SettingsBadgeTone};

use crate::markdown::{self, Block};

const TEXT: &str = include_str!("../../../CHANGELOG.md");

pub struct Version {
    pub number: String,
    date: String,
    points: Vec<String>,
}

/// The versions in a text like that, the newest first. What has no number yet is left out.
fn read(text: &str) -> Vec<Version> {
    let mut all: Vec<Version> = Vec::new();
    for part in text.replace('\r', "").split("\n## ").skip(1) {
        let (title, rest) = part.split_once('\n').unwrap_or((part, ""));
        let (number, date) = title.split_once(' ').unwrap_or((title, ""));
        if !number.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let points = markdown::parse(rest).into_iter().flat_map(|block| match block {
            Block::List { items, .. } => items.iter().map(|i| markdown::plain(i)).collect(),
            Block::Paragraph(spans) | Block::Heading { spans, .. } => vec![markdown::plain(&spans)],
            _ => Vec::new(),
        });
        all.push(Version { number: number.into(), date: date.trim_matches(['(', ')']).into(), points: points.collect() });
    }
    all
}

/// To compare 0.6.10 with 0.6.9.
fn order(number: &str) -> Vec<u32> {
    number.split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

/// The page while it is open.
pub struct News {
    all: Vec<Version>,
    /// The version whose news were read last.
    read: Option<String>,
}

impl News {
    /// `now` is the version that runs, `seen` the one whose news were read last.
    pub fn open(now: &str, seen: Option<&str>) -> Self {
        let mut all = read(TEXT);
        // What a later one brings is not there yet.
        if !now.is_empty() {
            all.retain(|v| order(&v.number) <= order(now));
        }
        News { all, read: seen.map(String::from) }
    }

    /// How many versions came since.
    fn unread(&self) -> usize {
        let fresh = |v: &&Version| self.read.as_ref().is_some_and(|r| order(&v.number) > order(r));
        self.all.iter().filter(fresh).count()
    }

    pub fn show(&self, ui: &mut Ui, high: f32) {
        let t = Tokens::get();
        let fresh = self.unread();
        if fresh > 1 {
            ui.label(RichText::new(format!("{fresh} versions since you last looked")).size(t.font_label).color(t.text_dim));
        }
        // The bar says that there is more, also before one scrolls.
        ui.spacing_mut().scroll.dormant_handle_opacity = 0.5;
        ScrollArea::vertical().max_height(high).auto_shrink([false, true]).show(ui, |ui| {
            for (k, v) in self.all.iter().enumerate() {
                if k > 0 {
                    ui.add_space(t.space_8);
                    ui.separator();
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&v.number).font(ui_kit::type_face::semibold(t.font_heading)).color(t.form_ink));
                    ui.label(RichText::new(&v.date).size(t.font_small).color(t.text_dim));
                    if k < fresh {
                        ui_kit::settings_state_badge(ui, "New", SettingsBadgeTone::Success);
                    }
                });
                for point in &v.points {
                    ui.horizontal_top(|ui| {
                        ui.label(RichText::new("•").size(t.font_label).color(t.text_dim));
                        ui.add(egui::Label::new(RichText::new(point).size(t.font_label).color(t.form_ink)).selectable(true).wrap());
                    });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_versions_are_read_and_counted() {
        let all = read("# Changes\n\n## Next\n\n- soon\n\n## 0.6.10 (2 May)\n\n- one that\n  goes on\n- two\n\n## 0.6.9 (1 May)\n\nOnly words.\n");
        let seen: Vec<_> = all.iter().map(|v| (&*v.number, &*v.date, v.points.join("|"))).collect();
        assert_eq!(seen, [("0.6.10", "2 May", "one that goes on|two".to_string()), ("0.6.9", "1 May", "Only words.".to_string())]);
        let news = |read: Option<&str>| News { all: self::read("\n## 0.6.10 (a)\n\n## 0.6.9 (b)\n\n## 0.6.8 (c)\n"), read: read.map(String::from) }.unread();
        assert_eq!((news(None), news(Some("0.6.8")), news(Some("0.6.10"))), (0, 2, 0));
    }

    #[test]
    fn the_program_has_its_own() {
        let news = News::open("0.5.0", None);
        assert_eq!(news.all[0].number, "0.5.0");
        assert!(news.all.iter().all(|v| !v.points.is_empty()), "every version says something");
    }
}
