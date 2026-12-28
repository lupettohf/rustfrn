//! Command channel requests and applying a changed configuration.
use crate::{
    cause::Cause,
    cli,
    config::{Config, ManagerMode},
    conn::Cid,
    hub::{want, Actor, Client, File, Hub, Room, RoomNames, OWNER, PARROT_CID, USER},
    intflags::{self, IntFlags},
    networks::RoomConfig,
    proto::*,
    speech::{parrot_id, Parrot},
    store::{load_owner, Rooms, MAX_NOTICE},
    sysman::{ManagerHandle, ToManager},
};
use frn_common::{chan::{put_str, Args}, charset::Charset, id::{is_valid_id, make_id}, value::format_time};
use std::{path::Path, sync::{atomic::Ordering::Relaxed, Arc}};

enum Failure {
    /// Answered with the name of an error.
    Error(&'static str),
    /// Malformed request: the connection is closed without an answer.
    Malformed,
}
use Failure::Malformed;

/// Payload lines; none at all is answered with `+OK`.
type Reply = Result<Vec<Vec<u8>>, Failure>;

const OK: Reply = Ok(Vec::new());
fn err<T>(e: &'static str) -> Result<T, Failure> {
    Err(Failure::Error(e))
}
fn lines<T: Into<Vec<u8>>>(v: impl IntoIterator<Item = T>) -> Reply {
    Ok(v.into_iter().map(Into::into).collect())
}

/// Accepts a client ID or an e-mail address.
fn client_id(s: &str) -> String {
    if is_valid_id(s.as_bytes()) { s.to_owned() } else { make_id(s.as_bytes()) }
}

/// The arguments of a request, read one after the other.
struct Request<'a>(Args<'a>);

impl<'a> Request<'a> {
    fn text(&mut self) -> Result<&'a str, Failure> {
        self.0.str().ok_or(Malformed)
    }
    fn number<T: std::str::FromStr>(&mut self) -> Result<T, Failure> {
        self.text()?.parse().map_err(|_| Malformed)
    }
    fn client_id(&mut self) -> Result<String, Failure> {
        match self.text()? {
            "" => Err(Malformed),
            s => Ok(client_id(s)),
        }
    }
    fn end(&self) -> Result<(), Failure> {
        self.0.end().ok_or(Malformed)
    }
    /// Everything not read yet, for arguments without a length.
    fn rest(&self) -> Result<&'a str, Failure> {
        std::str::from_utf8(self.0 .0).map_err(|_| Malformed)
    }
    fn switch(&self) -> Result<bool, Failure> {
        match self.0 .0 {
            b"0" => Ok(false),
            b"1" => Ok(true),
            _ => Err(Malformed),
        }
    }
}

const FILES: [(File, &str); 6] = [
    (File::Blocks, "blocks"),
    (File::Mutes, "mutes"),
    (File::Admins, "admins"),
    (File::Modes, "modes"),
    (File::Rights, "rights"),
    (File::Notices, "notices"),
];
fn title(f: File) -> &'static str {
    FILES.iter().find(|(x, _)| *x == f).map_or("", |(_, t)| t)
}

impl Hub {
    pub fn owner_actor(&self) -> Actor {
        Actor { call: self.owner_call.clone(), role: OWNER, id: make_id(self.cfg.owner_email.as_bytes()), unicode: self.owner_unicode }
    }

    /// Answers one request; `None` closes the connection.
    pub fn command(&mut self, req: &[u8]) -> Option<Vec<u8>> {
        let n = req.iter().position(|b| *b == b':')?;
        let code = std::str::from_utf8(&req[..n]).ok()?;
        Some(match self.run_command(code, Request(Args(&req[n + 1..]))) {
            Err(Malformed) => return None,
            Err(Failure::Error(e)) => format!("-{e}\r\n").into_bytes(),
            Ok(l) if l.is_empty() && code != "00C" && code != "00r" => b"+OK\r\n".to_vec(),
            Ok(l) => {
                let mut o = format!("+{}\r\n", l.len()).into_bytes();
                for i in l {
                    o.extend(i);
                    o.extend(b"\r\n");
                }
                o
            }
        })
    }

