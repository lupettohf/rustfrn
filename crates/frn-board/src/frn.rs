//! The connection to the FRN server: login, reconnecting, lists and voice.
use crate::settings::{Key, Settings};
use frn_common::{
    chan::Args,
    gsm::BLOCK_BYTES,
    proto::{self, clean, flag, hex2, tag, Hello},
    value::ascii_host,
};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs},
    sync::{
        mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender},
        Arc, Condvar, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

const VERSION: &str = "2014004";
/// Voice travels in pieces of 200 ms.
pub const VOICE: usize = 5 * BLOCK_BYTES;
/// The page shows so many people at most; longer lists do not fit into memory.
const MAX_PEOPLE: usize = 100;
/// Longest name of somebody, or of a room, in bytes. Together with the other
/// limits this is what a server can make us remember.
const MAX_NAME: usize = 64;
const MAX_ROOMS: usize = 100;
const MAX_LINE: usize = 2048;
const MAX_ITEMS: usize = 10_000;
/// Failed attempts before the other server is tried.
const ATTEMPTS: u32 = 3;
const SILENCE: Duration = Duration::from_secs(10);
const PROBE_EVERY: Duration = Duration::from_secs(300);
/// Threads on the board have little memory each.
const STACK: usize = 7 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Online,
    Offline,
    /// The room is quiet.
    Idle,
    /// We may talk.
    Approved,
    Sound { who: String, voice: Box<[u8; VOICE]> },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Person {
    pub callsign: String,
    pub city: String,
}

#[derive(Debug, Clone, Default)]
pub struct State {
    pub online: bool,
    /// Why there is no connection.
    pub trouble: &'static str,
    pub server: String,
    pub on_backup: bool,
    /// The main server works again while we are on the other one.
    pub main_is_back: bool,
    pub room: String,
    /// All people; `people` may be shorter.
    pub count: usize,
    pub people: Vec<Person>,
    pub rooms: Vec<String>,
    /// Backup server named by the server.
    pub backup: Option<(String, u16)>,
}

/// What the connection is made with.
struct Want {
    settings: Settings,
    room: String,
    /// Counts changes, so that old connections notice.
    turn: u32,
    stop: bool,
}

pub struct Link {
    want: Mutex<Want>,
    changed: Condvar,
    state: Mutex<State>,
    out: Mutex<Option<(SyncSender<Vec<u8>>, Shared)>>,
    /// The connection attempt for which a thread looks after the main server.
    probing: Mutex<Option<u32>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn thread(name: &str, stack: usize, f: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new().name(name.into()).stack_size(stack).spawn(f).map(drop)
}

impl Link {
    pub fn new(settings: Settings) -> Self {
        let room = settings.text(Key::Room).to_owned();
        Self {
            want: Mutex::new(Want { settings, room, turn: 0, stop: false }),
            changed: Condvar::new(),
            state: Mutex::default(),
            out: Mutex::default(),
            probing: Mutex::default(),
        }
    }
    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
    fn change(&self, f: impl FnOnce(&mut Want)) {
        let mut w = lock(&self.want);
        f(&mut w);
        w.turn = w.turn.wrapping_add(1);
        self.changed.notify_all();
        drop(w);
        self.hang_up();
    }
    /// Connects anew with other settings.
    pub fn configure(&self, settings: Settings) {
        self.change(|w| {
            w.room = settings.text(Key::Room).to_owned();
            w.settings = settings;
        });
    }
    pub fn enter(&self, room: &str) {
        self.change(|w| w.room = room.to_owned());
    }
    pub fn room(&self) -> String {
        lock(&self.want).room.clone()
    }
    pub fn reconnect(&self) {
        self.change(|_| ());
    }
    pub fn stop(&self) {
        self.change(|w| w.stop = true);
    }
    fn hang_up(&self) {
        if let Some((_, s)) = lock(&self.out).take() {
            let _ = s.0.shutdown(Shutdown::Both);
        }
    }
    /// Never waits: a connection that cannot keep up with voice is useless.
    pub fn send(&self, b: Vec<u8>) {
        let full = lock(&self.out).as_ref().is_some_and(|(tx, _)| tx.try_send(b).is_err());
        if full {
            self.hang_up();
        }
    }
    fn turn(&self) -> u32 {
        lock(&self.want).turn
    }
    /// Waits, but not longer than until something changes.
    fn pause(&self, turn: u32, time: Duration) {
        let w = lock(&self.want);
        drop(self.changed.wait_timeout_while(w, time, |w| w.turn == turn && !w.stop));
    }

