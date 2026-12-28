//! Link to an FRN System Manager, which verifies accounts for the server.
//! One task per configured manager; the hub only sees up, down and answers.
use crate::{
    config::{ManagerConfig, ManagerMode},
    conn::{read_line, Cid, Event},
    hub::{Answer, Client, Hub, Phase},
    proto::{clean, excerpt, packed_int, put_tag, tag, tags, Profile, BC, CT, DS, NN, ON},
    saver::{Job, Script},
};
use frn_common::{chan::put_str, charset::Charset, log::Logger, value::ascii_host};
use std::{
    collections::VecDeque,
    sync::{atomic::{AtomicI64, Ordering::Relaxed}, Arc},
    time::{Duration, Instant},
};
use tokio::{io::{AsyncBufRead, AsyncWrite, AsyncWriteExt, BufReader}, net::TcpStream, sync::mpsc, time::{sleep, timeout}};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Accepted; the text identifies the client at the manager and may be empty.
    Id(String),
    Error,
    Wrong,
    Block,
    Dupl,
}

pub enum FromManager {
    Up,
    Down,
    /// The room is the one the question was about.
    Answer(Cid, u32, Verdict),
    BadPassword,
}

pub enum ToManager {
    Auth { cid: Cid, room: u32, net: usize, name: Vec<u8>, p: Box<Profile>, ip: String },
    Left { net: usize, id: String },
    Count { net: usize, n: usize },
    Confirm(Box<Profile>),
    Credentials { email: Option<String>, password: Option<String> },
    Networks(Networks),
    Disconnect,
}

/// Every room in order, with whether this manager is responsible for it.
pub type Networks = Vec<(Vec<u8>, String, bool)>;

pub struct ManagerHandle {
    pub cfg: ManagerConfig,
    pub up: bool,
    pub auth_enabled: bool,
    charset: String,
    pub log_debug: Arc<AtomicI64>,
    tx: mpsc::UnboundedSender<ToManager>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for ManagerHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl ManagerHandle {
    pub fn index(&self) -> usize {
        self.cfg.index
    }
    pub fn send(&self, m: ToManager) {
        let _ = self.tx.send(m);
    }
    pub fn start(cfg: ManagerConfig, nets: Networks, cs: Charset, hub: mpsc::Sender<Event>, log: Arc<Logger>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let log_debug = Arc::new(AtomicI64::new(cfg.log_debug));
        let charset = cs.name().to_owned();
        let link = Link { cfg: cfg.clone(), nets, cs, hub, log, rx, debug: log_debug.clone(), cut: false };
        Self { up: false, charset, auth_enabled: cfg.auth_enabled, cfg, log_debug, tx, task: tokio::spawn(link.run()) }
    }
}

const EF_MULTIPLE: u64 = 8;
const EF_CONFIRM: u64 = 16;
const EF_UTF8: u64 = 32;
const MAX_LINE: usize = 65_536;

struct Link {
    cfg: ManagerConfig,
    nets: Networks,
    cs: Charset,
    hub: mpsc::Sender<Event>,
    log: Arc<Logger>,
    rx: mpsc::UnboundedReceiver<ToManager>,
    debug: Arc<AtomicI64>,
    /// The operator asked for a reconnect.
    cut: bool,
}

/// Answer to the manager's eight digit challenge.
pub fn kp_answer(kp: &[u8; 8]) -> String {
    let [a, b, c, d, e, f, g, h] = kp.map(|b| i64::from(b) - 0x30);
    let v = a * 110
        + b * (a * 10 + 5)
        + c * (a * 100 + 50)
        + d * (a * 10 + 5)
        + e * (c * 10 + b + d + 11)
        + f * (a * 100 + 50 + e * 10)
        + (g * 10 + h) * (c * 10 + b + d + f * 10 + 11)
        + 55;
    // Only reachable with non-digits: the original keeps the last five digits.
    let s = format!("{:05}", v.rem_euclid(100_000)).into_bytes();
    [3, 0, 2, 4, 1].iter().map(|i| s[*i] as char).collect()
}

fn login_error(code: i64) -> &'static str {
    match code {
        -1 => "access denied (ip blocked)",
        -2 => "sysman busy",
        -3 => "no e-mail",
        -4 => "invalid e-mail and/or password",
        -5 => "no working FRN server at the given address and port",
        -6 => "server version is too old",
        -7 => "access denied",
        -8 => "server address is already occupied",
        -9 => "e-mail already used with other server",
        _ => "Unknown",
    }
}

