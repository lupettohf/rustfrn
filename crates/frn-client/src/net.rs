//! Connection to an FRN server: proxies, handshake and message framing.
use crate::{
    config::{Auth, Config, Internet, Proxy, ProxyType, Target},
    lists::{self, Edit, Item, Person},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use frn_common::{chan::put_str, charset::Charset};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs},
    sync::mpsc,
    time::{Duration, Instant},
};

pub const LONG: usize = 325;
pub const SHORT: usize = 65;
pub const MAX_TEXT: usize = 500;
const MAX_ITEMS: usize = lists::MAX_ITEMS;
const MAX_LINE: usize = 16_384;
/// Limits one message, whatever it consists of.
const MAX_MESSAGE: usize = 4 << 20;
/// Time for the answer to our greeting.
const LOGIN_TIME: Duration = Duration::from_secs(30);

pub mod flag {
    pub const DIFF: u32 = 3;
    pub const NOLIST: u32 = 1;
    pub const SOUND_ACK: u32 = 4;
    pub const UTF8: u32 = 8;
    pub const SHORT_FRAMES: u32 = 0x10;
    pub const NO_MESSAGES: u32 = 0x40;
    pub const TEMP_MUTE: u32 = 0x100;
    pub const NET_CHANGE: u32 = 0x200;
    pub const MOVE_CLIENT: u32 = 0x400;
    pub const CACHE: u32 = 0x800;
}

pub fn flag_names(f: u32) -> Vec<&'static str> {
    let mut v = vec![["FRN", "NOLIST", "COUNT", "DIFF"][(f & 3) as usize]];
    for (bit, n) in [
        (flag::UTF8, "UTF8"),
        (flag::SOUND_ACK, "SoundAck"),
        (flag::SHORT_FRAMES, "ShortFrames"),
        (flag::NO_MESSAGES, "NoMessagesFromServer"),
        (flag::TEMP_MUTE, "TempMuteBlock"),
        (flag::NET_CHANGE, "NetChangeInfo"),
        (flag::MOVE_CLIENT, "MoveClient"),
        (flag::CACHE, "CacheList"),
    ] {
        if f & bit != 0 {
            v.push(n);
        }
    }
    v
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Wrong,
    Block,
    Dupl,
    Error,
}

#[derive(Debug)]
pub enum ConnectError {
    Refused(Refusal),
    Failed(String),
}
impl From<String> for ConnectError {
    fn from(s: String) -> Self {
        Self::Failed(s)
    }
}

/// What the server told us at login or after moving us to another room.
#[derive(Debug, Clone, Default)]
pub struct Info {
    pub client_version: i64,
    pub server_version: i64,
    pub role: u8,
    pub flags: u32,
    pub id: String,
    pub network: String,
    pub speech_limit: Option<u32>,
    pub uptime: Option<u64>,
    pub build: String,
    pub manager_mode: String,
    pub notice: String,
    pub backup: Option<(String, u16)>,
}

#[derive(Debug)]
pub enum Msg {
    Idle,
    TxApproved,
    Sound(u16, Vec<u8>),
    Ack,
    List(Vec<Person>),
    Edits(Vec<Edit>),
    Count(usize),
    Text { from: String, text: Vec<String>, private: bool },
    Networks(Vec<String>),
    Admins(Vec<Item>),
    Rights(Vec<Item>),
    Blocks(Vec<Item>),
    Mutes(Vec<Item>),
    Modes(bool, bool),
    Notice(String),
    Speaker(Person),
    Author(Person),
    CacheSet(usize, Person),
    CacheSpeaker(usize),
    CacheAuthor(usize),
    Changed(Box<Info>),
}

/// Sending half; closing or dropping it ends the connection.
pub struct Link {
    tx: mpsc::SyncSender<Vec<u8>>,
    stream: TcpStream,
}
impl Link {
    /// False when the server does not take our data any more.
    pub fn send(&self, b: Vec<u8>) -> bool {
        self.tx.try_send(b).is_ok()
    }
}
impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

