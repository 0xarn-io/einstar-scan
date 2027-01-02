//! Probe for the SHINING 3D Einstar scanner.
//!
//!   einstar-probe            list Shining3D devices (VID 0x3267) with descriptors
//!   einstar-probe --all      list every USB device (to find a scanner with another VID)
//!   einstar-probe --query    also claim interface 0, handshake and run status queries
//!   einstar-probe --capture DIR [--frames N] [--ir-exposure US]
//!                            switch lights and trigger on, save N frames per camera
//!                            (default 3) as PNG, switch everything off again.
//!                            The infrared exposure is found automatically unless given
//!   einstar-probe --dump-calibration FILE
//!                            save the scanner's calibration data and show it decoded
//!   einstar-probe --depth DIR --calibration PATH
//!                            offline: depth maps from the infrared pairs in DIR, using
//!                            a dumped file or a folder with EXStar's *CCF.txt files.
//!                            Camera shift since calibration is estimated from the images
//!                            and undone, unless --raw-calibration is given
//!   einstar-probe --join DIR --calibration PATH [--spacing MM] [--points] [--asc]
//!                            offline: joins the frames in DIR, taken while the scanner
//!                            moved, into one model and saves it as DIR/model.ply.
//!                            Needs a graphics card. Spacing is the detail kept, 1 mm
//!                            unless given; what does not fit makes it coarser.
//!                            --points saves a point cloud instead of a surface; --asc also
//!                            saves the points as plain text, DIR/model.asc
//!   einstar-probe --refine SCAN [--spacing MM] [--points] [--asc]
//!                            offline: finds better places for all frames of a scan that
//!                            --live saved, and saves the new model as SCAN/model.ply.
//!                            Spacing is the scan's own unless given
//!   einstar-probe --track SCAN [--spacing MM] [--blind FROM-TO] [--places JSON --drift MM]
//!                            offline: follows the frames of a saved scan again, one after
//!                            the other, and prints where each was placed or why not.
//!                            Changes nothing
//!   einstar-probe --exstar PROJECT [--whole] [--scans DIR]
//!                            offline: makes a scan of a project of EXStar, given its file
//!                            (.sln_E10_ir) or folder, in a new folder in DIR. What was cut
//!                            away in EXStar stays out unless --whole is given
//!   einstar-probe --to-exstar SCAN --calibration PATH --out FOLDER
//!                            offline: saves a scan as a project of EXStar in a new folder.
//!                            Needs the calibration of the scanner, and a graphics card
//!   einstar-probe --export SCAN --out FILE [--photos]
//!                            offline: saves the model of a scan as a new file; its ending,
//!                            .ply .stl .obj .asc .glb or .3mf, tells the kind. --photos puts
//!                            the scan's colour photos on the surface of a GLB or OBJ.
//!                            Changes nothing in the scan. Needs a graphics card
//!   einstar-probe --compare SCAN REFERENCE [--unit mm|cm|m|inch] [--within MM] [--out FILE.pdf]
//!                            offline: lays a model of how the thing should be (.stl .obj
//!                            .ply or .3mf) on a scan by its shape and measures how far the
//!                            scan is from it. --out saves a page with the numbers and two
//!                            views. 0.2 mm is right unless --within is given. Changes
//!                            nothing in the scan. Needs a graphics card
//!   einstar-probe --match SCAN OTHER
//!                            Offline: where one saved scan lies in another one of the same
//!                            object, by the numbered tags that both saw
//!   einstar-probe --both SCAN OTHER [--scans DIR]
//!                            offline: makes one scan of two of the same object, such as
//!                            before and after turning it over, in a new folder in DIR.
//!                            Finds by itself how they fit, and says so when it is not sure
//!   einstar-probe --tag-sheet FILE [--tag-size MM] [--first-tag N]
//!                            Offline: draws a sheet of numbered tags to print, as .pdf or
//!                            .svg by the file's name. The black squares are 20 mm wide
//!                            unless given; numbers count up from 0 or from N
//!   einstar-probe --check-depth DIR --calibration PATH
//!                            how good the depth is, from captured pairs of anything flat
//!   einstar-probe --missing-depth DIR --out FOLDER [--calibration PATH] [--of-scan SCAN]
//!                            offline: where the infrared pairs in DIR give no depth, and why.
//!                            Draws a picture of up to 12 of them, or of the one pair whose
//!                            picture is given instead of DIR. Pairs that were kept during a
//!                            scan need no calibration; with their SCAN it also tells how
//!                            steeply the surface was seen that other frames have found there
//!   einstar-probe --check-calibration DIR --calibration PATH
//!                            offline: says from the infrared pairs in DIR how good the
//!                            calibration is, and gives a better one if it can
//!   einstar-probe --live [--calibration PATH] [--scans DIR] [--port N] [--replay DIR]
//!                            serve a page at http://127.0.0.1:8317 showing the cameras
//!                            and depth as they come in, and the model that is scanned.
//!                            Lights are on only between Start and Stop, on that page or
//!                            with the scanner's own buttons, while the page is open
//!                            or an agent is at work.
//!                            The calibration is read from the scanner unless given.
//!                            Every scan is saved in a folder of its own in DIR, `scans`
//!                            unless given; without a scanner those can still be opened.
//!                            --replay plays a capture instead of using the scanner, and
//!                            needs --calibration. A folder with a stream.json is a
//!                            recording of another depth camera, and needs none; see
//!                            src/stream.rs for what is in it
//!   einstar-probe --app      the same in a window of its own, with the same options
//!   einstar-probe [--app] FILE.escan
//!                            opens a project that was saved as one file, in the window that
//!                            is open already if there is one. Without --scans the scans are
//!                            kept beside the program then
//!   einstar-probe --file-type on|off [--scans DIR]
//!                            has Windows open such files with this program, for the current
//!                            user, or takes that back. The window does it by itself when it
//!                            starts, unless it is switched off in Preferences, Files
//!   einstar-probe --call COMMAND [--with NAME=VALUE]... [--confirm] [--out FILE.png]
//!                            run one command in the live view that is running, and print
//!                            the answer as JSON. --with also takes JSON, or - to read it.
//!                            --confirm is needed for what switches lights on or replaces
//!                            something. --out saves a picture the command gives
//!   einstar-probe --shell    the same for many: one JSON request per line in, one JSON
//!                            answer per line out
//!   einstar-probe --commands list all commands with their parameters as JSON
//!   einstar-probe --mcp      let an AI agent use the live view that is running, with the
//!                            Model Context Protocol on standard input and output
//!                            --call, --shell and --mcp look for the live view on --port.
//!                            With --headless they run one of their own instead, for saved
//!                            scans or --replay. The scanner itself needs --live, which
//!                            goes on and turns the lights off when an agent is killed
//!   einstar-probe --json     print one JSON document instead of text
//!   einstar-probe --version  print which version this is
//!
//! Without --capture or --live only the getters in `QUERIES` are sent. Those two change
//! volatile settings only. Flash can only be read, never written, and
//! reboot is not implemented.
//!
//! Protocol constants follow the public notes in hardparking/libeinstar
//! (docs/PROTOCOL.md, BSD-3-Clause).

