//! The calibration sheet as a PDF. The dots are those of [`crate::guide::sheet`], which is for
//! the web page; a PDF prints in its true size from any program.

use crate::board;

/// A4, upright, in mm.
const PAPER: [f64; 2] = [210.0, 297.0];
/// Where the middle of the board is on it, from the top left.
const MIDDLE: [f64; 2] = [105.0, 140.0];
/// Points of 1/72 inch.
const POINT: f64 = 72.0 / 25.4;

pub fn pdf() -> Vec<u8> {
    // From mm to the right of the middle and below it.
    let at = |x: f64, y: f64| ((MIDDLE[0] + x) * POINT, (PAPER[1] - MIDDLE[1] - y) * POINT);
    let mut page = String::from("0 G\n");
    for id in 0..board::DOTS {
        let ([x, y, _], r) = (board::point(id), board::radius(id));
        page += &format!("{:.4} w\n{}S\n", 1.1 * r * POINT, circle(at(x, y), 1.55 * r * POINT));
    }
    let (left, right) = (at(-50.0, 126.0), at(50.0, 126.0));
    let tick = 2.0 * POINT;
    page += &format!("{:.4} w\n", 0.3 * POINT);
    for (from, to) in [(left, right), ((left.0, left.1 - tick), (left.0, left.1 + tick)), ((right.0, right.1 - tick), (right.0, right.1 + tick))] {
        page += &format!("{:.4} {:.4} m {:.4} {:.4} l S\n", from.0, from.1, to.0, to.1);
    }
    page += "BT\n";
    for (line, words) in ["Print at 100 % with a laser printer; this line must be 100 mm long.", "Lay or glue it flat on glass."].iter().enumerate() {
        let (x, y) = at(-50.0, 134.0 + 5.0 * line as f64);
        page += &format!("/F {:.2} Tf 1 0 0 1 {x:.3} {y:.3} Tm ({words}) Tj\n", 3.2 * POINT);
    }
    page += "ET\n";
    let parts = [
        "<< /Type /Catalog /Pages 2 0 R /ViewerPreferences << /PrintScaling /None >> >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>", PAPER[0] * POINT, PAPER[1] * POINT),
        format!("<< /Length {} >>\nstream\n{page}endstream", page.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let (mut out, mut starts) = (String::from("%PDF-1.4\n"), Vec::new());
    for (k, part) in parts.iter().enumerate() {
        starts.push(out.len());
        out += &format!("{} 0 obj\n{part}\nendobj\n", k + 1);
    }
    let table = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", parts.len() + 1);
    for start in starts {
        out += &format!("{start:010} 00000 n \n");
    }
    out += &format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n", parts.len() + 1);
    out.into_bytes()
}

/// PDF knows no circles; four curves come within 0.03 % of one.
fn circle((x, y): (f64, f64), r: f64) -> String {
    let k = 0.552_285 * r;
    let mut s = format!("{:.4} {y:.4} m\n", x + r);
    for [a, b, c] in [[(r, k), (k, r), (0.0, r)], [(-k, r), (-r, k), (-r, 0.0)], [(-r, -k), (-k, -r), (0.0, -r)], [(k, -r), (r, -k), (r, 0.0)]] {
        s += &format!("{:.4} {:.4} {:.4} {:.4} {:.4} {:.4} c\n", x + a.0, y + a.1, x + b.0, y + b.1, x + c.0, y + c.1);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sheet_has_all_dots_in_their_places() {
        let text = String::from_utf8(pdf()).unwrap();
        // Where every ring begins: its middle, half the ring to the right.
        let begins: Vec<[f64; 2]> = text.lines().filter_map(|l| l.strip_suffix(" m")).map(|l| l.split(' ').map(|n| n.parse().unwrap()).collect::<Vec<_>>().try_into().unwrap()).collect();
        assert_eq!(begins.len(), board::DOTS);
        for (id, [x, y]) in begins.into_iter().enumerate() {
            let (p, r) = (board::point(id), board::radius(id));
            assert!((x / POINT - 105.0 - p[0] - 1.55 * r).abs() < 1e-3 && (297.0 - y / POINT - 140.0 - p[1]).abs() < 1e-3, "dot {id}");
        }
        // The table at the end says where the parts are.
        let table: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        for (k, line) in text[table..].lines().skip(3).take(5).enumerate() {
            let start: usize = line[..10].parse().unwrap();
            assert!(text[start..].starts_with(&format!("{} 0 obj", k + 1)));
        }
    }
}