    fn room_named(&self, name: &str) -> Result<usize, Failure> {
        self.find_room(name).map_or_else(|| err("NONET"), Ok)
    }
    fn room_arg(&self, r: &mut Request) -> Result<usize, Failure> {
        self.room_named(r.text()?)
    }
    /// A room, or `None` for an empty name, which stands for all of them.
    fn optional_room(&self, name: &str) -> Result<Option<usize>, Failure> {
        if name.is_empty() { Ok(None) } else { self.room_named(name).map(Some) }
    }

    fn run_command(&mut self, code: &str, mut r: Request) -> Reply {
        match code {
            "00B" => {
                self.stopping = Some("STOP COMMAND");
                OK
            }
            "00X" => lines([std::process::id().to_string()]),
            "00R" => {
                let s = self.started.elapsed().as_secs();
                lines([format!("Server uptime: {} / {s} seconds", format_time(s as i64))])
            }
            "00M" => {
                self.log.log("Reopen log file");
                self.log.reopen();
                OK
            }
            "00P" => lines([self.clients.len().to_string()]),
            "00A" => {
                let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
                lines(status.lines().filter(|l| l.starts_with("Vm") || l.starts_with("Rss")).map(str::to_owned))
            }
            "00Q" => {
                [File::Mutes, File::Blocks, File::Admins, File::Modes, File::Rights, File::Notices]
                    .into_iter()
                    .for_each(|f| self.save(f));
                self.save_changes(true);
                OK
            }
            "00W" => {
                let text = r.text()?;
                r.end()?;
                self.log.log(text);
                OK
            }
            "00b" => self.log_level_command(r),
            "00C" => {
                let name = r.text()?;
                r.end()?;
                let only = self.optional_room(name)?;
                Ok(self.list_payload(only))
            }
            "00D" | "00E" => self.sanction_command(code, r),
            "00F" => {
                let i = self.room_arg(&mut r)?;
                let id = r.client_id()?;
                let on = r.switch()?;
                let room = self.rooms[i].cfg.name.clone();
                self.set_admin(&room, &id, on, &self.owner_actor());
                OK
            }
            "00G" | "00H" => self.right_command(code, r),
            "00I" | "00J" => self.notice_command(code, r),
            "00K" | "00L" => self.restriction_command(code, r),
            "00S" => self.move_command(r),
            "00T" => self.disconnect_command(r),
            "00i" => self.flags_command(r),
            "00m" => self.hugesound_command(r),
            "00N" => {
                let mode = r.rest()?.strip_prefix('0').and_then(ManagerMode::parse).ok_or(Malformed)?;
                (0..self.rooms.len()).for_each(|i| self.set_room_mode(i, mode));
                OK
            }
            "00O" => {
                let i = self.room_arg(&mut r)?;
                let mode = ManagerMode::parse(r.rest()?).ok_or(Malformed)?;
                self.set_room_mode(i, mode);
                OK
            }
            "001" | "00d" => {
                let index = r.number()?;
                let value = Some(r.text()?.to_owned());
                r.end()?;
                let (email, password) = if code == "001" { (None, value) } else { (value, None) };
                self.manager_by_index(index)?.send(ToManager::Credentials { email, password });
                OK
            }
            "002" | "00c" => {
                let address = r.text()?;
                let email = if code == "00c" { Some(r.text()?) } else { None };
                let password = Some(r.text()?.to_owned());
                r.end()?;
                self.manager_by_address(address, email)?.send(ToManager::Credentials { email: None, password });
                OK
            }
            "00p" | "00s" | "00Y" => self.manager_switch_command(code, r),
            "00Z" => {
                let address = r.text()?;
                let _port = r.text()?;
                let m = self.manager_by_address(address, None)?;
                if !m.up {
                    return err("NOTCONNECTED");
                }
                m.send(ToManager::Disconnect);
                OK
            }
            // The original always answers with an empty list here.
            "00r" => lines(self.managers.iter().map(|m| {
                let state = if m.up { "operating" } else { "not connected" };
                let auth = if m.auth_enabled { "" } else { ", auth disabled" };
                format!("Manager[{}]: {}:{}: {state}{auth}", m.index(), m.cfg.address, m.cfg.port)
            })),
            "003" => self.reread_command(File::Admins, r),
            "004" => self.reread_command(File::Mutes, r),
            "005" => self.reread_command(File::Blocks, r),
            "006" => self.reread_command(File::Rights, r),
            "007" => self.reread_command(File::Modes, r),
            "008" => self.reread_command(File::Notices, r),
            "009" => {
                // Missing files are normal here: nothing was ever saved to them.
                for (f, _) in FILES {
                    self.reread(f, "");
                }
                OK
            }
            "00t" => {
                let path = r.text()?;
                r.end()?;
                self.reread_flags(path).or_else(|e| {
                    self.log.error(&format!("Reread internal flags: {e}"));
                    err("ERROR")
                })?;
                OK
            }
            // Not in the original: read server.ini and networks.cfg again.
            "00z" => match self.reload_and_log() {
                Ok(()) => OK,
                Err(()) => err("ERROR"),
            },
            _ => Err(Malformed),
        }
    }

