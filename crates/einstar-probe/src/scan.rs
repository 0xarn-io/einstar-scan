//! Joins depth images into one model while the scanner moves.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rayon::prelude::*;
use serde_json::{json, Value};

use crate::calibration::{mul, Calibration, Camera, Vec3};
use crate::capture::{self, HEIGHT, WIDTH};
use crate::cover::Cover;
use crate::steep::Sides;
use crate::depth::{self, rotation, Live};
use crate::frames::{Notes, Recording};
use crate::gpu::Card;
use crate::infrared::chosen;
use crate::landmarks::Landmarks;
use crate::mesh::Mesh;
use crate::outside::{self, Guess, Lead, Mount, Pretend};
use crate::rays;
use crate::refine::spread;
use crate::markers::Ticked;
use crate::stickers::{self, Board, Sticker, PATTERN};
use crate::tags::Seen;
use crate::texture::Texture;
use crate::track::{dot, rough, settle, Fit, Look, Pose, Probe, Surface};
use crate::upright;
use crate::volume::{Corner, Picture, Sight, Tiles, Volume, RAY_STEP};

/// Distances from the scanner that are used unless chosen otherwise, in mm.
pub const RANGE: [f64; 2] = [0.0, 1000.0];

/// Size of the colour pictures that are blended in.
pub const PICTURE: (usize, usize) = (WIDTH / 2, HEIGHT / 2);
/// Places looked at closely per frame when the way is lost.
const TRIES: usize = 3;
/// The same where something outside says it is, and how far apart two places there are two: ribs
/// can be as close as that.
const ENDS: usize = 6;
const TWIN: (f64, f64) = (4.0, 2.0);
/// Every how many pixels a place seen along the way is remembered, to find back to.
const MEMORY: usize = 8;
/// Frames in a row that may be followed by the movement from one to the next only, without
/// adding them to the model.
const COAST: usize = 30;
/// Frames that may show nothing before the scanner can be anywhere.
const BLINK: usize = 5;
/// Camera frames that may be missing before the scanner can be anywhere.
const PAUSE: u32 = 15;
/// `unsure` from here on: the place is only likely, and this many frames have to confirm it.
const LIKELY: usize = 2;
const CONFIRM: usize = 3;
/// Fewer frames show too little of what the object stands on.
const STAND_AFTER: usize = 10;
/// A shape that holds less than this may let the image slide.
const FIRM: f64 = 0.01;
/// Patterns that are alike by this much are the same without doubt.
const CLEAR: f64 = 0.85;
/// So much must the pattern be alike at a place found by searching. A keyboard laid two
/// keys off is alike by 0.75, and going along with the scanner does not prove it right.
const FOUND: f64 = 0.8;
/// Right after frames that could not be placed, nearly all right places agree by more than
/// this, and most wrong ones by less. A clear pattern does not make up for it: a place 34 mm
/// off was alike by 0.87.
const STEADY: f64 = 0.8;
/// So many known stickers hold a place whatever the shape says.
const HELD: usize = 3;
/// Views compared per frame when the way is lost; with more places they take turns.
const VIEWS: usize = 96;
/// A scan that has fewer frames than this starts over after being lost for as many.
pub const EARLY: usize = 10;
/// How far apart surfaces may be at first, in mm: near the predicted place, and anywhere.
const CLOSE: f64 = 8.0;
const WIDE: f64 = 25.0;

/// Pixels that make it worth adding an image whose place is known.
pub const LITTLE: usize = 50;

/// What became of one depth image.
#[derive(Clone, Debug)]
pub struct Step {
    pub pose: Pose,
    /// Why it was not added to the model.
    pub problem: Option<&'static str>,
    pub fit: Option<Fit>,
    /// Something outside told where to look, and the place was found there.
    pub led: bool,
}

/// What was seen at some place along the way.
struct Place {
    sight: Sight,
    /// The middle of it, from its own view.
    middle: Vec3,
    texture: Option<Arc<Texture>>,
    landmarks: Option<Arc<Landmarks>>,
}

/// What a frame showed, from its own view.
struct Last {
    id: u32,
    sight: Sight,
    stickers: Board,
    texture: Option<Arc<Texture>>,
    landmarks: Option<Arc<Landmarks>>,
}

impl Place {
    fn look(&self) -> Option<Look<'_>> {
        self.texture.as_ref().map(|texture| Look { texture, sight: &self.sight })
    }
}

pub struct Scan {
    volume: Volume,
    size: (usize, usize),
    /// Colour camera with its picture's half-size pixels.
    camera: Camera,
    /// Grid space from the scanner's view, as far as it is known; see `known` and `unsure`.
    pose: Pose,
    /// The levelled space of the finished model, from grid space.
    pub level: Pose,
    /// Where the first frame was taken from.
    first: Pose,
    /// The upper sides of all pictures in the model, added up.
    above: Vec3,
    /// The last movement, per camera frame.
    motion: Pose,
    pub frames: usize,
    /// Frames in a row that were not placed.
    lost: usize,
    /// `pose` leads on from where the model was last met, frame by frame.
    known: bool,
    /// `pose` was found by searching and this many more frames have to confirm it.
    unsure: usize,
    /// The last places come from a movement that may be a slip along something regular.
    doubt: bool,
    /// Where searching found it.
    found: Pose,
    /// The last frame that showed something.
    last: Option<Last>,
    /// Places seen along the way and what was seen from there, to find back from.
    places: Vec<Place>,
    /// Reference stickers seen along the way.
    pub board: Board,
    /// The stickers the last picture showed, from the scanner's view.
    pub seen: Vec<Sticker>,
    /// For the next frame, in case it has no colour picture: another one to look for stickers in,
    /// of the same size, and what took it, at its full size.
    pub instead: Option<(Vec<u8>, Camera)>,
    /// For the next frame: the stickers that were saved with it.
    pub saved: Vec<Sticker>,
    /// What took the picture that the last stickers were looked for in, when not the colour camera.
    eye: Option<Camera>,
    /// The first frame showed something flat to stand on, now at height 0.
    pub table: bool,
    /// How often and how well each place was seen.
    pub cover: Cover,
    /// The sides that are only seen too flat.
    pub sides: Sides,
    /// Counts how often the scan started over by itself.
    pub run: u32,
    /// Only what lies between these distances from the scanner is used, in mm.
    pub range: [f64; 2],
    /// The kinds of stickers and tags that are looked for.
    pub markers: Ticked,
    /// Where something fixed to the scanner says that the next frame is taken from. Only tells
    /// where to look.
    pub outside: Option<Guess>,
    /// The model as it is now, from the places that were asked for, and whether smooth.
    views: Mutex<Vec<(bool, Arc<Sight>)>>,
}

