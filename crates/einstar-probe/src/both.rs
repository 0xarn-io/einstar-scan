//! Makes one scan out of two of the same object, as after turning it over: finds how they
//! lie to each other, refines all frames together and leaves out what the object stood on.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::align;
use crate::calibration::{mul, transpose, Vec3};
use crate::exstar;
use crate::finish::Finish;
use crate::frames::{self, Frame, Notes, Recording};
use crate::markers::Ticked;
use crate::mesh::{folded, Mesh};
use crate::parts::{next_version, Model, ASIDE};
use crate::planes::{cross, normalize};
use crate::project;
use crate::refine::{between, together, Half, Progress, STOPPED};
use crate::same;
use crate::scan::RANGE;
use crate::shape::{Fit, Pair};
use crate::stickers::Board;
use crate::thing::{Dot, Thing};
use crate::track::{solve_rigid, Pose, Surface};
use crate::volume::GRID;

/// Ways to lay them together that fit this much as well as the best one could be meant, too.
const ALIKE: f64 = 0.7;
/// So do those where what is near each other lies together this much as well.
const CLEAN: f64 = 0.85;
/// What fits by its markers still has to look right, but far less has to lie together.
const SOME: f64 = 0.01;

/// How the second scan is laid on the first one.
#[derive(Clone, Debug)]
pub enum Place {
    /// As it fits, if there is no doubt.
    Found,
    /// The same, but only by the numbered tags, by the plain stickers or by the surfaces.
    Tags,
    Stickers,
    Shape,
    /// One of the ways `tell` tells: takes the second model as saved to the first.
    At(Pose),
    /// The same places on both, in their models as saved.
    Points(Vec<(Vec3, Vec3)>),
    /// What `place` gave: takes the second scan's own space to the first one's.
    Own(Pose),
}

/// How two scans can lie together.
pub struct Ways {
    /// From the second scan's space to the first one's, the most likely first.
    pub fits: Vec<Fit>,
    pub how: &'static str,
    /// Why it is not sure, if so.
    pub doubt: Option<&'static str>,
}

/// A saved scan with its object.
pub struct Side {
    pub recording: Recording,
    pub notes: Notes,
    pub thing: Thing,
}

impl Side {
    fn open(dir: &Path, progress: Progress) -> Result<Self, String> {
        crate::frames::whole(dir)?;
        let (recording, notes) = (Recording::open(dir)?, Notes::load(dir)?);
        let thing = Thing::of(&recording, &notes, progress)?;
        Ok(Side { recording, notes, thing })
    }

    pub fn level(&self) -> Pose {
        self.notes.stands()
    }

    fn markers(&self) -> Ticked {
        self.notes.markers.clone().unwrap_or_else(Ticked::all)
    }

    /// The stickers and tags on the object.
    fn board(&self, progress: Progress) -> Result<Board, String> {
        same::learn(&self.recording, &self.notes, Some(&self.thing), progress)
    }
}

/// Two scans that need someone to say how they fit.
#[derive(Clone)]
pub struct Adding {
    pub first: PathBuf,
    pub second: PathBuf,
    /// Only the place of the second one is looked for; no new scan is made.
    pub putting: bool,
    /// How each of them stands in the drawings, which the places chosen on them go by.
    pub levels: [Pose; 2],
    /// Why they could not be put together.
    pub why: String,
    /// They take the second model as saved to the first one; then the share that lies together
    /// and how far apart that is, in mm.
    pub ways: Vec<(Pose, f64, f64)>,
    /// Both objects laid together in each of the ways, then the first and the second one alone.
    pub models: Vec<Arc<Model>>,
    /// Which of them is drawn.
    pub look: usize,
}

impl Adding {
    /// Draws one of the ways, by its number, or `this` scan or the `other` one.
    pub fn show(&mut self, which: &str) -> bool {
        let n = self.ways.len();
        let look = match which {
            "this" => Some(n),
            "other" => Some(n + 1),
            way => way.parse().ok().filter(|&i| i < n),
        };
        self.look = look.unwrap_or(self.look);
        look.is_some()
    }

    pub fn json(&self) -> Value {
        let n = self.ways.len();
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        json!({
            "first": project::full_name(&self.first), "other": project::full_name(&self.second), "putting": self.putting, "why": self.why,
            "step": if self.look < n { "way" } else { "points" },
            "look": if self.look < n { json!(self.look) } else { json!(["this", "other"][self.look - n]) },
            "ways": self.ways.iter().map(|w| json!({ "overlap": round(w.1), "apart_mm": round(w.2) })).collect::<Vec<_>>(),
        })
    }
}

/// What came of adding a scan to another one.
pub enum Added {
    Joined(PathBuf, Value),
    Unsure(Box<Adding>),
}

/// Where a scan lies on another one.
pub struct Placed {
    /// Takes the second scan's own space, which its frames are in, to the first one's.
    pub pose: Pose,
    /// By `tags`, `stickers` or `shape`, or `chosen` by someone.
    pub how: &'static str,
    /// The share that lies together, and how far apart that is, in mm.
    pub overlap: f64,
    pub apart: f64,
    /// To choose between places against several scans: the higher, the surer.
    pub rank: f64,
    /// How well it fits, in a sentence or two for whoever asked.
    pub say: String,
}

pub enum Laid {
    Sure(Placed),
    Unsure(Box<Adding>),
}

/// Finds how the second scan lies on the first one and writes nothing. Unlike for `add`, the
/// two need not show the same object: they may be parts of something big, too.
pub fn place(first: &Path, second: &Path, told: Option<&(Place, [Pose; 2])>, progress: Progress) -> Result<Laid, String> {
    differ(first, second)?;
    align::place(first, second, told, progress)
}