fn verdict(line: &[u8]) -> Verdict {
    match line {
        b"WRONG" => Verdict::Wrong,
        b"BLOCK" => Verdict::Block,
        b"DUPL" => Verdict::Dupl,
        b"ERROR" => Verdict::Error,
        id => Verdict::Id(clean(&String::from_utf8_lossy(id)).chars().take(128).collect()),
    }
}

fn write_error(e: std::io::Error) -> String {
    format!("Write error: {e}")
}

async fn handshake_line(r: &mut (impl AsyncBufRead + Unpin), limit: Duration) -> Result<Vec<u8>, String> {
    timeout(limit, read_line(r, MAX_LINE))
        .await
        .map_err(|_| "Handshake timed out")?
        .map_err(|e| e.to_string())?
        .map_err(|_| "Manager disconnected".to_owned())
}

impl Link {
    fn say(&self, level: i64, text: &str) {
        if self.debug.load(Relaxed) > level {
            self.log.log(&format!("Manager[{}]: {text}", self.cfg.index));
        }
    }

    async fn run(mut self) {
        loop {
            let result = self.session().await;
            if self.hub.send(Event::Manager(self.cfg.index, FromManager::Down)).await.is_err() {
                return;
            }
            let cut = std::mem::take(&mut self.cut);
            if let Err(e) = result {
                if self.cfg.log_errors && !cut {
                    self.log.error(&format!("Manager[{}]: {e}", self.cfg.index));
                }
            }
            let secs = if cut { 3 } else { self.cfg.reconnect_interval as u64 };
            self.say(3, &format!("Pause for {secs} seconds"));
            let mut end = Instant::now() + Duration::from_secs(secs);
            loop {
                tokio::select! {
                    () = tokio::time::sleep_until(end.into()) => break,
                    m = self.rx.recv() => {
                        let Some(m) = m else { return };
                        if self.absorb(m) {
                            end = end.min(Instant::now() + Duration::from_secs(3));
                        }
                    }
                }
            }
        }
    }

    /// Handles a message that needs no connection; true to reconnect.
    fn absorb(&mut self, m: ToManager) -> bool {
        match m {
            ToManager::Networks(n) => {
                let new = self.nets != n;
                self.nets = n;
                new
            }
            ToManager::Credentials { email, password } => {
                let old = (self.cfg.email.clone(), self.cfg.password.clone());
                self.cfg.email = email.unwrap_or_else(|| old.0.clone());
                self.cfg.password = password.unwrap_or_else(|| old.1.clone());
                old != (self.cfg.email.clone(), self.cfg.password.clone())
            }
            ToManager::Disconnect => true,
            _ => false,
        }
    }

    async fn connect(&self) -> Result<TcpStream, String> {
        let limit = Duration::from_secs(self.cfg.connect_timeout as u64);
        let host = (self.cfg.address.as_str(), self.cfg.port);
        self.say(1, &format!("Connecting to: {}:{}", host.0, host.1));
        let host = (ascii_host(host.0).ok_or("Connect error: Host not found")?, host.1);
        timeout(limit, async {
            let mut addrs: Vec<_> =
                tokio::net::lookup_host(host).await.map_err(|e| format!("Connect error: {e}"))?.collect();
            addrs.sort_by_key(|a| a.is_ipv4() != self.cfg.prefer_ipv4);
            let mut last = "Connect error: Host not found".to_owned();
            for a in addrs {
                match TcpStream::connect(a).await {
                    Ok(s) => return Ok(s),
                    Err(e) => last = format!("Connect error: {e}"),
                }
            }
            Err(last)
        })
        .await
        .map_err(|_| "Connection timed out".to_owned())?
    }

