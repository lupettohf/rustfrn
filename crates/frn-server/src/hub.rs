//! The server core. A single task owns all state and handles every event, so
//! there are no locks and each action is seen by everyone in the same order.
use crate::{
    cause::Cause,
    config::{AccessInfoMode, Config, ManagerMode, RoomDefaults},
    conn::{Cid, Event, Limits, Out},
    intflags::{self, IntFlags},
    networks::RoomConfig,
    lists::Entry,
    proto::{self, *},
    saver::{Job, Saver, Script},
    speech::{Parrot, Speaker},
    store::{self, Admin, Mode, Notice, Person, Record, Right, Rooms, Sanction},
    sysman::{ManagerHandle, Verdict},
};
use bytes::Bytes;
use frn_common::{charset::Charset, log::Logger};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    net::{IpAddr, SocketAddr},
    sync::{atomic::Ordering::Relaxed, Arc},
    time::{Duration, Instant},
};

pub const BUILD: &str =
    if cfg!(windows) { "r7348(2022-10-13)-Windows-amd64-rust" } else { "r7348(2022-10-13)-Linux-amd64-rust" };
pub const PARROT_CID: Cid = 0;
pub const TICK: Duration = Duration::from_millis(500);

pub const USER: u8 = 0;
pub const ADMIN: u8 = 1;
pub const NETOWNER: u8 = 2;
pub const OWNER: u8 = 3;

/// Lists that still have to be sent to a client on the next tick.
pub mod want {
    pub const BLOCKS: u8 = 1;
    pub const MUTES: u8 = 2;
    pub const ADMINS: u8 = 4;
    pub const MODES: u8 = 8;
    pub const RIGHTS: u8 = 16;
    pub const NOTICE: u8 = 32;
    pub const NETS: u8 = 64;
    pub const ALL: u8 = 127;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Hello,
    Kp,
    /// Waiting for the system manager(s).
    Manager(Instant),
    /// Accepted, joins the room at the first tick after this moment.
    Login(Instant),
    Online,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Answer {
    #[default]
    None,
    Pending,
    Got(Verdict),
}

pub struct Client {
    pub cid: Cid,
    pub addr: SocketAddr,
    pub out: Out,
    pub phase: Phase,
    pub over_limit: Option<Cause>,
    pub vx: i64,
    pub vx_text: String,
    /// Extensions that make sense, before looking at room and role.
    pub asked: u32,
    pub flags: u32,
    pub p: Profile,
    pub room: u32,
    pub role: u8,
    pub status: u8,
    pub since: Instant,
    pub newbie: bool,
    /// The room it was moved from.
    pub moved: Option<String>,
    pub list_synced: bool,
    pub want: u8,
    pub int_flags: u8,
    /// Since when it reads too slowly.
    pub slow_since: Option<Instant>,
    pub back: Option<(Instant, String)>,
    pub answers: [Answer; 4],
    pub mids: [String; 4],
    pub pending_tx: bool,
    pub fake_tx: bool,
    /// Audio received ahead of real time, for flood detection.
    pub media_ms: u64,
    pub media_since: Instant,
    pub cache_seen: [u64; CACHE_SLOTS],
    pub last_speaker: Option<usize>,
    pub last_author: Option<usize>,
    /// A manager or the owner's password has confirmed who this is.
    pub proven: bool,
    pub chat: Bucket,
    commands: Bucket,
}

pub const CACHE_SLOTS: usize = 32;

impl Client {
    pub fn online(&self) -> bool {
        self.phase == Phase::Online
    }
    pub fn has(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }
    pub fn format(&self) -> u32 {
        self.flags & 3
    }
    /// Clients of the newer formats always get their list, as in the original.
    pub fn set_int_flags(&mut self, f: u8) {
        self.int_flags = if self.has(UTF8) || self.format() == 3 { f & !intflags::NO_LIST } else { f };
    }
    pub fn aggregated(&self) -> bool {
        self.int_flags & intflags::AGGREGATE_LIST != 0 && self.format() == 0
    }
    pub fn send(&self, b: impl Into<Bytes>) {
        self.out.send(b.into());
    }
    pub fn person(&self) -> Person {
        Person {
            country: self.p.text[NN].clone(),
            city: self.p.text[CT].clone(),
            band: self.p.text[BC].clone(),
            callsign: self.p.text[ON].clone(),
            client_type: self.p.client_type,
            unicode: self.p.unicode,
        }
    }
    /// The role as named in handshake answers.
    fn access_level(&self) -> &'static str {
        match self.role {
            OWNER => "OWNER",
            NETOWNER if self.vx < 2_012_003 => "OWNER",
            NETOWNER => "NETOWNER",
            ADMIN => "ADMIN",
            _ => "OK",
        }
    }
    fn put_flags(&self, o: &mut Vec<u8>) {
        if self.flags != 0 {
            put_tag(o, "SEF", self.flags.to_string());
        }
    }
}

#[derive(Default, Clone)]
pub struct CacheSlot {
    pub cid: Cid,
    pub record: Vec<u8>,
    pub version: u64,
    pub used: u64,
}

pub struct Room {
    pub id: u32,
    pub cfg: RoomConfig,
    pub cs: Charset,
    pub mode: ManagerMode,
    /// The list as last sent; positions in audio messages refer to it.
    pub list: Vec<Entry>,
    pub dirty: bool,
    pub conn_only: bool,
    pub talk_only: bool,
    pub notice: String,
    pub speaker: Option<Speaker>,
    pub last_speech_end: Option<Instant>,
    pub parrot: Option<Parrot>,
    pub cache: Vec<CacheSlot>,
    pub reported_count: Option<usize>,
    /// Not before this will the client list be sent again.
    pub list_after: Instant,
}

impl Room {
    /// The room's name in the encoding a client understands.
    fn name_for(&self, c: &Client) -> Vec<u8> {
        if c.has(UTF8) { self.cfg.name.clone().into_bytes() } else { self.cs.encode(&self.cfg.name) }
    }

    /// Appends the access notice, which is empty if it is not to be shown.
    fn put_notice(&self, o: &mut Vec<u8>, c: &Client) {
        let show = match self.cfg.access_info {
            AccessInfoMode::Always => true,
            AccessInfoMode::Never => false,
            AccessInfoMode::Original => self.conn_only || self.talk_only,
        };
        let notice = if show { self.notice.as_str() } else { "" };
        if c.has(UTF8) && !notice.is_empty() {
            put_tag(o, "MTT", notice);
        } else {
            put_tag(o, "MT", self.cs.encode(notice));
        }
    }

