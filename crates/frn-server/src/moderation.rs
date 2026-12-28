//! Commands of connected clients and the moderation actions they share with
//! the command channel.
use crate::{
    cause::Cause,
    conn::Cid,
    hub::{now_unix, want, Actor, Client, File, Hub, NETOWNER, OWNER, USER},
    intflags::{IGNORE_MESSAGES, NO_SERVER_MESSAGES},
    lists::AGGREGATE_ID,
    proto::*,
    store::{truncate, Admin, Person, Right, Sanction, MAX_NOTICE},
};
use frn_common::{chan::Args, id::{is_valid_id, make_id}};

type Done = Result<(), Cause>;
const BAD: Cause = Cause::InvalidCommand;

/// Entries of one kind in one room.
const MAX_ENTRIES: usize = 5000;

fn person_or_unknown(c: Option<&Client>) -> Person {
    c.map_or_else(|| Person { client_type: 2, ..Default::default() }, Client::person)
}

fn valid_id(b: &[u8]) -> Result<String, Cause> {
    if is_valid_id(b) { Ok(String::from_utf8_lossy(b).into_owned()) } else { Err(BAD) }
}

impl Hub {
    pub fn client_command(&mut self, cid: Cid, l: &[u8]) -> Done {
        match l {
            b"P" | b"-" => return Ok(()),
            b"TX0" => {
                self.request_tx(cid);
                return Ok(());
            }
            b"RX0" => {
                self.stop_if_speaking(cid);
                return Ok(());
            }
            [b'S', b'T', b':', s @ b'0'..=b'2'] => {
                if let Some(c) = self.clients.get_mut(&cid) {
                    let s = s - b'0';
                    let room = c.room;
                    if std::mem::replace(&mut c.status, s) != s {
                        self.touch_room(room);
                    }
                }
                return Ok(());
            }
            _ => {}
        }
        let n = l.iter().position(|b| *b == b':').filter(|n| (2..=3).contains(n)).ok_or(BAD)?;
        let (cmd, arg) = (&l[..n], &l[n + 1..]);
        let c = self.clients.get(&cid).ok_or(BAD)?;
        match cmd {
            b"TM" => return self.message(cid, arg),
            b"TME" => return self.message_ext(cid, arg),
            _ => {}
        }
        let level = match cmd {
            b"MC" | b"UM" | b"BC" | b"UC" => 1,
            b"AA" | b"DA" | b"AI" | b"AIU" | b"AT" | b"DT" | b"ETX" | b"RTX" | b"ENA" | b"TXR" => NETOWNER,
            b"MVU" => 0,
            _ => return Err(BAD),
        };
        if c.role < level || cmd == b"MVU" && !c.has(MOVE_CLIENT) {
            return Err(Cause::PrivilegeViolation);
        }
        let Some(i) = self.ri(c.room) else { return Ok(()) };
        let room = self.rooms[i].cfg.name.clone();
        let by = Actor { call: c.p.text[ON].clone(), role: c.role, id: c.p.id.clone(), unicode: c.p.unicode };
        let (utf8, temp, unicode) = (c.has(UTF8), c.has(TEMP_MUTE_BLOCK), c.p.unicode);
        let on = matches!(cmd, b"MC" | b"BC" | b"AA" | b"AT" | b"ETX");
        match cmd {
            b"MC" | b"UM" | b"BC" | b"UC" | b"AA" | b"DA" => {
                let t = tags(arg).map_err(|_| BAD)?;
                let id = valid_id(tag(&t, "IP").ok_or(BAD)?)?;
                let secs = match tag(&t, "TI") {
                    Some(v) if on && temp => {
                        let n: i64 = std::str::from_utf8(v).ok().and_then(|v| v.parse().ok()).ok_or(BAD)?;
                        Some(n).filter(|n| (1..=u32::MAX.into()).contains(n))
                    }
                    _ => None,
                };
                let list = match cmd {
                    b"MC" | b"UM" => {
                        self.set_mute(&room, &id, on, secs, &by);
                        want::MUTES
                    }
                    b"BC" | b"UC" => {
                        self.set_block(&room, &id, on, secs, &by);
                        want::BLOCKS
                    }
                    _ => {
                        self.set_admin(&room, &id, on, &by);
                        want::ADMINS
                    }
                };
                self.want_for(cid, list);
            }
            b"AT" | b"DT" | b"ETX" | b"RTX" => {
                let t = tags(arg).map_err(|_| BAD)?;
                let ansi = tag(&t, "EA").filter(|v| !v.is_empty() && v.len() <= 64).ok_or(BAD)?;
                let mail = match tag(&t, "EAU").filter(|v| utf8 && !v.is_empty() && v.len() <= 256) {
                    Some(u) => std::str::from_utf8(u).map_err(|_| BAD)?.to_owned(),
                    None => self.rooms[i].cs.decode(ansi),
                };
                if cmd == b"AT" || cmd == b"DT" {
                    self.set_right(&room, &mail, on, &by);
                } else if self.mark_right(&room, &mail, on, &by) {
                    self.want_for(cid, want::MODES);
                }
                self.want_for(cid, want::RIGHTS);
            }
            b"AI" => {
                let t = tags(arg).map_err(|_| BAD)?;
                let text = tag(&t, "SMS").ok_or(BAD)?;
                let text = self.rooms[i].cs.decode(&text[..text.len().min(MAX_NOTICE)]);
                self.set_notice(&room, &text, &by);
                self.want_for(cid, want::NOTICE);
            }
            b"AIU" => {
                let mut a = Args(arg);
                let ansi = a.bytes().ok_or(BAD)?;
                let text = a.str().ok_or(BAD)?;
                if !unicode || a.end().is_none() || ansi.len() > MAX_NOTICE || text.chars().count() > MAX_NOTICE {
                    return Err(BAD);
                }
                let text = text.to_owned();
                self.set_notice(&room, &text, &by);
                self.want_for(cid, want::NOTICE);
            }
            b"ENA" | b"TXR" => {
                let on = match arg {
                    b"0" => false,
                    b"1" => true,
                    _ => return Err(BAD),
                };
                if cmd == b"ENA" {
                    self.set_conn_only(i, on, &by);
                } else {
                    self.set_talk_only(i, on, &by);
                }
                self.want_for(cid, want::MODES | want::RIGHTS);
            }
            _ => {
                let mut a = Args(arg);
                let id = valid_id(a.bytes().ok_or(BAD)?)?;
                let to = self.find_room(a.str().ok_or(BAD)?).ok_or(BAD)?;
                let secs = read_packed_int(&mut a).ok_or(BAD)?;
                a.end().ok_or(BAD)?;
                let room_id = self.rooms[i].id;
                let target = self.members(room_id).find(|c| c.p.id == id).map(|c| c.cid);
                if let Some(t) = target {
                    let _ = self.move_client(t, to, (secs > 0).then_some(secs.min(u32::MAX.into())));
                }
            }
        }
        Ok(())
    }