// The state the page and agents read has grown past what the json! macro takes by default.
#![recursion_limit = "256"]

use std::path::PathBuf;
use std::time::Duration;

use nusb::transfer::{Bulk, Interrupt};
use nusb::{DeviceInfo, Interface, MaybeFuture};
use serde_json::{json, Value};

use wire::{Usb, Wire};

mod alike;
mod align;
mod app;
mod bake;
mod board;
mod bin;
mod both;
mod brush;
mod cad;
mod calibrate;
mod calibration;
mod chat;
mod check;
mod capture;
mod client;
mod coach;
mod closed;
mod commands;
mod compare;
mod cover;
mod crop;
#[cfg(test)]
mod demo;
mod datums;
mod depth;
mod depth_check;
mod designed;
mod dfm;
mod device;
mod dims;
mod edit;
mod even;
mod export;
mod exstar;
mod fewer;
mod filetype;
mod fill;
mod finer;
mod finish;
mod flat;
mod frames;
mod front;
mod gpu;
mod joiner;
mod landmarks;
mod guide;
mod history;
mod hollow;
mod infrared;
mod inspect;
mod live;
mod log;
mod make;
mod markers;
mod marks;
mod mcp;
mod mend;
mod mend_all;
mod mesh;
mod missing;
mod net;
mod outside_device;
mod packed;
mod pairs;
mod parts;
mod photos;
mod others;
mod outside;
mod picture;
mod pieces;
mod placing;
mod plane;
mod planes;
mod problems;
mod project;
mod rays;
mod refine;
mod report;
mod reference;
mod rest;
mod rework;
mod room;
mod said;
mod same;
mod scan;
mod section;
mod select;
mod sharpen;
mod slim;
mod smooth;
mod server;
mod settle;
mod shape;
mod shapes;
mod sheet;
mod solid;
mod solidcraft;
mod solve;
mod steep;
mod stickers;
mod stray;
mod stream;
mod tags;
mod texture;
mod thin;
mod tidy;
mod thing;
mod tight;
mod track;
mod upright;
mod volume;
mod whole;
mod wire;

/// The job of a headless run did not go well.
static HEADLESS_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const VENDOR_ID: u16 = 0x3267;
const EP_COMMAND_OUT: u8 = 0x01;
const EP_COMMAND_IN: u8 = 0x81;
const TIMEOUT: Duration = Duration::from_millis(1000);
const RETRIES: usize = 3;

const GROUP_SYSTEM: u8 = 0x00;
const GROUP_CAMERA: u8 = 0x10;

#[derive(Clone, Copy)]
enum Decode {
    Text,
    /// First N value bytes; some replies overstate their length and carry stale bytes.
    Hex(usize),
    Uint,
}

struct Query {
    name: &'static str,
    group: u8,
    opcode: u8,
    /// Transfer length the vendor software uses for this command.
    wire: usize,
    /// Sent once per camera, with the camera mask as a one-byte selector.
    per_camera: bool,
    decode: Decode,
}

const fn q(name: &'static str, group: u8, opcode: u8, wire: usize, per_camera: bool, decode: Decode) -> Query {
    Query { name, group, opcode, wire, per_camera, decode }
}

