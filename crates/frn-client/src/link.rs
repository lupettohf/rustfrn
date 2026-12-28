//! The session with the FRN server: connecting, backup server, lists, texts.
use crate::{
    config::{BackupMode, Config, DynMode, Target},
    core::{Core, Event},
    files,
    lists::{self, Item, Person},
    net::{self, flag, ConnectError, Info, Link, Msg, Refusal, Session},
    sounds::Sound,
};
use frn_common::{chan::put_str, value::format_time};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Stopped,
    Pause(Instant),
    Connecting,
    LoggingIn,
    Online,
}

pub struct Net {
    /// Work has been started by the user or at program start.
    pub work: bool,
    pub state: State,
    /// Tells events of the current connection from those of earlier ones.
    pub gen: u64,
    pub link: Option<Link>,
    pub info: Info,
    pub target: Target,
    pub on_backup: bool,
    /// Why the last attempt to connect failed.
    pub problem: Option<String>,
    /// Server or room chosen by a DTMF command.
    pub chosen: Option<Target>,
    attempts: i64,
    /// Which of the passwords is in use, see `Core::passwords`.
    password: usize,
    last_write: Instant,
    since: Instant,
    pub probe_gen: u64,
    probe_at: Option<Instant>,
    probe_ok: u32,
    pub clients: Vec<Person>,
    pub count: usize,
    pub networks: Vec<String>,
    pub admins: Vec<Item>,
    pub rights: Vec<Item>,
    pub blocks: Vec<Item>,
    pub mutes: Vec<Item>,
    pub modes: (bool, bool),
    pub notice: String,
    cache: Vec<Person>,
    pub speaker: Option<Person>,
    author: Option<Person>,
    answered: HashMap<(String, String), Instant>,
}

impl Net {
    pub fn new(c: &Config) -> Self {
        let now = Instant::now();
        Self {
            work: false,
            state: State::Stopped,
            gen: 0,
            link: None,
            info: Info::default(),
            target: c.server.main.clone(),
            on_backup: false,
            problem: None,
            chosen: None,
            attempts: c.server.reconnect_count,
            password: 0,
            last_write: now,
            since: now,
            probe_gen: 0,
            probe_at: None,
            probe_ok: 0,
            clients: Vec::new(),
            count: 0,
            networks: Vec::new(),
            admins: Vec::new(),
            rights: Vec::new(),
            blocks: Vec::new(),
            mutes: Vec::new(),
            modes: (false, false),
            notice: String::new(),
            cache: vec![Person::default(); 128],
            speaker: None,
            author: None,
            answered: HashMap::new(),
        }
    }
    pub fn online(&self) -> bool {
        self.state == State::Online
    }
    pub fn has(&self, f: u32) -> bool {
        self.info.flags & f != 0
    }
    pub fn list_mode(&self) -> u32 {
        self.info.flags & 3
    }
    /// Whether the server tells who is in the room, not only how many.
    pub fn has_client_list(&self) -> bool {
        !matches!(self.list_mode(), flag::NOLIST | flag::COUNT)
    }
    pub fn pause(&mut self, d: Duration) {
        self.state = State::Pause(Instant::now() + d);
    }
    pub fn reset_target(&mut self, c: &Config) {
        self.on_backup = false;
        self.chosen = None;
        self.password = 0;
        self.attempts = c.server.reconnect_count;
        self.stop_probe();
    }
    fn stop_probe(&mut self) {
        self.probe_gen += 1;
        self.probe_at = None;
        self.probe_ok = 0;
    }
    pub fn find(&self, id: &str) -> Option<&Person> {
        self.clients.iter().find(|p| p.id == id)
    }
}

impl Core {
    pub fn start_work(&mut self) {
        if self.cfg.web.setup {
            self.log.log("Work: Stopped until the setup on the web page is finished");
        } else if !self.net.work {
            self.net.work = true;
            self.net.problem = None;
            self.log.log("Work: Started");
            self.connect();
        }
    }
    pub fn stop_work(&mut self) {
        if self.net.work {
            self.net.work = false;
            self.net.reset_target(&self.cfg.clone());
            self.log.log("Work: Stopped");
            self.voice.silence();
            self.disconnect(false);
        }
    }

