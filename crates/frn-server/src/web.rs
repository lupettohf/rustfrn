//! What the web interface and the REST API can see and do.
use crate::{
    config::Config,
    conn::{Cid, Event},
    hub::{now_unix, Client, Hub},
    intflags, networks,
    proto::{BC, CT, DS, NN, ON},
    store::{Person, Sanction},
    sysman::ToManager,
};
use frn_common::{fsutil::write_atomic, id::make_id, ini::Ini};
use frn_web::{file_lock, json, route, settings::Table, App, Route, Value};
use std::{collections::VecDeque, sync::OnceLock};
use tokio::sync::{mpsc, oneshot};

type Answer = Result<Value, String>;

const MAX_CHAT: usize = 200;

/// Recent public messages, for the web interface only.
#[derive(Default)]
pub struct Chat {
    lines: VecDeque<Value>,
}
impl Chat {
    pub fn add(&mut self, room: &str, from: &str, id: &str, text: &str) {
        if self.lines.len() == MAX_CHAT {
            self.lines.pop_front();
        }
        self.lines.push_back(json!({ "time": now_unix(), "room": room, "from": from, "id": id, "text": text }));
    }
    fn of(&self, room: &str) -> Vec<&Value> {
        self.lines.iter().filter(|l| l["room"] == room).collect()
    }
}

fn server_table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| Table::parse(include_str!("settings.txt")))
}
fn room_table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| Table::parse(include_str!("room_settings.txt")))
}

const ON_: &str = r#"{"on":true}"#;
const OFF: &str = r#"{"on":false}"#;

static ROUTES: [Route; 35] = [
    route("GET", "/status", "status", "status", "", "Uptime and the visible rooms with their number of clients"),
    route("GET", "/clients", "clients", "clients", "", "Clients in all visible rooms, without e-mail and IP address"),
    route("GET", "/rooms/{room}/clients", "clients", "clients", "", "Clients in one visible room"),
    route("GET", "/rooms/{room}/messages", "chat", "chat", "", "Recent public messages"),
    route("POST", "/rooms/{room}/messages", "chat", "say", "", "Sends a message as the owner: {text}"),
    route("GET", "/details", "moderate", "overview", "", "Everything about server, managers, rooms and clients"),
    route("GET", "/rooms/{room}", "moderate", "room", "", "Clients, mutes, blocks, admins, access list, notice"),
    route("PUT", "/rooms/{room}/mutes/{id}", "moderate", "mute", ON_, "Mutes a client; {secs} for a limited time"),
    route("DELETE", "/rooms/{room}/mutes/{id}", "moderate", "mute", OFF, "Lifts a mute"),
    route("PUT", "/rooms/{room}/blocks/{id}", "moderate", "block", ON_, "Blocks a client; {secs} for a limited time"),
    route("DELETE", "/rooms/{room}/blocks/{id}", "moderate", "block", OFF, "Lifts a block"),
    route("PUT", "/rooms/{room}/admins/{id}", "moderate", "admin", ON_, "Makes a client an admin"),
    route("DELETE", "/rooms/{room}/admins/{id}", "moderate", "admin", OFF, "Takes the admin role away"),
    route("PUT", "/rooms/{room}/access/{email}", "moderate", "right", ON_, "Adds an address to the access list"),
    route("DELETE", "/rooms/{room}/access/{email}", "moderate", "right", OFF, "Removes an address from the access list"),
    route("PUT", "/rooms/{room}/access/{email}/talk", "moderate", "mark", ON_, "Lets a listed address talk when talking is limited"),
    route("DELETE", "/rooms/{room}/access/{email}/talk", "moderate", "mark", OFF, "Takes that back"),
    route("PUT", "/rooms/{room}/notice", "moderate", "notice", "", "Sets the notice: {text}"),
    route("PUT", "/rooms/{room}/limits", "moderate", "limits", "", "Who may connect and talk: {connect, talk}, true limits to the access list"),
    route("POST", "/rooms/{room}/clients/{id}/move", "moderate", "move", "", "Moves a client: {to}, {secs} for a limited time"),
    route("DELETE", "/rooms/{room}/clients/{id}", "moderate", "kick", "", "Disconnects a client"),
    route("GET", "/log", "control", "log", "", "The end of the log"),
    route("POST", "/reload", "control", "reload", "", "Reads the configuration files again"),
    route("POST", "/managers/{index}/reconnect", "control", "manager", "", "Connects to a system manager anew"),
    route("GET", "/settings", "settings", "settings", "", "All settings; passwords are never shown"),
    route("PATCH", "/settings", "settings", "save_settings", "", "Changes settings: {changes: [{section, key, value}]}"),
    route("GET", "/rooms/{room}/settings", "settings", "room_settings", "", "Settings of a room"),
    route("PATCH", "/rooms/{room}/settings", "settings", "save_room", r#"{"create":false}"#, "Changes settings of a room: {changes: [{key, value}]}"),
    route("POST", "/rooms", "settings", "save_room", r#"{"create":true}"#, "Creates a room: {room, changes}"),
    route("DELETE", "/rooms/{room}", "settings", "delete_room", "", "Deletes a room"),
    route("GET", "/switches", "settings", "switches", "", "Behaviour switches of single clients"),
    route("PUT", "/switches", "settings", "save_switch", "", "Sets the switches of a client: {who, room, flags}; no flags removes them"),
    route("PUT", "/rooms/{room}/manager-mode", "control", "room_mode", "", "System manager use until the next start: {mode}"),
    route("PUT", "/managers/{index}/auth", "control", "manager_auth", ON_, "Lets a manager check passwords"),
    route("DELETE", "/managers/{index}/auth", "control", "manager_auth", OFF, "Stops a manager from checking passwords"),
];

pub struct WebApp(pub mpsc::Sender<Event>);

impl App for WebApp {
    fn title(&self) -> &'static str {
        "FRN Server"
    }
    fn script(&self) -> &'static str {
        include_str!("../assets/server.js")
    }
    fn routes(&self) -> &'static [Route] {
        &ROUTES
    }
    fn call(&self, method: &str, args: &Value) -> Answer {
        let (tx, rx) = oneshot::channel();
        let (method, args) = (method.to_owned(), args.clone());
        let work = Event::Call(Box::new(move |hub: &mut Hub| {
            let _ = tx.send(hub.web_call(&method, &args));
        }));
        self.0.blocking_send(work).map_err(|_| "The server is stopping.")?;
        rx.blocking_recv().map_err(|_| "The server is stopping.")?
    }
}

