//! Radios with the RadioFoundry firmware, connected by USB as a network
//! adapter. Sound, squelch and transmitter share one stream of UDP packets,
//! the format of AllStarLink's "USRP" channels: 20 ms of sound each, with a
//! flag that tells whether the sender is on.
use crate::audio::{Fault, OpenError};
use std::{
    collections::VecDeque,
    io::{Error, ErrorKind},
    net::{IpAddr, Ipv4Addr, UdpSocket},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak},
    time::{Duration, Instant},
};

pub const RATE: u32 = 8000;
/// The radio that is connected, whatever its address.
pub const AUTO: &str = "USRP:auto";
/// The radio listens at the first port and sends to the second.
const PORTS: (u16, u16) = (34001, 32001);
const HEADER: usize = 32;
const SAMPLES: usize = 160;
const FRAME: Duration = Duration::from_millis(20);
/// Without packets for this long the sender is off; the radio does the same.
const SILENT: Duration = Duration::from_millis(300);
/// The radio plays this much later, and drops the rest when switched off.
const TAIL: Duration = Duration::from_millis(80);
/// Sound that nobody has read is dropped after 200 ms.
const MAX_HEARD: usize = 10 * SAMPLES;
const RETRY: Duration = Duration::from_secs(2);
/// The program repeats the state of the transmitter twice a second.
const HUNG: Duration = Duration::from_secs(3);
/// The radio ends a transmission after 180 s, and says nothing.
pub const MAX_TIME: u64 = 175;

/// The address in a device name such as `USRP:12.152.116.66`; `None` inside
/// for any radio.
pub fn target(name: &str) -> Option<Result<Option<Ipv4Addr>, ()>> {
    let (kind, rest) = name.split_once(':')?;
    kind.eq_ignore_ascii_case("USRP").then(|| match rest.trim() {
        r if r.eq_ignore_ascii_case("auto") => Ok(None),
        r => r.parse().map(Some).map_err(drop),
    })
}

/// Our own address on the way to another one. Nothing is sent.
fn own_address(to: Ipv4Addr) -> Option<Ipv4Addr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((to, PORTS.0)).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(a) => Some(a),
        IpAddr::V6(_) => None,
    }
}

/// The way to a radio.
#[derive(Clone, Debug, PartialEq)]
struct Route {
    radio: Ipv4Addr,
    own: Ipv4Addr,
    /// The network adapter, where a socket can be tied to it.
    adapter: Option<String>,
}

/// A radio has 12.x.y.z and gives the computer 13.x.y.z, or has a fixed
/// address and gives the next one. The first belong to others on the Internet,
/// where nothing may go when there is no radio.
fn route(to: Option<Ipv4Addr>) -> Option<Route> {
    // Every such radio takes the way to this one.
    let own = own_address(to.unwrap_or(Ipv4Addr::new(12, 255, 255, 254)))?;
    let [net, a, b, c] = own.octets();
    let paired = (net == 13).then_some(Ipv4Addr::new(12, a, b, c));
    let radio = to.or(paired)?;
    if radio.is_loopback() {
        return Some(Route { radio, own, adapter: None });
    }
    let next = radio.is_private() && u32::from(own) == u32::from(radio) + 1;
    if paired != Some(radio) && !next {
        return None;
    }
    Some(Route { radio, own, adapter: adapter(own)? })
}

/// The network adapter with this address, if it can be a radio: one on USB.
#[cfg(target_os = "linux")]
fn adapter(own: Ipv4Addr) -> Option<Option<String>> {
    let name = adapter_name(own)?;
    let usb = std::fs::read_link(format!("/sys/class/net/{name}/device/subsystem")).is_ok_and(|p| p.ends_with("usb"));
    // Nothing on the loopback adapter leaves the computer.
    (usb || name == "lo").then_some(Some(name))
}