    pub fn reconnect_pause(&mut self, ms: u64) {
        if !self.net.work {
            self.net.state = State::Stopped;
            return;
        }
        if self.cfg.system.log.reconnect_pause {
            self.log.log(&format!("Reconnect pause (ms): {ms}"));
        }
        self.net.pause(Duration::from_millis(ms));
    }

    fn backup_target(&self) -> Option<Target> {
        let s = &self.cfg.server;
        match s.backup_mode {
            BackupMode::None => None,
            BackupMode::Forced => s.forced.clone(),
            BackupMode::Yes => {
                let (address, port) = files::backup_server(&self.cfg)?;
                Some(Target { address, port, network: s.main.network.clone(), use_proxy: s.backup_use_proxy })
            }
        }
    }

    fn connect(&mut self) {
        let backup = if self.net.on_backup { self.backup_target() } else { None };
        self.net.on_backup = backup.is_some();
        let t = self.net.chosen.clone().or(backup).unwrap_or_else(|| self.cfg.server.main.clone());
        let c = self.cfg.clone();
        let passwords = self.passwords(&t.address);
        self.net.password = self.net.password.min(passwords.len() - 1);
        let password = (self.net.password > 0).then(|| passwords[self.net.password].clone());
        let password = password.unwrap_or_else(|| c.auth.password.clone());
        if let Some(p) = net::proxy_for(&c.internet, &t) {
            self.log.log(&format!("Connecting to proxy-server: {:?}:{}:{} ...", p.kind, p.address, p.port).replace("Socks", "SOCKS").replace("Http", "HTTP"));
        }
        self.log.log(&format!("Connecting to FRN Server: {}:{} ...", t.address, t.port));
        self.net.target = t.clone();
        self.net.state = State::Connecting;
        self.net.gen += 1;
        let (gen, tx) = (self.net.gen, self.tx.clone());
        self.net.since = Instant::now();
        let run = move || {
            let r = net::login(&c, &t, &password, crate::VERSION);
            let _ = tx.send(Event::Login(gen, Box::new(r)));
        };
        if let Err(e) = std::thread::Builder::new().spawn(run) {
            self.log.error(&format!("Connecting: {e}"));
            self.reconnect_pause(self.cfg.server.reconnect_interval);
        }
    }

    /// The static password, then the dynamic ones: the stored and the one of
    /// the configuration.
    fn passwords(&self, host: &str) -> Vec<String> {
        let mut l = vec![self.cfg.auth.password.clone()];
        if self.cfg.manager.mode != DynMode::No {
            let more = files::dynamic_password(&self.cfg, host).into_iter().chain([self.cfg.auth.dynamic_password.clone()]);
            for p in more {
                if !p.is_empty() && !l.contains(&p) {
                    l.push(p);
                }
            }
        }
        l
    }

    pub fn logged_in(&mut self, r: Result<Session, ConnectError>) {
        let s = match r {
            Ok(s) => s,
            Err(ConnectError::Failed(e)) => {
                self.log.log(&e);
                let short = e.trim_start_matches("Error of connecting to FRN Server: ").trim_start_matches("Connect error: ");
                self.net.problem = Some(short.into());
                return self.attempt_failed();
            }
            Err(ConnectError::Refused(r)) => return self.refused(r),
        };
        let (info, link, incoming) = s.split();
        let l = |t: &str| self.log.log(t);
        l(&format!("Handshake request as {} client version", self.cfg.server.version));
        l(&format!("Handshaked: client last version {}; server version {}", info.client_version, info.server_version));
        l("Login phase 1 ...");
        l(&format!("Logged in at phase 1 as {}", role_name(info.role)));
        l("Login phase 2 ...");
        l("Logged in at phase 2");
        l("Login phase 3 ...");
        self.save_backup(&info);
        self.net.info = info;
        self.net.link = Some(link);
        self.net.state = State::LoggingIn;
        self.net.last_write = Instant::now();
        self.net.since = Instant::now();
        self.net.clients.clear();
        self.net.count = 0;
        let (gen, tx) = (self.net.gen, self.tx.clone());
        let run = move || {
            let why = incoming.run(|m, size| {
                if tx.send(Event::Net(gen, m)).is_err() {
                    return false;
                }
                if size < 16_384 {
                    return true;
                }
                // Large messages one at a time, or the queue would take all memory.
                let (done, wait) = std::sync::mpsc::channel::<()>();
                tx.send(Event::Call(Box::new(move |_| drop(done)))).is_ok() && {
                    let _ = wait.recv();
                    true
                }
            });
            let _ = tx.send(Event::NetEnd(gen, why));
        };
        if let Err(e) = std::thread::Builder::new().spawn(run) {
            self.log.error(&format!("Connecting: {e}"));
            self.connection_lost();
        }
    }

