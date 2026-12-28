//! The page of the board: a small web server for one visitor at a time.
use crate::{
    app::{Action, App},
    settings::{Key, Kind, Settings, FIELDS},
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::{
    fmt::Write as _,
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};

const HEAD: usize = 2048;
const BODY: usize = 6000;
/// Requests that need no login are short.
const SMALL: usize = 1300;
/// More than there are settings.
const PAIRS: usize = 100;
const PROGRAM: usize = 0x1E_0000;
/// A visitor who is slower than this keeps the others waiting.
const PATIENCE: Duration = Duration::from_secs(4);
const HEAD_TIME: Duration = Duration::from_millis(1500);
/// Connections that have not said anything yet, together and of one address.
const WAITING: usize = 5;
const WAITING_EACH: usize = 3;
const SESSION: Duration = Duration::from_secs(12 * 3600);
const ROUNDS: u32 = 20_000;
/// Wrong passwords before an address has to wait.
const TRIES: u32 = 5;
const WAIT: Duration = Duration::from_secs(60);

const FILES: &[(&str, &str, &str)] = &[
    ("/", "text/html", include_str!("../assets/index.html")),
    ("/page.css", "text/css", include_str!("../assets/page.css")),
    ("/page.js", "text/javascript", include_str!("../assets/page.js")),
    ("/it.json", "application/json", include_str!("../assets/it.json")),
    ("/de.json", "application/json", include_str!("../assets/de.json")),
    ("/fr.json", "application/json", include_str!("../assets/fr.json")),
];

pub struct Web {
    app: Arc<App>,
    sessions: Vec<(String, Instant)>,
    /// Addresses with wrong passwords, how many and since when.
    wrong: Vec<(IpAddr, u32, Instant)>,
}

struct Request {
    method: String,
    path: String,
    host: String,
    origin: String,
    session: String,
    ours: bool,
    length: usize,
    /// The beginning of the body, as far as it came with the head.
    rest: Vec<u8>,
}

struct Answer {
    code: u16,
    kind: &'static str,
    body: String,
    cookie: Option<String>,
}

type Reply = Result<Answer, (u16, &'static str)>;

fn json(body: String) -> Answer {
    Answer { code: 200, kind: "application/json", body, cookie: None }
}
fn done() -> Reply {
    Ok(json("{}".into()))
}

/// A text for JSON.
fn quoted(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => o.extend(['\\', c]),
            c if c.is_control() => _ = write!(o, "\\u{:04x}", u32::from(c)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}
fn list<T>(items: impl IntoIterator<Item = T>, f: impl Fn(T) -> String) -> String {
    format!("[{}]", items.into_iter().map(f).collect::<Vec<_>>().join(","))
}

/// Adds `,"name":[…]`, without a copy of everything in between.
fn put_list<T>(o: &mut String, name: &str, items: impl IntoIterator<Item = T>, f: impl Fn(&mut String, T)) {
    let _ = write!(o, ",\"{name}\":[");
    for (n, i) in items.into_iter().enumerate() {
        if n > 0 {
            o.push(',');
        }
        f(o, i);
    }
    o.push(']');
}

/// Reads `a=b&c=d` with percent signs.
fn form(b: &[u8]) -> Option<Vec<(String, String)>> {
    let text = |s: &[u8]| {
        let mut o = Vec::with_capacity(s.len());
        let mut i = 0;
        while let Some(c) = s.get(i) {
            match c {
                b'+' => o.push(b' '),
                b'%' => {
                    o.push(frn_common::proto::hex2(s.get(i + 1..)?)?);
                    i += 2;
                }
                c => o.push(*c),
            }
            i += 1;
        }
        String::from_utf8(o).ok()
    };
    let pairs = || b.split(|c| *c == b'&').filter(|p| !p.is_empty());
    if pairs().count() > PAIRS {
        return None;
    }
    pairs()
        .map(|p| {
            let at = p.iter().position(|c| *c == b'=')?;
            Some((text(&p[..at])?, text(&p[at + 1..])?))
        })
        .collect()
}
fn field<'a>(f: &'a [(String, String)], k: &str) -> &'a str {
    f.iter().find(|p| p.0 == k).map_or("", |p| &p.1)
}

fn hex(b: &[u8]) -> String {
    b.iter().fold(String::new(), |mut o, b| {
        let _ = write!(o, "{b:02x}");
        o
    })
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// PBKDF2 with a single block of output.
fn stretch(password: &str, salt: &[u8], rounds: u32) -> Vec<u8> {
    let Ok(mac) = Hmac::<Sha256>::new_from_slice(password.as_bytes()) else { return Vec::new() };
    let mut m = mac.clone();
    m.update(salt);
    m.update(&1u32.to_be_bytes());
    let mut u = m.finalize().into_bytes();
    let mut out = u;
    for _ in 1..rounds {
        let mut m = mac.clone();
        m.update(&u);
        u = m.finalize().into_bytes();
        out.iter_mut().zip(&u).for_each(|(o, u)| *o ^= u);
    }
    out.to_vec()
}

fn hash(password: &str, salt: &[u8]) -> String {
    format!("{ROUNDS}:{}:{}", hex(salt), hex(&stretch(password, salt, ROUNDS)))
}
fn fits(password: &str, hash: &str) -> bool {
    let mut p = hash.split(':');
    let (Some(n), Some(salt), Some(h)) = (p.next().and_then(|n| n.parse::<u32>().ok()), p.next(), p.next()) else { return false };
    if !(1000..=200_000).contains(&n) {
        return false;
    }
    let salt: Option<Vec<u8>> = salt.as_bytes().chunks(2).map(frn_common::proto::hex2).collect();
    salt.is_some_and(|s| same(&hex(&stretch(password, &s, n)), h))
}

fn read_request(s: &mut TcpStream, end: Instant) -> Result<Request, u16> {
    let mut b = Vec::with_capacity(512);
    let at = loop {
        if let Some(at) = b.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if b.len() >= HEAD {
            return Err(431);
        }
        let mut part = [0; 512];
        match read_some(s, &mut part, end) {
            Ok(n) if n > 0 => b.extend(&part[..n]),
            _ => return Err(0),
        }
    };
    let rest = b.split_off(at + 4);
    let head = std::str::from_utf8(&b[..at]).map_err(|_| 400u16)?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, path) = (first.next().unwrap_or("").to_owned(), first.next().unwrap_or("").to_owned());
    let mut r = Request {
        method,
        path: path.split('?').next().unwrap_or("").to_owned(),
        host: String::new(),
        origin: String::new(),
        session: String::new(),
        ours: false,
        length: 0,
        rest,
    };
    for (k, v) in lines.filter_map(|l| l.split_once(':')) {
        let v = v.trim();
        match k.to_ascii_lowercase().as_str() {
            "host" => r.host = v.to_ascii_lowercase(),
            "origin" => r.origin = v.to_ascii_lowercase(),
            "x-frn" => r.ours = true,
            "content-length" => r.length = v.parse().map_err(|_| 400u16)?,
            "transfer-encoding" => return Err(411),
            "cookie" => {
                let c = v.split(';').filter_map(|c| c.trim().split_once('='));
                r.session = c.filter(|c| c.0 == "frn").map(|c| c.1).next_back().unwrap_or("").to_owned();
            }
            _ => {}
        }
    }
    if r.rest.len() > r.length {
        return Err(400);
    }
    Ok(r)
}

/// The time of a socket starts anew with every byte; `end` does not.
fn read_some(s: &mut TcpStream, b: &mut [u8], end: Instant) -> io::Result<usize> {
    let left = end.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    s.set_read_timeout(Some(left.max(Duration::from_millis(10))))?;
    s.read(b)
}

/// The rest of a request, of which the beginning was already read.
struct Body<'a> {
    rest: &'a [u8],
    left: usize,
    s: &'a mut TcpStream,
    /// Every part must come within this time.
    pause: Duration,
}
impl Read for Body<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = if self.rest.is_empty() {
            let max = b.len().min(self.left);
            if max == 0 {
                return Ok(0);
            }
            read_some(self.s, &mut b[..max], Instant::now() + self.pause)?
        } else {
            self.rest.read(b)?
        };
        self.left -= n.min(self.left);
        Ok(n)
    }
}

