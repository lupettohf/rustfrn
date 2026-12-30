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

/// The address of the radio and ours. A radio has 12.x.y.z and gives the
/// computer 13.x.y.z. Those belong to others on the Internet, where nothing may
/// go once the radio is unplugged.
fn addresses(to: Option<Ipv4Addr>) -> Option<(Ipv4Addr, Ipv4Addr)> {
    // Every such radio takes the way to this one.
    let own = own_address(to.unwrap_or(Ipv4Addr::new(12, 255, 255, 254)))?;
    let [net, a, b, c] = own.octets();
    let paired = (net == 13).then_some(Ipv4Addr::new(12, a, b, c));
    match to {
        None => paired.map(|r| (r, own)),
        Some(r) if paired == Some(r) || r.is_private() || r.is_loopback() || r.is_link_local() => Some((r, own)),
        Some(_) => None,
    }
}

/// Whether a radio is connected.
pub fn found() -> bool {
    addresses(None).is_some()
}

struct State {
    socket: Option<Arc<UdpSocket>>,
    /// Why there is none.
    error: String,
    tried: bool,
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
}

/// The connection to one radio, shared by sound card, PTT and COS. Dropping
/// the last one switches the transmitter off.
pub struct Link(Arc<Shared>);

type Known = Vec<(Option<Ipv4Addr>, Weak<Link>)>;
static LINKS: Mutex<Known> = Mutex::new(Vec::new());

impl Link {
    pub fn get(to: Option<Ipv4Addr>) -> Arc<Self> {
        let mut all = LINKS.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|(_, l)| l.strong_count() > 0);
        if let Some(l) = all.iter().find(|(t, _)| *t == to).and_then(|(_, l)| l.upgrade()) {
            return l;
        }
        let state = State {
            socket: None,
            error: String::new(),
            tried: false,
            closed: false,
            heard: VecDeque::new(),
            open: false,
            last: Instant::now(),
            last_seq: 0,
            play: VecDeque::new(),
            sent: None,
            key: false,
        };
        let shared = Arc::new(Shared { state: Mutex::new(state), changed: Condvar::new() });
        let (a, b) = (shared.clone(), shared.clone());
        std::thread::spawn(move || receive(&a, to));
        std::thread::spawn(move || send(&b));
        let l = Arc::new(Self(shared));
        all.push((to, Arc::downgrade(&l)));
        l
    }
    /// Switches the transmitter of the radio.
    pub fn key(&self, on: bool) -> Result<(), Error> {
        let mut s = self.0.lock();
        if s.key != on {
            s.key = on;
            self.0.changed.notify_all();
        }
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
    // Not a fault while the first attempt is under way.
    if s.socket.is_some() || !s.tried { Ok(()) } else { Err(Error::new(ErrorKind::NotConnected, s.error.clone())) }
}

fn dial(to: Option<Ipv4Addr>) -> Result<UdpSocket, String> {
    let (radio, own) = addresses(to).ok_or("The radio is not connected, or not in its USB network mode")?;
    let s = UdpSocket::bind((own, PORTS.1)).map_err(|e| match e.kind() {
        ErrorKind::AddrInUse => format!("Another program already uses the radio (UDP port {})", PORTS.1),
        _ => e.to_string(),
    })?;
    // From now on only packets from there arrive.
    s.connect((radio, PORTS.0)).and_then(|()| s.set_read_timeout(Some(Duration::from_millis(200)))).map_err(|e| e.to_string())?;
    Ok(s)
}

fn receive(shared: &Shared, to: Option<Ipv4Addr>) {
    loop {
        let r = dial(to);
        let mut s = shared.lock();
        s.tried = true;
        if s.closed {
            return;
        }
        let error = match r {
            Ok(socket) => {
                let socket = Arc::new(socket);
                s.socket = Some(socket.clone());
                shared.changed.notify_all();
                drop(s);
                let e = listen(shared, &socket, to);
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
        s.error = error;
        shared.changed.notify_all();
        let end = Instant::now() + RETRY;
        while !s.closed && Instant::now() < end {
            s = shared.wait(s, end.saturating_duration_since(Instant::now()));
        }
        if s.closed {
            return;
        }
    }
}

/// Takes packets until the radio is gone; returns the reason.
fn listen(shared: &Shared, socket: &UdpSocket, to: Option<Ipv4Addr>) -> String {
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
            let own = socket.local_addr().map(|a| a.ip());
            if addresses(to).is_none_or(|(_, a)| own.as_ref().ok() != Some(&IpAddr::V4(a))) {
                return "The radio is not connected, or not in its USB network mode".into();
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
        let socket = s.socket.clone();
        let mut put = |on: bool, sound: Vec<i16>| {
            if let Some(k) = &socket {
                let _ = k.send(&Packet { seq, on, sound }.encode());
            }
            seq = seq.wrapping_add(1);
        };
        let on = s.key && !s.closed;
        if keyed && !on {
            // Twice, should one get lost.
            put(false, vec![0; SAMPLES]);
            put(false, vec![0; SAMPLES]);
            keyed = false;
        }
        if s.closed {
            return;
        }
        let now = Instant::now();
        if !on && s.play.is_empty() {
            // Shows the radio where to send its sound, and us whether it listens.
            if socket.is_none() {
                greeted = None;
            } else if greeted.is_none_or(|t| now - t > Duration::from_secs(5)) {
                greeted = Some(now);
                put(false, vec![0; SAMPLES]);
            }
            due = now;
            s = shared.wait(s, Duration::from_secs(1));
            continue;
        }
        if now < due {
            drop(s);
            std::thread::sleep(due - now);
            s = shared.lock();
            continue;
        }
        let n = s.play.len().min(SAMPLES);
        if n > 0 {
            s.sent = Some(now);
        }
        let mut sound: Vec<i16> = s.play.drain(..n).collect();
        sound.resize(SAMPLES, 0);
        if on {
            put(true, sound);
            keyed = true;
        }
        shared.changed.notify_all();
        due = if now - due > 5 * FRAME { now + FRAME } else { due + FRAME };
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
        let end = Instant::now() + Duration::from_secs(1);
        let mut s = link.0.lock();
        while !s.tried && Instant::now() < end {
            s = link.0.wait(s, Duration::from_millis(100));
        }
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
            return Err(s.error.clone());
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
            assert_eq!(addresses(Some(Ipv4Addr::new(12, 152, 116, 66))), None);
        }
        assert_eq!(addresses(Some(Ipv4Addr::new(8, 8, 8, 8))), None);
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
        drop((card, out));
        drop(link);
        while next().0.on {}
    }
}