    fn save_backup(&self, info: &Info) {
        let Some((h, p)) = &info.backup else { return };
        // Only the main server may name its replacement.
        if self.net.on_backup || self.net.chosen.is_some() || files::backup_server(&self.cfg) == Some((h.clone(), *p)) {
            return;
        }
        let m = &self.cfg.server.main;
        match files::save_backup_server(&self.cfg, h, *p) {
            Ok(()) => self.log.log(&format!(
                "New backup server {h}:{p} for main server {}:{} saved in file \"{}\"",
                m.address,
                m.port,
                self.cfg.system.backup_file.display()
            )),
            Err(e) => self.log.error(&format!("Backup server file: {e}")),
        }
    }

    fn refused(&mut self, r: Refusal) {
        let text = match r {
            Refusal::Wrong if self.net.on_backup => "ACCOUNT IS BLOCKED or INVALID PASSWORD",
            Refusal::Wrong => "WRONG AUTH DATA OR PASSWORD",
            Refusal::Block => "ACCOUNT IS BLOCKED",
            Refusal::Dupl => "ACCOUNT IS ALREADY CONNECTED",
            Refusal::Error => "UNKNOWN SERVER ERROR",
        };
        self.net.problem = Some(
            match r {
                Refusal::Wrong => "The server refuses the e-mail address or the password.",
                Refusal::Block => "The server has blocked this account.",
                Refusal::Dupl => "This account is already connected.",
                Refusal::Error => "The server reports an error.",
            }
            .into(),
        );
        if r != Refusal::Wrong {
            self.log.log(&format!("FRN server answer: {text}"));
            self.log.log(&format!("FRN server protocol error: {text}"));
            return if r == Refusal::Error { self.attempt_failed() } else { self.reconnect_pause(self.cfg.server.reconnect_interval) };
        }
        let was_dynamic = self.net.password > 0;
        self.log.log(&format!("FRN server answer: {text}: {}", if was_dynamic { "Dynamic/EMail" } else { "Static" }));
        if !was_dynamic {
            let c = self.cfg.clone();
            if let Some(s) = &c.server.bad_password_script {
                let t = &self.net.target;
                let args = [
                    "C".into(),
                    c.manager.address.clone(),
                    c.manager.port.to_string(),
                    c.auth.email.clone(),
                    t.address.clone(),
                    t.port.to_string(),
                    self.config_path(),
                    Self::pid(),
                ];
                self.exec(s, &args);
            }
        }
        if self.net.password + 1 < self.passwords(&self.net.target.address).len() {
            self.net.password += 1;
            return self.connect();
        }
        self.net.password = 0;
        self.log.log(&format!("FRN server protocol error: {text}: Static{}", if was_dynamic { " & Dynamic" } else { "" }));
        self.attempt_failed();
    }

    /// Counts a failed attempt; after the last one the other server is tried.
    fn attempt_failed(&mut self) {
        self.net.password = 0;
        self.net.attempts -= 1;
        if self.net.attempts <= 0 {
            self.net.attempts = self.cfg.server.reconnect_count;
            if self.net.chosen.take().is_none() {
                let on = !self.net.on_backup && self.backup_target().is_some();
                self.set_backup(on);
            }
        }
        self.reconnect_pause(self.cfg.server.reconnect_interval);
    }

    fn set_backup(&mut self, on: bool) {
        if self.net.on_backup == on {
            return;
        }
        self.net.on_backup = on;
        self.net.stop_probe();
        if on {
            self.net.probe_at = Some(Instant::now());
        }
        if self.cfg.system.log.backup_mode {
            self.log.log(&format!("Backup server mode: {}", if on { "ON" } else { "OFF" }));
        }
    }

