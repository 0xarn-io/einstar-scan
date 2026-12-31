//! The scanner's own calibration: read from flash (read-only) and decoded.
//!
//! The block layout, field order and key tables are ported from libeinstar
//! (src/calibration.cpp, BSD-3-Clause, see LICENSE-libeinstar).

use std::path::Path;
use std::time::Duration;

use nusb::transfer::{Buffer, Bulk, BulkOrInterrupt, In, Out};
use nusb::{Interface, MaybeFuture};
use serde_json::{json, Value};

use crate::{Link, GROUP_CAMERA};

const EP_BULK_OUT: u8 = 0x02;
const EP_BULK_IN: u8 = 0x82;
const PAGE_READ: u8 = 0x57;
const CHUNK: usize = 0x400;
const PAGE_TRANSFER: usize = 0x1400;
const PAGE_SIZE: usize = 0x1000;
/// What EXStar reads at connect: calibration plus device data.
pub const BLOB_SIZE: usize = 6568;

/// Reads the calibration blob. Page read is the only flash command implemented.
pub fn read_blob<T: BulkOrInterrupt>(link: &mut Link<T>, iface: &Interface) -> Result<Vec<u8>, String> {
    let mut out = iface.endpoint::<Bulk, Out>(EP_BULK_OUT).map_err(|e| format!("endpoint 02: {e}"))?;
    let mut inp = iface.endpoint::<Bulk, In>(EP_BULK_IN).map_err(|e| format!("endpoint 82: {e}"))?;
    for _ in 0..30 {
        if inp.transfer_blocking(Buffer::new(CHUNK), Duration::from_millis(10)).status.is_err() {
            break;
        }
    }
    let _ = inp.clear_halt().wait();

    let mut blob = Vec::new();
    let mut page = 0u16;
    while blob.len() < BLOB_SIZE {
        let mut last = String::new();
        let mut data = None;
        for _ in 0..3 {
            let mut request = vec![0u8; PAGE_TRANSFER];
            request[0] = link.take_id();
            request[2] = GROUP_CAMERA;
            request[3] = PAGE_READ;
            request[7] = 2;
            request[8..10].copy_from_slice(&page.to_be_bytes());
            let mut exchange = || -> Result<Vec<u8>, String> {
                for chunk in request.chunks(CHUNK) {
                    let done = out.transfer_blocking(chunk.to_vec().into(), Duration::from_secs(2));
                    done.status.map_err(|e| format!("send: {e}"))?;
                    std::thread::sleep(Duration::from_millis(1));
                }
                // The first read after a request often times out until the pipe is reset, so
                // reset and read again instead of resending. Skip replies to older requests.
                let mut reply = Vec::new();
                let mut last = String::from("only replies to older requests");
                for _ in 0..5 {
                    reply.clear();
                    while reply.len() < PAGE_TRANSFER {
                        let done = inp.transfer_blocking(Buffer::new(CHUNK), Duration::from_millis(600));
                        if let Err(e) = done.status {
                            last = format!("receive after {} bytes: {e}", reply.len());
                            let _ = inp.clear_halt().wait();
                            std::thread::sleep(Duration::from_millis(80));
                            break;
                        }
                        reply.extend_from_slice(&done.buffer);
                    }
                    if reply.len() >= PAGE_TRANSFER && reply[0] == request[0] {
                        return Ok(reply);
                    }
                }
                Err(last)
            };
            match exchange() {
                Ok(r) if r.len() >= 9 + PAGE_SIZE && r[0] == request[0] && r[2..4] == request[2..4] && r[4] == 0 => {
                    data = Some(r[9..9 + PAGE_SIZE].to_vec());
                    break;
                }
                Ok(r) => last = format!("bad reply, {} bytes: {}", r.len(), crate::hex(&r[..r.len().min(16)])),
                Err(e) => last = e,
            }
            let _ = inp.clear_halt().wait();
        }
        blob.extend(data.ok_or_else(|| format!("page {page}: {last}"))?);
        page += 1;
    }
    blob.truncate(BLOB_SIZE);
    Ok(blob)
}

pub type Vec3 = [f64; 3];
pub type Mat3 = [[f64; 3]; 3];

pub fn mul(m: &Mat3, v: Vec3) -> Vec3 {
    std::array::from_fn(|i| (0..3).map(|k| m[i][k] * v[k]).sum())
}

pub fn transpose(m: &Mat3) -> Mat3 {
    std::array::from_fn(|i| std::array::from_fn(|j| m[j][i]))
}

pub fn matmul(a: &Mat3, b: &Mat3) -> Mat3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

/// Points map into the camera as `x_cam = r * x + t`, in millimetres.
#[derive(Clone, Debug)]
pub struct Camera {
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
    /// k1 k2 p1 p2 k3, assumed to follow the OpenCV model.
    pub dist: [f64; 5],
    pub r: Mat3,
    pub t: Vec3,
}

impl Camera {
    /// Pixel position of a direction given in the camera frame.
    pub fn project(&self, v: Vec3) -> (f64, f64) {
        let (x, y) = (v[0] / v[2], v[1] / v[2]);
        let [k1, k2, p1, p2, k3] = self.dist;
        let r2 = x * x + y * y;
        let radial = 1.0 + r2 * (k1 + r2 * (k2 + r2 * k3));
        let xd = x * radial + 2.0 * p1 * x * y + p2 * (r2 + 2.0 * x * x);
        let yd = y * radial + p1 * (r2 + 2.0 * y * y) + 2.0 * p2 * x * y;
        (self.fx * xd + self.cx, self.fy * yd + self.cy)
    }
}

