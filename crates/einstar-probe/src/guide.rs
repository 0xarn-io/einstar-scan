//! Leads someone through a calibration with a board: where to hold the scanner next, when a
//! picture is good, and what came out. Knows nothing of pages or of the scanner itself.

use serde_json::{json, Value};

use crate::board;
use crate::calibration::{mul, relative, transpose, Calibration, Mat3, Vec3};
use crate::capture::{HEIGHT, WIDTH};
use crate::planes::{cross, normalize};
use crate::solve::{self, Answer, Quality, Shot, Target, Trust};
use crate::track::{dot, Pose};

/// Where to go from straight above the board, in degrees: towards its right and its lower
/// edge. About what Shining3D's program asks for.
const AROUND: [[f64; 2]; 5] = [[0.0, 0.0], [18.0, 0.0], [0.0, 18.0], [-18.0, 0.0], [0.0, -18.0]];
/// How far away, in mm.
const AWAY: [f64; 3] = [260.0, 350.0, 470.0];
/// How well a place has to be met: degrees seen from the board, share of the distance, and
/// how far from the middle of the board the scanner may point, in mm.
const ANGLE: f64 = 7.0;
const SHARE: f64 = 0.1;
const AIM: f64 = 40.0;
/// Moving slower than this is holding still, in mm per second.
const STILL: f64 = 15.0;
/// Dots both infrared cameras must see in a picture.
const DOTS: usize = 15;
/// And the colour camera, which sees another part of it.
const COLOR_DOTS: usize = 10;
/// How far dots in the right picture may be from where the left one says, in pixels.
const ASTRAY: f64 = 30.0;
/// So many pictures are enough when not every place can be reached.
pub const ENOUGH: usize = 9;

/// Where the scanner is.
#[derive(Clone, Copy, Debug)]
pub struct Stand {
    /// Takes the board into the view of the scanner as a whole.
    board: Pose,
    /// Its place seen from the board, in mm.
    pub at: Vec3,
    pub away: f64,
    /// Where the middle of the board is beside the middle of the view: right and down, mm.
    pub beside: [f64; 2],
}

/// A shape in space around the board: a piece of a cone that begins at the middle of the
/// board. A picture counts only when it is taken from inside.
struct Place {
    toward: Vec3,
    away: f64,
    done: bool,
}

/// What to do next.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hint {
    /// Point at the board.
    Find,
    /// Point further right (or left), or down (up).
    Point([i8; 2]),
    /// Move to the right (left), or down (up), as the scanner sees it.
    Move([i8; 2]),
    Nearer,
    Farther,
    Hold,
    /// The place is right, but the pictures are not.
    Hidden,
    /// Every picture there is to take has been taken.
    Finished,
}

impl Hint {
    /// For a board that lies on a table, and a scanner held so that its picture is upright.
    pub fn text(self) -> &'static str {
        match self {
            Hint::Find => "Point the scanner at the middle of the board",
            Hint::Point([1, _]) => "Point a little more to the right",
            Hint::Point([-1, _]) => "Point a little more to the left",
            Hint::Point([_, 1]) => "Point a little nearer to yourself",
            Hint::Point(_) => "Point a little farther from yourself",
            Hint::Move([1, _]) => "Move right, still pointing at the middle",
            Hint::Move([-1, _]) => "Move left, still pointing at the middle",
            Hint::Move([_, 1]) => "Move towards yourself, still pointing at the middle",
            Hint::Move(_) => "Move away from yourself, still pointing at the middle",
            Hint::Nearer => "Go nearer to the board",
            Hint::Farther => "Go farther from the board",
            Hint::Hold => "Hold still",
            Hint::Hidden => "Some dots are hidden or shine too much. Turn the board a little, or cover a bright lamp",
            Hint::Finished => "That was the last picture",
        }
    }
}

pub struct Guide {
    calib: Calibration,
    pub target: Target,
    /// From the left camera's view to that of the scanner as a whole.
    whole: Pose,
    places: Vec<Place>,
    /// The place that is asked for.
    next: usize,
    /// The place the scanner is in, if a picture from there is still missing.
    here: Option<usize>,
    pub stand: Option<Stand>,
    pub hint: Hint,
    pub shots: Vec<Shot>,
    /// Dots in the left picture as last seen, in full-size pixels.
    dots: Vec<[f64; 2]>,
}