pub fn error_text(e: &io::Error) -> String {
    match (e.kind(), e.raw_os_error()) {
        (io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock, None | Some(libc::EAGAIN)) => "Read timed out".into(),
        (_, Some(n)) => {
            let t = e.to_string();
            format!("Socket error ({n}): {}", t.split(" (os error").next().unwrap_or(""))
        }
        _ => format!("Socket error: {e}"),
    }
}

fn dial(host: &str, port: u16, net: &Internet, limit: u64) -> Result<TcpStream, String> {
    let deadline = Instant::now() + Duration::from_secs(limit);
    let mut addrs: Vec<SocketAddr> =
        (host, port).to_socket_addrs().map_err(|_| "Socket error: Host not found".to_owned())?.collect();
    let preferred = |a: &SocketAddr| a.is_ipv4() == net.prefer_ipv4;
    if net.only_preferred {
        addrs.retain(preferred);
    }
    addrs.sort_by_key(|a| !preferred(a));
    let mut last = "Socket error: Host not found".to_owned();
    for a in addrs {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(&a, left) {
            Ok(s) => return Ok(s),
            Err(e) => last = error_text(&e),
        }
    }
    Err(last)
}

/// Reads one line without the line end, byte by byte: used only before the
/// buffered reader takes over.
fn plain_line(s: &mut TcpStream, max: usize) -> io::Result<String> {
    let mut l = Vec::new();
    let mut b = [0];
    while l.len() < max {
        s.read_exact(&mut b)?;
        if b[0] == b'\n' {
            break;
        }
        l.push(b[0]);
    }
    Ok(String::from_utf8_lossy(&l).trim_end().to_owned())
}