#[cfg(target_os = "linux")]
fn adapter_name(own: Ipv4Addr) -> Option<String> {
    let mut list = std::ptr::null_mut();
    // SAFETY: fills in a list that is freed below and not used after that.
    if unsafe { libc::getifaddrs(&raw mut list) } != 0 {
        return None;
    }
    let (mut at, mut found) = (list, None);
    while !at.is_null() && found.is_none() {
        // SAFETY: an entry of the list; its address is checked for null and has
        // the type that its family tells, and its name ends with a zero.
        unsafe {
            let e = &*at;
            if !e.ifa_addr.is_null() && i32::from((*e.ifa_addr).sa_family) == libc::AF_INET {
                let a = e.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
                if u32::from_be(a.sin_addr.s_addr) == u32::from(own) {
                    found = std::ffi::CStr::from_ptr(e.ifa_name).to_str().ok().map(String::from);
                }
            }
            at = e.ifa_next;
        }
    }
    // SAFETY: the list from above.
    unsafe { libc::freeifaddrs(list) };
    // An address may have a label such as "eth0:1".
    found.map(|n| n.split(':').next().unwrap_or_default().into())
}

/// Without tying it: Windows itself takes and sends packets only at the
/// adapter that has the address. A radio gives 13.x.y.z for the computer
/// alone, unlike the networks of others.
#[cfg(windows)]
fn adapter(own: Ipv4Addr) -> Option<Option<String>> {
    (own.octets()[0] != 13 || prefix(own) == Some(32)).then_some(None)
}

/// How many bits of an address of this computer are those of its network.
#[cfg(windows)]
fn prefix(own: Ipv4Addr) -> Option<u8> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetUnicastIpAddressTable, MIB_UNICASTIPADDRESS_TABLE};
    use windows_sys::Win32::Networking::WinSock::AF_INET;
    let mut table: *mut MIB_UNICASTIPADDRESS_TABLE = std::ptr::null_mut();
    // SAFETY: fills in a table with as many rows as it tells, freed after use.
    unsafe {
        if GetUnicastIpAddressTable(AF_INET, &raw mut table) != 0 || table.is_null() {
            return None;
        }
        let first = (&raw const (*table).Table).cast::<windows_sys::Win32::NetworkManagement::IpHelper::MIB_UNICASTIPADDRESS_ROW>();
        let rows = std::slice::from_raw_parts(first, (*table).NumEntries as usize);
        let found = rows.iter().find(|r| u32::from_be(r.Address.Ipv4.sin_addr.S_un.S_addr) == u32::from(own)).map(|r| r.OnLinkPrefixLength);
        FreeMibTable(table.cast());
        found
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn adapter(_: Ipv4Addr) -> Option<Option<String>> {
    None
}

/// Lets packets pass only through this adapter.
#[cfg(target_os = "linux")]
fn tie(s: &UdpSocket, adapter: &str) -> Result<(), Error> {
    use std::os::fd::AsRawFd;
    // SAFETY: an open socket and a name with its length.
    let r = unsafe {
        libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_BINDTODEVICE, adapter.as_ptr().cast(), adapter.len() as libc::socklen_t)
    };
    if r == 0 { Ok(()) } else { Err(Error::last_os_error()) }
}
#[cfg(not(target_os = "linux"))]
fn tie(_: &UdpSocket, _: &str) -> Result<(), Error> {
    Ok(())
}

/// Whether a radio is connected.
pub fn found() -> bool {
    route(None).is_some()
}

struct State {
    /// The radio with this address,
    to: Option<Ipv4Addr>,
    /// or any, when that one is not there.
    any: bool,
    socket: Option<Arc<UdpSocket>>,
    /// Why there is none; nothing while the first attempt is under way.
    error: Option<String>,
    closed: bool,
    heard: VecDeque<i16>,
    /// The squelch of the radio is open, as of the last packet.
    open: bool,
    last: Instant,
    last_seq: u32,
    play: VecDeque<i16>,
    /// When sound was last sent.
    sent: Option<Instant>,
    key: bool,
    /// When the program last said so.
    key_said: Instant,
}
impl State {
    fn route(&self) -> Option<Route> {
        self.to.and_then(|a| route(Some(a))).or_else(|| self.any.then(|| route(None)).flatten())
    }
    /// A program that hangs must not keep the transmitter on.
    fn on(&self) -> bool {
        self.key && !self.closed && self.key_said.elapsed() < HUNG
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn wait<'a>(&self, s: MutexGuard<'a, State>, t: Duration) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(s, t).unwrap_or_else(PoisonError::into_inner).0
    }
    fn wait_while<'a>(&self, s: MutexGuard<'a, State>, t: Duration, f: impl Fn(&State) -> bool) -> MutexGuard<'a, State> {
        self.changed.wait_timeout_while(s, t, |s| f(s)).unwrap_or_else(PoisonError::into_inner).0
    }
}

