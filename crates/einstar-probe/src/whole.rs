//! Makes one scan of all scans of a project that are in place: the frames of each, laid where
//! that one lies, without what was cut away in it. Those scans stay as they are.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::calibration::Vec3;
use crate::exstar;
use crate::finish::Finish;
use crate::frames::{self, Frame, Notes, Recording};
use crate::markers::Ticked;
use crate::project::Lies;
use crate::refine::{spread, Progress, STOPPED};
use crate::scan::RANGE;
use crate::track::{Pose, Surface};
use crate::volume::GRID;

struct Part {
    recording: Recording,
    notes: Notes,
    /// Where its frames are in its own space.
    poses: Vec<Option<Pose>>,
    /// From there to the project's.
    lies: Pose,
    finish: Finish,
    /// What is lower than this when it is upright was left out.
    low: Option<f64>,
}

impl Part {
    fn open(dir: &Path, lies: Pose) -> Result<Self, String> {
        // As every job that reads a scan from its folder: what the disk refused must not go missing silently.
        crate::frames::whole(dir)?;
        let (recording, notes) = (Recording::open(dir)?, Notes::load(dir)?);
        let finish = Finish::from_json(&notes.finish);
        let low = finish.floor(notes.spacing.unwrap_or(1.0), notes.level.is_some_and(|l| l.1));
        Ok(Part { poses: recording.poses(&notes), recording, lies, low, finish, notes })
    }

    fn range(&self) -> [f64; 2] {
        self.notes.range.unwrap_or(RANGE)
    }

    fn surface(&self, frame: &Frame) -> Surface {
        Surface::new(&frame.depth, frame.size, frame.lens, self.range(), 1)
    }

    /// Tells what stays of a frame taken from `pose`, by places in its view; none if all does.
    fn keeps(&self, pose: &Pose) -> Option<impl Fn(Vec3) -> bool + '_> {
        let stands = self.notes.level.map(|l| l.0).unwrap_or_default().after(pose);
        (self.low.is_some() || !self.finish.cuts.is_empty()).then_some(move |p| {
            let at = stands.apply(p);
            self.low.is_none_or(|low| at[2] > low) && !self.finish.cuts.iter().any(|c| c.hides(at))
        })
    }
}

/// From where to where all of it reaches, without what was hardly ever seen.
fn bounds(parts: &[Part], progress: Progress) -> Result<[[f64; 2]; 3], String> {
    /// So many frames of each tell it, looked at in cubes of so many mm.
    const FRAMES: usize = 200;
    const SIDE: f64 = 20.0;
    let mut cubes: HashMap<[i32; 3], u32> = HashMap::new();
    for (k, part) in parts.iter().enumerate() {
        if !progress("Reading the scans", k as f64 / parts.len() as f64) {
            return Err(STOPPED.into());
        }
        let placed: Vec<(usize, Pose)> = part.poses.iter().enumerate().filter_map(|(i, p)| Some((i, (*p)?))).collect();
        let some: Vec<_> = placed.iter().step_by(placed.len().div_ceil(FRAMES).max(1)).collect();
        for seen in spread(some.len(), |n| {
            let (i, pose) = some[n];
            let (keeps, there) = (part.keeps(pose), part.lies.after(pose));
            let samples = part.surface(&part.recording.read(*i)?).samples(8);
            Ok::<_, String>(samples.into_iter().filter(|s| keeps.as_ref().is_none_or(|k| k(s.0))).map(|s| there.apply(s.0).map(|v| (v / SIDE).floor() as i32)).collect::<Vec<_>>())
        }) {
            seen?.into_iter().for_each(|c| *cubes.entry(c).or_default() += 1);
        }
    }
    let seen = cubes.into_iter().filter(|c| c.1 > 10).map(|c| c.0);
    let all = seen.fold([[f64::INFINITY, f64::NEG_INFINITY]; 3], |m, c| std::array::from_fn(|k| [m[k][0].min(f64::from(c[k]) * SIDE), m[k][1].max(f64::from(c[k] + 1) * SIDE)]));
    if all[0][0] < all[0][1] { Ok(all) } else { Err("There is no surface in these scans".into()) }
}