/// The view from between the infrared cameras, looking the way both do.
fn whole(calib: &Calibration) -> Pose {
    let (r, t) = relative(&calib.ir_left, &calib.ir_right);
    let right = mul(&transpose(&r), t.map(|v| -v));
    let x = normalize(right);
    let y = normalize(cross([r[2][0], r[2][1], r[2][2] + 1.0], x));
    let turn: Mat3 = [x, y, cross(x, y)];
    Pose { r: turn, t: mul(&turn, right.map(|v| -v / 2.0)) }
}

impl Stand {
    fn of(board: Pose) -> Self {
        Stand { board, at: board.inverse().t, away: dot(board.t, board.t).sqrt(), beside: [board.t[0], board.t[1]] }
    }
}

impl Guide {
    pub fn new(calib: &Calibration, target: Target) -> Self {
        let mut places = Vec::new();
        for (k, around) in AROUND.iter().enumerate() {
            let toward = normalize([around[0].to_radians().tan(), around[1].to_radians().tan(), -1.0]);
            // Out and back in by turns, so that every step is short.
            let mut away = AWAY;
            if k % 2 == 1 {
                away.reverse();
            }
            places.extend(away.map(|away| Place { toward, away, done: false }));
        }
        Guide { calib: calib.clone(), target, whole: whole(calib), places, next: 0, here: None, stand: None, hint: Hint::Find, shots: Vec::new(), dots: Vec::new() }
    }

    fn fits(place: &Place, stand: &Stand) -> bool {
        dot(normalize(stand.at), place.toward) > ANGLE.to_radians().cos()
            && (stand.away / place.away - 1.0).abs() < SHARE
            && stand.beside.iter().all(|v| v.abs() < AIM)
    }