/// The connection to one radio, shared by sound card, PTT and COS. Dropping
/// the last one switches the transmitter off.
pub struct Link(Arc<Shared>);

static LINKS: Mutex<Vec<Weak<Link>>> = Mutex::new(Vec::new());

impl Link {
    pub fn get(to: Option<Ipv4Addr>) -> Arc<Self> {
        let mut all = LINKS.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|l| l.strong_count() > 0);
        let live: Vec<_> = all.iter().filter_map(Weak::upgrade).collect();
        // Only one can use a radio: "any" and an address mean the same one.
        let same = |l: &&Arc<Self>| l.0.lock().to == to;
        let other = |l: &&Arc<Self>| to.is_none() || l.0.lock().to.is_none();
        if let Some(l) = live.iter().find(same).or_else(|| live.iter().find(other)) {
            let mut s = l.0.lock();
            s.any |= to.is_none();
            s.to = s.to.or(to);
            drop(s);
            return l.clone();
        }
        let state = State {
            to,
            any: to.is_none(),
            socket: None,
            error: None,
            closed: false,
            heard: VecDeque::new(),
            open: false,
            last: Instant::now(),
            last_seq: 0,
            play: VecDeque::new(),
            sent: None,
            key: false,
            key_said: Instant::now(),
        };
        let shared = Arc::new(Shared { state: Mutex::new(state), changed: Condvar::new() });
        let (a, b) = (shared.clone(), shared.clone());
        std::thread::spawn(move || receive(&a));
        std::thread::spawn(move || send(&b));
        let l = Arc::new(Self(shared));
        all.push(Arc::downgrade(&l));
        l
    }
    /// Switches the transmitter of the radio.
    pub fn key(&self, on: bool) -> Result<(), Error> {
        let mut s = self.0.lock();
        (s.key, s.key_said) = (on, Instant::now());
        self.0.changed.notify_all();
        ready(&s)
    }
    /// Whether the radio receives a signal.
    pub fn signal(&self) -> Result<bool, Error> {
        let s = self.0.lock();
        ready(&s).map(|()| s.open && s.last.elapsed() < SILENT)
    }
}
impl Drop for Link {
    fn drop(&mut self) {
        self.0.lock().closed = true;
        self.0.changed.notify_all();
    }
}

fn ready(s: &State) -> Result<(), Error> {
    match &s.error {
        Some(e) if s.socket.is_none() => Err(Error::new(ErrorKind::NotConnected, e.clone())),
        _ => Ok(()),
    }
}

const ABSENT: &str = "The radio is not connected, or not in its USB network mode";

fn dial(to: Option<&Route>) -> Result<UdpSocket, String> {
    let to = to.ok_or(ABSENT)?;
    let mut tries = 0;
    let s = loop {
        match UdpSocket::bind((to.own, PORTS.1)) {
            // A connection that has just ended may still have it.
            Err(e) if e.kind() == ErrorKind::AddrInUse && tries < 25 => tries += 1,
            Err(e) if e.kind() == ErrorKind::AddrInUse => {
                return Err(format!("Another program already uses the radio (UDP port {})", PORTS.1));
            }
            r => break r.map_err(|e| e.to_string())?,
        }
        std::thread::sleep(FRAME);
    };
    // From now on only packets from there arrive.
    to.adapter.as_ref().map_or(Ok(()), |a| tie(&s, a))
        .and_then(|()| s.connect((to.radio, PORTS.0)))
        .and_then(|()| s.set_read_timeout(Some(Duration::from_millis(200))))
        .and_then(|()| s.set_write_timeout(Some(FRAME)))
        .map_err(|e| e.to_string())?;
    Ok(s)
}

