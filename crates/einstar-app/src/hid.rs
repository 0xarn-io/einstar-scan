//! Reading a 3D mouse on Windows: which devices are one, and a thread that follows the one in use.
//! From SolidCraft (`apps/solidcraft/src/space_mouse.rs` and `space_mouse/windows_hid.rs`,
//! MIT OR Apache-2.0), cut down to what this window needs.
//!
//! No driver of the maker is needed, and nothing is ever written to the device. Plug and Play
//! names each interface's use in its hardware ids, so looking for a 3D mouse opens no device. Once
//! there is one, `hidapi` asks every keyboard, mouse and the like for its name, a single time; no
//! reports are read but those of the 3D mouse.
#![allow(unsafe_code)]

use std::ffi::CString;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::Context;
use hidapi::{HidApi, HidDevice};
use solidcraft_ui_kit::space_mouse::{Descriptor, Layout};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW,
    CM_Get_Device_Interface_PropertyW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CONFIGRET, CR_BUFFER_SMALL, CR_SUCCESS,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::GUID_DEVINTERFACE_HID;
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_HardwareIds, DEVPKEY_Device_InstanceId, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST, DEVPROPTYPE,
};
use windows_sys::Win32::Foundation::DEVPROPKEY;

use crate::spacemouse::{Ids, Reading, Wish, STALE_AFTER};

/// How often it is looked for while there is none.
const RETRY_AFTER: Duration = Duration::from_secs(2);
/// The cap's reports come faster than pictures are of use.
const REPAINT_EVERY: Duration = Duration::from_millis(16);
/// The longest report there can be, and its number.
const REPORT_BYTES: usize = 4096 + 1;

/// Starts the thread. It ends by itself once `wish` is over.
pub fn start(ctx: Context, shared: Arc<Mutex<Reading>>, wish: Arc<Wish>) -> Option<std::thread::Thread> {
    let work = move || {
        // The library for these devices can panic over a strange one; then there is no 3D mouse.
        let done = guard(|| reader(&ctx, &shared, &wish));
        if done.is_none() && let Ok(mut reading) = shared.lock() {
            *reading = Reading::new(Instant::now());
        }
    };
    std::thread::Builder::new().name("3d-mouse".into()).spawn(work).ok().map(|t| t.thread().clone())
}

fn guard<T>(work: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok()
}

fn reader(ctx: &Context, shared: &Mutex<Reading>, wish: &Wish) {
    // On Windows this always asks all such devices for their names, so not before there is a 3D mouse.
    let mut library = None;
    while !wish.over.load(Relaxed) {
        if !wish.on.load(Relaxed) {
            std::thread::park();
            continue;
        }
        let paths = multi_axis_controllers();
        let found = paths.len();
        if found > 0 && library.is_none() {
            let Ok(api) = HidApi::new() else { return };
            library = Some(api);
        }
        let open: Vec<_> = library.iter().flat_map(|api| paths.iter().filter_map(|path| guard(|| open(api, path)).flatten())).collect();
        let shut = open.len() < found;
        if let Ok(mut reading) = shared.lock()
            && reading.shut != shut
        {
            reading.shut = shut;
            ctx.request_repaint();
        }
        follow(open, Instant::now, || wish.on.load(Relaxed) && !wish.over.load(Relaxed), |event| {
            let Ok(mut reading) = shared.lock() else { return };
            let now = Instant::now();
            let before = reading.looks();
            match event {
                Followed::Device(ids, name, buttons) => reading.connect(ids, name, buttons, now),
                Followed::Report(layout, report) => {
                    if let Some(report) = layout.decode(report) {
                        reading.take(&report, now);
                    }
                }
                Followed::Gone => *reading = Reading::new(now),
            }
            // While the cap moves, the view asks for its next picture itself. Behind another window
            // nothing is drawn for it, and its buttons do nothing: the device is that one's.
            if !wish.seen.load(Relaxed) {
                reading.forget_taps();
            } else if reading.looks() != before {
                ctx.request_repaint_after(REPAINT_EVERY);
            }
        });
        if wish.on.load(Relaxed) && !wish.over.load(Relaxed) {
            std::thread::park_timeout(RETRY_AFTER);
        }
    }
}

fn open(api: &HidApi, path: &CString) -> Option<Candidate<HidDevice>> {
    let device = api.open_path(path).ok()?;
    let info = device.get_device_info().ok()?;
    let ids = (info.vendor_id(), info.product_id());
    let layout = layout(&device, ids.0)?;
    let name = device.get_product_string().ok().flatten().map(|n| n.replace('_', " ").trim().to_string()).filter(|n| !n.is_empty());
    Some(Candidate { device, layout, ids, name: name.unwrap_or_else(|| "3D mouse".into()) })
}

