//! Tells someone who looks at the object and not at the screen how the scan goes: with short
//! quiet sounds, and with the light on the scanner.

use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::depth::Live;

/// What there is to tell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hint {
    /// The scanner does not find its place.
    Lost,
    Near,
    Far,
    /// What is in view has been seen often and well.
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cue {
    Hint(Hint),
    /// It knows its place again.
    Found,
}

impl Hint {
    /// A name for programs, and words for people.
    pub fn json(self) -> Value {
        let (name, say) = match self {
            Hint::Lost => ("lost", "Lost: go back to a part that is already scanned"),
            Hint::Near => ("near", "Too near: move back a little"),
            Hint::Far => ("far", "Too far: go closer"),
            Hint::Done => ("done", "This area is done: go on to the next"),
        };
        json!({ "name": name, "say": say })
    }
}

const FILE: &str = "sounds.json";

/// Whether sounds were wanted last time; None if nobody ever said.
pub fn load(scans: &Path) -> Option<bool> {
    serde_json::from_slice::<Value>(&std::fs::read(scans.join(FILE)).ok()?).ok()?["on"].as_bool()
}

pub fn save(scans: &Path, on: bool) -> Result<(), String> {
    let file = scans.join(FILE);
    std::fs::create_dir_all(scans).and_then(|()| std::fs::write(&file, json!({ "on": on }).to_string())).map_err(|e| format!("{}: {e}", file.display()))
}

/// For a light that goes to and fro between two colours: which one it is now.
pub fn blink() -> bool {
    SystemTime::now().duration_since(UNIX_EPOCH).is_ok_and(|t| t.as_millis() / 400 % 2 == 0)
}

/// Closer than the first the scanner loses sight of things easily, and farther than the second
/// depth is noisy. It takes the inner ones to count as good again, in mm. In 15 saved scans 2 to 3 of
/// 100 frames were lost from 200 to 230 mm, no more than farther away, but 11 below 200 and 60 beyond 700.
const NEAR: [f64; 2] = [210.0, 225.0];
const FAR: [f64; 2] = [700.0, 650.0];
/// So long it has to last before it is told. One bad frame passes by itself.
const LASTS: Duration = Duration::from_millis(600);
/// Going along slowly, one area after the other is done; that is not worth a tone each time.
const SELDOM: Duration = Duration::from_secs(6);
/// How long the light shows that an area is done.
const SHOWN: Duration = Duration::from_millis(1200);

/// How far away what the scanner points at is, in mm: the middle of what there is in the
/// middle quarter of a depth image. None when hardly anything is there.
pub fn distance(depth: &[u16], [near, far]: [f64; 2]) -> Option<f64> {
    let seen = (near * 10.0).max(1.0) as u16..=(far * 10.0).min(65535.0) as u16;
    let (w, h) = Live::SIZE;
    let mut found: Vec<u16> = (h / 4..h * 3 / 4).step_by(8).flat_map(|y| depth[y * w + w / 4..y * w + w * 3 / 4].iter().step_by(8).copied()).filter(|z| seen.contains(z)).collect();
    let all = h.div_ceil(16) * w.div_ceil(16);
    if found.len() * 20 < all {
        return None;
    }
    let middle = found.len() / 2;
    Some(f64::from(*found.select_nth_unstable(middle).1) / 10.0)
}

#[derive(Default)]
pub struct Coach {
    /// What was told last and still holds.
    hint: Option<Hint>,
    /// What seems to be the case now, and since when.
    seems: Option<(Option<Hint>, Instant)>,
    /// The last distance there was.
    away: Option<f64>,
    /// It was lost, or lay still, and has not found its place since.
    lost: bool,
    /// An area was done, and nothing new has come into view since.
    done: bool,
    /// When an area was last told to be done.
    praised: Option<Instant>,
}

impl Coach {
    /// How the next frame went: whether it found its place, how far away things are, and how
    /// much of what is in view is done. Returns what to tell now.
    pub fn look(&mut self, placed: bool, away: Option<f64>, done: f64, now: Instant) -> Option<Cue> {
        let was = self.hint;
        let [near, far] = [(NEAR, Hint::Near, 1.0), (FAR, Hint::Far, -1.0)].map(|(edge, hint, sign)| {
            let edge = edge[usize::from(was == Some(hint))];
            // Without any depth it is as it was a moment ago.
            away.or(self.away.filter(|_| !placed)).is_some_and(|d| (d - edge) * sign < 0.0)
        });
        self.away = away.or(self.away);
        let nothing = away.is_none();
        let seems = match () {
            () if near && (placed || nothing) => Some(Hint::Near),
            () if far && (placed || nothing) => Some(Hint::Far),
            () if !placed => Some(Hint::Lost),
            () => None,
        };
        let since = match self.seems {
            Some((before, since)) if before == seems => since,
            _ => now,
        };
        self.seems = Some((seems, since));
        let sure = now.duration_since(since) >= LASTS;
        if placed && self.lost {
            (self.lost, self.hint) = (false, None);
            return Some(Cue::Found);
        }
        self.done &= !placed || done > 0.6;
        if sure && seems.is_some() && seems != was {
            self.hint = seems;
            self.lost |= seems == Some(Hint::Lost);
            return seems.map(Cue::Hint);
        }
        if seems.is_none() {
            if !self.done && done > 0.92 && sure && self.praised.is_none_or(|t| now.duration_since(t) > SELDOM) {
                (self.done, self.hint, self.seems, self.praised) = (true, Some(Hint::Done), Some((None, now)), Some(now));
                return Some(Cue::Hint(Hint::Done));
            }
            let passed = now.duration_since(since) >= if was == Some(Hint::Done) { SHOWN } else { LASTS };
            self.hint = was.filter(|_| !passed);
        }
        None
    }

