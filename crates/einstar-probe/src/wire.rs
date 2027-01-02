//! The way to an Einstar: a USB cable at this computer, or something that passes on what would go
//! through one. `Link` and `live::Scanner` say what is sent and when; here is only how it gets there.
//!
//! Who adds another way makes a `Wire` for the commands and `Images` for the pictures, and gives them
//! to `Link::over` and `live::Scanner::over`. Both need these:
//!
//! - Commands arrive once each, whole, and in the order they were sent.
//! - When the other side is gone, everything fails at once and does not use up its time: turning the
//!   lights off is tried dozens of times in a row, and the program goes on trying until it is
//!   confirmed. A connection that comes back is taken up again in `send`.
//! - Nothing here can turn off the lights of a scanner that cannot be reached. What holds the other
//!   end of a connection that may break has to do that by itself.

use std::time::Duration;

use nusb::transfer::{Buffer, Bulk, BulkOrInterrupt, In, Out};
use nusb::{Endpoint, Interface, MaybeFuture};

use crate::capture::{self, Frame};
use crate::{EP_COMMAND_IN, EP_COMMAND_OUT};

/// Carries commands to the scanner and its answers back.
pub trait Wire {
    /// `timeout` is for the scanner; what the way there takes is to be added to it.
    fn send(&mut self, data: Vec<u8>, timeout: Duration) -> Result<(), String>;

    /// The next answer, whatever it answers.
    fn receive(&mut self, timeout: Duration) -> Result<Vec<u8>, String>;

    /// Makes the scanner's command input work again after an error.
    fn clear_out(&mut self);

    /// The same for its answers.
    fn clear_in(&mut self);
}

/// Brings the scanner's pictures.
pub trait Images {
    /// Hands over every picture as it comes, until `on` returns false. Calls it without one at least
    /// every 200 ms: that is when Stop is seen, and the buttons. `on` may send commands.
    ///
    /// The scanner's stream is to be read only from here until this returns: while reads wait without
    /// pictures coming, it answers commands seconds late.
    ///
    /// Too slow for all of them, leave out all three pictures of a moment, and keep the numbers of the
    /// others. Where pictures are on their way for long, `Frame::old` is to be set. Returns why no more
    /// can come, if that is known.
    fn pump(&mut self, on: &mut dyn FnMut(Option<Frame>) -> bool) -> Option<String>;
}

/// The USB cable.
pub struct Usb<T: BulkOrInterrupt> {
    out: Endpoint<T, Out>,
    inp: Endpoint<T, In>,
}

impl<T: BulkOrInterrupt> Usb<T> {
    pub fn open(iface: &Interface) -> Result<Self, String> {
        Ok(Usb {
            out: iface.endpoint::<T, Out>(EP_COMMAND_OUT).map_err(|e| format!("endpoint 01: {e}"))?,
            inp: iface.endpoint::<T, In>(EP_COMMAND_IN).map_err(|e| format!("endpoint 81: {e}"))?,
        })
    }
}

impl<T: BulkOrInterrupt> Wire for Usb<T> {
    fn send(&mut self, data: Vec<u8>, timeout: Duration) -> Result<(), String> {
        let done = self.out.transfer_blocking(data.into(), timeout);
        done.status.map_err(|e| format!("send: {e}"))
    }

    fn receive(&mut self, timeout: Duration) -> Result<Vec<u8>, String> {
        // 1024 is a multiple of every packet size this endpoint can have.
        let done = self.inp.transfer_blocking(Buffer::new(1024), timeout);
        done.status.map_err(|e| format!("receive: {e}"))?;
        Ok(done.buffer.into_vec())
    }

    fn clear_out(&mut self) {
        let _ = self.out.clear_halt().wait();
    }

    fn clear_in(&mut self) {
        let _ = self.inp.clear_halt().wait();
    }
}