fn person(p: &Person) -> Value {
    json!({ "callsign": p.callsign, "city": p.city, "country": p.country, "band": p.band })
}

fn sanction(s: &Sanction) -> Value {
    json!({
        "id": s.id, "who": person(&s.who), "created": s.created, "by": s.by_call,
        "expires": s.duration.map(|d| s.created.saturating_add(d)),
    })
}

fn role_name(r: u8) -> &'static str {
    ["user", "admin", "room owner", "server owner"][usize::from(r.min(3))]
}

fn text<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    a[k].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or(format!("{k} is missing"))
}

/// A client ID as such, or the one that belongs to an e-mail address.
fn client_id(a: &Value) -> Result<String, String> {
    let t = text(a, "id")?;
    match t {
        _ if frn_common::id::is_valid_id(t.as_bytes()) => Ok(t.into()),
        _ if frn_common::value::is_valid_email(t) => Ok(make_id(t.as_bytes())),
        _ => Err("A client ID or e-mail address is expected.".into()),
    }
}

fn secs(a: &Value) -> Result<Option<i64>, String> {
    match &a["secs"] {
        Value::Null => Ok(None),
        v => match v.as_i64() {
            Some(0) => Ok(None),
            Some(n) if (1..=100 * 31_556_736).contains(&n) => Ok(Some(n)),
            _ => Err("The time has to be a number of seconds.".into()),
        },
    }
}

