//! Settles all the scans of a project against each other at once. Laid one on the other they
//! add up small errors, so that round something big the last one does not meet the first. Here
//! every scan is pulled by all it shares something with, and the errors spread out evenly.

use std::path::Path;

use rayon::prelude::*;

use crate::calibration::{mul, Vec3};
use crate::frames::{Notes, Recording};
use crate::planes::cross;
use crate::refine::{Progress, STOPPED};
use crate::same;
use crate::shape::{moved, rests, Pull, Room, Skin};
use crate::stickers::{distance, Sticker};
use crate::said::Said;
use crate::thing::{Split, Spot, Thing, FINE};
use crate::track::{dot, Pose};

/// Spots of each scan that are compared with the others.
const SAMPLES: usize = 8000;
/// Two scans that share less than this many of them have nothing in common.
const LEAST: usize = 60;
/// Surfaces this close, in mm, lie on each other as well as the scanner can tell.
const RIGHT: f64 = 0.25;
/// Further apart than this, in mm, they are not taken for the same.
const NEAR: f64 = 2.0;
/// From coarse to fine: how far apart spots are, in mm, and how often everything moves.
const LEVELS: [(f64, usize); 3] = [(4.0 * FINE, 8), (2.0 * FINE, 8), (FINE, 12)];
/// How often it is looked anew which scans share something. Round a big ring the last one comes
/// near the first only once all of them have moved.
const ROUNDS: usize = 8;
/// How much each step is held back, so that a scan does not slide where nothing else holds it.
/// Not pulled back to where it was: that would bend a long row, which hangs together loosely.
const SLOW: f64 = 1e-4;
/// What one corner of a tag or one sticker in both counts, in spots.
const MARK: f64 = 10.0;

/// What is needed of a scan.
struct Part {
    room: Room,
    whole: Vec<Spot>,
    /// The object alone, and the table it stood on.
    object: Option<(Vec<Spot>, Option<Pose>)>,
    /// All its stickers and tags, and only those on the object.
    marks: [Vec<Sticker>; 2],
    /// The middle of all and of the object, and how far they reach from there.
    ball: [(Vec3, f64); 2],
}

fn ball(spots: &[Spot]) -> (Vec3, f64) {
    let bounds: [[f64; 2]; 3] = std::array::from_fn(|k| spots.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |m, s| [m[0].min(s.at[k]), m[1].max(s.at[k])]));
    (bounds.map(|b| (b[0] + b[1]) / 2.0), (bounds.iter().map(|b| b[1] - b[0]).fold(0.0, f64::max) / 2.0).max(1.0))
}

impl Part {
    fn read(dir: &Path, progress: Progress) -> Result<Self, String> {
        crate::frames::whole(dir)?;
        let (recording, notes) = (Recording::open(dir)?, Notes::load(dir)?);
        let Split { whole, object, .. } = Thing::split(&recording, &notes, progress)?;
        let all = same::learn(&recording, &notes, None, progress)?.known();
        let object = object.ok();
        let own = object.as_ref().map(|o| all.iter().filter(|s| o.holds(s.at)).copied().collect()).unwrap_or_default();
        Ok(Part {
            marks: [all, own],
            ball: [ball(&whole.spots), ball(object.as_ref().map_or(&whole.spots, |o| &o.spots))],
            object: object.map(|o| (o.spots, o.table)),
            room: Room::new(&whole),
            whole: whole.spots,
        })
    }

    fn middle(&self) -> Vec3 {
        self.ball[0].0
    }

    fn reach(&self) -> f64 {
        self.ball[0].1
    }
}

/// Two scans that share something.
struct Link {
    of: [usize; 2],
    /// The object was moved in between: when it lies on itself, all around it does not. So only
    /// the object counts.
    object: bool,
    /// The same stickers and tag corners, in the space of each.
    marks: Vec<[Vec3; 2]>,
}

/// How well one scan goes with the others.
#[derive(Clone, Debug, Default)]
pub struct One {
    /// How far its surface is from that of the others where they meet, in mm.
    pub apart: f64,
    /// Which of the scans it shares something with. Without any it stays where it was.
    pub with: Vec<usize>,
}