fn name_of(host: &str) -> &str {
    match host.strip_prefix('[') {
        Some(h) => h.split(']').next().unwrap_or(""),
        None => host.split(':').next().unwrap_or(""),
    }
}

impl Web {
    pub fn new(app: Arc<App>) -> Self {
        Self { app, sessions: Vec::new(), wrong: Vec::new() }
    }

    /// Browsers open connections in advance, and others may never say anything.
    /// So a connection has its turn only when something has arrived.
    pub fn run(&mut self, l: &TcpListener) {
        let mut waiting: Vec<(TcpStream, IpAddr, Instant)> = Vec::new();
        let _ = l.set_nonblocking(true);
        loop {
            while let Ok((s, from)) = l.accept() {
                if s.set_nonblocking(true).is_err() {
                    continue;
                }
                let of_same = |w: &(TcpStream, IpAddr, Instant)| w.1 == from.ip();
                if waiting.iter().filter(|w| of_same(w)).count() >= WAITING_EACH {
                    let oldest = waiting.iter().position(of_same).unwrap_or(0);
                    waiting.remove(oldest);
                } else if waiting.len() >= WAITING {
                    waiting.remove(0);
                }
                waiting.push((s, from.ip(), Instant::now()));
            }
            waiting.retain(|w| w.2.elapsed() < Duration::from_secs(10));
            let spoke = |w: &(TcpStream, IpAddr, Instant)| {
                !matches!(w.0.peek(&mut [0]), Err(e) if e.kind() == io::ErrorKind::WouldBlock)
            };
            match waiting.iter().position(spoke) {
                Some(n) => {
                    let mut s = waiting.remove(n).0;
                    let _ = s.set_nonblocking(false).and_then(|()| self.serve(&mut s));
                }
                None => std::thread::sleep(Duration::from_millis(15)),
            }
        }
    }