impl Hub {
    fn web_call(&mut self, method: &str, a: &Value) -> Answer {
        match method {
            "status" => Ok(self.web_status()),
            "clients" => self.web_clients(a),
            "overview" => Ok(self.web_overview()),
            "log" => {
                let (next, lines) = self.log.since(a["after"].as_u64().unwrap_or(0));
                Ok(json!({ "next": next, "lines": lines }))
            }
            "reload" => {
                let notes = self.reload()?;
                notes.iter().for_each(|n| self.log.log(n));
                Ok(json!({ "notes": notes }))
            }
            "settings" => {
                let ini = Ini::load(&self.cfg.path).map_err(|e| e.to_string())?;
                let get = |s: &str, k: &str| ini.get(s, k).map(str::to_owned);
                Ok(json!({ "groups": server_table().describe(self.cfg.web.allow_unsafe, get), "file": self.cfg.path.display().to_string() }))
            }
            "save_settings" => self.save_settings(&a["changes"]),
            "finish_setup" => {
                if self.cfg.web.setup {
                    self.edit_config(|ini| {
                        frn_web::setup::finish(ini);
                        Ok(())
                    })?;
                    self.log.log("Web interface: the setup is finished");
                }
                Ok(json!({}))
            }
            "save_room" => self.save_room(a),
            "delete_room" => {
                let name = self.web_room(a).map(|i| self.rooms[i].cfg.name.clone())?;
                if self.rooms.len() == 1 {
                    return Err("The last room cannot be deleted.".into());
                }
                // The switches may not name a room that is gone.
                let switches = self.switches_text()?;
                let new = intflags::without_room(&switches, &name);
                let answer = self.edit_rooms(|t| networks::remove(t, &name))?;
                if intflags::entries(&new).len() != intflags::entries(&switches).len() {
                    let p = self.cfg.intflags_file.clone();
                    let _file = file_lock(&p);
                    write_atomic(&p, new.as_bytes()).map_err(|e| format!("{} could not be saved: {e}", p.display()))?;
                    self.read_default_flags();
                }
                Ok(answer)
            }
            "switches" => {
                let t = self.switches_text()?;
                let list: Vec<_> = intflags::entries(&t)
                    .into_iter()
                    .map(|(who, room, flags)| {
                        let name = self.clients.values().find(|c| c.p.id == who).map(|c| &c.p.text[ON]);
                        json!({ "who": who, "name": name, "room": room, "flags": flags })
                    })
                    .collect();
                Ok(json!({ "switches": list, "names": intflags::NAMES }))
            }
            "save_switch" => self.save_switch(a),
            "manager" | "manager_auth" => {
                let n = a["index"].as_u64().or_else(|| a["index"].as_str()?.parse().ok());
                let m = self.managers.iter_mut().find(|m| Some(m.index() as u64) == n).ok_or("There is no such manager.")?;
                if method == "manager" {
                    m.send(ToManager::Disconnect);
                } else {
                    m.auth_enabled = a["on"].as_bool().ok_or("on is missing")?;
                }
                Ok(json!({}))
            }
            _ => self.web_room_call(method, a),
        }
    }

    /// The calls about one room.
    fn web_room_call(&mut self, method: &str, a: &Value) -> Answer {
        let by = self.owner_actor();
        let i = self.web_room(a)?;
        let room = self.rooms[i].cfg.name.clone();
        let on = || a["on"].as_bool().ok_or("on is missing");
        match method {
            "room" => return Ok(self.web_room_page(i)),
            "chat" => return Ok(json!({ "messages": self.chat.of(&room) })),
            "say" => self.owner_message(i, text(a, "text")?),
            "mute" => {
                let (id, on, secs) = (client_id(a)?, on()?, secs(a)?);
                // A new time replaces the old one.
                self.set_mute(&room, &id, false, None, &by);
                if on {
                    self.set_mute(&room, &id, true, secs, &by);
                }
            }
            "block" => {
                let (id, on, secs) = (client_id(a)?, on()?, secs(a)?);
                self.set_block(&room, &id, false, None, &by);
                if on {
                    self.set_block(&room, &id, true, secs, &by);
                }
                if on && !self.is_blocked(&room, &id) {
                    return Err("Owners cannot be blocked.".into());
                }
            }
            "admin" => self.set_admin(&room, &client_id(a)?, on()?, &by),
            "right" | "mark" => {
                let mail = text(a, "email")?;
                if !frn_common::value::is_valid_email(mail) {
                    return Err("This is not an e-mail address.".into());
                }
                if method == "right" {
                    self.set_right(&room, mail, on()?, &by);
                } else {
                    self.mark_right(&room, mail, on()?, &by);
                }
            }
            "notice" => self.set_notice(&room, a["text"].as_str().ok_or("text is missing")?, &by),
            "limits" => {
                if let Some(on) = a["connect"].as_bool() {
                    self.set_conn_only(i, on, &by);
                }
                if let Some(on) = a["talk"].as_bool() {
                    self.set_talk_only(i, on, &by);
                }
            }
            "move" => {
                let to = self.find_room(text(a, "to")?).ok_or("There is no such room.")?;
                let time = secs(a)?.map(i64::unsigned_abs);
                let cid = self.web_client(i, a)?;
                self.move_client(cid, to, time).map_err(|e| match e {
                    "NOCLIENT" => "The client is no longer there.".to_owned(),
                    e => format!("The client cannot be moved: {e}"),
                })?;
            }
            "kick" => {
                let cid = self.web_client(i, a)?;
                self.drop_client(cid, crate::cause::Cause::ByServerOwner, "");
            }
            "room_mode" => {
                let m = crate::config::ManagerMode::parse(text(a, "mode")?).ok_or("Unknown mode")?;
                self.set_room_mode(i, m);
            }
            "room_settings" => return self.room_settings(&room),
            _ => return Err(format!("Unknown request: {method}")),
        }
        Ok(json!({}))
    }

