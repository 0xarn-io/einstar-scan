//! Starting the program twice, as by clicking too often, shows the window that is open.

use std::time::{Duration, Instant};

/// Held while this program runs with a window on a port.
#[cfg(windows)]
pub struct Only(isize);

#[cfg(windows)]
impl Drop for Only {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowExW(parent: isize, after: isize, class: *const u16, title: *const u16) -> isize;
    fn GetWindowThreadProcessId(window: isize, process: *mut u32) -> u32;
    fn IsWindowVisible(window: isize) -> i32;
    fn IsIconic(window: isize) -> i32;
    fn ShowWindow(window: isize, how: i32) -> i32;
    fn SetForegroundWindow(window: isize) -> i32;
}
#[cfg(windows)]
unsafe extern "system" {
    fn CreateMutexW(security: *const u8, owned: i32, name: *const u16) -> isize;
    fn CloseHandle(handle: isize) -> i32;
}

/// None if the program runs already on this port.
#[cfg(windows)]
pub fn only(port: u16) -> Option<Only> {
    let name = wide(&format!("Local\\einstar-scan-{port}"));
    // SAFETY: the name ends with a zero and lives as long as the call.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    const EXISTS: i32 = 183;
    let there = std::io::Error::last_os_error().raw_os_error() == Some(EXISTS);
    let only = Only(handle);
    (!there).then_some(only)
}

/// Puts the window of the program that runs on this port in front of the others. It may be
/// just starting.
pub fn show(port: u16) -> Result<(), String> {
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        if crate::client::process(port).is_some_and(raise) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    Err("The program runs already, but its window does not show. End einstar-probe in the Task Manager, then start it again.".into())
}

#[cfg(windows)]
fn raise(process: u32) -> bool {
    let title = wide(einstar_app::NAME);
    let mut window = 0;
    loop {
        // SAFETY: the title ends with a zero; a window that is gone makes these calls fail.
        unsafe {
            window = FindWindowExW(0, window, std::ptr::null(), title.as_ptr());
            if window == 0 {
                return false;
            }
            let mut owner = 0;
            GetWindowThreadProcessId(window, &mut owner);
            if owner == process && IsWindowVisible(window) != 0 {
                const RESTORE: i32 = 9;
                if IsIconic(window) != 0 {
                    ShowWindow(window, RESTORE);
                }
                SetForegroundWindow(window);
                return true;
            }
        }
    }
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(not(windows))]
pub struct Only;

#[cfg(not(windows))]
pub fn only(_: u16) -> Option<Only> {
    Some(Only)
}

#[cfg(not(windows))]
fn raise(_: u32) -> bool {
    false
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn one_program_on_a_port() {
        let first = super::only(1).unwrap();
        assert!(super::only(1).is_none() && super::only(2).is_some());
        drop(first);
        assert!(super::only(1).is_some(), "the one that starts anew may");
    }
}
