//! Finds where one scan of a project lies on another: by numbered tags, by the pattern of
//! plain stickers or by the surfaces, whichever is the surest, or by places someone shows.
//! What was scanned may have stayed as it was, as the parts of something big do; then all
//! that both show counts. Or an object was turned over in between; then only the object does.

use std::path::Path;

use crate::both::{ask, by_points, by_shape, Laid, Place, Placed, Side, Ways};
use crate::calibration::{mul, Vec3};
use crate::frames::{Notes, Recording};
use crate::planes::normalize;
use crate::refine::{Progress, STOPPED};
use crate::same;
use crate::shape::{Fit, Pair, Skin};
use crate::stickers::{distance, frame, Board, Sticker, PATTERN, SURE};
use crate::said::Said;
use crate::thing::{Split, Spot, Thing, FINE};
use crate::track::{dot, solve_rigid, Pose};

/// Why a place someone gave is not taken.
const NOT_THERE: &str = "The two scans do not lie on each other there";
/// Markers that lie right may still have surfaces that disagree by this much.
const AGAINST: f64 = 0.15;
/// With less of the surfaces together than this they say nothing about the place.
const SOME: f64 = 0.01;
/// The surfaces may move what the markers say by this much, in mm.
const SETTLE: f64 = 3.0;
/// An object was moved if this much of it is where the other scan saw nothing, and that is more
/// than `RATHER` of what can be compared. At edges some always is.
const MOVED: f64 = 0.15;
const RATHER: f64 = 0.35;
/// With less of it than this in view of the other scan there is no telling.
const SEEN: f64 = 0.05;
/// Two ways that end this close to each other, in mm, are the same.
const SAME: f64 = 1.0;

/// A saved scan with all it shows, all but the table, and the object in it alone.
struct Scan {
    whole: Side,
    above: Option<Thing>,
    object: Result<Thing, String>,
    board: Option<Board>,
}

impl Scan {
    fn open(dir: &Path, markers: bool, progress: Progress) -> Result<Self, String> {
        crate::frames::whole(dir)?;
        let (recording, notes) = (Recording::open(dir)?, Notes::load(dir)?);
        let Split { whole: thing, above, object } = Thing::split(&recording, &notes, progress)?;
        let board = markers.then(|| same::learn(&recording, &notes, None, progress)).transpose()?;
        Ok(Scan { whole: Side { recording, notes, thing }, above, object, board })
    }

    /// Its markers, all or only those on the object.
    fn markers(&self, object: bool) -> Vec<Sticker> {
        let all = self.board.as_ref().map(Board::known).unwrap_or_default();
        match &self.object {
            Ok(thing) if object => all.into_iter().filter(|s| thing.holds(s.at)).collect(),
            _ => all,
        }
    }

    fn thing(&self, object: bool) -> Option<&Thing> {
        if object { self.object.as_ref().ok() } else { Some(&self.whole.thing) }
    }

    /// For showing it, all or the object alone.
    fn side(self, object: bool) -> Side {
        match self.object {
            Ok(thing) if object => Side { thing, ..self.whole },
            _ => self.whole,
        }
    }
}

/// How they lie, and what both have.
struct Found {
    ways: Ways,
    /// Only the object counted, not all around it.
    object: bool,
    tags: usize,
    stickers: usize,
}

/// What is compared of two scans: all they show, and the object in each alone.
struct Pairs<'a> {
    scans: [&'a Scan; 2],
    skins: [Skin; 2],
    whole: Pair<'a>,
    object: Option<Pair<'a>>,
}

impl<'a> Pairs<'a> {
    fn new(one: &'a Scan, other: &'a Scan) -> Self {
        let object = one.thing(true).zip(other.thing(true)).map(|(a, b)| Pair::new(a, b));
        let skins = [one, other].map(|s| Skin::of(&s.whole.thing.spots, None, 2.0 * FINE, 0));
        Pairs { scans: [one, other], skins, whole: Pair::new(&one.whole.thing, &other.whole.thing), object }
    }

    /// How much of an object at `pose` is where one of the scans has the same surface, and how
    /// much where it saw that there is nothing.
    fn sees(&self, scan: usize, object: &Thing, pose: &Pose) -> [f64; 2] {
        /// More only take longer.
        const SAMPLES: usize = 1500;
        let (skin, thing) = (&self.skins[scan], &self.scans[scan].whole.thing);
        let some: Vec<_> = object.spots.iter().step_by(object.spots.len().div_ceil(SAMPLES).max(1)).collect();
        let share = |is: &dyn Fn(&Spot) -> bool| some.iter().filter(|s| is(s)).count() as f64 / some.len().max(1) as f64;
        let on = |s: &Spot| skin.meets(pose.apply(s.at), mul(&pose.r, s.facing)).is_some_and(|m| m.0.abs() < 2.0 * FINE);
        [share(&on), share(&|s| thing.nothing(pose.apply(s.at)))]
    }

    /// Whether the object itself is elsewhere when all around it lies like this, if that can be
    /// told. It is compared with all the other scan shows: that may take something else for its object.
    fn moved(&self, pose: &Pose) -> Option<bool> {
        let [one, other] = self.scans;
        let (a, b) = one.thing(true).zip(other.thing(true))?;
        let both = [self.sees(0, b, pose), self.sees(1, a, &pose.inverse())];
        let told = both.iter().any(|[on, empty]| on + empty > SEEN);
        told.then(|| both.iter().any(|[on, empty]| *empty > MOVED && *empty > RATHER * (on + empty)))
    }

