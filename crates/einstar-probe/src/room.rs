//! How much of a graphics card's memory is free. What the driver grants one program leaves out what
//! the others have taken, so this asks NVIDIA's own library, which counts them all. Without it, or
//! with another maker's card, there is no answer.

use std::ffi::{c_char, c_int, c_void, CString};

#[derive(Default)]
#[repr(C)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

type Device = *mut c_void;

/// Asks about one card.
pub struct Meter {
    /// The library's own number for the card; it stays loaded until the program ends.
    device: usize,
    read: unsafe extern "C" fn(Device, *mut Memory) -> c_int,
}

impl Meter {
    /// `bus` is where the card sits in the computer, as Vulkan tells it.
    #[cfg(windows)]
    pub fn new(bus: &str) -> Option<Self> {
        unsafe extern "system" {
            fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
            fn GetProcAddress(library: *mut c_void, name: *const c_char) -> *mut c_void;
        }
        /// Only from Windows' own folder, where the driver puts it.
        const SYSTEM: u32 = 0x800;
        let bus = CString::new(bus).ok().filter(|b| !b.is_empty())?;
        let name: Vec<u16> = "nvml.dll\0".encode_utf16().collect();
        // SAFETY: the names end with a zero, and the types are those of NVIDIA's nvml.h.
        unsafe {
            let library = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), SYSTEM);
            if library.is_null() {
                return None;
            }
            let find = |name: &std::ffi::CStr| Some(GetProcAddress(library, name.as_ptr())).filter(|f| !f.is_null());
            let start: unsafe extern "C" fn() -> c_int = std::mem::transmute(find(c"nvmlInit_v2")?);
            let card: unsafe extern "C" fn(*const c_char, *mut Device) -> c_int = std::mem::transmute(find(c"nvmlDeviceGetHandleByPciBusId_v2")?);
            let read: unsafe extern "C" fn(Device, *mut Memory) -> c_int = std::mem::transmute(find(c"nvmlDeviceGetMemoryInfo")?);
            let mut device = std::ptr::null_mut();
            if start() != 0 || card(bus.as_ptr(), &mut device) != 0 {
                return None;
            }
            Some(Meter { device: device as usize, read })
        }
    }

    #[cfg(not(windows))]
    pub fn new(_: &str) -> Option<Self> {
        None
    }

    /// Bytes no program has taken.
    pub fn free(&self) -> Option<u64> {
        let mut memory = Memory::default();
        // SAFETY: the device is one the library gave, and it may be asked from any thread.
        (unsafe { (self.read)(self.device as Device, &mut memory) } == 0).then_some(memory).and_then(|m| m.left())
    }
}

impl Memory {
    /// What is free, if the numbers can be right: used and free make up the whole card. Nothing free
    /// for ever would keep the model small.
    fn left(&self) -> Option<u64> {
        let sum = self.used.checked_add(self.free)?;
        (self.total > 0 && sum <= self.total && sum >= self.total / 2).then_some(self.free)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_that_cannot_be_right_do_not_count() {
        let left = |total, free, used| Memory { total, free, used }.left();
        assert_eq!((left(16000, 4000, 11600), left(16000, 0, 15900)), (Some(4000), Some(0)));
        assert_eq!([left(0, 0, 0), left(16000, 0, 0), left(16000, 9000, 9000), left(16000, u64::MAX, 1)], [None; 4]);
    }
}