    fn log_level_command(&mut self, mut r: Request) -> Reply {
        let net = r.text()?;
        let level = cli::log_level(r.text()?).ok_or(Malformed)?;
        r.end()?;
        match self.optional_room(net)? {
            Some(i) => self.rooms[i].cfg.opts.log_client_level = level,
            None => {
                self.log_level = level;
                self.rooms.iter_mut().for_each(|r| r.cfg.opts.log_client_level = level);
            }
        }
        OK
    }

    /// `00D` mutes and `00E` blocks, or the reverse; an empty time is forever.
    fn sanction_command(&mut self, code: &str, mut r: Request) -> Reply {
        let i = self.room_arg(&mut r)?;
        let secs = match r.text()? {
            "" => None,
            s => Some(s.parse::<i64>().ok().filter(|s| *s > 0).ok_or(Malformed)?),
        };
        let id = r.client_id()?;
        let on = r.switch()?;
        let room = self.rooms[i].cfg.name.clone();
        let by = self.owner_actor();
        if code == "00D" {
            self.set_mute(&room, &id, on, secs, &by);
        } else {
            self.set_block(&room, &id, on, secs, &by);
        }
        OK
    }

    /// `00G` adds to or deletes from the access list, `00H` sets the mark.
    fn right_command(&mut self, code: &str, mut r: Request) -> Reply {
        let i = self.room_arg(&mut r)?;
        let email = r.text()?;
        let on = r.switch()?;
        if !email.contains('@') {
            return err("WRONGEMAIL");
        }
        let room = self.rooms[i].cfg.name.clone();
        let by = self.owner_actor();
        if code == "00G" {
            self.set_right(&room, email, on, &by);
        } else {
            self.mark_right(&room, email, on, &by);
        }
        OK
    }

    /// `00I` sets the notice of a room and `00J` clears it.
    fn notice_command(&mut self, code: &str, mut r: Request) -> Reply {
        let i = self.room_arg(&mut r)?;
        let text = if code == "00I" { r.text()? } else { "" };
        r.end()?;
        if text.len() > MAX_NOTICE {
            return err("WRONGTEXT");
        }
        let room = self.rooms[i].cfg.name.clone();
        self.set_notice(&room, text, &self.owner_actor());
        OK
    }

    /// Sets or, with `?`, asks who may connect (`00K`) or talk (`00L`).
    fn restriction_command(&mut self, code: &str, mut r: Request) -> Reply {
        let i = self.room_arg(&mut r)?;
        let connecting = code == "00K";
        if r.0 .0 == b"?" {
            let on = if connecting { self.rooms[i].conn_only } else { self.rooms[i].talk_only };
            return lines([u8::from(on).to_string()]);
        }
        let on = r.switch()?;
        let by = self.owner_actor();
        if connecting {
            self.set_conn_only(i, on, &by);
        } else {
            self.set_talk_only(i, on, &by);
        }
        OK
    }

    fn move_command(&mut self, mut r: Request) -> Reply {
        let id = r.client_id()?;
        let from = self.room_arg(&mut r)?;
        let to = self.room_arg(&mut r)?;
        let secs = u64::from(r.number::<u32>()?);
        r.end()?;
        if from == to {
            return Err(Malformed);
        }
        let cid = self.member_with_id(from, &id)?;
        self.move_client(cid, to, (secs > 0).then_some(secs)).map_err(Failure::Error)?;
        OK
    }

    /// Disconnects one client or everybody, in one room or in all of them.
    fn disconnect_command(&mut self, mut r: Request) -> Reply {
        let net = r.text()?;
        let who = r.text()?;
        r.end()?;
        let room = self.optional_room(net)?.map(|i| self.rooms[i].id);
        let who = (!who.is_empty()).then(|| client_id(who));
        let hit: Vec<Cid> = self
            .clients
            .values()
            .filter(|c| room.is_none_or(|r| c.room == r) && who.as_ref().is_none_or(|w| c.p.id == *w))
            .map(|c| c.cid)
            .collect();
        if hit.is_empty() && who.is_some() {
            return err("NOCLIENT");
        }
        hit.into_iter().for_each(|cid| self.drop_client(cid, Cause::ByServerOwner, ""));
        OK
    }