    /// Whether the markers all around tell the place of the object, too. Where neither scan saw
    /// the spot the object has in the other one, it may still fit on itself elsewhere.
    fn stayed(&self, pose: &Pose) -> bool {
        let elsewhere = |pair: &Pair| pair.places().first().is_some_and(|f| f.doubt().is_none() && f.tight > 0.5);
        self.moved(pose).map_or_else(|| !self.object.as_ref().is_some_and(elsewhere), |moved| !moved)
    }

    /// Whether the markers all around lie together there.
    fn marked(&self, pose: &Pose) -> bool {
        let [a, b] = self.scans.map(|s| s.markers(false));
        let tags = Board::of(&b).within(&Board::of(&a)).filter(|t| t.1 > 2).map(|t| t.0);
        let dots = || pattern(&a, &b).filter(|p| p.2 && p.1 > SURE).map(|p| p.0);
        tags.or_else(dots).is_some_and(|p| self.whole.between(&p, pose) < SETTLE)
    }

    /// Whether the objects have nothing in common there, if both scans have one: what is around them
    /// may still lie together.
    fn apart(&self, pose: &Pose) -> bool {
        let Some(object) = &self.object else { return false };
        self.moved(pose).unwrap_or_else(|| object.there(*pose).tight < SOME)
    }

    /// Nothing but the object stands on the table in both.
    fn alone(&self) -> bool {
        self.scans.iter().all(|s| s.thing(true).zip(s.above.as_ref()).is_some_and(|(o, a)| o.spots.len() == a.spots.len()))
    }
}

/// How two scans lie, with what of them belongs together then.
pub struct Lies {
    pub sides: [Side; 2],
    pub ways: Ways,
    /// The place, or why someone has to choose.
    pub sure: Result<Placed, String>,
}

pub fn place(first: &Path, second: &Path, told: Option<&(Place, [Pose; 2])>, progress: Progress) -> Result<Laid, String> {
    let Lies { sides: [one, other], ways, sure } = lies(first, second, told, false, progress)?;
    match sure {
        Ok(placed) => Ok(Laid::Sure(placed)),
        Err(why) => ask(&one, &other, [first, second], &ways, why, progress).map(|a| Laid::Unsure(Box::new(a))),
    }
}

/// Finds how the second scan lies on the first one, or takes what was `told`, which goes by how
/// both stood then. With `bare` what the object stood on is not wanted, also where it was not moved.
pub fn lies(first: &Path, second: &Path, told: Option<&(Place, [Pose; 2])>, bare: bool, progress: Progress) -> Result<Lies, String> {
    let (place, levels) = told.map_or((&Place::Found, [Pose::default(); 2]), |t| (&t.0, t.1));
    let markers = !matches!(place, Place::Own(_) | Place::Points(_));
    let (one, other) = (Scan::open(first, markers, progress)?, Scan::open(second, markers, progress)?);
    if !progress("Finding how they fit", 0.0) {
        return Err(STOPPED.into());
    }
    let [a, b] = levels.map(|l| l.inverse());
    let pairs = Pairs::new(&one, &other);
    let found = match place {
        Place::At(pose) => told_to(&pairs, a.after(pose).after(&levels[1]), 2.0, false)?,
        Place::Own(pose) => told_to(&pairs, *pose, 2.0, true)?,
        Place::Points(points) => {
            let points: Vec<(Vec3, Vec3)> = points.iter().map(|p| (a.apply(p.0), b.apply(p.1))).collect();
            told_to(&pairs, by_points(&points)?, 6.0, true)?
        }
        _ => {
            let mut kept = None;
            let found = search(&one, &other, &pairs, place, &mut kept, progress).map(|f| closer(&pairs, f));
            match (found, kept) {
                // Its own markers tell the place of an object, and with nothing around it, it is what was scanned.
                (Ok(f), Some(_)) if f.ways.doubt.is_none() && (f.ways.how != "shape" || pairs.alone()) => f,
                (found, Some((fit, by))) if found.as_ref().err().is_none_or(|e| e != STOPPED) => {
                    // No more are shown than eight.
                    let mut fits = found.map(|f| f.ways.fits).unwrap_or_default();
                    fits.truncate(7);
                    let why = either(fits.len(), by);
                    fits.push(fit);
                    let ways = Ways { fits, how: "shape", doubt: None };
                    return Ok(Lies { sides: [one.whole, other.whole], ways, sure: Err(why) });
                }
                (found, _) => found?,
            }
        }
    };
    // One scan of an object must not have it twice, unless someone chose that for the markers' sake.
    let given = match place {
        Place::Points(_) => true,
        Place::At(pose) => !pairs.marked(&a.after(pose).after(&levels[1])),
        _ => false,
    };
    if bare && given && !found.object && pairs.apart(&found.ways.fits[0].pose) {
        return Err(NOT_THERE.into());
    }
    let sure = match (found.ways.doubt, found.ways.fits.first()) {
        (None, Some(fit)) => Ok(Placed { pose: fit.pose, how: found.ways.how, overlap: fit.near, apart: fit.apart, rank: rank(&found, fit), say: say(&found, fit) }),
        (doubt, _) => Err(doubt.unwrap_or("The two scans have nothing in common").into()),
    };
    let bare = bare && pairs.object.is_some() && found.ways.fits.first().is_none_or(|f| pairs.moved(&f.pose) != Some(true));
    let object = found.object || bare;
    Ok(Lies { sides: [one.side(object), other.side(object)], ways: found.ways, sure })
}