/// Writes a new scan into the folder `into`, of these ones and where each lies there. Returns it
/// and how many frames it has.
pub fn gather(scans: &[(PathBuf, Lies)], into: &Path, progress: Progress) -> Result<(PathBuf, usize), String> {
    let parts = scans.iter().map(|(dir, l)| Part::open(dir, l.pose)).collect::<Result<Vec<_>, _>>()?;
    let bounds = bounds(&parts, progress)?;
    // All of it has to fit into the grid, with some room around it to go on.
    let side = bounds.iter().map(|b| b[1] - b[0]).fold(0.0, f64::max) * 1.05 + 20.0;
    let steps = (GRID - 1) as f64;
    let finest = |of: fn(&Notes) -> f64| parts.iter().map(|p| of(&p.notes)).fold(f64::INFINITY, f64::min).max((side / steps * 10.0).ceil() / 10.0);
    let spacing = finest(|n| n.spacing.unwrap_or(1.0));
    // Opening it tries this first, as with each of them.
    let wanted = Some(finest(Notes::detail)).filter(|w| *w < spacing);
    let middle = Pose { t: std::array::from_fn(|k| (spacing * steps - bounds[k][0] - bounds[k][1]) / 2.0), ..Pose::default() };

    let all: Vec<(&Part, usize, Pose)> = parts.iter().flat_map(|part| part.poses.iter().enumerate().filter_map(move |(i, p)| Some((part, i, (*p)?)))).collect();
    let make = |n: usize| -> Result<Option<Frame>, String> {
        let (part, i, pose) = &all[n];
        let mut frame = part.recording.read(*i)?;
        if let Some(keeps) = part.keeps(pose) {
            let (surface, [f, cx, cy], w) = (part.surface(&frame), frame.lens, frame.size.0);
            let mut some = false;
            for (k, (z, far)) in frame.depth.iter_mut().zip(&surface.depth).enumerate() {
                let far = f64::from(*far);
                let stays = far > 0.0 && keeps([((k % w) as f64 - cx) * far / f, ((k / w) as f64 - cy) * far / f, far]);
                *z *= u16::from(stays);
                some |= stays;
            }
            if !some {
                return Ok(None);
            }
        }
        Ok(Some(Frame { id: n as u32, run: 0, pose: Some(middle.after(&part.lies).after(pose).cleaned()), ..frame }))
    };
    let mut markers = parts[0].notes.markers.clone().unwrap_or_else(Ticked::all);
    parts[1..].iter().for_each(|p| markers.also(&p.notes.markers.clone().unwrap_or_else(Ticked::all)));
    let range = parts.iter().map(Part::range).reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]);
    let mut frames = 0;
    let notes = |recording: &Recording| {
        frames = recording.len();
        let poses = recording.poses(&Notes::default());
        // It stands as the first one does, and where a person has put that: its table is at height 0
        // only as the program levelled it. Without such a one it is looked for.
        let mut finish = Default::default();
        let level = match scans.iter().position(|(_, l)| l.how == "first") {
            Some(k) => match parts[k].notes.level {
                Some((level, table)) => {
                    let placing = parts[k].finish.placing.clone();
                    if !placing.none() {
                        finish = Finish { placing, ..Finish::default() }.json();
                    }
                    (level.after(&parts[k].lies.inverse()).after(&middle.inverse()), table && parts[k].low.is_none())
                }
                // The project's space stands as that one did.
                None => (middle.inverse(), false),
            },
            None => (exstar::stand(recording, &poses)?.0, false),
        };
        Ok(Notes { finish, spacing: Some(spacing), wanted, further: wanted.is_some(), range, level: Some(level), markers: Some(markers), poses, ..Notes::default() })
    };
    let dir = frames::write(into, &format!("{} joined", frames::time_name()), all.len(), make, notes, &mut |share| progress("Writing the scan", share))?;
    Ok((dir, frames))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{both, placing};

    #[test]
    fn it_stands_where_the_first_one_was_put() {
        let p = std::env::temp_dir().join(format!("einstar-whole-{}", std::process::id()));
        let (dirs, (fit, _)) = both::tests::parts(&p, |p| p.iter().map(|v| v * v).sum::<f64>().sqrt() - 30.0, true);
        let place = placing::turn(0, 90.0, [5.0; 3]).after(&placing::shift([0.0, 40.0, 300.0]));
        let mut notes = Notes::load(&dirs[0]).unwrap();
        let mut finish = Finish::from_json(&notes.finish);
        finish.placing.put("Moved", place);
        notes.finish = finish.json();
        notes.save(&dirs[0]).unwrap();
        let (base, old) = (notes.level.unwrap().0, Recording::open(&dirs[0]).unwrap().poses(&notes)[0].unwrap());
        // It may have been moved before or after the others were laid on it.
        for first in [notes.stands(), base] {
            let lies = |pose: Pose, how: &str| Lies { pose, how: how.into(), to: None, overlap: 0.5, apart: 0.0, say: None };
            let scans = [(dirs[0].clone(), lies(first, "first")), (dirs[1].clone(), lies(first.after(&fit), "shape"))];
            let (dir, _) = gather(&scans, &p, &mut |_, _| true).unwrap();
            let new = Notes::load(&dir).unwrap();
            let at = Recording::open(&dir).unwrap().poses(&new)[0].unwrap();
            let same = |a: Pose, b: Pose| { let (mm, degrees) = a.distance(&b); mm < 1e-3 && degrees < 1e-3 };
            let (level, table) = new.level.unwrap();
            assert!(table && same(level.after(&at), base.after(&old)), "its table is not at height 0");
            assert!(same(new.stands().after(&at), place.after(&base).after(&old)));
        }
        std::fs::remove_dir_all(&p).unwrap();
    }
}