    async fn session(&mut self) -> Result<(), String> {
        let (r, mut w) = self.connect().await?.into_split();
        let mut r = BufReader::new(r);
        let mef = self.login(&mut r, &mut w).await?;
        self.say(1, &format!("Delaying for {} sec(s)", self.cfg.delay_after_connect));

        // Lines are read by their own task because reading is not cancellable.
        let (line_tx, mut lines) = mpsc::channel(64);
        let reader = tokio::spawn(async move {
            while let Ok(Ok(l)) = read_line(&mut r, MAX_LINE).await {
                if line_tx.send(l).await.is_err() {
                    break;
                }
            }
        });
        let result = self.operate(&mut w, &mut lines, mef).await;
        reader.abort();
        result
    }

    /// Performs the handshake and returns the extensions both sides support.
    async fn login(&self, r: &mut (impl AsyncBufRead + Unpin), w: &mut (impl AsyncWrite + Unpin)) -> Result<u64, String> {
        let c = &self.cfg;
        let sef = u64::from(c.multiple) * EF_MULTIPLE
            + u64::from(c.confirm_email_enabled) * EF_CONFIRM
            + u64::from(c.unicode_client) * EF_UTF8;
        w.write_all(&self.hello(sef)).await.map_err(write_error)?;
        let l = handshake_line(r, Duration::from_secs(15)).await?;
        let invalid = || format!("Got invalid answer: {}", excerpt(&l));
        let t = tags(&l).map_err(|_| invalid())?;
        let num = |k| tag(&t, k).and_then(|v| std::str::from_utf8(v).ok()?.trim().parse::<i64>().ok());
        let code = num("AL").ok_or_else(invalid)?;
        if code != 0 {
            if code == -4 {
                let _ = self.hub.send(Event::Manager(c.index, FromManager::BadPassword)).await;
            }
            return Err(format!("Manager returned code [{code}]: {}", login_error(code)));
        }
        let kp = tag(&t, "KP").ok_or_else(invalid)?;
        let kp: &[u8; 8] = kp.try_into().map_err(|_| {
            format!("manager sent unknown KP length: \"{}\"", String::from_utf8_lossy(kp))
        })?;
        let mef = match tag(&t, "MEF") {
            None | Some(b"") => 0,
            Some(v) => num("MEF").and_then(|n| u64::try_from(n).ok()).ok_or_else(|| {
                format!("manager answered with wrong extension flag: \"{}\"", String::from_utf8_lossy(v))
            })? & sef,
        };
        let mut o = format!("{}\r\n", kp_answer(kp)).into_bytes();
        if mef & EF_MULTIPLE != 0 {
            self.put_networks(&mut o);
        }
        o.extend(b"P\r\n");
        w.write_all(&o).await.map_err(write_error)?;
        let ack = handshake_line(r, self.silence()).await?;
        if ack != b"F" {
            return Err(format!("Got wrong ack: {}", excerpt(&ack)));
        }
        Ok(mef)
    }

    fn hello(&self, sef: u64) -> Vec<u8> {
        let c = &self.cfg;
        let mut o = b"SC:".to_vec();
        put_tag(&mut o, "VX", c.server_version.to_string());
        put_tag(&mut o, "SN", &c.present_address);
        put_tag(&mut o, "PT", c.present_port.to_string());
        put_tag(&mut o, "OW", self.cs.encode(&c.email));
        put_tag(&mut o, "PW", self.cs.encode(&c.password));
        if sef != 0 {
            put_tag(&mut o, "SEF", sef.to_string());
        }
        if sef & EF_MULTIPLE != 0 {
            let mut unicode = b"0".to_vec();
            put_str(&mut unicode, c.email.as_bytes());
            unicode.push(b'1');
            put_str(&mut unicode, c.password.as_bytes());
            put_tag(&mut o, "U8TF", unicode);
        }
        o.extend(b"\r\n");
        o
    }