pub struct Settled {
    /// From each scan's own space to the common one. The first stays where it was.
    pub poses: Vec<Pose>,
    pub scans: Vec<One>,
    /// How far apart the surfaces are where scans meet, in mm, before and after.
    pub before: f64,
    pub after: f64,
    /// It could be made better. Otherwise everything stays as it was.
    pub better: bool,
}

impl Settled {
    /// The one that fits worst, if there is anything to choose.
    pub fn worst(&self) -> Option<usize> {
        let met: Vec<usize> = (0..self.scans.len()).filter(|&i| !self.scans[i].with.is_empty()).collect();
        met.iter().copied().filter(|_| met.len() > 2).max_by(|&a, &b| self.scans[a].apart.total_cmp(&self.scans[b].apart))
    }

    /// The same of one scan alone.
    pub fn say_of(&self, scan: usize, names: &[String]) -> String {
        let one = &self.scans[scan];
        let with = match one.with[..] {
            [] => return "It has no surface in common with the others".into(),
            [a] => names[a].clone(),
            [a, b] => format!("{} and {}", names[a], names[b]),
            _ => format!("{} others", one.with.len()),
        };
        format!("Fitted together with {with}: {:.2} mm apart where they meet", one.apart)
    }

    /// How well all of it fits, in plain words.
    pub fn say(&self, names: &[String]) -> Said {
        let alone: Vec<&str> = (0..names.len()).filter(|&i| self.scans[i].with.is_empty()).map(|i| names[i].as_str()).collect();
        let met = names.len() - alone.len();
        if met == 0 {
            return Said::look("The scans have no surface in common, so all stay where they were");
        }
        let who = if names.len() == 2 { "Both scans".into() } else if met == names.len() { format!("All {met} scans") } else { format!("{met} of {} scans", names.len()) };
        let mut say = match (self.better, self.after < 0.3) {
            (true, true) => format!("{who} fit together well: {:.2} mm apart where they meet, {:.2} before.", self.after, self.before),
            (true, false) => format!("{who} fit together only roughly: {:.2} mm apart where they meet, {:.2} before.", self.after, self.before),
            (false, _) => format!("No better place was found for the scans, so nothing was moved: {:.2} mm apart where they meet.", self.after),
        };
        if let Some(i) = self.worst() {
            say += &format!(" {} fits worst, {:.2} mm apart.", names[i], self.scans[i].apart);
        }
        match alone[..] {
            [] => {}
            [one] => say += &format!(" {one} has no surface in common with the others and stays where it was."),
            _ => say += &format!(" {} have no surface in common with the others and stay where they were.", alone.join(", ")),
        }
        // That nothing could be made better does not say that it is good. One that met no other may lie anywhere.
        if alone.is_empty() && self.after < 0.3 { Said::good(say) } else { Said::look(say) }
    }
}