impl Scan {
    pub fn new(card: &Card, spacing: f64) -> Result<Self, String> {
        Ok(Scan {
            volume: Volume::new(card, Live::SIZE, PICTURE.0 * PICTURE.1, spacing)?,
            views: Mutex::default(),
            size: Live::SIZE,
            camera: Camera { fx: 1.0, fy: 1.0, cx: 0.0, cy: 0.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] },
            pose: Pose::default(),
            level: Pose::default(),
            first: Pose::default(),
            above: [0.0; 3],
            motion: Pose::default(),
            frames: 0,
            lost: 0,
            known: false,
            unsure: 0,
            doubt: false,
            found: Pose::default(),
            last: None,
            places: Vec::new(),
            board: Board::default(),
            seen: Vec::new(),
            instead: None,
            saved: Vec::new(),
            eye: None,
            table: false,
            cover: Cover::default(),
            sides: Sides::default(),
            run: 0,
            range: RANGE,
            markers: Ticked::default(),
            outside: None,
        })
    }

    /// Sets what the next images are taken with: the lens of the depth images, and the
    /// colour camera at its full size. Both change a little between sessions.
    pub fn aim(&mut self, lens: [f64; 3], camera: &Camera) {
        self.volume.lens = lens;
        self.camera = half_size(camera);
        self.forget_views();
    }

    /// The stickers in a colour picture. `camera` is what took it, at its full size.
    pub fn stickers(color: Option<&[u8]>, camera: &Camera, surface: &Surface, markers: &Ticked) -> Vec<Sticker> {
        Self::stickers_and_tags(color, camera, surface, markers).0
    }

    /// The same, and the tags that were read where the depth image does not tell their place.
    pub fn stickers_and_tags(color: Option<&[u8]>, camera: &Camera, surface: &Surface, markers: &Ticked) -> (Vec<Sticker>, Vec<Seen>) {
        color.and_then(|rgb| picture(rgb).ok()).map_or_else(Default::default, |rgb| stickers::find_all(rgb, PICTURE, &half_size(camera), surface, markers))
    }

    /// Starts over with an empty model.
    pub fn clear(&mut self, spacing: f64) {
        self.forget_views();
        self.volume.spacing = spacing;
        self.volume.above = None;
        self.volume.clear();
        self.cover.clear();
        self.sides.clear();
        self.frames = 0;
        self.look_away();
        self.lost = 0;
        self.places.clear();
        self.board.clear();
        self.table = false;
        self.run = 0;
    }

    /// From here on takes no room for what lies lower than that in the levelled space. Only for
    /// frames whose places are known: finding them needs the table.
    pub fn only_above(&mut self, level: Pose, low: f64) {
        self.volume.above = Some((level, low));
    }

    /// Bricks of the grid that are taken.
    #[cfg(test)]
    pub fn bricks(&self) -> usize {
        self.volume.bricks()
    }

    /// Forgets the frames there are, which are not worth going back to.
    pub fn start_over(&mut self) {
        let run = self.run + 1;
        self.clear(self.spacing());
        self.run = run;
    }

    /// A better `level` and `table`, by what the whole model shows, which the first picture
    /// may not. None when they are fine. Only `table` may change when it has to `stay`, as
    /// something was drawn on the model as it stands.
    pub fn upright(&self, corners: &[Corner], stay: bool) -> Option<(Pose, bool)> {
        if self.frames == 0 {
            return None;
        }
        let above = self.above.map(|v| v / self.frames as f64);
        upright::better(corners, self.spacing(), above, &self.first, (&self.level, self.table), stay || self.frames < STAND_AFTER)
    }

    /// There was no room for all of the model with the detail that was wanted.
    pub fn full(&self) -> bool {
        self.volume.coarser > 0
    }

    /// That was because other programs had the memory, so it may fit another time.
    pub fn short(&self) -> bool {
        self.full() && self.volume.short
    }

    /// Some of what was seen lies beyond the sides of the grid.
    pub fn outside(&self) -> bool {
        self.volume.outside
    }

    fn left_out(&self) -> Option<String> {
        // Getting coarser makes the grid longer, but only away from its corner.
        let times = f64::from(1 << self.volume.coarser);
        self.volume.outside.then(|| format!("What is more than {:.0} m from where the scan began is left out.", self.volume.side() / times / 2000.0))
    }

    /// What to say when a saved scan was built with less detail than the `wanted`.
    pub fn less_than(&self, wanted: f64) -> Option<String> {
        let now = self.spacing();
        let why = if self.short() {
            "the graphics card has too little free memory. Nothing is lost: if other programs use it, close them and open the scan again."
        } else if self.full() {
            "with more it is too big for this graphics card."
        } else {
            "with more it would not reach as far as this scan does."
        };
        let said = (now > wanted).then(|| format!("You see this scan with less detail than it has: {now} mm instead of {wanted} mm, because {why}"))?;
        Some([Some(said), self.left_out()].into_iter().flatten().collect::<Vec<_>>().join(" "))
    }

    /// What someone should know about the room there is for the model.
    pub fn room(&self) -> Option<String> {
        let (now, times) = (self.spacing(), f64::from(1 << self.volume.coarser));
        let detail = if self.short() {
            Some(format!("This scan does not fit on the graphics card at {} mm detail, so the whole model is now at {now} mm. Other programs may be using its memory: close them, then open the scan again.", now / times))
        } else if self.full() {
            Some(format!("This scan got too big for {} mm detail. The whole model is now at {now} mm, and scanning goes on.", now / times))
        } else if self.volume.nearly_full() {
            Some(format!("This scan is getting too big for {now} mm detail. Once it is, it goes on at {} mm.", now * 2.0))
        } else {
            None
        };
        let said: Vec<String> = detail.into_iter().chain(self.left_out()).collect();
        (!said.is_empty()).then(|| said.join(" "))
    }

    pub fn spacing(&self) -> f64 {
        self.volume.spacing
    }

    /// Length of a side of the grid in mm.
    pub fn side(&self) -> f64 {
        self.volume.side()
    }

    /// Moves a place so that the middle of what is seen from it is in the middle of the grid.
    pub fn centred(&self, pose: &Pose, middle: Vec3) -> Pose {
        let (half, now) = (self.volume.side() / 2.0, pose.apply(middle));
        Pose { r: pose.r, t: std::array::from_fn(|k| pose.t[k] + half - now[k]) }
    }

    /// Adds a depth image (tenths of a millimetre) and the colour picture taken with it.
    /// `id` counts the camera's frames, those left out included.
    pub fn add(&mut self, id: u32, depth: &[u16], color: Option<&[u8]>) -> Result<Step, String> {
        self.add_if(id, depth, color, &|_| true)
    }

    /// The same, but the model only takes the image in when `sure` agrees with the place found.
    pub fn add_if(&mut self, id: u32, depth: &[u16], color: Option<&[u8]>, sure: &dyn Fn(&Step) -> bool) -> Result<Step, String> {
        self.forget_views();
        let (surface, texture) = rayon::join(
            || self.surface(depth, self.size, self.volume.lens, depth::cores()),
            || color.map(picture).transpose().map(|c| c.map(|rgb| Arc::new(Texture::new(rgb, PICTURE, &self.camera)))),
        );
        let (mut surface, texture) = (surface?, texture?);
        let instead = self.instead.take().filter(|_| color.is_none());
        self.eye = instead.as_ref().map(|i| half_size(&i.1));
        let shows = color.or(instead.as_ref().map(|i| &i.0[..]));
        let (mut seen, flat) = shows.map_or_else(Default::default, |rgb| stickers::find_all(rgb, PICTURE, self.eye(), &surface, &self.markers));
        seen.extend(chosen(&std::mem::take(&mut self.saved), &self.markers));
        let all = [seen.clone(), rays::stickers(&self.board.known(), &flat, self.eye())].concat();
        self.seen = seen;
        let (Some(middle), Some(probe)) = (surface.middle(), Probe::new(&surface, texture.as_deref(), all)) else {
            // The last frame that showed something may still help when this passes soon.
            if self.lost < BLINK {
                self.lost += 1;
            } else {
                self.look_away();
            }
            self.outside = None;
            return Ok(Step { pose: self.pose, problem: Some("Nothing in range"), fit: None, led: false });
        };
        let landmarks = texture.as_ref().map(|t| Arc::new(Landmarks::new(t, &surface.points(2))));
        // Lost this early there is nothing worth going back to: the scan was probably started
        // before the scanner was picked up.
        if self.frames < EARLY && self.lost >= EARLY && self.unsure == 0 {
            self.start_over();
        }
        let step = if self.frames == 0 {
            // The first image puts its middle in the middle of the grid.
            self.pose = self.centred(&Pose::default(), middle);
            self.known = true;
            Step { pose: self.pose, problem: None, fit: None, led: false }
        } else {
            self.locate(&probe, landmarks.as_deref(), id)?
        };
        let step = if step.problem.is_none() && !sure(&step) { Step { problem: Some(UNSURE), ..step } } else { step };
        let (all, centre) = (probe.stickers, probe.middle);
        // The next frame is compared with all of this one, also with what lies behind.
        let sight = surface.sight(&Pose::default(), RAY_STEP);
        if step.problem.is_none() {
            if step.fit.is_some_and(|f| f.loose) {
                if let Some(behind) = surface.behind() {
                    surface.leave_out(&behind);
                }
            }
            self.blend(&surface, middle, color)?;
            self.sides.add(&surface, &self.pose, &self.level, self.table, &self.cover);
            self.board.learn(&self.pose, &self.seen);
            self.seen.retain(|s| !self.board.in_tag(&self.pose, s));
            if self.places.iter().all(|p| !near(&p.sight.from, &self.pose, 40.0, 10.0)) {
                self.places.push(Place { sight: surface.sight(&self.pose, MEMORY), middle: centre, texture: texture.clone(), landmarks: landmarks.clone() });
            }
        } else {
            self.lost += 1;
        }
        self.last = Some(Last { id, sight, stickers: Board::of(&all), texture, landmarks });
        self.outside = None;
        Ok(step)
    }

    /// What the stickers were looked for with.
    fn eye(&self) -> &Camera {
        self.eye.as_ref().unwrap_or(&self.camera)
    }

    /// Learns the stickers that were saved with a frame taken from a known place.
    pub fn learn(&mut self, pose: &Pose, saved: &[Sticker]) {
        if !saved.is_empty() {
            self.board.learn(pose, &chosen(saved, &self.markers));
        }
    }

    /// Whether it is known where the scanner is, or nearly so.
    pub fn follows(&self) -> bool {
        self.known
    }

    /// What a depth image shows within the range in use.
    pub fn surface(&self, depth: &[u16], size: (usize, usize), lens: [f64; 3], threads: usize) -> Result<Surface, String> {
        if size != self.size || depth.len() != size.0 * size.1 {
            return Err(format!("depth images of {} x {} pixels do not fit", size.0, size.1));
        }
        Ok(Surface::new(depth, size, lens, self.range, threads))
    }

    /// Forgets what lies behind the thing if it moved since it came into the model, as `add`
    /// does. To be called before `place`.
    pub fn leave_out_moved(&self, surface: &mut Surface, pose: &Pose) -> Result<(), String> {
        let Some(behind) = surface.behind().filter(|b| self.frames > 0 && b.any()) else { return Ok(()) };
        let Some(probe) = Probe::new(surface, None, Vec::new()).filter(Probe::divided) else { return Ok(()) };
        let sight = self.volume.look(pose, false)?;
        if probe.rests(&sight, pose) && probe.loose(&sight, pose) {
            surface.leave_out(&behind);
        }
        Ok(())
    }

    /// Adds a depth image taken from a known place.
    pub fn place(&mut self, surface: &Surface, pose: Pose, color: Option<&[u8]>) -> Result<(), String> {
        let Some(middle) = surface.middle_of(LITTLE) else { return Ok(()) };
        self.pose = pose;
        self.blend(surface, middle, color)?;
        let seen = color.map_or(Vec::new(), |rgb| stickers::find(rgb, PICTURE, &self.camera, surface, &self.markers));
        self.board.learn(&self.pose, &seen);
        if self.places.iter().all(|p| !near(&p.sight.from, &self.pose, 40.0, 10.0)) {
            let texture = color.map(|rgb| Arc::new(Texture::new(rgb, PICTURE, &self.camera)));
            let landmarks = texture.as_ref().map(|t| Arc::new(Landmarks::new(t, &surface.points(2))));
            let seen = surface.samples(3);
            let middle = std::array::from_fn(|k| seen.iter().map(|s| s.0[k]).sum::<f64>() / seen.len().max(1) as f64);
            self.places.push(Place { sight: surface.sight(&self.pose, MEMORY), middle, texture, landmarks });
        }
        Ok(())
    }

    /// The next frame is compared with this one, whose place is known, as if it had just been
    /// added. `saved` are the stickers that were saved with it, and `motion` is how the scanner
    /// moved from one frame to the next.
    pub fn go_on_from(&mut self, id: u32, surface: &Surface, color: Option<&[u8]>, saved: &[Sticker], pose: Pose, motion: Pose) -> Result<(), String> {
        let texture = color.map(picture).transpose()?.map(|rgb| Arc::new(Texture::new(rgb, PICTURE, &self.camera)));
        let landmarks = texture.as_ref().map(|t| Arc::new(Landmarks::new(t, &surface.points(2))));
        let mut seen = color.map_or(Vec::new(), |rgb| stickers::find(rgb, PICTURE, &self.camera, surface, &self.markers));
        seen.extend(chosen(saved, &self.markers));
        self.last = Some(Last { id, sight: surface.sight(&Pose::default(), RAY_STEP), stickers: Board::of(&seen), texture, landmarks });
        (self.pose, self.motion, self.known, self.unsure, self.doubt, self.lost) = (pose, motion, true, 0, false, 0);
        Ok(())
    }

    /// Finds the place of a depth image taken near one of `near`, or anywhere among known
    /// stickers, if there is no doubt about it. `saved` are the stickers that were saved with it.
    pub fn find(&self, surface: &Surface, color: Option<&[u8]>, saved: &[Sticker], near: &[Pose]) -> Result<Option<Pose>, String> {
        let texture = color.map(picture).transpose()?.map(|rgb| Texture::new(rgb, PICTURE, &self.camera));
        let (mut seen, flat) = color.map_or_else(Default::default, |rgb| stickers::find_all(rgb, PICTURE, &self.camera, surface, &self.markers));
        seen.extend(rays::stickers(&self.board.known(), &flat, &self.camera));
        seen.extend(chosen(saved, &self.markers));
        let Some(probe) = Probe::new(surface, texture.as_ref(), seen) else { return Ok(None) };
        if let Some(fit) = self.recognise(&probe)?.filter(|f| f.recognised) && !self.moved_tag(&probe, None, &fit)? {
            return Ok(Some(fit.pose));
        }
        let guesses: Vec<_> = near.iter().flat_map(|p| [(*p, CLOSE), (*p, WIDE)]).collect();
        let found = self.best(&probe, &guesses)?;
        // Close to where the frames next to it are, less will do than anywhere else. What could slide
        // along and shows no pattern has to agree all over. Of 31 frames that did not, 14 were 14 mm off
        // or more; the nine right ones it costs are the lesser loss.
        let slides = |f: &Fit| f.whole.is_none() && f.hold < FIRM && f.agree < 0.95;
        let close = |f: &Fit| !slides(f) && near.iter().any(|p| self::near(&f.pose, p, 40.0, 12.0)) && f.whole.is_none_or(|a| a > 0.9 || a > self::found(f) && f.hold > 0.012) && f.agree > 0.7 && f.hold > 0.001;
        Ok(found.filter(|f| judge(f).is_none_or(|_| close(f) && f.error < 1.0 && f.matched * 6 > f.samples)).map(|f| f.pose))
    }

    /// Adds a depth image taken from `self.pose` to the model.
    fn blend(&mut self, surface: &Surface, middle: Vec3, color: Option<&[u8]>) -> Result<(), String> {
        self.forget_views();
        if self.frames == 0 {
            let (level, table) = surface.level(middle);
            self.level = level.after(&self.pose.inverse());
            self.table = table;
            (self.first, self.above) = (self.pose, [0.0; 3]);
        }
        // y points down.
        self.above = std::array::from_fn(|k| self.above[k] - self.pose.r[k][1]);
        self.lost = 0;
        let balanced = color.map(picture).transpose()?.map(|rgb| {
            let mut rgb = rgb.to_vec();
            capture::balance(&mut rgb);
            rgb
        });
        let picture = balanced.as_ref().map(|rgb| Picture { size: PICTURE, rgb, camera: &self.camera });
        self.volume.blend(&self.pose, &surface.depth, &surface.facing, picture.as_ref())?;
        self.cover.add(surface, &self.pose);
        self.frames += 1;
        Ok(())
    }

    /// The scanner may be anywhere when the next image comes.
    pub fn look_away(&mut self) {
        self.lost += 1;
        self.motion = Pose::default();
        (self.known, self.unsure, self.doubt, self.last) = (false, 0, false, None);
    }

    /// The earlier look from the closest place shows the same parts in much the same light.
    fn look_near(&self, at: &Pose) -> Option<Look<'_>> {
        // Rolling the scanner shows the same, only turned.
        let ahead = |pose: &Pose| -> Vec3 { std::array::from_fn(|k| pose.r[k][2]) };
        let far = |p: &Place| {
            let turn = dot(ahead(&p.sight.from), ahead(at)).clamp(-1.0, 1.0).acos().to_degrees();
            p.sight.from.distance(at).0 / 40.0 + turn / 10.0
        };
        let places = self.places.iter().filter(|p| p.texture.is_some()).map(|p| (far(p), p));
        places.min_by(|a, b| a.0.total_cmp(&b.0)).filter(|p| p.0 < 4.0).and_then(|p| p.1.look())
    }

    /// Lays the image on the model, starting from every guess, each with how far apart
    /// surfaces may be at first. Patterns are compared with `before` or else with the place
    /// closest by. Stickers can rule a place out, unless the surface is clear about it: then
    /// the stickers were moved.
    fn try_at(&self, probe: &Probe, before: Option<Look>, guesses: &[(Pose, f64)]) -> Result<Vec<Fit>, String> {
        let mut fits = self.try_with(probe, &probe.stickers, before, guesses)?;
        if probe.stickers.is_empty() || self.board.count() == 0 {
            return Ok(fits);
        }
        let all = fits.len();
        fits.retain(|f| !self.board.contradicts(&f.pose, &probe.stickers, probe.surface, self.eye(), PICTURE));
        let most = fits.iter().map(|f| f.agree).fold(0.0, f64::max);
        if fits.len() < all || most < 0.95 {
            let mut plain = self.try_with(probe, &[], before, guesses)?;
            plain.retain(|f| f.agree > 0.9f64.max(most + 0.05) && f.alone > 0.002);
            if !plain.is_empty() {
                return Ok(plain);
            }
        }
        Ok(fits)
    }

    /// To be called whenever the model or the lens changes.
    fn forget_views(&mut self) {
        self.views.get_mut().unwrap().clear();
    }

    /// What the model looks like from a place. The same one is often asked for again.
    fn view(&self, at: &Pose, smooth: bool) -> Result<Arc<Sight>, String> {
        // The graphics card shows one view at a time.
        let mut views = self.views.lock().unwrap();
        if let Some((_, sight)) = views.iter().find(|(s, v)| *s == smooth && v.from.r == at.r && v.from.t == at.t) {
            return Ok(sight.clone());
        }
        let sight = Arc::new(self.volume.look(at, smooth)?);
        views.push((smooth, sight.clone()));
        Ok(sight)
    }

    fn try_with(&self, probe: &Probe, stickers: &[Sticker], before: Option<Look>, guesses: &[(Pose, f64)]) -> Result<Vec<Fit>, String> {
        let lay = |guesses: &[(Pose, f64)]| -> Result<Vec<Option<Fit>>, String> {
            // Smooth directions find the place again after a miss. Otherwise they let it slide more.
            let views: Vec<Arc<Sight>> = guesses.iter().map(|g| self.view(&g.0, self.lost > 0)).collect::<Result<_, _>>()?;
            Ok(at_once(guesses.len(), |i| settle(probe, &views[i], before.or_else(|| self.look_near(&guesses[i].0)), &self.board.pins(&guesses[i].0, stickers, guesses[i].1), guesses[i].0, guesses[i].1)))
        };
        let (mut fits, mut again) = (Vec::new(), Vec::new());
        for (fit, (guess, _)) in lay(guesses)?.into_iter().zip(guesses) {
            let Some(fit) = fit else { continue };
            if near(guess, &fit.pose, 5.0, 1.5) {
                fits.push(fit);
            } else {
                // Compare again with what is seen from the place found.
                again.push((fit.pose, CLOSE));
            }
        }
        if !again.is_empty() {
            fits.extend(lay(&again)?.into_iter().flatten());
        }
        Ok(fits)
    }

    /// Hardly any of the stickers in view are known, as if this were a new part. A place that
    /// was scanned before, where searching leads to, does not look like that, unless the
    /// surface is clear about it: then the stickers are new or were moved.
    fn foreign(&self, probe: &Probe, fit: &Fit) -> bool {
        let clear = fit.agree > 0.95 && fit.alone > 0.002;
        let seen = probe.stickers.iter().filter(|s| !self.board.in_tag(&fit.pose, s)).count();
        !clear && self.board.count() >= PATTERN && self.board.pins(&fit.pose, &probe.stickers, CLOSE).len() * 3 < seen
    }

    /// Finds the scanner by the pattern of the stickers in view.
    fn recognise(&self, probe: &Probe) -> Result<Option<Fit>, String> {
        let Some((place, sure)) = self.board.recognise(&probe.stickers) else { return Ok(None) };
        let fit = self.try_at(probe, None, &[(place, CLOSE)])?.pop();
        Ok(fit.map(|f| Fit { recognised: f.pins >= sure && near(&f.pose, &place, 5.0, 2.0), ..f }).filter(|f| f.pins >= PATTERN && judge(f).is_none()))
    }

    /// Whether only a single tag speaks for this place, while the picture does not show it
    /// and clearly shows another one: then that tag was moved.
    fn moved_tag(&self, probe: &Probe, landmarks: Option<&Landmarks>, fit: &Fit) -> Result<bool, String> {
        if fit.tags != 1 || fit.whole.is_none_or(|a| a > 0.4) {
            return Ok(false);
        }
        let other = self.search(probe, landmarks)?;
        Ok(other.is_some_and(|o| o.whole.is_some_and(|a| a > CLEAR) && !near(&o.pose, &fit.pose, 5.0, 2.0)))
    }

    /// Finds where the scanner is now. The model says so when enough of the image lies on
    /// it. When less does, because something moved or is new, it also has to agree with the
    /// movement since the last frame. That movement alone leads on for a while.
    fn locate(&mut self, probe: &Probe, landmarks: Option<&Landmarks>, id: u32) -> Result<Step, String> {
        let mut last = self.last.take();
        let gap = last.as_ref().map_or(1, |l| id.wrapping_sub(l.id).max(1));
        if gap > PAUSE {
            self.look_away();
            last = None;
        }
        // How far following without the model may have led astray.
        let astray = self.lost.min(10) as f64;
        let mut best = None;
        if self.known {
            let expected = self.pose.after(&self.motion.times(f64::from(gap)));
            // After frames without a place it may have led astray. Without a pattern, the less
            // agrees the more firmly it has to hold then.
            let lost = |f: &Fit| self.lost > 3 || self.lost > 0 && !near(&f.pose, &expected, 3.0, 1.0);
            // On a surface that hardly holds at all, a sudden jump is a slide along it.
            let slides = |f: &Fit| f.hold < 0.0015 && !near(&f.pose, &expected, 6.0, 3.0);
            let doubt = self.doubt;
            // Without a pattern hardly any right place agrees by less than 0.72.
            let (unsure, steady) = (self.unsure, self.steady());
            let enough = |f: &Fit| f.pins >= HELD || f.agree > if self.lost > 0 { steady } else if f.whole.is_none() { 0.72 } else { 0.0 } && (unsure == 0 || certain(f));
            let holds = |f: &Fit| !doubt && enough(f) && (f.whole.is_some() || !slides(f) && (!lost(f) || f.hold > 0.04 * (1.0 - f.agree)));
            let guess = self.board.settle(&expected, &probe.stickers, WIDE).unwrap_or(expected);
            // How the scanner moved since the last frame, whatever the model says. At the same
            // time, because many frames need it and there is little time.
            let way = last.as_ref().map(|Last { sight, stickers, texture, landmarks: before, .. }| (sight, stickers, texture.as_ref().map(|texture| Look { texture, sight }), before));
            let step = || way.map(|(sight, stickers, look, before)| {
                let seen = landmarks.zip(before.as_ref()).and_then(|(now, before)| now.find(before)).map(|(p, _)| (p, CLOSE));
                let guesses: Vec<(Pose, f64)> = seen.into_iter().chain([(self.motion.times(f64::from(gap)), CLOSE), (Pose::default(), WIDE)]).collect();
                at_once(guesses.len(), |i| settle(probe, sight, look, &stickers.pins(&guesses[i].0, &probe.stickers, guesses[i].1), guesses[i].0, guesses[i].1))
            });
            let (first, steps) = rayon::join(|| self.try_at(probe, None, &[(guess, CLOSE)]), step);
            let mut fit = first?.pop();
            if let Some(f) = &mut fit {
                f.sure_place = near(&f.pose, &expected, 15.0 + 1.5 * astray, 6.0 + 0.3 * astray) && self.unsure == 0 && holds(f);
            }
            let good = |f: &Fit| judge(f).is_none() && enough(f) && (f.sure_place || !self.foreign(probe, f));
            let level = |f: &Fit| f.whole.unwrap_or(f.agree);
            // With several stickers in view that are not the expected ones, their pattern may
            // tell better.
            let others = probe.stickers.len() >= PATTERN && fit.is_none_or(|f| f.pins + 1 < PATTERN || !good(&f));
            let found = if others { self.recognise(probe)? } else { None };
            // A single tag may have been moved: it does not count against a good place.
            if let Some(f) = found.filter(|f| f.recognised && f.tags != 1 || !fit.is_some_and(|f| good(&f))) && !self.moved_tag(probe, landmarks, &f)? {
                return Ok(self.jump(f));
            }
            // Clearly there: no need to ask further. Being where the movement led does not
            // count: once a place slides along an edge, that is where the movement leads.
            if fit.is_some_and(|f| good(&f) && f.whole.map_or(f.hold > FIRM && f.agree > 0.9, |a| a > CLEAR)) {
                return Ok(self.arrive(fit.unwrap(), gap));
            }
            best = fit;
            // A place found by searching that is likely but not certain: a wrong one does not
            // move along with the scanner for long. Holding still shows nothing, but where
            // almost everything agrees that is enough.
            let still = |f: &Fit| f.agree < 0.97 && near(&f.pose, &self.found, 5.0, 1.5);
            let moved = way.zip(steps).and_then(|((sight, stickers, look, _), steps)| {
                let mut found: Option<Fit> = None;
                let better = |f: &Fit, found: &Option<Fit>| f.agree > 0.6 && f.hold > 0.001 && f.error < 1.0 && f.matched * 3 > f.samples && found.is_none_or(|b| level(f) > level(&b));
                for f in steps.into_iter().flatten() {
                    if better(&f, &found) {
                        found = Some(f);
                    }
                    // Where the shape holds, or the pattern, there is only one place.
                    if found.is_some_and(|f| settled(&f)) {
                        break;
                    }
                }
                // A quick turn, or frames that were missed: look further around. Something
                // regular fits in several places, and only the best of them will do.
                if !found.is_some_and(|f| settled(&f)) {
                    let gap = f64::from(gap);
                    let mut starts = vec![self.motion.times(gap), Pose::default(), self.motion.times(gap * 0.5), self.motion.times(gap * 1.5)];
                    for (axis, by) in (0..3).flat_map(|axis| [(axis, 1.0), (axis, -1.0)]) {
                        for base in [starts[0], starts[1]] {
                            let mut turn = [0.0; 3];
                            turn[axis] = by * f64::to_radians(6.0);
                            starts.push(base.after(&Pose { r: rotation(turn), t: [0.0; 3] }));
                        }
                    }
                    let mut far: Vec<(Pose, f64)> = at_once(starts.len(), |i| rough(probe, sight, starts[i])).into_iter().flatten().collect();
                    far.sort_by(|a, b| b.1.total_cmp(&a.1));
                    let mut ends: Vec<Pose> = Vec::new();
                    for (pose, _) in far {
                        if ends.len() < 6 && ends.iter().all(|e| !near(e, &pose, 6.0, 1.5)) {
                            ends.push(pose);
                        }
                    }
                    for f in at_once(ends.len(), |i| settle(probe, sight, look, &stickers.pins(&ends[i], &probe.stickers, CLOSE), ends[i], CLOSE)).into_iter().flatten() {
                        if better(&f, &found) {
                            found = Some(f);
                        }
                    }
                }
                found
            });
            if let Some(moved) = moved {
                let led = self.pose.after(&moved.pose);
                // The movement itself may be a slip when it is not the expected one and the
                // pictures do not show it either.
                let trusted = near(&moved.pose, &self.motion.times(f64::from(gap)), 15.0, 6.0) || moved.whole.map_or(moved.hold > FIRM && moved.agree > 0.8, |a| a > 0.7);
                // Where the way back to an older place has drifted a little, the pattern fits
                // the last frame only. When its own place is in doubt, the model must not speak
                // against it.
                let against = doubt && best.is_none_or(|f| f.whole.is_some_and(|a| a < 0.5));
                // A place that still has to be confirmed cannot be by the frame that is in the
                // same wrong place, only by what was seen there before.
                let alone = unsure == 0 || self.places.iter().all(|p| p.texture.is_none());
                let before = last.as_ref().filter(|l| l.texture.is_some() && !against && alone).map(|l| (l, l.sight.moved(&self.pose)));
                let before = before.as_ref().and_then(|(l, sight)| l.texture.as_ref().map(|texture| Look { texture, sight }));
                let ways = [(before, CLOSE), (None, CLOSE), (None, WIDE)];
                let mut chosen = fit.filter(good);
                for (before, gate) in ways.into_iter().skip(usize::from(before.is_none())) {
                    let Some(mut f) = self.try_at(probe, before, &[(led, gate)])?.pop() else { continue };
                    let same = near(&f.pose, &led, 3.0 + 1.5 * astray, 1.0 + 0.3 * astray);
                    f.sure_place = same && trusted && unsure == 0 && holds(&f);
                    if unsure >= LIKELY && near(&f.pose, &led, 3.0, 1.0) && likely(&f) && !self.foreign(probe, &f) {
                        let still = still(&f);
                        if unsure == LIKELY && !still {
                            return Ok(self.arrive(f, gap));
                        }
                        (self.pose, self.motion, self.unsure) = (f.pose, moved.pose.times(1.0 / f64::from(gap)), (unsure - 1).max(LIKELY));
                        return Ok(Step { pose: f.pose, problem: Some(if still { STILL } else { LOST }), fit: Some(f), led: false });
                    }
                    let confirmed = same && trusted && holds(&f) && (f.alike.is_none_or(|a| a > 0.4) || moved.whole.is_some_and(|a| a > 0.8)) && f.agree > 0.4 && f.hold > 0.001 && f.error < 1.0 && f.matched * 5 > f.samples;
                    if good(&f) || confirmed && unsure == 0 {
                        if chosen.is_none_or(|c| level(&f) > level(&c)) {
                            chosen = Some(f);
                        }
                        if same && (f.hold > FIRM || f.whole.is_some_and(|a| a > CLEAR)) {
                            break;
                        }
                    }
                    if best.is_none_or(|b| f.agree > b.agree) {
                        best = Some(f);
                    }
                }
                // The pattern of the last frame shows best where this one belongs. A place
                // that does not go with it has slid along something regular.
                let slid = |f: &Fit| f.photo && moved.whole.is_some_and(|a| a > CLEAR && a > f.whole.unwrap_or(0.0) + 0.1) && !near(&f.pose, &led, 3.0 + astray, 1.0 + 0.3 * astray);
                // Neither is certain when a doubtful movement speaks against the expected place.
                // Without a pattern a clear movement counts more than a place where much of the
                // model does not agree.
                let slips = |f: &Fit| f.whole.is_none() && f.pins < HELD && f.agree < 0.9 && moved.agree > 0.9 && moved.hold > 0.02;
                let disputed = |f: &Fit| (slips(f) || !trusted && moved.whole.is_some() && f.whole.is_none_or(|a| a < CLEAR)) && !near(&f.pose, &led, 3.0 + astray, 1.0 + 0.3 * astray);
                if let Some(f) = chosen.filter(|f| !slid(f) && !disputed(f)) {
                    return Ok(self.arrive(f, gap));
                }
                // On without the model for now.
                self.motion = moved.pose.times(1.0 / f64::from(gap));
                self.pose = led;
                // Past the edge of the model there is little to compare with. A clear movement
                // from a frame that was placed is enough then.
                let beyond = best.is_none_or(|b| b.covered * 2 < b.samples || b.agree > 0.5);
                let clear = moved.agree > 0.75 && moved.hold > if moved.whole.is_some_and(|a| a > 0.75) { 0.004 } else { 0.02 } && moved.matched * 2 > moved.samples && moved.whole.is_none_or(|a| a > 0.6);
                let refused = chosen.is_some_and(|f| slips(&f)) || self.board.contradicts(&led, &probe.stickers, probe.surface, self.eye(), PICTURE);
                if beyond && clear && (trusted || moved.whole.is_none()) && self.lost == 0 && unsure == 0 && !refused {
                    return Ok(Step { pose: led, problem: None, fit: Some(moved), led: false });
                }
                (self.known, self.unsure) = (self.lost < COAST && unsure == 0, 0);
                self.doubt |= !trusted && moved.whole.is_some();
            } else if let Some(f) = fit.filter(good) {
                return Ok(self.arrive(f, gap));
            } else {
                (self.known, self.unsure) = (false, 0);
            }
        } else if let Some(f) = self.recognise(probe)? && !self.moved_tag(probe, landmarks, &f)? {
            return Ok(self.jump(f));
        }
        let problem = best.and_then(|f| judge(&f)).unwrap_or(LOST);
        // While the way is still followed, a place elsewhere has to be beyond doubt.
        let fits = |f: &Fit| !self.known || f.whole.is_some_and(|a| a > CLEAR) || near(&f.pose, &self.pose, 3.0 + 1.5 * astray, 1.0 + 0.3 * astray);
        let sure = |f: &Fit| judge(f).is_none() && certain(f) && fits(f);
        let takes = |f: &Fit| sure(f) || !self.known && likely(f);
        let mut found = self.search(probe, landmarks)?.filter(|f| !self.foreign(probe, f));
        // Only when that finds nothing, and the way is lost, is anything outside asked where to look.
        let mut led = false;
        if !self.known && !found.is_some_and(|f| takes(&f)) && let Some(guess) = self.outside && let Some(f) = self.led(probe, &guess)? {
            (found, led) = (Some(f), true);
        }
        if best.is_none() {
            best = found;
        }
        let sure = found.is_some_and(|f| sure(&f));
        if let Some(f) = found.filter(takes) {
            // The next frames have to confirm it before anything is added to the model.
            (self.pose, self.motion, self.found) = (f.pose, Pose::default(), f.pose);
            self.doubt = false;
            // The next frame may refuse a place that agrees less, so more of them have to
            // confirm it.
            let enough = f.pins >= HELD || f.agree > self.steady();
            (self.known, self.unsure) = (true, if sure && enough && !led { 1 } else if f.agree > 0.97 { LIKELY } else { LIKELY + CONFIRM });
            best = Some(f);
        }
        Ok(Step { pose: self.pose, problem: Some(problem), fit: best, led })
    }

    /// `STEADY` for the detail of the model. It was measured at 1 mm. On a finer model the same right
    /// places agree less, by about 0.05 at 0.5 mm.
    fn steady(&self) -> f64 {
        STEADY - 0.08 * (1.0 - self.spacing()).clamp(0.0, 0.5)
    }

    /// The scanner is where `fit` says.
    fn arrive(&mut self, fit: Fit, gap: u32) -> Step {
        self.motion = if self.unsure > 0 { Pose::default() } else { self.pose.inverse().after(&fit.pose).times(1.0 / f64::from(gap)) };
        self.pose = fit.pose;
        (self.known, self.unsure, self.doubt) = (true, 0, false);
        Step { pose: fit.pose, problem: None, fit: Some(fit), led: false }
    }

    /// The scanner is where the stickers say, wherever it was before. A pattern of enough of
    /// them needs no other frame to confirm it. A smaller one has to be found again from a
    /// place a little aside.
    fn jump(&mut self, fit: Fit) -> Step {
        let again = self.known && self.unsure > 0 && near(&fit.pose, &self.pose, 15.0, 6.0);
        let still = again && near(&fit.pose, &self.found, 5.0, 1.5);
        if !fit.recognised && (!again || still) {
            if !still {
                self.found = fit.pose;
            }
            (self.pose, self.motion, self.known, self.unsure, self.doubt) = (fit.pose, Pose::default(), true, 1, false);
            return Step { pose: fit.pose, problem: Some(if still { STILL } else { LOST }), fit: Some(fit), led: false };
        }
        self.unsure = 1;
        self.arrive(fit, 1)
    }

    /// Looks for the scanner around where something outside says it is, once the way is lost. What is
    /// found has to be as good as anywhere else, and the only place there.
    fn led(&self, probe: &Probe, guess: &Guess) -> Result<Option<Fit>, String> {
        let view = self.view(&guess.pose, true)?;
        let mut starts = vec![guess.pose];
        // `rough` finds what is about 3 cm off by itself.
        for axis in 0..3 {
            for side in [1.0, -1.0] {
                let way = |by: f64| -> Vec3 { std::array::from_fn(|k| if k == axis { side * by } else { 0.0 }) };
                // Turned about what is seen, not about the scanner.
                let turn = rotation(way(guess.deg.min(8.0).to_radians()));
                let turned = mul(&turn, probe.middle);
                starts.push(guess.pose.after(&Pose { r: turn, t: std::array::from_fn(|k| probe.middle[k] - turned[k]) }));
                starts.push(guess.pose.after(&Pose { t: way(guess.mm), ..Pose::default() }));
            }
        }
        let mut ends: Vec<(Pose, f64)> = spread(starts.len(), |i| rough(probe, &view, starts[i])).into_iter().flatten().collect();
        ends.sort_by(|a, b| b.1.total_cmp(&a.1));
        // The last place may itself have been a little off.
        let within = |f: &Fit| near(&f.pose, &guess.pose, (1.5 * guess.mm).max(10.0), (2.0 * guess.deg).max(3.0));
        let fits = self.try_at(probe, None, &apart(ends.iter().map(|e| e.0), ENDS, TWIN))?;
        let level = |f: &Fit| f.whole.unwrap_or(f.agree);
        let Some(f) = fits.iter().copied().filter(within).max_by(|a, b| level(a).total_cmp(&level(b))) else { return Ok(None) };
        let twin = fits.iter().any(|o| !near(&o.pose, &f.pose, TWIN.0, TWIN.1) && level(o) > level(&f) - 0.05);
        let good = judge(&f).is_none() && certain(&f) || likely(&f);
        Ok((!twin && good && !self.foreign(probe, &f)).then_some(f))
    }

    /// Looks for the scanner near all places it has been.
    fn search(&self, probe: &Probe, landmarks: Option<&Landmarks>) -> Result<Option<Fit>, String> {
        // Landmarks say it all when there are enough.
        if let Some(now) = landmarks {
            let all = self.places.len();
            let mut known: Vec<(Pose, usize)> = spread(all.min(VIEWS), |i| {
                let place = &self.places[(i + self.lost * VIEWS) % all];
                let (pose, count) = now.find(place.landmarks.as_ref()?)?;
                Some((place.sight.from.after(&pose), count))
            }).into_iter().flatten().collect();
            known.sort_by_key(|k| std::cmp::Reverse(k.1));
            if let Some(f) = self.best(probe, &different(known.iter().map(|k| k.0)))?.filter(|f| judge(f).is_none()) {
                return Ok(Some(f));
            }
        }
        // The view from each place as it was, and in turn some that are rolled, with what is
        // seen now put where that place saw something.
        let all = self.places.len() * 2;
        let roll = [15.0f64, -15.0, 30.0, -30.0, 50.0, -50.0, 0.0][self.lost / all.div_ceil(VIEWS).max(1) % 7].to_radians();
        let (sin, cos) = roll.sin_cos();
        let r = [[cos, -sin, 0.0], [sin, cos, 0.0], [0.0, 0.0, 1.0]];
        let turned = mul(&r, probe.middle);
        let start = |i: usize| {
            let place = &self.places[i / 2];
            if i % 2 == 0 {
                return place.sight.from;
            }
            place.sight.from.after(&Pose { r, t: std::array::from_fn(|k| place.middle[k] - turned[k]) })
        };
        let mut found: Vec<(Pose, f64)> = spread(all.min(VIEWS), |i| {
            let i = (i + self.lost * VIEWS) % all;
            rough(probe, &self.places[i / 2].sight, start(i))
        }).into_iter().flatten().collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.best(probe, &different(found.iter().filter(|f| f.1 > 0.4).map(|f| f.0)))
    }

    /// The best fit that starts from one of the guesses.
    fn best(&self, probe: &Probe, guesses: &[(Pose, f64)]) -> Result<Option<Fit>, String> {
        let better = |best: Option<Fit>, fit: Fit| if best.is_none_or(|b| fit.agree > b.agree) { Some(fit) } else { best };
        Ok(self.try_at(probe, None, guesses)?.into_iter().fold(None, better))
    }

    /// Waits until the graphics card has done everything asked for so far.
    pub fn wait(&self) -> Result<(), String> {
        self.volume.wait()
    }

    /// The corners of the model's mesh, wherever it was seen well at least once.
    pub fn corners(&mut self) -> Result<Vec<Corner>, String> {
        self.volume.corners(1.0)
    }

    /// The same, tile by tile; only what changed since the last time takes effort. New surface
    /// is always there, and with `all` everything that got more exact too.
    pub fn tiles(&mut self, all: bool) -> Result<Tiles, String> {
        self.volume.tiles(1.0, all)
    }

    /// The stickers and tags it knows, in the levelled space.
    pub fn known(&self) -> Vec<Sticker> {
        self.board.known().into_iter().map(|s| Sticker { at: self.level.apply(s.at), facing: mul(&self.level.r, s.facing), ..s }).collect()
    }

    /// Whether `tiles` left something for the next time.
    pub fn behind(&self) -> bool {
        self.volume.behind
    }
}