/// Makes a new scan of both if it is sure how they fit, or else what someone needs to tell.
/// `told` is what they did tell, and how the two stood then.
pub fn add(first: &Path, second: &Path, told: Option<&(Place, [Pose; 2])>, scans: &Path, progress: Progress) -> Result<Added, String> {
    if let Some((place @ Place::Own(_), _)) = told {
        return join(first, second, place, scans, progress).map(|(dir, told)| Added::Joined(dir, told));
    }
    let (one, other) = open(first, second, progress)?;
    if let Some((place, levels)) = told {
        return lay(&one, &other, place, *levels, scans, progress).map(|(dir, told)| Added::Joined(dir, told));
    }
    let found = ways(&one, &other, progress)?;
    let why = match found.doubt {
        Some(doubt) => doubt.into(),
        // Someone may still see how they fit where this cannot.
        None => match finish(&one, &other, &found, scans, progress) {
            Ok((dir, told)) => return Ok(Added::Joined(dir, told)),
            Err(e) if e == STOPPED => return Err(e),
            Err(e) => e,
        },
    };
    ask(&one, &other, [first, second], &found, why, progress).map(|a| Added::Unsure(Box::new(a)))
}

/// What someone needs to see to tell how they fit.
pub fn ask(one: &Side, other: &Side, [first, second]: [&Path; 2], found: &Ways, why: String, progress: Progress) -> Result<Adding, String> {
    /// More to choose from helps nobody.
    const MOST: usize = 8;
    let dots = [one, other].map(|s| s.thing.dots(&s.recording, &s.notes, progress));
    let [a, b] = dots;
    let (a, b) = (a?, b?);
    let (stands, laid) = (one.level(), other.level());
    let [this, that] = [one, other].map(|s| s.thing.grain());
    let ways: Vec<(Pose, f64, f64)> = found.fits.iter().take(MOST).map(|f| (shown(one, other, &f.pose), f.near, f.apart)).collect();
    let mut models: Vec<Arc<Model>> = ways.iter().map(|w| drawing(&[(&a, stands, Some([175; 3])), (&b, w.0.after(&laid), Some([70, 130, 230]))], this.max(that))).collect();
    models.extend([drawing(&[(&a, stands, None)], this), drawing(&[(&b, laid, None)], that)]);
    Ok(Adding { first: first.into(), second: second.into(), putting: false, levels: [stands, laid], why, ways, models, look: 0 })
}

/// A saved scan as dots, as it stands on its own.
pub fn look(dir: &Path, progress: Progress) -> Result<Arc<Model>, String> {
    let side = Side::open(dir, progress)?;
    let dots = side.thing.dots(&side.recording, &side.notes, progress)?;
    Ok(drawing(&[(&dots, side.level(), None)], side.thing.grain()))
}

/// Dots as a model to look at, each list with its place and a colour instead of its own. They
/// are `apart`, and drawn so big that they hide the far side, where nobody means to press.
pub fn drawing(lists: &[(&[Dot], Pose, Option<[u8; 3]>)], apart: f64) -> Arc<Model> {
    let points: Vec<([f32; 3], (u32, u32))> = lists.iter().flat_map(|(dots, place, color)| dots.iter().map(move |d| {
        let [r, g, b] = color.unwrap_or_else(|| d.color.map_or([175; 3], |c| c.map(|v| v.round() as u8))).map(u32::from);
        (place.apply(d.at).map(|v| v as f32), (folded(mul(&place.r, d.facing).map(|v| v as f32)), r | g << 8 | b << 16))
    })).collect();
    let (corners, spacing, [low, _]) = exstar::gridded(&points, 2.0 * apart);
    let level = Pose { t: low.map(f64::from), ..Pose::default() };
    Arc::new(Model::finished(Mesh { corners, triangles: Vec::new() }, spacing, level, ASIDE + next_version()))
}

/// How the second of two saved scans can lie on the first one.
pub fn fit(first: &Path, second: &Path, progress: Progress) -> Result<Value, String> {
    let (one, other) = (Side::open(first, progress)?, Side::open(second, progress)?);
    Ok(tell(&one, &other, &ways(&one, &other, progress)?))
}

fn ways(first: &Side, second: &Side, progress: Progress) -> Result<Ways, String> {
    let (one, other) = (first.board(progress)?, second.board(progress)?);
    if !progress("Finding how they fit", 0.0) {
        return Err(STOPPED.into());
    }
    let pair = Pair::new(&first.thing, &second.thing);
    let tags = other.within(&one);
    if let Some((pose, ..)) = tags.filter(|t| t.1 > 1) {
        // The tags were read well if the surfaces lie together then.
        if let Some(fit) = pair.at(pose, 2.0).filter(|f| f.tight > SOME && f.against < 0.15) {
            return Ok(Ways { fits: vec![fit], how: "tags", doubt: None });
        }
    }
    // One tag alone is no proof, it may have been moved.
    let plain: Vec<_> = other.known().into_iter().filter(|s| s.code.is_none()).collect();
    let dots = one.recognise(&plain).and_then(|(pose, _)| pair.at(pose, 2.0)).filter(|f| f.tight > 5.0 * SOME && f.against < 0.05);
    if let Some(fit) = dots {
        return Ok(Ways { fits: vec![fit], how: "stickers", doubt: None });
    }
    let found = by_shape(&pair, [&first.thing, &second.thing], tags.map(|t| t.0));
    if !progress("Finding how they fit", 1.0) {
        return Err(STOPPED.into());
    }
    Ok(found)
}

/// By the surfaces alone. Where only one tag says it, `tag`, that decides between ways that fit.
pub fn by_shape(pair: &Pair, things: [&Thing; 2], tag: Option<Pose>) -> Ways {
    let fits = pair.places();
    // No reason to give up: someone may still see how they fit.
    let best = fits.first().map_or(Some("The two scans have nothing in common"), Fit::doubt);
    if let Some(doubt) = things[0].doubt().or(things[1].doubt()).or(best) {
        return Ways { fits: Vec::new(), how: "shape", doubt: Some(doubt) };
    }
    let mut fits = alike(fits);
    fits.retain(|f| f.doubt().is_none());
    // One tag may have been moved, but not to where the shape fits by chance.
    if let (true, Some(pose)) = (fits.len() > 1, tag) {
        let by_tag = fits.iter().position(|f| pair.between(&f.pose, &pose) < 10.0);
        if let Some(i) = by_tag {
            return Ways { fits: vec![fits[i]], how: "tags", doubt: None };
        }
    }
    let doubt = (fits.len() > 1).then_some("They fit in more than one way");
    Ways { fits, how: "shape", doubt }
}