    fn want_for(&mut self, cid: Cid, bits: u8) {
        if let Some(c) = self.clients.get_mut(&cid) {
            c.want |= bits;
        }
    }

    pub fn touch_room(&mut self, room: u32) {
        if let Some(i) = self.ri(room) {
            self.rooms[i].dirty = true;
        }
    }

    /// Resends one kind of list to everybody entitled to it in a room.
    pub fn push_list(&mut self, room: &str, f: File) {
        let Some(i) = self.find_room(room) else { return };
        let bits = match f {
            File::Admins => want::ADMINS,
            File::Mutes => want::MUTES,
            File::Blocks => want::BLOCKS,
            File::Rights => want::RIGHTS,
            File::Modes => want::MODES | want::RIGHTS,
            File::Notices => want::NOTICE,
        };
        self.rooms[i].dirty = true;
        let id = self.rooms[i].id;
        self.clients.values_mut().filter(|c| c.room == id && c.role > USER).for_each(|c| c.want |= bits);
    }

    fn online_id(&self, room: &str, id: &str) -> Option<&Client> {
        let i = self.find_room(room)?;
        self.clients.values().find(|c| c.room == self.rooms[i].id && c.p.id == id)
    }

    fn log_action(&self, room: &str, what: &str, target: &str, by: &Actor) {
        let enabled = self.find_room(room).is_some_and(|i| self.rooms[i].cfg.opts.log_admin);
        if enabled {
            // Same line as the original where it writes one.
            if let Some(c) = self.online_id(room, target).filter(|_| what == "ADDED_INTO_ADMINS") {
                let role = ["CLIENT", "ADMIN", "NETOWNER", "SERVOWNER"][usize::from(by.role.min(3))];
                let mail = match by.role {
                    OWNER => self.cfg.owner_email.clone(),
                    _ => self.online_id(room, &by.id).map(|c| c.p.email.clone()).unwrap_or_default(),
                };
                let who = format!("by={role} byCall=`{}` byEMail=`{mail}`", by.call);
                return self.log_client(c, &format!("{what}: {who}  {}", self.attrs(c)));
            }
            self.log.log(&format!("Net=`{room}` {what} `{target}`: by=`{}` byCall=`{}`", by.id, by.call));
        }
    }