    pub fn probed(&mut self, r: Result<(), String>) {
        let m = &self.cfg.server.main;
        if self.cfg.system.log.check_server {
            let state = r.as_ref().map_or_else(|e| format!("OFFLINE: {e}"), |()| "ONLINE".into());
            self.log.log(&format!("Checking FRN server: MAIN: {}:{} is {state}", m.address, m.port));
        }
        let wait = if r.is_ok() {
            self.net.probe_ok += 1;
            3
        } else {
            self.net.probe_ok = 0;
            self.cfg.server.check_interval
        };
        if self.net.probe_ok >= 3 {
            self.set_backup(false);
            self.net.attempts = self.cfg.server.reconnect_count;
            self.disconnect(false);
            self.reconnect_pause(self.cfg.server.reconnect_interval);
        } else {
            self.net.probe_at = Some(Instant::now() + Duration::from_secs(wait));
        }
    }

    /// Ends the connection from our side.
    pub fn disconnect(&mut self, sound: bool) {
        if self.net.link.is_some() {
            self.log.log("Disconnecting ...");
            self.drop_link(sound);
            self.log.log("Disconnected OK");
        } else {
            self.drop_link(false);
        }
    }

    fn drop_link(&mut self, sound: bool) {
        let was_online = self.net.online();
        self.net.gen += 1;
        self.net.link = None;
        self.net.state = State::Stopped;
        self.net.speaker = None;
        self.net.clients.clear();
        self.net.count = 0;
        self.link_lost();
        if was_online {
            self.set_wires(|w| w.connect_on = false);
            if sound {
                self.queue_sound(Sound::Disconnect);
            }
        }
    }

    pub fn connection_lost(&mut self) {
        let early = !self.net.online();
        self.drop_link(true);
        if early {
            return self.attempt_failed();
        }
        self.reconnect_pause(self.cfg.server.reconnect_interval);
    }

    pub fn net_tick(&mut self, now: Instant) {
        if let State::Pause(t) = self.net.state {
            if now >= t {
                self.connect();
            }
        }
        if self.net.probe_at.is_some_and(|t| now >= t) {
            self.net.probe_at = None;
            let (c, tx, gen) = (self.cfg.clone(), self.tx.clone(), self.net.probe_gen);
            let run = move || {
                let _ = tx.send(Event::Probe(gen, net::probe(&c.internet, &c.server.main)));
            };
            if std::thread::Builder::new().spawn(run).is_err() {
                self.net.probe_at = Some(now + Duration::from_secs(self.cfg.server.check_interval));
            }
        }
        if matches!(self.net.state, State::Connecting | State::LoggingIn) {
            let i = &self.cfg.internet;
            let connect = i.connect_timeout + i.proxy.as_ref().map_or(0, |p| p.connect_timeout);
            if now - self.net.since > Duration::from_secs(60 + connect) {
                self.log.log("Login takes too long");
                self.connection_lost();
            }
        }
        let max = self.cfg.server.session_max_time;
        if max > 0 && self.net.online() && now - self.net.since > Duration::from_secs(max as u64) && self.voice.idle() {
            self.log.log("Session expired");
            self.disconnect(false);
            self.reconnect_pause(self.cfg.server.reconnect_interval);
        }
    }

    pub fn send(&mut self, b: Vec<u8>) {
        self.net.last_write = Instant::now();
        if self.net.link.as_ref().is_some_and(|l| !l.send(b)) {
            self.log.log("Server timed out");
            self.connection_lost();
        }
    }

    /// Answers the server's sign of life, unless we have just written.
    fn keepalive(&mut self) {
        if self.net.last_write.elapsed() > Duration::from_millis(450) && !self.voice.transmitting() {
            self.send(b"P\r\n".to_vec());
        }
    }