    /// Stays connected until `stop`.
    pub fn run(self: &Arc<Self>, events: &SyncSender<Event>) {
        let (mut on_backup, mut failed, mut last_turn) = (false, 0, None);
        loop {
            let (settings, room, turn) = {
                let w = lock(&self.want);
                if w.stop {
                    return;
                }
                (w.settings.clone(), w.room.clone(), w.turn)
            };
            if last_turn.replace(turn) != Some(turn) {
                (on_backup, failed) = (false, 0);
            }
            let backup = backup_of(&settings);
            on_backup &= backup.is_some();
            let main = (settings.text(Key::Host).to_owned(), settings.number(Key::Port) as u16);
            let target = backup.filter(|_| on_backup).unwrap_or(main.clone());
            let r = if ["host", "email", "password", "callsign", "country", "city"].iter().any(|k| settings.by_name(k).is_empty()) {
                Err(Trouble { text: "Server or account are not set up", wait: 3600 })
            } else {
                login(&settings, &target, &room)
            };
            let trouble = match r {
                Ok((stream, reader, info)) => {
                    failed = 0;
                    let end = self.connected(stream, reader, info, &target, on_backup, turn, &main, events);
                    let _ = events.send(Event::Offline);
                    end
                }
                Err(t) => {
                    failed += 1;
                    if failed >= ATTEMPTS {
                        (on_backup, failed) = (!on_backup, 0);
                    }
                    t
                }
            };
            *self.state() = State { trouble: trouble.text, ..State::default() };
            if self.turn() == turn {
                self.pause(turn, Duration::from_secs(trouble.wait));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn connected(
        self: &Arc<Self>, stream: Shared, reader: Reader, info: Info, target: &(String, u16), on_backup: bool, turn: u32,
        main: &(String, u16), events: &SyncSender<Event>,
    ) -> Trouble {
        let broken = Trouble { text: "The connection was lost", wait: 5 };
        let (tx, rx) = sync_channel::<Vec<u8>>(16);
        let writer = stream.clone();
        if thread("frn-send", STACK, move || write(writer, &rx)).is_err() {
            return broken;
        }
        *lock(&self.out) = Some((tx, stream));
        if self.turn() != turn {
            // Changed while we were logging in.
            self.hang_up();
            return broken;
        }
        // The backup server may name the main one, which is down now.
        let backup = info.backup.filter(|_| !on_backup);
        if let Some((host, port)) = &backup {
            lock(&self.want).settings.set(Key::Learned, &format!("{host}:{port}"));
        }
        *self.state() = State {
            online: true,
            server: target.0.clone(),
            on_backup,
            room: info.room,
            backup,
            ..State::default()
        };
        // One is enough, also when the connection breaks again and again.
        if on_backup && lock(&self.probing).replace(turn) != Some(turn) {
            let (link, main) = (self.clone(), main.clone());
            let run = move || {
                link.probe(&main, turn);
                let mut p = lock(&link.probing);
                if *p == Some(turn) {
                    *p = None;
                }
            };
            // Without this thread we just stay longer on the backup server.
            if thread("frn-probe", STACK, run).is_err() {
                *lock(&self.probing) = None;
            }
        }
        let mut incoming = Incoming { r: reader, link: self };
        let _ = events.send(Event::Online);
        let mut messages = 0u32;
        while let Ok(e) = incoming.next() {
            // A server that floods us must not take all the time of the chip.
            messages = messages.wrapping_add(1);
            if messages.is_multiple_of(32) {
                std::thread::sleep(Duration::from_millis(1));
            }
            if let Some(e) = e {
                if events.send(e).is_err() {
                    break;
                }
            }
        }
        self.hang_up();
        broken
    }

    fn probe(&self, main: &(String, u16), turn: u32) {
        loop {
            self.pause(turn, PROBE_EVERY);
            if self.turn() != turn || !self.state().on_backup {
                return;
            }
            if alive(main) {
                self.state().main_is_back = true;
                return;
            }
        }
    }
}

/// The backup server of the settings, or the one the server told us.
fn backup_of(s: &Settings) -> Option<(String, u16)> {
    let own = s.text(Key::BackupHost);
    if !own.is_empty() {
        return Some((own.to_owned(), s.number(Key::BackupPort) as u16));
    }
    let (host, port) = s.text(Key::Learned).rsplit_once(':').filter(|_| s.on(Key::BackupLearn))?;
    Some((host.to_owned(), port.parse().ok()?))
}

struct Trouble {
    text: &'static str,
    /// Seconds until the next attempt.
    wait: u64,
}

struct Info {
    room: String,
    backup: Option<(String, u16)>,
}

/// The network of the ESP32 cannot duplicate a socket, so its users share it.
#[derive(Clone)]
struct Shared(Arc<TcpStream>);
impl Read for Shared {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(b)
    }
}
impl Write for Shared {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        (&*self.0).write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

type Reader = BufReader<Shared>;

fn write(mut s: Shared, rx: &Receiver<Vec<u8>>) {
    loop {
        let b = match rx.recv_timeout(Duration::from_millis(450)) {
            Ok(b) => b,
            // The server wants to hear from us all the time.
            Err(RecvTimeoutError::Timeout) => b"P\r\n".to_vec(),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if s.write_all(&b).is_err() {
            break;
        }
    }
    let _ = s.0.shutdown(Shutdown::Both);
}

fn dial(to: &(String, u16)) -> Result<TcpStream, &'static str> {
    const UNKNOWN: &str = "The name of the server is unknown";
    let host = ascii_host(&to.0).ok_or(UNKNOWN)?;
    let mut l: Vec<SocketAddr> = (host, to.1).to_socket_addrs().map_err(|_| UNKNOWN)?.collect();
    l.sort_by_key(SocketAddr::is_ipv6);
    let s = l.iter().take(3).find_map(|a| TcpStream::connect_timeout(a, Duration::from_secs(8)).ok());
    let s = s.ok_or("The server does not answer")?;
    let _ = s.set_nodelay(true);
    let set = s.set_read_timeout(Some(SILENCE)).and_then(|()| s.set_write_timeout(Some(SILENCE)));
    set.map(|()| s).map_err(|_| "The server does not answer")
}

/// Without a table of character sets, old servers get Western letters only.
fn latin(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()
}
fn text(b: &[u8]) -> String {
    clean(&std::str::from_utf8(b).map_or_else(|_| b.iter().map(|b| char::from(*b)).collect(), str::to_owned))
}

fn cut(mut s: String) -> String {
    let end = (0..=s.len().min(MAX_NAME)).rev().find(|i| s.is_char_boundary(*i));
    s.truncate(end.unwrap_or(0));
    s.shrink_to_fit();
    s
}

fn read_line(r: &mut Reader, end: Option<Instant>) -> io::Result<Vec<u8>> {
    let mut l = Vec::new();
    loop {
        if end.is_some_and(|t| Instant::now() > t) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let b = r.fill_buf()?;
        if b.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let at = b.iter().position(|c| *c == b'\n');
        let n = at.unwrap_or(b.len());
        // The rest of an overlong line is dropped, its beginning is enough.
        let room = MAX_LINE - l.len();
        l.extend_from_slice(&b[..n.min(room)]);
        r.consume(n + usize::from(at.is_some()));
        if at.is_some() {
            if l.last() == Some(&b'\r') {
                l.pop();
            }
            return Ok(l);
        }
    }
}

fn login(s: &Settings, to: &(String, u16), room: &str) -> Result<(Shared, Reader, Info), Trouble> {
    let failed = |text| Trouble { text, wait: 10 };
    let band = s.band_text();
    let hello = Hello {
        version: VERSION,
        email: s.text(Key::Email),
        password: s.text(Key::Password),
        callsign: s.text(Key::Callsign),
        client_type: match s.text(Key::ClientType) {
            "Crosslink" => 0,
            "PC Only" => 2,
            _ => 1,
        },
        band: &band,
        description: s.text(Key::Description),
        country: s.text(Key::Country),
        city: s.text(Key::City),
        network: room,
        build: None,
        flags: flag::DIFF | flag::UTF8 | flag::NO_MESSAGES,
    }
    .encode(latin);
    let mut w = Shared(Arc::new(dial(to).map_err(failed)?));
    let lost = |_: io::Error| failed("The server closed the connection");
    w.write_all(&hello).map_err(lost)?;
    let mut r = BufReader::with_capacity(1500, w.clone());
    let end = Some(Instant::now() + Duration::from_secs(30));
    read_line(&mut r, end).map_err(lost)?;
    let l = read_line(&mut r, end).map_err(lost)?;
    match tag(&l, "AL") {
        // Repeating a wrong password quickly looks like an attack.
        Some(b"WRONG") => return Err(Trouble { text: "The server refuses the e-mail address or password", wait: 120 }),
        Some(b"BLOCK") => return Err(Trouble { text: "The server blocks this account, or the room is full", wait: 60 }),
        Some(b"DUPL") => return Err(Trouble { text: "This account is already connected", wait: 30 }),
        Some(b"ERROR") | None => return Err(failed("The server gave no valid answer")),
        _ => {}
    }
    let number = |k| std::str::from_utf8(tag(&l, k)?).ok()?.trim().parse::<i64>().ok();
    let mut o = Vec::new();
    if proto::wants_answer(number("SV").unwrap_or(0)) {
        let kp = tag(&l, "KP").and_then(proto::kp_answer).ok_or(failed("The server gave no valid answer"))?;
        o.extend(format!("{kp}\r\n").bytes());
    }
    o.extend(b"RX0\r\n");
    w.write_all(&o).map_err(lost)?;
    let host = tag(&l, "BN").map(text).unwrap_or_default();
    let usable = !host.is_empty() && host.len() <= 100 && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b));
    let port = number("BP").and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0 && usable);
    let room = tag(&l, "NT").map_or_else(|| room.to_owned(), |t| cut(text(t)));
    Ok((w, r, Info { room, backup: port.map(|p| (host, p)) }))
}

/// Asks a server for a sign of life without logging in.
fn alive(to: &(String, u16)) -> bool {
    let ask = || -> Option<bool> {
        let mut s = dial(to).ok()?;
        s.write_all(b"CT:<VX>2014004</VX><EA>@</EA><PW></PW><ON></ON><CL>2</CL><BC>PC Only</BC><DS></DS><NN></NN><CT></CT><NT></NT>\r\n").ok()?;
        let mut r = BufReader::with_capacity(512, Shared(Arc::new(s)));
        let end = Some(Instant::now() + SILENCE);
        read_line(&mut r, end).ok()?;
        Some(tag(&read_line(&mut r, end).ok()?, "AL").is_some())
    };
    ask() == Some(true)
}

fn person(line: &[u8]) -> Person {
    let short = |b: &[u8]| cut(text(b));
    if line.first() == Some(&b'<') {
        let t = |k| tag(line, k).map(short).unwrap_or_default();
        return Person { callsign: t("ON"), city: t("CT") };
    }
    let mut p = Person::default();
    let mut a = Args(line.get(2..).unwrap_or_default());
    while let (Some(t), Some(v)) = (a.byte(), a.bytes()) {
        match t {
            b'2' => p.callsign = short(v),
            b'6' => p.city = short(v),
            _ => {}
        }
    }
    p
}

/// Changes the list the way the server says. Only its beginning is kept, so
/// positions after that are only counted.
fn edit(s: &mut State, line: &[u8]) -> Option<()> {
    let at = usize::from(hex2(line)?) << 8 | usize::from(hex2(line.get(2..)?)?);
    let rest = line.get(5..)?;
    let kept = s.people.len();
    match line[4] {
        b'+' if at <= s.count => {
            s.count += 1;
            if at <= kept && at < MAX_PEOPLE {
                s.people.insert(at, person(rest));
                s.people.truncate(MAX_PEOPLE);
            }
        }
        b'=' if at < kept => s.people[at] = person(rest),
        b'-' => {
            let n: usize = std::str::from_utf8(rest).ok()?.trim().parse().ok()?;
            if at.checked_add(n)? > s.count {
                return None;
            }
            s.count -= n;
            s.people.drain(at.min(kept)..(at + n).min(kept));
        }
        b'=' | b'*' if at < s.count => {}
        _ => return None,
    }
    Some(())
}

struct Incoming<'a> {
    r: Reader,
    link: &'a Link,
}

