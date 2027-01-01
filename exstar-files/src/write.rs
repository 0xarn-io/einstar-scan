//! Writes a scan the way EXStar saves one that was just taken: every frame with its place,
//! the coarse cloud, the calibration and the settings. EXStar's own finished mesh
//! (`.data_tb`) is left out on purpose: it ends in 11 bytes that nothing here explains, and
//! EXStar makes that file itself from the frames. Real scans lie there without it too.
//!
//! The fixed numbers are the same in all 98 scans this was worked out from, taken with two
//! versions of EXStar over two years.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::{is_part_of_scan, Calibration, Camera, Cloud, Frame, Pose, FIRST_FRAME, HEIGHT, PIXELS, WIDTH};

/// Where the checksum of a block stands, and where what it covers begins.
const CHECKSUM: usize = 0x10;
const COVERED: usize = 0x20;
/// Kind of block, and two numbers that go with it.
const HEAD: (u8, u64, u64) = (1, 0x7c7d_523e, 0x51bc);
const FRAME: (u8, u64, u64) = (4, 0xb17b_f515, 0x59bc);
/// Colour pictures.
const PICTURE: [u32; 2] = [1280, 1024];

/// Text EXStar keeps, that is nobody's in particular.
const SOFTWARE: &str = "1.2.2.1";
const FIRMWARE: &str = "EinScan10_01_SC130_FX3_V2.10_FPGA_V3.7_EN";

trait Put {
    fn u32(&mut self, v: u32);
    fn u64(&mut self, v: u64);
    fn f32s(&mut self, v: &[f32]);
    fn f64s(&mut self, v: &[f64]);
}