    // ---- messages --------------------------------------------------------

    fn message(&mut self, cid: Cid, arg: &[u8]) -> Done {
        let t = tags(arg).map_err(|_| BAD)?;
        let text = tag(&t, "MS").ok_or(BAD)?;
        let text = &text[..text.len().min(MAX_TEXT)];
        let to = match tag(&t, "ID").filter(|v| !v.is_empty()) {
            Some(v) => Some(valid_id(v)?),
            None => None,
        };
        self.deliver(cid, to, text, None);
        Ok(())
    }

    fn message_ext(&mut self, cid: Cid, arg: &[u8]) -> Done {
        if !self.clients.get(&cid).is_some_and(|c| c.has(UTF8)) {
            return Err(BAD);
        }
        let mut a = Args(arg);
        let to = match a.bytes().ok_or(BAD)? {
            b"" => None,
            v => Some(valid_id(v)?),
        };
        let ansi = a.bytes().ok_or(BAD)?;
        let text = std::str::from_utf8(a.bytes().ok_or(BAD)?).map_err(|_| BAD)?;
        a.end().ok_or(BAD)?;
        let control = |c: char| c.is_control() && c != '\t';
        if text.chars().any(control) || ansi.iter().any(|b| *b < 0x20 && *b != b'\t') {
            return Err(Cause::InvalidCharacters);
        }
        let text: String = text.chars().take(MAX_TEXT).collect();
        self.deliver(cid, to, &ansi[..ansi.len().min(MAX_TEXT)], Some(text.trim_end()));
        Ok(())
    }

    fn deliver(&mut self, from: Cid, to: Option<String>, ansi: &[u8], text: Option<&str>) {
        let Some(c) = self.clients.get(&from) else { return };
        let Some(i) = self.ri(c.room) else { return };
        if !c.online() || c.int_flags & IGNORE_MESSAGES != 0 {
            return;
        }
        let (rate, burst) = crate::hub::CHAT_RATE;
        let Some(c) = self.clients.get_mut(&from) else { return };
        if !c.chat.take(rate, burst) {
            return;
        }
        let c = &self.clients[&from];
        let ansi = ansi.trim_ascii_end();
        let sender = c.p.id.clone();
        let parrot = self.rooms[i].parrot.as_ref().map(|p| p.profile.id.clone());
        if to.is_none() || to == parrot {
            self.parrot_hears(i, ansi);
        }
        if to.is_some() && to == parrot {
            return;
        }
        // Answering "all others" means answering everybody.
        let to = to.filter(|id| id != AGGREGATE_ID);
        self.announce(i, from, true);
        if to.is_none() {
            let r = &self.rooms[i];
            let shown = text.map_or_else(|| r.cs.decode(ansi), str::to_owned);
            let name = self.clients[&from].p.text[ON].clone();
            self.chat.add(&r.cfg.name, &name, &sender, &shown);
        }
        let room = self.rooms[i].id;
        for c in self.members(room).filter(|c| to.as_ref().is_none_or(|id| c.p.id == *id)) {
            if c.has(NO_MESSAGES) || c.int_flags & NO_SERVER_MESSAGES != 0 {
                continue;
            }
            let (utf8, body) = match text {
                Some(t) if c.has(UTF8) => (true, t.as_bytes()),
                _ => (false, ansi),
            };
            let (id, kind) = match (c.aggregated(), &to) {
                (true, _) => (AGGREGATE_ID, "A"),
                (false, None) => (sender.as_str(), "A"),
                (false, Some(_)) => (sender.as_str(), "P"),
            };
            c.send(chat_message(utf8, id, body, kind));
        }
    }

    /// A message from the server owner, sent by the web interface.
    pub fn owner_message(&mut self, i: usize, text: &str) {
        let id = make_id(self.cfg.owner_email.as_bytes());
        let text: String = clean(text).chars().take(MAX_TEXT).collect();
        let room = &self.rooms[i];
        let ansi = room.cs.encode(&text);
        self.chat.add(&room.cfg.name, "Server", &id, &text);
        let ansi = &ansi[..ansi.len().min(MAX_TEXT)];
        for c in self.members(room.id).filter(|c| !c.has(NO_MESSAGES) && c.int_flags & NO_SERVER_MESSAGES == 0) {
            let body = if c.has(UTF8) { text.as_bytes() } else { ansi };
            c.send(chat_message(c.has(UTF8), &id, body, "A"));
        }
    }