fn receive(shared: &Shared) {
    loop {
        let to = shared.lock().route();
        let r = dial(to.as_ref());
        let mut s = shared.lock();
        if s.closed {
            return;
        }
        let error = match r {
            Ok(socket) => {
                let socket = Arc::new(socket);
                s.socket = Some(socket.clone());
                shared.changed.notify_all();
                drop(s);
                let e = listen(shared, &socket, to.as_ref());
                s = shared.lock();
                e
            }
            Err(e) => e,
        };
        if s.closed {
            // The sender still needs the socket to switch the radio off.
            return;
        }
        s.socket = None;
        s.open = false;
        s.error = Some(error);
        shared.changed.notify_all();
        s = shared.wait_while(s, RETRY, |s| !s.closed);
        if s.closed {
            return;
        }
    }
}

/// Takes packets until the radio is gone; returns the reason.
fn listen(shared: &Shared, socket: &UdpSocket, to: Option<&Route>) -> String {
    let mut buf = [0; 1024];
    let mut checked = Instant::now();
    loop {
        match socket.recv(&mut buf) {
            Ok(n) => {
                if let Some(p) = Packet::parse(&buf[..n]) {
                    heard(&mut shared.lock(), p);
                    shared.changed.notify_all();
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            // The answer of a radio on which nobody listens there.
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::ConnectionReset) => {
                return "The firmware of the radio does not offer its sound (audio linking, USRP)".into();
            }
            Err(e) => return e.to_string(),
        }
        if shared.lock().closed {
            return String::new();
        }
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            let now = shared.lock().route();
            if now.as_ref() != to {
                return ABSENT.into();
            }
        }
    }
}

fn heard(s: &mut State, p: Packet) {
    let quiet = s.last.elapsed() > SILENT;
    // Late or twice.
    if !quiet && s.last_seq.wrapping_sub(p.seq) < 32 {
        return;
    }
    (s.last, s.last_seq, s.open) = (Instant::now(), p.seq, p.on);
    if p.on {
        s.heard.extend(p.sound);
        let over = s.heard.len().saturating_sub(MAX_HEARD);
        s.heard.drain(..over);
    }
}

struct Packet {
    seq: u32,
    on: bool,
    sound: Vec<i16>,
}

impl Packet {
    fn parse(b: &[u8]) -> Option<Self> {
        let word = |i: usize| Some(u32::from_be_bytes(b.get(4 * i..4 * i + 4)?.try_into().ok()?));
        let data = b.get(HEADER..)?;
        if !b.starts_with(b"USRP") || word(5)? != 0 || data.len() != 2 * SAMPLES {
            return None;
        }
        let sound = data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        Some(Self { seq: word(1)?, on: word(3)? != 0, sound })
    }
    fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(HEADER + 2 * SAMPLES);
        b.extend(b"USRP");
        for w in [self.seq, 0, self.on.into(), 0, 0, 0, 0] {
            b.extend(w.to_be_bytes());
        }
        b.extend(self.sound.iter().flat_map(|v| v.to_le_bytes()));
        b
    }
}

/// Sends sound at the pace of real time, and silence while the transmitter is
/// on without any: the radio switches it off when nothing comes.
fn send(shared: &Shared) {
    let mut seq = 0u32;
    let mut keyed = false;
    let mut due = Instant::now();
    let mut greeted: Option<Instant> = None;
    let mut s = shared.lock();
    loop {
        let (socket, on, closed) = (s.socket.clone(), s.on(), s.closed);
        let now = Instant::now();
        let mut out = Vec::new();
        if keyed && !on {
            // Twice, should one get lost.
            out = vec![(false, vec![0; SAMPLES]); 2];
            keyed = false;
        } else if closed {
            return;
        } else if !on && s.play.is_empty() {
            due = now;
            // Shows the radio where to send its sound, and us whether it listens.
            if socket.is_none() {
                greeted = None;
            } else if greeted.is_none_or(|t| now - t > Duration::from_secs(5)) {
                greeted = Some(now);
                out.push((false, vec![0; SAMPLES]));
            }
            if out.is_empty() {
                s = shared.wait(s, Duration::from_secs(1));
                continue;
            }
        } else if now < due {
            drop(s);
            std::thread::sleep(due - now);
            s = shared.lock();
            continue;
        } else {
            let n = s.play.len().min(SAMPLES);
            if n > 0 {
                s.sent = Some(now);
            }
            let mut sound: Vec<i16> = s.play.drain(..n).collect();
            sound.resize(SAMPLES, 0);
            if on {
                out.push((true, sound));
                keyed = true;
            }
            shared.changed.notify_all();
            due = if now - due > 5 * FRAME { now + FRAME } else { due + FRAME };
        }
        // Sending may take time, which must not hold up the others.
        drop(s);
        for (on, sound) in out {
            if let Some(k) = &socket {
                let _ = k.send(&Packet { seq, on, sound }.encode());
            }
            seq = seq.wrapping_add(1);
        }
        s = shared.lock();
    }
}

