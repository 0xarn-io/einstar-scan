//! Hears the places that something fixed to the scanner sends, finds out how it sits there, and
//! hands the tracker where to look. What the places mean is in `outside`. Off unless switched on,
//! and then only this computer is listened to, which a phone on the USB cable counts as; the
//! network only when that is chosen too.

use std::collections::VecDeque;
use std::io::{BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::live::{Shared, State};
use crate::outside::{self, Clock, Fix, Found, Guess, Lead, Mount, Way};
use crate::server::read_request;
use crate::track::Pose;

/// UDP for programs, and TCP for the phone's page.
pub const PORT: u16 = 8327;
const FILE: &str = "outside.json";
/// Frames that were placed are kept for so many seconds, to find out how the device sits.
const KEPT: f64 = 20.0;
/// How it sits is looked at again every so often.
const AGAIN: Duration = Duration::from_secs(2);
/// A device that does not go with the scanner any more by this much was moved on it.
const MOVED: (f64, f64) = (15.0, 4.0);
/// So many looks in a row have to say that.
const LOOKS: u32 = 3;
/// The page needs one connection or two.
const CONNECTIONS: usize = 8;
/// Someone else may send once the last sender was silent for so long.
const SILENT: f64 = 3.0;

/// Seconds since the program first asked.
pub fn seconds(at: Instant) -> f64 {
    static BEGUN: OnceLock<Instant> = OnceLock::new();
    at.saturating_duration_since(*BEGUN.get_or_init(Instant::now)).as_secs_f64()
}

fn now() -> f64 {
    seconds(Instant::now())
}

/// What everyone may know about it.
#[derive(Clone, Default, PartialEq)]
pub struct Told {
    pub on: bool,
    /// Listens to the network as well.
    pub network: bool,
    /// Places per second.
    pub rate: u32,
    /// It is known how the device sits, so it helps.
    pub ready: bool,
    pub say: String,
    /// Who sends, if anybody does.
    pub from: Option<String>,
}

impl Told {
    pub fn json(&self) -> Value {
        json!({ "on": self.on, "network": self.network, "rate": self.rate, "ready": self.ready, "say": self.say, "from": self.from })
    }
}

/// Which scan the places of the frames belong to.
pub type Which = (u64, u64, u32);

#[derive(Default)]
struct Inner {
    lead: Lead,
    clock: Clock,
    /// Who sent last, and when. None for this computer, which a phone on the cable counts as.
    from: Option<(Option<IpAddr>, f64)>,
    which: Which,
    placed: VecDeque<(f64, Pose)>,
    /// How well it goes together, in mm and degrees.
    left: Option<(f64, f64)>,
    /// Why it is not known yet how the device sits.
    why: Option<String>,
    /// Times the place was found again thanks to it, and whether that was just now.
    helped: usize,
    hopes: bool,
    /// Looks in a row that said it was moved on the scanner.
    bad: u32,
    trouble: Option<String>,
    /// Counts what should be written down.
    news: u32,
}

#[derive(Default)]
pub struct Desk {
    inner: Mutex<Inner>,
}

impl Desk {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Nothing in here is left half done.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes places as they come in. `from` is None for what a command gives.
    pub fn heard(&self, fixes: &[Fix], from: Option<SocketAddr>) {
        // The last one is the newest: the others waited for it.
        let Some(newest) = fixes.iter().map(|f| f.t).max_by(f64::total_cmp) else { return };
        let (at, who) = (now(), from.map(|f| f.ip()).filter(|ip| !ip.is_loopback()));
        // Who has no idea where it is keeps nobody else out.
        let knows = fixes.iter().any(|f| f.sure > 0.0);
        let mut i = self.lock();
        match i.from {
            Some((before, _)) if before == who => {}
            // This computer does not have to wait for the network.
            Some((_, when)) if !knows || who.is_some() && at - when < SILENT => return,
            None if !knows => return,
            _ => {
                // Another clock and another space.
                i.clock = Clock::default();
                i.lead.way = Way::default();
                i.lead.forget();
                i.from = Some((who, at));
            }
        }
        if knows {
            i.from = Some((who, at));
        }
        let ahead = i.clock.ours(newest, at) - newest;
        for f in fixes {
            i.lead.way.push(Fix { t: f.t + ahead, ..*f });
        }
    }

    /// Where the frame taken then may have been taken from.
    pub fn guess(&self, at: f64, which: Which) -> Option<Guess> {
        let mut i = self.lock();
        i.belongs(which);
        i.lead.guess(at)
    }

    /// `led`: the place was found where `guess` said. Whether that was right shows when a later
    /// frame is placed while the way is still followed.
    pub fn hopes(&self, led: bool, follows: bool) {
        let mut i = self.lock();
        i.hopes = led || i.hopes && follows;
    }

    /// Where that frame was placed. To be called before `hopes`.
    pub fn placed(&self, at: f64, which: Which, pose: &Pose) {
        let mut i = self.lock();
        i.belongs(which);
        i.lead.placed(at, pose);
        i.helped += usize::from(std::mem::take(&mut i.hopes));
        i.placed.push_back((at, *pose));
        while i.placed.front().is_some_and(|p| at - p.0 > KEPT) {
            i.placed.pop_front();
        }
    }

    /// Frames that are kept to find out how the device sits.
    #[cfg(test)]
    pub fn frames(&self) -> usize {
        self.lock().placed.len()
    }

    /// The device was taken off or sits another way now.
    pub fn forget(&self) {
        let mut i = self.lock();
        i.lead.mount = None;
        i.lead.forget();
        i.placed.clear();
        (i.left, i.why, i.bad) = (None, None, 0);
        i.news += 1;
    }

    pub fn json(&self, told: &Told) -> Value {
        let i = self.lock();
        let mut all = told.json();
        all["port"] = json!(PORT);
        all["mount"] = i.lead.mount.map_or(Value::Null, |m| m.json());
        all["left_mm"] = json!(i.left.map(|l| (l.0 * 10.0).round() / 10.0));
        all["left_deg"] = json!(i.left.map(|l| (l.1 * 100.0).round() / 100.0));
        all["helped"] = json!(i.helped);
        all["from"] = json!(i.sends());
        all
    }

    /// Finds out how the device sits, or whether it still sits like that.
    fn look(&self) {
        let (placed, way, mount, news) = {
            let i = self.lock();
            if i.placed.len() < 40 || i.lead.way.last().is_none() {
                return;
            }
            (i.placed.iter().copied().collect::<Vec<_>>(), i.lead.way.clone(), i.lead.mount, i.news)
        };
        // Takes a moment, and places go on coming in meanwhile.
        match mount {
            None => {
                let found = outside::mount(&placed, &way);
                let mut i = self.lock();
                // Forgotten meanwhile: that was still the old way.
                if i.news != news {
                    return;
                }
                match found {
                    Ok(Found { mount, mm, deg, .. }) => {
                        (i.lead.mount, i.left, i.why) = (Some(mount), Some((mm, deg)), None);
                        i.news += 1;
                    }
                    Err(e) => i.why = Some(e),
                }
            }
            Some(mount) => {
                let Some(left) = outside::left(&placed, &way, &mount) else { return };
                let mut i = self.lock();
                if i.news != news {
                    return;
                }
                i.left = Some(left);
                i.bad = if left.0 > MOVED.0 || left.1 > MOVED.1 { i.bad + 1 } else { 0 };
                if i.bad >= LOOKS {
                    i.lead.mount = None;
                    i.lead.forget();
                    i.placed.clear();
                    // What is saved stays until something better is known: the places may be to blame.
                    (i.left, i.bad) = (None, 0);
                    i.why = Some("It sits another way than before. Turn the scanner about in front of something to find out how".into());
                }
            }
        }
    }

    fn told(&self, on: bool, network: bool) -> Told {
        let i = self.lock();
        let heard = i.lead.way.last().is_some_and(|f| now() - f.t < 1.0);
        let rate = if heard { i.lead.way.rate().round() as u32 } else { 0 };
        let ready = on && heard && i.lead.mount.is_some();
        let say = match (&i.trouble, on, heard, i.lead.mount, &i.why) {
            (_, false, ..) => String::new(),
            (Some(e), ..) => e.clone(),
            (_, _, false, ..) => "Nothing on the scanner sends its place".into(),
            (_, _, _, Some(_), _) => "Helps to find the place".into(),
            (.., Some(why)) => why.clone(),
            _ => "Sends its place. Scan something with a clear shape and turn the scanner about, to find out how it is fixed".into(),
        };
        Told { on, network, rate, ready, say, from: i.sends().filter(|_| on) }
    }
}

impl Inner {
    fn sends(&self) -> Option<String> {
        let (who, _) = self.from.filter(|(_, when)| now() - when < SILENT)?;
        Some(who.map_or("this computer".into(), |ip| ip.to_string()))
    }

    fn belongs(&mut self, which: Which) {
        if self.which != which {
            self.which = which;
            self.lead.forget();
            self.placed.clear();
        }
    }
}

/// Whether it was on last time, and how the device sat. The network has to be chosen anew each time.
fn load(file: &Path) -> (bool, Option<Mount>) {
    let v: Value = std::fs::read(file).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
    (v["on"] == true, Mount::from_json(&v["mount"]))
}

/// Listens for as long as this is there.
struct Ears {
    network: bool,
    open: Arc<AtomicBool>,
}

impl Drop for Ears {
    fn drop(&mut self) {
        self.open.store(false, Ordering::SeqCst);
    }
}

impl Ears {
    fn new(desk: &Arc<Desk>, network: bool) -> std::io::Result<Ears> {
        let to = if network { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST };
        let udp = UdpSocket::bind((to, PORT))?;
        udp.set_read_timeout(Some(Duration::from_millis(200)))?;
        // The browser wants the phone's own address for this, so the page is never there for the network.
        let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT))?;
        tcp.set_nonblocking(true)?;
        let open = Arc::new(AtomicBool::new(true));
        let (d, o) = (desk.clone(), open.clone());
        std::thread::spawn(move || {
            let mut data = vec![0; 64 * 1024];
            while o.load(Ordering::SeqCst) {
                // What cannot be read is not for us.
                if let Ok((n, from)) = udp.recv_from(&mut data) && let Ok(fixes) = outside::read(&data[..n]) {
                    d.heard(&fixes, Some(from));
                }
            }
        });
        let (d, o, talking) = (desk.clone(), open.clone(), Arc::new(AtomicUsize::new(0)));
        std::thread::spawn(move || {
            while o.load(Ordering::SeqCst) {
                match tcp.accept() {
                    // More than the page needs: closed again at once.
                    Ok(_) if talking.load(Ordering::SeqCst) >= CONNECTIONS => {}
                    Ok((stream, _)) => {
                        let (d, o) = (d.clone(), o.clone());
                        let one = Talking::new(&talking);
                        // A phone that goes away mid-answer is not an error.
                        let begun = std::thread::Builder::new().spawn(move || { let _one = one; serve(&d, &o, stream).ok() });
                        if let Err(e) = begun {
                            eprintln!("the phone's page: {e}");
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        });
        Ok(Ears { network, open })
    }
}

/// Counts a connection for as long as it is there.
struct Talking(Arc<AtomicUsize>);

impl Talking {
    fn new(all: &Arc<AtomicUsize>) -> Self {
        all.fetch_add(1, Ordering::SeqCst);
        Talking(all.clone())
    }
}

impl Drop for Talking {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The phone's page and the places it sends; nothing else of the program is to be had here.
fn answer(desk: &Desk, method: &str, path: &str, body: &[u8]) -> (&'static str, &'static str, Vec<u8>) {
    match (method, path) {
        ("GET", "/") => ("200 OK", "text/html; charset=utf-8", include_bytes!("phone.html").to_vec()),
        ("POST", "/place") => match outside::read(body) {
            Ok(fixes) => {
                desk.heard(&fixes, None);
                ("200 OK", "application/json", json!({ "say": desk.told(true, false).say }).to_string().into())
            }
            Err(e) => ("400 Bad Request", "application/json", json!({ "say": e }).to_string().into()),
        },
        _ => ("404 Not Found", "text/plain", b"not found".to_vec()),
    }
}

fn serve(desk: &Desk, open: &AtomicBool, mut out: TcpStream) -> std::io::Result<()> {
    out.set_nonblocking(false)?;
    out.set_nodelay(true)?;
    out.set_read_timeout(Some(Duration::from_secs(30)))?;
    out.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut input = BufReader::new(out.try_clone()?);
    while let Some(request) = read_request(&mut input) {
        // Switched off meanwhile.
        if !open.load(Ordering::SeqCst) {
            break;
        }
        let allowed = request.from_own_page(PORT);
        let (status, kind, body) = if allowed { answer(desk, request.method(), &request.path, &request.body) } else { ("403 Forbidden", "text/plain", b"not allowed from here".to_vec()) };
        let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\n\r\n", body.len());
        out.write_all(head.as_bytes())?;
        out.write_all(&body)?;
        if !allowed {
            break;
        }
    }
    Ok(())
}

/// Sees to all that may take its time: whether to listen, how the device sits, and what to say.
pub fn run(shared: &Shared, scans: &Path) {
    let (desk, file) = (shared.outside.clone(), scans.join(FILE));
    let (on, mount) = load(&file);
    desk.lock().lead.mount = mount;
    shared.lock().outside = Told { on, ..Told::default() };
    let mut kept = (on, desk.lock().news);
    let mut ears: Option<Ears> = None;
    let mut looked = Instant::now();
    loop {
        let (on, network) = {
            let s = shared.lock();
            if s.quit {
                return;
            }
            (s.outside.on, s.outside.network)
        };
        ears = ears.filter(|e| on && e.network == network);
        if on && ears.is_none() {
            let now = Ears::new(&desk, network);
            desk.lock().trouble = now.as_ref().err().map(|e| format!("Port {PORT} cannot be used: {e}"));
            ears = now.ok();
        }
        if on && looked.elapsed() > AGAIN {
            desk.look();
            looked = Instant::now();
        }
        let now = desk.told(on, network);
        // Chosen otherwise meanwhile: that counts.
        let same = |s: &State| (s.outside.on, s.outside.network) == (on, network);
        let differs = { let s = shared.lock(); s.outside != now && same(&s) };
        if differs {
            shared.update(|s| if same(s) { s.outside = now });
        }
        let news = (on, desk.lock().news);
        if news != kept {
            kept = news;
            let mount = desk.lock().lead.mount;
            let text = json!({ "on": on, "mount": mount.map(|m| m.json()) }).to_string();
            if let Err(e) = std::fs::create_dir_all(scans).and_then(|()| std::fs::write(&file, text)) {
                eprintln!("{}: {e}", file.display());
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outside::tests::{held, waved};
    use crate::outside::Pretend;

    #[test]
    fn finds_by_itself_how_the_device_sits_and_then_leads() {
        let (desk, known) = (Desk::default(), waved(15.0));
        // As if all of it had just been: what was sent counts by when it came in.
        let begun = now() + 1.0;
        let which = (1, 0, 0);
        let at = |t: f64| begun + t;
        for f in (Pretend { drift: 20.0, turn: 0.5, shake: [1.0, 0.1], seed: 2, jump: 0.0 }).speaks(&known, &held()) {
            desk.lock().lead.way.push(Fix { t: at(f.t), ..f });
        }
        for (t, p) in &known {
            desk.placed(at(*t), which, p);
        }
        assert!(desk.guess(at(known[100].0), which).is_none(), "nobody knows yet how it sits");
        desk.look();
        let (mm, deg) = desk.lock().lead.mount.expect("found").pose.distance(&held().pose);
        assert!(mm < 8.0 && deg < 0.5, "{mm} {deg}");
        desk.placed(at(known[100].0), which, &known[100].1);
        let near = desk.guess(at(known[104].0), which).unwrap();
        assert!(near.pose.distance(&known[104].1).0 < 10.0);
        assert!(desk.guess(at(known[104].0), (2, 0, 0)).is_none(), "another scan");
        // Turned on its holder. One look is not enough to say so, and what is saved stays.
        for (t, p) in &known {
            desk.placed(at(*t), which, p);
        }
        desk.lock().lead.mount.as_mut().unwrap().pose.r = crate::depth::rotation([0.4, -1.2, 0.7]);
        let news = desk.lock().news;
        for look in 1..=LOOKS {
            desk.look();
            assert_eq!(desk.lock().lead.mount.is_none(), look == LOOKS);
        }
        assert_eq!(desk.lock().news, news);
    }

    #[test]
    fn the_phone_gets_its_page_and_nothing_else() {
        let desk = Desk::default();
        let page = answer(&desk, "GET", "/", &[]);
        assert!(page.0.starts_with("200") && page.2.starts_with(b"<!doctype html>"));
        for (method, path) in [("GET", "/state"), ("POST", "/start"), ("GET", "/place")] {
            assert!(answer(&desk, method, path, b"{}").0.starts_with("404"));
        }
        assert!(answer(&desk, "POST", "/place", b"{}").0.starts_with("400"));
        assert!(answer(&desk, "POST", "/place", br#"[{"t":1,"p":[0,0,0],"q":[0,0,0,1]}]"#).0.starts_with("200"));
        assert!(desk.lock().lead.way.last().is_some());
    }

    #[test]
    fn a_second_sender_waits_until_the_first_is_silent() {
        let desk = Desk::default();
        let from = |n: u8| Some(SocketAddr::from(([10, 0, 0, n], 5000)));
        let fix = |t: f64, x: f64| [Fix { t, pose: Pose { t: [x, 0.0, 0.0], ..Pose::default() }, sure: 1.0, space: 0 }];
        desk.heard(&fix(1.0, 0.0), from(1));
        desk.heard(&fix(1.1, 50.0), from(2));
        assert_eq!(desk.lock().lead.way.last().unwrap().pose.t[0], 0.0);
        desk.heard(&fix(1.1, 1.0), from(1));
        let x = || desk.lock().lead.way.last().map(|f| f.pose.t[0]);
        assert_eq!(x(), Some(1.0));
        // This computer goes first, and the network waits for it.
        desk.heard(&fix(900.0, 7.0), None);
        assert_eq!(x(), Some(7.0));
        desk.heard(&fix(1.2, 2.0), from(1));
        assert_eq!((x(), desk.json(&Told::default())["from"].clone()), (Some(7.0), json!("this computer")));
        // Nothing, or no idea, keeps nobody out.
        let desk = Desk::default();
        desk.heard(&[], from(2));
        desk.heard(&[Fix { sure: 0.0, ..fix(1.0, 9.0)[0] }], from(2));
        desk.heard(&fix(1.0, 3.0), from(1));
        assert_eq!(desk.lock().lead.way.last().unwrap().pose.t[0], 3.0);
    }
}