fn through_proxy(s: &mut TcpStream, p: &Proxy, host: &str, port: u16) -> Result<(), String> {
    let io = |e: io::Error| error_text(&e);
    let limit = Some(Duration::from_secs(p.connect_timeout));
    s.set_read_timeout(limit).map_err(io)?;
    s.set_write_timeout(limit).map_err(io)?;
    let ip: Option<IpAddr> = host.parse().ok();
    match p.kind {
        ProxyType::None => {}
        ProxyType::Http => {
            let name = if matches!(ip, Some(IpAddr::V6(_))) { format!("[{host}]") } else { host.to_owned() };
            let mut r = format!("CONNECT {name}:{port} HTTP/1.0\r\n");
            if !p.username.is_empty() {
                let cred = STANDARD.encode(format!("{}:{}", p.username, p.password));
                r.push_str(&format!("Proxy-Authorization: Basic {cred}\r\n"));
            }
            r.push_str("\r\n");
            s.write_all(r.as_bytes()).map_err(io)?;
            let status = plain_line(s, 1024).map_err(io)?;
            let mut f = status.splitn(3, ' ');
            let code: i32 = f.nth(1).and_then(|c| c.parse().ok()).unwrap_or(-1);
            if code != 200 {
                return Err(format!("HTTP Proxy error {code}: {}", crate::lists::clean(f.next().unwrap_or(""))));
            }
            for _ in 0..100 {
                if plain_line(s, 8192).map_err(io)?.is_empty() {
                    return Ok(());
                }
            }
            return Err("HTTP Proxy error -1: too many headers".into());
        }
        ProxyType::Socks4 => {
            let mut r = vec![4, 1];
            r.extend(port.to_be_bytes());
            let v4 = match ip {
                Some(IpAddr::V4(a)) => Some(a.octets()),
                _ => None,
            };
            r.extend(v4.unwrap_or([0, 0, 0, 1]));
            r.extend(p.username.bytes().filter(|b| *b != 0));
            r.push(0);
            if v4.is_none() {
                r.extend(host.bytes());
                r.push(0);
            }
            s.write_all(&r).map_err(io)?;
            let mut a = [0; 8];
            s.read_exact(&mut a).map_err(io)?;
            if a[1] != 0x5A {
                return Err(format!("SOCKS4 proxy refused the connection ({:#04x})", a[1]));
            }
        }
        ProxyType::Socks5 => {
            let auth = !p.username.is_empty();
            s.write_all(if auth { &[5, 2, 2, 0] } else { &[5, 1, 0] }).map_err(io)?;
            let mut a = [0; 2];
            s.read_exact(&mut a).map_err(io)?;
            match a {
                [5, 0] => {}
                [5, 2] if auth => {
                    let (u, w) = (p.username.as_bytes(), p.password.as_bytes());
                    if u.len() > 255 || w.len() > 255 {
                        return Err("SOCKS5 proxy: user name or password is too long".into());
                    }
                    let r = [&[1, u.len() as u8], u, &[w.len() as u8], w].concat();
                    s.write_all(&r).map_err(io)?;
                    s.read_exact(&mut a).map_err(io)?;
                    if a[1] != 0 {
                        return Err("SOCKS5 proxy: wrong user name or password".into());
                    }
                }
                _ => return Err("SOCKS5 proxy: no acceptable authentication method".into()),
            }
            let mut r = vec![5, 1, 0];
            match ip {
                Some(IpAddr::V4(a)) => {
                    r.push(1);
                    r.extend(a.octets());
                }
                Some(IpAddr::V6(a)) => {
                    r.push(4);
                    r.extend(a.octets());
                }
                None => {
                    let len = u8::try_from(host.len()).map_err(|_| "Socket error: Host not found")?;
                    r.extend([3, len]);
                    r.extend(host.bytes());
                }
            }
            r.extend(port.to_be_bytes());
            s.write_all(&r).map_err(io)?;
            let mut h = [0; 4];
            s.read_exact(&mut h).map_err(io)?;
            if h[1] != 0 {
                return Err(format!("SOCKS5 proxy refused the connection ({:#04x})", h[1]));
            }
            let len = match h[3] {
                1 => 4,
                4 => 16,
                _ => {
                    let mut l = [0];
                    s.read_exact(&mut l).map_err(io)?;
                    usize::from(l[0])
                }
            };
            s.read_exact(&mut vec![0; len + 2]).map_err(io)?;
        }
    }
    Ok(())
}

/// Opens a connection, through the proxy when one is to be used.
pub fn open(host: &str, port: u16, net: &Internet, proxy: Option<&Proxy>) -> Result<TcpStream, String> {
    let s = match proxy {
        Some(p) => {
            let at = |e: String| format!("Error of connecting to proxy-server: {e}");
            let mut s = dial(&p.address, p.port, net, p.connect_timeout).map_err(at)?;
            through_proxy(&mut s, p, host, port).map_err(at)?;
            s
        }
        None => dial(host, port, net, net.connect_timeout)
            .map_err(|e| format!("Error of connecting to FRN Server: {e}"))?,
    };
    let limit = Some(Duration::from_secs(net.activity_timeout));
    let _ = s.set_nodelay(true);
    let _ = s.set_read_timeout(limit);
    let _ = s.set_write_timeout(limit);
    Ok(s)
}

pub fn proxy_for<'a>(net: &'a Internet, t: &Target) -> Option<&'a Proxy> {
    net.proxy.as_ref().filter(|_| t.use_proxy)
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Fields as (tag, TLV digit, text, limit for 8-bit text, limit for UTF-8).
pub fn push_fields(o: &mut Vec<u8>, cs: &Charset, f: &[(&str, &str, usize)]) {
    for (k, v, max) in f {
        o.extend(format!("<{k}>").bytes());
        o.extend(cs.encode(&cut(v, *max)));
        o.extend(format!("</{k}>").bytes());
    }
}
pub fn push_tlv(o: &mut Vec<u8>, f: &[(u8, &str, usize)]) {
    for (t, v, max) in f.iter().filter(|f| !f.1.is_empty()) {
        o.push(*t);
        put_str(o, cut(v, *max).as_bytes());
    }
}