    fn hugesound_command(&mut self, mut r: Request) -> Reply {
        let id = r.client_id()?;
        let i = self.room_arg(&mut r)?;
        r.end()?;
        let cid = self.member_with_id(i, &id)?;
        match &self.rooms[i].speaker {
            None => err("NOSPEAKER"),
            Some(s) if s.cid == cid => err("BUSY"),
            Some(_) => {
                self.hugesound.push((cid, 1000));
                OK
            }
        }
    }

    fn member_with_id(&self, i: usize, id: &str) -> Result<Cid, Failure> {
        self.members(self.rooms[i].id).find(|c| c.p.id == id).map_or_else(|| err("NOCLIENT"), |c| Ok(c.cid))
    }

    fn manager_by_index(&mut self, index: usize) -> Result<&mut ManagerHandle, Failure> {
        self.managers.iter_mut().find(|m| m.index() == index).map_or_else(|| err("NOMANAGER"), Ok)
    }

    fn manager_by_address(&self, address: &str, email: Option<&str>) -> Result<&ManagerHandle, Failure> {
        let hit: Vec<_> = self
            .managers
            .iter()
            .filter(|m| m.cfg.address.eq_ignore_ascii_case(address) && email.is_none_or(|e| m.cfg.email == e))
            .collect();
        match hit[..] {
            [] => err("NOMANAGER"),
            [m] => Ok(m),
            _ => err("TOOMANYMANAGERS"),
        }
    }

    /// `00p` log level, `00s` authentication on or off, `00Y` disconnect. The
    /// arguments are a manager index of fixed width and the value.
    fn manager_switch_command(&mut self, code: &str, r: Request) -> Reply {
        let args = r.rest()?;
        let width = if code == "00s" { 1 } else { 2 };
        if !args.is_ascii() || args.len() < width {
            return Err(Malformed);
        }
        let (index, value) = args.split_at(width);
        let m = self.manager_by_index(index.parse().map_err(|_| Malformed)?)?;
        match code {
            "00p" => m.log_debug.store(value.parse().map_err(|_| Malformed)?, Relaxed),
            "00s" => m.auth_enabled = value == "1",
            _ if !m.up => return err("NOTCONNECTED"),
            _ => m.send(ToManager::Disconnect),
        }
        OK
    }

    /// Internal flags: `00` clears, `01` sets, `02` asks, `03` lists the names.
    fn flags_command(&mut self, r: Request) -> Reply {
        let (sub, args) = r.0 .0.split_at_checked(2).ok_or(Malformed)?;
        if sub == b"03" {
            return lines(intflags::NAMES);
        }
        let mut r = Request(Args(args));
        let id = client_id(r.text()?);
        let i = self.room_arg(&mut r)?;
        let cid = self.member_with_id(i, &id)?;
        let now = self.clients[&cid].int_flags;
        if sub == b"02" {
            return lines([intflags::flag_names(now).join(" ")]);
        }
        let (set, clear) = intflags::parse_flags(r.text()?).ok_or(Malformed)?;
        let new = match sub {
            b"01" => now & !clear | set,
            b"00" => now & !set | clear,
            _ => return Err(Malformed),
        };
        self.flag_edits.insert((self.rooms[i].cfg.name.clone(), id), new);
        if let Some(c) = self.clients.get_mut(&cid) {
            c.set_int_flags(new);
            c.list_synced = false;
        }
        OK
    }