    fn web_room(&self, a: &Value) -> Result<usize, String> {
        self.find_room(a["room"].as_str().unwrap_or("")).ok_or("There is no such room.".into())
    }
    fn web_client(&self, i: usize, a: &Value) -> Result<Cid, String> {
        let id = client_id(a)?;
        let c = self.members(self.rooms[i].id).find(|c| c.p.id == id);
        c.map(|c| c.cid).ok_or("The client is no longer there.".into())
    }

    /// For the public: nothing that a client in the room could not see.
    fn web_status(&self) -> Value {
        let rooms: Vec<_> = self
            .rooms
            .iter()
            .filter(|r| !r.cfg.hidden)
            .map(|r| json!({ "room": r.cfg.name, "clients": self.members(r.id).count(), "busy": r.speaker.is_some() }))
            .collect();
        json!({ "uptime": self.started.elapsed().as_secs(), "version": crate::cli::FULL_NAME, "rooms": rooms })
    }
    fn web_clients(&self, a: &Value) -> Answer {
        let only = a["room"].as_str();
        let mut rooms = self.rooms.iter().filter(|r| !r.cfg.hidden && only.is_none_or(|n| r.cfg.name == n)).peekable();
        if only.is_some() && rooms.peek().is_none() {
            return Err("There is no such room.".into());
        }
        let list: Vec<_> = rooms
            .flat_map(|r| {
                self.members(r.id).map(|c| {
                    let t = &c.p.text;
                    json!({
                        "room": r.cfg.name, "callsign": t[ON], "city": t[CT], "country": t[NN], "band": t[BC],
                        "description": t[DS], "speaking": r.speaker.as_ref().is_some_and(|s| s.cid == c.cid),
                    })
                })
            })
            .collect();
        Ok(json!({ "clients": list }))
    }

    fn client_json(&self, c: &Client) -> Value {
        let t = &c.p.text;
        let room = self.ri(c.room).map(|i| &self.rooms[i]);
        json!({
            "id": c.p.id, "callsign": t[ON], "city": t[CT], "country": t[NN], "band": t[BC], "description": t[DS],
            "email": c.p.email, "ip": c.addr.ip().to_canonical().to_string(), "type": c.p.client_type,
            "status": c.status & 3, "role": role_name(c.role), "secs": c.since.elapsed().as_secs(), "version": c.vx_text,
            "muted": room.is_some_and(|r| self.is_muted(&r.cfg.name, &c.p.id)),
            "may_talk": room.is_none_or(|r| self.may_talk(r, c)),
            "visitor": c.back.is_some(),
        })
    }

    fn web_overview(&self) -> Value {
        let rooms: Vec<_> = self
            .rooms
            .iter()
            .map(|r| {
                let speaker = r.speaker.as_ref().map(|s| {
                    let name = match self.clients.get(&s.cid) {
                        Some(c) => c.p.text[ON].clone(),
                        None => "Parrot".into(),
                    };
                    json!({ "name": name, "secs": s.secs(), "id": self.clients.get(&s.cid).map(|c| &c.p.id) })
                });
                json!({
                    "name": r.cfg.name, "hidden": r.cfg.hidden, "clients": self.members(r.id).count(), "max": r.cfg.max_clients,
                    "speaker": speaker, "connect": r.conn_only, "talk": r.talk_only, "mode": r.mode.name(),
                    "parrot": r.parrot.is_some(), "limit": r.cfg.opts.max_speech_time,
                })
            })
            .collect();
        let managers: Vec<_> = self
            .managers
            .iter()
            .map(|m| json!({ "index": m.index(), "address": m.cfg.address, "port": m.cfg.port, "up": m.up, "auth": m.auth_enabled }))
            .collect();
        json!({
            "uptime": self.started.elapsed().as_secs(), "version": crate::cli::FULL_NAME, "pid": std::process::id(),
            "setup": self.cfg.web.setup, "closed_ports": self.closed_ports,
            "address": self.cfg.present_address, "port": self.cfg.present_port,
            "connections": self.clients.len(), "max": self.cfg.max_total_connections,
            "rooms": rooms, "managers": managers,
        })
    }

