//! Finds the flat faces, holes and round posts of a scan by itself, for when nobody has pressed
//! any. What it is not sure of it leaves out.

use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;

use super::{cube, fit, minus, on, Ask, Dot, Fitted, Kind};
use crate::calibration::Vec3;
use crate::finish::length;
use crate::planes::{cross, normalize};
use crate::track::dot;

/// Looked for among about so many points. Only what is found is measured with all of them.
const SOME: usize = 60_000;
/// A face has to be as large, in square mm, and as wide.
const LEAST: f64 = 40.0;
const NARROW: f64 = 4.0;
/// So many degrees a flat face may turn from one end to the other. A strip of something round
/// turns more.
const TURNS: f64 = 2.5;
/// Points of a flat face lie closer to it than this, as the root of the mean square, in mm.
const ROUGH: f64 = 0.15;
/// A large face may be bent a little, as a sheet of paper is: up to so many degrees from one end
/// to the other, and points as far off as this part of its length. A strip of a pipe is narrower
/// than this, in mm, or turns more.
const BOWED: f64 = 10.0;
const BOW: f64 = 0.005;
const WIDE: f64 = 30.0;
/// So much of the way round has to be seen. A rounded edge is a quarter at most.
const ROUND: f64 = 0.4;
/// Points of something round lie closer to it than this part of its radius. Where a thing is only
/// roughly round, such as a bent finger, they do not.
const BENT: f64 = 0.05;
/// Nor does all of its surface lie between two such, this part of its radius apart.
const UNEVEN: f64 = 0.12;
/// So much of what was seen of it has to have points.
const COVERED: f64 = 0.6;
/// So many places are tried for something round.
const TRIES: usize = 60;

/// One point of each cube, with the way the surface faces there, and the side of the cubes.
fn thinned(dots: &[Dot], spacing: f64) -> (Vec<Dot>, f64) {
    let mut side = spacing.max(0.1);
    loop {
        // The two sides of a thin wall are not mixed.
        let mut cubes: HashMap<([i32; 3], u8), (Dot, Vec3)> = HashMap::new();
        for d in dots {
            let most = (0..3).max_by(|&a, &b| d.facing[a].abs().total_cmp(&d.facing[b].abs())).unwrap_or(0);
            let c = cubes.entry((cube(d.at, side as f32), most as u8 * 2 + u8::from(d.facing[most] < 0.0))).or_insert((*d, [0.0; 3]));
            c.1 = std::array::from_fn(|k| c.1[k] + f64::from(d.facing[k]));
        }
        if cubes.len() <= SOME {
            let mut all: Vec<_> = cubes.into_iter().collect();
            // The same scan always gives the same shapes.
            all.sort_unstable_by_key(|c| c.0);
            return (all.into_iter().map(|(_, (d, way))| Dot { facing: normalize(way).map(|v| v as f32), ..d }).collect(), side);
        }
        side *= (cubes.len() as f64 / SOME as f64).sqrt().max(1.1);
    }
}

/// A small piece of the surface.
struct Piece {
    dots: Vec<usize>,
    at: Vec3,
    way: Vec3,
    /// 1 when all of it faces one way.
    even: f64,
}

fn pieces(dots: &[Dot], side: f64) -> HashMap<[i32; 3], Vec<Piece>> {
    let mut cubes: HashMap<[i32; 3], Vec<Piece>> = HashMap::new();
    for (i, d) in dots.iter().enumerate() {
        let all = cubes.entry(cube(d.at, side as f32)).or_default();
        // Around an edge there are several in one cube.
        match all.iter_mut().find(|p| dot(p.way, d.way()) > 0.8 * length(p.way)) {
            Some(p) => {
                p.dots.push(i);
                p.at = std::array::from_fn(|k| p.at[k] + d.place()[k]);
                p.way = std::array::from_fn(|k| p.way[k] + d.way()[k]);
            }
            None => all.push(Piece { dots: vec![i], at: d.place(), way: d.way(), even: 0.0 }),
        }
    }
    for p in cubes.values_mut().flatten() {
        let n = p.dots.len() as f64;
        (p.at, p.even, p.way) = (p.at.map(|v| v / n), length(p.way) / n, normalize(p.way));
    }
    cubes
}