/// Those that fit about as well as the first one, which has to be the best. Another way with
/// less in common can still be the right one, when it is as clean: both sides of an object may
/// look the same.
pub fn alike(mut fits: Vec<Fit>) -> Vec<Fit> {
    let Some((least, clean)) = fits.first().map(|best| (ALIKE * best.score(), CLEAN * best.clean())) else { return fits };
    fits.retain(|f| f.score() > least || f.clean() > clean);
    fits
}

/// The place by which the second ones of these points come to lie on the first ones.
pub fn by_points(points: &[(Vec3, Vec3)]) -> Result<Pose, String> {
    let minus = |a: Vec3, b: Vec3| -> Vec3 { std::array::from_fn(|k| a[k] - b[k]) };
    let size = |v: Vec3| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    // Seen from three points: the first one's place and the directions to the others.
    let frame = |p: [Vec3; 3]| -> Option<Pose> {
        let (u, v) = (minus(p[1], p[0]), minus(p[2], p[0]));
        let n = cross(u, v);
        // Nearly in a line they leave open how it is turned.
        let longest = size(u).max(size(v)).max(size(minus(p[2], p[1])));
        (size(n) > 0.1 * longest * longest && size(n) > 25.0).then(|| {
            let (x, z) = (normalize(u), normalize(n));
            Pose { r: transpose(&[x, cross(z, x), z]), t: p[0] }
        })
    };
    // The three that span the most.
    let span = |p: [usize; 3]| size(cross(minus(points[p[1]].0, points[p[0]].0), minus(points[p[2]].0, points[p[0]].0)));
    let n = points.len();
    let threes = (0..n).flat_map(|i| (i + 1..n).flat_map(move |j| (j + 1..n).map(move |k| [i, j, k])));
    let best = threes.max_by(|a, b| span(*a).total_cmp(&span(*b))).ok_or("Three places on both are needed")?;
    let [a, b, c] = best.map(|i| points[i]);
    let line = "The three places lie nearly in a line. Choose ones further apart";
    let (to, from) = (frame([a.0, b.0, c.0]).ok_or(line)?, frame([a.1, b.1, c.1]).ok_or(line)?);
    let pairs: Vec<(Vec3, Vec3)> = points.iter().map(|p| (p.1, p.0)).collect();
    let mut pose = to.after(&from.inverse());
    for _ in 0..5 {
        pose = solve_rigid(&pairs, pose).unwrap_or(pose);
    }
    let off = pairs.iter().map(|p| size(minus(pose.apply(p.0), p.1))).fold(0.0, f64::max);
    if off > 12.0 { Err("The places do not match. Choose the same ones on both, in the same order".into()) } else { Ok(pose) }
}

/// A place between the models as they are saved, which is as they stand.
fn shown(first: &Side, second: &Side, pose: &Pose) -> Pose {
    first.level().after(pose).after(&second.level().inverse())
}

/// What a fit looks like to whoever asked.
fn tell(first: &Side, second: &Side, ways: &Ways) -> Value {
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    json!({
        "sure": ways.doubt.is_none(), "how": ways.how, "why": ways.doubt,
        "ways": ways.fits.iter().map(|f| json!({ "place": shown(first, second, &f.pose).columns(), "overlap": round(f.near), "apart_mm": round(f.apart) })).collect::<Vec<_>>(),
    })
}

fn differ(first: &Path, second: &Path) -> Result<(), String> {
    let same = first.canonicalize().is_ok_and(|a| second.canonicalize().is_ok_and(|b| a == b));
    if same { Err("Two different scans are needed".into()) } else { Ok(()) }
}

fn open(first: &Path, second: &Path, progress: Progress) -> Result<(Side, Side), String> {
    differ(first, second)?;
    Ok((Side::open(first, progress)?, Side::open(second, progress)?))
}

/// Makes a new scan of both. The two stay as they are.
pub fn join(first: &Path, second: &Path, place: &Place, scans: &Path, progress: Progress) -> Result<(PathBuf, Value), String> {
    if let Place::Own(pose) = place {
        // Where nothing was moved in between, all of both belongs into the new one.
        differ(first, second)?;
        let (one, other, found) = align::laid(first, second, *pose, progress)?;
        return finish(&one, &other, &found, scans, progress);
    }
    let (one, other) = open(first, second, progress)?;
    lay(&one, &other, place, [one.level(), other.level()], scans, progress)
}

/// The same with both read, and with how they stood when the place was chosen.
fn lay(one: &Side, other: &Side, place: &Place, levels: [Pose; 2], scans: &Path, progress: Progress) -> Result<(PathBuf, Value), String> {
    let found = chosen(one, other, place, levels, progress)?;
    if let Some(doubt) = found.doubt {
        return Err(doubt.into());
    }
    finish(one, other, &found, scans, progress)
}

/// How they lie together by what someone told, settled on the surfaces.
fn chosen(one: &Side, other: &Side, place: &Place, [a, b]: [Pose; 2], progress: Progress) -> Result<Ways, String> {
    let a = a.inverse();
    let given = match place {
        Place::Found | Place::Tags | Place::Stickers | Place::Shape => None,
        Place::At(pose) => Some((a.after(pose).after(&b), 2.0)),
        Place::Own(pose) => Some((*pose, 2.0)),
        Place::Points(points) => Some((by_points(&points.iter().map(|p| (a.apply(p.0), b.inverse().apply(p.1))).collect::<Vec<_>>())?, 6.0)),
    };
    let Some((pose, off)) = given else { return ways(one, other, progress) };
    let fit = Pair::new(&one.thing, &other.thing).at(pose, off).filter(|f| f.tight > SOME && f.against < 0.3 && f.pose.distance(&pose).1 < 20.0);
    Ok(Ways { fits: vec![fit.ok_or("The two scans do not lie on each other there")?], how: "chosen", doubt: None })
}

fn finish(one: &Side, other: &Side, found: &Ways, scans: &Path, progress: Progress) -> Result<(PathBuf, Value), String> {
    let (dir, seam, frames) = write(one, other, &found.fits[0].pose, scans, progress)?;
    Ok((dir.clone(), json!({ "scan": dir, "fit": tell(one, other, found), "frames": frames, "apart_before_mm": seam[0], "apart_after_mm": seam[1] })))
}