    /// Lists all rooms; those of other managers are left blank.
    fn put_networks(&self, o: &mut Vec<u8>) {
        o.extend(format!("ZN:{}\r\n", packed_int(self.nets.len() as u64)).bytes());
        for (ansi, text, mine) in &self.nets {
            put_str(o, if *mine { ansi } else { b"" });
            put_str(o, if *mine { text.as_bytes() } else { b"" });
            o.extend(b"\r\n");
        }
    }

    /// How long the manager may stay silent.
    fn silence(&self) -> Duration {
        Duration::from_secs(self.cfg.activity_timeout as u64)
    }

    async fn operate(
        &mut self,
        w: &mut (impl AsyncWrite + Unpin),
        lines: &mut mpsc::Receiver<Vec<u8>>,
        mef: u64,
    ) -> Result<(), String> {
        let silence = self.silence();
        let ready = Instant::now() + Duration::from_secs(self.cfg.delay_after_connect as u64);
        let mut up = false;
        let mut waiting: VecDeque<(Cid, u32, Instant)> = VecDeque::new();
        let mut heard = Instant::now();
        let mut pinged = Instant::now();
        loop {
            let mut o: Vec<u8> = Vec::new();
            tokio::select! {
                () = sleep(Duration::from_millis(250)) => {}
                l = lines.recv() => {
                    let l = l.ok_or("Manager disconnected")?;
                    heard = Instant::now();
                    if l != b"F" && l != b"OK" {
                        match waiting.pop_front() {
                            Some((cid, room, _)) => {
                                let e = Event::Manager(self.cfg.index, FromManager::Answer(cid, room, verdict(&l)));
                                self.hub.send(e).await.map_err(|_| "stopping")?;
                            }
                            None => self.say(0, "Got extra answer without request"),
                        }
                    }
                }
                m = self.rx.recv() => match m.ok_or("stopping")? {
                    m @ (ToManager::Networks(_) | ToManager::Credentials { .. } | ToManager::Disconnect) => {
                        if self.absorb(m) {
                            self.cut = true;
                            return Ok(());
                        }
                    }
                    m if up => {
                        if let ToManager::Auth { cid, room, .. } = &m {
                            waiting.push_back((*cid, *room, Instant::now()));
                        }
                        self.put_request(&mut o, mef, &m);
                    }
                    _ => {}
                }
            }
            let now = Instant::now();
            if !up && now >= ready {
                up = true;
                self.say(1, "Operating");
                self.hub.send(Event::Manager(self.cfg.index, FromManager::Up)).await.map_err(|_| "stopping")?;
            }
            if now - pinged >= Duration::from_secs(3) {
                pinged = now;
                o.extend(b"P\r\n");
            }
            if now - heard >= silence {
                return Err("Manager timed out".into());
            }
            if waiting.front().is_some_and(|(_, _, t)| now - *t >= silence + Duration::from_millis(4500)) {
                return Err("Detected request without answer on time of timeout".into());
            }
            if !o.is_empty() {
                timeout(silence, w.write_all(&o))
                    .await
                    .map_err(|_| "Manager timed out")?
                    .map_err(write_error)?;
            }
        }
    }