/// Settles scans that lie about right, each given with the place from its own space to the
/// common one. Nothing is written.
pub fn together(scans: &[(&Path, Pose)], progress: Progress) -> Result<Settled, String> {
    if scans.len() < 2 {
        return Err("Two scans that are in place are needed".into());
    }
    let n = scans.len() as f64;
    let mut parts = Vec::new();
    for (i, (dir, _)) in scans.iter().enumerate() {
        // Each goes through its frames twice, which are two halves here.
        parts.push(Part::read(dir, &mut |what, share| {
            let half = if what == "Reading the scan" { 0.0 } else { 0.5 };
            progress("Reading the scans", 0.7 * (i as f64 + half + share / 2.0) / n)
        })?);
    }
    let old: Vec<Pose> = scans.iter().map(|s| s.1).collect();
    let fine = skins(&parts, FINE);
    let coarse = LEVELS.map(|(side, _)| (side > FINE).then(|| skins(&parts, side)));
    let skins = |level: usize| coarse[level].as_ref().unwrap_or(&fine);
    let mut links = meeting(&parts, skins(0), &old);
    let mut poses = old.clone();
    let steps: usize = LEVELS.iter().map(|l| l.1).sum();
    for round in 0..ROUNDS {
        let fixed = fixed(parts.len(), &links);
        let mut done = 0;
        for (level, (side, times)) in LEVELS.into_iter().enumerate() {
            for k in 0..times {
                // Mostly one round is enough, so each has half of what is left.
                let left = 0.3 * 0.5f64.powi(round as i32);
                if !progress("Settling the scans", 1.0 - left + left / 2.0 * done as f64 / steps as f64) {
                    return Err(STOPPED.into());
                }
                done += 1;
                // Close ones count ever more.
                let gate = side * (1.5 - 0.8 * k as f64 / times as f64);
                step(&parts, skins(level), &links, &fixed, gate, &mut poses);
            }
        }
        let now = meeting(&parts, skins(0), &poses);
        let same = now.len() == links.len() && now.iter().zip(&links).all(|(a, b)| (a.of, a.object, a.marks.len()) == (b.of, b.object, b.marks.len()));
        links = now;
        if same {
            break;
        }
    }
    let (first, last) = (judge(&fine, &links, &old), judge(&fine, &links, &poses));
    let right = |all: &[Met]| all.iter().map(|m| m.right).sum::<usize>();
    let apart = |all: &[Met]| all.iter().map(|m| m.sum).sum::<f64>() / all.iter().map(|m| m.near).sum::<usize>().max(1) as f64;
    let better = right(&last) > right(&first);
    let (poses, kept) = if better { (poses, &last) } else { (old.clone(), &first) };
    let of = |i: usize| -> One {
        let mine: Vec<(usize, &Met)> = links.iter().zip(kept).filter_map(|(l, m)| l.of.iter().position(|&k| k == i).map(|side| (l.of[1 - side], m))).collect();
        let near: usize = mine.iter().map(|m| m.1.near).sum();
        One {
            apart: mine.iter().map(|m| m.1.sum).sum::<f64>() / near.max(1) as f64,
            with: mine.iter().map(|m| m.0).collect(),
        }
    };
    Ok(Settled { scans: (0..parts.len()).map(of).collect(), before: apart(&first), after: apart(kept), better, poses })
}

/// All of each scan, and its object alone.
fn skins(parts: &[Part], side: f64) -> Vec<[Option<Skin>; 2]> {
    parts.par_iter().map(|p| [Some(Skin::of(&p.whole, None, side, SAMPLES)), p.object.as_ref().map(|o| Skin::of(&o.0, o.1, side, SAMPLES))]).collect()
}

/// Which scans share something where they lie now. `rough` reaches from one to the other when
/// they lie only about right.
fn meeting(parts: &[Part], rough: &[[Option<Skin>; 2]], poses: &[Pose]) -> Vec<Link> {
    let pairs: Vec<[usize; 2]> = (0..parts.len()).flat_map(|j| (0..j).map(move |i| [i, j])).collect();
    pairs.into_par_iter().filter_map(|of| {
        let [a, b] = of.map(|i| &parts[i]);
        let pose = poses[of[0]].inverse().after(&poses[of[1]]);
        if distance(pose.apply(b.middle()), a.middle()) > 1.8 * (a.reach() + b.reach()) {
            return None;
        }
        let object = a.object.is_some() && b.object.is_some() && (moved(&a.room, &b.room, &pose) || elsewhere(a, b, of.map(|i| &rough[i]), &pose));
        let marks = common(&a.marks[usize::from(object)], &b.marks[usize::from(object)], &pose);
        let link = Link { of, object, marks };
        let met = meet(rough, &link, &pose, 1.5 * LEVELS[0].0, |_, _, _| {});
        // Corners of two tags hold without surfaces, too.
        (met >= LEAST || link.marks.len() >= 8).then_some(link)
    }).collect()
}

/// Whether the tags all around lie elsewhere while the object lies on itself: then it was moved
/// among them, which the surfaces alone hardly tell where much else stands around.
fn elsewhere(a: &Part, b: &Part, skins: [&[Option<Skin>; 2]; 2], pose: &Pose) -> bool {
    /// Corners of three tags.
    const TAGS: usize = 12;
    let both = b.marks[0].iter().filter(|s| s.code.is_some() && a.marks[0].iter().any(|k| k.code == s.code)).count();
    let there = common(&a.marks[0], &b.marks[0], pose).len();
    let ([_, Some(x)], [_, Some(y)]) = (skins[0], skins[1]) else { return false };
    let lies = || {
        let on = y.samples.iter().filter(|s| x.meets(pose.apply(s.at), mul(&pose.r, s.facing)).is_some_and(|m| m.0.abs() < NEAR)).count();
        on * 2 > x.samples.len().min(y.samples.len())
    };
    both >= TAGS && there * 4 < both && lies()
}