/// How the device packs its axes, as it says itself. One of 3Dconnexion (or Logitech, for the
/// oldest) that does not say gets their usual layout; any other is left alone rather than guessed at.
fn layout(device: &HidDevice, vendor: u16) -> Option<Layout> {
    let mut descriptor = [0u8; hidapi::MAX_REPORT_DESCRIPTOR_SIZE];
    match device.get_report_descriptor(&mut descriptor) {
        Ok(size @ 1..) => Descriptor::parse(descriptor.get(..size)?).layout(),
        _ => matches!(vendor, 0x046d | 0x256f).then(Layout::default),
    }
}

/// An open 3D mouse.
struct Candidate<D> {
    device: D,
    layout: Layout,
    ids: Ids,
    name: String,
}

/// Where reports come from: a device, or what a test makes up. 0 is none in time; an error means it is gone.
trait ReportSource {
    fn read_report(&self, report: &mut [u8], timeout_ms: i32) -> Result<usize, String>;
}

impl ReportSource for HidDevice {
    fn read_report(&self, report: &mut [u8], timeout_ms: i32) -> Result<usize, String> {
        self.read_timeout(report, timeout_ms).map_err(|e| e.to_string())
    }
}

enum Followed<'a> {
    /// This device is the one read now, with the buttons it last said were down while another was read.
    Device(Ids, &'a str, Option<u32>),
    Report(&'a Layout, &'a [u8]),
    Gone,
}

/// Whether a report shows its device in use: an axis off zero or a button down.
fn shows_use(layout: &Layout, report: &[u8]) -> bool {
    layout.decode(report).is_some_and(|r| r.axes.iter().flatten().any(|axis| *axis != 0) || r.buttons.is_some_and(|down| down != 0))
}