/// The radio in place of a sound card.
pub struct Card {
    link: Arc<Link>,
    channels: usize,
    /// Samples that may wait to be played.
    room: usize,
    /// Until when the sound read so far lasts.
    due: Instant,
}

impl Card {
    pub fn open(to: Option<Ipv4Addr>, capture: bool, channels: u32, ms: u32) -> Result<Self, OpenError> {
        let link = Link::get(to);
        let mut s = link.0.wait_while(link.0.lock(), Duration::from_secs(1), |s| s.socket.is_none() && s.error.is_none());
        if s.socket.is_none() {
            return Err(OpenError::NotFound);
        }
        if capture {
            s.heard.clear();
        } else {
            s.play.clear();
        }
        drop(s);
        let room = (ms * RATE / 1000) as usize;
        Ok(Self { link, channels: channels.max(1) as usize, room, due: Instant::now() })
    }

    /// The radio sends nothing while it is quiet: silence fills the time.
    pub fn read(&mut self, to: &mut [i16]) -> Result<usize, Fault> {
        let shared = &self.link.0;
        let mut s = shared.lock();
        loop {
            if s.socket.is_none() {
                return Err(Fault { text: None, lost: true });
            }
            let now = Instant::now();
            let time = |n: usize| Duration::from_micros(n as u64 * 125);
            if !s.heard.is_empty() {
                let n = s.heard.len().min(to.len());
                to.iter_mut().zip(s.heard.drain(..n)).for_each(|(t, v)| *t = v);
                self.due = self.due.max(now) + time(n);
                return Ok(n);
            }
            // During a signal the next packet may be a little late.
            let patience = if s.open && s.last.elapsed() < SILENT { 3 * FRAME } else { Duration::ZERO };
            if now >= self.due + patience {
                let n = SAMPLES.min(to.len());
                to[..n].fill(0);
                self.due = now.min(self.due + patience) + time(n);
                return Ok(n);
            }
            s = shared.wait(s, self.due + patience - now);
        }
    }

    pub fn write(&mut self, from: &[i16]) -> Result<usize, String> {
        let shared = &self.link.0;
        let mut s = shared.lock();
        if s.socket.is_none() {
            return Err(s.error.clone().unwrap_or_default());
        }
        if s.play.len() >= self.room {
            s = shared.wait(s, Duration::from_millis(50));
        }
        let n = self.room.saturating_sub(s.play.len()).min(from.len() / self.channels);
        s.play.extend(from.iter().step_by(self.channels).take(n));
        shared.changed.notify_all();
        Ok(n * self.channels)
    }

    /// Samples still to be heard.
    pub fn left(&self) -> i64 {
        let s = self.link.0.lock();
        let tail = s.sent.map_or(Duration::ZERO, |t| TAIL.saturating_sub(t.elapsed()));
        s.play.len() as i64 + tail.as_millis() as i64 * i64::from(RATE) / 1000
    }

    pub fn stop(&mut self) {
        self.link.0.lock().play.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(target("USRP:auto"), Some(Ok(None)));
        assert_eq!(target("usrp:12.1.2.3"), Some(Ok(Some(Ipv4Addr::new(12, 1, 2, 3)))));
        assert_eq!(target("USRP:nobody"), Some(Err(())));
        assert_eq!(target("ALSA:default"), None);
    }