impl Incoming<'_> {
    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut b = [0; N];
        self.r.read_exact(&mut b)?;
        Ok(b)
    }
    fn lines(&mut self, mut f: impl FnMut(Vec<u8>)) -> io::Result<usize> {
        let n = self.count()?;
        for _ in 0..n {
            f(read_line(&mut self.r, None)?);
        }
        Ok(n)
    }
    fn count(&mut self) -> io::Result<usize> {
        let l = read_line(&mut self.r, None)?;
        let n = std::str::from_utf8(&l).ok().and_then(|s| s.trim().parse().ok());
        n.filter(|n| *n <= MAX_ITEMS).ok_or(io::ErrorKind::InvalidData.into())
    }

    /// Reads one message. Most of them concern only the lists.
    fn next(&mut self) -> io::Result<Option<Event>> {
        let link = self.link;
        let [marker] = self.array()?;
        match marker {
            0 => return Ok(Some(Event::Idle)),
            1 => {
                self.array::<2>()?;
                return Ok(Some(Event::Approved));
            }
            2 => {
                let at = usize::from(u16::from_be_bytes(self.array()?));
                let mut voice = Box::new([0; VOICE]);
                self.r.read_exact(&mut voice[..])?;
                let s = link.state();
                let who = at.checked_sub(1).and_then(|i| s.people.get(i)).map(|p| p.callsign.clone()).unwrap_or_default();
                return Ok(Some(Event::Sound { who, voice }));
            }
            3 | 0x83 => {
                self.array::<2>()?;
                // The old list goes first, there is not room for both.
                link.state().people = Vec::new();
                let mut l = Vec::new();
                let n = self.lines(|p| if l.len() < MAX_PEOPLE { l.push(person(&p)) })?;
                let mut s = link.state();
                (s.count, s.people) = (n, l);
            }
            0x84 => {
                self.array::<2>()?;
                let mut fits = true;
                self.lines(|l| fits &= edit(&mut link.state(), &l).is_some())?;
                if !fits {
                    return Err(io::ErrorKind::InvalidData.into());
                }
            }
            0x82 => {
                let n = self.count()?;
                link.state().count = n;
            }
            5 => {
                link.state().rooms = Vec::new();
                let mut l = Vec::new();
                self.lines(|n| if l.len() < MAX_ROOMS { l.push(cut(text(&n))) })?;
                link.state().rooms = l;
            }
            // Text messages and the lists for administrators.
            4 | 0x85 | 6..=0x0B | 0x86..=0x88 | 0x8A | 0x8B => drop(self.lines(|_| ())?),
            0x89 => {}
            0x8E..=0x90 => drop(read_line(&mut self.r, None)?),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
        Ok(None)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A connection that only collects what is sent.
    pub fn attach(link: &Link) -> Receiver<Vec<u8>> {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (tx, rx) = sync_channel(1000);
        *lock(&link.out) = Some((tx, Shared(Arc::new(s))));
        rx
    }

    fn state(n: usize) -> State {
        let p = |i| Person { callsign: format!("P{i}"), city: String::new() };
        State { count: n, people: (0..n.min(MAX_PEOPLE)).map(p).collect(), ..State::default() }
    }
    #[test]
    fn edits_of_a_short_list() {
        let mut s = state(2);
        for e in ["0001+80505Italy203EEE", "0000=81203DDD", "0002-1", "0000*81"] {
            edit(&mut s, e.as_bytes()).unwrap();
        }
        let names: Vec<_> = s.people.iter().map(|p| p.callsign.as_str()).collect();
        assert_eq!((s.count, names), (2, vec!["DDD", "EEE"]));
        for bad in ["0001-9", "0009+80203EEE", "00", "0000?", "zz00+80"] {
            assert!(edit(&mut s, bad.as_bytes()).is_none(), "{bad}");
        }
    }
    #[test]
    fn long_names_are_cut() {
        assert_eq!(cut("ü".repeat(500)).len(), MAX_NAME);
        assert_eq!(cut(format!("x{}", "€".repeat(500))).len(), MAX_NAME);
        assert_eq!(cut("short".into()), "short");
    }
    #[test]
    fn edits_of_a_long_list() {
        let mut s = state(400);
        for e in ["0190+80203END", "0000-1", "0063+80203NEW", "012C-5", "0062-9"] {
            edit(&mut s, e.as_bytes()).unwrap();
        }
        // After the removals the kept part is shorter, but still right.
        assert_eq!((s.count, s.people.len()), (400 + 1 - 1 + 1 - 5 - 9, 98));
        assert_eq!((s.people[0].callsign.as_str(), s.people[97].callsign.as_str()), ("P1", "P98"));
    }
    #[test]
    fn people() {
        assert_eq!(person(b"90505Italy604Rome206A, Joe"), Person { callsign: "A, Joe".into(), city: "Rome".into() });
        assert_eq!(person(b"<CT>M\xfcnchen</CT><ON>B</ON>"), Person { callsign: "B".into(), city: "M\u{fc}nchen".into() });
        assert_eq!(person(b""), Person::default());
        assert_eq!(person(b"902FFx"), Person::default());
    }

    fn settings(port: u16) -> Settings {
        let l = [("host", "127.0.0.1"), ("port", &port.to_string()), ("email", "a@b.it"), ("password", "pw"), ("callsign", "AAA, Joe"),
            ("country", "Italy"), ("city", "Rome"), ("rx_freq", "145.5")];
        Settings::default().change(&l.map(|(k, v)| (k.to_owned(), v.to_owned()))).unwrap()
    }
    #[test]
    fn a_session() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let link = Arc::new(Link::new(settings(server.local_addr().unwrap().port())));
        let (tx, rx) = sync_channel(8);
        let runner = std::thread::spawn({
            let link = link.clone();
            move || link.run(&tx)
        });
        let (mut s, _) = server.accept().unwrap();
        let mut r = BufReader::new(Shared(Arc::new(s.try_clone().unwrap())));
        let hello = read_line(&mut r, None).unwrap();
        assert!(hello.starts_with(b"CT:<VX>2014004</VX><EA>a@b.it</EA><PW>pw</PW>"));
        s.write_all(b"2014004\r\n<SV>2014004</SV><AL>OK</AL><BN>back.up</BN><BP>10025</BP><NT>Test</NT>\r\n").unwrap();
        assert_eq!(read_line(&mut r, None).unwrap(), b"RX0");
        s.write_all(b"\x83\x00\x002\r\n90203AAA\r\n90203BBB\r\n\x052\r\nTest\r\nR2\r\n").unwrap();
        s.write_all(&[&[2, 0, 2][..], &[7; VOICE], &[0]].concat()).unwrap();
        assert_eq!(rx.recv().unwrap(), Event::Online);
        assert_eq!(rx.recv().unwrap(), Event::Sound { who: "BBB".into(), voice: Box::new([7; VOICE]) });
        assert_eq!(rx.recv().unwrap(), Event::Idle);
        let now = link.state().clone();
        assert_eq!((now.rooms.len(), now.backup), (2, Some(("back.up".into(), 10025))));
        // Signs of life come by themselves.
        assert_eq!(read_line(&mut r, None).unwrap(), b"P");
        link.enter("R2");
        assert_eq!(rx.recv().unwrap(), Event::Offline);
        let (mut s, _) = server.accept().unwrap();
        let hello = read_line(&mut BufReader::new(Shared(Arc::new(s.try_clone().unwrap()))), None).unwrap();
        assert!(String::from_utf8_lossy(&hello).contains("<NT>R2</NT>"));
        s.write_all(b"2014004\r\n<SV>2014004</SV><AL>WRONG</AL>\r\n").unwrap();
        while !link.state().trouble.contains("password") {
            std::thread::sleep(Duration::from_millis(5));
        }
        link.stop();
        runner.join().unwrap();
    }
}