    fn web_room_page(&self, i: usize) -> Value {
        let r = &self.rooms[i];
        let n = &r.cfg.name;
        let sanctions = |l: &[Sanction]| -> Vec<Value> { l.iter().filter(|s| s.room == *n).map(sanction).collect() };
        json!({
            "name": n, "owners": r.cfg.owners, "notice": r.notice, "connect": r.conn_only, "talk": r.talk_only,
            "clients": self.members(r.id).map(|c| self.client_json(c)).collect::<Vec<_>>(),
            "mutes": sanctions(&self.mutes),
            "blocks": sanctions(&self.blocks),
            "admins": self.admins.iter().filter(|a| a.room == *n)
                .map(|a| json!({ "id": a.id, "who": person(&a.who), "created": a.created })).collect::<Vec<_>>(),
            "rights": self.rights.iter().filter(|a| a.room == *n)
                .map(|a| json!({ "email": a.email, "who": person(&a.who), "talk": a.marked })).collect::<Vec<_>>(),
            "messages": self.chat.of(n),
        })
    }

    // ---- settings

    fn save_settings(&mut self, changes: &Value) -> Answer {
        let allow = self.cfg.web.allow_unsafe;
        let answer = self.edit_config(|ini| server_table().change(ini, changes, allow, &[]))?;
        self.log.log("Web interface: settings changed");
        Ok(answer)
    }

    /// Changes the file and applies it. If that fails, the file stays as it was.
    fn edit_config(&mut self, change: impl FnOnce(&mut Ini) -> Result<(), String>) -> Answer {
        let _file = file_lock(&self.cfg.path);
        let path = self.cfg.path.clone();
        let mut ini = Ini::load(&path).map_err(|e| e.to_string())?;
        change(&mut ini)?;
        let new = Config::from_ini(&ini, &path)?;
        // Things that are merely ignored at start are mistakes here.
        if let Some(w) = new.warnings.iter().find(|w| w.starts_with("ERROR") && !self.cfg.warnings.contains(w)) {
            return Err(w.trim_start_matches("ERROR: ").into());
        }
        let (rooms, _) = crate::cli::load_rooms(&new)?;
        let first = &new.default_network;
        if *first != self.cfg.default_network && !first.is_empty() && !rooms.iter().any(|r| r.name == *first) {
            return Err("There is no such room.".into());
        }
        let old = std::fs::read(&path).map_err(|e| e.to_string())?;
        ini.save(&path).map_err(|e| format!("{} could not be saved: {e}", path.display()))?;
        let notes = self.reload_or_restore(&path, &old)?;
        Ok(json!({ "notes": notes }))
    }

    /// Applies a changed file, or puts its old content back.
    fn reload_or_restore(&mut self, file: &std::path::Path, old: &[u8]) -> Result<Vec<String>, String> {
        let r = self.reload();
        if r.is_err() {
            let _ = write_atomic(file, old);
        }
        r
    }

    fn room_text(&self) -> Result<String, String> {
        let p = &self.cfg.networks_file;
        let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        let t = utf8(b, p)?;
        // An empty file stands for the built-in rooms: write them down before
        // others are added.
        let empty = networks::parse(&t, &self.cfg)?.is_empty();
        Ok(if empty { format!("{}\n{}", t.trim_end(), networks::BUILTIN) } else { t })
    }

    fn edit_rooms(&mut self, edit: impl FnOnce(&str) -> String) -> Answer {
        let _file = file_lock(&self.cfg.networks_file);
        let new = edit(&self.room_text()?);
        networks::parse(&new, &self.cfg)?;
        let p = self.cfg.networks_file.clone();
        let old = std::fs::read(&p).map_err(|e| e.to_string())?;
        write_atomic(&p, new.as_bytes()).map_err(|e| format!("{} could not be saved: {e}", p.display()))?;
        let notes = self.reload_or_restore(&p, &old)?;
        self.log.log("Web interface: rooms changed");
        Ok(json!({ "notes": notes }))
    }