/// Every command `--query` sends. All are getters.
const QUERIES: &[Query] = &[
    q("product_name", GROUP_SYSTEM, 0x01, 100, false, Decode::Text),
    q("serial", GROUP_SYSTEM, 0x04, 64, false, Decode::Hex(8)),
    q("firmware_version", GROUP_SYSTEM, 0x05, 64, false, Decode::Text),
    q("status", GROUP_SYSTEM, 0x07, 50, false, Decode::Hex(7)),
    q("sensor_count", GROUP_CAMERA, 0x51, 16, false, Decode::Uint),
    q("trigger_counts", GROUP_CAMERA, 0x40, 10, false, Decode::Uint),
    q("trigger_period", GROUP_CAMERA, 0x48, 50, false, Decode::Uint),
    q("temperature_raw", GROUP_CAMERA, 0x50, 16, false, Decode::Uint),
    q("laser_brightness", GROUP_CAMERA, 0x67, 50, false, Decode::Uint),
    q("max_width", GROUP_CAMERA, 0x16, 16, true, Decode::Uint),
    q("max_height", GROUP_CAMERA, 0x17, 16, true, Decode::Uint),
    q("exposure", GROUP_CAMERA, 0x22, 16, true, Decode::Uint),
    q("gain", GROUP_CAMERA, 0x26, 16, true, Decode::Uint),
    q("pixel_bits", GROUP_CAMERA, 0x2e, 16, true, Decode::Uint),
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

fn describe(di: &DeviceInfo) -> Value {
    let mut v = json!({
        "vendor_id": format!("{:04x}", di.vendor_id()),
        "product_id": format!("{:04x}", di.product_id()),
        "manufacturer": di.manufacturer_string(),
        "product": di.product_string(),
        "serial_number": di.serial_number(),
        "bus": di.bus_id(),
        "address": di.device_address(),
        "speed": di.speed().map(|s| format!("{s:?}")),
        "usb_version": format!("{:04x}", di.usb_version()),
        "device_version": format!("{:04x}", di.device_version()),
    });
    #[cfg(windows)]
    {
        v["driver"] = json!(di.driver());
    }
    match di.open().wait() {
        Ok(dev) => {
            let configs: Vec<Value> = dev
                .configurations()
                .map(|c| {
                    let interfaces: Vec<Value> = c
                        .interface_alt_settings()
                        .map(|i| {
                            let endpoints: Vec<Value> = i
                                .endpoints()
                                .map(|e| {
                                    json!({
                                        "address": format!("{:02x}", e.address()),
                                        "direction": format!("{:?}", e.direction()),
                                        "type": format!("{:?}", e.transfer_type()),
                                        "max_packet_size": e.max_packet_size(),
                                        "interval": e.interval(),
                                    })
                                })
                                .collect();
                            json!({
                                "number": i.interface_number(),
                                "alt_setting": i.alternate_setting(),
                                "class": format!("{:02x}", i.class()),
                                "subclass": format!("{:02x}", i.subclass()),
                                "protocol": format!("{:02x}", i.protocol()),
                                "endpoints": endpoints,
                            })
                        })
                        .collect();
                    json!({
                        "value": c.configuration_value(),
                        "max_power": c.max_power(),
                        "interfaces": interfaces,
                    })
                })
                .collect();
            v["configurations"] = json!(configs);
        }
        Err(e) => v["open_error"] = json!(e.to_string()),
    }
    v
}

struct Link<T: Wire> {
    wire: T,
    next_id: u8,
}

impl<T: Wire> Link<T> {
    fn over(wire: T) -> Self {
        Link { wire, next_id: 0 }
    }

    fn take_id(&mut self) -> u8 {
        let id = self.next_id;
        self.next_id = (id + 1) % 0xFE;
        id
    }

    fn send(&mut self, data: Vec<u8>, timeout: Duration) -> Result<(), String> {
        self.wire.send(data, timeout)
    }

    fn receive(&mut self, timeout: Duration) -> Result<Vec<u8>, String> {
        self.wire.receive(timeout)
    }

    /// Discards stale replies, then exchanges the 0xFF handshake.
    fn handshake(&mut self) -> Result<Vec<u8>, String> {
        for _ in 0..5 {
            if self.receive(Duration::from_millis(10)).is_err() {
                break;
            }
        }
        self.wire.clear_in();
        let mut hello = vec![0u8; 100];
        hello[0] = 0xFF;
        self.send(hello, TIMEOUT)?;
        self.receive(TIMEOUT)
    }

    /// Waits for the reply to request `id`. Replies to earlier requests that timed out
    /// are skipped: answering them with a resend would leave every later reply behind.
    fn reply_to(&mut self, id: u8, timeout: Duration) -> Result<Vec<u8>, String> {
        for _ in 0..16 {
            let reply = self.receive(timeout)?;
            if reply.first() == Some(&id) {
                return Ok(reply);
            }
        }
        Err("only replies to earlier requests".into())
    }

    /// Sends one query and returns the raw reply once it echoes the request.
    fn transact(&mut self, query: &Query, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut last = String::from("no attempt made");
        for _ in 0..RETRIES {
            match self.attempt(query, payload, TIMEOUT) {
                Ok(reply) => return Ok(reply),
                Err(e) => last = e,
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(last)
    }

    /// One try of `transact`, for what may fail but must not take long.
    fn attempt(&mut self, query: &Query, payload: &[u8], timeout: Duration) -> Result<Vec<u8>, String> {
        let id = self.take_id();
        let mut packet = vec![0u8; query.wire.max(8 + payload.len())];
        packet[0] = id;
        packet[2] = query.group;
        packet[3] = query.opcode;
        packet[7] = payload.len() as u8;
        packet[8..8 + payload.len()].copy_from_slice(payload);

        let result = self.send(packet, timeout).and_then(|()| self.reply_to(id, timeout)).and_then(|reply| {
            if reply.len() < 5 {
                Err(format!("reply too short: {}", hex(&reply)))
            } else if reply[2] != query.group || reply[3] != query.opcode {
                Err(format!("reply does not echo the request: {}", hex(&reply)))
            } else if reply[4] != 0 {
                Err(format!("device status {:#04x}: {}", reply[4], hex(&reply)))
            } else {
                Ok(reply)
            }
        });
        if result.is_err() {
            self.wire.clear_out();
            self.wire.clear_in();
        }
        result
    }

    fn run(&mut self, query: &Query, camera: Option<u8>) -> Value {
        let payload: Vec<u8> = camera.map(|c| vec![1u8 << c]).unwrap_or_default();
        let mut v = json!({
            "name": query.name,
            "group": format!("{:02x}", query.group),
            "opcode": format!("{:02x}", query.opcode),
        });
        if let Some(c) = camera {
            v["camera"] = json!(c);
        }
        match self.transact(query, &payload) {
            Ok(reply) => {
                // Reply: byte 8 = value length, value from byte 9 (big-endian).
                let len = reply.get(8).copied().unwrap_or(0) as usize;
                let value = reply.get(9..).map(|r| &r[..len.min(r.len())]).unwrap_or(&[]);
                v["value"] = match query.decode {
                    Decode::Text => {
                        let end = value.iter().position(|&b| b == 0).unwrap_or(value.len());
                        json!(String::from_utf8_lossy(&value[..end]))
                    }
                    Decode::Hex(n) => json!(hex(&value[..n.min(value.len())])),
                    Decode::Uint if (1..=4).contains(&value.len()) => {
                        json!(value.iter().fold(0u32, |n, &b| n << 8 | b as u32))
                    }
                    Decode::Uint => json!(hex(value)),
                };
                v["raw"] = json!(hex(&reply));
            }
            Err(e) => v["error"] = json!(e),
        }
        v
    }

    /// Tells this scanner from others.
    fn serial(&mut self) -> Option<String> {
        let query = QUERIES.iter().find(|q| q.name == "serial")?;
        self.run(query, None)["value"].as_str().map(String::from)
    }

    fn session(&mut self, iface: &Interface, opts: &Options) -> Value {
        let mut v = match self.handshake() {
            Ok(reply) => {
                let marker = reply.get(9..17).map(|m| String::from_utf8_lossy(m).into_owned());
                json!({ "handshake": { "marker": marker, "raw": hex(&reply) } })
            }
            Err(e) => return json!({ "handshake": { "error": e } }),
        };
        if opts.query {
            let mut results = Vec::new();
            for query in QUERIES {
                if query.per_camera {
                    for camera in 0..3 {
                        results.push(self.run(query, Some(camera)));
                    }
                } else {
                    results.push(self.run(query, None));
                }
            }
            v["queries"] = json!(results);
        }
        if let Some(file) = &opts.dump_calibration {
            v["calibration"] = calibration::read_blob(self, iface)
                .and_then(|blob| {
                    std::fs::write(file, &blob).map_err(|e| format!("{}: {e}", file.display()))?;
                    calibration::parse(&blob).map(|c| calibration::summary(&c))
                })
                .unwrap_or_else(|e| json!({ "error": e }));
        }
        if let Some(dir) = &opts.capture {
            v["capture"] = capture::run(self, iface, dir, opts.frames, opts.ir_exposure).unwrap_or_else(|e| json!({ "error": e }));
        }
        if opts.live {
            v["live"] = match &opts.calibration {
                Some(path) => calibration::load(path),
                None => calibration::read_blob(self, iface).and_then(|blob| calibration::parse(&blob)),
            }
            .and_then(|calib| live::run(&mut live::Scanner::new(self, iface)?, Some(calib), opts.port, &opts.scans))
            .unwrap_or_else(|e| json!({ "error": e }));
        }
        v
    }
}

fn open_session(di: &DeviceInfo, opts: &Options) -> Value {
    let dev = match di.open().wait() {
        Ok(d) => d,
        Err(e) => return json!({ "error": format!("open: {e}") }),
    };
    let iface = match dev.claim_interface(0).wait() {
        Ok(i) => i,
        Err(e) => {
            return json!({ "error": format!(
                "claim interface 0: {e} (close EXStar; on Windows the interface must use the WinUSB driver)"
            )})
        }
    };
    // The notes say interrupt endpoints; fall back to bulk if this unit differs.
    let result = match Usb::<Interrupt>::open(&iface) {
        Ok(wire) => Ok(Link::over(wire).session(&iface, opts)),
        Err(_) => Usb::<Bulk>::open(&iface).map(|wire| Link::over(wire).session(&iface, opts)),
    };
    result.unwrap_or_else(|e| json!({ "error": e }))
}

fn print_text(report: &Value) {
    let devices = report["devices"].as_array().unwrap();
    println!("{} device(s) listed", devices.len());
    for d in devices {
        println!(
            "\n{}:{}  {} / {}  speed {}  driver {}",
            d["vendor_id"].as_str().unwrap(),
            d["product_id"].as_str().unwrap(),
            d["manufacturer"].as_str().unwrap_or("-"),
            d["product"].as_str().unwrap_or("-"),
            d["speed"].as_str().unwrap_or("-"),
            d["driver"].as_str().unwrap_or("-"),
        );
        if let Some(e) = d["open_error"].as_str() {
            println!("  descriptors unavailable: {e}");
        }
        for c in d["configurations"].as_array().into_iter().flatten() {
            for i in c["interfaces"].as_array().unwrap() {
                println!(
                    "  interface {} alt {}  class {}",
                    i["number"],
                    i["alt_setting"],
                    i["class"].as_str().unwrap()
                );
                for e in i["endpoints"].as_array().unwrap() {
                    println!(
                        "    endpoint {}  {:<3} {:<10} max packet {}",
                        e["address"].as_str().unwrap(),
                        e["direction"].as_str().unwrap(),
                        e["type"].as_str().unwrap(),
                        e["max_packet_size"]
                    );
                }
            }
        }
        let Some(session) = d.get("session") else { continue };
        if let Some(e) = session["error"].as_str() {
            println!("  query failed: {e}");
            continue;
        }
        let hs = &session["handshake"];
        match hs["error"].as_str() {
            Some(e) => println!("  handshake failed: {e}"),
            None => println!("  handshake marker {}", hs["marker"]),
        }
        for r in session["queries"].as_array().into_iter().flatten() {
            let name = match r["camera"].as_u64() {
                Some(c) => format!("{} [camera {c}]", r["name"].as_str().unwrap()),
                None => r["name"].as_str().unwrap().to_string(),
            };
            match r["error"].as_str() {
                Some(e) => println!("  {name:<26} error: {e}"),
                None => println!("  {name:<26} {}", r["value"]),
            }
        }
        for part in ["calibration", "capture", "live"] {
            if let Some(c) = session.get(part) {
                println!("  {part} {c:#}");
            }
        }
    }
}

struct Options {
    all: bool,
    query: bool,
    json: bool,
    capture: Option<PathBuf>,
    frames: usize,
    ir_exposure: Option<u32>,
    dump_calibration: Option<PathBuf>,
    depth: Option<PathBuf>,
    join: Option<PathBuf>,
    refine: Option<PathBuf>,
    track: Option<PathBuf>,
    /// What `--track` tries out.
    places: Option<PathBuf>,
    drift: Option<[f64; 6]>,
    blind: Vec<std::ops::Range<usize>>,
    exstar: Option<PathBuf>,
    whole: bool,
    to_exstar: Option<PathBuf>,
    export: Option<PathBuf>,
    compare: Option<(PathBuf, PathBuf)>,
    unit: Option<f64>,
    within: Option<f64>,
    photos: bool,
    out: Option<PathBuf>,
    same: Option<(PathBuf, PathBuf)>,
    /// Two scans to make one of.
    both: Option<(PathBuf, PathBuf)>,
    tag_sheet: Option<PathBuf>,
    tag_size: Option<f64>,
    first_tag: Option<usize>,
    check_calibration: Option<PathBuf>,
    check_depth: Option<PathBuf>,
    missing_depth: Option<PathBuf>,
    of_scan: Option<PathBuf>,
    spacing: Option<f64>,
    points: bool,
    asc: bool,
    calibration: Option<PathBuf>,
    raw_calibration: bool,
    live: bool,
    app: bool,
    /// A project saved as one file, for the window.
    file: Option<PathBuf>,
    file_type: Option<bool>,
    replay: Option<PathBuf>,
    scans: PathBuf,
    port: u16,
    /// Something for a script or an agent to do in a live view.
    job: Option<client::Job>,
    /// In one of its own.
    headless: bool,
    commands: bool,
    version: bool,
}

const USUAL_PORT: u16 = 8317;

fn parse_args() -> Result<Options, String> {
    let mut o = Options {
        all: false,
        query: false,
        json: false,
        capture: None,
        frames: 3,
        ir_exposure: None,
        dump_calibration: None,
        depth: None,
        join: None,
        refine: None,
        track: None,
        places: None,
        drift: None,
        blind: Vec::new(),
        exstar: None,
        whole: false,
        to_exstar: None,
        export: None,
        compare: None,
        unit: None,
        within: None,
        photos: false,
        out: None,
        same: None,
        both: None,
        tag_sheet: None,
        tag_size: None,
        first_tag: None,
        check_calibration: None,
        check_depth: None,
        missing_depth: None,
        of_scan: None,
        spacing: None,
        points: false,
        asc: false,
        calibration: None,
        raw_calibration: false,
        live: false,
        app: false,
        file: None,
        file_type: None,
        replay: None,
        scans: "scans".into(),
        port: USUAL_PORT,
        job: None,
        headless: false,
        commands: false,
        version: false,
    };
    let (mut with, mut confirm, mut out, mut port_given, mut scans_given) = (Vec::new(), false, None, false, false);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--all" => o.all = true,
            "--query" => o.query = true,
            "--json" => o.json = true,
            "--capture" => o.capture = Some(args.next().ok_or("--capture needs a directory")?.into()),
            "--dump-calibration" => {
                o.dump_calibration = Some(args.next().ok_or("--dump-calibration needs a file")?.into());
            }
            "--live" => o.live = true,
            "--app" => (o.live, o.app) = (true, true),
            "--raw-calibration" => o.raw_calibration = true,
            "--depth" => o.depth = Some(args.next().ok_or("--depth needs a directory")?.into()),
            "--join" => o.join = Some(args.next().ok_or("--join needs a directory")?.into()),
            "--refine" => o.refine = Some(args.next().ok_or("--refine needs the folder of a scan")?.into()),
            "--track" => o.track = Some(args.next().ok_or("--track needs the folder of a scan")?.into()),
            "--places" => o.places = Some(args.next().ok_or("--places needs the scan.json with the true places")?.into()),
            "--drift" => {
                let given = args.next().unwrap_or_default();
                let n: Option<Vec<f64>> = given.split(',').map(|v| v.parse().ok().filter(|n| (0.0..=10_000.0).contains(n))).collect();
                // mm per metre, degrees per minute, trembling in mm and degrees, which of the many ways to drift, and
                // jumps of up to so many mm.
                let mut all = [0.0, 1.0, 1.0, 0.1, 1.0, 0.0];
                let n = n.filter(|n| !n.is_empty() && n.len() <= all.len()).ok_or("--drift needs MM[,DEGREES[,MM,DEGREES[,N[,MM]]]]")?;
                all[..n.len()].copy_from_slice(&n);
                o.drift = Some(all);
            }
            "--blind" => {
                let given = args.next().unwrap_or_default();
                let range = |part: &str| { let (a, b) = part.split_once('-')?; Some(a.parse().ok()?..b.parse::<usize>().ok()? + 1) };
                o.blind = given.split(',').map(range).collect::<Option<_>>().ok_or("--blind needs frames as FROM-TO[,FROM-TO]...")?;
            }
            "--exstar" => o.exstar = Some(args.next().ok_or("--exstar needs a project of EXStar")?.into()),
            "--whole" => o.whole = true,
            "--to-exstar" => o.to_exstar = Some(args.next().ok_or("--to-exstar needs the folder of a scan")?.into()),
            "--compare" => o.compare = Some((args.next().ok_or("--compare needs the folder of a scan")?.into(), args.next().ok_or("--compare needs the file of a reference")?.into())),
            "--unit" => o.unit = Some(args.next().and_then(|u| reference::UNITS.iter().find(|n| n.0 == u)).ok_or("--unit needs mm, cm, m or inch")?.1),
            "--within" => o.within = Some(args.next().and_then(|n| n.parse().ok()).filter(|n| (0.01..=10.0).contains(n)).ok_or("--within needs a number of mm from 0.01 to 10")?),
            "--export" => o.export = Some(args.next().ok_or("--export needs the folder of a scan")?.into()),
            "--photos" => o.photos = true,
            "--match" => {
                let (a, b) = args.next().zip(args.next()).ok_or("--match needs the folders of two scans")?;
                o.same = Some((a.into(), b.into()));
            }
            "--both" => {
                let (a, b) = args.next().zip(args.next()).ok_or("--both needs the folders of two scans")?;
                o.both = Some((a.into(), b.into()));
            }
            "--tag-sheet" => o.tag_sheet = Some(args.next().ok_or("--tag-sheet needs a file")?.into()),
            "--tag-size" => o.tag_size = Some(args.next().and_then(|n| n.parse().ok()).ok_or("--tag-size needs millimetres, such as 20")?),
            "--first-tag" => o.first_tag = Some(args.next().and_then(|n| n.parse().ok()).ok_or("--first-tag needs a number from 0")?),
            "--check-depth" => o.check_depth = Some(args.next().ok_or("--check-depth needs a directory")?.into()),
            "--missing-depth" => o.missing_depth = Some(args.next().ok_or("--missing-depth needs a directory, or one picture in it")?.into()),
            "--of-scan" => o.of_scan = Some(args.next().ok_or("--of-scan needs the folder of a scan")?.into()),
            "--check-calibration" => o.check_calibration = Some(args.next().ok_or("--check-calibration needs a directory")?.into()),
            "--replay" => o.replay = Some(args.next().ok_or("--replay needs a directory")?.into()),
            "--file-type" => {
                let on = args.next().and_then(|v| ["off", "on"].iter().position(|k| *k == v));
                o.file_type = Some(on.ok_or("--file-type needs on or off")? == 1);
            }
            "--scans" => {
                o.scans = args.next().ok_or("--scans needs a directory")?.into();
                scans_given = true;
            }
            "--port" => {
                let n = args.next().and_then(|n| n.parse().ok()).filter(|&n| n >= 1024);
                o.port = n.ok_or("--port needs a number from 1024 to 65535")?;
                port_given = true;
            }
            "--points" => o.points = true,
            "--asc" => o.asc = true,
            "--spacing" => {
                let n = args.next().and_then(|n| n.parse().ok()).filter(|n| (0.2..=3.0).contains(n));
                o.spacing = Some(n.ok_or("--spacing needs millimetres from 0.2 to 3")?);
            }
            "--calibration" => o.calibration = Some(args.next().ok_or("--calibration needs a file or folder")?.into()),
            "--ir-exposure" => {
                let n = args.next().and_then(|n| n.parse().ok()).filter(|n| (1..=10_000).contains(n));
                o.ir_exposure = Some(n.ok_or("--ir-exposure needs microseconds from 1 to 10000")?);
            }
            "--frames" => {
                let n = args.next().and_then(|n| n.parse().ok()).filter(|n| (1..=50).contains(n));
                o.frames = n.ok_or("--frames needs a number from 1 to 50")?;
            }
            "--mcp" => o.job = Some(client::Job::Mcp),
            "--shell" => o.job = Some(client::Job::Shell),
            "--call" => {
                let id = args.next().ok_or("--call needs a command; --commands lists them")?;
                o.job = Some(client::Job::Call { id, with: Vec::new(), confirm: false, out: None });
            }
            "--with" => with.push(args.next().ok_or("--with needs name=value or JSON")?),
            "--confirm" => confirm = true,
            "--out" => out = Some(args.next().ok_or("--out needs a file, or a new folder")?),
            "--headless" => o.headless = true,
            "--commands" => o.commands = true,
            "--version" => o.version = true,
            other if !other.starts_with('-') && einstar_app::is_one(std::path::Path::new(other)) && o.file.is_none() => {
                // Windows gives only the file when it is dropped on the program.
                (o.live, o.app) = (true, true);
                o.file = Some(std::path::absolute(other).map_err(|e| format!("{other}: {e}"))?);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if (o.file.is_some() || o.file_type.is_some()) && !scans_given {
        // Whoever opens a file is in its folder, which is no place for scans. What Windows is told holds from everywhere.
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        o.scans = exe.with_file_name("scans");
    }
    let extra = !with.is_empty() || confirm || out.is_some() && o.to_exstar.is_none() && o.export.is_none() && o.compare.is_none() && o.missing_depth.is_none();
    match &mut o.job {
        Some(client::Job::Call { with: w, confirm: c, out: f, .. }) => (*w, *c, *f) = (with, confirm, out),
        _ if extra => return Err("--with, --confirm and --out go with --call".into()),
        _ => o.out = out.map(PathBuf::from),
    }
    if o.headless && o.live {
        return Err("--headless is for saved scans. For the scanner run --live, which turns the lights off when what uses it is gone".into());
    }
    if o.headless && o.job.is_none() || !o.headless && o.job.is_some() && (o.live || o.replay.is_some()) {
        return Err("--headless goes with --mcp, --shell or --call, and those need it to go with --replay".into());
    }
    if o.headless && !port_given {
        // Beside the live view that may be running on the usual port.
        o.port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
    }
    if (o.points || o.spacing.is_some()) && o.join.is_none() && o.refine.is_none() && o.track.is_none() {
        return Err("--points and --spacing go with --join, --refine or --track".into());
    }
    if o.asc && o.join.is_none() && o.refine.is_none() {
        return Err("--asc goes with --join or --refine".into());
    }
    if (o.places.is_some() || o.drift.is_some() || !o.blind.is_empty()) && o.track.is_none() || o.places.is_some() != o.drift.is_some() {
        return Err("--places goes with --drift, and both and --blind with --track".into());
    }
    if o.points && o.track.is_some() {
        return Err("--points does not go with --track".into());
    }
    if (o.tag_size.is_some() || o.first_tag.is_some()) && o.tag_sheet.is_none() {
        return Err("--tag-size and --first-tag go with --tag-sheet".into());
    }
    if o.replay.as_ref().is_some_and(|dir| !((o.live || o.headless) && (o.calibration.is_some() || stream::Stream::is(dir)))) {
        return Err("--replay goes with --live and --calibration".into());
    }
    if o.whole && o.exstar.is_none() {
        return Err("--whole goes with --exstar".into());
    }
    if (o.unit.is_some() || o.within.is_some()) && o.compare.is_none() {
        return Err("--unit and --within go with --compare".into());
    }
    if (o.export.is_some() || o.photos) && (o.export.is_none() || o.out.is_none() || o.to_exstar.is_some()) {
        return Err("--export needs --out, and --photos goes with both".into());
    }
    if o.to_exstar.is_some() && (o.out.is_none() || o.calibration.is_none()) {
        return Err("--to-exstar needs --calibration and --out".into());
    }
    if o.missing_depth.is_some() && o.out.is_none() || o.of_scan.is_some() && o.missing_depth.is_none() {
        return Err("--missing-depth needs --out, and --of-scan goes with both".into());
    }
    let offline = o.depth.is_some() || o.join.is_some() || o.check_calibration.is_some() || o.check_depth.is_some();
    if offline && o.calibration.is_none() {
        return Err("--depth, --join, --check-depth and --check-calibration need --calibration".into());
    }
    if o.calibration.is_some() && !offline && !o.live && !o.headless && o.to_exstar.is_none() && o.missing_depth.is_none() {
        return Err("--calibration goes with --depth, --join, --check-depth, --missing-depth, --check-calibration, --to-exstar or --live".into());
    }
    Ok(o)
}

fn main() {
    let mut opts = parse_args().unwrap_or_else(|e| {
        eprintln!("{e}\nusage: einstar-probe [--all] [--query] [--capture DIR [--frames N] [--ir-exposure US]] [--dump-calibration FILE] [--json]\n       einstar-probe --depth DIR --calibration PATH [--raw-calibration]\n       einstar-probe --join DIR --calibration PATH [--spacing MM] [--points] [--asc]\n       einstar-probe --refine SCAN [--spacing MM] [--points] [--asc]\n       einstar-probe --track SCAN [--spacing MM] [--blind FROM-TO] [--places JSON --drift MM]\n       einstar-probe --exstar PROJECT [--whole] [--scans DIR]\n       einstar-probe --to-exstar SCAN --calibration PATH --out FOLDER\n       einstar-probe --export SCAN --out FILE [--photos]\n       einstar-probe --compare SCAN REFERENCE [--unit mm|cm|m|inch] [--within MM] [--out FILE.pdf]\n       einstar-probe --match SCAN OTHER\n       einstar-probe --both SCAN OTHER [--scans DIR]\n       einstar-probe --check-calibration DIR --calibration PATH\n       einstar-probe --check-depth DIR --calibration PATH\n       einstar-probe --missing-depth DIR --out FOLDER [--calibration PATH] [--of-scan SCAN]\n       einstar-probe --tag-sheet FILE [--tag-size MM] [--first-tag N]\n       einstar-probe [--app] FILE.escan [--scans DIR]\n       einstar-probe --file-type on|off [--scans DIR]\n       einstar-probe --live|--app [--calibration PATH] [--scans DIR] [--port N] [--replay DIR]\n       einstar-probe --call COMMAND [--with NAME=VALUE]... [--confirm] [--out FILE.png] | --shell | --mcp  [--port N | --headless [--scans DIR]]\n       einstar-probe --commands | --version");
        std::process::exit(2);
    });
    if opts.version {
        println!("einstar-probe {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Some(on) = opts.file_type {
        return filetype::set(on, &opts.scans).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        });
    }
    if opts.commands {
        println!("{:#}", commands::COMMANDS.iter().map(commands::Command::describe).collect::<Value>());
        return;
    }
    if let Some(job) = opts.job.take() {
        let viewer = client::Remote::new(opts.port, opts.headless, &job);
        if !opts.headless {
            std::process::exit(i32::from(!client::run(&job, &viewer)));
        }
        std::thread::spawn(move || {
            let well = client::run(&job, &viewer);
            HEADLESS_FAILED.store(!well, std::sync::atomic::Ordering::SeqCst);
            live::quit();
        });
    }
    if opts.live && !opts.headless {
        log::begin(&opts.scans);
    }
    if opts.app {
        let usual = opts.port == USUAL_PORT && opts.replay.is_none();
        app::run(opts.port, opts.file.take(), usual, move || work(&opts));
    } else {
        work(&opts);
        log::note("it has ended");
    }
}

/// The scanner did not start. The window opens all the same, says why and offers to try again;
/// saved scans can still be used.
fn without(why: &str, opts: &Options) -> Result<Value, String> {
    if !app::waiting() {
        return Err(why.into());
    }
    log::note(&format!("the scanner did not start: {why}"));
    let why = format!("The scanner did not start: {why}. Press Connect to try again. If its lights are on, unplug it.");
    live::run(&mut live::Absent(Some(why)), None, opts.port, &opts.scans)
}

/// Why the live view never began.
fn not_begun(session: &Value) -> Option<&str> {
    app::error(session).filter(|_| session["live"]["lights_off"].is_null())
}

fn work(opts: &Options) {
    let headless = opts.headless;
    let finish = |result: Result<Value, String>| match result {
        // Standard output belongs to the answers.
        Ok(_) if headless => std::process::exit(i32::from(HEADLESS_FAILED.load(std::sync::atomic::Ordering::SeqCst))),
        Ok(v) => {
            if opts.app {
                app::ended(&v);
            }
            println!("{v:#}");
        }
        Err(e) => {
            log::note(&e);
            app::failed(&e);
            std::process::exit(1);
        }
    };
    if let Some((dir, other)) = &opts.same {
        return finish(same::run(dir, other));
    }
    if let Some((dir, other)) = &opts.both {
        return finish(both::join(dir, other, &both::Place::Found, &opts.scans, &mut |_, _| true).map(|(_, told)| told));
    }
    if let Some(file) = &opts.tag_sheet {
        let size = opts.tag_size.unwrap_or(20.0);
        let sheet = markers::tags_of(size).and_then(|_| tags::Sheet::new(size, opts.first_tag.unwrap_or(0)));
        return finish(sheet.and_then(|s| s.write(file).map(|()| {
            let mut told = s.told();
            told["file"] = json!(file.display().to_string());
            told
        })));
    }
    if let Some(dir) = &opts.check_depth {
        return finish(opts.calibration.as_deref().ok_or("--check-depth needs --calibration".to_string()).and_then(calibration::load).and_then(|c| depth_check::run(&c, dir)));
    }
    if let (Some(dir), Some(out)) = (&opts.missing_depth, &opts.out) {
        return finish(opts.calibration.as_deref().map(calibration::load).transpose().and_then(|c| missing::run(dir, c.as_ref(), opts.of_scan.as_deref(), out)));
    }
    if let Some(dir) = &opts.check_calibration {
        return finish(opts.calibration.as_deref().ok_or("--check-calibration needs --calibration".to_string()).and_then(calibration::load).and_then(|c| calibrate::run(&c, dir)));
    }
    if let Some(dir) = &opts.track {
        let pretend = opts.places.as_deref().zip(opts.drift).map(|(file, [drift, turn, mm, deg, seed, jump])| {
            let places = outside::places(file)?;
            Ok::<_, String>((places, outside::Pretend { drift, turn, shake: [mm, deg], seed: seed as u32, jump }))
        });
        let tried = pretend.transpose().map(|pretend| scan::Tried { pretend, blind: opts.blind.clone() });
        let some = opts.places.is_some() || !opts.blind.is_empty();
        return finish(tried.and_then(|t| scan::track(dir, opts.spacing, some.then_some(&t))));
    }
    if let Some(file) = &opts.exstar {
        return finish(exstar::run(file, &opts.scans, opts.whole));
    }
    if let (Some(dir), Some(calib), Some(out)) = (&opts.to_exstar, &opts.calibration, &opts.out) {
        return finish(exstar::save(dir, calib, out));
    }
    if let (Some(dir), Some(out)) = (&opts.export, &opts.out) {
        return finish(export::run(dir, out, opts.photos));
    }
    if let Some((dir, reference)) = &opts.compare {
        return finish(compare::run(dir, reference, opts.unit, opts.within.unwrap_or(compare::WITHIN), opts.out.as_deref()));
    }
    if let Some(dir) = &opts.refine {
        return finish(refine::run(dir, opts.spacing, opts.points, opts.asc));
    }
    if let Some(dir) = opts.replay.as_ref().filter(|dir| stream::Stream::is(dir)) {
        let done = stream::Stream::open(dir).and_then(|mut stream| live::run(&mut stream, None, opts.port, &opts.scans));
        return finish(done.or_else(|why| without(&why, opts)));
    }
    if let Some(dir) = &opts.replay {
        let calib = opts.calibration.as_deref().ok_or("no calibration".to_string()).and_then(calibration::load);
        let done = calib.and_then(|calib| live::run(&mut live::Replay::new(dir)?, Some(calib), opts.port, &opts.scans));
        return finish(done.or_else(|why| without(&why, opts)));
    }
    if let (Some(dir), Some(file)) = (opts.depth.as_ref().or(opts.join.as_ref()), &opts.calibration) {
        let result = calibration::load(file).and_then(|calib| match opts.join {
            Some(_) => Ok(json!({ "model": scan::run(&calib, dir, opts.spacing.unwrap_or(1.0), opts.points, opts.asc)? })),
            None => Ok(json!({ "calibration": calibration::summary(&calib), "depth": depth::run(&calib, dir, !opts.raw_calibration)? })),
        });
        return finish(result);
    }

    if opts.headless {
        return finish(live::run(&mut live::Absent(None), None, opts.port, &opts.scans));
    }
    let listed = match nusb::list_devices().wait() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot list USB devices: {e}");
            app::failed(&format!("Cannot list the USB devices: {e}"));
            std::process::exit(1);
        }
    };
    let mut devices = Vec::new();
    let listed: Vec<_> = listed.collect();
    if opts.live && !listed.iter().any(|di| di.vendor_id() == VENDOR_ID) {
        eprintln!("no scanner found; saved scans can still be opened");
        return finish(live::run(&mut live::Absent(None), None, opts.port, &opts.scans));
    }
    for di in listed {
        let ours = di.vendor_id() == VENDOR_ID;
        if !opts.all && !ours {
            continue;
        }
        let mut v = describe(&di);
        if ours && (opts.query || opts.capture.is_some() || opts.dump_calibration.is_some() || opts.live) {
            v["session"] = open_session(&di, opts);
            // The first try sometimes gets no answer.
            if opts.live && not_begun(&v["session"]).is_some() {
                std::thread::sleep(std::time::Duration::from_secs(1));
                v["session"] = open_session(&di, opts);
            }
        }
        devices.push(v);
    }

    let report = json!({ "vendor_filter": if opts.all { Value::Null } else { json!(format!("{VENDOR_ID:04x}")) }, "devices": devices });
    let failed = report["devices"].as_array().into_iter().flatten().find_map(|d| not_begun(&d["session"])).filter(|_| opts.live);
    if let Some(why) = failed.filter(|_| app::waiting()) {
        return finish(without(why, opts));
    }
    if opts.app {
        app::ended(&report);
    }
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        print_text(&report);
    }
    if failed.is_some() {
        std::process::exit(1);
    }
}