/// Works through `0..n` at once; the answers are in order.
fn at_once<T: Send>(n: usize, work: impl Fn(usize) -> T + Sync + Send) -> Vec<T> {
    (0..n).into_par_iter().map(work).collect()
}

const LOST: &str = "Lost: go back to a part you already scanned";
const STILL: &str = "Probably found the place: move the scanner a little";
/// Said only by `add_if`, and never shown.
pub const UNSURE: &str = "Not sure enough of the place";

/// The camera for pictures of half the size.
pub fn half_size(camera: &Camera) -> Camera {
    // The middle of a half-size pixel lies between two full-size ones.
    let (cx, cy) = ((camera.cx - 0.5) / 2.0, (camera.cy - 0.5) / 2.0);
    Camera { fx: camera.fx / 2.0, fy: camera.fy / 2.0, cx, cy, ..camera.clone() }
}

/// Colour pictures all have the same size.
fn picture(rgb: &[u8]) -> Result<&[u8], String> {
    if rgb.len() != PICTURE.0 * PICTURE.1 * 3 {
        return Err(format!("colour pictures of {} x {} pixels are needed", PICTURE.0, PICTURE.1));
    }
    Ok(rgb)
}

/// There is hardly another place that fits like this.
fn settled(f: &Fit) -> bool {
    f.whole.map_or(f.hold > FIRM && f.agree > 0.75, |a| a > CLEAR || a > 0.7 && f.agree > 0.8 && f.hold > 0.03)
}