pub fn requested_flags(c: &Config) -> u32 {
    use flag::*;
    let s = &c.server;
    let mut f = SOUND_ACK | UTF8 | TEMP_MUTE | NET_CHANGE | MOVE_CLIENT;
    f |= if s.list_diff { DIFF } else { NOLIST };
    if s.short_frames {
        f |= SHORT_FRAMES;
    }
    if !s.messages_from_server {
        f |= NO_MESSAGES;
    }
    if s.speaker_info && !s.list_diff {
        // The server only grants the cache together with this older flag.
        f |= CACHE | 0x80;
    }
    f
}

pub fn hello(c: &Config, network: &str, password: &str, version: &str) -> Vec<u8> {
    let a: &Auth = &c.auth;
    let kind = a.client_type.to_string();
    let mut o = format!("CT:<VX>{}</VX>", c.server.version).into_bytes();
    push_fields(&mut o, &a.charset, &[
        ("EA", &a.email, 100),
        ("PW", password, 100),
        ("ON", &a.callsign, 37),
        ("CL", &kind, 1),
        ("BC", &a.band, 22),
        ("DS", &a.description, 50),
        ("NN", &a.country, 64),
        ("CT", &a.city, 43),
        ("NT", network, 20),
    ]);
    if c.server.send_version {
        o.extend(format!("<AVR>{version}</AVR>").bytes());
    }
    // The server derives the type from the band and compares it with this digit.
    let digit = match a.band.as_str() {
        "Crosslink" => 0,
        "PC Only" | "Parrot" => 2,
        _ => 1,
    };
    o.extend(format!("<CEF>{}</CEF><U8TF>{digit}", requested_flags(c)).bytes());
    push_tlv(&mut o, &[
        (b'0', &a.email, 100),
        (b'1', password, 100),
        (b'2', &a.callsign, 50),
        (b'3', &a.band, 36),
    ]);
    // Always present, even if empty: servers of this family need all fields.
    o.push(b'4');
    put_str(&mut o, cut(&a.description, 70).as_bytes());
    push_tlv(&mut o, &[(b'5', &a.country, 64), (b'6', &a.city, 63)]);
    o.push(b'7');
    put_str(&mut o, cut(network, 32).as_bytes());
    o.extend(b"</U8TF>\r\n");
    o
}

/// Answer to the challenge of old servers.
fn kp_answer(kp: &[u8]) -> Option<String> {
    let n = |i: usize| std::str::from_utf8(kp.get(i..i + 2)?).ok()?.parse::<u32>().ok();
    let (a, b, c) = (n(0)?, n(2)?, n(4)?);
    let s = format!("{:05}", (a + 2) * (b + 1) + (c + 4) * (c + 7)).into_bytes();
    Some([3, 0, 2, 4, 1].iter().map(|i| s[*i] as char).collect())
}

fn parse_info(l: &[u8], cs: &Charset) -> Info {
    let text = |k| lists::tag(l, k).map(|v| lists::clean(&cs.decode(v))).unwrap_or_default();
    let flags = text("SEF").trim().parse().unwrap_or(0);
    let utf = |k| lists::tag(l, k).map(|v| lists::clean(&String::from_utf8_lossy(v))).unwrap_or_default();
    let notice = Some(utf("MTT")).filter(|s| !s.is_empty()).unwrap_or_else(|| text("MT"));
    let port = frn_common::value::parse_port(text("BP").trim());
    let host = text("BN").trim().to_owned();
    let valid = !host.is_empty() && host.len() < 254 && !host.contains(['|', ' ', '/']);
    Info {
        client_version: 0,
        server_version: text("SV").trim().parse().unwrap_or(0),
        role: match text("AL").as_str() {
            "ADMIN" => 1,
            "NETOWNER" => 2,
            "OWNER" => 3,
            _ => 0,
        },
        flags,
        id: text("ID"),
        network: if flags & flag::UTF8 != 0 { utf("NT") } else { text("NT") },
        speech_limit: text("TT").parse().ok(),
        uptime: text("UT").parse().ok(),
        build: text("AVR"),
        manager_mode: match text("EM").as_str() {
            "F" => "FRN".into(),
            "L" => "LIGHT".into(),
            "N" => "NOTIFY".into(),
            "S" => "STANDALONE".into(),
            m => m.into(),
        },
        notice,
        backup: port.filter(|_| valid).map(|p| (host, p)),
    }
}