    // ---- moderation ------------------------------------------------------

    fn may_lift(&self, s: &Sanction, by: &Actor) -> bool {
        let o = self.find_room(&s.room).map(|i| &self.rooms[i].cfg.opts);
        let (level, exact) = o.map_or((false, false), |o| (o.level_mute_block, o.exact_mute_block));
        if level && by.role < s.by_role {
            return false;
        }
        // Together with levels, a higher role may always lift.
        !exact || by.id == s.by_id || level && by.role > s.by_role
    }

    fn put_sanction(&mut self, f: File, room: &str, id: &str, on: bool, secs: Option<i64>, by: &Actor) -> bool {
        let target = self.online_id(room, id);
        let (online, mut who) = (target.is_some(), person_or_unknown(target));
        let list = if f == File::Mutes { &self.mutes } else { &self.blocks };
        let old = list.iter().position(|s| s.room == room && s.id == id);
        // Nobody can shorten the sanction of somebody present by repeating it.
        let allowed = match old {
            Some(n) if on => !online && self.may_lift(&list[n], by),
            Some(n) => self.may_lift(&list[n], by),
            None => on,
        };
        if !allowed {
            return false;
        }
        let list = if f == File::Mutes { &mut self.mutes } else { &mut self.blocks };
        if let Some(n) = old {
            let old = list.remove(n);
            if !online {
                who = old.who;
            }
        }
        if on && list.iter().filter(|s| s.room == room).count() >= MAX_ENTRIES {
            return false;
        }
        if on {
            list.push(Sanction {
                room: room.into(),
                id: id.into(),
                who,
                created: now_unix(),
                by_call: by.call.clone(),
                by_unicode: by.unicode,
                by_role: by.role,
                by_id: by.id.clone(),
                duration: secs,
            });
        }
        self.save(f);
        self.push_list(room, f);
        true
    }

    pub fn set_mute(&mut self, room: &str, id: &str, on: bool, secs: Option<i64>, by: &Actor) {
        if let Some(i) = self.find_room(room) {
            let is_parrot = self.rooms[i].parrot.as_ref().is_some_and(|p| p.profile.id == id);
            if on && is_parrot && !self.rooms[i].cfg.parrot.mute_enable {
                return;
            }
        }
        if self.put_sanction(File::Mutes, room, id, on, secs, by) {
            self.log_action(room, if on { "MUTED" } else { "UNMUTED" }, id, by);
            if on {
                if let Some(cid) = self.online_id(room, id).map(|c| c.cid) {
                    self.stop_if_speaking(cid);
                }
            }
        }
    }

    pub fn set_block(&mut self, room: &str, id: &str, on: bool, secs: Option<i64>, by: &Actor) {
        let Some(i) = self.find_room(room) else { return };
        let r = &self.rooms[i];
        let is_owner = |mail: &str| make_id(mail.as_bytes()) == id;
        let exempt = is_owner(&self.cfg.owner_email)
            || r.cfg.owners.iter().any(|o| is_owner(o))
            || r.parrot.as_ref().is_some_and(|p| p.profile.id == id);
        if on && exempt {
            return;
        }
        if self.put_sanction(File::Blocks, room, id, on, secs, by) {
            self.log_action(room, if on { "BLOCKED" } else { "UNBLOCKED" }, id, by);
            if on {
                if let Some(cid) = self.online_id(room, id).map(|c| c.cid) {
                    self.drop_client(cid, Cause::AdminBlock, "");
                }
            }
        }
    }

    pub fn set_admin(&mut self, room: &str, id: &str, on: bool, by: &Actor) {
        let old = self.admins.iter().position(|a| a.room == room && a.id == id);
        if on == old.is_some() {
            return;
        }
        let target = self.online_id(room, id);
        if on && target.is_some_and(|c| c.role >= NETOWNER) {
            return;
        }
        let kick = target.map(|c| c.cid);
        match old {
            Some(n) => drop(self.admins.remove(n)),
            None if self.admins.iter().filter(|a| a.room == room).count() >= MAX_ENTRIES => return,
            None => {
                let who = person_or_unknown(target);
                self.admins.push(Admin { room: room.into(), id: id.into(), who, created: now_unix() });
            }
        }
        self.save(File::Admins);
        self.push_list(room, File::Admins);
        self.log_action(room, if on { "ADDED_INTO_ADMINS" } else { "DELETED_FROM_ADMINS" }, id, by);
        if let Some(cid) = kick.filter(|cid| self.clients[cid].role < NETOWNER) {
            // It reconnects and is then given its new role.
            self.drop_client(cid, Cause::NewRole, "");
        }
    }

