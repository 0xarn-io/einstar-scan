//! Pages to hand over, as PDF: lines of text, tables that go on over as many pages as they
//! need, and pictures. A4, upright; all places are in mm from the top left.

/// Something to hand over in rows, each cell as it is to be read.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub title: String,
    pub head: Vec<String>,
    /// The cells of each, and whether it is as it should be. None where that was not asked, or
    /// cannot be told.
    pub rows: Vec<(Vec<String>, Option<bool>)>,
    /// What stands below it. May be empty.
    pub note: String,
}

const POINT: f64 = 72.0 / 25.4;
const SIZE: [f64; 2] = [210.0, 297.0];
/// What is written on lies between these.
pub const LEFT: f64 = 15.0;
pub const WIDE: f64 = 180.0;
const TOP: f64 = 21.0;
const BOTTOM: f64 = 274.0;
/// The size of the letters in a table, and the height of a row.
const LETTERS: f64 = 3.0;
const ROW: f64 = 5.4;
/// Between two columns.
const GAP: f64 = 4.0;
const INK: [u8; 3] = [33; 3];

/// How wide the letters from the space to ~ are in Helvetica, in thousandths of their size.
#[rustfmt::skip]
const LETTER: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278,
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556,
    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778,
    667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556,
    333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556,
    556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

/// The signs that the fonts of every reader have, one byte each, for what was written.
fn signs(words: &str) -> Vec<u8> {
    words
        .chars()
        .map(|c| match c {
            ' '..='~' | '\u{a0}'..='\u{ff}' => c as u8,
            // A diameter and a minus, as drawings have them.
            '\u{2300}' => 0xd8,
            '\u{2212}' => b'-',
            '\u{20ac}' => 0x80,
            '\u{2026}' => 0x85,
            '\u{2018}' => 0x91,
            '\u{2019}' => 0x92,
            '\u{201c}' => 0x93,
            '\u{201d}' => 0x94,
            '\u{2013}' => 0x96,
            '\u{2014}' => 0x97,
            _ => b'?',
        })
        .collect()
}

/// How wide this is, in mm.
fn width(words: &str, size: f64, bold: bool) -> f64 {
    let thousandths: u32 = signs(words).iter().map(|b| u32::from(LETTER.get(usize::from(*b).wrapping_sub(32)).copied().unwrap_or(if *b == 0xd8 { 778 } else { 584 }))).sum();
    f64::from(thousandths) / 1000.0 * size * if bold { 1.07 } else { 1.0 }
}

/// As much of it as there is room for.
fn cut(words: &str, size: f64, bold: bool, room: f64) -> String {
    let mut words = words.to_string();
    if width(&words, size, bold) <= room {
        return words;
    }
    while !words.is_empty() && width(&words, size, bold) + width("\u{2026}", size, bold) > room {
        words.pop();
    }
    words.truncate(words.trim_end().len());
    words + "\u{2026}"
}

/// The same in lines no wider than that.
fn wrapped(words: &str, size: f64, room: f64) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in words.split_whitespace() {
        let line = lines.last_mut().expect("there is one");
        let longer = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if line.is_empty() || width(&longer, size, false) <= room { *line = longer } else { lines.push(word.into()) }
    }
    lines
}

/// What the pages of a report look like, begun with the first one.
pub struct Report {
    pages: Vec<String>,
    images: Vec<([usize; 2], Vec<u8>)>,
    /// How far down the last page is written on.
    y: f64,
}

impl Report {
    pub fn new(title: &str) -> Self {
        let mut r = Report { pages: vec![String::new()], images: Vec::new(), y: TOP };
        r.text(LEFT, TOP, 6.0, true, &cut(title, 6.0, true, WIDE));
        r.y = 28.5;
        r
    }

    fn draw(&mut self, what: &str) {
        self.pages.last_mut().expect("begun with one").push_str(what);
    }

    /// Text on a line at this height.
    pub fn text(&mut self, x: f64, y: f64, size: f64, bold: bool, words: &str) {
        self.ink(x, y, size, bold, INK, words);
    }

    fn ink(&mut self, x: f64, y: f64, size: f64, bold: bool, color: [u8; 3], words: &str) {
        let words: String = signs(words)
            .into_iter()
            .map(|b| match b {
                b'(' | b')' | b'\\' => format!("\\{}", b as char),
                b' '..=b'~' => (b as char).to_string(),
                _ => format!("\\{b:03o}"),
            })
            .collect();
        let [r, g, b] = color.map(|v| f64::from(v) / 255.0);
        self.draw(&format!("BT {r:.3} {g:.3} {b:.3} rg /{} {:.2} Tf 1 0 0 1 {:.3} {:.3} Tm ({words}) Tj ET\n", if bold { "B" } else { "F" }, size * POINT, x * POINT, (SIZE[1] - y) * POINT));
    }