/// Places on what may be flat faces, the largest first.
fn flats(dots: &[Dot], side: f64, spacing: f64) -> Vec<(usize, Vec<usize>)> {
    let all = pieces(dots, side);
    let mut order: Vec<([i32; 3], usize)> = all.iter().flat_map(|(c, p)| (0..p.len()).map(|k| (*c, k))).filter(|(c, k)| all[c][*k].dots.len() >= 4).collect();
    order.sort_unstable_by(|a, b| all[&b.0][b.1].even.total_cmp(&all[&a.0][a.1].even).then(a.cmp(b)));
    let (mut used, mut out) = (HashSet::new(), Vec::new());
    for start in order {
        if !used.insert(start) {
            continue;
        }
        let first = &all[&start.0][start.1];
        let (mut open, mut of) = (vec![start], Vec::new());
        while let Some((c, k)) = open.pop() {
            of.extend(&all[&c][k].dots);
            for i in 0..27 {
                let next = [c[0] + i / 9 - 1, c[1] + i / 3 % 3 - 1, c[2] + i % 3 - 1];
                for (k, p) in all.get(&next).into_iter().flatten().enumerate() {
                    if dot(p.way, first.way) > 0.99 && dot(minus(p.at, first.at), first.way).abs() < 0.3 + 0.02 * length(minus(p.at, first.at)) && used.insert((next, k)) {
                        open.push((next, k));
                    }
                }
            }
        }
        if of.len() as f64 * spacing * spacing >= LEAST / 2.0 {
            let seed = *first.dots.iter().min_by(|a, b| length(minus(dots[**a].place(), first.at)).total_cmp(&length(minus(dots[**b].place(), first.at)))).unwrap_or(&first.dots[0]);
            out.push((seed, of));
        }
    }
    out.sort_by_key(|o| std::cmp::Reverse(o.1.len()));
    out
}

/// The points of a shape as far as it was found, a little over its edges.
fn of<'a>(f: &'a Fitted, dots: &'a [Dot], spacing: f64) -> impl Iterator<Item = usize> + 'a {
    let band = (4.0 * f.scatter).clamp(0.15, 0.5);
    let more = 1.0 + spacing;
    let across = cross(f.form.way, f.along);
    dots.iter().enumerate().filter(move |(_, d)| {
        let q = minus(d.place(), f.form.at);
        let inside = if f.form.kind == Kind::Plane {
            dot(q, f.along).abs() <= f.size[0] / 2.0 + more && dot(q, across).abs() <= f.size[1] / 2.0 + more
        } else {
            dot(q, f.form.way).abs() <= f.size[0] / 2.0 + more
        };
        inside && on(&f.form, d, band)
    }).map(|(i, _)| i)
}

fn without(dots: &mut Vec<Dot>, these: &HashSet<usize>) {
    let mut i = 0;
    dots.retain(|_| {
        i += 1;
        !these.contains(&(i - 1))
    });
}

/// How many degrees the surface turns from one end to the other, without its rounded edges.
fn turns(f: &Fitted, dots: &[Dot], of: &[usize]) -> f64 {
    let across = cross(f.form.way, f.along);
    [(f.along, f.size[0]), (across, f.size[1])].into_iter().map(|(to, long)| {
        let half = 0.35 * long;
        let (mut n, mut x, mut y, mut xx, mut xy) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for d in of.iter().map(|i| &dots[*i]) {
            let (at, leans) = (dot(minus(d.place(), f.form.at), to), dot(d.way(), to));
            if at.abs() <= half {
                (n, x, y, xx, xy) = (n + 1.0, x + at, y + leans, xx + at * at, xy + at * leans);
            }
        }
        let under = n * xx - x * x;
        if under > 1e-9 { ((n * xy - x * y) / under * long).to_degrees().abs() } else { 90.0 }
    }).fold(0.0, f64::max)
}

