//! Which stickers and tags have something of the model in front of them. The depths at a few
//! points of each are fetched from the picture last drawn; nobody waits for the answer, which is
//! there by one of the next pictures.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::Arc;

use crate::camera::{add, length, place, Camera, V3};
use crate::pictures::Spot;

/// So many points of each are looked at.
const POINTS: usize = 5;
/// What the scanner sees is found anew with every picture; within so many mm it is the same.
const SAME: f64 = 5.0;
/// What is only this much closer, in mm, is the surface that they are on.
const NEAR: f64 = 5.0;

const WAITING: u8 = 0;
const DONE: u8 = 1;
const FAILED: u8 = 2;

#[derive(Default)]
pub struct Hidden {
    buffer: Option<wgpu::Buffer>,
    asked: Option<Asked>,
    /// The picture has changed since the last question.
    stale: bool,
    now: Vec<bool>,
    /// Where those are.
    places: Vec<V3>,
}

struct Asked {
    camera: Camera,
    places: Vec<V3>,
    /// How far away each point is; None for those outside of the picture.
    far: Vec<Option<f64>>,
    state: Arc<AtomicU8>,
}

impl Hidden {
    pub fn drawn(&mut self) {
        self.stale = true;
    }

    pub fn is(&self, spot: usize) -> bool {
        self.now.get(spot) == Some(&true)
    }

    /// The same for one that is about there, as the answer can be about the picture before.
    pub fn near(&self, spot: &Spot) -> bool {
        let off = |p: &V3| length(add(*p, spot.at[0], -1.0));
        self.places.iter().zip(&self.now).any(|(p, hidden)| *hidden && off(p) < SAME)
    }

    /// Takes an answer that has come and asks anew if the picture is another. True while one is
    /// awaited.
    pub fn update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, depths: &wgpu::Texture, camera: &Camera, spots: &[Spot]) -> bool {
        if let Some(asked) = &self.asked {
            device.poll(wgpu::PollType::Poll).ok();
            let state = asked.state.load(Relaxed);
            if state == WAITING {
                return true;
            }
            if let (DONE, Some(buffer)) = (state, &self.buffer) {
                if let Ok(bytes) = buffer.get_mapped_range(..) {
                    let drawn = bytes.chunks_exact(4).map(|b| asked.camera.depth(f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))));
                    let covered: Vec<bool> = asked.far.iter().zip(drawn).map(|(far, drawn)| matches!((far, drawn), (Some(far), Some(drawn)) if drawn < far - NEAR)).collect();
                    self.now = covered.chunks(POINTS).map(|c| 2 * c.iter().filter(|c| **c).count() > POINTS).collect();
                }
                buffer.unmap();
            }
            self.places = self.asked.take().map_or(Vec::new(), |a| a.places);
        }
        if !std::mem::take(&mut self.stale) || spots.is_empty() {
            return false;
        }
        let needed = (4 * POINTS * spots.len()) as u64;
        let buffer = match self.buffer.take() {
            Some(buffer) if buffer.size() >= needed => buffer,
            _ => device.create_buffer(&wgpu::BufferDescriptor { label: None, size: needed, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
        };
        let size = [depths.width(), depths.height()];
        let view = camera.view(f64::from(size[0]) / f64::from(size[1]));
        let mut commands = device.create_command_encoder(&Default::default());
        let points = spots.iter().flat_map(|s| s.some());
        let far = points.enumerate().map(|(k, p)| {
            let w = view[3] * p[0] + view[7] * p[1] + view[11] * p[2] + view[15];
            let [x, y, _] = place(&view, p).map(|v| v / w);
            if w <= 0.0 || x.abs() >= 1.0 || y.abs() >= 1.0 {
                return None;
            }
            let at = |v: f64, size: u32| (((v + 1.0) / 2.0 * f64::from(size)) as u32).min(size - 1);
            commands.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x: at(x, size[0]), y: at(-y, size[1]), z: 0 }, ..depths.as_image_copy() },
                wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 4 * k as u64, bytes_per_row: None, rows_per_image: None } },
                wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            );
            Some(w)
        });
        let far = far.collect();
        queue.submit([commands.finish()]);
        let state = Arc::new(AtomicU8::new(WAITING));
        let answer = state.clone();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| answer.store(if result.is_ok() { DONE } else { FAILED }, Relaxed));
        self.buffer = Some(buffer);
        self.asked = Some(Asked { camera: *camera, places: spots.iter().map(|s| s.at[0]).collect(), far, state });
        true
    }
}

impl Spot {
    /// The middle, and points halfway to the edge.
    fn some(&self) -> [V3; POINTS] {
        let mix = |a: V3, b: V3| std::array::from_fn(|k| (a[k] + b[k]) / 2.0);
        match self.at[..] {
            [a, b, c, d] => {
                let middle = mix(mix(a, c), mix(b, d));
                [middle, mix(middle, a), mix(middle, b), mix(middle, c), mix(middle, d)]
            }
            _ => {
                let mut round = self.around(4, 0.5);
                std::array::from_fn(|k| if k == 0 { self.at[0] } else { round.next().unwrap_or(self.at[0]) })
            }
        }
    }
}