impl Put for Vec<u8> {
    fn u32(&mut self, v: u32) {
        self.extend(v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.extend(v.to_le_bytes());
    }
    fn f32s(&mut self, v: &[f32]) {
        v.iter().for_each(|v| self.extend(v.to_le_bytes()));
    }
    fn f64s(&mut self, v: &[f64]) {
        v.iter().for_each(|v| self.extend(v.to_le_bytes()));
    }
}

/// A block from its sections. `before` stands between the list of sections and the first one.
fn block((kind, a, b): (u8, u64, u64), before: &[u8], sections: &[Vec<u8>]) -> Vec<u8> {
    let start = COVERED + 9 + 8 * sections.len() + before.len();
    let mut out = Vec::with_capacity(start + sections.iter().map(Vec::len).sum::<usize>());
    out.extend(b"BLOCK");
    out.extend([kind, 0, 0]);
    out.u64((start + sections.iter().map(Vec::len).sum::<usize>()) as u64);
    // The checksum, once the rest is there.
    out.u64(0);
    out.u64(a);
    out.u64(b);
    out.push(0);
    let mut at = start;
    for section in sections {
        out.u64((at - crate::SECTIONS_FROM) as u64);
        at += section.len();
    }
    out.extend(before);
    sections.iter().for_each(|s| out.extend(s));
    let sum = crc32fast::hash(&out[COVERED..]);
    out[CHECKSUM..CHECKSUM + 4].copy_from_slice(&sum.to_le_bytes());
    out
}

/// A section that is not there. Each ends in a fixed number.
fn absent(end: u64) -> Vec<u8> {
    let mut out = vec![0; 4];
    out.u64(end);
    out
}

/// One frame as EXStar stores it. Whether `stickers` were looked for is a property of the
/// whole scan. `frame.id` counts from 1.
pub fn frame(frame: &Frame, stickers: bool) -> Vec<u8> {
    assert!(frame.depth.len() == PIXELS && frame.mask.len() == PIXELS, "depth images have one size");
    let markers = if stickers {
        let mut out = Vec::new();
        out.u32(1);
        out.u64(frame.markers.len() as u64);
        for m in &frame.markers {
            out.f64s(&m.at);
            out.f64s(&m.normal);
            out.f64s(&[1.0, m.size[0], m.size[1]]);
            out.extend(m.id.to_le_bytes());
            out.extend((-1i32).to_le_bytes());
            out.extend([0; 6]);
            m.pixels.iter().for_each(|p| out.f64s(p));
        }
        out.u64(0x38);
        out
    } else {
        absent(0x38)
    };

    let mut place = Vec::new();
    place.u32(1);
    // For row vectors, so the rotation goes in column by column.
    (0..3).for_each(|j| (0..3).for_each(|i| place.f64s(&[frame.pose.r[i][j]])));
    place.f64s(&frame.pose.t);
    place.u64(0x48);

    let picture = frame.jpeg.as_ref().map_or_else(|| absent(0x58), |jpeg| {
        let mut out = Vec::with_capacity(jpeg.len() + 78);
        [1, PICTURE[0], PICTURE[1], 3].iter().for_each(|&v| out.u32(v));
        out.push(b'1');
        out.u32(jpeg.len() as u32 + 49);
        out.u32(3);
        out.extend(b"1.1");
        out.u32(jpeg.len() as u32);
        out.extend(jpeg);
        [1, 0, 2].iter().for_each(|&v| out.u32(v));
        out.extend(b"NA");
        [0, PICTURE[0], PICTURE[1], 1].iter().for_each(|&v| out.u32(v));
        // The quality it was packed with.
        out.f64s(&[95.0]);
        out.u64(0x58);
        out
    });

    let mut number = Vec::new();
    number.u32(1);
    number.u32(frame.id);
    number.u64(0x80);

    let mut images = Vec::with_capacity(68 + PIXELS * 5);
    [1, WIDTH as u32, HEIGHT as u32].iter().for_each(|&v| images.u32(v));
    let l = &frame.lens;
    images.f64s(&[l.fx, l.fy, l.cx, l.cy]);
    images.u64(PIXELS as u64);
    images.f32s(&frame.depth);
    // Another list, which is always empty. EXStar crashes when anything else stands here.
    images.u64(0);
    images.u64(PIXELS as u64);
    images.extend(&frame.mask);

    let mut before = Vec::new();
    before.u64(8);
    before.u32(0);
    before.u64(0x18);
    block(FRAME, &before, &[absent(0x28), markers, place, picture, absent(0x68), absent(0x70), number, absent(0x90), absent(0xa0), images])
}

/// What stands at the very start of the frames file. `created` as in `2026-12-31 18:00:00`.
pub fn head(created: &str, frames: u64) -> Vec<u8> {
    // Every section is zeros up to one or two numbers at its end.
    let section = |size: usize, numbers: &[u64]| {
        let mut out = vec![0; size - 8 * numbers.len()];
        numbers.iter().for_each(|&v| out.u64(v));
        out
    };
    let mut before = Vec::new();
    before.u64(8);
    before.u64(created.len() as u64);
    before.extend(created.as_bytes());
    before.u64(0x28);
    block(
        HEAD,
        &before,
        &[
            section(16, &[0x48]),
            section(16, &[0x68]),
            section(16, &[0x88]),
            section(16, &[frames, 0x90]),
            section(328, &[0x1d0]),
            section(200, &[0x290]),
            section(16, &[0x2a8]),
            section(16, &[0x2c0]),
            section(8, &[]),
        ],
    )
}

/// The coarse point cloud.
pub fn cloud(cloud: &Cloud) -> Vec<u8> {
    let n = cloud.points.len() as u32;
    let mut out = Vec::with_capacity(37 + 40 * cloud.points.len());
    [cloud.frames, n, 0].iter().for_each(|&v| out.u32(v));
    out.f32s(&[cloud.points.iter().fold(0.0, |m, p| p.weight.max(m))]);
    out.u32(n);
    cloud.points.iter().for_each(|p| out.f32s(&[p.weight]));
    out.u32(u32::MAX);
    out.push(0);
    for list in [|p: &crate::Point| p.at, |p: &crate::Point| p.normal, |p: &crate::Point| p.color] {
        out.u32(n);
        cloud.points.iter().for_each(|p| out.f32s(&list(p)));
    }
    out
}

/// What goes at the end of the calibration: the two infrared views as they were compared.
#[derive(Clone, Copy, Debug)]
pub struct Views {
    /// Between the two cameras, in mm.
    pub baseline: f64,
    /// How much further right the middle of the right view is, in full-size pixels.
    pub apart: f64,
    /// Pixels with a depth in all frames together.
    pub known: u64,
}

pub fn calibration(c: &Calibration, views: &Views) -> Vec<u8> {
    let mut out = Vec::with_capacity(692);
    let l = &c.lens;
    out.f64s(&[l.cx, l.cy, l.fx, l.fy]);
    let camera = |out: &mut Vec<u8>, c: &Camera| {
        out.f64s(&c.lens);
        out.f64s(&c.distortion);
        // Small in real scans (below 0.001) and another one after every calibration. Not known.
        out.f64s(&[0.0]);
        c.place.r.iter().for_each(|row| out.f64s(row));
        out.f64s(&c.place.t);
    };
    camera(&mut out, &c.color);
    let place = c.color_place.unwrap_or_default();
    (0..3).for_each(|j| (0..3).for_each(|i| out.f64s(&[place.r[i][j]])));
    out.f64s(&place.t);
    camera(&mut out, &c.left);
    camera(&mut out, &c.right);
    out.f32s(&[l.fx as f32, views.baseline as f32, views.apart as f32]);
    out.u32(u32::try_from(views.known).unwrap_or(u32::MAX));
    [0, WIDTH as u32, HEIGHT as u32, 320, 256].iter().for_each(|&v| out.u32(v));
    out
}

/// What a scan is called and how it was taken.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Local time, as in `2026-12-31 18:00:00`.
    pub created: String,
    /// Between the points of the finished model, in mm.
    pub spacing: f64,
    /// Whether there are colour pictures.
    pub color: bool,
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The settings of the scan. `folder` ends in a slash.
fn project(s: &Settings, name: &str, folder: &str, frames: usize, points: usize) -> String {
    let day: String = s.created.chars().take(10).filter(char::is_ascii_digit).collect();
    let bit = |on: bool| u8::from(on).to_string();
    let rows = [
        ("NAME", format!("{name}.ir_E10_prj")),
        ("SCANNER", "Einstar".into()),
        ("DEVICESERIES", "4".into()),
        ("DEVICESUBTYPE", "2".into()),
        // In real scans a code made from the scanner's serial number. Left empty: it is not
        // ours to make up, and not to be copied from another scan either.
        ("SERIALCODE", String::new()),
        ("SOFTWARE", SOFTWARE.into()),
        ("FIRMWARE", FIRMWARE.into()),
        // Nothing tells when the scanner was calibrated. In most real scans it is the same day.
        ("CALIBTIME", day),
        ("FRAMES", frames.to_string()),
        ("POINTS", points.to_string()),
        ("TRIANGLES", "0".into()),
        ("DIS", s.spacing.to_string()),
        ("TEX", s.color.to_string()),
        ("SCAN_TYPE", "2".into()),
        // Followed by shape alone; with colour as in a real scan with photos but without
        // points found in them.
        ("OBJECT_ALIGN_TYPE", if s.color { "5" } else { "1" }.into()),
        // The finished cloud has not been made yet.
        ("GENERATE_CLOUD", "0".into()),
        ("SCAN_OPTION", option(s).into()),
        ("LED_OPEN", bit(s.color)),
        ("ALLDELETEFRAMECOUNT", "0".into()),
        ("RATIO", "0".into()),
        ("PATH", escaped(folder)),
        ("PROJECT_TYPE", "0".into()),
    ];
    let rows: String = rows.iter().map(|(name, value)| format!("\t<{name}>{value}</{name}>\r\n")).collect();
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<PROJECT>\r\n{rows}</PROJECT>\r\n")
}

fn option(s: &Settings) -> &'static str {
    if s.color { "17" } else { "0" }
}