type Reader = BufReader<TcpStream>;

fn line(r: &mut Reader) -> io::Result<Vec<u8>> {
    line_until(r, MAX_LINE, None)
}

/// Reads one line. The time of the socket starts anew with every byte, so
/// `end` limits the whole.
pub fn line_until(r: &mut impl BufRead, max: usize, end: Option<Instant>) -> io::Result<Vec<u8>> {
    let mut l = Vec::new();
    loop {
        if end.is_some_and(|t| Instant::now() > t) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let b = match r.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            b => b?,
        };
        if b.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let at = b.iter().position(|c| *c == b'\n');
        let n = at.unwrap_or(b.len());
        if l.len() + n > max {
            return Err(io::ErrorKind::InvalidData.into());
        }
        l.extend(&b[..n]);
        r.consume(n + usize::from(at.is_some()));
        if at.is_some() {
            if l.last() == Some(&b'\r') {
                l.pop();
            }
            return Ok(l);
        }
    }
}

/// Connects and logs in. Lists follow through `Session::run`.
pub fn login(c: &Config, t: &Target, password: &str, version: &str) -> Result<Session, ConnectError> {
    let s = open(&t.address, t.port, &c.internet, proxy_for(&c.internet, t))?;
    let failed = |e: io::Error| {
        let text = if e.kind() == io::ErrorKind::UnexpectedEof { "Connection closed by server".into() } else { error_text(&e) };
        ConnectError::Failed(format!("Error of connecting to FRN Server: Connect error: {text}"))
    };
    let clone = s.try_clone().map_err(failed)?;
    let mut w = s;
    w.write_all(&hello(c, &t.network, password, version)).map_err(failed)?;
    let mut r = BufReader::with_capacity(16_384, clone);
    let end = Some(Instant::now() + LOGIN_TIME);
    let first = line_until(&mut r, MAX_LINE, end).map_err(failed)?;
    let l = line_until(&mut r, MAX_LINE, end).map_err(failed)?;
    let bad = |what: &str| ConnectError::Failed(format!("Invalid server response: {what}: \"{}\"", lists::shown(&l)));
    let sv = lists::tag(&l, "SV").ok_or_else(|| bad("No server version tag"))?;
    if std::str::from_utf8(sv).ok().and_then(|v| v.trim().parse::<i64>().ok()).is_none() {
        return Err(ConnectError::Failed(format!("Invalid server version: \"{}\"", lists::shown(sv))));
    }
    match lists::tag(&l, "AL").ok_or_else(|| bad("No access level tag"))? {
        b"WRONG" => return Err(ConnectError::Refused(Refusal::Wrong)),
        b"BLOCK" => return Err(ConnectError::Refused(Refusal::Block)),
        b"DUPL" => return Err(ConnectError::Refused(Refusal::Dupl)),
        b"ERROR" => return Err(ConnectError::Refused(Refusal::Error)),
        _ => {}
    }
    let mut info = parse_info(&l, &c.auth.charset);
    info.client_version = std::str::from_utf8(&first).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(9_999_999);
    let v = info.server_version;
    let mut o = Vec::new();
    if v < 2_012_000 || (2_012_001..=2_013_999).contains(&v) && v != 2_013_002 {
        let kp = lists::tag(&l, "KP").and_then(kp_answer).ok_or_else(|| bad("No control value tag"))?;
        o.extend(format!("{kp}\r\n").bytes());
    }
    if c.server.status != 0 {
        o.extend(format!("ST:{}\r\n", c.server.status).bytes());
    }
    o.extend(b"RX0\r\n");
    w.write_all(&o).map_err(failed)?;
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(256);
    let stream = w.try_clone().map_err(failed)?;
    let writer = move || {
        for b in rx {
            if w.write_all(&b).is_err() {
                let _ = w.shutdown(Shutdown::Both);
                break;
            }
        }
    };
    std::thread::Builder::new().spawn(writer).map_err(failed)?;
    Ok(Session { info, link: Link { tx, stream }, r, cs: c.auth.charset.clone() })
}