    fn put_speech_limit(&self, o: &mut Vec<u8>) {
        if self.cfg.opts.speech_limit {
            put_tag(o, "TT", self.cfg.opts.max_speech_time.to_string());
        }
    }
}

/// Who performed a moderation action.
#[derive(Clone)]
pub struct Actor {
    pub call: String,
    pub role: u8,
    pub id: String,
    /// The callsign came in UTF-8.
    pub unicode: bool,
}

#[derive(Default)]
struct AddressUse {
    open: usize,
    recent: VecDeque<Instant>,
}

pub struct Hub {
    pub cfg: Arc<Config>,
    pub log: Arc<Logger>,
    pub saver: Saver,
    pub limits: Arc<Limits>,
    pub started: Instant,
    pub log_level: u8,
    pub rooms: Vec<Room>,
    next_room: u32,
    pub clients: BTreeMap<Cid, Client>,
    addresses: HashMap<IpAddr, AddressUse>,
    pub mutes: Vec<Sanction>,
    pub blocks: Vec<Sanction>,
    pub admins: Vec<Admin>,
    pub rights: Vec<Right>,
    pub owner_call: String,
    pub owner_unicode: bool,
    pub flags: IntFlags,
    /// Flags set at run time through the command channel: (room, id).
    pub flag_edits: HashMap<(String, String), u8>,
    pub managers: Vec<ManagerHandle>,
    pub script_counter: u32,
    pub version: u64,
    pub hugesound: Vec<(Cid, u32)>,
    /// Set to end the main loop.
    pub stopping: Option<&'static str>,
    /// Work for the main loop after a configuration change.
    pub rebind: bool,
    /// Client ports that could not be opened, with the reason.
    pub closed_ports: Vec<String>,
    pub resync_managers: bool,
    pub refresh_web: bool,
    /// Data files that differ from what is in memory, one bit each.
    unsaved: u8,
    save_at: Instant,
    /// Limits and notices of rooms that are gone, should they come back.
    pub parked: HashMap<String, (bool, bool, String)>,
    pub chat: crate::web::Chat,
}

/// Everybody behind an IPv6 /64 counts as one address, as one subscriber can
/// use all of it.
pub fn origin(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(a) => IpAddr::V6((u128::from(a) >> 64 << 64).into()),
        v4 => v4,
    }
}

/// A budget of actions that fills up with time.
#[derive(Clone)]
pub struct Bucket {
    left: f64,
    at: Instant,
}
impl Bucket {
    pub fn full(size: f64) -> Self {
        Self { left: size, at: Instant::now() }
    }
    pub fn take(&mut self, per_sec: f64, size: f64) -> bool {
        let now = Instant::now();
        self.left = (self.left + (now - self.at).as_secs_f64() * per_sec).min(size);
        self.at = now;
        let ok = self.left >= 1.0;
        if ok {
            self.left -= 1.0;
        }
        ok
    }
}
/// Messages and commands per second and in one burst.
pub const CHAT_RATE: (f64, f64) = (5.0, 20.0);
const COMMAND_RATE: (f64, f64) = (20.0, 200.0);

/// Wall clock in Unix seconds.
pub fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    Admins,
    Mutes,
    Blocks,
    Modes,
    Rights,
    Notices,
}

pub struct RoomNames<'a>(pub &'a [Room]);
impl Rooms for RoomNames<'_> {
    fn canonical(&self, name: &str) -> Option<String> {
        let n = name.trim().to_lowercase();
        self.0.iter().find(|r| r.cfg.name.to_lowercase() == n).map(|r| r.cfg.name.clone())
    }
    fn charset(&self, name: &str) -> Charset {
        self.0.iter().find(|r| r.cfg.name == name).map_or_else(Charset::utf8, |r| r.cs.clone())
    }
}

/// Compares without telling by the time taken where the difference is.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

impl Hub {
    pub fn new(cfg: Arc<Config>, log: Arc<Logger>, limits: Arc<Limits>) -> Self {
        let mut hub = Self {
            saver: Saver::new(log.clone()),
            log,
            limits,
            started: Instant::now(),
            log_level: cfg.room.log_client_level.min(7),
            rooms: Vec::new(),
            next_room: 1,
            clients: BTreeMap::new(),
            addresses: HashMap::new(),
            mutes: Vec::new(),
            blocks: Vec::new(),
            admins: Vec::new(),
            rights: Vec::new(),
            owner_call: String::new(),
            owner_unicode: false,
            flags: IntFlags::default(),
            flag_edits: HashMap::new(),
            managers: Vec::new(),
            script_counter: 0,
            version: 0,
            hugesound: Vec::new(),
            stopping: None,
            rebind: false,
            closed_ports: Vec::new(),
            resync_managers: false,
            refresh_web: false,
            unsaved: 0,
            save_at: Instant::now(),
            parked: HashMap::new(),
            chat: Default::default(),
            cfg,
        };
        hub.publish_limits();
        hub
    }

    pub fn publish_limits(&mut self) {
        self.limits.handshake.store(self.cfg.handshake_timeout as u64, Relaxed);
        self.limits.activity.store(self.cfg.activity_timeout as u64, Relaxed);
        self.limits.rate.store(self.cfg.max_per_address_rate as u64, Relaxed);
        self.limits.window.store(self.address_window().as_secs(), Relaxed);
    }

    // ---- rooms -------------------------------------------------------

    pub fn make_room(&mut self, cfg: RoomConfig) -> Room {
        let id = self.next_room;
        self.next_room += 1;
        Room {
            id,
            cs: cfg.charset.clone().unwrap_or_else(Charset::utf8),
            mode: cfg.opts.manager_mode,
            parrot: Parrot::new(&cfg, &self.log),
            cfg,
            list: Vec::new(),
            dirty: true,
            conn_only: false,
            talk_only: false,
            notice: String::new(),
            speaker: None,
            last_speech_end: None,
            cache: Vec::new(),
            reported_count: None,
            list_after: Instant::now(),
        }
    }

    pub fn ri(&self, room: u32) -> Option<usize> {
        self.rooms.iter().position(|r| r.id == room)
    }

    /// Exact name, or the name in the room's own charset.
    pub fn find_room(&self, name: &str) -> Option<usize> {
        self.rooms.iter().position(|r| r.cfg.name == name)
    }