/// Whether the surface around here bends one way only, as something round does.
fn round_there(dots: &[Dot], at: Vec3, way: Vec3, reach: f64) -> bool {
    let (mut n, mut sum, mut m) = (0.0, [0.0; 3], [[0.0; 3]; 3]);
    for d in dots.iter().filter(|d| length(minus(d.place(), at)) <= reach && dot(d.way(), way) > 0.1) {
        let w = d.way();
        n += 1.0;
        for i in 0..3 {
            sum[i] += w[i];
            (0..3).for_each(|j| m[i][j] += w[i] * w[j]);
        }
    }
    if n < 30.0 || length(sum) / n > 0.997 {
        return false;
    }
    // The way that least of them face is the axis: the squares of how far they do add up to 1.
    let times = |v: Vec3| -> Vec3 { std::array::from_fn(|i| v[i] - (0..3).map(|j| m[i][j] / n * v[j]).sum::<f64>()) };
    let mut axis = normalize(cross(way, if way[0].abs() < 0.7 { [1.0, 0.1, 0.0] } else { [0.1, 1.0, 0.0] }));
    (0..60).for_each(|_| axis = normalize(times(axis)));
    let along = 1.0 - dot(axis, times(axis));
    let bent = 1.0 - (length(sum) / n).powi(2);
    along < 0.02 && along < 0.25 * bent
}

/// How much of the surface a shape is, in square mm.
fn area(f: &Fitted, points: usize, spacing: f64) -> f64 {
    if f.form.kind == Kind::Plane { points as f64 * spacing * spacing } else { TAU * f.form.radius * f.size[0] * f.seen }
}

/// Whether both are of the same surface.
pub fn same(a: &Fitted, b: &Fitted) -> bool {
    let (p, q) = (&a.form, &b.form);
    let apart = minus(q.at, p.at);
    let straight = p.kind == q.kind && p.hollow == q.hollow && length(cross(p.way, q.way)) < 0.05 && (p.radius - q.radius).abs() < 0.3;
    let z = dot(apart, p.way);
    if p.kind == Kind::Plane {
        let across = cross(p.way, a.along);
        straight && dot(p.way, q.way) > 0.0 && z.abs() < a.most.max(0.3) && dot(apart, a.along).abs() < a.size[0] / 2.0 && dot(apart, across).abs() < a.size[1] / 2.0
    } else {
        straight && length(std::array::from_fn(|k| apart[k] - p.way[k] * z)) < 0.3 && z.abs() < (a.size[0] + b.size[0]) / 2.0
    }
}

/// The largest flat faces of the surface and then its largest holes and round posts, at most so
/// many in all, each laid through all the points like one that was pressed. Empty when there is
/// none it is sure of. Ends with what it has when `off` says so.
pub fn propose(dots: &[Dot], spacing: f64, most: usize, off: &(dyn Fn() -> bool + Sync)) -> Vec<Fitted> {
    seek(dots, spacing, most, off).into_iter().map(|(f, _)| f).collect()
}