pub struct Session {
    pub info: Info,
    pub link: Link,
    r: Reader,
    cs: Charset,
}

/// Receiving half, moved to its own thread.
pub struct Incoming {
    r: Reader,
    cs: Charset,
    /// Bytes of the lists in the current message.
    size: usize,
}

impl Session {
    pub fn split(self) -> (Info, Link, Incoming) {
        (self.info, self.link, Incoming { r: self.r, cs: self.cs, size: 0 })
    }
}

impl Incoming {
    /// Delivers messages with their size until the connection ends; returns
    /// the reason. A server that sends much more than the protocol needs is
    /// read slowly, so that it cannot flood log, scripts or lists.
    pub fn run(mut self, mut f: impl FnMut(Msg, usize) -> bool) -> String {
        const RATE: f64 = 60.0;
        const BURST: f64 = 1000.0;
        let (mut credit, mut last) = (BURST, Instant::now());
        loop {
            self.size = 0;
            match self.next() {
                Ok(m) => {
                    credit = (credit + last.elapsed().as_secs_f64() * RATE).min(BURST) - 1.0 - self.size as f64 / 2000.0;
                    last = Instant::now();
                    if credit < 0.0 {
                        std::thread::sleep(Duration::from_secs_f64((-credit / RATE).min(5.0)));
                    }
                    if !f(m, self.size) {
                        return String::new();
                    }
                }
                Err(e) => {
                    return match e.kind() {
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => "Server timed out".into(),
                        io::ErrorKind::InvalidData => format!("ERROR: PROTO: {e}"),
                        _ => "Server disconnected".into(),
                    }
                }
            }
        }
    }