    pub fn fill(&mut self, [x, y, w, h]: [f64; 4], color: [u8; 3]) {
        let [r, g, b] = color.map(|v| f64::from(v) / 255.0);
        self.draw(&format!("{r:.3} {g:.3} {b:.3} rg {:.3} {:.3} {:.3} {:.3} re f\n", x * POINT, (SIZE[1] - y - h) * POINT, w * POINT, h * POINT));
    }

    /// A JPEG of that many pixels.
    pub fn image(&mut self, pixels: [usize; 2], jpeg: Vec<u8>, [x, y, w, h]: [f64; 4]) {
        let number = self.images.len();
        self.images.push((pixels, jpeg));
        self.draw(&format!("q {:.3} 0 0 {:.3} {:.3} {:.3} cm /I{number} Do Q\n", w * POINT, h * POINT, x * POINT, (SIZE[1] - y - h) * POINT));
    }

    /// Lines below what is there.
    pub fn lines(&mut self, lines: &[String], size: f64) {
        for line in lines.iter().flat_map(|l| wrapped(l, size, WIDE)) {
            self.room(5.0);
            self.text(LEFT, self.y, size, false, &line);
            self.y += 5.0;
        }
    }

    /// Nothing more goes on this page.
    pub fn end_page(&mut self) {
        self.y = BOTTOM;
    }

    /// Goes on on a new page unless there is so much room left on this one.
    fn room(&mut self, high: f64) -> bool {
        let new = self.y + high > BOTTOM;
        if new {
            self.pages.push(String::new());
            self.y = TOP;
        }
        new
    }

    /// A table below what is there, its head again on every page. Each row says
    /// whether it is right, in a word and in colour, unless that is known of none.
    pub fn table(&mut self, t: &Table) {
        const WIDEST: &str = "Not judged";
        const GREEN: [u8; 3] = [20, 120, 60];
        const RED: [u8; 3] = [190, 40, 30];
        const GREY: [u8; 3] = [110; 3];
        let judged = t.rows.iter().any(|r| r.1.is_some());
        let verdict = |right: &Option<bool>| match right {
            Some(true) => ("OK", GREEN),
            Some(false) => ("Not OK", RED),
            None => (WIDEST, GREY),
        };
        let columns = t.rows.iter().map(|r| r.0.len()).fold(t.head.len(), usize::max);
        let cell = |row: &[String], k: usize| row.get(k).cloned().unwrap_or_default();
        // As wide as what is in them. What is too much is taken from the widest: names, not numbers.
        let mut wide: Vec<f64> = (0..columns).map(|k| t.rows.iter().map(|r| width(&cell(&r.0, k), LETTERS, false)).fold(width(&cell(&t.head, k), LETTERS, true), f64::max)).collect();
        let last = if judged { width(WIDEST, LETTERS, true) + GAP } else { 0.0 };
        let room = WIDE - last - GAP * columns.saturating_sub(1) as f64;
        let mut limit = wide.iter().copied().fold(0.0, f64::max);
        while limit > 8.0 && wide.iter().map(|w| w.min(limit)).sum::<f64>() > room {
            limit -= 0.5;
        }
        wide.iter_mut().for_each(|w| *w = w.min(limit));
        // Numbers stand below each other by their ends, and so does the line where there is none.
        let none = |words: &str| matches!(words, "" | "-");
        let number = |words: &str| none(words) || words.trim_start_matches(['+', '-', '\u{2212}', '\u{b1}', '\u{d8}', '\u{2300}', ' ']).starts_with(|c: char| c.is_ascii_digit());
        let numbers: Vec<bool> = (0..columns).map(|k| t.rows.iter().any(|r| !none(&cell(&r.0, k))) && t.rows.iter().all(|r| number(&cell(&r.0, k)))).collect();
        let row = |r: &mut Self, cells: &[String], bold: bool| {
            let mut x = LEFT;
            for k in 0..columns {
                let words = cut(&cell(cells, k), LETTERS, bold, wide[k] + 0.01);
                let aside = if numbers[k] { wide[k] - width(&words, LETTERS, bold) } else { 0.0 };
                r.text(x + aside, r.y, LETTERS, bold, &words);
                x += wide[k] + GAP;
            }
        };
        let head = |r: &mut Self| {
            row(r, &t.head, true);
            r.fill([LEFT, r.y + 1.6, WIDE, 0.25], [120; 3]);
            r.y += ROW + 0.6;
        };
        // The title does not stay alone at the end of a page.
        if !self.room(9.0 + 3.0 * ROW) {
            self.y += 4.0;
        }
        self.text(LEFT, self.y, 4.2, true, &cut(&t.title, 4.2, true, WIDE));
        self.y += 7.0;
        head(self);
        for (cells, right) in &t.rows {
            if self.room(ROW) {
                head(self);
            }
            row(self, cells, false);
            if judged {
                let (word, color) = verdict(right);
                self.ink(LEFT + WIDE - width(WIDEST, LETTERS, true), self.y, LETTERS, true, color, word);
            }
            self.fill([LEFT, self.y + 1.5, WIDE, 0.1], [210; 3]);
            self.y += ROW;
        }
        if !t.note.is_empty() {
            self.lines(std::slice::from_ref(&t.note), LETTERS);
        }
        self.y += 2.0;
    }