/// The first few of these places that are not nearly the same, to look at closely.
fn different(places: impl Iterator<Item = Pose>) -> Vec<(Pose, f64)> {
    apart(places, TRIES, (10.0, 3.0))
}

/// The first `most` of these places that are so many millimetres or degrees apart.
fn apart(places: impl Iterator<Item = Pose>, most: usize, (shift, turn): (f64, f64)) -> Vec<(Pose, f64)> {
    let mut out: Vec<(Pose, f64)> = Vec::new();
    for pose in places {
        if out.len() < most && out.iter().all(|g| !near(&g.0, &pose, shift, turn)) {
            out.push((pose, CLOSE));
        }
    }
    out
}

/// No further apart than that many millimetres and degrees.
fn near(a: &Pose, b: &Pose, shift: f64, turn: f64) -> bool {
    let (s, t) = a.distance(b);
    s < shift && t < turn
}

/// How alike the pattern has to be at a place that was found again. A shape that fits
/// nearly everywhere and holds by itself needs less of it: a drill held by 0.015, a
/// keyboard laid two keys off by 0.0015.
fn found(fit: &Fit) -> f64 {
    if fit.shape > FIRM && fit.agree > 0.95 { 0.65 } else { FOUND }
}

/// Why a fit cannot be trusted. Away from the expected place more has to agree.
/// Measured: real frames agree by 0.72 or more when moved calmly and by 0.6 when moved
/// very fast; a wrong place on the same table by 0.5. A small box on a big table, still
/// followed within 1 mm, holds by 0.0003; a bare table by 0. Patterns are alike by 0.8 or
/// more nine times out of ten; below 0.4 half of the places are wrong. A keyboard laid one
/// key off agrees by 0.72 and holds by 0.02, so only a much better shape may stand against
/// a pattern that has changed, as on a screen. Of all places found again in fifteen scans,
/// a wrong one was alike by 0.84 and held by 0.009; no right one was that weak in both.
fn judge(fit: &Fit) -> Option<&'static str> {
    // Only where it is expected may parts of the picture have changed.
    let seen = if fit.sure_place { fit.alike } else { fit.whole };
    // A few stickers may be others than the ones they are taken for.
    let sure = fit.sure_place || fit.recognised || fit.tags > 0;
    let same = seen.is_some_and(|a| a > if sure { 0.75 } else { found(fit) });
    let held = if sure { fit.hold } else { fit.alone };
    let (agree, hold, alike) = match (sure, same) {
        // A number cannot be mistaken, whatever has changed around it.
        _ if fit.tags > 0 => (0.6, 0.0001, -1.0),
        _ if fit.recognised => (0.6, 0.0001, 0.4),
        (true, true) => (0.45, 0.0001, 0.0),
        (true, false) => (0.6, 0.0001, if fit.shape > 0.04 && fit.agree > 0.8 { -1.0 } else { 0.6 }),
        (false, true) => (0.6, if seen.is_some_and(|a| a > 0.9) { 0.002 } else { 0.012 }, 0.0),
        (false, false) => (if fit.photo && seen.is_none() { 0.85 } else { 0.74 }, if seen.is_none() { FIRM } else { 0.012 }, found(fit)),
    };
    // Coming back to the edge of a small model, little of the picture lies on it. Two tags
    // where they are known to be leave no doubt even then.
    let part = if fit.tags > 1 { 50 } else { 6 };
    if seen.is_some_and(|a| a < alike) || fit.matched * part < fit.samples || fit.agree < agree || fit.error > 1.0 {
        Some(LOST)
    } else if held < hold {
        Some("Too flat to follow: keep an object or an edge in view")
    } else {
        None
    }
}