    /// The scanner was picked up after lying still: it is told when it knows its place.
    pub fn woken(&mut self) {
        *self = Coach { lost: true, ..Coach::default() };
    }

    pub fn clear(&mut self) {
        *self = Coach::default();
    }

    pub fn hint(&self) -> Option<Hint> {
        self.hint
    }
}

/// Plays one, if this computer can. Returns at once.
pub fn play(cue: Cue) {
    sound::play(cue);
}

mod sound {
    use super::{Cue, Hint};

    /// Samples a second.
    const RATE: u32 = 22_050;
    /// As loud as this share of what is possible.
    const LOUD: f64 = 0.14;

    /// What each sounds like: tones with their pitch in Hz and length in seconds, 0 Hz for a
    /// rest. Going down is bad, going up is good, high is near, low is far.
    fn tones(cue: Cue) -> &'static [(f64, f64)] {
        match cue {
            Cue::Hint(Hint::Lost) => &[(440.0, 0.13), (311.0, 0.22)],
            Cue::Found => &[(523.0, 0.09), (784.0, 0.16)],
            Cue::Hint(Hint::Near) => &[(988.0, 0.06), (0.0, 0.05), (988.0, 0.06), (0.0, 0.05), (988.0, 0.06)],
            Cue::Hint(Hint::Far) => &[(247.0, 0.12), (0.0, 0.07), (247.0, 0.12)],
            Cue::Hint(Hint::Done) => &[(1047.0, 0.45)],
        }
    }

    /// The sound as a WAV file.
    pub fn wav(cue: Cue) -> Vec<u8> {
        let mut samples: Vec<i16> = Vec::new();
        for &(pitch, long) in tones(cue) {
            let n = (long * f64::from(RATE)) as usize;
            samples.extend((0..n).map(|i| {
                let t = i as f64 / f64::from(RATE);
                // Begins and ends softly, or it would click.
                let edge = (t / 0.008).min((long - t) / 0.02).clamp(0.0, 1.0);
                let fades = (-3.0 * t / long).exp();
                let wave = |k: f64| (t * pitch * k * std::f64::consts::TAU).sin();
                ((wave(1.0) + 0.25 * wave(2.0)) * 0.8 * edge * fades * LOUD * f64::from(i16::MAX)) as i16
            }));
        }
        let bytes = samples.len() as u32 * 2;
        let mut out = Vec::with_capacity(44 + bytes as usize);
        out.extend(b"RIFF");
        out.extend((36 + bytes).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        // Plain samples, one channel.
        out.extend([1u16, 1].map(u16::to_le_bytes).concat());
        out.extend([RATE, RATE * 2].map(u32::to_le_bytes).concat());
        out.extend([2u16, 16].map(u16::to_le_bytes).concat());
        out.extend(b"data");
        out.extend(bytes.to_le_bytes());
        out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        out
    }

    /// On a thread of its own, as opening the loudspeaker can take a while.
    #[cfg(windows)]
    pub fn play(cue: Cue) {
        use std::sync::mpsc::{sync_channel, SyncSender};
        use std::sync::LazyLock;
        #[link(name = "winmm")]
        unsafe extern "system" {
            fn PlaySoundW(sound: *const u8, module: isize, flags: u32) -> i32;
        }
        const NO_DEFAULT: u32 = 0x2;
        const IN_MEMORY: u32 = 0x4;
        static PLAYER: LazyLock<SyncSender<Cue>> = LazyLock::new(|| {
            let (send, cues) = sync_channel::<Cue>(1);
            std::thread::spawn(move || {
                for cue in cues {
                    let file = wav(cue);
                    // SAFETY: a whole WAV file, which stays until it was played. Without a
                    // loudspeaker nothing happens.
                    unsafe { PlaySoundW(file.as_ptr(), 0, IN_MEMORY | NO_DEFAULT) };
                }
            });
            send
        });
        // One that comes while two wait is not worth hearing later.
        PLAYER.try_send(cue).ok();
    }

    #[cfg(not(windows))]
    pub fn play(_: Cue) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames every 90 ms: whether they were placed, the distance, and the share that is done.
    fn tell(coach: &mut Coach, clock: &mut Instant, frames: impl IntoIterator<Item = (bool, Option<f64>, f64)>) -> Vec<Cue> {
        let mut told = Vec::new();
        for (placed, away, done) in frames {
            *clock += Duration::from_millis(90);
            told.extend(coach.look(placed, away, done, *clock));
        }
        told
    }

    fn times(n: usize, placed: bool, away: impl Into<Option<f64>>, done: f64) -> impl Iterator<Item = (bool, Option<f64>, f64)> {
        std::iter::repeat_n((placed, away.into(), done), n)
    }

    #[test]
    fn tells_once_what_lasts() {
        let (mut coach, mut now) = (Coach::default(), Instant::now());
        let good = |n| times(n, true, 400.0, 0.1);
        // A few frames without a place are nothing to tell.
        assert!(tell(&mut coach, &mut now, good(10).chain(times(4, false, 400.0, 0.0)).chain(good(10))).is_empty());
        assert_eq!(tell(&mut coach, &mut now, times(60, false, 400.0, 0.0)), [Cue::Hint(Hint::Lost)]);
        assert_eq!(coach.hint(), Some(Hint::Lost));
        assert_eq!(tell(&mut coach, &mut now, good(20)), [Cue::Found]);
        assert_eq!(coach.hint(), None);
    }

    #[test]
    fn near_and_far_do_not_flutter() {
        let (mut coach, mut now) = (Coach::default(), Instant::now());
        // To and fro across the edge.
        let edge = (0..60).map(|i| (true, Some(if i % 16 < 8 { 205.0 } else { 215.0 }), 0.0));
        assert_eq!(tell(&mut coach, &mut now, edge), [Cue::Hint(Hint::Near)]);
        // Closer still nothing is seen at all, which is no other trouble.
        assert!(tell(&mut coach, &mut now, times(20, false, None, 0.0)).is_empty());
        assert!(tell(&mut coach, &mut now, times(20, true, 400.0, 0.0)).is_empty());
        assert_eq!(coach.hint(), None);
        assert_eq!(tell(&mut coach, &mut now, times(20, true, 750.0, 0.0)), [Cue::Hint(Hint::Far)]);
        // Far away and lost.
        assert_eq!(tell(&mut coach, &mut now, times(20, false, 400.0, 0.0)), [Cue::Hint(Hint::Lost)]);
    }

    /// The scanner put down on a desk sees it from 225 mm, and many good scans begin there.
    #[test]
    fn a_usual_distance_is_not_too_near() {
        let (mut coach, mut now) = (Coach::default(), Instant::now());
        assert!(tell(&mut coach, &mut now, times(60, true, 225.0, 0.0)).is_empty());
    }

    #[test]
    fn an_area_is_done_once() {
        let (mut coach, mut now) = (Coach::default(), Instant::now());
        let grows = (0..100).map(|i| (true, Some(400.0), (f64::from(i) / 50.0).min(1.0)));
        assert_eq!(tell(&mut coach, &mut now, grows), [Cue::Hint(Hint::Done)]);
        assert_eq!(coach.hint(), None, "shown for a moment");
        assert!(tell(&mut coach, &mut now, times(20, true, 400.0, 0.8).chain(times(20, true, 400.0, 1.0))).is_empty());
        now += SELDOM;
        assert_eq!(tell(&mut coach, &mut now, times(5, true, 400.0, 0.3).chain(times(5, true, 400.0, 1.0))), [Cue::Hint(Hint::Done)]);
    }

    #[test]
    fn says_when_it_goes_on_after_lying_still() {
        let (mut coach, mut now) = (Coach::default(), Instant::now());
        coach.woken();
        assert_eq!(tell(&mut coach, &mut now, times(3, false, 400.0, 0.0).chain(times(9, true, 400.0, 0.0))), [Cue::Found]);
    }

    /// Short, quiet, and no two alike. With `SOUNDS` set to a folder it writes them there.
    #[test]
    fn sounds_are_short_quiet_and_distinct() {
        let all = [Cue::Hint(Hint::Lost), Cue::Found, Cue::Hint(Hint::Near), Cue::Hint(Hint::Far), Cue::Hint(Hint::Done)];
        let files = all.map(sound::wav);
        for (cue, file) in all.iter().zip(&files) {
            let samples: Vec<i32> = file[44..].chunks(2).map(|b| i32::from(i16::from_le_bytes([b[0], b[1]]))).collect();
            let loudest = samples.iter().map(|v| v.abs()).max().unwrap();
            assert!(samples.len() < 22_050 / 2 && (2000..6000).contains(&loudest), "{cue:?}: {} samples, {loudest}", samples.len());
            assert!(samples[0].abs() < 50 && samples[samples.len() - 1].abs() < 50, "{cue:?} clicks");
            if let Ok(folder) = std::env::var("SOUNDS") {
                std::fs::write(std::path::Path::new(&folder).join(format!("{cue:?}.wav").replace(['(', ')'], "")), file).unwrap();
            }
        }
        assert!((0..5).all(|i| (0..i).all(|k| files[i] != files[k])));
    }
}