    pub fn set_right(&mut self, room: &str, email: &str, on: bool, by: &Actor) {
        let email = clean(email.trim());
        let old = self.rights.iter().position(|r| r.room == room && r.email == email);
        if email.is_empty() || on == old.is_some() {
            return;
        }
        match old {
            Some(n) => drop(self.rights.remove(n)),
            None if self.rights.iter().filter(|r| r.room == room).count() >= MAX_ENTRIES => return,
            None => {
                let who = person_or_unknown(self.online_id(room, &make_id(email.as_bytes())));
                self.rights.push(Right { room: room.into(), marked: false, email: email.clone(), who, created: now_unix() });
            }
        }
        self.rights_changed(room);
        self.log_action(room, if on { "ADDED_INTO_RIGHTS" } else { "DELETED_FROM_RIGHTS" }, &email, by);
    }

    /// Returns whether anything changed.
    pub fn mark_right(&mut self, room: &str, email: &str, on: bool, by: &Actor) -> bool {
        let Some(r) = self.rights.iter_mut().find(|r| r.room == room && r.email == email) else { return false };
        let changed = std::mem::replace(&mut r.marked, on) != on;
        if changed {
            self.rights_changed(room);
            self.log_action(room, if on { "MARKED" } else { "UNMARKED" }, email, by);
        }
        changed
    }

    fn rights_changed(&mut self, room: &str) {
        self.save(File::Rights);
        self.push_list(room, File::Rights);
        if let Some(i) = self.find_room(room) {
            self.enforce_restrictions(i);
        }
    }

    pub fn set_notice(&mut self, room: &str, text: &str, by: &Actor) {
        let Some(i) = self.find_room(room) else { return };
        let text = truncate(clean(text).trim(), MAX_NOTICE).to_owned();
        if self.rooms[i].notice != text {
            self.log_action(room, "NOTICE", &text, by);
            self.rooms[i].notice = text;
            self.save(File::Notices);
            self.push_list(room, File::Notices);
        }
    }

    pub fn set_conn_only(&mut self, i: usize, on: bool, by: &Actor) {
        if std::mem::replace(&mut self.rooms[i].conn_only, on) != on {
            self.modes_changed(i, if on { "CONNECT_LISTED_ONLY" } else { "CONNECT_ALL" }, by);
        }
    }
    pub fn set_talk_only(&mut self, i: usize, on: bool, by: &Actor) {
        if std::mem::replace(&mut self.rooms[i].talk_only, on) != on {
            self.modes_changed(i, if on { "TALK_MARKED_ONLY" } else { "TALK_ALL" }, by);
        }
    }
    fn modes_changed(&mut self, i: usize, what: &str, by: &Actor) {
        let room = self.rooms[i].cfg.name.clone();
        self.save(File::Modes);
        self.push_list(&room, File::Modes);
        self.log_action(&room, what, "", by);
        self.enforce_restrictions(i);
    }

    /// Applies a changed access list or restriction to those already online.
    pub fn enforce_restrictions(&mut self, i: usize) {
        let room = &self.rooms[i];
        let mine = || self.clients.values().filter(|c| c.room == room.id && c.role < NETOWNER);
        let out: Vec<Cid> = mine()
            .filter(|c| room.conn_only && self.right(&room.cfg.name, &c.p.email).is_none())
            .map(|c| c.cid)
            .collect();
        let quiet: Vec<Cid> = mine().filter(|c| !self.may_talk(room, c)).map(|c| c.cid).collect();
        self.rooms[i].dirty = true;
        quiet.into_iter().for_each(|cid| self.stop_if_speaking(cid));
        out.into_iter().for_each(|cid| self.drop_client(cid, Cause::AdminBlock, ""));
    }

    pub fn expire_sanctions(&mut self) {
        let now = now_unix();
        for f in [File::Mutes, File::Blocks] {
            let list = if f == File::Mutes { &mut self.mutes } else { &mut self.blocks };
            let rooms: Vec<String> = list.iter().filter(|s| s.expired(now)).map(|s| s.room.clone()).collect();
            if rooms.is_empty() {
                continue;
            }
            list.retain(|s| !s.expired(now));
            self.save(f);
            rooms.iter().for_each(|r| self.push_list(r, f));
        }
    }
}