    /// Takes in what the cameras see now, so many seconds after the last time. Returns
    /// whether that was kept as a picture.
    pub fn look(&mut self, shot: Shot, passed: f64) -> bool {
        self.dots = shot.seen[0].iter().map(|s| s.at).collect();
        let now = solve::board_pose(&self.calib.ir_left, &self.target.points, &shot.seen[0]).map(|p| Stand::of(self.whole.after(&p)));
        let before = std::mem::replace(&mut self.stand, now);
        self.here = None;
        if self.hint == Hint::Finished {
            return false;
        }
        let Some(stand) = now else {
            self.hint = Hint::Find;
            return false;
        };
        // Any place still missing will do, whatever was asked for.
        let Some(at) = self.places.iter().position(|p| !p.done && Self::fits(p, &stand)) else {
            self.hint = self.way(&stand);
            return false;
        };
        self.hint = Hint::Hold;
        self.here = Some(at);
        let still = before.is_some_and(|b| {
            // Points beside the middle show turning as well.
            [[0.0; 3], [100.0, 0.0, 0.0], [0.0, 100.0, 0.0]].iter().all(|&p| {
                let (a, b) = (stand.board.apply(p), b.board.apply(p));
                (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt() < STILL * passed
            })
        });
        if !self.clear(&shot, &stand) {
            self.hint = Hint::Hidden;
            return false;
        }
        if !still {
            return false;
        }
        self.shots.push(shot);
        self.places[at].done = true;
        self.here = None;
        match self.places.iter().position(|p| !p.done) {
            Some(next) if self.places[self.next].done => self.next = next,
            Some(_) => {}
            None => {
                self.hint = Hint::Finished;
                return true;
            }
        }
        self.hint = self.way(&stand);
        true
    }

    /// Whether all cameras see enough of the board, and the same one.
    fn clear(&self, shot: &Shot, stand: &Stand) -> bool {
        let [left, right, color] = &shot.seen;
        let board = self.whole.inverse().after(&stand.board);
        let (r, t) = relative(&self.calib.ir_left, &self.calib.ir_right);
        let mut off: Vec<f64> = right.iter().map(|s| {
            let (x, y) = self.calib.ir_right.project(Pose { r, t }.after(&board).apply(self.target.points[s.id]));
            (x - s.at[0]).hypot(y - s.at[1])
        }).collect();
        off.sort_unstable_by(f64::total_cmp);
        left.len() >= DOTS && right.len() >= DOTS && color.len() >= COLOR_DOTS && off[off.len() / 2] < ASTRAY
    }

    /// The most useful step from here to the place asked for.
    fn way(&self, stand: &Stand) -> Hint {
        let place = &self.places[self.next];
        let sign = |v: f64| if v > 0.0 { 1 } else { -1 };
        let which = |v: [f64; 2]| if v[0].abs() >= v[1].abs() { [sign(v[0]), 0] } else { [0, sign(v[1])] };
        // A little stricter than what is accepted, so that hints do not flicker there.
        if stand.beside.iter().any(|v| v.abs() > 0.85 * AIM) {
            return Hint::Point(which(stand.beside));
        }
        if dot(normalize(stand.at), place.toward) < (0.85 * ANGLE).to_radians().cos() {
            let step = mul(&stand.board.r, std::array::from_fn(|k| place.toward[k] * stand.away - stand.at[k]));
            return Hint::Move(which([step[0], step[1]]));
        }
        if stand.away > place.away { Hint::Nearer } else { Hint::Farther }
    }

    /// Everything a drawing needs, in mm as seen from the middle of the board: x to its
    /// right, y to its lower edge, z into the table.
    pub fn json(&self) -> Value {
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        json!({
            "hint": self.hint.text(),
            "hold": self.hint == Hint::Hold,
            "here": self.here,
            "sees": self.stand.is_some(),
            "taken": self.shots.len(),
            "enough": self.shots.len() >= ENOUGH,
            "board": { "size": SIZE, "points": (0..board::DOTS).map(|id| { let p = board::point(id); [p[0], p[1], board::radius(id)] }).collect::<Vec<_>>() },
            "limits": { "angle_deg": ANGLE, "share": SHARE, "aim_mm": AIM },
            "places": self.places.iter().enumerate().map(|(k, p)| json!({ "toward": p.toward.map(round), "away": p.away, "done": p.done, "next": k == self.next && !p.done })).collect::<Vec<_>>(),
            // The scanner: its place, and which way its right, its lower side and its view go.
            "scanner": self.stand.map(|s| json!({ "at": s.at.map(round), "axes": s.board.r.map(|a| a.map(round)), "away": s.away.round() })),
            "dots": self.dots.iter().map(|d| d.map(|v| v.round())).collect::<Vec<_>>(),
        })
    }
}

/// Width and height of the board, in mm; only for drawing it.
const SIZE: [f64; 2] = [150.0, 230.0];

/// The same dots to print on A4 paper, for who does not have the board.
pub fn sheet() -> String {
    use std::fmt::Write;
    let mut s = String::from(r##"<svg xmlns="http://www.w3.org/2000/svg" width="210mm" height="297mm" viewBox="-105 -140 210 297"><rect x="-105" y="-140" width="210" height="297" fill="#fff"/>"##);
    for id in 0..board::DOTS {
        let ([x, y, _], r) = (board::point(id), board::radius(id));
        // Easier to see in paper than in the board's bright dots, so a little larger rings.
        let _unused = write!(s, r##"<circle cx="{x}" cy="{y}" r="{}" fill="none" stroke="#000" stroke-width="{}"/>"##, 1.55 * r, 1.1 * r);
    }
    s + r##"<path d="M-50 124v4M-50 126H50M50 124v4" stroke="#000" stroke-width=".3" fill="none"/><text x="0" y="133" font-family="sans-serif" font-size="4" text-anchor="middle">Print at 100 % with a laser printer; this line must be 100 mm long. Lay or glue it flat on glass.</text></svg>"##
}

/// What a calibration with the board gave.
pub struct Outcome {
    pub answer: Answer,
    /// How well the old one measures the board, and the new one. The new one is judged by
    /// pictures it was not made from: half of them each time.
    pub before: Quality,
    pub after: Quality,
    /// By how much distances of 300 mm change: in the middle, and where most.
    pub change: [f64; 2],
    pub better: bool,
    /// So much better that it is worth a change.
    pub clearly: bool,
}

pub fn outcome(start: &Calibration, shots: &[Shot], target: &Target) -> Result<Outcome, String> {
    let half = |k: usize| shots.iter().skip(k).step_by(2).cloned().collect::<Vec<_>>();
    let (answer, tests) = rayon::join(
        || solve::solve(start, shots, target, &Trust::default()),
        || rayon::join(|| solve::solve(start, &half(0), target, &Trust::default()), || solve::solve(start, &half(1), target, &Trust::default())),
    );
    let answer = answer?;
    // Everything else would still fit together with a board of another size, only that all
    // distances would then be wrong.
    if answer.larger.abs() > 3.0 * target.scale || answer.wider.abs() > 3.0 * Trust::default().along {
        return Err("The board does not have the size it should have. If it is a printed sheet, press the button for that, and check that its line is 100 mm long.".into());
    }
    let few = || "The board was not seen well enough. Try again.".to_string();
    // The board itself is as all pictures together say, for both.
    let judge = |calib: &Calibration, shots: &[Shot]| solve::quality(calib, shots, &answer.target).ok_or_else(few);
    let before = judge(start, shots)?;
    let (a, b) = (judge(&tests.0?.calib, &half(1))?, judge(&tests.1?.calib, &half(0))?);
    let worse = |a: f64, b: f64| if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) };
    let after = Quality { rows: worse(a.rows, b.rows), distance: worse(a.distance, b.distance), larger: worse(a.larger.abs(), b.larger.abs()), color: worse(a.color, b.color), dots: a.dots + b.dots };
    let better = after.rows < 0.2 && after.rows <= before.rows.max(0.05) && after.distance <= before.distance.max(0.02) && answer.depth_sure < 0.2
        && (after.color.is_nan() || after.color <= before.color.max(0.3));
    // By more than what differs from one time to the next.
    let clearly = after.rows < before.rows - 0.05 || after.distance < before.distance - 0.02 || after.color < before.color - 0.3;
    let [middle, most, _] = solve::apart(start, &answer.calib, 300.0);
    Ok(Outcome { change: [middle, most], answer, before, after, better, clearly })
}

/// The colour camera's raw picture as an upright grey one. Every pixel is the mean of the
/// 2x2 around its lower right corner, so that the colour filters do not show.
fn grey(raw: &[u8]) -> Vec<u8> {
    let at = |x: usize, y: usize| u16::from(raw[raw.len() - 1 - (y.min(HEIGHT - 1) * WIDTH + x.min(WIDTH - 1))]);
    (0..WIDTH * HEIGHT).map(|i| {
        let (x, y) = (i % WIDTH, i / WIDTH);
        ((at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1) + 2) / 4) as u8
    }).collect()
}

