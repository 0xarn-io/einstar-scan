//! The library of markers: which kinds of stickers and tags there are, and which of them are
//! looked for. Looking only for what is really there keeps letters on a keyboard or signs on
//! a screen from being taken for stickers. The kinds are data, in `markers.json`.

use std::path::Path;
use std::sync::LazyLock;

use serde_json::{json, Value};

/// Tags may come out of the printer a little larger or smaller, and are measured not quite
/// exactly.
const PRINTED: f64 = 0.08;
/// Where the choice is kept, in the folder with the scans.
const FILE: &str = "markers.json";

#[derive(Debug)]
pub struct Kind {
    pub id: String,
    pub name: String,
    pub about: String,
    pub mark: Mark,
    /// Looked for until someone chooses otherwise.
    ticked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    /// A white dot in a black ring: how wide the dot may be, in mm.
    Dot([f64; 2]),
    /// A numbered tag: how wide the black square is, in mm.
    Tag(f64),
}

pub static LIBRARY: LazyLock<Vec<Kind>> = LazyLock::new(|| {
    let kinds: Vec<Value> = serde_json::from_str(include_str!("markers.json")).expect("a list");
    let text = |v: &Value| v.as_str().expect("a text").to_string();
    let read = |v: &Value| Kind {
        id: text(&v["id"]),
        name: text(&v["name"]),
        about: text(&v["about"]),
        mark: match v["tag_mm"].as_f64() {
            Some(size) => Mark::Tag(size),
            None => Mark::Dot([0, 1].map(|k| v["dot_mm"][k].as_f64().expect("a width"))),
        },
        ticked: v["ticked"] == true,
    };
    kinds.iter().map(read).collect()
});

/// The kinds that are looked for, by their places in the library.
#[derive(Clone, Debug, PartialEq)]
pub struct Ticked(Vec<bool>);

impl Default for Ticked {
    fn default() -> Self {
        Ticked(LIBRARY.iter().map(|k| k.ticked).collect())
    }
}

impl Ticked {
    /// What was looked for before there was a choice.
    pub fn all() -> Self {
        Ticked(vec![true; LIBRARY.len()])
    }

    fn marks(&self) -> impl Iterator<Item = Mark> {
        LIBRARY.iter().zip(&self.0).filter(|k| *k.1).map(|k| k.0.mark)
    }

    /// Looks for what the other one looks for, too.
    pub fn also(&mut self, other: &Ticked) {
        self.0.iter_mut().zip(&other.0).for_each(|(a, b)| *a |= b);
    }

    pub fn none(&self) -> bool {
        self.marks().next().is_none()
    }

    pub fn dots(&self) -> bool {
        self.marks().any(|m| matches!(m, Mark::Dot(_)))
    }

    /// Whether a white dot this wide is looked for.
    pub fn dot(&self, wide: f64) -> bool {
        self.marks().any(|m| matches!(m, Mark::Dot([low, high]) if (low..=high).contains(&wide)))
    }

    /// Whether a tag this wide is looked for.
    pub fn tag(&self, wide: f64) -> bool {
        self.marks().any(|m| matches!(m, Mark::Tag(size) if (wide / size - 1.0).abs() < PRINTED))
    }

    pub fn has(&self, id: &str) -> bool {
        LIBRARY.iter().zip(&self.0).any(|(k, &on)| on && k.id == id)
    }

    pub fn set(&mut self, id: &str, on: bool) {
        LIBRARY.iter().zip(&mut self.0).filter(|k| k.0.id == id).for_each(|k| *k.1 = on);
    }

    /// The names of those that are looked for.
    pub fn json(&self) -> Value {
        LIBRARY.iter().zip(&self.0).filter(|k| *k.1).map(|k| json!(k.0.id)).collect()
    }

    /// None when nothing was chosen yet. Kinds that are no longer in the library are left out.
    pub fn from_json(v: &Value) -> Option<Self> {
        let ids = v.as_array()?;
        Some(Ticked(LIBRARY.iter().map(|k| ids.iter().any(|i| *i == k.id.as_str())).collect()))
    }

    /// What was chosen last. A file that cannot be read counts as none: it holds nothing that
    /// could not be ticked again.
    pub fn load(scans: &Path) -> Self {
        let read = || Self::from_json(&serde_json::from_slice(&std::fs::read(scans.join(FILE)).ok()?).ok()?);
        read().unwrap_or_default()
    }

    pub fn save(&self, scans: &Path) -> Result<(), String> {
        let (file, new) = (scans.join(FILE), scans.join("markers.json.new"));
        let write = || {
            std::fs::create_dir_all(scans)?;
            std::fs::write(&new, self.json().to_string())?;
            std::fs::rename(&new, &file)
        };
        write().map_err(|e| format!("{}: {e}", file.display()))
    }
}

/// The kind of tags of this printed size.
pub fn tags_of(size: f64) -> Result<&'static Kind, String> {
    LIBRARY.iter().find(|k| k.mark == Mark::Tag(size)).ok_or_else(|| {
        let sizes: Vec<String> = LIBRARY.iter().filter_map(|k| if let Mark::Tag(size) = k.mark { Some(size.to_string()) } else { None }).collect();
        format!("The program does not know tags of this size. Choose one of {} mm", sizes.join(", "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_makes_sense() {
        let ids: std::collections::HashSet<_> = LIBRARY.iter().map(|k| &k.id).collect();
        assert_eq!(ids.len(), LIBRARY.len());
        // No tag fits two kinds. Dots of 5 and 6 mm cannot be told apart for sure.
        for tenth in 10..700 {
            let wide = f64::from(tenth) / 10.0;
            let fits = |f: fn(&Ticked, f64) -> bool| LIBRARY.iter().filter(|k| { let mut one = Ticked(vec![false; LIBRARY.len()]); one.set(&k.id, true); f(&one, wide) }).count();
            assert!(fits(Ticked::dot) < 3 && fits(Ticked::tag) < 2, "{wide} mm");
        }
        for k in LIBRARY.iter() {
            if let Mark::Tag(size) = k.mark {
                crate::tags::Sheet::new(size, 0).unwrap();
            }
        }
        assert_eq!(Ticked::default().json(), json!(["dots-6", "tags-20"]));
    }

    #[test]
    fn the_choice_is_kept() {
        let scans = std::env::temp_dir().join(format!("einstar-markers-{}", std::process::id()));
        assert_eq!(Ticked::load(&scans), Ticked::default());
        let mut chosen = Ticked::default();
        chosen.set("dots-6", false);
        chosen.set("tags-20", false);
        assert!(chosen.none());
        chosen.save(&scans).unwrap();
        assert!(Ticked::load(&scans).none());
        chosen.set("tags-50", true);
        chosen.save(&scans).unwrap();
        assert_eq!(Ticked::load(&scans), chosen);
        assert!(chosen.has("tags-50") && chosen.tag(48.0) && !chosen.tag(40.0) && !chosen.dot(6.0));
        std::fs::write(scans.join(FILE), "{").unwrap();
        assert_eq!(Ticked::load(&scans), Ticked::default());
        std::fs::remove_dir_all(&scans).unwrap();
    }
}
