//! Local command channel and the amplitude port, both on loopback only.
use crate::{
    config::Config,
    core::{Core, Event},
    lists::encode_v1,
    net::{flag, line_until, packed_int},
};
use frn_common::{chan::{put_str, Args}, log::Logger, value::{format_time, IpVersion}};
use std::{
    io::{BufReader, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    os::fd::AsRawFd,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{sync_channel, SyncSender},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

const MAX_REQUEST: usize = 65_536;

/// The one listener of the amplitude port.
#[derive(Clone, Default)]
pub struct Amplitude(Arc<Mutex<Option<TcpStream>>>);
impl Amplitude {
    pub fn send(&self, letter: char, level: f32) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = &mut *g {
            // The socket does not block; a reader that is too slow or has
            // anything to say is dropped.
            let line = format!("{letter}{}\r\n", level as i32);
            let gone = !matches!(s.peek(&mut [0]), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock);
            if gone || s.write_all(line.as_bytes()).is_err() {
                *g = None;
            }
        }
    }
}

pub struct Listeners {
    stop: Arc<AtomicBool>,
    names: Vec<String>,
}

fn addresses(v: IpVersion, port: u16) -> Vec<SocketAddr> {
    let mut a: Vec<SocketAddr> = Vec::new();
    if v.v6() {
        a.push((Ipv6Addr::LOCALHOST, port).into());
    }
    if v.v4() {
        a.push((Ipv4Addr::LOCALHOST, port).into());
    }
    a
}

impl Listeners {
    pub fn start(cfg: &Config, tx: &SyncSender<Event>, log: &Arc<Logger>, amp: &Amplitude) -> Self {
        let c = &cfg.command;
        let mut l = Self { stop: Arc::new(AtomicBool::new(false)), names: Vec::new() };
        let show = cfg.system.log.listener;
        if c.enabled {
            let busy = Arc::new(AtomicBool::new(false));
            for a in addresses(c.listen, c.port) {
                let (tx, busy, timeout) = (tx.clone(), busy.clone(), Duration::from_secs(c.timeout));
                l.listen("Command", a, log, show, move |s| {
                    if busy.swap(true, Ordering::AcqRel) {
                        return refuse(s);
                    }
                    let (tx, done) = (tx.clone(), busy.clone());
                    let run = move || {
                        serve(&s, &tx, timeout);
                        done.store(false, Ordering::Release);
                    };
                    if std::thread::Builder::new().spawn(run).is_err() {
                        busy.store(false, Ordering::Release);
                    }
                });
            }
        }
        if c.amplitude_enabled {
            for a in addresses(c.amplitude_listen, c.amplitude_port) {
                let amp = amp.clone();
                l.listen("Amplitude", a, log, show, move |s| {
                    let mut g = amp.0.lock().unwrap_or_else(|e| e.into_inner());
                    if g.is_some() {
                        return refuse(s);
                    }
                    if s.set_nonblocking(true).is_ok() {
                        *g = Some(s);
                    }
                });
            }
        }
        l
    }

    fn listen(&mut self, what: &str, a: SocketAddr, log: &Arc<Logger>, show: bool, f: impl Fn(TcpStream) + Send + 'static) {
        let name = format!("{what}: {a}");
        self.names.push(name.clone());
        let (stop, errors, log) = (self.stop.clone(), log, log.clone());
        let run = move || {
            let mut failures = 0;
            while !stop.load(Ordering::Relaxed) {
                let l = match TcpListener::bind(a) {
                    Ok(l) => l,
                    Err(e) => {
                        // After a change of the settings the former listener
                        // may need a moment to end.
                        failures += 1;
                        if failures == 2 {
                            log.error(&format!("Start listening: {name}: {e}"));
                        }
                        std::thread::sleep(Duration::from_millis(if failures == 1 { 300 } else { 1000 }));
                        continue;
                    }
                };
                if show {
                    log.log(&format!("Start listening: {name}"));
                }
                while !stop.load(Ordering::Relaxed) {
                    let mut p = libc::pollfd { fd: l.as_raw_fd(), events: libc::POLLIN, revents: 0 };
                    // SAFETY: one valid pollfd, alive for the call.
                    if unsafe { libc::poll(&mut p, 1, 200) } > 0 {
                        match l.accept() {
                            Ok((s, _)) => f(s),
                            Err(_) => std::thread::sleep(Duration::from_millis(100)),
                        }
                    }
                }
                return;
            }
        };
        if let Err(e) = std::thread::Builder::new().spawn(run) {
            errors.error(&format!("Start listening: {what}: {e}"));
        }
    }

    pub fn stop(&mut self, log: &Logger, show: bool) {
        self.stop.store(true, Ordering::Relaxed);
        for n in self.names.drain(..).filter(|_| show) {
            log.log(&format!("Stop listening: {n}"));
        }
    }
}

fn refuse(mut s: TcpStream) {
    let _ = s.write_all(b"-BUSY\r\n");
}

fn serve(s: &TcpStream, tx: &SyncSender<Event>, timeout: Duration) {
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    let Ok(line) = line_until(&mut BufReader::new(s), MAX_REQUEST, Some(Instant::now() + timeout)) else { return };
    let (reply, answer) = sync_channel(1);
    if tx.send(Event::Request(line, reply)).is_ok() {
        if let Ok(a) = answer.recv_timeout(Duration::from_secs(5)) {
            let mut w = s;
            let _ = w.write_all(&a);
        }
    }
}

enum Reply {
    Ok,
    Lines(Vec<Vec<u8>>),
    Error(&'static str),
}
fn one(s: impl Into<String>) -> Reply {
    Reply::Lines(vec![s.into().into_bytes()])
}

impl Core {
    /// Answer to one request; empty for anything malformed.
    pub fn request(&mut self, line: &[u8]) -> Vec<u8> {
        let r = (|| {
            let [b'0', b'0', code, b':', args @ ..] = line else { return None };
            self.command(*code, Args(args))
        })();
        match r {
            None => Vec::new(),
            Some(Reply::Ok) => b"+OK\r\n".to_vec(),
            Some(Reply::Error(e)) => format!("-{e}\r\n").into_bytes(),
            Some(Reply::Lines(l)) => {
                let mut o = format!("+{}\r\n", l.len()).into_bytes();
                for l in l {
                    o.extend(l);
                    o.extend(b"\r\n");
                }
                o
            }
        }
    }

    fn command(&mut self, code: u8, a: Args) -> Option<Reply> {
        if let Some(t) = self.command_text(code, Args(a.0)) {
            self.log_command(&t);
        }
        match code {
            b'R' | b'X' | b'M' | b'B' | b'z' | b'W' | b'g' | b'h' | b'a' | b'e' => self.local_command(code, a),
            b'n' | b'f' | b'C' | b'T' | b'U' | b'D'..=b'L' | b'S' => self.room_command(code, a),
            _ => None,
        }
    }

    fn log_command(&self, text: &str) {
        if self.cfg.system.log.channel_commands || self.cfg.command.log {
            self.log.log(&format!("Got channel command: {text}"));
        }
    }

    /// A channel command as the log shows it.
    fn command_text(&self, code: u8, mut a: Args) -> Option<String> {
        let s = |a: &mut Args| a.str().map(crate::lists::clean);
        let on = |a: &mut Args, y: &str, n: &str| a.byte().map(|b| if b == b'1' { y } else { n }.to_owned());
        Some(match code {
            b'R' => "Uptime".into(),
            b'X' => "DPid".into(),
            b'M' => "ReopenLog".into(),
            b'B' => "Stop".into(),
            b'z' => "Reload".into(),
            b'W' => "LogText".into(),
            b'g' => "ListNets".into(),
            b'h' => ["StopWork", "StartWork", "StatusWork"].get(usize::from(*a.0.get(1)?).wrapping_sub(48))?.to_string(),
            b'a' => if a.0 == b"01" { "CarrierOn" } else { "CarrierOff" }.into(),
            b'e' => format!("Interface, code={}", String::from_utf8_lossy(a.0)),
            b'n' => "Buffers".into(),
            b'f' => "CurrentNet".into(),
            b'C' => "List".into(),
            b'T' => "Reconnect".into(),
            b'U' => {
                a.str()?;
                let (to, text) = (s(&mut a)?, s(&mut a)?);
                if to.is_empty() {
                    format!("Public (send public message), text=\"{text}\"")
                } else {
                    format!("Private (send private message), clientid={to}, text=\"{text}\"")
                }
            }
            b'D' | b'E' => {
                a.str()?;
                let (time, who) = (s(&mut a)?, s(&mut a)?);
                let what = if code == b'D' { "Mute" } else { "Block" };
                match a.byte()? {
                    b'1' if time.is_empty() => format!("{what}, clientid={who}"),
                    b'1' => format!("{what}Temp, clientid={who}, time={time}"),
                    _ => format!("Un{}, clientid={who}", what.to_lowercase()),
                }
            }
            b'F' => {
                a.str()?;
                let who = s(&mut a)?;
                format!("{}, clientid={who}", on(&mut a, "AdminAdd", "AdminDel")?)
            }
            b'G' | b'H' => {
                a.str()?;
                let mail = s(&mut a)?;
                let names = if code == b'G' { ("RightAdd", "RightDel") } else { ("RightMark", "RightUnmark") };
                format!("{}, email={mail}", on(&mut a, names.0, names.1)?)
            }
            b'I' => {
                a.str()?;
                format!("NoticeSet, text=\"{}\"", s(&mut a)?)
            }
            b'J' => "NoticeClear".into(),
            b'K' | b'L' => {
                a.str()?;
                let what = if code == b'K' { "Conn" } else { "Talk" };
                format!("{what}{}", match a.byte()? { b'?' => "Status", b'1' => "Enable", _ => "Disable" })
            }
            b'S' => {
                let who = s(&mut a)?;
                a.str()?;
                let to = s(&mut a)?;
                let hex = std::str::from_utf8(a.0).ok()?;
                let secs = u64::from_str_radix(if hex.len() > 2 { hex.get(2..)? } else { hex }, 16).ok()?;
                if secs > 0 { format!("MoveTemp, clientid={who}, net={to}, time={secs}") } else { format!("Move, clientid={who}, net={to}") }
            }
            _ => return None,
        })
    }

    /// Commands that work without a connection.
    fn local_command(&mut self, code: u8, mut a: Args) -> Option<Reply> {
        let onoff = |b: bool| if b { "Enabled" } else { "Disabled" };
        match code {
            b'R' => {
                let s = self.started.elapsed().as_secs() as i64;
                Some(one(format!("Client uptime: {} / {s} seconds", format_time(s))))
            }
            b'X' => Some(one(Self::pid())),
            b'M' => {
                self.reopen_log();
                Some(Reply::Ok)
            }
            b'B' => {
                self.exit = Some(("STOP COMMAND".into(), 7));
                Some(Reply::Ok)
            }
            b'z' => {
                Some(match self.reload() {
                    Ok(()) => Reply::Ok,
                    Err(e) => {
                        self.log.error(&format!("Reload: {e}"));
                        Reply::Error("WRONGTEXT")
                    }
                })
            }
            b'W' => {
                let t = crate::lists::clean(a.str()?);
                self.log.log(&t);
                Some(Reply::Ok)
            }
            b'g' => {
                let l = self.net.networks.iter().map(|n| n.clone().into_bytes()).collect();
                Some(Reply::Lines(l))
            }
            b'h' => {
                match a.0 {
                    b"00" => self.stop_work(),
                    b"01" => self.start_work(),
                    b"02" => return Some(one(format!("Work: {}", if self.net.work { "Started" } else { "Stopped" }))),
                    _ => return None,
                }
                Some(Reply::Ok)
            }
            b'a' => {
                self.voice.ctrl = match a.0 {
                    b"00" => false,
                    b"01" => true,
                    _ => return None,
                };
                Some(Reply::Ok)
            }
            b'e' => {
                let n = u8::from_str_radix(std::str::from_utf8(a.0).ok()?, 16).ok()?;
                let (ptt, cos) = (n & 1 != 0, n & 2 != 0);
                match n & !3 {
                    _ if n & 3 == 0 => None,
                    0 => {
                        let mut l = Vec::new();
                        if cos {
                            l.push(format!("COS: {}", onoff(self.cos_enabled)).into_bytes());
                        }
                        if ptt {
                            l.push(format!("PTT: {}", onoff(self.ptt_enabled)).into_bytes());
                        }
                        Some(Reply::Lines(l))
                    }
                    m @ (0x40 | 0x80) => {
                        if ptt {
                            self.enable_ptt(m == 0x40);
                        }
                        if cos {
                            self.cos_enabled = m == 0x40;
                        }
                        Some(Reply::Ok)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Commands that need the server, most of them to pass something on.
    fn room_command(&mut self, code: u8, mut a: Args) -> Option<Reply> {
        if !self.net.online() {
            return Some(Reply::Error("NOTCONNECTED"));
        }
        let role = self.net.info.role;
        let admin = role >= 1;
        let owner = role >= 2;
        let id = |s: &str| (!s.is_empty() && s.len() <= 100 && !s.contains(['<', '>'])).then(|| crate::lists::clean(s));
        let line = match code {
            b'n' => return Some(one((self.cfg.audio.buffer_limit as usize / 40).saturating_sub(self.voice.buffered()).to_string())),
            b'f' => return Some(one(self.net.info.network.clone())),
            b'C' if !self.net.has_client_list() => return Some(Reply::Error("NOLIST")),
            b'C' => return Some(Reply::Lines(self.net.clients.iter().map(encode_v1).collect())),
            b'T' => {
                self.disconnect(true);
                self.reconnect_pause(self.cfg.server.reconnect_interval);
                return Some(Reply::Ok);
            }
            b'U' => {
                self.own_network(&mut a)?;
                let (to, text) = (a.str()?.to_owned(), a.str()?.to_owned());
                a.end()?;
                if text.is_empty() || !to.is_empty() && id(&to).is_none() {
                    return Some(Reply::Error("WRONGTEXT"));
                }
                self.send_text(&to, &text);
                return Some(Reply::Ok);
            }
            b'D' | b'E' => {
                self.own_network(&mut a)?;
                let time = a.str()?;
                let who = id(a.str()?)?;
                let on = a.byte()? == b'1';
                let secs: u64 = if time.is_empty() { 0 } else { time.parse().ok()? };
                if !admin {
                    return Some(Reply::Error("NOTADMIN"));
                }
                let (set, clear) = if code == b'D' { ("MC", "UM") } else { ("BC", "UC") };
                let ti = if secs > 0 && self.net.has(flag::TEMP_MUTE) { format!("<TI>{secs}</TI>") } else { String::new() };
                match on {
                    true if secs > 0 && ti.is_empty() => return Some(Reply::Error("NOSUPPORT")),
                    true => format!("{set}:<IP>{who}</IP>{ti}"),
                    false => format!("{clear}:<IP>{who}</IP>"),
                }
                .into_bytes()
            }
            _ if !owner => return Some(Reply::Error("NOTOWNER")),
            b'F' => {
                self.own_network(&mut a)?;
                let who = id(a.str()?)?;
                format!("{}A:<IP>{who}</IP>", if a.byte()? == b'1' { 'A' } else { 'D' }).into_bytes()
            }
            b'G' | b'H' => {
                self.own_network(&mut a)?;
                let mail = id(a.str()?)?;
                let on = a.byte()? == b'1';
                if !frn_common::value::is_valid_email(&mail) {
                    return Some(Reply::Error("WRONGEMAIL"));
                }
                let verb = match (code, on) {
                    (b'G', true) => "AT",
                    (b'G', false) => "DT",
                    (_, true) => "ETX",
                    (_, false) => "RTX",
                };
                format!("{verb}:<EA>{mail}</EA><EAU>{mail}</EAU>").into_bytes()
            }
            b'I' | b'J' => {
                self.own_network(&mut a)?;
                let text = if code == b'I' { crate::lists::clean(a.str()?) } else { String::new() };
                let ansi = self.cfg.auth.charset.encode(&text);
                let mut o;
                if self.net.has(flag::UTF8) {
                    o = b"AIU:".to_vec();
                    put_str(&mut o, &ansi);
                    put_str(&mut o, text.as_bytes());
                } else {
                    o = b"AI:<SMS>".to_vec();
                    o.extend(ansi);
                    o.extend(b"</SMS>");
                }
                o
            }
            b'K' | b'L' => {
                self.own_network(&mut a)?;
                let (conn, talk) = self.net.modes;
                let v = a.byte()?;
                if v == b'?' {
                    let on = if code == b'K' { conn } else { talk };
                    return Some(one(if on { "1" } else { "0" }));
                }
                let v = if v == b'1' { 1 } else { 0 };
                format!("{}:{v}", if code == b'K' { "ENA" } else { "TXR" }).into_bytes()
            }
            b'S' => {
                let who = id(a.str()?)?;
                self.own_network(&mut a)?;
                let to = a.str()?;
                // The time is coded like a length, with nothing following.
                let hex = std::str::from_utf8(a.0).ok()?;
                let hex = if hex.len() > 2 { hex.get(2..)? } else { hex };
                let secs = u64::from_str_radix(hex, 16).ok()?;
                if !self.net.has(flag::MOVE_CLIENT) {
                    return Some(Reply::Error("NOSUPPORT"));
                }
                if !self.net.networks.iter().any(|n| n == to) {
                    return Some(Reply::Error("NONET"));
                }
                let mut o = b"MVU:".to_vec();
                put_str(&mut o, who.as_bytes());
                put_str(&mut o, to.as_bytes());
                o.extend(packed_int(secs).bytes());
                o
            }
            _ => return None,
        };
        self.send([line, b"\r\n".to_vec()].concat());
        Some(Reply::Ok)
    }

    /// Requests may name a room, but only our own can be meant.
    fn own_network(&self, a: &mut Args) -> Option<()> {
        let n = a.str()?;
        (n.is_empty() || n == self.net.info.network).then_some(())
    }
}