    fn count(&mut self) -> io::Result<usize> {
        let l = line(&mut self.r)?;
        std::str::from_utf8(&l)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .filter(|n| *n <= MAX_ITEMS)
            .ok_or_else(|| wrong("Wrong number of lines", &l))
    }
    fn lines(&mut self) -> io::Result<Vec<Vec<u8>>> {
        let n = self.count()?;
        let mut out = Vec::new();
        for _ in 0..n {
            let l = line(&mut self.r)?;
            self.size += l.len() + 32;
            if self.size > MAX_MESSAGE {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "Message is too long"));
            }
            out.push(l);
        }
        Ok(out)
    }
    fn index(&mut self) -> io::Result<u16> {
        let mut b = [0; 2];
        self.r.read_exact(&mut b)?;
        Ok(u16::from_be_bytes(b))
    }
    fn sound(&mut self, len: usize) -> io::Result<Msg> {
        let idx = self.index()?;
        let mut d = vec![0; len];
        self.r.read_exact(&mut d)?;
        Ok(Msg::Sound(idx, d))
    }
    fn record(&mut self) -> io::Result<Person> {
        let l = line(&mut self.r)?;
        lists::person_v1(&l).ok_or_else(|| wrong("Unknown client list format", &l))
    }
    fn slot(&mut self) -> io::Result<usize> {
        let mut b = [0; 2];
        self.r.read_exact(&mut b)?;
        let n = std::str::from_utf8(&b).ok().and_then(|s| usize::from_str_radix(s, 16).ok());
        n.filter(|n| *n < 0x80).ok_or_else(|| wrong("Wrong cache index", &b))
    }

    fn next(&mut self) -> io::Result<Msg> {
        let mut m = [0];
        self.r.read_exact(&mut m)?;
        let cs = self.cs.clone();
        let text = |l: &[u8], utf: bool| {
            lists::clean(&if utf { String::from_utf8_lossy(l).into_owned() } else { cs.decode(l) })
        };
        Ok(match m[0] {
            0 => Msg::Idle,
            1 => {
                self.index()?;
                Msg::TxApproved
            }
            2 => self.sound(LONG)?,
            0x81 => self.sound(SHORT)?,
            3 => {
                self.index()?;
                Msg::List(self.lines()?.iter().map(|l| lists::person_v0(l, &cs)).collect())
            }
            0x83 => {
                self.index()?;
                let l = self.lines()?;
                Msg::List(
                    l.iter()
                        .map(|l| lists::person_v1(l).ok_or_else(|| wrong("Unknown client list format", l)))
                        .collect::<Result<_, _>>()?,
                )
            }
            0x84 => {
                self.index()?;
                let l = self.lines()?;
                Msg::Edits(
                    l.iter()
                        .map(|l| lists::edit(l).ok_or_else(|| wrong("Unknown client list format", l)))
                        .collect::<Result<_, _>>()?,
                )
            }
            0x82 => Msg::Count(self.count()?),
            t @ (4 | 0x85) => {
                let mut l = self.lines()?;
                let private = match l.pop().as_deref() {
                    Some(b"A") => false,
                    Some(b"P") => true,
                    _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid message's private flag")),
                };
                if l.is_empty() {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "Message without sender"));
                }
                let from = text(&l.remove(0), true);
                Msg::Text { from, text: l.iter().map(|l| text(l, t == 0x85)).collect(), private }
            }
            5 => {
                // Names come in UTF-8 when that was granted; it is also valid
                // as a guess for servers that did not say so.
                let l = self.lines()?;
                Msg::Networks(
                    l.iter()
                        .map(|l| lists::clean(&std::str::from_utf8(l).map_or_else(|_| cs.decode(l), str::to_owned)))
                        .collect(),
                )
            }
            t @ 6..=9 => {
                let items = self.lines()?.iter().map(|l| lists::item_v0(l, &cs, t == 7)).collect();
                match t {
                    6 => Msg::Admins(items),
                    7 => Msg::Rights(items),
                    8 => Msg::Blocks(items),
                    _ => Msg::Mutes(items),
                }
            }
            t @ (0x86 | 0x87 | 0x88 | 0x8B) => {
                let l = self.lines()?;
                let items = l
                    .iter()
                    .map(|l| lists::item_v1(l, t == 0x8B).ok_or_else(|| wrong("Unknown list format", l)))
                    .collect::<Result<_, _>>()?;
                match t {
                    0x86 => Msg::Blocks(items),
                    0x87 => Msg::Mutes(items),
                    0x88 => Msg::Admins(items),
                    _ => Msg::Rights(items),
                }
            }
            0x0A => {
                let l = self.lines()?;
                let on = |i: usize| l.get(i).is_some_and(|v| v == b"1");
                Msg::Modes(on(0), on(1))
            }
            t @ (0x0B | 0x8A) => Msg::Notice(self.lines()?.iter().map(|l| text(l, t == 0x8A)).collect::<Vec<_>>().join(" ")),
            0x89 => Msg::Ack,
            0x8E => Msg::Speaker(self.record()?),
            0x8F => Msg::Author(self.record()?),
            0x90 => Msg::Changed(Box::new(parse_info(&line(&mut self.r)?, &cs))),
            0x91 => {
                let n = self.slot()?;
                Msg::CacheSet(n, self.record()?)
            }
            t @ (0x92 | 0x93) => {
                let n = self.slot()?;
                line(&mut self.r)?;
                if t == 0x92 { Msg::CacheSpeaker(n) } else { Msg::CacheAuthor(n) }
            }
            t => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("Unknown marker: {t}"))),
        })
    }
}