    /// The client list of one room or of all: per room a head, the number of
    /// clients, all their profiles, and then all their connection details.
    fn list_payload(&self, only: Option<usize>) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for (_, r) in self.rooms.iter().enumerate().filter(|(i, _)| only.is_none_or(|o| o == *i)) {
            let mut head = Vec::new();
            put_str(&mut head, r.cfg.name.as_bytes());
            put_str(&mut head, r.cfg.charset.as_ref().map_or("BIN", Charset::name).as_bytes());
            put_str(&mut head, parrot_id().as_bytes());
            out.push(head);
            let mut profiles = Vec::new();
            let mut details = Vec::new();
            if let Some(p) = &r.parrot {
                let muted = self.is_muted(&r.cfg.name, &p.profile.id);
                profiles.push(p.profile().record_v1(0, muted, false));
                details.push(b"002:00004000000000AN.........05.....".to_vec());
            }
            for c in self.members(r.id) {
                profiles.push(self.profile_line(r, c));
                details.push(details_line(c));
            }
            out.push(profiles.len().to_string().into_bytes());
            out.extend(profiles);
            out.extend(details);
        }
        out
    }

    /// Like a V1 record, but the text of 8-bit clients is passed on unchanged.
    fn profile_line(&self, room: &Room, c: &Client) -> Vec<u8> {
        let muted = self.is_muted(&room.cfg.name, &c.p.id);
        let flags = c.p.flags_v1(c.status, muted, !self.may_talk(room, c));
        let text = |n: usize| if c.p.unicode { c.p.text[n].as_bytes() } else { &c.p.ansi[n] };
        let mut o = format!("{flags:02X}").into_bytes();
        for (t, v) in [
            (b'5', text(NN)),
            (b'6', text(CT)),
            (b'3', text(BC)),
            (b'2', text(ON)),
            (b'8', c.p.id.as_bytes()),
            (b'4', text(DS)),
        ] {
            o.push(t);
            put_str(&mut o, v);
        }
        o
    }

    // ---- rereading files -------------------------------------------------

    fn reread_command(&mut self, f: File, mut r: Request) -> Reply {
        let path = r.text()?;
        r.end()?;
        if self.reread(f, path) { OK } else { err("ERROR") }
    }

    /// Reads one data file again; an empty path means the configured one.
    fn reread(&mut self, f: File, path: &str) -> bool {
        let title = title(f);
        let file = if path.is_empty() { self.default_path(f) } else { path.into() };
        match self.read_data(f, &file) {
            Err(e) => {
                self.log.error(&format!("Reread {title}: {}: {e}", file.display()));
                false
            }
            Ok(dropped) => {
                self.log.log(&if path.is_empty() {
                    format!("Reread {title}: default: {}", file.display())
                } else {
                    format!("Reread {title} from: {path}")
                });
                if dropped || !path.is_empty() {
                    self.save(f);
                }
                self.after_data_change();
                true
            }
        }
    }

    /// Enforces freshly read moderation data on those online.
    pub fn after_data_change(&mut self) {
        let mut drop = Vec::new();
        for c in self.clients.values().filter(|c| c.room != 0) {
            let Some(i) = self.ri(c.room) else { continue };
            let role = self.proven_role(c, &self.rooms[i]);
            if role != c.role {
                drop.push((c.cid, Cause::NewRole));
            } else if role == USER && self.is_blocked(&self.rooms[i].cfg.name, &c.p.id) {
                drop.push((c.cid, Cause::AdminBlock));
            }
        }
        drop.into_iter().for_each(|(cid, cause)| self.drop_client(cid, cause, ""));
        for i in 0..self.rooms.len() {
            let r = &self.rooms[i];
            let speaker = r.speaker.as_ref().and_then(|s| self.clients.get(&s.cid));
            if speaker.is_some_and(|c| self.is_muted(&r.cfg.name, &c.p.id)) {
                self.end_speech(i);
            }
        }
        (0..self.rooms.len()).for_each(|i| self.enforce_restrictions(i));
        self.clients.values_mut().filter(|c| c.role > USER).for_each(|c| c.want |= want::ALL & !want::NETS);
    }

    pub fn reread_flags(&mut self, path: &str) -> Result<(), String> {
        let file = if path.is_empty() { self.cfg.intflags_file.clone() } else { path.into() };
        let text = crate::store::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let rooms = RoomNames(&self.rooms);
        let flags = IntFlags::parse(&String::from_utf8_lossy(&text), |n| rooms.canonical(n))
            .map_err(|e| format!("{}: {e}", file.display()))?;
        self.log.log(&if path.is_empty() {
            format!("Reread default internal flags file: {}", file.display())
        } else {
            format!("Reread internal flags from the file: {path}")
        });
        self.use_flags(flags);
        Ok(())
    }

    fn use_flags(&mut self, flags: IntFlags) {
        self.flags = flags;
        self.flag_edits.clear();
        for cid in self.clients.keys().copied().collect::<Vec<_>>() {
            let c = &self.clients[&cid];
            let Some(i) = self.ri(c.room) else { continue };
            let new = self.flags.get(&self.rooms[i].cfg.name, &c.p.id);
            if let Some(c) = self.clients.get_mut(&cid) {
                let old = c.int_flags;
                c.set_int_flags(new);
                if c.int_flags != old {
                    c.list_synced = false;
                }
            }
        }
    }

    /// The file is optional, so it is no error if it does not exist. A wrong
    /// line must not switch off all the others.
    pub fn read_default_flags(&mut self) {
        let file = self.cfg.intflags_file.clone();
        if !file.exists() {
            let why = "No such file or directory";
            return self.log.error(&format!("Read internal flags: error [2] of opening file \"{}\": {why}", file.display()));
        }
        if self.reread_flags("").is_ok() {
            return;
        }
        let error = |e: &str| self.log.error(&format!("Internal flags: {}: {e}", file.display()));
        let text = match crate::store::read(&file) {
            Ok(t) => t,
            Err(e) => return error(&e.to_string()),
        };
        let rooms = RoomNames(&self.rooms);
        let (flags, errors) = IntFlags::parse_usable(&String::from_utf8_lossy(&text), |n| rooms.canonical(n));
        errors.iter().for_each(|e| error(e));
        self.use_flags(flags);
    }

    /// Reads everything at start. Problems are logged, never fatal.
    pub fn load_all(&mut self, rooms: Vec<RoomConfig>) {
        for r in rooms {
            let r = self.make_room(r);
            self.rooms.push(r);
        }
        for f in [File::Admins, File::Blocks, File::Mutes, File::Modes, File::Rights, File::Notices] {
            let path = self.default_path(f);
            match self.read_data(f, &path) {
                Ok(true) => self.save(f),
                Ok(false) => {}
                Err(e) => {
                    self.log.error(&format!(
                        "Read {}: error [{}] of opening file \"{}\": {}",
                        title(f),
                        e.raw_os_error().unwrap_or(0),
                        path.display(),
                        e.to_string().split(" (os error").next().unwrap_or("")
                    ));
                }
            }
        }
        let cs = self.cfg.charset.clone().unwrap_or_else(Charset::utf8);
        (self.owner_call, self.owner_unicode) = load_owner(&self.cfg.owner_file, &cs).unwrap_or_default();
        self.read_default_flags();
    }

    // ---- live reconfiguration ----------------------------------------------

    /// Reads server.ini and networks.cfg again and applies them. If anything
    /// is wrong nothing changes.
    pub fn reload(&mut self) -> Result<Vec<String>, String> {
        let path = self.cfg.path.clone();
        self.reload_from(&path)
    }

    pub fn reload_and_log(&mut self) -> Result<(), ()> {
        match self.reload() {
            Ok(notes) => {
                notes.iter().for_each(|n| self.log.log(n));
                Ok(())
            }
            Err(e) => {
                self.log.error(&format!("Reload configuration: {e}"));
                Err(())
            }
        }
    }

    fn reload_from(&mut self, path: &Path) -> Result<Vec<String>, String> {
        let cfg = Config::load(path)?;
        let (rooms, mut notes) = cli::load_rooms(&cfg)?;
        if let Some(e) = notes.iter().find(|n| n.starts_with("ERROR")) {
            return Err(e.clone());
        }
        // Such as a manager section that would be left out: its rooms would no
        // longer check passwords.
        if let Some(e) = cfg.warnings.iter().find(|w| w.starts_with("ERROR") && !self.cfg.warnings.contains(w)) {
            return Err(e.clone());
        }
        let own = |n: &str| !["Test", "Net01"].contains(&n);
        if notes.iter().any(|n| n.contains("No networks found")) && self.rooms.iter().any(|r| own(&r.cfg.name)) {
            return Err(format!("Network file \"{}\" contains no networks", cfg.networks_file.display()));
        }
        notes.extend(cfg.warnings.iter().cloned());
        self.apply(Arc::new(cfg), rooms);
        notes.push("Configuration is reloaded".into());
        Ok(notes)
    }

    pub fn apply(&mut self, cfg: Arc<Config>, rooms: Vec<RoomConfig>) {
        let old_cfg = std::mem::replace(&mut self.cfg, cfg);
        self.publish_limits();
        if old_cfg.room.log_client_level != self.cfg.room.log_client_level {
            self.log_level = self.cfg.room.log_client_level.min(7);
        }
        self.rebind |= old_cfg.listen != self.cfg.listen
            || old_cfg.max_wait_connections != self.cfg.max_wait_connections
            || (old_cfg.command_enabled, old_cfg.command_ip, old_cfg.command_port)
                != (self.cfg.command_enabled, self.cfg.command_ip, self.cfg.command_port);
        let shown = |rooms: &[Room]| -> Vec<(String, bool)> {
            rooms.iter().map(|r| (r.cfg.name.clone(), r.cfg.hidden)).collect()
        };
        let before = shown(&self.rooms);
        let mut old = std::mem::take(&mut self.rooms);
        for r in &old {
            let same = |n: &RoomConfig| n.name == r.cfg.name;
            if !rooms.iter().any(same) && self.parked.len() < 1000 {
                self.parked.insert(r.cfg.name.to_lowercase(), (r.conn_only, r.talk_only, r.notice.clone()));
            }
        }
        for new in rooms {
            let Some(n) = old.iter().position(|r| r.cfg.name == new.name) else {
                let old = self.parked.remove(&new.name.to_lowercase());
                let mut r = self.make_room(new);
                if let Some(p) = old {
                    (r.conn_only, r.talk_only, r.notice) = p;
                }
                self.rooms.push(r);
                continue;
            };
            let mut r = old.swap_remove(n);
            if r.cfg.parrot != new.parrot {
                r.parrot = Parrot::new(&new, &self.log);
                if r.speaker.as_ref().is_some_and(|s| s.cid == PARROT_CID) {
                    r.speaker = None;
                }
            }
            if r.cfg.opts.manager_mode != new.opts.manager_mode {
                r.mode = new.opts.manager_mode;
            }
            r.cs = new.charset.clone().unwrap_or_else(Charset::utf8);
            r.cfg = new;
            r.dirty = true;
            self.rooms.push(r);
        }
        let gone: Vec<Cid> = self
            .clients
            .values()
            .filter(|c| old.iter().any(|r| r.id == c.room))
            .map(|c| c.cid)
            .collect();
        gone.into_iter().for_each(|cid| self.drop_client(cid, Cause::TerminatedByServer, ""));
        self.after_data_change();
        if shown(&self.rooms) != before {
            self.clients.values_mut().for_each(|c| c.want |= want::NETS);
        }
        if old_cfg.intflags_file != self.cfg.intflags_file {
            self.read_default_flags();
        }
        self.resync_managers = true;
        self.refresh_web = true;
    }
}