/// The same, each with how far off a point of it may lie where that is more than usual: for a
/// face that is bent a little.
pub fn seek(dots: &[Dot], spacing: f64, most: usize, off: &(dyn Fn() -> bool + Sync)) -> Vec<(Fitted, Option<f64>)> {
    let (some, apart) = thinned(dots, spacing);
    let least = (6.0 * spacing).max(3.0);
    let ask = |kind, d: &Dot, near| Ask { kind, at: vec![d.place()], near, grow: true, within: None };
    let flat = |d: &Dot, near, within| Ask { within, ..ask(Kind::Plane, d, Some(near)) };
    let mut free = vec![true; some.len()];
    type Found = Vec<(f64, (Fitted, Option<f64>))>;
    let (mut planes, mut rounds): (Found, Found) = (Vec::new(), Vec::new());

    for (seed, near) in flats(&some, (4.0 * apart).max(3.0), apart).into_iter().take(3 * most) {
        if off() || planes.len() >= most {
            break;
        }
        if near.iter().filter(|i| free[**i]).count() * 2 < near.len() {
            continue;
        }
        // Most of what is none shows with a few points already, which takes much less time.
        let good = |f: &Fitted| {
            let on: Vec<usize> = of(f, &some, apart).collect();
            let large = area(f, on.len(), apart);
            if f.size[1] < NARROW || large < LEAST || planes.iter().any(|(_, (p, _))| same(p, f)) {
                return None;
            }
            let turns = turns(f, &some, &on);
            let even = f.scatter <= ROUGH && turns <= TURNS;
            (even || f.size[1] >= WIDE && f.scatter <= BOW * f.size[0] && turns <= BOWED).then_some((large, on, even))
        };
        let near = (6.0 * apart).max(least);
        let Ok(first) = fit(&some, apart, &flat(&some[seed], near, None)) else { continue };
        let Some((_, _, even)) = good(&first) else { continue };
        // What is bent is taken whole, not only the middle of it.
        let mut within = (!even).then(|| (0.01 * first.size[1]).clamp(0.5, 1.0));
        let Ok(mut f) = fit(dots, spacing, &flat(&some[seed], if even { least } else { near }, within)) else { continue };
        // It may go on. Something round does so until it turns too much, and is refused.
        if let Some(more) = within.map(|mm| 2.0 * mm)
            && let Ok(next) = fit(dots, spacing, &flat(&some[seed], near, Some(more)))
            && next.points * 20 > f.points * 21
        {
            (f, within) = (next, Some(more));
        }
        let Some((large, on, _)) = good(&f) else { continue };
        // The rest of a face that is there already.
        if on.iter().filter(|i| free[**i]).count() * 2 < on.len() {
            continue;
        }
        on.iter().for_each(|i| free[*i] = false);
        if let Some(mm) = within {
            // Its rim may be bent more, and is no face of its own.
            let rim = some.iter().enumerate().filter(|(_, d)| length(minus(d.place(), f.form.at)) < 0.75 * f.size[0] && super::on(&f.form, d, 3.0 * mm));
            rim.for_each(|(i, _)| free[i] = false);
        }
        planes.push((large, (f, within)));
    }

    // What is round is among the rest.
    let mut rest: Vec<Dot> = some.iter().zip(&free).filter(|(_, free)| **free).map(|(d, _)| *d).collect();
    let mut places: Vec<(Vec3, Vec3)> = pieces(&rest, (6.0 * apart).max(5.0)).into_iter().flat_map(|(_, p)| p).filter(|p| p.dots.len() >= 6).map(|p| (p.at, p.way)).collect();
    places.sort_unstable_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.0[1].total_cmp(&b.0[1])).then(a.0[2].total_cmp(&b.0[2])));
    let mut tried = 0;
    // First a few from everywhere, then what lies between them.
    let n = places.len();
    // Each once: these are primes, and the number of places is no multiple of the one taken.
    let stride = [61, 67, 71, 73].into_iter().find(|s| n % s != 0).unwrap_or(1);
    for step in (0..n).map(|i| i * stride % n) {
        if off() || rounds.len() >= most || tried >= TRIES {
            break;
        }
        let (at, way) = places[step];
        let Some(d) = rest.iter().filter(|d| dot(d.way(), way) > 0.7).map(|d| (length(minus(d.place(), at)), d)).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|d| d.0 < 2.0 * apart + 1.0).map(|d| *d.1) else { continue };
        let Some(reach) = [1.0, 2.5, 5.0].map(|k| k * least.max(4.0 * apart)).into_iter().find(|r| round_there(&rest, d.place(), d.way(), *r)) else { continue };
        tried += 1;
        // Most places are of nothing round, which a few points tell as well.
        let Ok(about) = fit(&rest, apart, &ask(Kind::Cylinder, &d, Some(reach))) else { continue };
        if about.seen < 0.8 * ROUND {
            // A rounded edge is not looked at again.
            let edge: HashSet<usize> = of(&about, &rest, apart).collect();
            without(&mut rest, &edge);
            continue;
        }
        let Ok(f) = fit(dots, spacing, &ask(Kind::Cylinder, &d, Some(reach))) else { continue };
        if f.seen < ROUND || f.size[0] < 1.5 || area(&f, 0, apart) < LEAST / 2.0 || f.scatter > (BENT * f.form.radius).min(0.3) || f.uneven[0].is_some_and(|mm| mm > UNEVEN * f.form.radius + 0.1) || f.sure > 0.05 * f.form.radius + 0.15 || rounds.iter().any(|(_, (r, _))| same(r, &f)) {
            continue;
        }
        let on: HashSet<usize> = of(&f, &rest, apart).collect();
        // A groove between two things is there only here and there.
        if (on.len() as f64) * apart * apart < COVERED * area(&f, 0, apart) {
            continue;
        }
        without(&mut rest, &on);
        rounds.push((area(&f, 0, apart), (f, None)));
    }

    for all in [&mut planes, &mut rounds] {
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
    }
    // Many faces do not crowd out the holes.
    rounds.truncate(most.saturating_sub(planes.len()).max(most / 3));
    planes.truncate(most - rounds.len());
    planes.into_iter().chain(rounds).map(|(_, f)| f).collect()
}