    pub fn pdf(mut self) -> Vec<u8> {
        let count = self.pages.len();
        // Below each page what it is, and with more than one its number.
        let pages = std::mem::take(&mut self.pages);
        for (k, page) in pages.into_iter().enumerate() {
            self.pages.push(page);
            self.text(LEFT, 284.0, 2.8, false, "Einstar Scan. Not a certified measurement.");
            if count > 1 {
                let words = format!("Page {} of {count}", k + 1);
                self.text(LEFT + WIDE - width(&words, 2.8, false), 284.0, 2.8, false, &words);
            }
        }
        let stream = |head: String, data: &[u8]| [format!("<< {head}/Length {} >>\nstream\n", data.len()).as_bytes(), data, b"\nendstream"].concat();
        let font = |name: &str| format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>").into_bytes();
        let [w, h] = SIZE.map(|v| v * POINT);
        // First what all pages share, then the pictures, then each page and what is on it.
        let first = 5 + self.images.len();
        let list: String = (0..self.images.len()).map(|k| format!("/I{k} {} 0 R ", 5 + k)).collect();
        let kids: String = (0..count).map(|k| format!("{} 0 R ", first + 2 * k)).collect();
        let mut parts = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes(),
            font("Helvetica"),
            font("Helvetica-Bold"),
        ];
        parts.extend(self.images.iter().map(|([w, h], data)| stream(format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode "), data)));
        for (k, page) in self.pages.iter().enumerate() {
            parts.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w:.3} {h:.3}] /Contents {} 0 R /Resources << /Font << /F 3 0 R /B 4 0 R >> /XObject << {list}>> >> >>", first + 2 * k + 1).into_bytes());
            parts.push(stream(String::new(), page.as_bytes()));
        }
        // The second line tells programs that it is not plain text.
        let (mut out, mut starts) = (b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec(), Vec::new());
        for (k, part) in parts.iter().enumerate() {
            starts.push(out.len());
            out.extend(format!("{} 0 obj\n", k + 1).as_bytes());
            out.extend(part);
            out.extend(b"\nendobj\n");
        }
        let table = out.len();
        let list: String = starts.iter().map(|s| format!("{s:010} 00000 n \n")).collect();
        out.extend(format!("xref\n0 {0}\n0000000000 65535 f \n{list}trailer\n<< /Size {0} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n", parts.len() + 1).as_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_table_goes_on_with_its_head_on_the_next_page() {
        let words = |w: &[&str]| w.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let rows = (0..70).map(|k| (words(&[&format!("Hole {k}"), "\u{2300}8.02", "\u{b1}0.1", "12.5\u{b0}", &"a long name ".repeat(20)]), [Some(true), Some(false), None][k % 3])).collect();
        let t = Table { title: "Holes (all)".into(), head: words(&["Name", "Measured", "Allowed", "Tilt", "Remark"]), rows, note: "Not judged: too few points. ".repeat(12) };
        let mut r = Report::new("Plate");
        r.lines(&["Scan: one".into()], 3.4);
        r.table(&t);
        let pdf = r.pdf();
        if let Ok(out) = std::env::var("TABLE") {
            std::fs::write(out, &pdf).unwrap();
        }
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Count 2 >>") && text.contains("(Page 2 of 2)"));
        assert_eq!(text.matches("(Measured)").count(), 2);
        for k in 0..70 {
            assert_eq!(text.matches(&format!("(Hole {k})")).count(), 1);
        }
        assert!(text.contains("(\\3308.02)") && text.contains("(\\2610.1)") && text.contains("(12.5\\260)") && text.contains("(Holes \\(all\\))") && !text.contains('?'));
        assert_eq!((text.matches("(OK)").count(), text.matches("(Not OK)").count(), text.matches("(Not judged)").count()), (24, 23, 23));
        // Nothing runs over the edge or off the page.
        for line in text.lines().filter(|l| l.starts_with("BT ")) {
            let at: Vec<f64> = line.split(" Tm ").next().unwrap().rsplit(' ').take(2).map(|n| n.parse().unwrap()).collect();
            assert!(at[1] / POINT >= LEFT - 0.01 && at[1] / POINT < LEFT + WIDE && at[0] / POINT > 10.0 && at[0] / POINT < 280.0, "{line}");
        }
        // The table at the end says where the parts are.
        let start: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(pdf[start..].starts_with(b"xref\n0 9\n"));
        for (k, line) in String::from_utf8_lossy(&pdf[start..]).lines().skip(3).take(8).enumerate() {
            assert!(pdf[line[..10].parse::<usize>().unwrap()..].starts_with(format!("{} 0 obj", k + 1).as_bytes()));
        }
    }
}