/// Role, address, e-mail, manager identities and attributes of a client.
fn details_line(c: &Client) -> Vec<u8> {
    let mut o = c.role.to_string().into_bytes();
    put_str(&mut o, c.addr.to_string().as_bytes());
    put_str(&mut o, c.p.email.as_bytes());
    o.extend(b"04");
    c.mids.iter().for_each(|m| put_str(&mut o, m.as_bytes()));
    let (protocol, internal) = attribute_letters(c);
    put_str(&mut o, protocol.as_bytes());
    put_str(&mut o, internal.as_bytes());
    o
}

fn attribute_letters(c: &Client) -> (String, String) {
    let on = |b: bool, ch: char| if b { ch } else { '.' };
    let int = |f: u8| c.int_flags & f != 0;
    let list = if int(intflags::NO_LIST) { 'N' } else { ['.', 'N', 'C', 'D'][c.format() as usize] };
    let f = [
        list,
        on(c.has(UTF8), 'U'),
        on(c.has(SOUND_ACK), 'A'),
        on(c.has(SHORT_FRAMES), 'S'),
        on(c.has(NO_MESSAGES) || int(intflags::NO_SERVER_MESSAGES), 'M'),
        on(c.has(SPEAKER_INFO), 'I'),
        on(c.has(TEMP_MUTE_BLOCK), 'T'),
        on(c.has(NET_CHANGE_INFO), 'G'),
        on(c.has(MOVE_CLIENT), 'V'),
        on(c.has(CACHE_LIST), 'H'),
    ];
    let g = [
        on(int(intflags::AGGREGATE_LIST), 'A'),
        on(int(intflags::NO_SERVER_SOUNDS), 'S'),
        on(int(intflags::IGNORE_SOUNDS), 's'),
        on(int(intflags::IGNORE_MESSAGES), 'm'),
        on(int(intflags::NO_LIST), 'F'),
    ];
    (f.iter().collect(), g.iter().collect())
}