    /// Encodes a message for the manager, if it supports that kind.
    fn put_request(&self, o: &mut Vec<u8>, mef: u64, m: &ToManager) {
        let multiple = mef & EF_MULTIPLE != 0;
        match m {
            ToManager::Auth { net, name, p, ip, .. } => self.auth_request(o, mef, *net, name, p, ip),
            ToManager::Left { net, id } if multiple && !id.is_empty() => {
                o.extend(format!("ZD:{}", packed_int(*net as u64)).bytes());
                put_str(o, id.as_bytes());
                o.extend(b"\r\n");
            }
            ToManager::Left { id, .. } if !id.is_empty() => {
                o.extend(format!("CD:<ID>{id}</ID>\r\n").bytes());
            }
            ToManager::Count { net, n } if multiple => {
                o.extend(format!("ZT:{}{}\r\n", packed_int(*net as u64), packed_int(*n as u64)).bytes());
            }
            ToManager::Confirm(p) if mef & EF_CONFIRM != 0 => {
                o.extend(b"ZE:");
                for v in [&self.cs.encode(&p.email), &self.cs.encode(&p.password), &p.ansi[ON], &p.ansi[NN]] {
                    put_str(o, v);
                }
                let unicode: [&str; 4] =
                    if p.unicode { [&p.email, &p.password, &p.text[ON], &p.text[NN]] } else { [""; 4] };
                unicode.iter().for_each(|v| put_str(o, v.as_bytes()));
                o.extend(b"\r\n");
            }
            _ => {}
        }
    }

    fn auth_request(&self, o: &mut Vec<u8>, mef: u64, net: usize, name: &[u8], p: &Profile, ip: &str) {
        let ip = if self.cfg.substitute_source { "127.0.0.1" } else { ip };
        let empty = Vec::new();
        let ds = if self.cfg.empty_description { &empty } else { &p.ansi[DS] };
        let (ea, pw) = (self.cs.encode(&p.email), self.cs.encode(&p.password));
        if mef & EF_MULTIPLE == 0 {
            o.extend(b"CC:");
            put_tag(o, "EA", &ea);
            put_tag(o, "PW", &pw);
            put_tag(o, "ON", &p.ansi[ON]);
            put_tag(o, "CL", p.client_type.to_string());
            put_tag(o, "BC", &p.ansi[BC]);
            put_tag(o, "NN", &p.ansi[NN]);
            put_tag(o, "CT", &p.ansi[CT]);
            put_tag(o, "NT", name);
            put_tag(o, "DS", ds);
            put_tag(o, "IP", ip);
            return o.extend(b"\r\n");
        }
        let kind = u64::from(p.client_type) + if p.unicode { 4 } else { 0 };
        o.extend(format!("ZC:{}{}", packed_int(net as u64), packed_int(kind)).bytes());
        for v in [&ea[..], &pw, &p.ansi[ON], &p.ansi[BC], &p.ansi[CT], &p.ansi[NN], ds, ip.as_bytes()] {
            put_str(o, v);
        }
        if mef & EF_UTF8 != 0 && p.unicode {
            let ds = if self.cfg.empty_description { "" } else { &p.text[DS] };
            for v in [&p.email, &p.password, &p.text[ON], &p.text[BC], &p.text[CT], &p.text[NN], ds] {
                put_str(o, v.as_bytes());
            }
        }
        o.extend(b"\r\n");
    }
}

impl Hub {
    fn manager_networks(&self, index: usize) -> Networks {
        self.rooms
            .iter()
            .map(|r| (r.cs.encode(&r.cfg.name), r.cfg.name.clone(), r.cfg.managers_mask & 1 << index != 0))
            .collect()
    }

    /// Starts, stops or updates the links after the configuration was read.
    pub fn sync_managers(&mut self, events: &mpsc::Sender<Event>) {
        let cs = self.cfg.charset.clone().unwrap_or_else(Charset::utf8);
        let needed = |i: usize, hub: &Hub| {
            hub.rooms.iter().any(|r| r.mode != ManagerMode::Standalone && r.cfg.managers_mask & 1 << i != 0)
        };
        let mut old = std::mem::take(&mut self.managers);
        for c in &self.cfg.managers.clone() {
            if !needed(c.index, self) {
                continue;
            }
            let nets = self.manager_networks(c.index);
            let m = match old.iter().position(|m| m.cfg == *c && m.charset == cs.name()) {
                Some(n) => {
                    let m = old.swap_remove(n);
                    m.send(ToManager::Networks(nets));
                    m
                }
                None => ManagerHandle::start(c.clone(), nets, cs.clone(), events.clone(), self.log.clone()),
            };
            self.managers.push(m);
        }
        for m in old {
            self.manager_event(m.index(), FromManager::Down);
        }
    }