impl Images for Endpoint<Bulk, In> {
    fn pump(&mut self, on: &mut dyn FnMut(Option<Frame>) -> bool) -> Option<String> {
        capture::pump(self, on);
        None
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use super::*;
    use crate::capture::{HEIGHT, WIDTH};
    use crate::live::{Scanner, Shared, Source};
    use crate::said::Said;
    use crate::{Link, GROUP_CAMERA};

    const TRIGGER: u8 = 0x40;
    const LASER: u8 = 0x67;
    const STROBE: u8 = 0x6f;
    const GONE: &str = "The connection is gone.";

    /// What a scanner keeps: a value for each getter, for some of them one per camera or light.
    #[derive(Default)]
    struct Pretend {
        values: HashMap<(u8, u8), Vec<u8>>,
        answers: VecDeque<Vec<u8>>,
        gone: bool,
    }

    impl Pretend {
        fn new() -> Arc<Mutex<Pretend>> {
            let mut p = Pretend::default();
            for camera in 0..3 {
                p.values.insert((0x22, 1 << camera), 5000u32.to_be_bytes().to_vec());
                p.values.insert((0x26, 1 << camera), 500u16.to_be_bytes().to_vec());
            }
            p.values.insert((0x48, 0), 66_666u32.to_be_bytes().to_vec());
            for (getter, which) in [(TRIGGER, 0), (LASER, 0), (STROBE, 0), (STROBE, 1)] {
                p.values.insert((getter, which), vec![0]);
            }
            Arc::new(Mutex::new(p))
        }

        fn take(&mut self, packet: &[u8]) {
            let (group, op, given) = (packet[2], packet[3], &packet[8..8 + usize::from(packet[7])]);
            // Those with one value per camera or light name it first.
            let named = [0x22, 0x23, 0x26, 0x27, STROBE, STROBE + 1].contains(&op);
            let (which, given) = if named { (given[0], &given[1..]) } else { (0, given) };
            let value = match (group, op) {
                (GROUP_CAMERA, 0x23 | 0x27 | 0x41 | 0x49 | 0x68 | 0x70) => {
                    self.values.insert((op - 1, which), given.to_vec());
                    Vec::new()
                }
                (GROUP_CAMERA, 0x22 | 0x26 | 0x40 | 0x48 | 0x67 | 0x6f) => self.values[&(op, which)].clone(),
                (GROUP_CAMERA, 0x62) => Vec::new(),
                // No button was pressed.
                (_, 0x07) => vec![0; 7],
                other => panic!("a command nobody expects: {other:x?}"),
            };
            let mut answer = vec![packet[0], 0, group, op, 0, 0, 0, 0, value.len() as u8];
            answer.extend(value);
            self.answers.push_back(answer);
        }

        fn on(&self, getter: u8, which: u8) -> bool {
            self.values[&(getter, which)].iter().any(|v| *v != 0)
        }

        fn dark(&self) -> bool {
            ![(TRIGGER, 0), (LASER, 0), (STROBE, 0), (STROBE, 1)].iter().any(|(g, w)| self.on(*g, *w))
        }
    }

    #[derive(Clone)]
    struct Far(Arc<Mutex<Pretend>>);

    impl Wire for Far {
        fn send(&mut self, data: Vec<u8>, _: Duration) -> Result<(), String> {
            let mut p = self.0.lock().unwrap();
            if p.gone {
                return Err(GONE.into());
            }
            p.take(&data);
            Ok(())
        }

        fn receive(&mut self, _: Duration) -> Result<Vec<u8>, String> {
            self.0.lock().unwrap().answers.pop_front().ok_or_else(|| "no answer".into())
        }

        fn clear_out(&mut self) {}

        fn clear_in(&mut self) {}
    }

    impl Images for Far {
        fn pump(&mut self, on: &mut dyn FnMut(Option<Frame>) -> bool) -> Option<String> {
            for id in 1.. {
                let (gone, running) = { let p = self.0.lock().unwrap(); (p.gone, p.on(TRIGGER, 0)) };
                if gone {
                    return Some(GONE.into());
                }
                for camera in 0..3 {
                    if !on(running.then(|| Frame::new(camera, id, vec![100; WIDTH * HEIGHT]))) {
                        return None;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            None
        }
    }

    /// Scans with a pretended scanner until `end` has done something about it after the first pair.
    fn scan(far: &Far, scanner: &mut dyn Source, end: impl Fn(&Shared) + Send + Sync) -> Option<Said> {
        let shared = Shared::new();
        shared.update(|s| (s.wanted, s.viewer_seen) = (true, Some(Instant::now() + Duration::from_secs(3600))));
        std::thread::scope(|all| {
            all.spawn(|| {
                let until = Instant::now() + Duration::from_secs(20);
                while shared.lock().pair.is_none() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let lit = { let p = far.0.lock().unwrap(); p.on(LASER, 0) && p.on(TRIGGER, 0) };
                let came = shared.lock().pair.as_ref().is_some_and(|(_, a, b)| (a.camera, b.camera) == (0, 1) && a.id == b.id);
                end(&shared);
                assert!(lit && came);
            });
            scanner.play(&shared)
        })
    }

    #[test]
    fn a_scanner_works_over_something_else_than_usb() {
        let far = Far(Pretend::new());
        let before = far.0.lock().unwrap().values.clone();
        let mut link = Link::over(far.clone());
        let mut scanner = Scanner::over(&mut link, Box::new(far.clone())).unwrap();
        assert_eq!(scan(&far, &mut scanner, |shared| shared.update(|s| s.wanted = false)), None);
        assert_eq!(scanner.rest(), (Vec::new(), true));
        let p = far.0.lock().unwrap();
        assert!(p.dark());
        for key in [(0x22, 1), (0x22, 2), (0x22, 4), (0x26, 1), (0x26, 2), (0x26, 4), (0x48, 0)] {
            assert_eq!(p.values[&key], before[&key], "{key:x?}");
        }
    }

    #[test]
    fn a_lost_connection_is_said_and_the_lights_stay_in_doubt_until_it_is_back() {
        let far = Far(Pretend::new());
        let mut link = Link::over(far.clone());
        let mut scanner = Scanner::over(&mut link, Box::new(far.clone())).unwrap();
        let why = scan(&far, &mut scanner, |_| far.0.lock().unwrap().gone = true);
        assert_eq!(why, Some(Said::bad(GONE)));
        let (errors, off) = scanner.rest();
        assert!(!off && errors[0].contains(GONE) && !far.0.lock().unwrap().dark());
        far.0.lock().unwrap().gone = false;
        assert_eq!(scanner.rest(), (Vec::new(), true));
        assert!(far.0.lock().unwrap().dark());
    }
}