/// The stickers and tag corners that are in both when the second scan lies at `pose`.
fn common(a: &[Sticker], b: &[Sticker], pose: &Pose) -> Vec<[Vec3; 2]> {
    /// A tag further off than this, in mm, was moved.
    const TAG: f64 = 8.0;
    /// Plain ones are told apart only by where they are.
    const PLAIN: f64 = 3.0;
    b.iter().filter_map(|s| {
        let at = pose.apply(s.at);
        let like = a.iter().filter(|k| k.code == s.code).min_by(|p, q| distance(p.at, at).total_cmp(&distance(q.at, at)))?;
        (distance(like.at, at) < if s.code.is_some() { TAG } else { PLAIN } && dot(like.facing, mul(&pose.r, s.facing)) > 0.8).then_some([like.at, s.at])
    }).collect()
}

/// Goes through the spots of two scans that meet closer than `gate`: where in the first one's
/// space, which way its surface faces and how far the second one has to go along that. Tells
/// how many there are.
fn meet(skins: &[[Option<Skin>; 2]], link: &Link, pose: &Pose, gate: f64, mut told: impl FnMut(Vec3, Vec3, f64)) -> usize {
    let [Some(a), Some(b)] = link.of.map(|i| skins[i][usize::from(link.object)].as_ref()) else { return 0 };
    let back = pose.inverse();
    let mut n = 0;
    for s in &b.samples {
        let at = pose.apply(s.at);
        if let Some((off, facing)) = a.meets(at, mul(&pose.r, s.facing)).filter(|m| m.0.abs() < gate) {
            told(at, facing, off);
            n += 1;
        }
    }
    for s in &a.samples {
        if let Some((off, facing)) = b.meets(back.apply(s.at), mul(&back.r, s.facing)).filter(|m| m.0.abs() < gate) {
            told(s.at, mul(&pose.r, facing).map(|v| -v), off);
            n += 1;
        }
    }
    n
}

/// The scans that stay where they are: the first of each lot that hangs together.
fn fixed(count: usize, links: &[Link]) -> Vec<bool> {
    let mut lot: Vec<usize> = (0..count).collect();
    for l in links {
        let [a, b] = l.of.map(|i| lot[i]);
        lot.iter_mut().filter(|k| **k == a.max(b)).for_each(|k| *k = a.min(b));
    }
    (0..count).map(|i| lot[i] == i).collect()
}