    /// Asks all managers of the client's room to verify it.
    pub fn ask_managers(&mut self, cid: Cid) {
        self.ask(cid, None);
    }

    /// Asks one manager, or all of them, to verify a client.
    fn ask(&mut self, cid: Cid, only: Option<usize>) {
        let Some(c) = self.clients.get_mut(&cid) else { return };
        let Some(n) = self.rooms.iter().position(|r| r.id == c.room) else { return };
        let room = &self.rooms[n];
        for m in self.managers.iter().filter(|m| only.is_none_or(|i| i == m.index())) {
            let i = m.index();
            let mine = room.mode != ManagerMode::Standalone && room.cfg.managers_mask & 1 << i != 0;
            c.answers[i] = Answer::None;
            if mine && m.up && m.auth_enabled {
                c.answers[i] = Answer::Pending;
                m.send(ToManager::Auth {
                    cid,
                    room: room.id,
                    net: n,
                    name: room.cs.encode(&room.cfg.name),
                    p: Box::new(c.p.clone()),
                    ip: c.addr.ip().to_string(),
                });
            }
        }
    }

    pub fn manager_left(&self, c: &Client) {
        let Some(net) = self.ri(c.room) else { return };
        for m in self.managers.iter().filter(|m| !c.mids[m.index()].is_empty()) {
            m.send(ToManager::Left { net, id: c.mids[m.index()].clone() });
        }
    }

    pub fn report_counts(&mut self) {
        if self.managers.is_empty() {
            return;
        }
        for i in 0..self.rooms.len() {
            let n = self.members(self.rooms[i].id).count();
            if self.rooms[i].reported_count.replace(n) == Some(n) {
                continue;
            }
            for m in self.managers.iter().filter(|m| self.rooms[i].cfg.managers_mask & 1 << m.index() != 0) {
                m.send(ToManager::Count { net: i, n });
            }
        }
    }

    pub fn manager_event(&mut self, index: usize, e: FromManager) {
        let set_up = |hub: &mut Hub, up| {
            hub.managers.iter_mut().filter(|m| m.index() == index).for_each(|m| m.up = up);
        };
        match e {
            FromManager::Up => {
                set_up(self, true);
                self.rooms.iter_mut().for_each(|r| r.reported_count = None);
                self.report_counts();
                let all: Vec<Cid> = self.clients.values().rev().filter(|c| c.online()).map(|c| c.cid).collect();
                all.into_iter().for_each(|cid| self.ask(cid, Some(index)));
            }
            FromManager::Down => {
                set_up(self, false);
                for c in self.clients.values_mut() {
                    c.answers[index] = Answer::None;
                    c.mids[index].clear();
                }
                let waiting: Vec<Cid> = self
                    .clients
                    .values()
                    .filter(|c| matches!(c.phase, Phase::Manager(_)))
                    .map(|c| c.cid)
                    .collect();
                waiting.into_iter().for_each(|cid| self.try_finish_auth(cid));
            }
            FromManager::Answer(cid, room, v) => {
                if !self.clients.get(&cid).is_some_and(|c| c.room == room) {
                    // Gone or moved meanwhile: the manager must not keep it as
                    // logged in to a room it has left.
                    let m = self.managers.iter().find(|m| m.index() == index);
                    if let (Verdict::Id(id), Some(net), Some(m)) = (v, self.ri(room), m) {
                        m.send(ToManager::Left { net, id });
                    }
                    return;
                }
                if let Verdict::Id(id) = &v {
                    self.manager_accepted(cid, index, id);
                }
                let Some(c) = self.clients.get_mut(&cid) else { return };
                c.answers[index] = Answer::Got(v);
                if matches!(c.phase, Phase::Manager(_)) {
                    self.try_finish_auth(cid);
                } else {
                    self.rejudge(cid);
                }
            }
            FromManager::BadPassword => self.run_bad_password_script(index),
        }
    }