/// Refines both together, with the second one laid on the first by `fit`, and writes what
/// shows the object into a new scan.
fn write(one: &Side, other: &Side, fit: &Pose, scans: &Path, progress: Progress) -> Result<(PathBuf, [f64; 2], usize), String> {
    let sides = [one, other];
    // Where the frames were when it was found what belongs to the object.
    let old = sides.map(|s| s.recording.poses(&s.notes));
    let own = [0, 1].map(|k: usize| { let old = &old; move |i: usize, surface: &Surface| sides[k].thing.seen(surface, &old[k][i].unwrap_or_default()) });
    let range = |s: &Side| s.notes.range.unwrap_or(RANGE);
    let mut halves = [0, 1].map(|k: usize| Half {
        recording: &sides[k].recording,
        poses: if k == 0 { old[0].clone() } else { old[1].iter().map(|p| p.map(|p| fit.after(&p).cleaned())).collect() },
        range: range(sides[k]),
        markers: sides[k].markers(),
        own: &own[k],
    });
    let seam = together(&mut halves, progress)?.ok_or("The two scans have too little in common to be put together")?;
    let [before, after] = [seam.0, seam.1].map(between);
    // Where next to nothing lies together there is no telling how far apart it is.
    let little = |(_, together): (f64, f64)| together < 0.02;
    if little(seam.1) || !little(seam.0) && after > before + 0.3 {
        return Err("The two scans do not hold together there".into());
    }
    // All of it has to fit into the grid, with some room around it to go on.
    let spots = one.thing.spots.iter().map(|s| s.at).chain(other.thing.spots.iter().map(|s| fit.apply(s.at)));
    let bounds = spots.fold([[f64::INFINITY, f64::NEG_INFINITY]; 3], |m, p| std::array::from_fn(|k| [m[k][0].min(p[k]), m[k][1].max(p[k])]));
    let side = bounds.iter().map(|b| b[1] - b[0]).fold(0.0, f64::max) * 1.05 + 20.0;
    let steps = (GRID - 1) as f64;
    let finest = |of: fn(&Notes) -> f64| sides.iter().map(|s| of(&s.notes)).fold(f64::INFINITY, f64::min).max((side / steps * 10.0).ceil() / 10.0);
    let spacing = finest(|n| n.spacing.unwrap_or(1.0));
    // Opening it tries this first, as with each of the two.
    let wanted = Some(finest(Notes::detail)).filter(|w| *w < spacing);
    let middle = Pose { t: std::array::from_fn(|k| (spacing * steps - bounds[k][0] - bounds[k][1]) / 2.0), ..Pose::default() };

    let all: Vec<(usize, usize, Pose)> = (0..2).flat_map(|k| halves[k].poses.iter().enumerate().filter_map(move |(i, p)| Some((k, i, (*p)?)))).collect();
    let make = |n: usize| -> Result<Option<Frame>, String> {
        let (k, i, pose) = all[n];
        let mut frame = sides[k].recording.read(i)?;
        let surface = Surface::new(&frame.depth, frame.size, frame.lens, range(sides[k]), 1);
        let own = own[k](i, &surface);
        frame.depth.iter_mut().zip(&own).for_each(|(z, own)| *z *= u16::from(*own));
        // Some show only what it stood on.
        Ok(own.iter().any(|o| *o).then(|| Frame { id: n as u32, run: 0, pose: Some(middle.after(&pose).cleaned()), ..frame }))
    };
    let mut markers = one.markers();
    markers.also(&other.markers());
    let mut frames = 0;
    let notes = |recording: &Recording| {
        frames = recording.len();
        let poses = recording.poses(&Notes::default());
        // As it stood in the first one.
        let level = match one.notes.level {
            Some((level, _)) => level.after(&middle.inverse()),
            None => exstar::stand(recording, &poses)?.0,
        };
        // And where it was put.
        let placing = Finish::from_json(&one.notes.finish).placing;
        let finish = if placing.none() || one.notes.level.is_none() { Default::default() } else { Finish { placing, ..Finish::default() }.json() };
        // The table is still there when it was not taken out of the first one.
        let table = one.thing.table.is_none() && one.notes.level.is_some_and(|l| l.1);
        let [a, b] = [range(one), range(other)];
        Ok(Notes { finish, spacing: Some(spacing), wanted, further: wanted.is_some(), range: Some([a[0].min(b[0]), a[1].max(b[1])]), level: Some((level, table)), markers: Some(markers), poses, ..Notes::default() })
    };
    let dir = frames::write(scans, &format!("{} joined", frames::time_name()), all.len(), make, notes, &mut |share| progress("Writing the scan", share))?;
    Ok((dir, [before, after], frames))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::calibration::Camera;
    use crate::depth::{rotation, Live};
    use crate::finish::{Cut, Finish};
    use crate::scan::tests::{look, place, LENS};
    use crate::scan::PICTURE;
    use crate::tags::tests::{code, paint};

    type Shape = fn(Vec3) -> f64;

    pub fn block(p: Vec3, middle: Vec3, half: Vec3) -> f64 {
        let d: Vec3 = std::array::from_fn(|k| (p[k] - middle[k]).abs() - half[k]);
        d.iter().map(|v| v.max(0.0).powi(2)).sum::<f64>().sqrt() + d.iter().copied().fold(f64::NEG_INFINITY, f64::max).min(0.0)
    }

    fn ball(p: Vec3, middle: Vec3, r: f64) -> f64 {
        (0..3).map(|k| (p[k] - middle[k]).powi(2)).sum::<f64>().sqrt() - r
    }

    /// A plate with other things on its two sides. y points down.
    fn thing(p: Vec3) -> f64 {
        let on = block(p, [28.0, -28.0, 10.0], [12.0, 18.0, 12.0]).min(ball(p, [-25.0, -18.0, -8.0], 14.0));
        let under = ball(p, [-20.0, 18.0, 12.0], 12.0).min(block(p, [15.0, 20.0, -10.0], [8.0, 10.0, 14.0]));
        block(p, [0.0; 3], [45.0, 15.0, 28.0]).min(on).min(under)
    }

    /// Looks the same turned round.
    fn brick(p: Vec3) -> f64 {
        block(p, [0.0; 3], [45.0, 20.0, 28.0])
    }

    fn other(p: Vec3) -> f64 {
        block(p, [0.0; 3], [20.0, 30.0, 20.0]).min(ball(p, [0.0, -35.0, 0.0], 18.0))
    }

    /// The colour picture, with tags on the side of a `brick`: which ones, and how far along.
    fn tagged(at: &Pose, lies: &Pose, tags: &[(u8, f64)], seed: u32) -> Vec<u8> {
        let (f, cx, cy) = (500.0, 319.75, 255.75);
        crate::refine::spread(PICTURE.1, |row| {
            (0..PICTURE.0).flat_map(|col| {
                let sum: f64 = (0..4).map(|k| {
                    let (x, y) = (col as f64 + f64::from(k % 2) * 0.5 - 0.25, row as f64 + f64::from(k / 2) * 0.5 - 0.25);
                    // Where the way meets the side the tags are on.
                    let back = lies.inverse();
                    let (from, way) = (back.apply(at.t), mul(&back.r, mul(&at.r, [(x - cx) / f, (y - cy) / f, 1.0])));
                    let far = (28.0 - from[2]) / way[2];
                    let on = [from[0] + far * way[0], from[1] + far * way[1]];
                    if way[2] >= 0.0 || far < 0.0 || on[0].abs() > 45.0 || on[1].abs() > 20.0 {
                        return 90.0;
                    }
                    for &(id, x) in tags {
                        if let Some(white) = paint(code(id.into()), [(x - on[0]) / 24.0 + 0.5, on[1] / 24.0 + 0.5]) {
                            return if white { 170.0 } else { 18.0 };
                        }
                    }
                    90.0
                }).sum();
                let noise = ((seed * 7919 + (row * PICTURE.0 + col) as u32).wrapping_mul(1_664_525) >> 16) % 5;
                [(sum / 4.0 + f64::from(noise)) as u8; 3]
            }).collect::<Vec<u8>>()
        }).concat()
    }

    /// Saves a scan, in a space of its own, of something lying on a table like this.
    fn save(scans: &Path, name: &str, shape: Shape, lies: &Pose, tags: &[(u8, f64)], space: &Pose) -> PathBuf {
        const FRAMES: usize = 24;
        let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let back = lies.inverse();
        let make = |i: usize| {
            let at = place(i as f64 * 360.0 / FRAMES as f64);
            let depth = look(&at, 100.0, i as u32, |p| (-p[1]).min(shape(back.apply(p))));
            Ok(Some(Frame { id: i as u32, run: 0, pose: Some(space.after(&at)), lens: LENS, camera: camera.clone(), size: Live::SIZE, depth, color: (!tags.is_empty()).then(|| tagged(&at, lies, tags, i as u32)), stickers: Vec::new() }))
        };
        // Up is up there, and the table at height 0.
        let up = Pose { r: [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]], t: [0.0; 3] };
        let notes = Notes { spacing: Some(1.0), level: Some((up.after(&space.inverse()), true)), markers: Some(Ticked::all()), ..Notes::default() };
        frames::write(scans, name, FRAMES, make, |_| Ok(notes), &mut |_| true).unwrap()
    }

    /// As it stands first, and turned over.
    fn lying(low: f64, high: f64) -> [Pose; 2] {
        let over = crate::calibration::matmul(&rotation([0.0, 0.7, 0.0]), &rotation([0.0, 0.0, std::f64::consts::PI]));
        [Pose { t: [4.0, -low, 3.0], ..Pose::default() }, Pose { r: over, t: [-6.0, -high, 2.0] }]
    }

    fn spaces() -> [Pose; 2] {
        [Pose { r: rotation([0.3, 0.2, -1.0]), t: [4100.0, 4040.0, 3993.0] }, Pose { r: rotation([-0.1, 2.0, 0.4]), t: [2040.0, 2300.0, 2055.0] }]
    }

    /// Two scans of something, turned over in between, and a folder for them.
    pub fn two(folder: &Path, shape: &str) -> [PathBuf; 2] {
        type Tags = &'static [(u8, f64)];
        let (shape, low, high, tags): (Shape, _, _, [Tags; 2]) = match shape {
            "thing" => (thing, 30.0, 46.0, [&[]; 2]),
            "tagged" => (brick, 20.0, 20.0, [&[(7, -20.0), (30, 20.0)]; 2]),
            "one tag" => (brick, 20.0, 20.0, [&[(7, -20.0)]; 2]),
            "moved tag" => (brick, 20.0, 20.0, [&[(7, -20.0)], &[(7, 12.0)]]),
            _ => (brick, 20.0, 20.0, [&[]; 2]),
        };
        let (lies, spaces) = (lying(low, high), spaces());
        [0, 1].map(|k| save(folder, ["first", "second"][k], shape, &lies[k], tags[k], &spaces[k]))
    }

    /// Two scans of something that stays as it is, each from one side only. With them how the
    /// second one lies on the first, and the second one's own space.
    pub fn parts(folder: &Path, shape: Shape, levelled: bool) -> ([PathBuf; 2], (Pose, Pose)) {
        let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let spaces = spaces();
        let dirs = [0, 1].map(|k: usize| {
            let make = |i: usize| {
                // Turned about a point left or right of the middle.
                let at = place(k as f64 * 70.0 + i as f64 * 6.0);
                let at = Pose { t: [at.t[0] + [-60.0, 60.0][k], at.t[1], at.t[2]], ..at };
                let depth = look(&at, 100.0, (k * 100 + i) as u32, |p| (-p[1]).min(shape(p)));
                Ok(Some(Frame { id: i as u32, run: 0, pose: Some(spaces[k].after(&at)), lens: LENS, camera: camera.clone(), size: Live::SIZE, depth, color: None, stickers: Vec::new() }))
            };
            let up = Pose { r: [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]], t: [0.0; 3] };
            let level = levelled.then(|| (up.after(&spaces[k].inverse()), true));
            let notes = Notes { spacing: Some(1.0), level, markers: Some(Ticked::all()), ..Notes::default() };
            frames::write(folder, ["part one", "part two"][k], 18, make, |_| Ok(notes), &mut |_| true).unwrap()
        });
        (dirs, (spaces[0].after(&spaces[1].inverse()), spaces[1]))
    }

    /// Two scans of a thing on a sheet of numbered tags, and moved far along it in between. There
    /// may be something `beside` it that stays. With them where the second one lies on the first
    /// by the thing, and by the sheet.
    pub fn sheet(folder: &Path, beside: bool) -> ([PathBuf; 2], [Pose; 2]) {
        const SIDE: f64 = 24.0;
        let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        let tags: Vec<(usize, [f64; 2])> = (0..12).map(|k| (3 + k, [[-90.0f64, -30.0, 30.0, 90.0][k % 4], [-85.0, 0.0, 85.0][k / 4]])).filter(|t| t.1[1] != 0.0 || t.1[0].abs() < 50.0).collect();
        // Smaller than life, so that there is room to move it.
        const SMALL: f64 = 0.55;
        let lies = [Pose { t: [-62.0, -30.0 * SMALL, 42.0], ..Pose::default() }, Pose { r: rotation([0.0, 0.6, 0.0]), t: [62.0, -30.0 * SMALL, -42.0] }];
        let spaces = spaces();
        let dirs = [0, 1].map(|k: usize| {
            let back = lies[k].inverse();
            let stands = |p: Vec3| {
                let own = SMALL * thing(back.apply(p).map(|v| v / SMALL));
                if beside { own.min(block(p, [70.0, -12.0, 45.0], [9.0, 12.0, 14.0])) } else { own }
            };
            let make = |i: usize| {
                let at = place(i as f64 * 15.0);
                let depth = look(&at, 100.0, (k * 100 + i) as u32, |p| (-p[1]).min(stands(p)));
                let color = crate::refine::spread(PICTURE.1, |row| {
                    (0..PICTURE.0).flat_map(|col| {
                        let way = mul(&at.r, [(col as f64 - 319.75) / 500.0, (row as f64 - 255.75) / 500.0, 1.0]);
                        let far = -at.t[1] / way[1];
                        let on = |far: f64| -> Vec3 { std::array::from_fn(|i| at.t[i] + far * way[i]) };
                        let [x, _, z] = on(far);
                        let white = tags.iter().find_map(|(id, [u, v])| paint(code(*id), [(x - u) / SIDE + 0.5, (v - z) / SIDE + 0.5]));
                        // What stands there hides the sheet.
                        let hidden = || (0..60).try_fold(0.5 * far, |f, _| { let d = stands(on(f)); if d < 0.3 { Err(()) } else if f > far { Ok(f) } else { Ok(f + d.min(20.0)) } }).is_err();
                        let light = match white { Some(w) if way[1] > 0.0 && !hidden() => if w { 170 } else { 18 }, _ => 90 };
                        [light; 3]
                    }).collect::<Vec<u8>>()
                }).concat();
                Ok(Some(Frame { id: i as u32, run: 0, pose: Some(spaces[k].after(&at)), lens: LENS, camera: camera.clone(), size: Live::SIZE, depth, color: Some(color), stickers: Vec::new() }))
            };
            let up = Pose { r: [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]], t: [0.0; 3] };
            let notes = Notes { spacing: Some(1.0), level: Some((up.after(&spaces[k].inverse()), true)), markers: Some(Ticked::all()), ..Notes::default() };
            frames::write(folder, ["first", "second"][k], 24, make, |_| Ok(notes), &mut |_| true).unwrap()
        });
        let between = |on: Pose| spaces[0].after(&on).after(&spaces[1].inverse());
        (dirs, [between(lies[0].after(&lies[1].inverse())), between(Pose::default())])
    }

    /// Scans of something long that stays as it is, one next to the other, each this far along
    /// from the one before, and the space each of them is in.
    pub fn row(folder: &Path, shape: Shape, count: usize, along: f64) -> (Vec<PathBuf>, Vec<Pose>) {
        round(folder, shape, &(0..count).map(|k| [k as f64 * along, 0.0, 0.0]).collect::<Vec<_>>())
    }

    /// The same with scans about each of these places.
    pub fn round(folder: &Path, shape: Shape, middles: &[Vec3]) -> (Vec<PathBuf>, Vec<Pose>) {
        let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        middles.iter().enumerate().map(|(k, about)| {
            let space = Pose { r: rotation([0.3 * k as f64, 0.2 - 0.5 * k as f64, -1.0]), t: [4100.0 - 300.0 * k as f64, 2040.0 + 90.0 * k as f64, 3000.0] };
            let make = |i: usize| {
                let at = place(i as f64 * 30.0);
                let at = Pose { t: std::array::from_fn(|i| at.t[i] + about[i]), ..at };
                let depth = look(&at, 100.0, (k * 100 + i) as u32, |p| (-p[1]).min(shape(p)));
                Ok(Some(Frame { id: i as u32, run: 0, pose: Some(space.after(&at)), lens: LENS, camera: camera.clone(), size: Live::SIZE, depth, color: None, stickers: Vec::new() }))
            };
            let notes = Notes { spacing: Some(1.0), markers: Some(Ticked::all()), ..Notes::default() };
            (frames::write(folder, &format!("part {k}"), 12, make, |_| Ok(notes), &mut |_| true).unwrap(), space)
        }).unzip()
    }

    fn folder(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("einstar-both-{name}-{}", std::process::id()))
    }

    /// How far a place is from the right one, from the second scan's space to the first one's.
    pub fn off(pose: &Pose, low: f64, high: f64) -> f64 {
        let ([a, b], [s, t]) = (lying(low, high), spaces());
        let right = s.after(&a).after(&b.inverse()).after(&t.inverse());
        let corners = [[40.0, 0.0, 20.0], [-40.0, 10.0, 20.0], [0.0, -10.0, -25.0]].map(|p| t.apply(b.apply(p)));
        corners.iter().map(|&p| (0..3).map(|k| (pose.apply(p)[k] - right.apply(p)[k]).powi(2)).sum::<f64>().sqrt()).fold(0.0, f64::max)
    }

    #[test]
    fn two_sides_become_one_scan() {
        let scans = folder("thing");
        let [a, b] = two(&scans, "thing");
        let before = [&a, &b].map(|d| std::fs::read(d.join("scan.json")).unwrap());
        let (one, two) = (Side::open(&a, &mut |_, _| true).unwrap(), Side::open(&b, &mut |_, _| true).unwrap());
        let found = ways(&one, &two, &mut |_, _| true).unwrap();
        let (dir, report) = join(&a, &b, &Place::Found, &scans, &mut |_, _| true).unwrap();
        // The same places on both, clicked not quite exactly.
        let [lies, spaces] = [lying(30.0, 46.0), spaces()];
        let shown = |k: usize, p: Vec3| [&one, &two][k].level().apply(spaces[k].apply(lies[k].apply(p)));
        let clicked = [([45.0, 0.0, 28.0], 2.0), ([-45.0, 0.0, 28.0], -3.0), ([45.0, 0.0, -28.0], 1.5)].map(|(p, by): (Vec3, f64)| (shown(0, p), shown(1, [p[0] + by, p[1] - by, p[2]])));
        let by_hand = join(&a, &b, &Place::Points(clicked.to_vec()), &scans.join("more"), &mut |_, _| true).unwrap();
        // Only the place, and the same scan made from that.
        let here = frames::list(&scans).len();
        let Laid::Sure(placed) = super::place(&a, &b, None, &mut |_, _| true).unwrap() else { panic!("it was sure before") };
        let Laid::Sure(pressed) = super::place(&a, &b, Some(&(Place::Points(clicked.to_vec()), [one.level(), two.level()])), &mut |_, _| true).unwrap() else { panic!("it was told") };
        assert!(off(&placed.pose, 30.0, 46.0) < 0.3 && off(&pressed.pose, 30.0, 46.0) < 0.3 && placed.how == "shape" && pressed.how == "chosen");
        assert!(frames::list(&scans).len() == here && placed.apart < 0.3 && placed.overlap > 0.1);
        let by_place = join(&a, &b, &Place::Own(placed.pose), &scans.join("more"), &mut |_, _| true).unwrap();
        assert!(by_place.1["apart_after_mm"].as_f64().unwrap() < 0.3);
        let after = [&a, &b].map(|d| std::fs::read(d.join("scan.json")).unwrap());
        let joined = Side::open(&dir, &mut |_, _| true).unwrap();
        std::fs::remove_dir_all(&scans).unwrap();

        let by = off(&found.fits[0].pose, 30.0, 46.0);
        println!("{by:.2} mm off, {report}");
        assert!(found.doubt.is_none() && found.fits.len() == 1 && by < 0.3);
        assert_eq!(before, after);
        assert!(by_hand.1["fit"]["how"] == "chosen" && by_hand.1["apart_after_mm"].as_f64().unwrap() < 0.3);
        // Nothing of the table is left, and both sides of the object are there.
        let back = lies[0].inverse().after(&spaces[0].inverse());
        let level = joined.notes.level.unwrap();
        assert!(!level.1);
        let home = back.after(&one.level().inverse()).after(&level.0);
        let (mut worst, mut ups) = (0.0f64, [0; 2]);
        for s in &joined.thing.spots {
            worst = worst.max(thing(home.apply(s.at)).abs());
            let y = mul(&home.r, s.facing)[1];
            ups[0] += usize::from(y > 0.9);
            ups[1] += usize::from(y < -0.9);
        }
        println!("{} spots, at most {worst:.2} mm from the object, {ups:?} facing down and up", joined.thing.spots.len());
        assert!(worst < 2.5 && ups.iter().all(|n| *n > 500));
    }

    #[test]
    fn what_was_cut_away_stays_away() {
        let scans = folder("cut");
        let dirs = two(&scans, "thing");
        let back = [0, 1].map(|k: usize| lying(30.0, 46.0)[k].inverse().after(&spaces()[k].inverse()));
        // In the thing's own space: the ball on the plate, which only the first one saw, and an
        // end that both did.
        let ball = |p: Vec3| p[0] < -9.0 && p[1] < -17.0;
        let end = |p: Vec3| p[0] > 31.0;
        let outlines = [[-0.6, -0.17, -0.09, -0.17, -0.09, -0.6, -0.6, -0.6], [0.3, -0.6, 0.6, -0.6, 0.6, 0.6, 0.3, 0.6]];
        let cut = |k: usize| {
            let mut notes = Notes::load(&dirs[k]).unwrap();
            let home = back[k].after(&notes.level.unwrap().0.inverse());
            let mut view = [0.0; 16];
            for row in 0..2 {
                (0..3).for_each(|i| view[4 * i + row] = home.r[row][i] / 100.0);
                view[12 + row] = home.t[row] / 100.0;
            }
            view[15] = 1.0;
            let cuts = outlines.iter().map(|o| Cut::new(&view, o).unwrap()).collect();
            notes.finish = Finish { cuts, ..Finish::default() }.json();
            notes.save(&dirs[k]).unwrap();
        };
        // Without the ball it fits in more than one way.
        let fit = {
            let [one, two] = [0, 1].map(|k| Side::open(&dirs[k], &mut |_, _| true).unwrap());
            let fit = ways(&one, &two, &mut |_, _| true).unwrap().fits[0].pose;
            one.level().after(&fit).after(&two.level().inverse())
        };
        let left = || {
            let (dir, _) = join(&dirs[0], &dirs[1], &Place::At(fit), &scans, &mut |_, _| true).unwrap();
            let (one, joined) = (Side::open(&dirs[0], &mut |_, _| true).unwrap(), Side::open(&dir, &mut |_, _| true).unwrap());
            let home = back[0].after(&one.level().inverse()).after(&joined.level());
            let count = |there: &dyn Fn(Vec3) -> bool| joined.thing.spots.iter().filter(|s| there(home.apply(s.at))).count();
            (count(&ball), count(&end))
        };
        let whole = left();
        cut(0);
        let once = left();
        cut(1);
        let twice = left();
        std::fs::remove_dir_all(&scans).unwrap();
        println!("of the ball and the end {whole:?}, cut in the first {once:?}, in both {twice:?}");
        assert!(whole.0 > 500 && whole.1 > 500 && once.0 == 0 && twice == (0, 0));
        // What the other scan still shows is there again.
        assert!(once.1 > 100 && once.1 < whole.1);
    }

    #[test]
    fn doubtful_ones_are_refused() {
        let scans = folder("doubt");
        let [a, b] = two(&scans, "brick");
        let wrong = save(&scans, "other", other, &Pose { t: [0.0, -30.0, 0.0], ..Pose::default() }, &[], &spaces()[0]);
        let same = fit(&a, &b, &mut |_, _| true).unwrap();
        let refused = join(&a, &b, &Place::Found, &scans, &mut |_, _| true).unwrap_err();
        let none = fit(&a, &wrong, &mut |_, _| true).unwrap();
        let Laid::Unsure(asked) = super::place(&a, &b, None, &mut |_, _| true).unwrap() else { panic!("it fits in more than one way") };
        assert!(asked.why == refused && asked.models.len() == asked.ways.len() + 2);
        // Next to nothing to go by is a question, too, and no error.
        let (one, mut two) = (Side::open(&a, &mut |_, _| true).unwrap(), Side::open(&b, &mut |_, _| true).unwrap());
        two.thing.spots.truncate(1);
        let nothing = ways(&one, &two, &mut |_, _| true).unwrap();
        assert!(nothing.fits.is_empty() && nothing.doubt.is_some());
        let Laid::Unsure(asked) = super::place(&a, &b, None, &mut |_, _| true).unwrap() else { panic!("it fits in more than one way") };
        assert!(asked.why == refused && asked.models.len() == asked.ways.len() + 2);
        // Any of its ways will do when someone chose it.
        let m: Vec<f64> = same["ways"][1]["place"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        let pose = Pose { r: std::array::from_fn(|i| std::array::from_fn(|j| m[j * 4 + i])), t: [m[12], m[13], m[14]] };
        let chosen = join(&a, &b, &Place::At(pose), &scans, &mut |_, _| true);
        let far = join(&a, &b, &Place::At(Pose { t: [500.0, 0.0, 0.0], ..pose }), &scans, &mut |_, _| true);
        let stopped = join(&a, &b, &Place::At(pose), &scans, &mut |what, _| what != "Writing the scan");
        let twice = join(&a, &a, &Place::Found, &scans, &mut |_, _| true);
        let left = frames::list(&scans).len();
        std::fs::remove_dir_all(&scans).unwrap();
        println!("{same}\n{none}");
        assert!(same["sure"] == false && same["ways"].as_array().unwrap().len() > 1);
        assert_eq!(refused, same["why"].as_str().unwrap());
        assert!(none["sure"] == false && none["ways"].as_array().unwrap().is_empty());
        assert!(chosen.is_ok() && far.is_err() && twice.is_err());
        assert!(stopped.unwrap_err() == STOPPED && left == 4);
    }

    #[test]
    fn tags_on_it_leave_no_doubt() {
        let scans = folder("tags");
        let [a, b] = two(&scans, "tagged");
        let (one, two) = (Side::open(&a, &mut |_, _| true).unwrap(), Side::open(&b, &mut |_, _| true).unwrap());
        let found = ways(&one, &two, &mut |_, _| true).unwrap();
        std::fs::remove_dir_all(&scans).unwrap();
        let by = off(&found.fits[0].pose, 20.0, 20.0);
        println!("{} {by:.2} mm off", found.how);
        assert!(found.how == "tags" && found.doubt.is_none() && by < 0.5);
    }

    #[test]
    fn one_tag_decides_only_between_ways_that_fit() {
        for (kind, sure) in [("one tag", true), ("moved tag", false)] {
            let scans = folder(kind);
            let [a, b] = two(&scans, kind);
            let (one, two) = (Side::open(&a, &mut |_, _| true).unwrap(), Side::open(&b, &mut |_, _| true).unwrap());
            let found = ways(&one, &two, &mut |_, _| true).unwrap();
            std::fs::remove_dir_all(&scans).unwrap();
            let by = off(&found.fits[0].pose, 20.0, 20.0);
            println!("{kind}: {} {:?} {} ways, {by:.2} mm off", found.how, found.doubt, found.fits.len());
            assert!(found.doubt.is_none() == sure && (!sure || found.how == "tags" && by < 0.5));
        }
    }

    #[test]
    fn a_fit_that_cannot_be_joined_is_shown() {
        let root = folder("shown");
        let [a, b] = two(&root, "thing");
        // No new scan can be put into a file.
        let Added::Unsure(adding) = add(&a, &b, None, &a.join("frames.bin"), &mut |_, _| true).unwrap() else { panic!("joined") };
        assert!(!adding.why.is_empty() && adding.ways.len() == 1 && adding.json()["step"] == "way", "{}", adding.json());
        // Big enough to hide what lies behind them.
        assert!(adding.models.iter().all(|m| m.spacing >= 1.0 && m.corners > 1000));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn points_have_to_match() {
        // Two close together and one far away leave open how it is turned.
        let near = [[0.0, 0.0, 0.0], [3.0, 0.0, 0.0], [0.0, 100.0, 0.0]].map(|p: Vec3| (p, p));
        assert!(by_points(&near).unwrap_err().contains("in a line"));
        let pose = Pose { r: rotation([0.4, -2.0, 1.0]), t: [10.0, 20.0, -30.0] };
        let on = [[0.0, 0.0, 0.0], [60.0, 5.0, 0.0], [10.0, 50.0, 8.0], [-20.0, 30.0, 40.0]];
        let pairs: Vec<(Vec3, Vec3)> = on.iter().map(|&p| (pose.apply(p), p)).collect();
        let (shift, turn) = by_points(&pairs).unwrap().distance(&pose);
        assert!(shift < 1e-6 && turn < 1e-6, "{shift} {turn}");
        let mixed = vec![pairs[0], (pairs[1].0, pairs[3].1), (pairs[2].0, pairs[1].1)];
        assert!(by_points(&mixed).is_err() && by_points(&pairs[..2]).is_err());
        let line: Vec<_> = [0.0, 30.0, 60.0].iter().map(|&x| (pose.apply([x, 0.0, 0.0]), [x, 0.0, 0.0])).collect();
        assert!(by_points(&line).unwrap_err().contains("in a line"));
        // One more that is not in the line will do.
        let more = [line, vec![pairs[2]]].concat();
        assert!(by_points(&more).unwrap().distance(&pose).1 < 1e-6);
    }
}