    fn pick_room(&self, h: &Hello) -> usize {
        let by = |f: &dyn Fn(&Room) -> bool| self.rooms.iter().position(f);
        let enc = |r: &Room| r.cs.encode(&r.cfg.name);
        h.net_text
            .as_ref()
            .and_then(|n| by(&|r| r.cfg.name == *n))
            .or_else(|| by(&|r| r.cfg.name.as_bytes() == h.net_ansi))
            .or_else(|| by(&|r| enc(r) == h.net_ansi))
            .or_else(|| by(&|r| enc(r).eq_ignore_ascii_case(&h.net_ansi)))
            .or_else(|| by(&|r| r.cfg.name == self.cfg.default_network))
            .unwrap_or(0)
    }

    pub fn members(&self, room: u32) -> impl Iterator<Item = &Client> {
        self.clients.values().filter(move |c| c.room == room && c.online())
    }

    // ---- roles and restrictions --------------------------------------

    pub fn role_of(&self, email: &str, id: &str, room: &Room) -> u8 {
        if email == self.cfg.owner_email {
            OWNER
        } else if room.cfg.owners.iter().any(|o| o == email) {
            NETOWNER
        } else if self.admins.iter().any(|a| a.room == room.cfg.name && a.id == id) {
            ADMIN
        } else {
            USER
        }
    }

    /// The role somebody really gets: more than an ordinary user only with the
    /// proof that this server demands.
    pub fn proven_role(&self, c: &Client, room: &Room) -> u8 {
        let role = self.role_of(&c.p.email, &c.p.id, room);
        let demanded = match role {
            USER => false,
            OWNER if !self.cfg.owner_password.is_empty() => true,
            _ => self.cfg.proven_roles.unwrap_or(matches!(room.mode, ManagerMode::Light | ManagerMode::Frn)),
        };
        if demanded && !c.proven { USER } else { role }
    }
    fn is_proven(&self, c: &Client) -> bool {
        let pw = &self.cfg.owner_password;
        c.answers.iter().any(|a| matches!(a, Answer::Got(Verdict::Id(_))))
            || !pw.is_empty() && c.p.email == self.cfg.owner_email && same(pw.as_bytes(), c.p.password.as_bytes())
    }