fn wrong(what: &str, l: &[u8]) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{what}: {}", lists::shown(l)))
}

/// Asks a server whether it is alive, without logging in.
pub fn probe(net: &Internet, t: &Target) -> Result<(), String> {
    let short = |e: String| e.rsplit_once("Server: ").map_or(e.clone(), |(_, t)| t.to_owned());
    let mut s = open(&t.address, t.port, net, proxy_for(net, t)).map_err(short)?;
    s.write_all(b"CT:<VX>2014004</VX><EA>@</EA><PW></PW><ON></ON><CL>2</CL><BC>PC Only</BC><DS></DS><NN></NN><CT></CT><NT></NT>\r\n")
        .map_err(|e| error_text(&e))?;
    let mut r = BufReader::new(s);
    let end = Some(Instant::now() + LOGIN_TIME);
    line_until(&mut r, MAX_LINE, end).map_err(|e| error_text(&e))?;
    let l = line_until(&mut r, MAX_LINE, end).map_err(|e| error_text(&e))?;
    if lists::tag(&l, "AL").is_some() { Ok(()) } else { Err("Invalid server response".into()) }
}

/// `n` coded like a string length, with nothing following.
pub fn packed_int(n: u64) -> String {
    if n < 0x80 {
        return format!("{n:02X}");
    }
    let h = format!("{n:X}");
    let h = if h.len() % 2 == 1 { format!("0{h}") } else { h };
    format!("{:02X}{h}", 0x80 + h.len() / 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::cfg;
    #[test]
    fn hello_matches_original() {
        let h = hello(&cfg("").unwrap(), "Test", "pass", "V");
        assert_eq!(String::from_utf8(h).unwrap(), "CT:<VX>2014004</VX><EA>a@b.it</EA><PW>pass</PW><ON>GWCALL, Andrea</ON><CL>1</CL><BC>433500 #88.5</BC><DS>FRNclient: alterfrn.ucoz.ru</DS><NN>Italy</NN><CT>Rome - Center</CT><NT>Test</NT><AVR>V</AVR><CEF>1869</CEF><U8TF>1006a@b.it104pass20EGWCALL, Andrea30C433500 #88.541BFRNclient: alterfrn.ucoz.ru505Italy60DRome - Center704Test</U8TF>\r\n");
        assert_eq!(requested_flags(&cfg("[Server]\nProtoListFormat=DIFF\n").unwrap()), 1871);
        assert_eq!(requested_flags(&cfg("[Server]\nProtoShortFrames=1\n").unwrap()), 1885);
    }
    #[test]
    fn challenge() {
        assert_eq!(kp_answer(b"123456").unwrap(), "70204");
        assert!(kp_answer(b"12x").is_none());
    }
    #[test]
    fn lines_have_limits() {
        let get = |b: &[u8], end| line_until(&mut &b[..], 8, end).map_err(|e| e.kind());
        assert_eq!(get(b"abc\r\nx", None).unwrap(), b"abc");
        assert_eq!(get(b"123456789\n", None), Err(io::ErrorKind::InvalidData));
        assert_eq!(get(b"abc", None), Err(io::ErrorKind::UnexpectedEof));
        assert_eq!(get(b"abc\n", Some(Instant::now() - Duration::from_secs(1))), Err(io::ErrorKind::TimedOut));
    }
    #[test]
    fn number_coding() {
        for (n, s) in [(0, "00"), (60, "3C"), (255, "81FF"), (600, "820258"), (2_592_000, "83278D00")] {
            assert_eq!(packed_int(n), s);
        }
    }
}