/// What to choose between when markers all around have the object elsewhere than it is: so many
/// ways that lay it on itself, and then the one `by` the markers.
fn either(ways: usize, by: &str) -> String {
    let twice = format!("the {by} lie on each other and the object is there twice, right for parts of something bigger");
    let itself = match ways {
        0 => return format!("The object was moved among the {by} in between. Here {twice}. For one object look by the surfaces or mark places by hand"),
        1 => "Way 1".into(),
        2 => "Ways 1 and 2".into(),
        n => format!("Ways 1 to {n}"),
    };
    format!("The object was moved among the {by} in between. {itself}: the object lies on itself, right for one object. Way {}: {twice}", ways + 1)
}

/// Tags count for more than stickers, and those for more than surfaces.
fn rank(found: &Found, fit: &Fit) -> f64 {
    let many = |n: usize| (n as f64 / 100.0).min(0.9);
    match found.ways.how {
        "tags" if found.tags > 1 => 3.0 + many(found.tags),
        "stickers" => 2.0 + many(found.stickers),
        "shape" | "tags" => 1.0 + 0.9 * fit.near,
        _ => 0.9 * fit.near,
    }
}

/// How well it fits, in plain words.
fn say(found: &Found, fit: &Fit) -> Said {
    let by = match found.ways.how {
        "tags" if found.tags == 1 => "Put in place by the surfaces and one numbered tag.".into(),
        "tags" => format!("Put in place by {} numbered tags.", found.tags),
        "stickers" => format!("Put in place by {} stickers.", found.stickers),
        "shape" => "Put in place by the surfaces.".into(),
        _ => String::from("Put in place as you showed."),
    };
    let share = format!("{:.0} % of what both show lies together, {:.2} mm apart", 100.0 * fit.near, fit.apart);
    // It is in place in any case; how well is for a person to know.
    let (well, mark): (_, fn(String) -> Said) = if fit.near < 0.02 {
        ("Hardly any surface is in both, so nothing shows whether that is exact".into(), Said::look)
    } else if fit.against > AGAINST {
        (format!("It does not fit well: one shows surfaces where the other saw nothing. {share}"), Said::look)
    } else if fit.clean() > 0.6 {
        (format!("It fits well: {share}"), Said::good)
    } else {
        (format!("It fits roughly: {share}"), Said::look)
    };
    mark(format!("{by} {well}"))
}

/// What becomes of a place someone told, which is right to about `off` mm. A place they
/// showed by hand counts also where the surfaces say nothing.
fn told_to(pairs: &Pairs, pose: Pose, off: f64, by_hand: bool) -> Result<Found, String> {
    let Pairs { whole, object, .. } = pairs;
    let moved = |f: &Fit| pairs.moved(&f.pose) == Some(true);
    let settled = |pair: &Pair| pair.at(pose, off).filter(|f| f.tight > SOME && f.against < 0.3 && f.pose.distance(&pose).1 < 20.0 && pair.between(&f.pose, &pose) < 4.0 * off);
    // Where nothing was moved all of it counts, and the object only where it was.
    let any = settled(whole);
    let all = any.filter(|f| !moved(f));
    let near = if by_hand { 4.0 * off } else { off };
    let own = object.as_ref().and_then(settled).filter(|f| !moved(f) && whole.between(&f.pose, &pose) < near);
    // What is around an object that lies well may have been moved.
    if let Some(fit) = all.filter(|f| f.tight > 5.0 * SOME && f.hold > 0.0005 && (f.against < AGAINST || own.is_none())) {
        return Ok(Found { ways: Ways { fits: vec![fit], how: "chosen", doubt: None }, object: false, tags: 0, stickers: 0 });
    }
    // Two bare tables lie on each other in many places. That tells nothing about the object.
    let all = all.filter(|f| by_hand || f.hold > 0.0005 || pairs.moved(&f.pose).is_some() || pairs.marked(&pose));
    let fits = [own.map(|f| (f, true)), all.map(|f| (f, false))];
    let best = fits.into_iter().flatten().max_by(|a, b| a.0.score().total_cmp(&b.0.score()));
    // Someone may want all around it to lie together, though the object was moved.
    let best = best.or_else(|| any.filter(|f| whole.between(&f.pose, &pose) < near && (by_hand || pairs.marked(&pose))).map(|f| (f, false)));
    let (fit, object) = match best {
        Some(best) => best,
        None if by_hand || pairs.marked(&pose) => (whole.there(pose), false),
        None => return Err(NOT_THERE.into()),
    };
    Ok(Found { ways: Ways { fits: vec![fit], how: "chosen", doubt: None }, object, tags: 0, stickers: 0 })
}

/// Lays what the surfaces found as exactly as a place someone told: with all around the object
/// where nothing was moved, which holds it better. Ways that end at the same place are one.
fn closer(pairs: &Pairs, found: Found) -> Found {
    if found.ways.how != "shape" {
        return found;
    }
    let mut ends: Vec<Found> = Vec::new();
    // Those that would not be taken when chosen.
    let mut refused: Vec<bool> = Vec::new();
    for fit in &found.ways.fits {
        let told = told_to(pairs, fit.pose, 2.0, false);
        let not = told.is_err();
        let end = told.ok().filter(|e| e.object || e.ways.fits[0].against < AGAINST);
        let end = end.unwrap_or(Found { ways: Ways { fits: vec![*fit], ..found.ways }, ..found });
        // Nor is it one of its own when the object slides from there to where it lies better.
        let slid = pairs.object.as_ref().and_then(|o| o.at(fit.pose, 2.0)).map(|f| f.pose);
        let same = |e: &Found| [Some(end.ways.fits[0].pose), slid].iter().flatten().any(|p| pairs.whole.between(&e.ways.fits[0].pose, p) < SAME);
        if !ends.iter().any(same) {
            ends.push(end);
            refused.push(not);
        }
    }
    // With fewer ways to show it is no surer than before.
    let fewer = refused.contains(&true) && refused.contains(&false);
    if fewer {
        let mut not = refused.iter();
        ends.retain(|_| !not.next().unwrap());
    }
    let doubt = found.ways.doubt.filter(|_| fewer || ends.len() > 1 || found.ways.fits.len() < 2);
    let object = ends.first().map_or(found.object, |e| e.object);
    Found { ways: Ways { fits: ends.iter().map(|e| e.ways.fits[0]).collect(), how: "shape", doubt }, object, ..found }
}

