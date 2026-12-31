//! Made-up scan files, laid out as the README says and without using the reader's constants.

use std::path::PathBuf;

/// A folder of its own for each test, taken away afterwards.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("exstar-files-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    pub fn write(&self, name: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, data).unwrap();
        path
    }

    /// Frames and calibration of a scan.
    pub fn scan(&self, name: &str, frames: &[Vec<u8>]) -> PathBuf {
        let lens: Vec<u8> = [300.0, 500.0, 1200.0, 1200.0f64].iter().flat_map(|v| v.to_le_bytes()).collect();
        self.write(&format!("{name}.data_cm"), lens);
        let mut data = vec![0; 10 << 20];
        data.extend(frames.iter().flatten());
        self.write(&format!("{name}.data_base"), data)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn put<const N: usize>(d: &mut [u8], at: usize, value: [u8; N]) {
    d[at..at + N].copy_from_slice(&value);
}

pub const STICKERS: usize = 0x90;
pub const PLACE: usize = 0x200;
pub const PICTURE: usize = 0x270;
/// Where the depth begins.
const IMAGES: usize = 0x340;
const MASK: usize = IMAGES + 640 * 512 * 4 + 16;

/// A frame with two stickers, a picture and two known depths.
pub fn frame(own_lens: bool) -> Vec<u8> {
    let mut d = vec![0; MASK + 640 * 512];
    d[..6].copy_from_slice(b"BLOCK\x04");
    let length = d.len() as u64;
    put(&mut d, 8, length.to_le_bytes());
    for (k, s) in [0x79, STICKERS, PLACE, PICTURE, 0x290, 0x2a0, 0x2b0, 0x2c0, 0x2d0, 0x2e0].iter().enumerate() {
        put(&mut d, 0x29 + 8 * k, (*s as u64 - 0x28).to_le_bytes());
        put(&mut d, *s, 1u32.to_le_bytes());
    }
    put(&mut d, STICKERS + 4, 2u64.to_le_bytes());
    for sticker in 0..2 {
        let start = STICKERS + 12 + 118 * sticker;
        for k in 0..6 {
            put(&mut d, start + 8 * k, ((10 * sticker + k) as f64).to_le_bytes());
        }
        for k in 0..4 {
            put(&mut d, start + 86 + 8 * k, ((100 * (sticker + 1) + k) as f64).to_le_bytes());
        }
    }
    // A quarter turn about z: row vectors (x, y, z) become (-y, x, z).
    for (k, v) in [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 10.0, 20.0, 30.0f64].iter().enumerate() {
        put(&mut d, PLACE + 4 + 8 * k, v.to_le_bytes());
    }
    put(&mut d, PICTURE + 4, 4u32.to_le_bytes());
    put(&mut d, PICTURE + 8, [0xff, 0xd8, 0xff, 7]);
    put(&mut d, 0x2b4, 5u32.to_le_bytes());
    if own_lens {
        for (k, v) in [500.0, 500.0, 100.0, 50.0f64].iter().enumerate() {
            put(&mut d, IMAGES - 40 + 8 * k, v.to_le_bytes());
        }
    }
    put(&mut d, IMAGES, 4.6e-40f32.to_le_bytes());
    put(&mut d, IMAGES + 4 * (50 * 640 + 100), 2.0f32.to_le_bytes());
    put(&mut d, IMAGES + 4 * (50 * 640 + 150), 200.0f32.to_le_bytes());
    put(&mut d, IMAGES - 8, (640 * 512u64).to_le_bytes());
    put(&mut d, MASK - 8, (640 * 512u64).to_le_bytes());
    d[MASK + 7] = 1;
    d
}

/// Three points and a triangle. `extras` are further values per point.
pub fn model(version: &str, colors: bool, extras: &[&str]) -> Vec<u8> {
    let mut d = b"\x03\0\0\x001.0\0\xff\xff\xff\xff\x04\0\0\0".to_vec();
    d.extend(version.as_bytes());
    d.push(0);
    let number = |d: &mut Vec<u8>, v: usize| d.extend((v as u32).to_le_bytes());
    for part in 0..3 {
        if part == 2 && !colors {
            number(&mut d, 0);
            break;
        }
        number(&mut d, 3);
        let value = |k| if part == 2 { 1.0 } else { (part * 10 + k) as f32 };
        (0..9).for_each(|k| d.extend(value(k).to_le_bytes()));
    }
    [0, 0, 0, extras.len(), 0].iter().for_each(|&v| number(&mut d, v));
    for name in extras {
        number(&mut d, name.len());
        d.extend(name.as_bytes());
        d.extend([0; 8]);
        number(&mut d, 12);
        d.extend([0; 12 + 12]);
    }
    [1, 0, 0, 0, 0, 0, 1, 2].iter().for_each(|&v| number(&mut d, v));
    d.extend([0; 54]);
    d
}

/// Turns a quarter about z and shifts by 5.
pub const TURN: &str = "<rot00>0</rot00><rot01>-1</rot01><rot02>0</rot02><rot10>1</rot10><rot11>0</rot11><rot12>0</rot12>\
                        <rot20>0</rot20><rot21>0</rot21><rot22>1</rot22><tran00>5</tran00><tran01>0</tran01><tran02>0</tran02>";
pub const STAY: &str = "<rot00>1</rot00><rot01>0</rot01><rot02>0</rot02><rot10>0</rot10><rot11>1</rot11><rot12>0</rot12>\
                        <rot20>0</rot20><rot21>0</rot21><rot22>1</rot22><tran00>0</tran00><tran01>0</tran01><tran02>0</tran02>";

pub fn group(scans: &[(&str, &str)]) -> String {
    let scans: String = scans.iter().map(|(name, rt)| format!("<project><path>{name}</path><rt>{rt}</rt></project>")).collect();
    format!("<solution><projects>{scans}</projects></solution>")
}