    pub fn message(&mut self, m: Msg) {
        let count = |c: &Self, what: &str, n: usize| c.log.log(&format!("{what}: {n}"));
        match m {
            Msg::Idle => self.server_idle(),
            Msg::TxApproved => self.tx_approved(),
            Msg::Sound(idx, data) => {
                let who = if self.net.has_client_list() {
                    usize::from(idx).checked_sub(1).and_then(|i| self.net.clients.get(i).cloned())
                } else {
                    None
                };
                let who = who.or_else(|| self.net.speaker.clone()).unwrap_or_default();
                self.sound(who, &data);
            }
            Msg::Ack => {}
            Msg::List(l) => {
                self.log_clients(&l);
                self.net.count = l.len();
                let own = l.iter().find(|p| p.id == self.net.info.id).map(|p| p.status);
                self.net.clients = l;
                let want = self.cfg.server.status;
                if self.cfg.server.zadrot && self.net.online() && own.is_some_and(|s| s != want) {
                    self.send(format!("ST:{want}\r\n").into_bytes());
                }
            }
            Msg::Edits(e) => {
                for e in e {
                    if !lists::apply(&mut self.net.clients, e) {
                        self.log.error("PROTO: Client list does not match its changes");
                        return self.connection_lost();
                    }
                }
                let l = std::mem::take(&mut self.net.clients);
                self.log_clients(&l);
                self.net.count = l.len();
                self.net.clients = l;
            }
            Msg::Count(n) => {
                self.net.count = n;
                count(self, "Clients", n);
            }
            Msg::Networks(n) => {
                count(self, "Networks", n.len());
                self.net.networks = n;
                if self.net.state == State::LoggingIn {
                    self.session_ready();
                }
            }
            Msg::Admins(l) => {
                count(self, "Administrators", l.len());
                self.net.admins = l;
            }
            Msg::Rights(l) => {
                count(self, "Access list", l.len());
                self.net.rights = l;
            }
            Msg::Blocks(l) => {
                count(self, "Blocked clients", l.len());
                self.net.blocks = l;
            }
            Msg::Mutes(l) => {
                count(self, "Muted clients", l.len());
                self.net.mutes = l;
            }
            Msg::Modes(c, t) => {
                count(self, "Modes", 2);
                self.net.modes = (c, t);
            }
            Msg::Notice(t) => {
                count(self, "Notices", 1);
                self.net.notice = t;
            }
            Msg::Speaker(p) => self.net.speaker = Some(p),
            Msg::Author(p) => self.net.author = Some(p),
            Msg::CacheSet(n, p) => self.net.cache[n] = p,
            Msg::CacheSpeaker(n) => self.net.speaker = Some(self.net.cache[n].clone()),
            Msg::CacheAuthor(n) => self.net.author = Some(self.net.cache[n].clone()),
            Msg::Text { from, text, private } => self.text_received(&from, &text, private),
            Msg::Changed(i) => {
                let old = &self.net.info;
                self.net.info = Info { client_version: old.client_version, server_version: old.server_version, ..*i };
                self.log.log(&format!("Network is changed by server: {}", self.net.info.network));
                self.log_extensions();
            }
        }
        self.keepalive();
    }

    fn log_extensions(&self) {
        let i = &self.net.info;
        let mut f: Vec<String> = net::flag_names(i.flags).into_iter().map(str::to_owned).collect();
        f.push(format!("ID={}", i.id));
        f.extend(i.speech_limit.map(|t| format!("SpeechLimitTime={t}")));
        self.log.log(&format!("FRN protocol extensions: {}", f.join(", ")));
    }

    fn session_ready(&mut self) {
        self.net.state = State::Online;
        self.net.problem = None;
        self.net.attempts = self.cfg.server.reconnect_count;
        let i = &self.net.info;
        let t = &self.net.target;
        let forced = self.cfg.server.backup_mode == BackupMode::Forced;
        let kind = match (self.net.on_backup, forced) {
            (false, _) => "MAIN SERVER",
            (true, false) => "BACKUP SERVER",
            (true, true) => "FORCED SERVER",
        };
        let network = if i.network.is_empty() { t.network.clone() } else { i.network.clone() };
        let (host, port) = (t.address.clone(), t.port);
        self.log.log("Logged in at phase 3");
        self.log.log(&format!("FRN protocol is initiated: {kind}: {host}:{port}:{network}"));
        self.log_extensions();
        if !i.build.is_empty() {
            let up = i.uptime.map_or(String::new(), |u| format!(", Uptime={}", format_time(u as i64)));
            self.log.log(&format!("FRN server info: AlterFRN={}, ManagerMode={}{up}", i.build, i.manager_mode));
        }
        if !i.notice.is_empty() {
            self.log.log(&format!("Access information: {}", i.notice));
        }
        self.set_wires(|w| w.connect_on = true);
        let file = self.connect_table.connect_sound(&host, port, &network);
        self.queue_sound_file(Sound::Connect, file);
        if let Some(e) = self.cfg.sounds.connect_ext.clone() {
            self.exec_ext(&e, "CONNECT", "");
        }
    }