/// The group with its scans, each with its place in it. In EXStar's own groups all scans have
/// the same spacing, and all have photos or none has.
fn group(scans: &[(Settings, Pose)]) -> String {
    let s = &scans[0].0;
    let mut lines = vec![
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>".to_string(),
        "<solution>".into(),
        "\t<version>0.1</version>".into(),
        format!("\t<point_dis>{}</point_dis>", s.spacing),
        "\t<scan_mode>2</scan_mode>".into(),
        format!("\t<haveTexture>{}</haveTexture>", u8::from(s.color)),
        "\t<projects>".into(),
    ];
    for (k, (_, place)) in scans.iter().enumerate() {
        let place: String = (0..9)
            .map(|k| (format!("rot{}{}", k / 3, k % 3), place.r[k / 3][k % 3]))
            .chain((0..3).map(|k| (format!("tran0{k}"), place.t[k])))
            .map(|(name, value)| format!("\t\t\t\t<{name}>{value}</{name}>\r\n"))
            .collect();
        lines.extend([
            "\t\t<project>".into(),
            format!("\t\t\t<path>{}.ir_E10_prj</path>", scan(k)),
            "\t\t\t<rt>".into(),
            format!("{place}\t\t\t</rt>"),
            "\t\t\t<groupId>0</groupId>".into(),
            "\t\t\t<dirty>0</dirty>".into(),
            "\t\t</project>".into(),
        ]);
    }
    lines.extend(["\t</projects>".into(), format!("\t<scan_option>{}</scan_option>", option(s)), "</solution>".into()]);
    lines.iter().map(|l| format!("{l}\r\n")).collect()
}

/// The name EXStar gives the scans of a group: Project1, Project1_1, Project1_2, ...
fn scan(k: usize) -> String {
    if k == 0 { "Project1".into() } else { format!("Project1_{k}") }
}