/// Whether a place found by searching can be the right one. Without a pattern to tell,
/// nearly everything has to agree.
fn certain(fit: &Fit) -> bool {
    fit.whole.is_some() || fit.agree > 0.9
}

/// Good enough to look at with the next frames, though not to trust by itself.
fn likely(fit: &Fit) -> bool {
    (fit.agree > 0.64 && fit.alone > 0.005 || fit.agree > 0.9 && fit.alone > 0.0005) && fit.error < 1.0 && fit.matched * 3 > fit.samples && if fit.photo { fit.whole.is_some_and(|a| a > found(fit)) } else { true }
}

/// Offline: joins the frames of a capture directory and writes `model.ply` there.
/// With `points`, the file is a point cloud: the same points without triangles.
pub fn run(calib: &Calibration, dir: &Path, spacing: f64, points: bool, asc: bool) -> Result<Value, String> {
    let stems = depth::list(dir)?;
    let mut live = Live::new(calib.clone())?;
    // The camera shift is found from the first few frames; those are used again below.
    for stem in &stems {
        let (ir0, ir1) = depth::read_pair(dir, stem)?;
        live.depth(&ir0, &ir1)?;
        if live.tilt.is_some() {
            break;
        }
    }
    let card = live.card.clone().map_err(|e| format!("joining frames needs a graphics card: {e}"))?;
    let mut scan = Scan::new(&card, spacing)?;
    scan.aim(live.lens(), &live.color_camera());
    let mut frames = Vec::new();
    for (id, stem) in (0..).zip(&stems) {
        let (ir0, ir1) = depth::read_pair(dir, stem)?;
        let color = depth::read_gray(&dir.join(format!("{stem}_color.png"))).ok().map(|raw| capture::upright_color(&raw));
        let depth = live.depth(&ir0, &ir1)?;
        let started = Instant::now();
        let step = scan.add(id, &depth, color.as_deref())?;
        let took = started.elapsed().as_secs_f64() * 1000.0;
        let (shift, turn) = scan.places.first().map_or((0.0, 0.0), |p| p.sight.from.distance(&step.pose));
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        frames.push(json!({
            "frame": stem, "joined": step.problem.is_none(), "problem": step.problem, "ms": round(took),
            "from_start_mm": round(shift), "from_start_deg": round(turn),
            "fit": step.fit.map(|f| json!({ "samples": f.samples, "covered": f.covered, "matched": f.matched, "error_mm": round(f.error), "hold": round(f.hold), "agree": round(f.agree) })),
        }));
    }
    let started = Instant::now();
    let corners = scan.corners()?;
    let mesh = if points { Mesh { corners, triangles: Vec::new() } } else { Mesh::new(corners, scan.spacing()) };
    let took = started.elapsed().as_secs_f64() * 1000.0;
    let file = dir.join("model.ply");
    std::fs::write(&file, mesh.ply(scan.spacing(), &scan.level)).map_err(|e| format!("{}: {e}", file.display()))?;
    if asc {
        let file = dir.join("model.asc");
        std::fs::write(&file, mesh.asc(scan.spacing(), &scan.level)).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(json!({
        "joined": scan.frames, "of": stems.len(), "corners": mesh.corners.len(), "triangles": mesh.triangles.len(), "full": scan.full(),
        "mesh_ms": took.round(), "file": file, "frames": frames,
    }))
}

/// Offline: follows the scanner through a saved scan again, as if it were live, and says
/// where every frame ended up. Changes nothing on disk. For trying out the tracking.
///
/// With `tried` it also gets the places a device fixed to the scanner might have said, and sees
/// nothing for a while.
pub fn track(dir: &Path, spacing: Option<f64>, tried: Option<&Tried>) -> Result<Value, String> {
    let recording = Recording::open(dir)?;
    let notes = Notes::load(dir)?;
    let card = Card::open().map_err(|e| format!("following a scan needs a graphics card: {e}"))?;
    let mut scan = Scan::new(&card, spacing.unwrap_or(notes.detail()))?;
    scan.range = notes.range.unwrap_or(RANGE);
    scan.markers = notes.markers.clone().unwrap_or_else(Ticked::all);
    let mut frames = Vec::new();
    let time = |id: u32| f64::from(id) * FRAME;
    let mut lead = Lead::default();
    let (mut said, mut placed) = (Vec::new(), Vec::new());
    if let Some((known, pretend)) = tried.and_then(|t| t.pretend.as_ref()) {
        // Any will do; it is the one that `mount` has to find below.
        let mount = Mount { pose: Pose { r: rotation([0.3, -1.4, 0.5]), t: [40.0, -110.0, 30.0] }, late: 0.08, scale: 1.0 };
        let mut truth = Vec::new();
        for i in (0..recording.len().min(known.len())).filter(|&i| recording.usable(i, &notes)) {
            truth.extend(known[i].map(|p| (i, p)));
        }
        let truth = truth.into_iter().map(|(i, p)| Ok((time(recording.id(i)?), p))).collect::<Result<Vec<_>, String>>()?;
        said = pretend.speaks(&truth, &mount);
        said.iter().for_each(|f| lead.way.keep(*f));
        lead.mount = Some(mount);
    }
    for i in (0..recording.len()).filter(|&i| recording.usable(i, &notes)) {
        let mut frame = recording.read(i)?;
        if tried.is_some_and(|t| t.blind.iter().any(|b| b.contains(&i))) {
            frame.depth.fill(0);
        }
        scan.aim(frame.lens, &frame.camera);
        let started = Instant::now();
        scan.outside = lead.guess(time(frame.id));
        scan.saved = std::mem::take(&mut frame.stickers);
        let step = scan.add(frame.id, &frame.depth, frame.color.as_deref())?;
        if step.problem.is_none() {
            lead.placed(time(frame.id), &step.pose);
            placed.push((time(frame.id), step.pose));
        }
        frames.push(json!({
            "frame": i, "id": frame.id, "problem": step.problem, "led": step.led, "place": step.problem.is_none().then(|| step.pose.columns()),
            "ms": started.elapsed().as_secs_f64() * 1000.0,
            "fit": step.fit.map(|f| json!([f.samples, f.covered, f.matched, f.error, f.hold, f.agree, f.sure_place, f.alike, f.whole])),
        }));
    }
    let mount = (!said.is_empty()).then(|| {
        let mut way = outside::Way::default();
        said.iter().for_each(|f| way.keep(*f));
        match outside::mount(&placed, &way) {
            Ok(f) => {
                let (truth, (mm, deg)) = (lead.mount.expect("set above"), f.mount.pose.distance(&lead.mount.expect("set above").pose));
                json!({ "off_mm": mm, "off_deg": deg, "off_ms": (f.mount.late - truth.late) * 1000.0, "scale": f.mount.scale, "left_mm": f.mm, "left_deg": f.deg, "pairs": f.pairs })
            }
            Err(e) => json!(e),
        }
    });
    Ok(json!({ "joined": scan.frames, "frames": frames, "mount": mount }))
}

/// Seconds from one frame to the next.
const FRAME: f64 = 0.09;

/// What `track` tries out on a recording.
#[derive(Default)]
pub struct Tried {
    /// Where the scanner really was, by frame, and what a device makes of it.
    pub pretend: Option<(Vec<Option<Pose>>, Pretend)>,
    /// Frames that show nothing, as when the scanner is carried somewhere else.
    pub blind: Vec<std::ops::Range<usize>>,
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::calibration::mul;
    use crate::depth::{in_rows, rotation};

    pub const LENS: [f64; 3] = [580.0, 240.0, 288.0];

    /// Distance from the nearest surface: a table with a box and a ball on it.
    /// The table is at y = 0 and y points down; millimetres.
    pub fn scene(p: Vec3, objects: bool) -> f64 {
        let table = -p[1];
        if !objects {
            return table;
        }
        let d = [(p[0] + 30.0).abs() - 24.0, (p[1] + 25.0).abs() - 25.0, p[2].abs() - 18.0];
        let outside = d.iter().map(|v| v.max(0.0).powi(2)).sum::<f64>().sqrt();
        let block = outside + d[0].max(d[1]).max(d[2]).min(0.0);
        let ball = ((p[0] - 45.0).powi(2) + (p[1] + 30.0).powi(2) + (p[2] - 10.0).powi(2)).sqrt() - 30.0;
        table.min(block).min(ball)
    }

    /// Where the scanner stands after turning `degrees` around the table's middle.
    pub fn place(degrees: f64) -> Pose {
        let down = rotation([(-35.0f64).to_radians(), 0.0, 0.0]);
        let around = rotation([0.0, degrees.to_radians(), 0.0]);
        let r = crate::calibration::matmul(&around, &down);
        // Looks at a point a little above the table from 320 mm away.
        Pose { r, t: std::array::from_fn(|k| [0.0, -20.0, 0.0][k] - 320.0 * r[k][2]) }
    }

    /// The depth image from there, with some noise.
    pub fn photograph(at: &Pose, objects: bool, seed: u32) -> Vec<u16> {
        look(at, 100.0, seed, |p| scene(p, objects))
    }

    /// The same of anything, given how far each point is from it, and from where on to look.
    pub fn look(at: &Pose, from: f64, seed: u32, scene: impl Fn(Vec3) -> f64 + Sync) -> Vec<u16> {
        let (w, h) = Live::SIZE;
        let mut depth = vec![0u16; w * h];
        in_rows(&mut depth, depth::cores(), |first, rows| {
            for (k, out) in rows.iter_mut().enumerate() {
                let (x, y) = (k % w, first + k / w);
                let ray = [(x as f64 - LENS[1]) / LENS[0], (y as f64 - LENS[2]) / LENS[0], 1.0];
                let length = dot(ray, ray).sqrt();
                let way = mul(&at.r, ray.map(|v| v / length));
                let mut far = from;
                for _ in 0..200 {
                    let d = scene(std::array::from_fn(|i| at.t[i] + far * way[i]));
                    far += d;
                    if d < 0.001 || far > 1000.0 {
                        break;
                    }
                }
                if far < 1000.0 {
                    let mut n = (y * w + x) as u32 ^ seed.wrapping_mul(0x9e37_79b9);
                    n = (n ^ n >> 15).wrapping_mul(0x85eb_ca6b);
                    n = (n ^ n >> 13).wrapping_mul(0xc2b2_ae35);
                    let noise = f64::from((n >> 16) % 5) - 2.0;
                    *out = (far / length * 10.0 + noise) as u16;
                }
            }
        });
        depth
    }

    /// `photograph`, but the right part shows something lumpy much further away that creeps along
    /// by itself, like the person who scans.
    pub fn with_someone_behind(at: &Pose, i: u32) -> Vec<u16> {
        let w = Live::SIZE.0;
        let mut depth = photograph(at, true, i);
        let behind = look(at, 330.0, 100 + i, |p| {
            let p: Vec3 = [p[0] - 0.5 * f64::from(i), p[1] + 0.3 * f64::from(i), p[2]];
            let lumps = 15.0 * (p[0] / 25.0).sin() * (p[1] / 25.0).sin() * (p[2] / 25.0).cos();
            0.6 * (450.0 - dot(p, p).sqrt() + lumps)
        });
        for (k, z) in depth.iter_mut().enumerate().filter(|(k, _)| k % w > w * 11 / 20) {
            // Next to what is in front, one of the two cameras sees nothing of it.
            *z = if k % w > w * 11 / 20 + 16 { behind[k] } else { 0 };
        }
        depth
    }

    /// As when there is no room for more.
    pub fn coarsen(scan: &mut Scan) {
        scan.volume.coarsen().unwrap();
        scan.volume.short = true;
    }

    /// As when the card itself is too small for it.
    pub fn too_big(scan: &mut Scan) {
        scan.volume.coarsen().unwrap();
    }

    /// Always gives one: without a graphics card, opening it ends the test.
    pub fn start() -> Option<Scan> {
        match Card::open() {
            Ok(card) => {
                let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
                let mut scan = Scan::new(&card, 1.0).unwrap();
                scan.aim(LENS, &camera);
                scan.markers = Ticked::all();
                Some(scan)
            }
            Err(_) => None,
        }
    }

    #[test]
    fn two_tags_are_enough_at_the_edge_of_a_model() {
        // As measured on a real sheet of tags, coming back from another side.
        let fit = |tags: usize, agree: f64| Fit {
            pose: Pose::default(), samples: 21235, covered: 2834, matched: 2780, error: 0.24, hold: 0.056, alone: 0.001, shape: 0.001,
            pins: 4 * tags, tags, recognised: true, agree, alike: None, whole: None, photo: false, sure_place: false, loose: false,
        };
        assert!(judge(&fit(2, 0.95)).is_none());
        // One may have been moved, and what does lie on the model still has to agree.
        assert!(judge(&fit(1, 0.95)).is_some() && judge(&fit(2, 0.5)).is_some());
    }

    #[test]
    fn follows_the_scanner_around_an_object() {
        let Some(mut scan) = start() else { return };
        let grey = vec![100u8; PICTURE.0 * PICTURE.1 * 3];
        let mut worst = (0.0f64, 0.0f64);
        let mut from_table = Pose::default();
        for i in 0..=60 {
            let truth = place(f64::from(i) * 2.0);
            let step = scan.add(i, &photograph(&truth, true, i), Some(&grey)).unwrap();
            assert!(step.problem.is_none(), "frame {i}: {:?} {:?}", step.problem, step.fit);
            if i == 0 {
                from_table = step.pose.after(&truth.inverse());
            }
            let (shift, turn) = from_table.after(&truth).distance(&step.pose);
            worst = (worst.0.max(shift), worst.1.max(turn));
        }
        let mesh = Mesh::new(scan.corners().unwrap(), scan.spacing());
        let back = from_table.inverse();
        let points: Vec<Vec3> = mesh.positions(1.0).into_iter().map(|p| back.apply(p)).collect();
        let mut errors: Vec<f64> = points.iter().map(|p| scene(*p, true).abs()).collect();
        errors.sort_by(f64::total_cmp);
        let at = |share: f64| errors[(errors.len() as f64 * share) as usize];
        println!("place off by at most {:.2} mm, {:.3} deg; surface off by {:.3} mm (median), {:.3} mm (95%)", worst.0, worst.1, at(0.5), at(0.95));
        assert!(worst.0 < 1.0 && worst.1 < 0.2, "place off by {worst:?}");
        assert!(at(0.5) < 0.1 && at(0.95) < 0.6, "surface off by {} and {}", at(0.5), at(0.95));

        // The table lies level at height 0, so the box's top is 50 mm up.
        let level = scan.level.after(&from_table);
        let heights = [[-90.0, 0.0, 0.0], [60.0, 0.0, 60.0], [-30.0, -50.0, 0.0]].map(|p| level.apply(p)[2]);
        println!("table at {:.2} and {:.2} mm, box top at {:.2} mm", heights[0], heights[1], heights[2]);
        assert!(heights[0].abs() < 0.4 && heights[1].abs() < 0.4 && (heights[2] - 50.0).abs() < 0.4);

        // Triangles face outwards, as the corners' own directions do.
        let grid = mesh.positions(1.0);
        let right = mesh.triangles.iter().filter(|t| {
            let [a, b, c] = t.map(|i| grid[i as usize]);
            let side = |p: Vec3| std::array::from_fn(|k| p[k] - a[k]);
            let normal = crate::planes::cross(side(b), side(c));
            dot(normal, crate::mesh::direction(&mesh.corners[t[0] as usize]).map(f64::from)) > 0.0
        });
        assert!(right.count() * 1000 > mesh.triangles.len() * 990);
        // Every pixel was the same grey, so the model is too.
        let mut expected = [100u8; 3];
        capture::balance(&mut expected);
        let c = mesh.corners[mesh.corners.len() / 2][2].to_le_bytes();
        assert!((0..3).all(|k| c[k].abs_diff(expected[k]) <= 2), "{c:?} instead of {expected:?}");

        // Look away, then come back to where it began.
        let blank = vec![0u16; Live::SIZE.0 * Live::SIZE.1];
        assert!(scan.add(61, &blank, None).unwrap().problem.is_some());
        let truth = place(1.0);
        let found = (0..12).find(|&i| scan.add(90 + i, &photograph(&truth, true, 90 + i), None).unwrap().problem.is_none());
        let (shift, turn) = from_table.after(&truth).distance(&scan.pose);
        println!("found back after {found:?} more frames, off by {shift:.2} mm, {turn:.3} deg");
        assert!(found.is_some() && shift < 1.0 && turn < 0.2);
    }

    #[test]
    fn a_guess_from_outside_leads_back_but_proves_nothing() {
        let Some(mut scan) = start() else { return };
        let mut from_table = Pose::default();
        for i in 0..=30 {
            let truth = place(f64::from(i) * 2.0);
            let step = scan.add(i, &photograph(&truth, true, i), None).unwrap();
            assert!(step.problem.is_none() && !step.led, "frame {i}");
            if i == 0 {
                from_table = step.pose.after(&truth.inverse());
            }
        }
        let blank = vec![0u16; Live::SIZE.0 * Live::SIZE.1];
        // Off by 2 cm and 3 degrees, then by far more than it says.
        for (id, off, near) in [(90, [20.0, 0.0, 0.0], true), (130, [0.0, 0.0, 250.0], false)] {
            scan.add(id, &blank, None).unwrap();
            // Without a place to go back to, its own search finds nothing and the guess has to do.
            // Otherwise the search comes first, and the guess is not even asked.
            if near {
                scan.places.clear();
            }
            let mut placed = None;
            for i in 1..12 {
                let truth = place(20.0 + f64::from(i));
                let there = from_table.after(&truth);
                scan.outside = Some(Guess { pose: there.after(&Pose { r: rotation([0.0, 0.05, 0.0]), t: off }), mm: 25.0, deg: 4.0 });
                let step = scan.add(id + 20 + i, &photograph(&truth, true, i), None).unwrap();
                // Led or not, it takes another frame to confirm the place.
                assert!(!step.led || step.problem.is_some());
                assert!(i > 1 || step.led == near, "{:?}", step.fit);
                if step.problem.is_none() {
                    let (shift, turn) = there.distance(&step.pose);
                    assert!(shift < 1.0 && turn < 0.2, "off by {shift:.2} mm, {turn:.3} deg");
                    placed = placed.or(Some(i));
                }
            }
            println!("placed again with frame {placed:?}");
            assert!(placed.is_some_and(|i| !near || i <= 4));
        }
    }

    #[test]
    fn equal_ribs_are_not_told_apart_by_a_guess() {
        let Some(mut scan) = start() else { return };
        // Seventeen ribs, 8 mm from one to the next, 4 mm wide.
        let ribs = |p: Vec3| {
            let x = p[0] - 8.0 * (p[0] / 8.0).round().clamp(-8.0, 8.0);
            let d = [x.abs() - 2.0, (p[1] + 3.0).abs() - 3.0, p[2].abs() - 30.0];
            let outside = d.iter().map(|v| v.max(0.0).powi(2)).sum::<f64>().sqrt();
            (-p[1]).min(outside + d[0].max(d[1]).max(d[2]).min(0.0))
        };
        let mut from_table = Pose::default();
        for i in 0..=30 {
            let truth = place(f64::from(i));
            let step = scan.add(i, &look(&truth, 100.0, i, ribs), None).unwrap();
            if i == 0 {
                from_table = step.pose.after(&truth.inverse());
            }
        }
        let (mut right, mut none, mut wrong) = (0, 0, 0);
        for (k, off) in [0.0, 8.0, -8.0, 16.0, 4.0].into_iter().enumerate() {
            for at in [5.0, 15.0, 25.0] {
                let truth = place(at);
                let there = from_table.after(&truth);
                let surface = scan.surface(&look(&truth, 100.0, 50 + k as u32, ribs), scan.size, scan.volume.lens, depth::cores()).unwrap();
                let probe = Probe::new(&surface, None, Vec::new()).unwrap();
                // Off across the ribs.
                let pose = from_table.after(&Pose { t: [truth.t[0] + off, truth.t[1], truth.t[2]], ..truth });
                // Looked at by itself, the wrong rib may well pass.
                let alone = scan.try_at(&probe, None, &[(pose, CLOSE)]).unwrap();
                wrong += alone.iter().filter(|f| there.distance(&f.pose).0 > 4.0 && (judge(f).is_none() && certain(f) || likely(f))).count();
                let found = scan.led(&probe, &Guess { pose, mm: 6.0, deg: 1.5 }).unwrap();
                println!("guess off by {off} at {at}: {:?}", found.map(|f| (there.distance(&f.pose), f.agree, f.hold)));
                match found {
                    Some(f) => {
                        assert!(there.distance(&f.pose).0 < 2.0);
                        right += 1;
                    }
                    None => none += 1,
                }
            }
        }
        println!("{right} right, {none} refused; {wrong} wrong ribs would have passed by themselves");
    }

    /// What the colour camera sees of a bare table that has a print all over.
    fn print(at: &Pose) -> Vec<u8> {
        let spot = |x: i64, y: i64| {
            let v = (x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B)).wrapping_mul(0xC2B2_AE35);
            40 + ((v >> 13) & 127) as u8
        };
        let mut rgb = Vec::new();
        for i in 0..PICTURE.0 * PICTURE.1 {
            let (x, y) = ((i % PICTURE.0) as f64, (i / PICTURE.0) as f64);
            let way = mul(&at.r, [(x - 319.75) / 500.0, (y - 255.75) / 500.0, 1.0]);
            let far = -at.t[1] / way[1];
            let on = [at.t[0] + far * way[0], at.t[2] + far * way[2]].map(|v| (v / 9.0).floor() as i64);
            rgb.extend([spot(on[0], on[1]); 3]);
        }
        rgb
    }

    #[test]
    fn someone_moving_behind_the_object_does_not_drag_it_along() {
        let Some(mut scan) = start() else { return };
        let mut from_table = Pose::default();
        let mut worst = 0.0f64;
        for i in 0..=40 {
            let truth = place(f64::from(i) * 1.5);
            let step = scan.add(i, &with_someone_behind(&truth, i), None).unwrap();
            assert!(step.problem.is_none(), "frame {i}: {:?} {:?}", step.problem, step.fit);
            if i == 0 {
                from_table = step.pose.after(&truth.inverse());
            }
            worst = worst.max(from_table.after(&truth).distance(&step.pose).0);
        }
        println!("place off by at most {worst:.2} mm");
        assert!(worst < 1.0, "place off by {worst:.2} mm");
    }

    #[test]
    fn a_new_scan_starts_without_doubt() {
        let Some(mut scan) = start() else { return };
        scan.doubt = true;
        scan.clear(1.0);
        assert!(!scan.doubt);
    }

    #[test]
    fn follows_a_print_on_a_flat_table_and_finds_it_again() {
        let Some(mut scan) = start() else { return };
        let mut from_table = Pose::default();
        for i in 0..=20 {
            let truth = place(f64::from(i));
            let step = scan.add(i, &photograph(&truth, false, i), Some(&print(&truth))).unwrap();
            assert!(step.problem.is_none(), "frame {i}: {:?} {:?}", step.problem, step.fit);
            if i == 0 {
                from_table = step.pose.after(&truth.inverse());
            }
            let (shift, turn) = from_table.after(&truth).distance(&step.pose);
            assert!(shift < 0.6 && turn < 0.15, "frame {i}: off by {shift:.2} mm, {turn:.3} deg");
        }
        // Away for a while, then back with the scanner rolled to the side.
        let blank = vec![0u16; Live::SIZE.0 * Live::SIZE.1];
        for i in 21..35 {
            assert!(scan.add(i, &blank, None).unwrap().problem.is_some());
        }
        assert!(!scan.known);
        let truth = |i: u32| place(8.0 + 0.5 * f64::from(i)).after(&Pose { r: rotation([0.0, 0.0, 0.7]), t: [0.0; 3] });
        let found = (0..8).find(|&i| scan.add(35 + i, &photograph(&truth(i), false, i), Some(&print(&truth(i)))).unwrap().problem.is_none());
        let (shift, turn) = from_table.after(&truth(found.expect("not found again"))).distance(&scan.pose);
        println!("found after {found:?} more frames, off by {shift:.2} mm, {turn:.3} deg");
        assert!(shift < 0.8 && turn < 0.2, "off by {shift:.2} mm, {turn:.3} deg");
    }

    #[test]
    fn holding_still_does_not_confirm_a_likely_place() {
        // The model lacks everything close by, so only a part agrees later. How much decides
        // whether the place counts as likely, which only a narrow range does.
        let mut tried = Vec::new();
        for nearest in 303..312 {
            let Some(mut scan) = start() else { return };
            scan.range = [f64::from(nearest), 1000.0];
            for i in 0..12 {
                assert!(scan.add(i, &photograph(&place(f64::from(i)), true, i), None).unwrap().problem.is_none());
            }
            // As if searching had just found the last place, but not for certain.
            scan.range = [0.0, 1000.0];
            let (last, frames) = (scan.pose, scan.frames);
            (scan.pose, scan.found, scan.known, scan.unsure) = (last, last, true, LIKELY);
            let first = scan.add(12, &photograph(&place(11.0), true, 12), None).unwrap();
            if first.problem != Some(STILL) {
                tried.push((nearest, first.problem));
                continue;
            }
            for i in 13..19 {
                let step = scan.add(i, &photograph(&place(11.0), true, i), None).unwrap();
                assert_eq!((step.problem, scan.frames), (Some(STILL), frames), "{:?}", step.fit);
            }
            let placed = (1..=4).find(|&i| scan.add(18 + i, &photograph(&place(11.0 + f64::from(i)), true, 18 + i), None).unwrap().problem.is_none());
            assert!(placed.is_some());
            return;
        }
        panic!("never only likely: {tried:?}");
    }

    /// A flat table: equal keys on one side, a faint print that repeats nowhere on the other.
    fn keyboard(at: &Pose, border: f64, pitch: f64, faint: f64) -> Vec<u8> {
        let mut rgb = Vec::new();
        for i in 0..PICTURE.0 * PICTURE.1 {
            let (x, y) = ((i % PICTURE.0) as f64, (i / PICTURE.0) as f64);
            let way = mul(&at.r, [(x - 319.75) / 500.0, (y - 255.75) / 500.0, 1.0]);
            let far = -at.t[1] / way[1];
            let on = [at.t[0] + far * way[0], at.t[2] + far * way[2]];
            let v = if on[0] < border {
                if on.iter().any(|v| v.rem_euclid(pitch) < pitch * 0.25) { 40.0 } else { 150.0 }
            } else {
                let [x, y] = on.map(|v| (v / 9.0).floor() as i64);
                let n = (x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B)).wrapping_mul(0xC2B2_AE35);
                100.0 + ((40 + (n >> 13 & 127)) as f64 - 100.0) * faint
            };
            rgb.extend([v as u8; 3]);
        }
        rgb
    }

    #[test]
    fn does_not_join_one_key_off() {
        let all = [14.0, 19.0].into_iter().flat_map(|p| [0.0, 40.0, 80.0].into_iter().flat_map(move |b| [0.55, 0.65, 0.75, 0.85].map(|s| (p, b, s))));
        for (pitch, border, shift) in all {
            let Some(mut scan) = start() else { return };
            let a = place(0.0);
            let mut b = a;
            b.t[0] += pitch * shift;
            scan.add(0, &photograph(&a, false, 0), Some(&keyboard(&a, border, pitch, 0.3))).unwrap();
            let from = scan.pose.after(&a.inverse());
            let step = scan.add(1, &photograph(&b, false, 1), Some(&keyboard(&b, border, pitch, 0.3))).unwrap();
            let off = from.after(&b).distance(&step.pose).0;
            println!("KEY {pitch} {border} {shift} {:?} {off:.1}", step.problem);
            assert!(step.problem.is_some() || off < 1.0, "{pitch} mm keys moved by {shift}: {off} mm off, {:?}", step.fit);
        }
    }

    #[test]
    fn does_not_trust_a_jump_to_other_keys() {
        let Some(mut scan) = start() else { return };
        let mut from = Pose::default();
        for i in 0..90 {
            let at = place(f64::from(i) * 4.0);
            let step = scan.add(i, &photograph(&at, true, i), Some(&keyboard(&at, 0.0, 19.0, 1.0))).unwrap();
            if i == 0 {
                from = step.pose.after(&at.inverse());
            }
        }
        // Everything on the table is gone, and there are keys all over it.
        for i in 90..94 {
            let mut at = place(f64::from(i - 90));
            at.t[1] -= 60.0;
            let step = scan.add(i, &photograph(&at, false, i), Some(&keyboard(&at, 500.0, 19.0, 1.0))).unwrap();
            let off = from.after(&at).distance(&step.pose).0;
            println!("JUMP {i} {:?} {off:.1} {:?}", step.problem, step.fit);
            assert!(step.problem.is_some() || off < 1.0, "{off} mm off, {:?}", step.fit);
        }
    }

    #[test]
    fn goes_on_after_a_frame_without_anything() {
        let Some(mut scan) = start() else { return };
        // Only the lowest part of the objects is in range, which hardly holds.
        scan.range = [310.0, 1000.0];
        for i in 0..12 {
            assert!(scan.add(i, &photograph(&place(f64::from(i)), true, i), None).unwrap().problem.is_none());
        }
        let nothing = vec![0; photograph(&place(0.0), true, 0).len()];
        assert!(scan.add(12, &nothing, None).unwrap().problem.is_some());
        let step = scan.add(13, &photograph(&place(13.0), true, 13), None).unwrap();
        println!("BLANK {:?} {:?}", step.problem, step.fit);
        assert!(step.problem.is_none(), "{step:?}");
    }

    /// Without a colour picture the infrared one shows the stickers, and they hold a scan on a
    /// bare table and lead back to it.
    #[test]
    fn stickers_in_an_infrared_picture_hold_a_bare_table() {
        let Some(mut scan) = start() else { return };
        let camera = Camera { fx: 1000.0, fy: 1000.0, cx: 640.0, cy: 512.0, dist: [0.0; 5], r: Pose::default().r, t: [0.0; 3] };
        // The colour camera looks elsewhere.
        scan.aim(LENS, &Camera { t: [300.0, 0.0, 0.0], ..camera.clone() });
        let spots = [[-60.0, 0.0], [-25.0, 31.0], [0.0, -28.0], [33.0, 9.0], [62.0, -17.0], [20.0, 45.0], [-38.0, -41.0]];
        let mut from = Pose::default();
        let mut add = |scan: &mut Scan, i: u32, degrees: f64, seen: bool| {
            let at = place(degrees);
            scan.instead = seen.then(|| (picture_of(&at, &spots), camera.clone()));
            let step = scan.add(i, &photograph(&at, false, i), None).unwrap();
            if i == 0 {
                from = step.pose.after(&at.inverse());
            }
            (step.problem, from.after(&at).distance(&step.pose).0)
        };
        for i in 0..25 {
            let (problem, off) = add(&mut scan, i, f64::from(i) * 2.0, true);
            assert!(problem.is_none() && off < 1.0, "{i}: {off:.2} mm off, {problem:?}");
        }
        assert!(scan.board.count() >= 6, "{}", scan.board.count());
        // Nothing but a bare table for a while, then another place with the stickers.
        for i in 25..60 {
            assert!(add(&mut scan, i, 48.0, false).0.is_some() || i < 27);
        }
        let back = (60..70).map(|i| add(&mut scan, i, f64::from(i - 50), true)).find(|s| s.0.is_none());
        assert!(back.is_some_and(|s| s.1 < 1.0), "{back:?}");
    }

    #[test]
    fn refining_does_not_accept_one_key_off() {
        for border in [40.0, 60.0, 80.0] {
            let Some(mut scan) = start() else { return };
            let a = place(0.0);
            let rgb = keyboard(&a, border, 19.0, 1.0);
            scan.add(0, &photograph(&a, false, 0), Some(&rgb)).unwrap();
            let (truth, mut wrong) = (scan.pose, scan.pose);
            wrong.t[0] += 19.0;
            let surface = scan.surface(&photograph(&a, false, 5), scan.size, LENS, 8).unwrap();
            let off = scan.find(&surface, Some(&rgb), &[], &[wrong]).unwrap().map(|p| p.distance(&truth).0);
            println!("FIND {border} {off:?}");
            assert!(off.is_none_or(|off| off < 1.0), "{off:?} mm off");
        }
    }

    #[test]
    fn refuses_to_guess_on_a_bare_table() {
        let Some(mut scan) = start() else { return };
        assert!(scan.add(1, &photograph(&place(0.0), false, 1), None).unwrap().problem.is_none());
        let step = scan.add(2, &photograph(&place(3.0), false, 2), None).unwrap();
        println!("{:?}", step);
        assert!(step.problem.is_some_and(|p| p.starts_with("Too flat")), "{step:?}");
        assert_eq!(scan.frames, 1);
    }

    /// The colour picture of a table with stickers lying at `spots`, from there.
    pub fn picture_of(at: &Pose, spots: &[[f64; 2]]) -> Vec<u8> {
        spread(PICTURE.1, |row| {
            let mut out = Vec::with_capacity(PICTURE.0 * 3);
            for col in 0..PICTURE.0 {
                let sum: u32 = (0..16).map(|k| {
                    let (x, y) = (col as f64 + f64::from(k % 4) / 4.0 - 0.375, row as f64 + f64::from(k / 4) / 4.0 - 0.375);
                    let way = mul(&at.r, [(x - 319.75) / 500.0, (y - 255.75) / 500.0, 1.0]);
                    let far = -at.t[1] / way[1];
                    let on = [at.t[0] + far * way[0], at.t[2] + far * way[2]];
                    let near = spots.iter().map(|s| (on[0] - s[0]).powi(2) + (on[1] - s[1]).powi(2)).fold(f64::MAX, f64::min).sqrt();
                    if near < 3.0 { 240 } else if near < 5.0 { 15 } else { 110 }
                }).sum();
                out.extend([(sum / 16) as u8; 3]);
            }
            out
        }).concat()
    }

    pub const STICKERS: [[f64; 2]; 11] =
        [[0.0, 0.0], [33.0, 9.0], [-41.0, 14.0], [12.0, -38.0], [-22.0, -31.0], [52.0, -27.0], [70.0, 31.0], [-68.0, -20.0], [8.0, 48.0], [-35.0, 60.0], [-80.0, 41.0]];

    #[test]
    fn stickers_hold_a_bare_table() {
        let Some(mut scan) = start() else { return };
        let mut from_table = Pose::default();
        let mut worst = (0.0f64, 0.0f64);
        for i in 0..=25 {
            let truth = place(f64::from(i) * 2.0);
            let step = scan.add(i, &photograph(&truth, false, i), Some(&picture_of(&truth, &STICKERS))).unwrap();
            assert!(step.problem.is_none(), "frame {i}: {step:?}");
            if i == 0 {
                from_table = step.pose.after(&truth.inverse());
            }
            let (shift, turn) = from_table.after(&truth).distance(&step.pose);
            worst = (worst.0.max(shift), worst.1.max(turn));
        }
        println!("off by at most {:.2} mm, {:.3} deg", worst.0, worst.1);
        assert!(worst.0 < 0.8 && worst.1 < 0.2, "off by {worst:?}");

        // Look away, then come back somewhere else and the other way round.
        let blank = vec![0u16; Live::SIZE.0 * Live::SIZE.1];
        assert!(scan.add(26, &blank, None).unwrap().problem.is_some());
        let truth = place(-140.0);
        let step = scan.add(27, &photograph(&truth, false, 90), Some(&picture_of(&truth, &STICKERS))).unwrap();
        let (shift, turn) = from_table.after(&truth).distance(&step.pose);
        println!("found back at once: {:?}, off by {shift:.2} mm, {turn:.3} deg", step.problem);
        assert!(step.problem.is_none() && shift < 0.6 && turn < 0.2, "{step:?}");
    }

    fn slid(p: &Pose, x: f64, z: f64) -> Pose {
        Pose { r: p.r, t: [p.t[0] + x, p.t[1], p.t[2] + z] }
    }

    /// Follows a bare table with stickers.
    struct Walk {
        scan: Scan,
        from_table: Pose,
        id: u32,
    }

    impl Walk {
        fn new() -> Option<Self> {
            Some(Walk { scan: start()?, from_table: Pose::default(), id: 0 })
        }

        /// Whether a frame from there was added, and how many mm off it is.
        fn see(&mut self, truth: &Pose, spots: &[[f64; 2]]) -> (bool, f64) {
            let step = self.scan.add(self.id, &photograph(truth, false, self.id), Some(&picture_of(truth, spots))).unwrap();
            if self.id == 0 {
                self.from_table = step.pose.after(&truth.inverse());
            }
            self.id += 1;
            (step.problem.is_none(), self.from_table.after(truth).distance(&step.pose).0)
        }
    }

    /// Like `Walk::see` after the first frame, but without comparing the photos, which can
    /// themselves mistake one part of a regular print for another.
    fn see_stickers_only(walk: &mut Walk, truth: &Pose, spots: &[[f64; 2]], boxed: bool) -> (bool, f64) {
        let scan = &mut walk.scan;
        let surface = scan.surface(&photograph(truth, boxed, walk.id), Live::SIZE, LENS, 4).unwrap();
        let rgb = picture_of(truth, spots);
        let probe = Probe::new(&surface, None, stickers::find(&rgb, PICTURE, &scan.camera, &surface, &scan.markers)).unwrap();
        let step = scan.locate(&probe, None, walk.id).unwrap();
        if step.problem.is_none() {
            scan.blend(&surface, surface.middle().unwrap(), Some(&rgb)).unwrap();
            scan.board.learn(&scan.pose, &probe.stickers);
        } else {
            scan.lost += 1;
        }
        scan.last = Some(Last { id: walk.id, sight: surface.sight(&Pose::default(), RAY_STEP), stickers: Board::of(&probe.stickers), texture: None, landmarks: None });
        walk.id += 1;
        (step.problem.is_none(), walk.from_table.after(truth).distance(&step.pose).0)
    }

    #[test]
    fn a_grid_of_stickers_is_no_pattern() {
        let grid: Vec<[f64; 2]> = (0..21 * 21).map(|i| [f64::from(i % 21 - 10) * 40.0, f64::from(i / 21 - 10) * 40.0]).collect();
        // Back after looking away, half a turn of the grid further, and too fast over it.
        for (then, each) in [(place(90.0), 0.0), (slid(&place(0.0), 60.0, 0.0), 0.0), (place(0.0), 26.0)] {
            let Some(mut walk) = Walk::new() else { return };
            assert!(walk.see(&place(0.0), &grid).0);
            for i in 1..8 {
                let (added, off) = see_stickers_only(&mut walk, &slid(&place(0.0), f64::from(i) * 8.0, 0.0), &grid, false);
                assert!(added && off < 0.6, "slowly over a grid: {added}, {off} mm off");
            }
            if each == 0.0 {
                walk.scan.look_away();
            }
            for i in 1..6 {
                let (added, off) = see_stickers_only(&mut walk, &slid(&then, if each == 0.0 { 0.0 } else { 56.0 + each * f64::from(i) }, 0.0), &grid, false);
                assert!(!added || off < 0.6, "{off} mm off");
            }
        }
    }

    #[test]
    fn four_stickers_are_not_enough_alone() {
        let all = [[-62.0, -48.0], [58.0, -45.0], [6.0, -74.0], [-14.0, -36.0], [34.0, -88.0]];
        // On a bare table, and with a box that shows where the scanner is as well.
        for (many, boxed) in [(4, false), (5, false), (4, true), (5, true)] {
            let Some(scan) = start() else { return };
            let mut walk = Walk { scan, from_table: Pose::default(), id: 1 };
            let first = walk.scan.add(0, &photograph(&place(0.0), boxed, 0), None).unwrap();
            walk.from_table = first.pose.after(&place(0.0).inverse());
            let surface = walk.scan.surface(&photograph(&place(0.0), boxed, 0), Live::SIZE, LENS, 4).unwrap();
            let seen = stickers::find(&picture_of(&place(0.0), &all[..many]), PICTURE, &walk.scan.camera, &surface, &walk.scan.markers);
            walk.scan.board.learn(&first.pose, &seen);
            for _ in 0..6 {
                assert!(see_stickers_only(&mut walk, &place(0.0), &all[..many], boxed).0);
            }
            assert_eq!(walk.scan.board.count(), many);
            walk.scan.look_away();
            let mut see = |aside: f64| see_stickers_only(&mut walk, &slid(&place(0.0), aside, 0.0), &all[..many], boxed);
            // Seeing the same again proves nothing new, unless the shape is clear.
            let again = [see(0.0).0, see(0.0).0, see(0.0).0];
            assert!(again[0] == (many == 5) && (boxed || again == [many == 5; 3]), "{many} {boxed}: {again:?}");
            let (added, off) = see(8.0);
            assert_eq!(added, many == 5 || boxed, "{many} {boxed}");
            assert!(!added || off < 0.6, "{off} mm off");
        }
    }

    #[test]
    fn two_stickers_are_no_pattern() {
        // Another pair, about as far apart as a known one, on a part never seen before.
        for gap in [120.0, 122.0] {
            let spots = [[-60.0, 0.0], [60.0, 0.0], [20.0, 60.0], [-30.0, 55.0], [5.0, -60.0], [-600.0 - gap / 2.0, 0.0], [-600.0 + gap / 2.0, 0.0]];
            let Some(mut walk) = Walk::new() else { return };
            for _ in 0..12 {
                assert!(walk.see(&place(0.0), &spots).0);
            }
            walk.scan.look_away();
            for _ in 0..4 {
                assert!(!walk.see(&slid(&place(0.0), -597.0, 2.0), &spots).0);
            }
        }
    }

    #[test]
    fn some_moved_stickers_do_not_stop_a_scan() {
        let Some(mut walk) = Walk::new() else { return };
        for _ in 0..12 {
            assert!(walk.see(&place(0.0), &STICKERS).0);
        }
        let mut spots = STICKERS;
        spots[1][0] += 15.0;
        spots[3][1] -= 15.0;
        for _ in 0..5 {
            let (added, off) = walk.see(&place(0.0), &spots);
            assert!(added && off < 0.6, "{added}, {off} mm off");
        }
    }

    #[test]
    fn a_clear_shape_counts_more_than_moved_stickers() {
        let sheet = [[60.0, 60.0], [93.0, 69.0], [19.0, 74.0], [72.0, 22.0], [38.0, 29.0]];
        let seen = |at: &Pose, slide: f64| -> Vec<Sticker> {
            let into = at.inverse();
            sheet.iter().map(|s| Sticker { at: into.apply([s[0] - slide, 0.0, s[1]]), facing: mul(&into.r, [0.0, -1.0, 0.0]), radius: 3.0, code: None }).collect()
        };
        for slide in [0.0, 6.0, 10.0, 20.0] {
            let Some(mut scan) = start() else { return };
            let mut from = Pose::default();
            for i in 0..12 {
                let truth = place(f64::from(i));
                let step = scan.add(i, &photograph(&truth, true, i), None).unwrap();
                if i == 0 {
                    from = step.pose.after(&truth.inverse());
                }
                assert!(step.problem.is_none());
            }
            for _ in 0..3 {
                scan.board.learn(&from.after(&place(0.0)), &seen(&place(0.0), 0.0));
            }
            let truth = place(12.0);
            let surface = scan.surface(&photograph(&truth, true, 12), Live::SIZE, LENS, 4).unwrap();
            let probe = Probe::new(&surface, None, seen(&truth, slide)).unwrap();
            let step = scan.locate(&probe, None, 12).unwrap();
            let off = from.after(&truth).distance(&step.pose).0;
            assert!(step.problem.is_none() && off < 0.6, "sheet slid by {slide}: {:?}, {off} mm off", step.problem);
        }
    }

    #[test]
    fn stickers_rule_out_a_place() {
        let Some(mut walk) = Walk::new() else { return };
        for _ in 0..5 {
            assert!(walk.see(&place(0.0), &STICKERS).0);
        }
        // The table looks the same from everywhere, but its stickers do not.
        let truth = place(0.0);
        let into = truth.inverse();
        let seen: Vec<Sticker> = STICKERS[..5].iter().map(|s| Sticker { at: into.apply([s[0], 0.0, s[1]]), facing: mul(&into.r, [0.0, -1.0, 0.0]), radius: 3.0, code: None }).collect();
        let surface = walk.scan.surface(&photograph(&truth, false, 9), Live::SIZE, LENS, 4).unwrap();
        let probe = Probe::new(&surface, None, seen).unwrap();
        let there = |x: f64| walk.scan.try_at(&probe, None, &[(walk.from_table.after(&slid(&truth, x, 0.0)), CLOSE)]).unwrap().pop();
        assert!(there(0.0).is_some_and(|f| f.pins == 5));
        assert!(there(100.0).is_none());
    }

    #[test]
    fn searching_does_not_lead_to_unknown_stickers() {
        let spots = [[60.0, 60.0], [93.0, 69.0]];
        // Where the surface agrees almost everywhere the stickers are new or were moved.
        for (added, aside, changed) in [(true, 0.0, true), (false, 25.0, true), (true, 25.0, false)] {
            let Some(mut scan) = start() else { return };
            let mut from = Pose::default();
            for i in 0..14 {
                let truth = place(f64::from(i));
                let step = scan.add(i, &photograph(&truth, true, i), None).unwrap();
                if i == 0 {
                    from = step.pose.after(&truth.inverse());
                }
                assert!(step.problem.is_none());
            }
            let at = from.after(&place(0.0));
            let into = place(0.0).inverse();
            let all = [spots[0], spots[1], [-60.0, 70.0], [-90.0, 10.0]];
            let board: Vec<Sticker> = all.iter().map(|s| Sticker { at: into.apply([s[0] + aside, 0.0, s[1] - aside]), facing: mul(&into.r, [0.0, -1.0, 0.0]), radius: 3.0, code: None }).collect();
            (0..3).for_each(|_| scan.board.learn(&at, &board));
            scan.look_away();
            let placed = (0..6).any(|i| {
                let truth = place(8.0 + f64::from(i));
                let into = truth.inverse();
                let seen = spots.iter().map(|s| Sticker { at: into.apply([s[0], 0.0, s[1]]), facing: mul(&into.r, [0.0, -1.0, 0.0]), radius: 3.0, code: None }).collect();
                let mut depth = photograph(&truth, true, 40 + i);
                if changed {
                    // Something else stands at the side of the view now.
                    depth.iter_mut().enumerate().filter(|(k, _)| k % Live::SIZE.0 < Live::SIZE.0 / 10).for_each(|(_, d)| *d = d.saturating_sub(300));
                }
                let surface = scan.surface(&depth, Live::SIZE, LENS, 4).unwrap();
                let step = scan.locate(&Probe::new(&surface, None, seen).unwrap(), None, 14 + i).unwrap();
                println!("{added} {aside} {changed}: {:?} agree {:?}", step.problem, step.fit.map(|f| f.agree));
                scan.last = Some(Last { id: 14 + i, sight: surface.sight(&Pose::default(), RAY_STEP), stickers: Board::default(), texture: None, landmarks: None });
                step.problem.is_none()
            });
            assert_eq!(placed, added);
        }
    }
}