/// The surest way there is, or only the one that was asked for. `kept` is where the markers all
/// around lie together and which those are, when the object does not lie on itself there.
fn search(one: &Scan, other: &Scan, pairs: &Pairs, only: &Place, kept: &mut Option<(Fit, &'static str)>, progress: Progress) -> Result<Found, String> {
    let Pairs { whole, object: objects, .. } = pairs;
    let wanted = |p: &Place| matches!(only, Place::Found) || std::mem::discriminant(only) == std::mem::discriminant(p);
    // All around an object can lie as before while the object itself was turned over.
    let stayed = |pose: &Pose| pairs.moved(pose) != Some(true);
    let scopes: Vec<(bool, &Pair, [Vec<Sticker>; 2])> = std::iter::once((false, whole)).chain(objects.as_ref().map(|o| (true, o)))
        .map(|(object, pair)| (object, pair, [one.markers(object), other.markers(object)])).collect();
    // What the markers say, exactly as the surfaces then have it where they tell.
    let settled = |object: bool, pair: &Pair, pose: Pose, enough: bool| -> Option<Fit> {
        let there = pair.there(pose);
        let fit = pair.at(pose, 2.0).filter(|f| f.tight > SOME && f.hold > 0.0005 && f.against < AGAINST && pair.between(&f.pose, &pose) < SETTLE);
        let fit = fit.or((enough && there.against < AGAINST).then_some(there))?;
        (object || pairs.stayed(&fit.pose)).then_some(fit)
    };
    // Certain markers all around that only the object does not go with. Moved, it speaks against them.
    let around = |object: bool, pair: &Pair, pose: Pose| -> Option<Fit> {
        let close = pair.at(pose, 2.0).filter(|f| f.tight > SOME && f.hold > 0.0005 && f.against < 2.0 * AGAINST && pair.between(&f.pose, &pose) < SETTLE);
        Some(close.unwrap_or_else(|| pair.there(pose))).filter(|f| !object && f.against < 2.0 * AGAINST && !pairs.stayed(&f.pose))
    };
    let (mut tags, mut stickers) = (0, 0);
    // One tag for each: all around and on the object.
    let mut single: [Option<Pose>; 2] = [None; 2];
    let mut guess: Option<(Ways, bool)> = None;
    for (object, pair, [a, b]) in &scopes {
        let Some((pose, together, _)) = Board::of(b).within(&Board::of(a)) else { continue };
        tags = tags.max(together);
        if together == 1 {
            single[usize::from(*object)] = Some(pose);
        }
        if !wanted(&Place::Tags) {
            continue;
        }
        // Three are right whatever little of the surfaces is in both.
        match settled(*object, pair, pose, together > 2) {
            Some(fit) if together > 1 => return Ok(Found { ways: Ways { fits: vec![fit], how: "tags", doubt: None }, object: *object, tags: together, stickers: 0 }),
            Some(fit) => _ = guess.get_or_insert((Ways { fits: vec![fit], how: "tags", doubt: Some("Only one numbered tag is on both. See whether it is right") }, *object)),
            None if together > 2 && kept.is_none() => *kept = around(*object, pair, pose).map(|f| (f, "tags")),
            None => {}
        }
    }
    if matches!(only, Place::Tags) {
        return match (guess, tags) {
            (Some((ways, object)), _) => Ok(Found { ways, object, tags, stickers }),
            (None, 0) => Err("The two scans have no numbered tags in common, or most of those were moved".into()),
            _ => Err("The numbered tags do not go with the surfaces. They may have been moved".into()),
        };
    }
    let mut guess: Option<(Ways, bool)> = None;
    for (object, pair, [a, b]) in &scopes {
        let Some((pose, together, sure)) = pattern(a, b) else { continue };
        stickers = stickers.max(together);
        if !wanted(&Place::Stickers) {
            continue;
        }
        let Some(fit) = settled(*object, pair, pose, sure && together > SURE) else {
            if sure && together > SURE && kept.is_none() {
                *kept = around(*object, pair, pose).map(|f| (f, "stickers"));
            }
            continue;
        };
        if sure {
            return Ok(Found { ways: Ways { fits: vec![fit], how: "stickers", doubt: None }, object: *object, tags, stickers: together });
        }
        guess.get_or_insert((Ways { fits: vec![fit], how: "stickers", doubt: Some("The stickers alone do not make it certain. See whether it is right") }, *object));
    }
    if matches!(only, Place::Stickers) {
        return match (guess, stickers) {
            (Some((ways, object)), _) => Ok(Found { ways, object, tags, stickers }),
            (None, 0) => Err(format!("No pattern of stickers is in both scans. It takes {SURE} of the same ones")),
            _ => Err("The stickers do not go with the surfaces. They may have been moved".into()),
        };
    }
    // What stands on a table tells more than the table, which fits in many places about as well.
    let above = one.above.as_ref().zip(other.above.as_ref());
    if let Some((a, b)) = above.filter(|_| !pairs.alone()) {
        if let Some(fit) = unmoved(&Pair::new(a, b), whole).filter(|f| stayed(&f.pose)) {
            return Ok(Found { ways: Ways { fits: vec![fit], how: "shape", doubt: None }, object: false, tags, stickers });
        }
    }
    let mut unsure: Option<Found> = None;
    for (object, pair, _) in scopes.iter().rev() {
        // An object that fits in several ways may have been turned over. The table cannot tell.
        if unsure.as_ref().is_some_and(|u| !u.ways.fits.is_empty()) {
            break;
        }
        if !progress("Finding how they fit", if *object { 0.3 } else { 0.7 }) {
            return Err(STOPPED.into());
        }
        let things = [one, other].map(|s| s.thing(*object).expect("there is a pair of them"));
        let mut ways = by_shape(pair, things, single[usize::from(*object)]);
        if !object {
            let best = ways.fits.first().map(|f| f.pose.t);
            ways.fits.retain(|f| stayed(&f.pose));
            // Only the best one is left.
            if ways.fits.len() == 1 && ways.fits.first().map(|f| f.pose.t) == best {
                ways.doubt = None;
            }
        }
        if ways.doubt.is_none() && !ways.fits.is_empty() {
            return Ok(Found { ways, object: *object, tags, stickers });
        }
        // Ways to choose from help more than none.
        if ways.doubt.is_some() && (unsure.is_none() || !ways.fits.is_empty()) {
            unsure = Some(Found { ways, object: *object, tags, stickers });
        }
    }
    unsure.ok_or("The two scans have nothing in common".into())
}

/// The place where everything that stands around fits together, if there is one far better than
/// all others and all of both scans goes with it.
fn unmoved(above: &Pair, whole: &Pair) -> Option<Fit> {
    let fits = above.places();
    let best = fits.first()?;
    let clear = best.tight >= 0.12 && best.against < AGAINST && best.clean() > 0.5 && best.hold > 0.0005;
    let alone = fits.get(1).is_none_or(|f| f.score() < 0.5 * best.score());
    let fit = whole.at(best.pose, 2.0).filter(|_| clear && alone)?;
    (fit.tight >= 0.12 && fit.against < 0.1 && fit.clean() > 0.5 && whole.between(&fit.pose, &best.pose) < SETTLE).then_some(fit)
}

/// Lays the plain stickers `b` on those of `a` by their pattern: the place, how many lie
/// together, and whether that is certain. Only a part of them needs to be in both.
fn pattern(a: &[Sticker], b: &[Sticker]) -> Option<(Pose, usize, bool)> {
    /// Each is paired with so many next to it: what is in both lies side by side.
    const NEXT: usize = 12;
    /// Further apart than this, in mm, two are not the same.
    const CLOSE: f64 = 1.5;
    /// Places that are looked at closely.
    const TRIES: usize = 300;
    let plain = |all: &[Sticker]| all.iter().filter(|s| s.code.is_none()).copied().collect::<Vec<_>>();
    let (mut a, b) = (plain(a), plain(b));
    if a.len() < PATTERN || b.len() < PATTERN {
        return None;
    }
    a.sort_by(|p, q| p.at[0].total_cmp(&q.at[0]));
    let pairs = |all: &[Sticker]| -> Vec<(f64, usize, usize)> {
        let mut pairs: Vec<(f64, usize, usize)> = (0..all.len()).flat_map(|i| {
            let mut next: Vec<(f64, usize, usize)> = (0..all.len()).filter(|&j| j != i).map(|j| (distance(all[i].at, all[j].at), i, j)).filter(|p| p.0 > 8.0).collect();
            next.sort_by(|p, q| p.0.total_cmp(&q.0));
            next.truncate(NEXT);
            next
        }).collect();
        pairs.sort_by(|p, q| p.0.total_cmp(&q.0));
        pairs
    };
    let alike = |p: &Sticker, q: &Sticker| (p.radius - q.radius).abs() < 0.3 + 0.25 * p.radius.max(q.radius);
    let way = |p: &Sticker, q: &Sticker| normalize(std::array::from_fn(|k| q.at[k] - p.at[k]));
    let seen_from = |p: &Sticker, q: &Sticker| { let d = way(p, q); [dot(p.facing, d), dot(q.facing, d), dot(p.facing, q.facing)] };
    let stand = |p: &Sticker, q: &Sticker| frame(p.at, q.at, normalize(std::array::from_fn(|k| p.facing[k] + q.facing[k])));
    // Every one of `b` with the closest of `a`, each of those once.
    let meet = |pose: &Pose, gate: f64| -> Vec<(Vec3, Vec3)> {
        let mut used = vec![false; a.len()];
        b.iter().filter_map(|s| {
            let (at, facing) = (pose.apply(s.at), mul(&pose.r, s.facing));
            let from = a.partition_point(|k| k.at[0] < at[0] - gate);
            let (d, i) = (from..a.len()).take_while(|&i| a[i].at[0] < at[0] + gate).filter(|&i| !used[i] && alike(&a[i], s) && dot(a[i].facing, facing) > 0.8).map(|i| (distance(a[i].at, at), i)).min_by(|p, q| p.0.total_cmp(&q.0))?;
            (d < gate).then(|| { used[i] = true; (s.at, a[i].at) })
        }).collect()
    };
    let (there, mut tries) = (pairs(&a), Vec::new());
    for (far, i, j) in pairs(&b) {
        let (s, t) = (&b[i], &b[j]);
        let (mine, stands) = (seen_from(s, t), stand(s, t));
        // Facing each other they leave open how they are turned.
        if mine[2] < -0.5 {
            continue;
        }
        let from = there.partition_point(|p| p.0 < far - 1.0);
        for &(_, k, l) in there[from..].iter().take_while(|p| p.0 < far + 1.0) {
            let (p, q) = (&a[k], &a[l]);
            if !alike(p, s) || !alike(q, t) || seen_from(p, q).iter().zip(mine).any(|(x, y)| (x - y).abs() > 0.2) {
                continue;
            }
            let pose = stand(p, q).after(&stands.inverse());
            let n = meet(&pose, 2.0 * CLOSE).len();
            if n >= 3 {
                tries.push((n, pose));
            }
        }
    }
    tries.sort_by_key(|t| std::cmp::Reverse(t.0));
    let middle: Vec3 = std::array::from_fn(|k| b.iter().map(|s| s.at[k]).sum::<f64>() / b.len() as f64);
    let mut found: Vec<(usize, Pose)> = Vec::new();
    for (_, mut pose) in tries.into_iter().take(TRIES) {
        for gate in [2.0, 2.0, 1.5, 1.0, 1.0] {
            let on = meet(&pose, gate * CLOSE);
            if on.len() >= 3 {
                pose = solve_rigid(&on, pose).unwrap_or(pose);
            }
        }
        let n = meet(&pose, CLOSE).len();
        let same = |p: &Pose| distance(p.apply(middle), pose.apply(middle)) < 5.0 && p.distance(&pose).1 < 5.0;
        match found.iter_mut().find(|f| same(&f.1)) {
            Some(f) if f.0 < n => *f = (n, pose),
            Some(_) => {}
            None => found.push((n, pose)),
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    let &(n, pose) = found.first().filter(|f| f.0 >= PATTERN)?;
    // In a grid of stickers many places are about as good.
    let alone = found.get(1).is_none_or(|f| f.0 + 1 < n && f.0 * 4 < n * 3);
    Some((pose, n, n >= SURE && alone))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::both::tests::{block, parts, two};
    use crate::depth::rotation;

    fn sure(laid: Laid) -> Placed {
        match laid {
            Laid::Sure(placed) => placed,
            Laid::Unsure(asked) => panic!("not sure: {}", asked.why),
        }
    }

    fn off(pose: &Pose, right: &Pose, at: &[Vec3]) -> f64 {
        at.iter().map(|&p| distance(pose.apply(p), right.apply(p))).fold(0.0, f64::max)
    }

    fn dots(seed: u64, n: usize) -> Vec<Sticker> {
        let mut s = seed;
        let mut next = || { s ^= s << 13; s ^= s >> 7; s ^= s << 17; (s % 10_000) as f64 / 10_000.0 };
        (0..n).map(|_| Sticker { at: [next() * 600.0, next() * 200.0, next() * 20.0], facing: [0.0, 0.0, 1.0], radius: 3.0, code: None }).collect()
    }

    /// Two parts of something long with stickers all over, of which only some are in both.
    #[test]
    fn stickers_in_both_parts_tell_the_place() {
        let all = dots(0x1234_5678_9abc, 60);
        let pose = Pose { r: rotation([0.4, -2.0, 1.0]), t: [100.0, 2000.0, -300.0] };
        let back = pose.inverse();
        let first: Vec<Sticker> = all.iter().filter(|s| s.at[0] < 360.0).copied().collect();
        let second = |from: f64| -> Vec<Sticker> {
            all.iter().enumerate().filter(|(_, s)| s.at[0] > from).map(|(i, s)| {
                let rough = [i % 3, i % 5, i % 2].map(|v| v as f64 * 0.15 - 0.2);
                Sticker { at: back.apply(std::array::from_fn(|k| s.at[k] + rough[k])), facing: mul(&back.r, s.facing), ..*s }
            }).collect()
        };
        let common = all.iter().filter(|s| (240.0..360.0).contains(&s.at[0])).count();
        let (found, n, sure) = pattern(&first, &second(240.0)).unwrap();
        let by = off(&found, &pose, &[back.apply([300.0, 100.0, 0.0])]);
        println!("{n} of {common} in both, {by:.2} mm off");
        assert!(sure && n + 1 >= common && by < 0.6);
        // Nothing in common, and a grid, which fits in many places.
        assert!(pattern(&first, &second(360.0)).is_none_or(|p| !p.2));
        let grid: Vec<Sticker> = (0..36).map(|i| Sticker { at: [f64::from(i % 6) * 30.0, f64::from(i / 6) * 30.0, 0.0], ..all[0] }).collect();
        assert!(pattern(&grid, &grid[..18]).is_none_or(|p| !p.2));
    }

    #[test]
    fn a_turned_object_is_noticed_on_the_same_table() {
        let scans = std::env::temp_dir().join(format!("einstar-align-turned-{}", std::process::id()));
        for shape in ["thing", "brick"] {
            let dirs = two(&scans.join(shape), shape);
            let [one, other] = dirs.each_ref().map(|d| Scan::open(d, false, &mut |_, _| true).unwrap());
            // Where the table, and tags on it, would have it.
            let around = one.whole.level().inverse().after(&other.whole.level());
            let pairs = Pairs::new(&one, &other);
            println!("{shape}: {:.2?}", pairs.sees(0, other.thing(true).unwrap(), &around));
            assert!(pairs.moved(&around) == Some(true), "{shape}");
            if shape == "brick" {
                // It fits both ways round, and only someone who saw it turned can tell.
                let found = place(&dirs[0], &dirs[1], None, &mut |_, _| true).unwrap();
                assert!(matches!(found, Laid::Unsure(ref a) if a.ways.len() > 1));
            }
        }
        std::fs::remove_dir_all(&scans).unwrap();
    }

    /// The tags cannot tell whether the object or the sheet counts.
    #[test]
    fn an_object_moved_on_a_sheet_of_tags_is_asked_about() {
        let scans = std::env::temp_dir().join(format!("einstar-align-sheet-{}", std::process::id()));
        for beside in [true, false] {
            let ([a, b], [by_thing, by_sheet]) = crate::both::tests::sheet(&scans.join(beside.to_string()), beside);
            let [one, other] = [&a, &b].map(|d| Scan::open(d, true, &mut |_, _| true).unwrap());
            let pairs = Pairs::new(&one, &other);
            assert!(pairs.moved(&by_sheet) == Some(true) && pairs.moved(&by_thing) == Some(false));
            let at: Vec<Vec3> = other.object.as_ref().unwrap().spots.iter().step_by(100).map(|s| s.at).collect();
            let far = by_sheet.inverse().after(&by_thing);
            println!("{} tags, moved by {:.0} mm", Board::of(&other.markers(false)).within(&Board::of(&one.markers(false))).unwrap().1, off(&far, &Pose::default(), &at));
            let tell = |told: Option<&(Place, [Pose; 2])>| place(&a, &b, told, &mut |_, _| true).unwrap();
            if !beside {
                // Nothing else stands there, so the object is what was scanned.
                let placed = sure(tell(None));
                println!("{} {:.2} mm off", placed.say, off(&placed.pose, &by_thing, &at));
                assert!(placed.how == "shape" && off(&placed.pose, &by_thing, &at) < 0.5);
                continue;
            }
            let Laid::Unsure(asked) = tell(None) else { panic!("it was not asked") };
            println!("{}", asked.why);
            assert!(asked.why.contains("Way 1:") && asked.why.contains("Way 2: the tags") && asked.ways.len() == 2 && asked.models.len() == 4);
            // Each can be chosen, and stays what it was.
            for (way, right) in asked.ways.iter().zip([&by_thing, &by_sheet]) {
                let placed = sure(tell(Some(&(Place::At(way.0), asked.levels))));
                println!("{} {:.2} mm off", placed.say, off(&placed.pose, right, &at));
                assert!(placed.how == "chosen" && off(&placed.pose, right, &at) < 0.5);
            }
            // Three places on the sheet lay that on itself. It is enough to put a scan in place, but
            // one scan of both would have the thing twice. Three on the thing are right for both.
            let shown = |right: &Pose, on: [Vec3; 3]| {
                let [to, from] = asked.levels;
                (Place::Points(on.map(|p| (to.apply(right.apply(from.inverse().apply(p))), p)).to_vec()), asked.levels)
            };
            let sheet = shown(&by_sheet, [[-80.0, -80.0, 0.0], [80.0, -80.0, 0.0], [-80.0, 80.0, 0.0]]);
            assert!(off(&sure(tell(Some(&sheet))).pose, &by_sheet, &at) < 0.5);
            let before = crate::frames::list(&scans).len();
            let added = crate::both::add(&a, &b, Some(&sheet), &scans, &mut |_, _| true).err();
            let joined = crate::both::join(&a, &b, &sheet.0, &scans, &mut |_, _| true).err();
            assert!([added, joined].iter().all(|e| e.as_deref() == Some(NOT_THERE)) && crate::frames::list(&scans).len() == before);
            let mut spots: Vec<Vec3> = at.iter().map(|p| asked.levels[1].apply(*p)).collect();
            spots.sort_by(|p, q| p[0].total_cmp(&q[0]));
            let side = spots.iter().copied().max_by(|p, q| p[1].total_cmp(&q[1])).unwrap();
            let thing = shown(&by_thing, [spots[0], spots[spots.len() - 1], side]);
            let (_, told) = crate::both::join(&a, &b, &thing.0, &scans, &mut |_, _| true).unwrap();
            println!("by places on the thing {} mm apart", told["apart_after_mm"]);
            // One scan of both has the thing alone where that was laid on itself.
            let of = |way: usize| {
                let told = (Place::At(asked.ways[way].0), asked.levels);
                let Ok(crate::both::Added::Joined(dir, _)) = crate::both::add(&a, &b, Some(&told), &scans, &mut |_, _| true) else { panic!("not joined") };
                Scan::open(&dir, false, &mut |_, _| true).unwrap().whole.thing.spots.len()
            };
            let (one_thing, all) = (of(0), of(1));
            println!("{one_thing} spots, and {all} by the tags");
            assert!(one_thing * 5 < all);
            // Nor is the object pulled aside by what stood around it.
            let all = crate::settle::together(&[(&a, Pose::default()), (&b, by_thing)], &mut |_, _| true).unwrap();
            println!("{} {:.2} mm off", all.say(&["A", "B"].map(String::from)), off(&all.poses[1], &by_thing, &at));
            assert!(off(&all.poses[1], &by_thing, &at) < 0.3 && all.after < 0.3);
            let nowhere = Pose { t: [500.0, 0.0, 0.0], ..asked.ways[1].0 };
            assert!(place(&a, &b, Some(&(Place::At(nowhere), asked.levels)), &mut |_, _| true).is_err());
            // By the tags alone there is only theirs.
            let Laid::Unsure(asked) = tell(Some(&(Place::Tags, [Pose::default(); 2]))) else { panic!("it was not asked") };
            assert!(asked.ways.len() == 1 && asked.why.contains("Here the tags"));
        }
        std::fs::remove_dir_all(&scans).unwrap();
    }

    /// Without a known level, and with too little on the table to be sure.
    #[test]
    fn what_cannot_be_told_is_asked() {
        let scans = std::env::temp_dir().join(format!("einstar-align-ask-{}", std::process::id()));
        let ([a, b], right) = parts(&scans.join("room"), room, false);
        let found = sure(place(&a, &b, None, &mut |_, _| true).unwrap());
        let ([c, d], _) = parts(&scans.join("bare"), |_| 1e3, true);
        let bare = place(&c, &d, None, &mut |_, _| true);
        std::fs::remove_dir_all(&scans).unwrap();
        let by = off(&found.pose, &right.0, &[right.1.apply([90.0, -30.0, 20.0]), right.1.apply([-90.0, 0.0, 50.0])]);
        println!("{} {by:.2} mm off, a bare table: {}", found.how, match &bare { Ok(Laid::Sure(p)) => format!("sure, {}", p.say), Ok(Laid::Unsure(a)) => a.why.clone(), Err(e) => e.clone() });
        assert!(by < 0.5 && !matches!(bare, Ok(Laid::Sure(_))));
    }

    /// Three blocks and a ledge on a table, each scan from one side and nothing moved.
    fn room(p: Vec3) -> f64 {
        let on = block(p, [-90.0, -25.0, 10.0], [22.0, 25.0, 15.0]).min(block(p, [10.0, -15.0, -35.0], [30.0, 15.0, 12.0]));
        on.min(block(p, [85.0, -35.0, 30.0], [14.0, 35.0, 24.0])).min(block(p, [20.0, -8.0, 60.0], [40.0, 8.0, 9.0]))
    }

    #[test]
    fn parts_of_something_bigger_are_laid_together() {
        let scans = std::env::temp_dir().join(format!("einstar-align-parts-{}", std::process::id()));
        let ([a, b], right) = parts(&scans, room, true);
        let began = std::time::Instant::now();
        let placed = sure(place(&a, &b, None, &mut |_, _| true).unwrap());
        let took = began.elapsed();
        let corners = [[0.0, 0.0, 0.0], [90.0, -30.0, 20.0], [-90.0, 0.0, 50.0]].map(|p| right.1.apply(p));
        let by = off(&placed.pose, &right.0, &corners);
        println!("{} {by:.2} mm off in {took:.1?}: {}", placed.how, placed.say);
        assert!(placed.how == "shape" && by < 0.5);
        // Two ways that end there are one, and nobody has to choose.
        let [one, other] = [&a, &b].map(|d| Scan::open(d, false, &mut |_, _| true).unwrap());
        let pairs = Pairs::new(&one, &other);
        let fits = [0.0, 3.0].map(|by| pairs.whole.there(Pose { t: [placed.pose.t[0] + by, placed.pose.t[1], placed.pose.t[2]], ..placed.pose })).to_vec();
        let both = Found { ways: Ways { fits, how: "shape", doubt: Some("They fit in more than one way") }, object: false, tags: 0, stickers: 0 };
        let end = closer(&pairs, both);
        assert!(end.ways.fits.len() == 1 && end.ways.doubt.is_none() && off(&end.ways.fits[0].pose, &right.0, &corners) < 0.5);
        // What is not there cannot be chosen.
        let only = |p: Place| place(&a, &b, Some(&(p, [Pose::default(); 2])), &mut |_, _| true);
        for (p, word) in [(Place::Tags, "tags"), (Place::Stickers, "stickers")] {
            let why = only(p).err().unwrap();
            assert!(why.contains(word), "{why}");
        }
        // Shown by hand, not quite right, in the scans' own spaces.
        let shown = [[90.0, -70.0, 20.0], [-90.0, -50.0, 10.0], [20.0, -16.0, 60.0]].map(|p: Vec3| {
            let there = right.0.apply(right.1.apply(p));
            ([there[0] + 2.0, there[1], there[2] - 1.5], right.1.apply(p))
        });
        let hand = sure(only(Place::Points(shown.to_vec())).unwrap());
        let by = off(&hand.pose, &right.0, &corners);
        // One scan of both keeps all there was.
        let (dir, told) = crate::both::join(&a, &b, &Place::Own(placed.pose), &scans, &mut |_, _| true).unwrap();
        let joined = Scan::open(&dir, false, &mut |_, _| true).unwrap().whole.thing.spots.len();
        let each = [&a, &b].map(|d| Scan::open(d, false, &mut |_, _| true).unwrap().whole.thing.spots.len());
        std::fs::remove_dir_all(&scans).unwrap();
        println!("{joined} spots of {each:?}, {told}");
        assert!(joined > each[0].max(each[1]) * 11 / 10 && told["apart_after_mm"].as_f64().unwrap() < 0.3);
        println!("by hand {by:.2} mm off: {}", hand.say);
        assert!(hand.how == "chosen" && by < 0.5);
    }

    #[test]
    fn what_someone_shows_counts_without_surfaces_in_both() {
        let scans = std::env::temp_dir().join(format!("einstar-align-hand-{}", std::process::id()));
        let [a, b] = two(&scans, "thing");
        let far = [[0.0, 0.0, 0.0], [50.0, 0.0, 0.0], [0.0, 50.0, 0.0]].map(|p: Vec3| ([p[0] + 9000.0, p[1], p[2]], p));
        let placed = sure(place(&a, &b, Some(&(Place::Points(far.to_vec()), [Pose::default(); 2])), &mut |_, _| true).unwrap());
        std::fs::remove_dir_all(&scans).unwrap();
        println!("{}", placed.say);
        assert!(placed.overlap < 0.02 && placed.say.contains("Hardly any") && distance(placed.pose.t, [9000.0, 0.0, 0.0]) < 1e-3);
    }
}