/// Reads all of them and follows the one in use. Another takes over once it is used while the one
/// followed was not for `STALE_AFTER`, so a receiver without a mouse never hides the mouse beside
/// it. Returns when none is left, or reading is no longer wished for.
fn follow<D: ReportSource>(mut all: Vec<Candidate<D>>, now: impl Fn() -> Instant, go_on: impl Fn() -> bool, mut emit: impl FnMut(Followed<'_>)) {
    let Some(first) = all.first() else { return };
    emit(Followed::Device(first.ids, &first.name, None));
    let mut followed = 0;
    let mut used_at: Option<Instant> = None;
    let mut buttons: Vec<Option<u32>> = vec![None; all.len()];
    let mut report = [0u8; REPORT_BYTES];
    while !all.is_empty() {
        // Several take turns, briefly; reports queue meanwhile, so none is lost.
        let timeout_ms = if all.len() == 1 { 100 } else { 10 };
        let mut k = 0;
        while let Some(one) = all.get(k) {
            if !go_on() {
                return emit(Followed::Gone);
            }
            match one.device.read_report(&mut report, timeout_ms) {
                Ok(0) => {}
                Ok(size) => {
                    let bytes = report.get(..size).unwrap_or_default();
                    let before = buttons[k];
                    if let Some(down) = one.layout.decode(bytes).and_then(|r| r.buttons) {
                        buttons[k] = Some(down);
                    }
                    if shows_use(&one.layout, bytes) {
                        let at = now();
                        if k != followed && used_at.is_none_or(|used| at.duration_since(used) >= STALE_AFTER) {
                            followed = k;
                            emit(Followed::Device(one.ids, &one.name, before));
                        }
                        if k == followed {
                            used_at = Some(at);
                        }
                    }
                    if k == followed {
                        emit(Followed::Report(&one.layout, bytes));
                    }
                }
                Err(_) => {
                    all.remove(k);
                    buttons.remove(k);
                    if k == followed {
                        emit(Followed::Gone);
                        (followed, used_at) = (0, None);
                        if let Some(next) = all.first() {
                            emit(Followed::Device(next.ids, &next.name, buttons[0]));
                        }
                    } else if k < followed {
                        followed -= 1;
                    }
                    continue;
                }
            }
            k += 1;
        }
    }
}

/// The hardware ID Windows gives a top-level collection with the Generic Desktop page's
/// Multi-Axis Controller usage.
const MULTI_AXIS_CONTROLLER: &str = "HID_DEVICE_UP:0001_U:0008";
/// Largest property read, in bytes: hardware IDs are a few hundred.
const MAX_PROPERTY_BYTES: u32 = 64 * 1024;
/// Tries at reading the interface list, which can grow between asking its size and reading it.
const LIST_TRIES: usize = 4;

/// The paths of the present HID interfaces whose top-level collection is a multi-axis controller.
pub fn multi_axis_controllers() -> Vec<CString> {
    interfaces()
        .into_iter()
        .filter(|path| {
            let Some(instance) = interface_strings(path, &DEVPKEY_Device_InstanceId).and_then(|ids| ids.into_iter().next()) else {
                return false;
            };
            devnode_strings(&instance, &DEVPKEY_Device_HardwareIds).is_some_and(|ids| is_multi_axis(&ids))
        })
        .filter_map(|path| CString::new(path).ok())
        .collect()
}

/// Whether a device with these hardware IDs is a multi-axis controller.
fn is_multi_axis(hardware_ids: &[String]) -> bool {
    hardware_ids.iter().any(|id| id.eq_ignore_ascii_case(MULTI_AXIS_CONTROLLER))
}

/// The strings of a nul-separated list (`REG_MULTI_SZ`, or one string), without empty ones.
fn split_multi_sz(buffer: &[u16]) -> Vec<String> {
    buffer.split(|c| *c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

/// `s` as a nul-terminated wide string.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The paths of the present HID interfaces.
fn interfaces() -> Vec<String> {
    for _ in 0..LIST_TRIES {
        let mut len = 0u32;
        // SAFETY: `len` is a valid place for the size; the class GUID is a static; no device filter.
        let sized = unsafe { CM_Get_Device_Interface_List_SizeW(&mut len, &GUID_DEVINTERFACE_HID, null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) };
        if sized != CR_SUCCESS || len == 0 {
            return Vec::new();
        }
        let mut buffer = vec![0u16; len as usize];
        // SAFETY: `buffer` holds `len` wide characters, the length the call is given.
        let listed =
            unsafe { CM_Get_Device_Interface_ListW(&GUID_DEVINTERFACE_HID, null(), buffer.as_mut_ptr(), len, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) };
        match listed {
            CR_SUCCESS => return split_multi_sz(&buffer),
            CR_BUFFER_SMALL => continue,
            _ => return Vec::new(),
        }
    }
    Vec::new()
}

/// A string or string-list property, read by `get` (property type, buffer, its size in bytes) in
/// two calls: the size, then the value.
fn property_strings(get: impl Fn(*mut DEVPROPTYPE, *mut u8, *mut u32) -> CONFIGRET) -> Option<Vec<String>> {
    let mut kind: DEVPROPTYPE = 0;
    let mut size = 0u32;
    if get(&mut kind, null_mut(), &mut size) != CR_BUFFER_SMALL || size == 0 || size > MAX_PROPERTY_BYTES {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    let mut size = (buffer.len() * 2) as u32;
    if get(&mut kind, buffer.as_mut_ptr().cast(), &mut size) != CR_SUCCESS || (kind != DEVPROP_TYPE_STRING && kind != DEVPROP_TYPE_STRING_LIST) {
        return None;
    }
    Some(split_multi_sz(&buffer))
}

/// A string property of the device interface at `path`.
fn interface_strings(path: &str, key: &DEVPROPKEY) -> Option<Vec<String>> {
    let path = wide(path);
    property_strings(|kind, buffer, size| {
        // SAFETY: `path` is nul-terminated and outlives the call; `buffer` is null (asking the size)
        // or holds `*size` bytes, as `property_strings` sets up.
        unsafe { CM_Get_Device_Interface_PropertyW(path.as_ptr(), key, kind, buffer, size, 0) }
    })
}

/// A string property of the device with instance ID `instance`.
fn devnode_strings(instance: &str, key: &DEVPROPKEY) -> Option<Vec<String>> {
    let instance = wide(instance);
    let mut devnode = 0u32;
    // SAFETY: `instance` is nul-terminated and outlives the call; `devnode` is a valid place for the result.
    if unsafe { CM_Locate_DevNodeW(&mut devnode, instance.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) } != CR_SUCCESS {
        return None;
    }
    property_strings(|kind, buffer, size| {
        // SAFETY: `buffer` is null (asking the size) or holds `*size` bytes, as `property_strings` sets up.
        unsafe { CM_Get_DevNode_PropertyW(devnode, key, kind, buffer, size, 0) }
    })
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    use super::*;

    #[test]
    fn only_the_multi_axis_usage_is_a_3d_mouse() {
        let ids = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_multi_axis(&ids(&["HID\\VID_256F&PID_C635&REV_0437&MI_00", "HID_DEVICE_UP:0001_U:0008", "HID_DEVICE"])));
        assert!(is_multi_axis(&ids(&["hid_device_up:0001_u:0008"])));
        assert!(!is_multi_axis(&ids(&["HID_DEVICE_SYSTEM_KEYBOARD", "HID_DEVICE_UP:0001_U:0006", "HID_DEVICE"])) && !is_multi_axis(&[]));
    }

    #[test]
    fn nul_separated_lists_split_into_their_strings() {
        let buffer: Vec<u16> = "a\\b\0HID_DEVICE\0\0".encode_utf16().collect();
        assert_eq!(split_multi_sz(&buffer), ["a\\b", "HID_DEVICE"]);
        assert_eq!(split_multi_sz(&wide("one")), ["one"]);
        assert!(split_multi_sz(&[0, 0]).is_empty() && split_multi_sz(&[]).is_empty());
    }

    /// Asks Plug and Play only; opens nothing.
    #[test]
    fn looking_for_one_costs_next_to_nothing() {
        let all = interfaces();
        let found = multi_axis_controllers();
        // The shortest of several, as other programs can be in the way of any one of them.
        let once = || { let begun = Instant::now(); multi_axis_controllers(); begun.elapsed() };
        let took = (0..10).map(|_| once()).min().unwrap();
        assert!(found.iter().all(|f| all.iter().any(|p| Ok(p.as_str()) == f.to_str())));
        eprintln!("{} interfaces, {} of them 3D mice, looked through in {took:?}", all.len(), found.len());
        assert!(took < Duration::from_millis(500), "{took:?}");
    }

    /// What a device sends, one after the other; then it is gone.
    struct Made(RefCell<VecDeque<Option<Vec<u8>>>>);

    impl ReportSource for Made {
        fn read_report(&self, report: &mut [u8], _: i32) -> Result<usize, String> {
            match self.0.borrow_mut().pop_front() {
                Some(Some(bytes)) => {
                    report[..bytes.len()].copy_from_slice(&bytes);
                    Ok(bytes.len())
                }
                Some(None) => Ok(0),
                None => Err("gone".into()),
            }
        }
    }

    fn made(product: u16, sends: &[Option<i16>]) -> Candidate<Made> {
        let report = |x: i16| [&[1u8][..], &x.to_le_bytes(), &[0; 4]].concat();
        Candidate { device: Made(RefCell::new(sends.iter().map(|s| s.map(report)).collect())), layout: Layout::default(), ids: (0x256f, product), name: format!("no {product}") }
    }

    #[test]
    fn the_one_in_use_is_followed_until_it_goes() {
        let (clock, start) = (Cell::new(0u64), Instant::now());
        let now = || {
            clock.set(clock.get() + 100);
            start + Duration::from_millis(clock.get())
        };
        let mut seen = Vec::new();
        // The first lies idle; the second is moved, and then leaves before the first does.
        let all = vec![made(1, &[None, None, None, Some(0), None]), made(2, &[None, Some(40), Some(50)])];
        follow(all, now, || true, |event| match event {
            Followed::Device(ids, name, _) => seen.push(format!("{} {name}", ids.1)),
            Followed::Report(layout, report) => seen.push(format!("{}", layout.decode(report).unwrap().axes[0].unwrap())),
            Followed::Gone => seen.push("gone".into()),
        });
        assert_eq!(seen, ["1 no 1", "2 no 2", "40", "50", "gone", "1 no 1", "gone"]);
    }

    #[test]
    fn it_stops_when_it_is_no_longer_wished_for() {
        let asked = Cell::new(0);
        let go_on = || {
            asked.set(asked.get() + 1);
            asked.get() < 3
        };
        let mut reports = 0;
        follow(vec![made(1, &[Some(9); 50])], Instant::now, go_on, |event| reports += usize::from(matches!(event, Followed::Report(..))));
        assert_eq!(reports, 2);
    }

    #[test]
    fn a_panic_over_a_strange_device_goes_no_further() {
        assert_eq!((guard(|| panic!("a name without an end")), guard(|| 7)), (None::<()>, Some(7)));
    }

    /// Opens the 3D mouse that is there, if any, and says what it is. Nothing is sent to it.
    #[test]
    #[ignore = "opens the real device"]
    fn tells_of_the_one_that_is_there() {
        let api = HidApi::new().unwrap();
        for path in multi_axis_controllers() {
            match open(&api, &path) {
                Some(one) => {
                    let numbers: Vec<_> = (1..).zip(&one.layout.buttons).filter(|b| b.1.is_some()).map(|b| b.0).collect();
                    eprintln!("{:04x}:{:04x} {:?}, axes {:?}, buttons {numbers:?}", one.ids.0, one.ids.1, one.name, one.layout.axes.map(|a| a.map(|f| (f.report_id, f.bit_offset, f.bits, f.logical_min, f.logical_max))));
                    let mut report = [0u8; REPORT_BYTES];
                    eprintln!("in half a second: {:?}", one.device.read_report(&mut report, 500).map(|n| report[..n].to_vec()));
                }
                None => eprintln!("found, but it cannot be read"),
            }
        }
    }
}