/// Moves all scans at once to where they meet best.
fn step(parts: &[Part], skins: &[[Option<Skin>; 2]], links: &[Link], fixed: &[bool], gate: f64, poses: &mut [Pose]) {
    let middles: Vec<Vec3> = parts.iter().zip(poses.iter()).map(|(p, pose)| pose.apply(p.middle())).collect();
    let pulls: Vec<(Vec3, f64, Pull)> = links.par_iter().map(|l| {
        let [i, j] = l.of;
        let (to, pose) = (poses[i], poses[i].inverse().after(&poses[j]));
        // About a point between them, so that the numbers stay small.
        let [a, b] = [i, j].map(|k| parts[k].ball[usize::from(l.object)]);
        let (p, q) = (poses[i].apply(a.0), poses[j].apply(b.0));
        let (pivot, reach) = (std::array::from_fn(|k| (p[k] + q[k]) / 2.0), a.1.max(b.1));
        let mut pull = Pull::new(pivot, reach, gate);
        meet(skins, l, &pose, gate, |at, n, off| pull.add(to.apply(at), mul(&to.r, n), off));
        for [a, b] in &l.marks {
            let (there, here) = (to.apply(*a), poses[j].apply(*b));
            for k in 0..3 {
                pull.push(here, std::array::from_fn(|i| f64::from(u8::from(i == k))), there[k] - here[k], MARK);
            }
        }
        if let ([_, Some(a)], [_, Some(b)], true) = (&skins[i], &skins[j], l.object && pull.loose()) {
            pull.rest(rests(a, b, &pose).into_iter().map(|(at, up, off)| (to.apply(at), mul(&to.r, up), off)).collect());
        }
        (pivot, reach, pull)
    }).collect();
    let size = 6 * parts.len();
    let (mut m, mut r) = (vec![0.0; size * size], vec![0.0; size]);
    for (l, (pivot, reach, pull)) in links.iter().zip(&pulls) {
        let full = |a: usize, b: usize| pull.m[a.max(b)][a.min(b)];
        // How each scan's own turn and shift move things as seen from the pivot.
        let own = l.of.map(|i| {
            let mut b = [[0.0; 6]; 6];
            for k in 0..3 {
                let axis: Vec3 = std::array::from_fn(|i| f64::from(u8::from(i == k)));
                b[k][k] = reach / parts[i].reach();
                let shift = cross(axis, std::array::from_fn(|q| pivot[q] - middles[i][q]));
                (0..3).for_each(|q| b[3 + q][k] = shift[q] / parts[i].reach());
                b[3 + k][3 + k] = 1.0;
            }
            b
        });
        // The second one goes along, the first one the opposite way.
        for (x, sx) in [(0, -1.0), (1, 1.0)] {
            for a in 0..6 {
                let row: [f64; 6] = std::array::from_fn(|q| (0..6).map(|p| own[x][p][a] * full(p, q)).sum());
                r[6 * l.of[x] + a] += sx * (0..6).map(|p| own[x][p][a] * pull.r[p]).sum::<f64>();
                for (y, sy) in [(0, -1.0), (1, 1.0)] {
                    for b in 0..6 {
                        m[(6 * l.of[x] + a) * size + 6 * l.of[y] + b] += sx * sy * (0..6).map(|q| row[q] * own[y][q][b]).sum::<f64>();
                    }
                }
            }
        }
    }
    for i in 0..parts.len() {
        let all: f64 = (3..6).map(|k| m[(6 * i + k) * (size + 1)]).sum::<f64>().max(1e-9);
        // What nothing holds stays where it is, and so do those that are fixed.
        (0..6).for_each(|k| m[(6 * i + k) * (size + 1)] += if fixed[i] { 1e9 * all } else { SLOW * all });
    }
    let Some(x) = solve(m, r) else { return };
    for (i, pose) in poses.iter_mut().enumerate().filter(|(i, _)| !fixed[*i]) {
        *pose = pose.moved(&std::array::from_fn(|k| x[6 * i + k]), middles[i], parts[i].reach());
    }
}

/// Solves `m` x = `r` for a symmetric `m`, given row by row.
fn solve(mut m: Vec<f64>, mut r: Vec<f64>) -> Option<Vec<f64>> {
    let n = r.len();
    for i in 0..n {
        for j in 0..=i {
            let rest = m[i * n + j] - (0..j).map(|k| m[i * n + k] * m[j * n + k]).sum::<f64>();
            if i == j && rest <= 0.0 {
                return None;
            }
            m[i * n + j] = if i == j { rest.sqrt() } else { rest / m[j * n + j] };
        }
        r[i] = (r[i] - (0..i).map(|k| m[i * n + k] * r[k]).sum::<f64>()) / m[i * n + i];
    }
    for i in (0..n).rev() {
        r[i] = (r[i] - (i + 1..n).map(|k| m[k * n + i] * r[k]).sum::<f64>()) / m[i * n + i];
    }
    Some(r)
}

/// How two scans meet: how many spots lie near the other one and how many right on it, and how
/// far apart all of those near are together.
struct Met {
    near: usize,
    right: usize,
    sum: f64,
}