/// Rotation and translation taking points from camera `a` into camera `b`.
pub fn relative(a: &Camera, b: &Camera) -> (Mat3, Vec3) {
    let r = matmul(&b.r, &transpose(&a.r));
    let shift = mul(&r, a.t);
    (r, std::array::from_fn(|i| b.t[i] - shift[i]))
}

#[derive(Clone, Debug)]
pub struct Calibration {
    pub color: Camera,
    pub ir_left: Camera,
    pub ir_right: Camera,
}

const BLOCK: usize = 0x39B;
const BLOCK_SIZE: usize = 0xF21;
const KEY_OFFSET: usize = 33 * 8;
/// How the left and right key words are combined, word by word.
const KEY_COMBINE: &[u8; 64] = b"++-----++++----+++++----+-+++-+-++-+-+-++-+-+--+++-+-++-+++++---";
/// (field, key word, sign): corrections applied to both IR cameras.
const KEY_USE: [(usize, usize, f64); 22] = [
    (0, 0, -1.0), (1, 1, 1.0), (4, 2, 1.0), (5, 3, -1.0), (8, 4, -1.0), (10, 5, -1.0),
    (11, 6, 1.0), (12, 7, -1.0), (13, 8, -1.0), (14, 9, -1.0), (20, 50, 1.0), (21, 51, 1.0),
    (22, 52, 1.0), (23, 33, 1.0), (24, 34, -1.0), (25, 35, 1.0), (26, 36, -1.0), (27, 37, -1.0),
    (28, 38, -1.0), (29, 39, 1.0), (30, 40, 1.0), (31, 41, 1.0),
];

fn le_i32(b: &[u8], off: usize) -> i32 {
    i32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

fn camera(slot: &[u8], correction: &[f64; 32]) -> Result<Camera, String> {
    let f: [f64; 32] =
        std::array::from_fn(|i| f64::from_le_bytes(slot[i * 8..i * 8 + 8].try_into().unwrap()) + correction[i]);
    let c = Camera {
        fx: f[0],
        fy: f[1],
        cx: f[4],
        cy: f[5],
        dist: [f[10], f[11], f[12], f[13], f[14]],
        t: [f[20], f[21], f[22]],
        r: std::array::from_fn(|i| std::array::from_fn(|j| f[23 + i * 3 + j])),
    };
    let should_be_identity = matmul(&c.r, &transpose(&c.r));
    for (i, row) in should_be_identity.iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            // Negated so that NaN is rejected too.
            if !((v - f64::from(u8::from(i == j))).abs() < 1e-3) {
                return Err("camera rotation is not orthonormal; the decoding does not fit this unit".into());
            }
        }
    }
    Ok(c)
}

pub fn parse(blob: &[u8]) -> Result<Calibration, String> {
    let block = blob.get(BLOCK..BLOCK + BLOCK_SIZE).ok_or("calibration blob too short")?;
    if le_i32(block, 0) != 4 || &block[0xF1C..0xF20] != b"FQFQ" {
        return Err("calibration block markers missing".into());
    }
    let slot = |off: usize, size: usize| {
        if le_i32(block, off) == size as i32 {
            Ok(&block[off + 4..off + 4 + size])
        } else {
            Err(format!("calibration slot {off:#x} has an unexpected size"))
        }
    };
    from_slots(slot(0x108, 520)?, slot(0x610, 520)?, slot(0xB18, 264)?)
}

/// Loads a dumped blob, or a folder holding EXStar's LeftCCF.txt, RightCCF.txt and
/// TexCCF.txt (on Windows under Public/shining3d/EXStar/res/Einscan-E10/200x150).
pub fn load(path: &Path) -> Result<Calibration, String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    if !path.is_dir() {
        return parse(&read(path)?);
    }
    let file = |name: &str, size: usize| {
        let data = read(&path.join(name))?;
        if data.len() == size { Ok(data) } else { Err(format!("{name}: expected {size} bytes, got {}", data.len())) }
    };
    from_slots(&file("LeftCCF.txt", 520)?, &file("RightCCF.txt", 520)?, &file("TexCCF.txt", 264)?)
}

fn from_slots(left: &[u8], right: &[u8], color: &[u8]) -> Result<Calibration, String> {
    let mut correction = [0.0; 32];
    for (field, word, sign) in KEY_USE {
        let l = f64::from(le_i32(left, KEY_OFFSET + 4 * word));
        let r = f64::from(le_i32(right, KEY_OFFSET + 4 * word));
        correction[field] = sign * if KEY_COMBINE[word] == b'+' { l + r } else { l - r };
    }
    Ok(Calibration {
        color: camera(color, &[0.0; 32])?,
        ir_left: camera(left, &correction)?,
        ir_right: camera(right, &correction)?,
    })
}

pub fn summary(c: &Calibration) -> Value {
    let distance = |a: &Camera, b: &Camera| relative(a, b).1.iter().map(|v| v * v).sum::<f64>().sqrt();
    let show = |c: &Camera| json!({ "fx": c.fx, "fy": c.fy, "cx": c.cx, "cy": c.cy, "distortion": c.dist });
    let (r, _) = relative(&c.ir_left, &c.ir_right);
    json!({
        "color": show(&c.color),
        "ir_left": show(&c.ir_left),
        "ir_right": show(&c.ir_right),
        "ir_baseline_mm": distance(&c.ir_left, &c.ir_right),
        "ir_convergence_deg": ((r[0][0] + r[1][1] + r[2][2] - 1.0) / 2.0).acos().to_degrees(),
        "color_to_ir_left_mm": distance(&c.color, &c.ir_left),
        "color_to_ir_right_mm": distance(&c.color, &c.ir_right),
    })
}