    #[test]
    fn nothing_goes_to_the_internet() {
        // Without such a radio on this computer these are somebody else's.
        if !found() {
            assert_eq!(route(Some(Ipv4Addr::new(12, 152, 116, 66))), None);
        }
        assert_eq!(route(Some(Ipv4Addr::new(8, 8, 8, 8))), None);
        // Nor to a device of the local network.
        assert_eq!(route(Some(Ipv4Addr::new(192, 168, 255, 77))), None);
    }

    #[test]
    fn packets() {
        let p = Packet { seq: 7, on: true, sound: (0..160).map(|i| i * 100 - 3000).collect() };
        let b = p.encode();
        assert_eq!((b.len(), &b[..8], b[15]), (352, &b"USRP\0\0\0\x07"[..], 1));
        assert_eq!(b[32..34], (-3000i16).to_le_bytes());
        let q = Packet::parse(&b).unwrap();
        assert_eq!((q.seq, q.on, q.sound), (7, true, p.sound));
        assert!(Packet::parse(&b[..351]).is_none() && Packet::parse(b"USRP").is_none() && Packet::parse(&[]).is_none());
    }

    #[test]
    fn talks_with_a_radio() {
        let at = Ipv4Addr::new(127, 0, 0, 3);
        // Systems without such an address cannot run this.
        let Ok(radio) = UdpSocket::bind((at, PORTS.0)) else { return };
        radio.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut buf = [0; 1024];
        let mut next = || {
            let (n, from) = radio.recv_from(&mut buf).unwrap();
            (Packet::parse(&buf[..n]).unwrap(), from)
        };
        let mut card = Card::open(Some(at), true, 1, 100).ok().unwrap();
        let link = Link::get(Some(at));
        let (hello, from) = next();
        assert!(!hello.on && from.port() == PORTS.1);
        // Quiet: silence at the pace of real time.
        let (start, mut to) = (Instant::now(), [1; 320]);
        let n: usize = (0..10).map(|_| card.read(&mut to).ok().unwrap()).sum();
        assert!(n == 1600 && to[..160] == [0; 160] && start.elapsed() > Duration::from_millis(150));
        assert!(!link.signal().unwrap());
        // A signal, and one packet twice.
        for seq in [1, 2, 2, 3] {
            radio.send_to(&Packet { seq, on: true, sound: vec![seq as i16; 160] }.encode(), from).unwrap();
        }
        let mut got: Vec<i16> = Vec::new();
        while got.len() < 480 {
            let n = card.read(&mut to).ok().unwrap();
            got.extend(to[..n].iter().filter(|v| **v != 0));
        }
        assert_eq!(got, [[1; 160], [2; 160], [3; 160]].concat());
        assert!(link.signal().unwrap());
        std::thread::sleep(SILENT);
        assert!(!link.signal().unwrap());
        // Transmitting: silence until there is sound, and off at the end.
        let mut out = Card::open(Some(at), false, 2, 100).ok().unwrap();
        link.key(true).unwrap();
        let p = loop {
            let (p, _) = next();
            if p.on {
                break p;
            }
        };
        assert_eq!(p.sound, [0; 160]);
        assert_eq!(out.write(&[5, 9].repeat(160)).unwrap(), 320);
        while next().0.sound != [5; 160] {}
        assert!(out.left() > 0);
        std::thread::sleep(TAIL);
        assert_eq!(out.left(), 0);
        // The same radio under its other name; and opened again at once.
        assert!(Arc::ptr_eq(&link, &Link::get(None)));
        drop((card, out, link));
        let link = Link::get(Some(at));
        drop(Card::open(Some(at), false, 1, 100).ok().unwrap());
        // A program that hangs says nothing more.
        link.key(true).unwrap();
        let start = Instant::now();
        while start.elapsed() < HUNG - SILENT {
            next();
        }
        assert!(next().0.on);
        while next().0.on {}
        assert!(start.elapsed() < HUNG + SILENT);
        link.key(true).unwrap();
        while !next().0.on {}
        drop(link);
        while next().0.on {}
    }
}