    fn active(list: &[Sanction], room: &str, id: &str) -> bool {
        let now = now_unix();
        list.iter().any(|s| s.id == id && s.room == room && !s.expired(now))
    }
    pub fn is_muted(&self, room: &str, id: &str) -> bool {
        Self::active(&self.mutes, room, id)
    }
    pub fn is_blocked(&self, room: &str, id: &str) -> bool {
        Self::active(&self.blocks, room, id)
    }
    pub fn right<'a>(&'a self, room: &str, email: &str) -> Option<&'a Right> {
        self.rights.iter().find(|r| r.room == room && r.email == email)
    }
    pub fn may_talk(&self, room: &Room, c: &Client) -> bool {
        !room.talk_only
            || c.role >= NETOWNER
            || self.right(&room.cfg.name, &c.p.email).is_some_and(|r| r.marked)
    }

    /// Why this person cannot be in the room, apart from connection limits.
    pub fn refuse(&self, cid: Cid, p: &Profile, role: u8, room: &Room) -> Option<(&'static str, Cause)> {
        let mates = || self.clients.values().filter(|c| {
            // Whoever a manager is still checking may be an impostor.
            c.cid != cid && c.room == room.id && !matches!(c.phase, Phase::Hello | Phase::Manager(_))
        });
        if mates().count() >= room.cfg.max_clients {
            return Some(("BLOCK", Cause::MaxClients));
        }
        if mates().any(|c| c.p.id == p.id) {
            return Some((self.dupl_answer(), Cause::ServerDupl));
        }
        // Clients with and without Unicode see different names: compare both.
        let calls = |p: &Profile| {
            [p.text[ON].clone(), room.cs.decode(&p.ansi[ON])]
                .map(|n| n.split(',').next().unwrap_or("").trim().to_lowercase())
        };
        let own = calls(p);
        if room.cfg.opts.uniq_callsign && mates().any(|c| calls(&c.p).iter().any(|n| own.contains(n))) {
            return Some((self.dupl_answer(), Cause::ServerDupl));
        }
        if role == USER && self.is_blocked(&room.cfg.name, &p.id) {
            return Some(("BLOCK", Cause::AdminBlock));
        }
        if room.conn_only && role < NETOWNER && self.right(&room.cfg.name, &p.email).is_none() {
            return Some(("BLOCK", Cause::AdminBlock));
        }
        None
    }

    /// Refused for nothing else than missing in the access list.
    fn only_unlisted(&self, c: &Client, room: &Room) -> bool {
        room.conn_only
            && c.role < NETOWNER
            && self.right(&room.cfg.name, &c.p.email).is_none()
            && !self.is_blocked(&room.cfg.name, &c.p.id)
    }

    /// How a second login of the same person is refused.
    fn dupl_answer(&self) -> &'static str {
        if self.cfg.disable_dupl { "BLOCK" } else { "DUPL" }
    }

    /// Whether this role overrides connection limits and the system manager.
    fn privileged(o: &RoomDefaults, role: u8) -> bool {
        match role {
            OWNER => o.allow_server_owner,
            NETOWNER => o.allow_network_owner,
            ADMIN => o.allow_admin,
            _ => false,
        }
    }

    /// The requested extensions that room and role permit.
    fn grant(asked: u32, role: u8, o: &RoomDefaults) -> u32 {
        let mut f = asked;
        if !o.short_frames {
            f &= !SHORT_FRAMES;
        }
        if !o.temp_mute_block || role < ADMIN {
            f &= !TEMP_MUTE_BLOCK;
        }
        if role < NETOWNER {
            f &= !MOVE_CLIENT;
        }
        f
    }

    // ---- connection life cycle ---------------------------------------

    pub fn handle(&mut self, e: Event) {
        match e {
            Event::Open { cid, addr, out } => self.open(cid, addr, out),
            Event::Line(cid, l) => self.line(cid, &l),
            Event::Audio(cid, d) => self.audio(cid, d),
            Event::Closed(cid, cause, text) => {
                let kp = self.clients.get(&cid).is_some_and(|c| c.phase == Phase::Kp);
                let cause = if kp && cause == Cause::Timeout { Cause::KpAnswerTimeout } else { cause };
                let extra = if text.is_empty() { text } else { format!(" ERROR_TEXT=`{text}`") };
                self.drop_client(cid, cause, &extra);
            }
            Event::Command(req, reply) => {
                let _ = reply.send(self.command(&req));
            }
            Event::ReopenLog => {
                if self.cfg.log_reopen {
                    self.log.log("Reopen log file");
                }
                self.log.reopen();
            }
            Event::Reload => {
                let _ = self.reload_and_log();
            }
            Event::Manager(i, e) => self.manager_event(i, e),
            Event::Call(f) => f(self),
            Event::Stop(_) => {}
        }
    }

    fn open(&mut self, cid: Cid, addr: SocketAddr, out: Out) {
        if self.log_level >= 5 {
            self.log.log(&format!("Client: {} {}  CONNECT", addr.ip(), addr.port()));
        }
        let now = Instant::now();
        let window = self.address_window();
        let a = self.addresses.entry(origin(addr.ip())).or_default();
        a.open += 1;
        while a.recent.front().is_some_and(|t| now - *t > window) {
            a.recent.pop_front();
        }
        a.recent.push_back(now);
        let too_fast = a.recent.len() > self.cfg.max_per_address_rate;
        if too_fast {
            // Bound the bookkeeping while a flood lasts.
            a.recent.pop_front();
        }
        let (open, total) = (a.open, self.clients.len() + 1);
        let per_address = self.cfg.max_per_address.unwrap_or(usize::MAX);
        let over = if total > self.cfg.max_total_connections {
            Some(Cause::LimitPerServer)
        } else {
            (open > per_address).then_some(Cause::LimitPerAddress)
        };
        self.clients.insert(cid, Client {
            cid,
            addr,
            out,
            phase: Phase::Hello,
            over_limit: over,
            vx: 0,
            vx_text: String::new(),
            asked: 0,
            flags: 0,
            p: Profile::default(),
            room: 0,
            role: USER,
            status: 0,
            since: now,
            newbie: false,
            moved: None,
            list_synced: false,
            want: 0,
            int_flags: 0,
            slow_since: None,
            back: None,
            answers: Default::default(),
            mids: Default::default(),
            pending_tx: false,
            fake_tx: false,
            media_ms: 0,
            media_since: now,
            cache_seen: [0; CACHE_SLOTS],
            last_speaker: None,
            last_author: None,
            proven: false,
            chat: Bucket::full(CHAT_RATE.1),
            commands: Bucket::full(COMMAND_RATE.1),
        });
        if too_fast {
            self.drop_client(cid, Cause::TooFastConnections, "");
        } else if let Some(cause) = over {
            // Owners may exceed the limits, but only by a few connections.
            if total > self.cfg.max_total_connections + 32 || open > per_address.saturating_add(4) {
                self.drop_client(cid, cause, "");
            }
        }
    }

    /// Ends a connection and tells everybody who needs to know.
    pub fn drop_client(&mut self, cid: Cid, cause: Cause, extra: &str) {
        let Some(c) = self.clients.get(&cid) else { return };
        let (name, level) = cause.info();
        let room_level = self
            .ri(c.room)
            .map_or(self.log_level, |i| self.rooms[i].cfg.opts.log_client_level);
        if level <= room_level {
            let attrs = if c.phase == Phase::Hello { String::new() } else { format!(" {}", self.attrs(c)) };
            self.log_client(c, &format!("{name}{extra}{attrs}"));
        }
        let room = c.room;
        self.stop_if_speaking(cid);
        let Some(c) = self.clients.remove(&cid) else { return };
        if let Some(a) = self.addresses.get_mut(&origin(c.addr.ip())) {
            a.open = a.open.saturating_sub(1);
        }
        self.manager_left(&c);
        if let Some(i) = self.ri(room) {
            self.rooms[i].dirty = true;
        }
    }

    pub fn log_client(&self, c: &Client, text: &str) {
        self.log.log(&format!("Client: {} {}  {text}", c.addr.ip(), c.addr.port()));
    }

    pub fn attrs(&self, c: &Client) -> String {
        let mut v = Vec::new();
        let mut put = |k: &str, s: &str| {
            if !s.is_empty() {
                v.push(format!("{k}=`{s}`"));
            }
        };
        put("EMail", &c.p.email);
        put("Call", &c.p.text[ON]);
        put("Net", self.ri(c.room).map_or("", |i| &self.rooms[i].cfg.name));
        for (i, m) in c.mids.iter().enumerate() {
            put(&format!("MID{i}"), m);
        }
        put("SID", &c.p.id);
        put("City", &c.p.text[CT]);
        put("Band", &c.p.text[BC]);
        v.push(format!("Descr=`{}`", c.p.text[DS]));
        let mut put = |k: &str, s: &str| {
            if !s.is_empty() {
                v.push(format!("{k}=`{s}`"));
            }
        };
        put("Country", &c.p.text[NN]);
        match c.role {
            ADMIN => v.push("Priv=ADMIN".into()),
            NETOWNER => v.push("Priv=NETOWNER".into()),
            OWNER => v.push("Priv=SERVOWNER".into()),
            _ => {}
        }
        if c.flags != 0 {
            v.push(proto::flag_text(c.flags));
        }
        v.push(format!("[{}]", if c.format() != 0 { " EXTENDED" } else { "" }));
        v.join(" ")
    }

    fn line(&mut self, cid: Cid, l: &[u8]) {
        let Some(c) = self.clients.get_mut(&cid) else { return };
        match c.phase {
            Phase::Hello => self.hello(cid, l),
            Phase::Kp => {
                c.phase = Phase::Login(Instant::now());
            }
            Phase::Manager(_) => {
                // Keepalives are harmless; anything else is out of turn.
                if l != b"P" && l != b"-" {
                    self.drop_client(cid, Cause::ByPeer, "");
                }
            }
            Phase::Login(_) | Phase::Online => {
                if l != b"P" && !c.commands.take(COMMAND_RATE.0, COMMAND_RATE.1) {
                    return;
                }
                if let Err(cause) = self.client_command(cid, l) {
                    let extra = if cause == Cause::InvalidCommand {
                        format!(" WRONG_CMD=`{}`", excerpt(l))
                    } else {
                        String::new()
                    };
                    self.drop_client(cid, cause, &extra);
                }
            }
        }
    }

    fn hello(&mut self, cid: Cid, l: &[u8]) {
        let mut h = match proto::parse_hello(l, &self.cfg) {
            Ok(h) => h,
            Err(Refusal::Close(cause, why)) => {
                self.log_refusal(cid, &why);
                return self.drop_client(cid, cause, &format!(": {}", excerpt(l)));
            }
            Err(Refusal::Block(first, why)) => {
                self.log_refusal(cid, &why);
                self.reply_refused(cid, &first, "BLOCK", None);
                return self.drop_client(cid, Cause::ServerBlock, &format!(": {}", excerpt(l)));
            }
        };
        let i = self.pick_room(&h);
        h.profile.decode(&self.rooms[i].cs);
        let role = self.role_of(&h.profile.email, &h.profile.id, &self.rooms[i]);
        let Some(c) = self.clients.get_mut(&cid) else { return };
        c.vx = h.vx;
        c.vx_text = h.vx_text;
        c.asked = h.flags;
        c.flags = h.flags;
        c.role = role;
        c.p = h.profile;
        c.room = self.rooms[i].id;
        c.phase = Phase::Manager(Instant::now() + Duration::from_secs(self.cfg.activity_timeout as u64));
        let c = &self.clients[&cid];
        if self.log_level >= 5 {
            self.log_client(c, &format!("HANDSHAKE_STR_OK: {}", mask_password(&String::from_utf8_lossy(l))));
            if c.asked != 0 {
                let names = proto::asked_text(c.asked);
                self.log_client(c, &format!("Requested AlterFRN Client-Server extension flags: {}: {names}", c.asked));
            }
        }
        if let Some((al, cause)) = self.refuse(cid, &c.p, role, &self.rooms[i]) {
            return self.reject(cid, al, cause);
        }
        if let Some(cause) = c.over_limit {
            if !Self::privileged(&self.rooms[i].cfg.opts, role) {
                return self.drop_client(cid, cause, "");
            }
        }
        self.ask_managers(cid);
        self.try_finish_auth(cid);
    }

    fn log_refusal(&self, cid: Cid, why: &str) {
        if let Some(c) = self.clients.get(&cid).filter(|_| !why.is_empty()) {
            self.log.error(&format!("Client: {} {} {why}", c.addr.ip(), c.addr.port()));
        }
    }

    pub fn reject(&mut self, cid: Cid, al: &str, cause: Cause) {
        let Some(c) = self.clients.get(&cid) else { return };
        let room = self.ri(c.room);
        let first = c.vx_text.clone();
        self.reply_refused(cid, &first, al, room);
        self.drop_client(cid, cause, "");
    }

    /// Continues the login once every manager has answered.
    pub fn try_finish_auth(&mut self, cid: Cid) {
        let Some(c) = self.clients.get(&cid) else { return };
        if !matches!(c.phase, Phase::Manager(_)) || c.answers.contains(&Answer::Pending) {
            return;
        }
        let Some(i) = self.ri(c.room) else {
            return self.drop_client(cid, Cause::TerminatedByServer, "");
        };
        let proven = self.is_proven(c);
        let Some(c) = self.clients.get_mut(&cid) else { return };
        c.proven = proven;
        let c = &self.clients[&cid];
        let role = self.proven_role(c, &self.rooms[i]);
        if role != c.role {
            self.log_client(c, "WARNING: login without the rights of this address: it is not confirmed");
        }
        let Some(c) = self.clients.get_mut(&cid) else { return };
        c.role = role;
        let c = &self.clients[&cid];
        if let Err((al, cause)) = self.judge(c, &self.rooms[i]) {
            return self.reject(cid, al, cause);
        }
        if let Some(cause) = c.over_limit.filter(|_| !Self::privileged(&self.rooms[i].cfg.opts, role)) {
            return self.drop_client(cid, cause, "");
        }
        // Someone else may have taken the place meanwhile.
        if let Some((al, cause)) = self.refuse(cid, &c.p, c.role, &self.rooms[i]) {
            return self.reject(cid, al, cause);
        }
        let room = &self.rooms[i];
        let flags = Self::grant(c.asked, c.role, &room.cfg.opts);
        let quarantine = Duration::from_millis(room.cfg.opts.quarantine_time as u64);
        let c = self.clients.get_mut(&cid).expect("checked above");
        c.flags = flags;
        c.phase = if c.vx < 2_010_002 { Phase::Kp } else { Phase::Login(Instant::now() + quarantine) };
        let c = &self.clients[&cid];
        let answer = self.accept_answer(c, &self.rooms[i]);
        if self.log_level >= 5 {
            self.log_client(c, &format!("HANDSHAKE_ANSWER_OK: {}", String::from_utf8_lossy(&answer)));
        }
        c.send(answer);
    }

    /// Applies the manager mode of a room to the collected verdicts.
    pub fn judge(&self, c: &Client, room: &Room) -> Result<(), (&'static str, Cause)> {
        use Verdict::*;
        let verdicts: Vec<_> = c.answers.iter().filter(|a| **a != Answer::None).collect();
        let ok = |a: &&Answer| match (room.mode, a) {
            (ManagerMode::Standalone | ManagerMode::Notify, _) | (_, Answer::Got(Id(_))) => true,
            (ManagerMode::Light, Answer::Got(v)) => matches!(v, Error | Dupl),
            _ => false,
        };
        let asked = self
            .managers
            .iter()
            .filter(|m| room.cfg.managers_mask & 1 << m.index() != 0)
            .count();
        if verdicts.len() < asked || verdicts.is_empty() || verdicts.iter().any(ok) {
            return Ok(());
        }
        let has = |v: Verdict| verdicts.iter().any(|a| **a == Answer::Got(v.clone()));
        // Privileges are for those who know their password.
        if Self::privileged(&room.cfg.opts, c.role) && !has(Wrong) {
            return Ok(());
        }
        Err(if has(Dupl) {
            (self.dupl_answer(), Cause::ManagerDupl)
        } else if has(Wrong) {
            ("WRONG", Cause::ManagerWrong)
        } else if has(Block) {
            ("BLOCK", Cause::ManagerBlock)
        } else {
            ("BLOCK", Cause::ManagerError)
        })
    }

    /// Ends every answer: details about the server, if enabled, and CRLF.
    fn server_tags(&self, o: &mut Vec<u8>, room: Option<&Room>) {
        if room.map_or(self.cfg.room.server_info, |r| r.cfg.opts.server_info) {
            if let Some(r) = room {
                o.extend(format!("<EM>{}</EM>", r.mode.letter()).bytes());
            }
            o.extend(format!("<UT>{}</UT><AVR>{BUILD}</AVR>", self.started.elapsed().as_secs()).bytes());
        }
        o.extend(b"\r\n");
    }

    /// The backup server; old clients are given this one if there is none.
    fn backup_tags(&self, vx: i64) -> String {
        let old = vx <= 2_014_002;
        let addr = match self.cfg.backup_address.as_str() {
            "" if old => &self.cfg.present_address,
            a => a,
        };
        let port = self.cfg.backup_port.or(old.then_some(self.cfg.present_port));
        format!("<BN>{addr}</BN><BP>{}</BP>", port.map(|p| p.to_string()).unwrap_or_default())
    }

    fn reply_refused(&self, cid: Cid, first: &str, al: &str, room: Option<usize>) {
        let Some(c) = self.clients.get(&cid) else { return };
        let mut o = format!("{first}\r\n").into_bytes();
        // Whoever is missing in the access list can read how to get into it.
        match room.map(|i| &self.rooms[i]).filter(|r| al == "BLOCK" && self.only_unlisted(c, r)) {
            Some(r) => r.put_notice(&mut o, c),
            None => put_tag(&mut o, "MT", ""),
        }
        o.extend(format!("<SV>{}</SV><AL>{al}</AL>{}", self.cfg.server_version, self.backup_tags(c.vx)).bytes());
        if c.asked & UTF8 != 0 {
            put_tag(&mut o, "SEF", UTF8.to_string());
        }
        self.server_tags(&mut o, room.map(|i| &self.rooms[i]));
        if self.log_level >= 5 {
            self.log_client(c, &format!("HANDSHAKE_ANSWER_NOT_OK: {}", String::from_utf8_lossy(&o)));
        }
        c.send(o);
    }

    /// The answer that accepts a login.
    fn accept_answer(&self, c: &Client, room: &Room) -> Vec<u8> {
        let mut o = format!("{}\r\n", c.vx_text).into_bytes();
        room.put_notice(&mut o, c);
        put_tag(&mut o, "SV", self.cfg.server_version.to_string());
        put_tag(&mut o, "AL", c.access_level());
        o.extend(self.backup_tags(c.vx).bytes());
        c.put_flags(&mut o);
        if c.vx < 2_010_002 {
            put_tag(&mut o, "KP", "111111");
        }
        put_tag(&mut o, "ID", &c.p.id);
        put_tag(&mut o, "NT", room.name_for(c));
        if c.has(CACHE_LIST) {
            put_tag(&mut o, "CZ", CACHE_SLOTS.to_string());
        }
        room.put_speech_limit(&mut o);
        self.server_tags(&mut o, Some(room));
        o
    }

    /// The "network changed" message after a move.
    fn moved_answer(&self, c: &Client, room: &Room) -> Vec<u8> {
        let mut o = vec![0x90];
        put_tag(&mut o, "AL", c.access_level());
        c.put_flags(&mut o);
        put_tag(&mut o, "NT", room.name_for(c));
        put_tag(&mut o, "ID", &c.p.id);
        room.put_notice(&mut o, c);
        room.put_speech_limit(&mut o);
        self.server_tags(&mut o, Some(room));
        o
    }

    // ---- moving --------------------------------------------------------

    /// Moves a client; `secs` makes it temporary.
    pub fn move_client(&mut self, cid: Cid, to: usize, secs: Option<u64>) -> Result<(), &'static str> {
        let c = self.clients.get(&cid).filter(|c| c.online()).ok_or("NOCLIENT")?;
        let room = &self.rooms[to];
        if room.id == c.room || c.back.is_some() && secs.is_some() {
            return Err("DENIED");
        }
        let role = self.proven_role(c, room);
        if self.refuse(cid, &c.p, role, room).is_some() {
            return Err("DENIED");
        }
        let kind = match secs {
            Some(s) => format!("MOVE_TEMP Time=`{s}`"),
            None => "MOVE".into(),
        };
        let from = self.ri(c.room).map(|i| self.rooms[i].cfg.name.clone()).unwrap_or_default();
        if self.log_level >= 5 {
            self.log_client(c, &format!("{kind} NetTo=`{}` {}", room.cfg.name, self.attrs(c)));
        }
        self.enter(cid, to, role);
        if let Some(c) = self.clients.get_mut(&cid) {
            c.back = secs.map(|s| (Instant::now() + Duration::from_secs(s), from));
        }
        Ok(())
    }

    fn enter(&mut self, cid: Cid, to: usize, role: u8) {
        self.stop_if_speaking(cid);
        let Some(old) = self.clients.get(&cid).map(|c| c.room) else { return };
        let mut from = String::new();
        if let Some(i) = self.ri(old) {
            self.rooms[i].dirty = true;
            from.clone_from(&self.rooms[i].cfg.name);
        }
        // The manager keeps one entry per room: sign off here, sign on there.
        self.manager_left(&self.clients[&cid]);
        let room = &self.rooms[to];
        let (id, cs) = (room.id, room.cs.clone());
        let quarantine = Duration::from_millis(room.cfg.opts.quarantine_time as u64);
        let opts = room.cfg.opts.clone();
        let Some(c) = self.clients.get_mut(&cid) else { return };
        c.room = id;
        c.role = role;
        c.flags = Self::grant(c.asked, role, &opts);
        c.p.decode(&cs);
        c.phase = Phase::Login(Instant::now() + quarantine);
        c.moved = Some(from);
        c.back = None;
        c.cache_seen = [0; CACHE_SLOTS];
        c.last_speaker = None;
        c.last_author = None;
        c.answers = Default::default();
        c.mids = Default::default();
        self.ask_managers(cid);
    }

    // ---- periodic work -------------------------------------------------

    pub fn tick(&mut self) {
        let now = Instant::now();
        self.expire_sanctions();
        self.end_sessions_and_moves(now);
        self.logins(now);
        for i in 0..self.rooms.len() {
            self.send_lists(i);
            self.keepalive(i);
        }
        self.drop_slow_clients();
        self.send_admin_lists();
        self.welcome();
        self.report_counts();
        let window = self.address_window();
        self.addresses.retain(|_, a| a.open > 0 || a.recent.back().is_some_and(|t| now - *t <= window));
    }

    /// The period over which connections from one address are counted.
    fn address_window(&self) -> Duration {
        Duration::from_secs(self.cfg.address_measure_time.max(1) as u64)
    }

    /// Disconnects clients that do not read what is sent to them.
    pub fn drop_slow_clients(&mut self) {
        // A full list may be in the queue, so big rooms are allowed more.
        let limits: HashMap<u32, usize> = self
            .rooms
            .iter()
            .map(|r| {
                let list: usize = r.list.iter().map(|e| e.v0.len()).sum();
                (r.id, r.cfg.opts.output_buffer_limit + list * r.cfg.opts.output_buffer_factor as usize)
            })
            .collect();
        let limit = |c: &Client| limits.get(&c.room).copied().unwrap_or(self.cfg.room.output_buffer_limit);
        // A short stall is forgiven, unless the queue gets really large.
        let patience = Duration::from_secs(self.cfg.activity_timeout as u64);
        let now = Instant::now();
        let slow: Vec<Cid> = self
            .clients
            .values_mut()
            .filter_map(|c| {
                let (queued, limit) = (c.out.queued(), limit(c));
                if queued <= limit {
                    c.slow_since = None;
                    return None;
                }
                let since = *c.slow_since.get_or_insert(now);
                (now - since >= patience || queued > limit.saturating_mul(4)).then_some(c.cid)
            })
            .collect();
        slow.into_iter().for_each(|cid| self.drop_client(cid, Cause::Bandwidth, ""));
    }

    fn end_sessions_and_moves(&mut self, now: Instant) {
        let mut ended = Vec::new();
        let mut back = Vec::new();
        for c in self.clients.values() {
            let max = self.ri(c.room).map_or(0, |i| self.rooms[i].cfg.opts.session_max_time);
            if matches!(c.phase, Phase::Manager(t) if t <= now) {
                ended.push((c.cid, Cause::ManagerTimeout));
            } else if c.online() && max > 0 && (now - c.since).as_secs() as i64 >= max {
                ended.push((c.cid, Cause::LimitSessionTime));
            } else if let Some((_, name)) = c.back.as_ref().filter(|(t, _)| *t <= now && c.online()) {
                back.push((c.cid, name.clone()));
            }
        }
        for (cid, cause) in ended {
            self.drop_client(cid, cause, "");
        }
        for (cid, name) in back {
            let Some(c) = self.clients.get_mut(&cid) else { continue };
            c.back = None;
            let c = &self.clients[&cid];
            let Some(to) = self.find_room(&name) else { continue };
            let role = self.proven_role(c, &self.rooms[to]);
            // Without a place to return to, the client stays where it is.
            if self.refuse(cid, &c.p, role, &self.rooms[to]).is_none() {
                if self.log_level >= 5 {
                    self.log_client(c, &format!("MOVE_AUTO_BACK NetTo=`{name}` {}", self.attrs(c)));
                }
                self.enter(cid, to, role);
            }
        }
    }

    fn logins(&mut self, now: Instant) {
        let ready: Vec<Cid> = self
            .clients
            .values()
            .filter(|c| matches!(c.phase, Phase::Login(t) if t <= now))
            .map(|c| c.cid)
            .collect();
        for cid in ready {
            let Some(i) = self.clients.get(&cid).and_then(|c| self.ri(c.room)) else {
                self.drop_client(cid, Cause::TerminatedByServer, "");
                continue;
            };
            let name = self.rooms[i].cfg.name.clone();
            // The block list may have changed since the answer.
            let c = &self.clients[&cid];
            if c.role == USER && self.is_blocked(&name, &c.p.id) {
                self.drop_client(cid, Cause::AdminBlock, "");
                continue;
            }
            let flags = self.flag_edits.get(&(name.clone(), c.p.id.clone())).copied();
            let flags = flags.unwrap_or_else(|| self.flags.get(&name, &c.p.id));
            let Some(c) = self.clients.get_mut(&cid) else { continue };
            c.phase = Phase::Online;
            c.newbie = true;
            c.list_synced = false;
            c.set_int_flags(flags);
            c.want = match c.role {
                USER => want::NETS,
                ADMIN => want::NETS | want::BLOCKS | want::MUTES,
                _ => want::ALL,
            };
            let from = c.moved.take();
            let moved = from.is_some();
            if !moved {
                c.since = now;
            }
            self.rooms[i].dirty = true;
            let c = &self.clients[&cid];
            let word = from.map_or("LOGIN".into(), |from| format!("MOVED NetFrom=`{from}`"));
            if self.rooms[i].cfg.opts.log_client_level >= 4 {
                self.log_client(c, &format!("{word} {}", self.attrs(c)));
            }
            if moved && c.has(NET_CHANGE_INFO) && self.rooms[i].cfg.opts.net_change_info {
                c.send(self.moved_answer(c, &self.rooms[i]));
            }
            self.refresh_person(cid, &name);
        }
    }

    /// Updates the stored details of a person who has just come online.
    fn refresh_person(&mut self, cid: Cid, room: &str) {
        let c = &self.clients[&cid];
        let (id, email, who, role) = (c.p.id.clone(), c.p.email.clone(), c.person(), c.role);
        let mut changed = Vec::new();
        for (list, file) in [(&mut self.mutes, File::Mutes), (&mut self.blocks, File::Blocks)] {
            if let Some(s) = list.iter_mut().find(|s| s.id == id && s.room == room && s.who != who) {
                s.who = who.clone();
                changed.push(file);
            }
        }
        if let Some(a) = self.admins.iter_mut().find(|s| s.id == id && s.room == room && s.who != who) {
            a.who = who.clone();
            changed.push(File::Admins);
        }
        if let Some(r) = self.rights.iter_mut().find(|r| r.email == email && r.room == room && r.who != who) {
            r.who = who.clone();
            changed.push(File::Rights);
        }
        for f in changed {
            self.save(f);
            self.push_list(room, f);
        }
        if role == OWNER && self.owner_call != who.callsign {
            self.owner_call = who.callsign;
            self.owner_unicode = who.unicode;
            let cs = self.ri(self.clients[&cid].room).map_or_else(Charset::utf8, |i| self.rooms[i].cs.clone());
            self.saver.push(Job::Save {
                path: self.cfg.owner_file.clone(),
                data: store::render_owner(&self.owner_call, who.unicode, &cs),
                ok: self.cfg.log_data.then(|| format!("Owner is saved: {}", self.cfg.owner_file.display())),
                fail: "Saving owner: ",
                script: None,
                bit: 0,
            });
        }
    }

    /// Room list, parrot greeting and a transmit request made too early.
    fn welcome(&mut self) {
        let todo: Vec<Cid> =
            self.clients.values().filter(|c| c.online() && (c.newbie || c.want & want::NETS != 0)).map(|c| c.cid).collect();
        for cid in todo {
            let Some(c) = self.clients.get_mut(&cid) else { continue };
            c.want &= !want::NETS;
            let newbie = std::mem::take(&mut c.newbie);
            let tx = std::mem::take(&mut c.pending_tx);
            let c = &self.clients[&cid];
            let shown = || self.rooms.iter().filter(|r| !r.cfg.hidden);
            let mut o = format!("\u{5}0{}\r\n", shown().count()).into_bytes();
            for r in shown() {
                o.extend(r.name_for(c));
                o.extend(b"\r\n");
            }
            c.send(o);
            if newbie {
                self.greet(cid);
                if tx {
                    self.request_tx(cid);
                }
            }
        }
    }

    // ---- persistence ---------------------------------------------------

    /// Marks a file for saving, which happens at most once a second.
    pub fn save(&mut self, f: File) {
        self.unsaved |= 1 << f as u8;
    }

    pub fn save_changes(&mut self, now: bool) {
        // Files that could not be written are tried again.
        self.unsaved |= self.saver.failed(now);
        if self.unsaved == 0 || !now && (self.save_at > Instant::now() || self.saver.busy()) {
            return;
        }
        self.save_at = Instant::now() + Duration::from_secs(1);
        for f in [File::Mutes, File::Blocks, File::Admins, File::Modes, File::Rights, File::Notices] {
            if self.unsaved & 1 << f as u8 != 0 {
                self.write_file(f);
            }
        }
        self.unsaved = 0;
    }

    fn write_file(&mut self, f: File) {
        let names = RoomNames(&self.rooms);
        let cfg = &self.cfg;
        let (path, data, title, fail, key) = match f {
            File::Admins => (&cfg.admins_file, store::render(&self.admins, &names), "Admins are", "Saving list of admins: ", "ADMINS"),
            File::Mutes => (&cfg.mutes_file, store::render(&self.mutes, &names), "Mutes are", "Saving list of muted clients: ", "MUTES"),
            File::Blocks => (&cfg.blocks_file, store::render(&self.blocks, &names), "Blocks are", "Saving list of blocked clients: ", "BLOCKS"),
            File::Rights => (&cfg.rights_file, store::render(&self.rights, &names), "Rights are", "Saving access list: ", "RIGHTS"),
            File::Modes => {
                let m: Vec<_> = self
                    .rooms
                    .iter()
                    .map(|r| Mode { room: r.cfg.name.clone(), conn_listed_only: r.conn_only, talk_marked_only: r.talk_only })
                    .collect();
                (&cfg.modes_file, store::render(&m, &names), "Modes are", "Saving modes: ", "MODES")
            }
            File::Notices => {
                let m: Vec<_> = self
                    .rooms
                    .iter()
                    .filter(|r| !r.notice.is_empty())
                    .map(|r| Notice { room: r.cfg.name.clone(), text: r.notice.clone() })
                    .collect();
                (&cfg.notices_file, store::render(&m, &names), "Notices are", "Saving notices: ", "NOTICES")
            }
        };
        let script = cfg.data_change_script.clone().map(|program| {
            self.script_counter += 1;
            let stamp = chrono::Local::now().format("%Y%m%d%H%M%S%3f");
            Script {
                program,
                args: vec![
                    key.into(),
                    path.display().to_string(),
                    cfg.path.display().to_string(),
                    std::process::id().to_string(),
                    format!("{stamp}.{:06X}", self.script_counter),
                ],
                log: cfg.log_exec,
            }
        });
        let ok = cfg.log_data.then(|| format!("{title} saved: {}", path.display()));
        self.saver.push(Job::Save { path: path.clone(), data, ok, fail, script, bit: 1 << f as u8 });
    }

    /// Replaces one kind of data from a file. Returns whether lines were dropped.
    pub fn read_data(&mut self, f: File, path: &std::path::Path) -> std::io::Result<bool> {
        let names = RoomNames(&self.rooms);
        fn get<R: Record>(p: &std::path::Path, n: &RoomNames) -> std::io::Result<(Vec<R>, bool)> {
            store::load(p, n)
        }
        let now = now_unix();
        // What is in the file now counts, not what was still to be written.
        self.unsaved &= !(1 << f as u8);
        Ok(match f {
            File::Admins => {
                let (v, d) = get(path, &names)?;
                self.admins = v;
                d
            }
            File::Rights => {
                let (v, d) = get(path, &names)?;
                self.rights = v;
                d
            }
            File::Mutes | File::Blocks => {
                let (mut v, d) = get::<Sanction>(path, &names)?;
                let n = v.len();
                v.retain(|s| !s.expired(now));
                let d = d || v.len() != n;
                *(if f == File::Mutes { &mut self.mutes } else { &mut self.blocks }) = v;
                d
            }
            File::Modes => {
                let (v, d) = get::<Mode>(path, &names)?;
                for r in &mut self.rooms {
                    let m = v.iter().find(|m| m.room == r.cfg.name);
                    r.conn_only = m.is_some_and(|m| m.conn_listed_only);
                    r.talk_only = m.is_some_and(|m| m.talk_marked_only);
                }
                d
            }
            File::Notices => {
                let (v, d) = get::<Notice>(path, &names)?;
                for r in &mut self.rooms {
                    r.notice = v.iter().find(|n| n.room == r.cfg.name).map(|n| n.text.clone()).unwrap_or_default();
                }
                d
            }
        })
    }

    pub fn default_path(&self, f: File) -> std::path::PathBuf {
        match f {
            File::Admins => &self.cfg.admins_file,
            File::Mutes => &self.cfg.mutes_file,
            File::Blocks => &self.cfg.blocks_file,
            File::Modes => &self.cfg.modes_file,
            File::Rights => &self.cfg.rights_file,
            File::Notices => &self.cfg.notices_file,
        }
        .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passwords_are_not_logged() {
        let s = mask_password("CT:<EA>a</EA><PW>secret</PW><U8TF>1006a@b.it106secret</U8TF>");
        assert!(!s.contains("secret"), "{s}");
        let cut = "CT:<PW>secret</PW><EA>x</EA><PW>secret".to_owned();
        assert_eq!(proto::excerpt(cut.as_bytes()), "CT:<PW>***</PW><EA>x</EA><PW>***");
    }

    #[test]
    fn budgets() {
        let mut b = Bucket::full(3.0);
        assert_eq!((0..10).filter(|_| b.take(0.1, 3.0)).count(), 3);
        let o = |a: &str| origin(a.parse().unwrap());
        assert_eq!(o("2001:db8:1:2:3::4"), o("2001:db8:1:2::"));
        assert_ne!(o("2001:db8:1:2::"), o("2001:db8:1:3::"));
    }
}