    fn run_bad_password_script(&self, index: usize) {
        let Some(m) = self.managers.iter().find(|m| m.index() == index) else { return };
        let c = &m.cfg;
        let Some(program) = c.invalid_password_script.clone() else { return };
        let args = vec![
            index.to_string(),
            c.address.clone(),
            c.port.to_string(),
            c.email.clone(),
            c.present_address.clone(),
            c.present_port.to_string(),
            self.cfg.path.display().to_string(),
            std::process::id().to_string(),
        ];
        self.saver.push(Job::Run(Script { program, args, log: self.cfg.log_exec }));
    }

    /// Disconnects a client whose verdict is no longer good enough.
    pub fn rejudge(&mut self, cid: Cid) {
        let Some(c) = self.clients.get(&cid) else { return };
        if c.answers.contains(&Answer::Pending) {
            return;
        }
        let Some(i) = self.ri(c.room) else { return };
        if let Err((_, cause)) = self.judge(c, &self.rooms[i]) {
            self.drop_client(cid, cause, "");
        }
    }

    fn manager_accepted(&mut self, cid: Cid, index: usize, id: &str) {
        let Some(m) = self.managers.iter().find(|m| m.index() == index) else { return };
        let Some(c) = self.clients.get_mut(&cid) else { return };
        c.mids[index] = id.to_owned();
        let c = &self.clients[&cid];
        let p = &c.p;
        if m.log_debug.load(Relaxed) > 0 {
            self.log_client(c, &format!("MANAGER_AUTH MIDX={index} EMail=`{}`", p.email));
        }
        for other in self.managers.iter().filter(|o| m.cfg.confirm_email_to_mask & 1 << o.index() != 0 && o.up) {
            other.send(ToManager::Confirm(Box::new(p.clone())));
        }
        if let Some(program) = m.cfg.success_auth_script.clone() {
            let key: String = format!("{}\0{}", p.email, p.text[ON]).bytes().map(|b| format!("{b:02X}")).collect();
            let args = vec![
                p.email.clone(),
                p.text[ON].clone(),
                p.password.clone(),
                p.text[BC].clone(),
                p.text[CT].clone(),
                p.text[NN].clone(),
                c.addr.ip().to_string(),
                id.to_owned(),
                index.to_string(),
                m.cfg.address.clone(),
                m.cfg.port.to_string(),
                key,
                String::new(),
            ];
            // Not logged: the arguments contain the client's password.
            self.saver.push(Job::Run(Script { program, args, log: false }));
        }
    }

    pub fn set_room_mode(&mut self, i: usize, mode: ManagerMode) {
        let active = self.managers.iter().any(|m| self.rooms[i].cfg.managers_mask & 1 << m.index() != 0);
        self.rooms[i].mode = if active { mode } else { ManagerMode::Standalone };
        let id = self.rooms[i].id;
        let all: Vec<Cid> = self.members(id).map(|c| c.cid).collect();
        all.into_iter().for_each(|cid| self.rejudge(cid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn challenge_vectors() {
        for (k, a) in [
            ("12345678", "81460"), ("98765432", "21807"), ("34285249", "00675"), ("92670206", "01100"),
            ("00000000", "50050"), ("10203040", "90781"), ("99560964", "92346"), ("99307505", "01700"),
            ("99999999", "24472"), ("83604450", "41865"), ("48121821", "30477"), ("1234abcd", "24422"),
        ] {
            assert_eq!(kp_answer(k.as_bytes().try_into().unwrap()), a, "{k}");
        }
    }
}