/// What the three cameras see of the board, from the pictures as the scanner sends them.
pub fn see(right: &[u8], left: &[u8], color: Option<&[u8]>) -> Shot {
    let upright: Vec<u8> = right.iter().rev().copied().collect();
    let (left, (right, color)) = rayon::join(|| board::find(left), || rayon::join(|| board::find(&upright), || {
        let mut seen = color.map(|c| board::find(&grey(c))).unwrap_or_default();
        seen.iter_mut().for_each(|s| s.at = s.at.map(|v| v + 0.5));
        seen
    }));
    Shot { seen: [left, right, color] }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::board::Seen;
    use crate::calibration::{matmul, Camera};
    use crate::depth::rotation;
    use rayon::prelude::*;

    /// Noise with a mean of 0 and a standard deviation of 1, always the same for `k`.
    fn random(k: usize) -> f64 {
        let unit = |k: usize| {
            let mut h = (k as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((h ^ (h >> 31)) >> 11) as f64 / (1u64 << 53) as f64
        };
        (-2.0 * unit(2 * k + 1).max(1e-12).ln()).sqrt() * (std::f64::consts::TAU * unit(2 * k + 2)).cos()
    }

    fn camera(place: Vec3, degrees: f64, f: f64, dist: [f64; 5]) -> Camera {
        let r = transpose(&rotation([0.01, degrees.to_radians(), 0.005]));
        Camera { fx: f, fy: f + 0.3, cx: 645.0, cy: 507.0, dist, t: mul(&r, place.map(|v| -v)), r }
    }

    fn truth() -> Calibration {
        Calibration {
            ir_left: camera([-80.0, 0.0, 0.0], 11.0, 1200.0, [-0.1, 0.12, 2e-4, -1e-4, 0.02]),
            ir_right: camera([80.0, 0.5, 0.0], -11.0, 1206.0, [-0.09, 0.1, -1e-4, 2e-4, 0.03]),
            color: camera([5.0, -30.0, 4.0], 0.0, 1150.0, [-0.15, 0.17, 5e-4, 0.0, 0.02]),
        }
    }

    /// The truth as a scanner might know it after a year: everything a little off.
    fn aged() -> Calibration {
        let mut c = truth();
        let turn = |c: &mut Camera, w: Vec3| {
            let r = rotation(w.map(f64::to_radians));
            (c.r, c.t) = (matmul(&r, &c.r), mul(&r, c.t));
        };
        turn(&mut c.ir_right, [0.05, -0.04, 0.03]);
        turn(&mut c.color, [-0.08, 0.05, 0.04]);
        for (c, by) in [(&mut c.ir_left, 1.0), (&mut c.ir_right, -1.2), (&mut c.color, 0.8)] {
            (c.fx, c.fy, c.cx, c.cy) = (c.fx + 1.5 * by, c.fy + 1.5 * by, c.cx + by, c.cy - 1.3 * by);
            c.dist[0] += 0.002 * by;
        }
        c
    }

    /// Somewhere to hold the scanner: so many degrees round towards the right and the lower
    /// edge of the board, so far away, pointing beside its middle, turned about its view.
    #[derive(Clone, Copy, Debug)]
    struct Hand {
        around: [f64; 2],
        away: f64,
        beside: [f64; 2],
        spin: f64,
    }

    /// Where the board then lies in the left camera's view.
    fn lay(calib: &Calibration, h: &Hand) -> Pose {
        let from = normalize([h.around[0].to_radians().tan(), h.around[1].to_radians().tan(), -1.0]).map(|v| v * h.away);
        let z = normalize(from.map(|v| -v));
        let y = normalize(cross(z, [h.spin.cos(), h.spin.sin(), 0.0]));
        let r: Mat3 = [cross(y, z), y, z];
        let turn = rotation([-h.beside[1] / h.away, h.beside[0] / h.away, 0.0]);
        let aimed = Pose { r: matmul(&turn, &r), t: mul(&turn, mul(&r, from).map(|v| -v)) };
        whole(calib).inverse().after(&aimed)
    }

    /// The board is not made perfectly either, and paper is stretched and wavy.
    fn dots(paper: bool) -> Vec<Vec3> {
        let (scale, flat) = if paper { (1.003, 0.1) } else { (1.0, 0.01) };
        (0..board::DOTS).map(|id| { let p = board::point(id); [scale * p[0] + 0.05 * random(id), scale * p[1] + 0.05 * random(id + 100), flat * random(id + 200)] }).collect()
    }

    /// The board as a camera sees it, upright: a pale plate, black rings, bright dots. On
    /// paper the dots are no brighter than the rest.
    fn photograph(calib: &Calibration, which: usize, board: &Pose, paper: bool, seed: usize) -> Vec<u8> {
        let camera = [&calib.ir_left, &calib.ir_right, &calib.color][which];
        let (r, t) = relative(&calib.ir_left, camera);
        let from = Pose { r, t }.after(board).inverse();
        let dots = dots(paper);
        (0..WIDTH * HEIGHT).into_par_iter().map(|i| {
            let (x, y) = ((i % WIDTH) as f64, (i / WIDTH) as f64);
            let middle = solve::ray(camera, [x, y]);
            const FINE: usize = 5;
            let light = (0..FINE * FINE).map(|k| {
                let off = |k: usize| ((k as f64 + 0.5) / FINE as f64 - 0.5) / camera.fx;
                let d = mul(&from.r, [middle[0] + off(k % FINE), middle[1] + off(k / FINE), 1.0]);
                let on = |height: f64| { let s = (height - from.t[2]) / d[2]; [from.t[0] + s * d[0], from.t[1] + s * d[1]] };
                let p = on(0.0);
                if p[0].abs() > 75.0 || p[1].abs() > 115.0 {
                    return 25.0;
                }
                let near = (0..dots.len()).map(|id| { let p = on(dots[id][2]); ((dots[id][0] - p[0]).hypot(dots[id][1] - p[1]), id) }).find(|&(d, id)| d < 2.0 * board::radius(id));
                match near {
                    Some((d, id)) if d < board::radius(id) => if paper { 150.0 - 0.4 * p[0] } else { 235.0 },
                    Some(_) => 45.0,
                    None => 150.0 - 0.4 * p[0],
                }
            }).sum::<f64>() / (FINE * FINE) as f64;
            (light + 3.0 * random(seed * WIDTH * HEIGHT + i)).round().clamp(0.0, 255.0) as u8
        }).collect()
    }

    /// Where the dots are in the pictures, without making them.
    fn ideal(calib: &Calibration, h: &Hand) -> Shot {
        ideal_sized(calib, h, [1.0; 2])
    }

    fn ideal_sized(calib: &Calibration, h: &Hand, size: [f64; 2]) -> Shot {
        let pose = lay(calib, h);
        let one = |c: &Camera| {
            let (r, t) = relative(&calib.ir_left, c);
            (0..board::DOTS).filter_map(|id| {
                let (x, y) = c.project(Pose { r, t }.after(&pose).apply({ let p = board::point(id); [p[0] * size[0], p[1] * size[1], 0.0] }));
                (x > 5.0 && y > 5.0 && x < 1275.0 && y < 1019.0).then_some(Seen { id, at: [x, y] })
            }).collect::<Vec<_>>()
        };
        Shot { seen: [one(&calib.ir_left), one(&calib.ir_right), one(&calib.color)] }
    }

    /// Only does what the hints say, with a hand that is not quite steady, and with the board
    /// lying some other way round each time.
    #[test]
    fn the_hints_lead_to_every_place() {
        let calib = aged();
        for spin in [0.0, 0.5, 1.9, -2.6] {
            let mut guide = Guide::new(&calib, solve::dotted());
            let mut h = Hand { around: [-25.0, 14.0], away: 560.0, beside: [90.0, -70.0], spin };
            let mut steps = 0;
            while guide.hint != Hint::Finished {
                let shake = |k: usize| 0.2 * random(steps * 7 + k);
                let shown = Hand { away: h.away + shake(0), beside: [h.beside[0] + shake(1), h.beside[1] + shake(2)], ..h };
                guide.look(ideal(&calib, &shown), 0.1);
                let away = guide.stand.unwrap().away;
                assert!((away - shown.away).abs() < 1.0, "{away} {shown:?}");
                // What right and down are for the scanner, on the board.
                let step = |[x, y]: [i8; 2]| { let (x, y, (s, c)) = (f64::from(x), f64::from(y), spin.sin_cos()); [2.0 * (c * x - s * y), 2.0 * (s * x + c * y)] };
                match guide.hint {
                    // Pointing further right brings what is in view further left.
                    Hint::Point([x, y]) => h.beside = [h.beside[0] - 12.0 * f64::from(x), h.beside[1] - 12.0 * f64::from(y)],
                    Hint::Move(way) => { let d = step(way); h.around = [h.around[0] + d[0], h.around[1] + d[1]] }
                    Hint::Nearer => h.away -= 14.0,
                    Hint::Farther => h.away += 14.0,
                    Hint::Hold | Hint::Finished => {}
                    Hint::Find | Hint::Hidden => panic!("the board is in view"),
                }
                steps += 1;
                assert!(steps < 400, "stuck at {h:?}: {:?}, {} taken", guide.hint, guide.shots.len());
            }
            println!("{} pictures after {steps} looks", guide.shots.len());
            assert_eq!(guide.shots.len(), 15);
            assert!(!guide.look(Shot::default(), 0.1) && guide.hint == Hint::Finished);
        }
    }

    #[test]
    fn keeps_only_still_pictures_from_inside_a_shape() {
        let calib = truth();
        let mut guide = Guide::new(&calib, solve::dotted());
        assert!(!guide.look(Shot::default(), 0.1) && guide.hint == Hint::Find && guide.json()["scanner"].is_null());
        let at = |away: f64, right: f64| ideal(&calib, &Hand { around: [right, 0.0], away, beside: [0.0; 2], spin: 0.0 });
        assert!(!guide.look(at(350.0, 0.0), 0.1) && guide.hint == Hint::Hold, "the first look cannot know");
        assert!(!guide.look(at(358.0, 0.0), 0.1), "moving");
        let mut hidden = at(358.5, 0.0);
        hidden.seen[1].truncate(DOTS - 1);
        assert!(!guide.look(hidden, 0.1) && guide.hint == Hint::Hidden, "too little of it in the right picture");
        let mut other = at(358.2, 0.0);
        other.seen[1].iter_mut().for_each(|s| s.id = if s.id < 40 { 39 - s.id } else { 40 });
        assert!(!guide.look(other, 0.1) && guide.hint == Hint::Hidden, "taken for the other way up");
        assert!(guide.look(at(358.0, 0.0), 0.1) && guide.shots.len() == 1);
        assert!(!guide.look(at(358.0, 0.0), 0.1), "not twice");
        // Still, but between the shapes: beside them, and between two distances.
        for (away, right) in [(470.0, 9.0), (305.0, 0.0), (550.0, 0.0), (350.0, -26.0)] {
            assert!((0..3).all(|_| !guide.look(at(away, right), 0.1)), "{away} {right}");
        }
        assert!(guide.shots.len() == 1 && (0..2).any(|_| guide.look(at(480.0, 14.0), 0.1)));
    }

    /// Ways to hold the scanner for all pictures, not exactly as asked. Every third time a
    /// part of the board is out of view.
    fn hands(seed: usize) -> Vec<Hand> {
        let places = AROUND.iter().flat_map(|a| AWAY.map(|away| (a, away)));
        places.enumerate().map(|(k, (around, away))| {
            let r = |j: usize| random(seed + 10 * k + j);
            let beside = if k % 3 == 2 { [75.0 * r(0).signum(), 60.0 * r(1).signum()] } else { [12.0 * r(0), 12.0 * r(1)] };
            Hand { around: [around[0] + 3.0 * r(2), around[1] + 3.0 * r(3)], away: away + 10.0 * r(4), beside, spin: 0.3 * r(5) }
        }).collect()
    }

    fn photographs(truth: &Calibration, paper: bool) -> Vec<Shot> {
        hands(1000).iter().enumerate().map(|(k, hand)| {
            let pose = lay(truth, hand);
            let [left, mut right, mut color] = [0, 1, 2].map(|c| photograph(truth, c, &pose, paper, 3 * k + c));
            right.reverse();
            color.reverse();
            see(&right, &left, Some(&color))
        }).collect()
    }

    /// The printed sheet has no dots that shine, and its size is not known exactly.
    #[test]
    fn paper_will_do() {
        let (truth, start) = (truth(), aged());
        let shots = photographs(&truth, true);
        println!("dots found: {:?}", shots.iter().map(|s| s.seen.each_ref().map(Vec::len)).collect::<Vec<_>>());
        let found = outcome(&start, &shots, &solve::printed()).unwrap();
        let is = solve::apart(&truth, &found.answer.calib, 300.0);
        println!("before {:?}\nafter  {:?}\nat 300 mm off by {is:.3?}", found.before, found.after);
        assert!(found.better && is[0].abs() < 0.15 && is[1].abs() < 0.5 && is[2] < 0.1, "{is:?}");
    }

    /// A sheet printed too small, taken for the real board, would make all distances wrong.
    #[test]
    fn a_board_of_another_size_is_refused() {
        let truth = truth();
        let sized = |size: [f64; 2]| hands(3000).iter().map(|h| ideal_sized(&truth, h, size)).collect::<Vec<_>>();
        for size in [0.94, 0.97, 0.99, 1.003] {
            assert!(outcome(&truth, &sized([size; 2]), &solve::dotted()).is_err(), "{size}");
        }
        // As the printed sheet that it is, it will do, also when the printer stretches one
        // direction more than the other.
        for size in [[0.97; 2], [0.99; 2], [1.003; 2], [1.005, 0.995], [1.01, 1.0], [0.99, 1.005]] {
            let found = outcome(&truth, &sized(size), &solve::printed()).unwrap();
            let is = solve::apart(&truth, &found.answer.calib, 300.0);
            println!("printed at {size:?}: off by {is:.3?}");
            assert!(is[1].abs() < 0.2);
        }
        let found = outcome(&truth, &sized([1.0; 2]), &solve::dotted()).unwrap();
        assert!(!found.clearly || !found.better, "there was nothing to improve: {:?} {:?}", found.before, found.after);
    }

    /// Whatever is wrong at first, no camera may be left out for not fitting yet.
    #[test]
    fn many_starts_lead_to_the_same_cameras() {
        let truth = truth();
        let worst = (0..12).into_par_iter().map(|n| {
            let r = |j: usize| random(9000 + 100 * n + j);
            let mut start = truth.clone();
            for (k, c) in [&mut start.ir_left, &mut start.ir_right, &mut start.color].into_iter().enumerate() {
                let r = |j: usize| r(20 * k + j);
                if k > 0 {
                    let turn = rotation([r(0), r(1), r(2)].map(|v| (0.12 * v).to_radians()));
                    (c.r, c.t) = (matmul(&turn, &c.r), mul(&turn, c.t));
                }
                (c.fx, c.fy, c.cx, c.cy) = (c.fx + 1.5 * r(3), c.fy + 1.5 * r(3), c.cx + 2.0 * r(4), c.cy + 2.0 * r(5));
                c.dist[0] += 0.002 * r(6);
            }
            let mut shots: Vec<Shot> = hands(5000 + 500 * n).iter().map(|h| ideal(&truth, h)).collect();
            shots.iter_mut().flat_map(|s| s.seen.iter_mut().flatten()).enumerate().for_each(|(i, s)| (0..2).for_each(|k| s.at[k] += 0.05 * random(50_000 * (n + 1) + 2 * i + k)));
            // Some dots taken for others, or seen through a reflection.
            shots.iter_mut().flat_map(|s| s.seen.iter_mut().flatten()).step_by(97).for_each(|s| s.at[0] += 4.0);
            let found = outcome(&start, &shots, &solve::dotted()).unwrap();
            let (was, is) = (solve::apart(&truth, &start, 300.0), solve::apart(&truth, &found.answer.calib, 300.0));
            println!("off by {was:.2?}, now {is:.3?}, {} left out", found.answer.left_out);
            assert!(found.better, "{:?} {:?}", found.before, found.after);
            is.map(f64::abs)
        }).reduce(|| [0.0; 3], |a, b| std::array::from_fn(|k| a[k].max(b[k])));
        println!("at worst {worst:.3?}");
        assert!(worst[0] < 0.1 && worst[1] < 0.4 && worst[2] < 0.05);
    }

    /// Pictures of a board from cameras that are known: do they come out again?
    #[test]
    fn finds_the_cameras_the_pictures_were_made_with() {
        let (truth, start) = (truth(), aged());
        let shots = photographs(&truth, false);
        let counts: Vec<_> = shots.iter().map(|s| s.seen.each_ref().map(Vec::len)).collect();
        println!("dots found: {counts:?}");
        assert!(counts.iter().flatten().filter(|&&n| n >= 12).count() >= 42, "{counts:?}");
        assert!(counts.iter().flatten().any(|&n| n < 38), "nothing was out of view");

        let found = outcome(&start, &shots, &solve::dotted()).unwrap();
        println!("before {:?}\nafter  {:?}\nrms {:?}, sure of depth at 400 mm to {:.3} mm", found.before, found.after, found.answer.rms, found.answer.depth_sure);
        assert!(found.better && found.after.rows < 0.1 && found.before.rows > 0.5);
        for (z, most) in [(300.0, [0.06, 0.3, 0.06]), (450.0, [0.12, 0.7, 0.06])] {
            let (was, is) = (solve::apart(&truth, &start, z), solve::apart(&truth, &found.answer.calib, z));
            println!("at {z} mm, depth in the middle, depth at worst, rows: were off by {was:.3?}, now {is:.3?}");
            assert!((0..3).all(|k| is[k].abs() < most[k]), "{is:?}");
        }
        // Colour: where points of the left view are in the colour picture.
        let place = |c: &Calibration, p: Vec3| { let (r, t) = relative(&c.ir_left, &c.color); c.color.project(Pose { r, t }.apply(p)) };
        let off = |c: &Calibration| [[0.0, 0.0, 300.0], [60.0, 50.0, 350.0], [40.0, -60.0, 400.0]].map(|p| { let (a, b) = (place(&truth, p), place(c, p)); (a.0 - b.0).hypot(a.1 - b.1) });
        println!("colour was off by {:.2?} px, now {:.2?}", off(&start), off(&found.answer.calib));
        assert!(off(&found.answer.calib).iter().all(|&v| v < 0.4));
    }

    #[test]
    fn too_little_to_go_on_is_an_error() {
        assert!(outcome(&truth(), &[], &solve::dotted()).is_err());
        assert!(outcome(&truth(), &[Shot::default(), Shot::default()], &solve::dotted()).is_err());
    }
}