    fn serve(&mut self, s: &mut TcpStream) -> io::Result<()> {
        s.set_write_timeout(Some(PATIENCE / 2))?;
        let peer = s.peer_addr()?;
        let r = match read_request(s, Instant::now() + HEAD_TIME) {
            Ok(r) => self.answer(&r, peer, s),
            Err(0) => return Ok(()),
            Err(code) => Err((code, "The request is not valid")),
        };
        let a = r.unwrap_or_else(|(code, text)| Answer { code, ..json(format!("{{\"error\":{}}}", quoted(text))) });
        let mut head = format!(
            "HTTP/1.1 {} -\r\nContent-Type: {}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\
             Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
             Content-Security-Policy: default-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n",
            a.code,
            a.kind,
            a.body.len()
        );
        if let Some(c) = a.cookie {
            let _ = write!(head, "Set-Cookie: frn={c}; HttpOnly; SameSite=Strict\r\n");
        }
        head.push_str("\r\n");
        // Counts for the whole answer, however slowly somebody reads.
        let end = Instant::now() + 2 * PATIENCE;
        for mut b in [head.as_bytes(), a.body.as_bytes()] {
            while !b.is_empty() {
                if Instant::now() > end {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                let n = s.write(&b[..b.len().min(1400)])?;
                b = &b[n..];
            }
        }
        Ok(())
    }

    /// Other pages must not reach us through a name that leads here.
    fn known_host(&self, host: &str) -> bool {
        let n = name_of(host);
        let s = self.app.settings();
        let own = s.text(Key::Name).to_lowercase();
        n.parse::<IpAddr>().is_ok()
            || n == own
            || n.strip_suffix(".local") == Some(&own)
            || s.text(Key::Hosts).split([',', ' ']).any(|h| !h.is_empty() && h.eq_ignore_ascii_case(n))
    }

    fn answer(&mut self, r: &Request, peer: SocketAddr, s: &mut TcpStream) -> Reply {
        if !self.known_host(&r.host) {
            return Err((421, "This name is not known here; enter it in the settings"));
        }
        if r.method == "GET" {
            if let Some((_, kind, text)) = FILES.iter().find(|f| f.0 == r.path) {
                return Ok(Answer { code: 200, kind, body: (*text).to_owned(), cookie: None });
            }
        }
        let user = self.session(&r.session);
        let settings = self.app.settings();
        let get = match r.method.as_str() {
            "GET" => true,
            "POST" => false,
            _ => return Err((405, "The request is not valid")),
        };
        if !get {
            let from = r.origin.split_once("://").map_or(r.origin.as_str(), |o| o.1);
            if !r.ours || !r.origin.is_empty() && from != r.host {
                return Err((403, "The request is not valid"));
            }
        }
        if get && r.path == "/api/state" {
            return Ok(json(self.state(user || settings.on(Key::PublicStatus), user, peer)));
        }
        let program = r.path == "/api/update";
        // Nobody but the owner may make us wait for a long body.
        if !user && !matches!(r.path.as_str(), "/api/login" | "/api/password") {
            return Err((401, "Please log in"));
        }
        let longest = match user {
            true if program => PROGRAM,
            true => BODY,
            false => SMALL,
        };
        if r.length > longest {
            return Err((413, "The request is too long"));
        }
        let mut body = Body { rest: &r.rest, left: r.length, s, pause: PATIENCE };
        if program && !get {
            self.app.update(r.length, &mut body).map_err(|e| (400, e))?;
            return done();
        }
        let mut b = Vec::new();
        let end = Instant::now() + PATIENCE;
        while b.len() < r.length {
            let mut part = [0; 512];
            match body.read(&mut part) {
                Ok(n) if n > 0 && Instant::now() < end => b.extend(&part[..n]),
                _ => return Err((408, "The request is not valid")),
            }
        }
        let f = form(&b).ok_or((400, "The request is not valid"))?;
        match (get, r.path.as_str()) {
            (false, "/api/login") => self.login(&f, peer.ip()),
            (false, "/api/password") => self.password(&f, user, peer),
            (false, "/api/logout") => {
                self.sessions.retain(|s| s.0 != r.session);
                done()
            }
            (true, "/api/settings") => Ok(json(describe(&settings))),
            (false, "/api/settings") => match self.app.change(|s| s.change(&f)) {
                Ok(restart) => {
                    // The setup ends with a restart, whatever was changed.
                    let restart = restart || self.app.system.info().setup_net.is_some();
                    Ok(json(format!("{{\"restart\":{restart}}}")))
                }
                Err((k, e)) => Ok(Answer { code: 400, ..json(format!("{{\"error\":{},\"field\":{}}}", quoted(e), quoted(&k))) }),
            },
            (true, "/api/scan") => {
                Ok(json(list(self.app.system.scan(), |(n, dbm)| format!("{{\"name\":{},\"signal\":{dbm}}}", quoted(&n)))))
            }
            (false, "/api/action") => self.action(&f),
            (false, "/api/restart") => {
                self.app.restart();
                done()
            }
            (false, "/api/reset") => {
                self.app.reset().map_err(|e| (500, e))?;
                done()
            }
            _ => Err((404, "The request is not valid")),
        }
    }

    fn action(&self, f: &[(String, String)]) -> Reply {
        let a = match field(f, "name") {
            "enter" => {
                let room = field(f, "room");
                if !self.app.link.state().rooms.iter().any(|r| r == room) {
                    return Err((400, "The server has no such room"));
                }
                Action::Enter(room.into())
            }
            "reconnect" => Action::Reconnect,
            "test" => Action::Test,
            "identify" => Action::Identify,
            "quiet" => Action::Quiet,
            _ => return Err((400, "The request is not valid")),
        };
        self.app.act(a);
        done()
    }

    // ---- login

    fn session(&mut self, id: &str) -> bool {
        self.sessions.retain(|s| s.1.elapsed() < SESSION);
        let found = self.sessions.iter_mut().find(|s| same(&s.0, id));
        found.map(|s| s.1 = Instant::now()).is_some()
    }
    fn begin(&mut self) -> Reply {
        let mut b = [0; 24];
        self.app.system.random(&mut b);
        let id = hex(&b);
        if self.sessions.len() >= 4 {
            self.sessions.remove(0);
        }
        self.sessions.push((id.clone(), Instant::now()));
        Ok(Answer { cookie: Some(id), ..json("{}".into()) })
    }

    /// Checks a password, and how often the address has tried.
    fn check(&mut self, password: &str, from: IpAddr) -> Result<(), (u16, &'static str)> {
        self.wrong.retain(|w| w.2.elapsed() < WAIT);
        if self.wrong.iter().any(|w| w.0 == from && w.1 >= TRIES) {
            return Err((429, "Too many wrong passwords; wait a minute"));
        }
        if password.len() <= 200 && fits(password, self.app.settings().text(Key::PageHash)) {
            self.wrong.retain(|w| w.0 != from);
            return Ok(());
        }
        match self.wrong.iter_mut().find(|w| w.0 == from) {
            Some(w) => (w.1, w.2) = (w.1 + 1, Instant::now()),
            None => {
                if self.wrong.len() >= 16 {
                    self.wrong.remove(0);
                }
                self.wrong.push((from, 1, Instant::now()));
            }
        }
        Err((403, "The password is wrong"))
    }

    fn login(&mut self, f: &[(String, String)], from: IpAddr) -> Reply {
        self.check(field(f, "password"), from)?;
        self.begin()
    }

    fn password(&mut self, f: &[(String, String)], user: bool, peer: SocketAddr) -> Reply {
        let new = field(f, "new");
        let first = self.app.settings().text(Key::PageHash).is_empty();
        if first {
            // Otherwise anybody in the network could take the board over.
            if !self.nearby(peer) {
                return Err((403, "Connect to the board's own Wi-Fi network to set it up"));
            }
        } else if user {
            self.check(field(f, "old"), peer.ip())?;
        } else {
            return Err((401, "Please log in"));
        }
        if !(8..=200).contains(&new.len()) {
            return Err((400, "Passwords have at least 8 characters"));
        }
        let mut salt = [0; 16];
        self.app.system.random(&mut salt);
        self.app.keep(Key::PageHash, &hash(new, &salt)).map_err(|e| (500, e))?;
        self.sessions.clear();
        self.begin()
    }

    /// The visitor uses the network the board makes for its setup.
    fn nearby(&self, peer: SocketAddr) -> bool {
        let IpAddr::V4(a) = peer.ip().to_canonical() else { return false };
        self.app.system.info().setup_net.is_some_and(|n| a.octets()[..3] == n)
    }

    // ---- what the page shows

    fn state(&self, see: bool, user: bool, peer: SocketAddr) -> String {
        let first = self.app.settings().text(Key::PageHash).is_empty();
        let mut o = format!("{{\"user\":{user},\"first\":{first},\"nearby\":{}", first && self.nearby(peer));
        if see {
            let l = self.app.link.state();
            let size: usize = l.people.iter().map(|p| p.callsign.len() + p.city.len() + 8).sum();
            o.reserve(2000 + size + l.rooms.iter().map(|r| r.len() + 4).sum::<usize>());
            let _ = write!(
                o,
                ",\"online\":{},\"trouble\":{},\"server\":{},\"backup\":{},\"room\":{},\"count\":{}",
                l.online,
                quoted(l.trouble),
                quoted(&l.server),
                l.on_backup,
                quoted(&l.room),
                l.count
            );
            put_list(&mut o, "people", &l.people, |o, p| _ = write!(o, "[{},{}]", quoted(&p.callsign), quoted(&p.city)));
            put_list(&mut o, "rooms", &l.rooms, |o, r| o.push_str(&quoted(r)));
            drop(l);
            let st = self.app.status().clone();
            let _ = write!(
                o,
                ",\"carrier\":{},\"level\":{:.0},\"on_air\":{},\"to_server\":{},\"speaker\":{},\"radio_trouble\":{}",
                st.carrier,
                st.level,
                st.on_air,
                st.to_server,
                quoted(&st.speaker),
                quoted(st.radio_trouble)
            );
            put_list(&mut o, "calls", &st.calls, |o, c| {
                let (ago, secs) = (st.now.saturating_sub(c.at) / 1000, c.ms.div_ceil(1000));
                let _ = write!(o, "{{\"who\":{},\"radio\":{},\"ago\":{ago},\"secs\":{secs}}}", quoted(&c.who), c.from_radio);
            });
        }
        if user {
            let i = self.app.system.info();
            let _ = write!(
                o,
                ",\"info\":{{\"version\":{},\"board\":{},\"band\":{},\"address\":{},\"wifi\":{},\"signal\":{},\"uptime\":{},\"memory\":{}}}",
                quoted(i.version),
                quoted(&i.board),
                quoted(i.band),
                quoted(&i.address),
                quoted(&i.wifi),
                i.signal,
                i.uptime,
                i.memory
            );
        }
        o.push('}');
        o
    }
}

fn describe(s: &Settings) -> String {
    let shown = FIELDS.iter().filter(|f| f.kind != Kind::Hidden);
    list(shown, |f| {
        let value = s.by_name(f.key);
        let mut o = format!("{{\"key\":{},\"group\":{},\"label\":{}", quoted(f.key), quoted(f.group), quoted(f.label));
        let _ = match f.kind {
            Kind::Text(n) => write!(o, ",\"max\":{n}"),
            Kind::Secret(n) => write!(o, ",\"max\":{n},\"set\":{}", !value.is_empty()),
            Kind::Number(a, b) => write!(o, ",\"range\":[{a},{b}]"),
            Kind::Switch => write!(o, ",\"switch\":true"),
            Kind::Choice(l) => write!(o, ",\"choice\":{}", list(l, |c| quoted(c))),
            Kind::Frequency | Kind::Tone | Kind::Hidden => write!(o, ",\"decimal\":true"),
        };
        if !matches!(f.kind, Kind::Secret(_)) {
            let _ = write!(o, ",\"value\":{}", quoted(value));
        }
        o.push('}');
        o
    })
}
