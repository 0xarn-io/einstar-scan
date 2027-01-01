//! Threads that bring news to the window, so that it only has to draw.

use std::sync::mpsc::{channel, sync_channel, Receiver, Sender};
use std::sync::Arc;

use egui::ColorImage;
use serde_json::Value;

use crate::calibrate::Desk;
use crate::camera::M4;
use crate::pictures::{spots, Depth, Geometry, Mark, Pictures, Spot};
use crate::scene::{Model, Shelf};
use crate::status::{Status, COLOR, DEPTH};
use crate::Host;

#[derive(Default)]
pub struct News {
    pub status: Status,
    pub images: [Option<Arc<ColorImage>>; 4],
    pub depth: Option<Seen>,
    /// The stickers and tags of the latest depth picture, if there is a new one.
    pub marks: Option<Vec<Mark>>,
    /// The same in the scanner's space, and where the scanner was in the model's.
    pub spots: Vec<Spot>,
    pub place: Option<M4>,
    pub desk: Desk,
    /// What is new about the assistant.
    pub chat: Option<Value>,
}

pub struct Seen {
    pub depth: Option<Depth>,
    /// Share of the picture that has a depth.
    pub found: f64,
    /// Distance to the middle of what can be used, in mm.
    pub middle: Option<usize>,
}

/// Follows the program. Waits until the window has taken the last news: a window that hangs
/// stops asking, and then the program turns the lights off.
pub fn follow(host: Arc<dyn Host>, ctx: egui::Context) -> Receiver<News> {
    let (out, news) = sync_channel(1);
    std::thread::spawn(move || {
        let mut pictures = Pictures::default();
        let (mut after, mut phase, mut seen) = (0, String::new(), None);
        // What was last heard of the assistant; None while there is none.
        let mut heard: Option<u64> = None;
        loop {
            let next = host.next(after);
            after = next.seq;
            let mut status = Status::read(&next.state);
            if status.phase == "starting" && phase != "starting" {
                pictures.restart();
            }
            phase.clone_from(&status.phase);
            let mut now = News::default();
            // The colour picture first: the depth picture may have been taken with it.
            for raw in next.pictures.iter().filter(|p| p.view != DEPTH) {
                now.images[raw.view] = match raw.view {
                    COLOR => Some(pictures.color(raw)).filter(|_| !pictures.marked()),
                    _ => Some(Arc::new(Pictures::infrared(raw))),
                };
            }
            if !status.color {
                pictures.forget_colors();
            }
            if let Some(raw) = next.pictures.iter().find(|p| p.view == DEPTH) {
                if let Some((marks, picture)) = pictures.marks(raw) {
                    now.marks = Some(marks);
                    now.spots = spots(&raw.geometry["marks"]);
                    now.place = Geometry::read(&raw.geometry).and_then(|g| g.place);
                    now.images[COLOR] = picture.or(now.images[COLOR].take());
                }
                let seen = pictures.depth(raw, status.scan.range);
                now.images[DEPTH] = Some(Arc::new(seen.image));
                now.depth = Some(Seen { depth: seen.depth, found: seen.found, middle: seen.middle });
            }
            // Not every depth picture has a colour picture to look at.
            if status.seen.is_none() && status.color && pictures.marked() {
                status.seen = seen;
            }
            seen = status.seen;
            now.status = status;
            now.desk = Desk::read(&host.calibration());
            let said = next.state["chat"]["seq"].as_u64();
            if said > heard || (said.is_none() && heard.is_some()) {
                let chat = said.map_or(Value::Null, |_| host.chat(heard.unwrap_or(0)));
                // It may have gone on since; what is asked for next time is only what came later.
                heard = said.map(|n| chat["seq"].as_u64().unwrap_or(n));
                now.chat = Some(chat);
            }
            if out.send(now).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    });
    news
}

/// Copies the program's model to the graphics card whenever it is asked to.
/// Without a model there is nothing to say; otherwise says which one could not be shown, and why.
pub fn loader(host: Arc<dyn Host>, ctx: egui::Context, device: wgpu::Device, queue: wgpu::Queue) -> (Sender<()>, Receiver<Option<Result<Model, String>>>) {
    let (ask, asked) = channel();
    let (out, loaded) = channel();
    std::thread::spawn(move || {
        let mut shelf = Shelf::default();
        while asked.recv().is_ok() {
            let mesh = host.model();
            if mesh.is_none() {
                shelf = Shelf::default();
            }
            let model = mesh.map(|mesh| shelf.take(&device, &queue, &*mesh));
            if out.send(model).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    });
    (ask, loaded)
}