/// Refuses a folder that holds a scan or lies inside one that does.
pub fn away_from_scans(folder: &Path) -> Result<(), String> {
    let full = std::path::absolute(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    for place in full.ancestors() {
        // Folders that do not exist yet hold nothing, and some system folders cannot be listed.
        let Ok(entries) = std::fs::read_dir(place) else { continue };
        if entries.flatten().any(|e| is_part_of_scan(&e.path())) {
            return Err(format!("An EXStar scan is in {}. Choose another folder", place.display()));
        }
    }
    Ok(())
}

/// A group being written, scan by scan and frame by frame, into a folder of its own. Unless it
/// is finished, the folder is taken away again.
pub struct Writer {
    folder: PathBuf,
    /// Each with its place in the group. The last one is being written.
    scans: Vec<(Settings, Pose)>,
    file: Option<BufWriter<File>>,
    frames: usize,
    /// The files made so far. Empty once all is done.
    made: Vec<PathBuf>,
}

impl Writer {
    /// Begins the first scan, which is not moved. The folder must not be there yet; the group
    /// is called like it.
    pub fn create(folder: &Path, settings: Settings) -> Result<Self, String> {
        let folder = std::path::absolute(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        away_from_scans(&folder)?;
        if folder.file_name().is_none() {
            return Err(format!("{}: not a folder name", folder.display()));
        }
        dated(&settings)?;
        if let Some(parent) = folder.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        // Fails when there is one.
        std::fs::create_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let mut writer = Writer { folder, scans: Vec::new(), file: None, frames: 0, made: Vec::new() };
        writer.begin(settings, Pose::default())?;
        Ok(writer)
    }

    /// Begins another scan, once the one before is ended. `place` leads from its space to the
    /// first one's.
    pub fn begin(&mut self, settings: Settings, place: Pose) -> Result<(), String> {
        assert!(self.file.is_none(), "one at a time");
        dated(&settings)?;
        self.scans.push((settings, place));
        self.frames = 0;
        let path = self.path("data_base");
        let start = File::create_new(&path).and_then(|mut f| {
            // The start is filled in at the end.
            f.set_len(FIRST_FRAME)?;
            f.seek(SeekFrom::Start(FIRST_FRAME))?;
            Ok(f)
        });
        // Also one that could not be made whole is taken away again, but none that was there.
        if start.as_ref().err().is_none_or(|e| e.kind() != std::io::ErrorKind::AlreadyExists) {
            self.made.push(path.clone());
        }
        self.file = Some(BufWriter::new(start.map_err(|e| format!("{}: {e}", path.display()))?));
        Ok(())
    }

    fn path(&self, ending: &str) -> PathBuf {
        self.folder.join(format!("{}.{ending}", scan(self.scans.len() - 1)))
    }

    /// Adds what `frame` made.
    pub fn add(&mut self, block: &[u8]) -> Result<(), String> {
        let file = self.file.as_mut().expect("only taken at the end");
        file.write_all(block).map_err(|e| format!("{}: {e}", self.path("data_base").display()))?;
        self.frames += 1;
        Ok(())
    }

    /// Ends the scan that was begun last.
    pub fn end(&mut self, points: &Cloud, cameras: &Calibration, views: &Views) -> Result<(), String> {
        let path = self.path("data_base");
        let mut file = self.file.take().expect("only taken here");
        let start = head(&self.settings().created, self.frames as u64);
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.write_all(&start))
            .and_then(|()| file.flush())
            .and_then(|()| file.get_ref().sync_all())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        drop(file);

        let folder = format!("{}/", self.folder.to_string_lossy().replace('\\', "/").trim_end_matches('/'));
        let parts = [
            (self.path("data_fusion"), cloud(points)),
            (self.path("data_cm"), calibration(cameras, views)),
            (self.path("ir_E10_prj"), project(self.settings(), &scan(self.scans.len() - 1), &folder, self.frames, points.points.len()).into_bytes()),
        ];
        parts.into_iter().try_for_each(|(path, data)| self.put(path, &data))
    }

    fn put(&mut self, path: PathBuf, data: &[u8]) -> Result<(), String> {
        let mut file = File::create_new(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.made.push(path.clone());
        file.write_all(data).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn settings(&self) -> &Settings {
        &self.scans.last().expect("there is always one").0
    }

    /// Writes the group, once its last scan is ended. Returns its file, the one to open.
    pub fn close(mut self) -> Result<PathBuf, String> {
        assert!(self.file.is_none(), "the last scan is not ended");
        let name = self.folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let path = self.folder.join(format!("{name}.sln_E10_ir"));
        self.put(path.clone(), group(&self.scans).as_bytes())?;
        self.made.clear();
        Ok(path)
    }

    /// Ends the only scan and writes the group.
    pub fn finish(mut self, points: &Cloud, cameras: &Calibration, views: &Views) -> Result<PathBuf, String> {
        self.end(points, cameras, views)?;
        self.close()
    }
}

fn dated(settings: &Settings) -> Result<(), String> {
    if settings.created.len() != 19 || !settings.created.is_ascii() {
        return Err(format!("{}: not a time", settings.created));
    }
    Ok(())
}

impl Drop for Writer {
    fn drop(&mut self) {
        if !self.made.is_empty() {
            self.file = None;
            for path in &self.made {
                _ = std::fs::remove_file(path);
            }
            // Stays if something else was put there meanwhile.
            _ = std::fs::remove_dir(&self.folder);
        }
    }
}