fn judge(skins: &[[Option<Skin>; 2]], links: &[Link], poses: &[Pose]) -> Vec<Met> {
    links.par_iter().map(|l| {
        let (mut right, mut sum) = (0, 0.0);
        let near = meet(skins, l, &poses[l.of[0]].inverse().after(&poses[l.of[1]]), NEAR, |_, _, off| {
            right += usize::from(off.abs() < RIGHT);
            sum += off.abs();
        });
        Met { near, right, sum }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::said::Mark;
    use crate::both::tests::{block, off, round, row, two};
    use crate::depth::rotation;

    /// Blocks of different sizes in a long row.
    fn long(p: Vec3) -> f64 {
        (0..10).map(|i| {
            let (i, k) = (f64::from(i), f64::from(i * 7 % 5));
            block(p, [-90.0 + 70.0 * i, -8.0 - 4.0 * k, 12.0 * k - 30.0], [10.0 + 3.0 * k, 8.0 + 4.0 * k, 24.0 - 3.0 * k])
        }).fold(f64::INFINITY, f64::min)
    }

    #[test]
    fn only_what_lies_close_together_is_good_news() {
        let names = ["a".to_string(), "b".into()];
        let mark = |better: bool, after: f64, with: [Vec<usize>; 2]| {
            let scans = with.map(|with| One { apart: after, with }).into();
            Settled { poses: vec![Pose::default(); 2], scans, before: 0.6, after, better }.say(&names).mark
        };
        let both = || [vec![1], vec![0]];
        assert_eq!([mark(true, 0.1, both()), mark(false, 0.1, both())], [Mark::Good; 2]);
        // Where no better place is found it can still be the wrong one.
        assert_eq!([mark(true, 0.49, both()), mark(false, 0.49, both()), mark(false, 0.1, [vec![], vec![]])], [Mark::Look; 3]);
    }

    #[test]
    fn errors_along_a_row_do_not_add_up() {
        let scans = std::env::temp_dir().join(format!("einstar-settle-row-{}", std::process::id()));
        let (dirs, spaces) = row(&scans, long, 4, 130.0);
        // Each was laid on the one before, always a little off the same way.
        let (mut lies, mut drift) = (Vec::new(), Pose::default());
        for (k, space) in spaces.iter().enumerate() {
            lies.push(drift.after(&space.inverse()));
            let about = [130.0 * k as f64 + 65.0, 0.0, 0.0];
            drift = drift.moved(&[0.4, 0.6, -0.5, 0.5, -0.4, 0.6], drift.apply(about), 100.0);
        }
        let given: Vec<(&Path, Pose)> = dirs.iter().map(|d| d.as_path()).zip(lies.iter().copied()).collect();
        let began = std::time::Instant::now();
        let mut shares = Vec::new();
        let all = together(&given, &mut |_, share| { shares.push(share); true }).unwrap();
        let took = began.elapsed();
        let stopped = together(&given[..2], &mut |what, _| what != "Settling the scans").err();
        std::fs::remove_dir_all(&scans).unwrap();
        // A place on the far end as the last one has it, from where it is in the first.
        let end = [3.0 * 130.0 + 60.0, -20.0, 20.0];
        let far = |poses: &[Pose]| distance(poses[0].after(&spaces[0]).apply(end), poses[3].after(&spaces[3]).apply(end));
        let names: Vec<String> = (1..5).map(|i| format!("Part {i}")).collect();
        println!("the end {:.2} mm off before, {:.2} after, in {took:.1?}. {}", far(&lies), far(&all.poses), all.say(&names));
        println!("{}. {}", all.say_of(0, &names), all.say_of(1, &names));
        assert!(far(&lies) > 3.0 && far(&all.poses) < 0.25 && all.better && all.after < 0.1 && all.before > all.after);
        assert!(all.poses[0].distance(&lies[0]).0 < 1e-9 && all.scans.iter().all(|s| !s.with.is_empty()));
        assert!(shares.is_sorted() && stopped.as_deref() == Some(STOPPED));
    }

    /// Round a ring each scan is laid on the one before, and the last one has to meet the first.
    #[test]
    fn a_ring_closes() {
        const COUNT: usize = 16;
        let ring = |p: Vec3| -> f64 {
            (0..40).map(|i| {
                let (turn, k) = (f64::from(i) * 9f64.to_radians(), f64::from(i * 7 % 5));
                block(p, [400.0 * turn.cos(), -8.0 - 4.0 * k, 400.0 * turn.sin()], [10.0 + 3.0 * k, 8.0 + 4.0 * k, 24.0 - 3.0 * k])
            }).fold(f64::INFINITY, f64::min)
        };
        let middle = |k: usize| { let turn = k as f64 * std::f64::consts::TAU / COUNT as f64; [400.0 * turn.cos(), 0.0, 400.0 * turn.sin()] };
        let scans = std::env::temp_dir().join(format!("einstar-settle-ring-{}", std::process::id()));
        let (dirs, spaces) = round(&scans, ring, &(0..COUNT).map(middle).collect::<Vec<_>>());
        let (mut lies, mut drift) = (Vec::new(), Pose::default());
        for (k, space) in spaces.iter().enumerate() {
            lies.push(drift.after(&space.inverse()));
            drift = drift.moved(&[0.4, 0.6, -0.5, 0.5, -0.4, 0.6], drift.apply(middle(k)), 100.0);
        }
        let given: Vec<(&Path, Pose)> = dirs.iter().map(|d| d.as_path()).zip(lies.iter().copied()).collect();
        let began = std::time::Instant::now();
        let mut shares = Vec::new();
        let all = together(&given, &mut |_, share| { shares.push(share); true }).unwrap();
        let took = began.elapsed();
        std::fs::remove_dir_all(&scans).unwrap();
        // How far each is from where it belongs, as the first one has it.
        let far = |poses: &[Pose]| (0..COUNT).map(|k| distance(poses[0].after(&spaces[0]).apply(middle(k)), poses[k].after(&spaces[k]).apply(middle(k)))).fold(0.0, f64::max);
        let names: Vec<String> = (1..=COUNT).map(|i| format!("Part {i}")).collect();
        println!("{:.2} mm off before, {:.2} after, in {took:.1?}. {}", far(&lies), far(&all.poses), all.say(&names));
        assert!(far(&lies) > 20.0 && far(&all.poses) < 0.4 && all.scans[0].with.contains(&(COUNT - 1)) && shares.is_sorted());
    }

    /// An object that was turned over, and a scan of something else far away.
    #[test]
    fn a_turned_object_counts_without_its_table() {
        let scans = std::env::temp_dir().join(format!("einstar-settle-turned-{}", std::process::id()));
        let [a, b] = two(&scans, "thing");
        let (c, _) = row(&scans, long, 1, 0.0);
        let found = match crate::both::place(&a, &b, None, &mut |_, _| true).unwrap() {
            crate::both::Laid::Sure(p) => p.pose,
            crate::both::Laid::Unsure(a) => panic!("{}", a.why),
        };
        let bent = Pose { r: crate::calibration::matmul(&rotation([0.01, -0.008, 0.01]), &found.r), ..found };
        let middle = found.inverse().apply([4100.0, 4040.0, 3993.0]);
        // Turned about the object, and a little aside.
        let (is, was) = (bent.apply(middle), found.apply(middle));
        let bent = Pose { t: std::array::from_fn(|k| bent.t[k] + was[k] - is[k] + [0.8, -0.6, 0.7][k]), ..bent };
        let away = Pose { t: [9000.0, 0.0, 0.0], ..Pose::default() };
        let parts = [&a, &b].map(|d| Part::read(d, &mut |_, _| true).unwrap());
        let link = meeting(&parts, &skins(&parts, LEVELS[0].0), &[Pose::default(), bent]);
        assert!(link.len() == 1 && link[0].object, "{}", link.len());
        let all = together(&[(&a, Pose::default()), (&b, bent), (&c[0], away)], &mut |_, _| true).unwrap();
        std::fs::remove_dir_all(&scans).unwrap();
        let names = ["Top", "Bottom", "Other"].map(String::from);
        let aside = [0, 1, 2].map(|k| all.poses[1].apply(middle)[k] - was[k]);
        println!("place: {:.2} off; {:.2} mm off before, {:.2} after, {aside:.2?}. {}", off(&found, 30.0, 46.0), off(&bent, 30.0, 46.0), off(&all.poses[1], 30.0, 46.0), all.say(&names));
        assert!(off(&bent, 30.0, 46.0) > 1.0 && off(&all.poses[1], 30.0, 46.0) < 0.3);
        assert!(all.scans[2].with.is_empty() && all.poses[2].distance(&away).0 < 1e-9 && all.say(&names).contains("Other has no surface"));
    }
}