    fn room_settings(&self, room: &str) -> Answer {
        let opts = networks::options(&self.room_text()?, room);
        let get = |_: &str, k: &str| opts.iter().rev().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.clone());
        Ok(json!({ "groups": room_table().describe(self.cfg.web.allow_unsafe, get), "file": self.cfg.networks_file.display().to_string() }))
    }

    fn save_room(&mut self, a: &Value) -> Answer {
        let name = text(a, "room")?.to_owned();
        let create = a["create"].as_bool().unwrap_or(false);
        let known = self.rooms.iter().any(|r| r.cfg.name.to_lowercase() == name.to_lowercase());
        match (create, known) {
            (true, true) => return Err("There is already a room of this name.".into()),
            (false, false) => return Err("There is no such room.".into()),
            _ => {}
        }
        if create && !networks::valid_name(&name) {
            return Err("Room names have up to 32 characters and contain none of | < > and do not begin with # or ;".into());
        }
        let mut list = Vec::new();
        for c in a["changes"].as_array().into_iter().flatten() {
            let k = c["key"].as_str().unwrap_or("");
            let v = room_table().check("Room", k, c["value"].as_str(), self.cfg.web.allow_unsafe, &[])?;
            if v.as_ref().is_some_and(|v| v.contains(';')) {
                return Err(format!("{k}: semicolons are not possible here."));
            }
            list.push((k.to_owned(), v));
        }
        self.edit_rooms(|t| networks::change(t, &name, &list))
    }

    fn switches_text(&self) -> Result<String, String> {
        let p = &self.cfg.intflags_file;
        match std::fs::read(p) {
            Ok(b) => utf8(b, p),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    fn save_switch(&mut self, a: &Value) -> Answer {
        let who = client_id(&json!({ "id": a["who"] }))?;
        let room = a["room"].as_str().unwrap_or("*");
        let flags = a["flags"].as_str().unwrap_or("").trim();
        if room != "*" && !flags.is_empty() && self.find_room(room).is_none() {
            return Err("There is no such room.".into());
        }
        let plain = flags.chars().all(|c| c.is_ascii_alphanumeric() || "!, ".contains(c));
        if !plain || !flags.is_empty() && intflags::parse_flags(flags).is_none() {
            return Err("Unknown switch.".into());
        }
        let _file = file_lock(&self.cfg.intflags_file);
        let new = intflags::change(&self.switches_text()?, &who, room, flags);
        let p = self.cfg.intflags_file.clone();
        write_atomic(&p, new.as_bytes()).map_err(|e| format!("{} could not be saved: {e}", p.display()))?;
        self.read_default_flags();
        Ok(json!({}))
    }
}

/// Writing back a text that was not understood would damage it.
fn utf8(b: Vec<u8>, file: &std::path::Path) -> Result<String, String> {
    String::from_utf8(b).map_err(|_| format!("{} is not in UTF-8 and cannot be changed here.", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_understood() {
        let read = |section: &str, key: &str, v: &str| {
            let mut ini = Ini::parse("[Server]\nPresentServerPort=10024\nServerOwnerEMail=o@b.it\n[Manager]\nManagerEnabled=Yes\nManagerAuthPassword=x\n");
            ini.set(section, key, v).unwrap();
            format!("{:?}", Config::from_ini(&ini, std::path::Path::new("/x/server.ini")))
        };
        assert_eq!(server_table().misread(read), [""; 0]);
    }

    #[test]
    fn tables_name_real_settings() {
        let code = include_str!("config.rs");
        for s in server_table().0.iter().flat_map(|g| &g.settings) {
            assert!(code.contains(&format!("\"{}\"", s.key)), "{}", s.key);
        }
        let code = include_str!("networks.rs");
        for s in room_table().0.iter().flat_map(|g| &g.settings) {
            assert!(code.contains(&format!("\"{}\"", s.key.to_ascii_lowercase())), "{}", s.key);
        }
    }

    #[test]
    fn public_scopes_reach_only_public_calls() {
        for r in &ROUTES {
            assert_eq!(matches!(r.scope, "status" | "clients"), matches!(r.call, "status" | "clients"), "{}", r.path);
        }
    }
}