    // ---- texts

    fn person(&self, id: &str) -> Person {
        let author = self.net.author.as_ref().filter(|a| a.id == id);
        self.net.find(id).or(author).cloned().unwrap_or(Person { id: id.into(), ..Person::default() })
    }

    /// Somebody as the log shows them.
    pub fn shown(&self, who: &Person) -> String {
        let d = self.cfg.system.rx_delimiter;
        if self.cfg.system.log.rx_long || who.id.is_empty() { who.log_fields(d) } else { format!("{}{d} {}", who.callsign, who.city) }
    }

    fn text_received(&mut self, from: &str, text: &[String], private: bool) {
        let who = self.person(from);
        let kind = if private { "Private" } else { "Public" };
        self.log.log(&format!("{kind} message from: {}", self.shown(&who)));
        for l in text.iter().take(20) {
            self.log.log(&format!("> {}", l.chars().take(1000).collect::<String>()));
        }
        if text.len() > 20 {
            self.log.log(&format!("> ... {} more lines", text.len() - 20));
        }
        let name = if who.callsign.is_empty() { from } else { &who.callsign };
        self.chat.add(name, from, &text.join("\n"), private, from == self.net.info.id);
        let c = self.cfg.clone();
        if let Some(s) = &c.message.hook_script {
            let args = [
                text.first().cloned().unwrap_or_default(),
                if private { "P" } else { "A" }.into(),
                who.callsign.clone(),
                who.city.clone(),
                who.band.clone(),
                who.description.clone(),
                who.country.clone(),
                who.id.clone(),
                self.config_path(),
                Self::pid(),
            ];
            self.exec(s, &args);
        }
        if !private || c.message.auto_response.is_empty() || from == self.net.info.id {
            return;
        }
        if c.message.loop_protection {
            let limit = Duration::from_secs(c.message.loop_protection_time);
            self.net.answered.retain(|_, t| t.elapsed() < limit);
            let key = (from.to_owned(), text.join("\n"));
            if self.net.answered.len() > 1000 || self.net.answered.contains_key(&key) {
                return;
            }
            self.net.answered.insert(key, Instant::now());
        }
        self.send_text(from, &c.message.auto_response);
        self.log.log("Automatic private reply is sent");
    }

    /// An empty `to` addresses everybody.
    pub fn send_text(&mut self, to: &str, text: &str) {
        let text: String = text.replace("\\n", " ").chars().filter(|c| !c.is_control()).take(net::MAX_TEXT).collect();
        let ansi = self.cfg.auth.charset.encode(&text);
        let mut o;
        if self.net.has(flag::UTF8) {
            o = b"TME:".to_vec();
            put_str(&mut o, to.as_bytes());
            put_str(&mut o, &ansi);
            put_str(&mut o, text.as_bytes());
        } else {
            o = format!("TM:<ID>{to}</ID><MS>").into_bytes();
            o.extend(ansi);
            o.extend(b"</MS>");
        }
        o.extend(b"\r\n");
        self.send(o);
        if to.is_empty() {
            self.log.log("Sent public message: ");
        } else {
            self.log.log(&format!("Sent private message to: {}", self.shown(&self.person(to))));
        }
        self.log.log(&format!(">> {text}"));
        // Public messages come back from the server, if they are received at all.
        if !to.is_empty() || !self.cfg.server.messages_from_server {
            self.chat.add(&self.cfg.auth.callsign.clone(), to, &text, !to.is_empty(), true);
        }
    }
}

pub fn role_name(r: u8) -> &'static str {
    ["USER", "ADMIN", "NETOWNER", "SERVOWNER"][usize::from(r.min(3))]
}
