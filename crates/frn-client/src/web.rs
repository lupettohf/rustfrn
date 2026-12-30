//! What the web interface and the REST API can see and do.
use crate::{
    audio,
    config::Config,
    core::{Core, Event},
    link::{role_name, State},
    lists::{Item, Person},
    manager,
    net::flag,
    radio,
};
use frn_common::{chan::put_str, id::is_valid_id, ini::Ini};
use frn_web::{file_lock, json, route, settings::Table, App, Route, Stream, Value};
use std::{
    collections::VecDeque,
    sync::{mpsc::{sync_channel, SyncSender}, OnceLock},
    time::{Duration, Instant},
};

type Answer = Result<Value, String>;

const MAX_CHAT: usize = 200;

/// Recent messages, for the web interface only.
#[derive(Default)]
pub struct Chat {
    lines: VecDeque<Value>,
}
impl Chat {
    pub fn add(&mut self, from: &str, id: &str, text: &str, private: bool, own: bool) {
        if self.lines.len() == MAX_CHAT {
            self.lines.pop_front();
        }
        let time = chrono::Utc::now().timestamp();
        self.lines.push_back(json!({ "time": time, "from": from, "id": id, "text": text, "private": private, "own": own }));
    }
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| Table::parse(&crate::device_names(include_str!("settings.txt"))))
}

const ON: &str = r#"{"on":true}"#;
const OFF: &str = r#"{"on":false}"#;

static ROUTES: [Route; 31] = [
    route("GET", "/status", "status", "status", "", "Connection, room, and who is speaking"),
    route("GET", "/clients", "clients", "clients", "", "Clients in the room"),
    route("GET", "/messages", "chat", "chat", "", "Recent messages"),
    route("POST", "/messages", "chat", "say", "", "Sends a message: {text}, and {to} for a private one"),
    route("GET", "/room", "moderate", "room", "", "Clients with IDs, mutes, blocks, admins, access list, notice, as far as the server tells"),
    route("GET", "/details", "control", "overview", "", "Everything about connection, radio and room"),
    route("PUT", "/connection", "control", "work", ON, "Connects and stays connected"),
    route("DELETE", "/connection", "control", "work", OFF, "Disconnects and stays disconnected"),
    route("POST", "/reconnect", "control", "reconnect", "", "Connects anew"),
    route("PUT", "/transmitter", "control", "ptt", ON, "Lets the client use the transmitter"),
    route("DELETE", "/transmitter", "control", "ptt", OFF, "Keeps the transmitter off"),
    route("PUT", "/receiver", "control", "cos", ON, "Lets the client listen to the receiver"),
    route("DELETE", "/receiver", "control", "cos", OFF, "Ignores the receiver"),
    route("POST", "/test-sound", "control", "test_sound", "", "Plays a short sound; it is transmitted if the transmitter is in use"),
    route("GET", "/log", "control", "log", "", "The end of the log"),
    route("POST", "/reload", "control", "reload", "", "Reads the configuration file again"),
    route("PUT", "/mutes/{id}", "moderate", "mute", ON, "Mutes a client; {secs} for a limited time"),
    route("DELETE", "/mutes/{id}", "moderate", "mute", OFF, "Lifts a mute"),
    route("PUT", "/blocks/{id}", "moderate", "block", ON, "Blocks a client; {secs} for a limited time"),
    route("DELETE", "/blocks/{id}", "moderate", "block", OFF, "Lifts a block"),
    route("PUT", "/admins/{id}", "moderate", "admin", ON, "Makes a client an admin"),
    route("DELETE", "/admins/{id}", "moderate", "admin", OFF, "Takes the admin role away"),
    route("PUT", "/access/{email}", "moderate", "right", ON, "Adds an address to the access list"),
    route("DELETE", "/access/{email}", "moderate", "right", OFF, "Removes an address from the access list"),
    route("PUT", "/access/{email}/talk", "moderate", "mark", ON, "Lets a listed address talk when talking is limited"),
    route("DELETE", "/access/{email}/talk", "moderate", "mark", OFF, "Takes that back"),
    route("POST", "/clients/{id}/move", "moderate", "move", "", "Moves a client: {to}, {secs} for a limited time"),
    route("PUT", "/notice", "moderate", "notice", "", "Sets the notice: {text}"),
    route("PUT", "/limits", "moderate", "limits", "", "Who may connect and talk: {connect, talk}, true limits to the access list"),
    route("GET", "/settings", "settings", "settings", "", "All settings; passwords are never shown"),
    route("PATCH", "/settings", "settings", "save_settings", "", "Changes settings: {changes: [{section, key, value}]}"),
];

pub struct WebApp(pub SyncSender<Event>);

impl App for WebApp {
    fn title(&self) -> &'static str {
        "FRN Client"
    }
    fn script(&self) -> &'static str {
        include_str!("../assets/client.js")
    }
    fn routes(&self) -> &'static [Route] {
        &ROUTES
    }
    fn files(&self) -> &'static [(&'static str, &'static str)] {
        &[("voice.js", include_str!("../assets/voice.js")), ("mic.js", include_str!("../assets/mic.js"))]
    }
    fn stream(&self) -> Result<Stream, String> {
        let tx = self.0.clone();
        self.ask(move |c| c.browsers.join(tx))
    }
    fn call(&self, method: &str, args: &Value) -> Answer {
        // Looking for sound cards and asking the manager take long: not on the
        // core thread.
        let devices = match method {
            "devices" => return Ok(all_devices()),
            "register" => return register(self.ask(|c| c.cfg.clone())?.as_ref()),
            "save_settings" => [true, false].into_iter().flat_map(audio::devices).map(|d| d.name).collect(),
            _ => Vec::new(),
        };
        let (method, args) = (method.to_owned(), args.clone());
        self.ask(move |c| c.web_call(&method, &args, &devices))?
    }
}

impl WebApp {
    /// Runs something on the core thread.
    fn ask<T: Send + 'static>(&self, f: impl FnOnce(&mut Core) -> T + Send + 'static) -> Result<T, String> {
        let (tx, rx) = sync_channel(1);
        let work = Event::Call(Box::new(move |c: &mut Core| drop(tx.try_send(f(c)))));
        self.0.send(work).map_err(|_| "The client is stopping.")?;
        rx.recv_timeout(Duration::from_secs(10)).map_err(|_| "The client does not answer.".into())
    }
}

/// What can be chosen as sound device and as wire to the radio.
fn all_devices() -> Value {
    let sound = |capture| -> Vec<Value> {
        let list = audio::devices(capture).into_iter().filter(|d| d.kind != audio::Kind::Helper);
        list.map(|d| json!({ "name": d.name, "kind": d.kind.name() })).collect()
    };
    let ports: Vec<_> =
        radio::found().iter().map(|f| json!({ "names": f.names, "label": f.label, "allowed": f.allowed })).collect();
    json!({ "input": sound(true), "output": sound(false), "ports": ports })
}

/// Has the system manager send a password by e-mail.
fn register(c: &Config) -> Answer {
    if !c.has_station() {
        return Err("Fill in the station and the e-mail address first.".into());
    }
    match manager::request(c, true, |_| ()) {
        Ok(_) => Ok(json!({})),
        Err((_, 13)) => Err("Somebody else already uses this callsign.".into()),
        Err((_, 14)) => Err("The system manager refuses. Check the e-mail address; the account must not be connected right now.".into()),
        Err((e, _)) => Err(e),
    }
}

fn text<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    a[k].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or(format!("{k} is missing"))
}

fn client_id(a: &Value) -> Result<&str, String> {
    let id = text(a, "id")?;
    // A server disconnects who sends a wrong one.
    if is_valid_id(id.as_bytes()) { Ok(id) } else { Err("A client ID is expected.".into()) }
}

fn public_person(p: &Person, speaking: bool) -> Value {
    json!({
        "callsign": p.callsign, "city": p.city, "country": p.country, "band": p.band, "description": p.description,
        "speaking": speaking,
    })
}

fn person(p: &Person) -> Value {
    json!({
        "id": p.id, "callsign": p.callsign, "city": p.city, "country": p.country, "band": p.band,
        "description": p.description, "type": p.client_type, "status": p.status & 3, "muted": p.muted, "may_talk": !p.listen_only,
    })
}

fn item(i: &Item) -> Value {
    json!({ "id": i.who.id, "who": person(&i.who), "by": i.by, "expires": i.expires, "email": i.email, "talk": i.marked })
}

impl Core {
    fn web_call(&mut self, method: &str, a: &Value, devices: &[String]) -> Answer {
        let on = || a["on"].as_bool().ok_or("on is missing");
        let secs = || match &a["secs"] {
            Value::Null => Ok(0),
            v => v.as_u64().ok_or("The time has to be a number of seconds."),
        };
        match method {
            "status" => return Ok(self.web_status()),
            "clients" => {
                let id = self.voice.receiving().map(|p| p.id.as_str());
                let list: Vec<_> =
                    self.net.clients.iter().map(|p| public_person(p, Some(p.id.as_str()) == id)).collect();
                return Ok(json!({ "clients": list, "available": self.net.has_client_list() }));
            }
            "chat" => return Ok(json!({ "messages": self.chat.lines })),
            "room" => return Ok(self.web_room()),
            "overview" => return Ok(self.web_overview()),
            "log" => {
                let (next, lines) = self.log.since(a["after"].as_u64().unwrap_or(0));
                return Ok(json!({ "next": next, "lines": lines }));
            }
            "reload" => self.reload()?,
            "settings" => {
                let ini = Ini::load(&self.cfg.path).map_err(|e| e.to_string())?;
                let get = |s: &str, k: &str| ini.get(s, k).map(str::to_owned);
                let groups = table().describe(self.cfg.web.allow_unsafe, get);
                return Ok(json!({ "groups": groups, "file": self.cfg.path.display().to_string() }));
            }
            "save_settings" => self.save_settings(&a["changes"], devices)?,
            "finish_setup" => self.finish_setup()?,
            "test_sound" => self.test_sound()?,
            "work" if self.cfg.web.setup => return Err("The setup is not finished yet.".into()),
            "work" if on()? => self.start_work(),
            "work" => self.stop_work(),
            "reconnect" => self.channel(b'T', |_| ())?,
            "ptt" => self.enable_ptt(on()?),
            "cos" => self.cos_enabled = on()?,
            "say" => {
                let (to, t) = (a["to"].as_str().unwrap_or(""), text(a, "text")?);
                if !to.is_empty() && !is_valid_id(to.as_bytes()) {
                    return Err("A client ID is expected.".into());
                }
                self.channel(b'U', |o| ["", to, t].iter().for_each(|v| put_str(o, v.as_bytes())))?;
            }
            "mute" | "block" => {
                let (id, on) = (client_id(a)?, on()?);
                let time = match secs()? {
                    0 => String::new(),
                    n => n.to_string(),
                };
                self.channel(if method == "mute" { b'D' } else { b'E' }, |o| {
                    put_str(o, b"");
                    put_str(o, time.as_bytes());
                    put_str(o, id.as_bytes());
                    o.push(b'0' + u8::from(on));
                })?;
            }
            "admin" | "right" | "mark" => {
                let (code, key) = match method {
                    "admin" => (b'F', "id"),
                    "right" => (b'G', "email"),
                    _ => (b'H', "email"),
                };
                let (who, on) = (if key == "id" { client_id(a)? } else { text(a, key)? }, on()?);
                self.channel(code, |o| {
                    put_str(o, b"");
                    put_str(o, who.as_bytes());
                    o.push(b'0' + u8::from(on));
                })?;
            }
            "notice" => {
                let t = a["text"].as_str().ok_or("text is missing")?;
                self.channel(if t.is_empty() { b'J' } else { b'I' }, |o| {
                    put_str(o, b"");
                    if !t.is_empty() {
                        put_str(o, t.as_bytes());
                    }
                })?;
            }
            "limits" => {
                for (k, code) in [("connect", b'K'), ("talk", b'L')] {
                    if let Some(on) = a[k].as_bool() {
                        self.channel(code, |o| {
                            put_str(o, b"");
                            o.push(b'0' + u8::from(on));
                        })?;
                    }
                }
            }
            "move" => {
                let (id, to, secs) = (client_id(a)?, text(a, "to")?, secs()?);
                self.channel(b'S', |o| {
                    put_str(o, id.as_bytes());
                    put_str(o, b"");
                    put_str(o, to.as_bytes());
                    o.extend(crate::net::packed_int(secs).bytes());
                })?;
            }
            _ => return Err(format!("Unknown request: {method}")),
        }
        Ok(json!({}))
    }

    /// Goes the way of the command channel, which checks roles and arguments.
    fn channel(&mut self, code: u8, args: impl FnOnce(&mut Vec<u8>)) -> Result<(), String> {
        let mut line = vec![b'0', b'0', code, b':'];
        args(&mut line);
        let r = self.request(&line);
        match std::str::from_utf8(&r).unwrap_or("").trim_end() {
            r if r.starts_with('+') => Ok(()),
            "-NOTCONNECTED" => Err("The client is not connected.".into()),
            "-NOTADMIN" => Err("Only admins of the room can do that.".into()),
            "-NOTOWNER" => Err("Only owners of the room can do that.".into()),
            "-NOSUPPORT" => Err("The server does not support that.".into()),
            "-NONET" => Err("There is no such room.".into()),
            "-WRONGEMAIL" => Err("This is not an e-mail address.".into()),
            _ => Err("The input is not valid.".into()),
        }
    }

    fn state(&self) -> (&'static str, Option<u64>) {
        match self.net.state {
            State::Stopped => ("stopped", None),
            State::Pause(t) => ("waiting", Some(t.saturating_duration_since(Instant::now()).as_secs())),
            State::Connecting => ("connecting", None),
            State::LoggingIn => ("logging in", None),
            State::Online => ("online", None),
        }
    }

    /// For the public: nothing that a client in the room could not see.
    fn web_status(&self) -> Value {
        let online = self.net.online();
        json!({
            "uptime": self.started.elapsed().as_secs(), "version": crate::VERSION, "state": self.state().0,
            "server": online.then_some(&self.net.target.address), "room": online.then_some(&self.net.info.network),
            "clients": self.count(), "transmitting": self.voice.transmitting(),
            "speaker": self.voice.receiving().map(|p| p.callsign.as_str()),
        })
    }

    /// Not every server tells how many people are in the room.
    fn count(&self) -> Option<usize> {
        (self.net.list_mode() != flag::NOLIST).then_some(self.net.count)
    }

    fn web_room(&self) -> Value {
        let n = &self.net;
        let list = |l: &[Item]| l.iter().map(item).collect::<Vec<_>>();
        json!({
            "available": n.has_client_list(), "clients": n.clients.iter().map(person).collect::<Vec<_>>(), "count": self.count(),
            "rooms": n.networks, "notice": n.notice, "connect": n.modes.0, "talk": n.modes.1,
            "mutes": list(&n.mutes), "blocks": list(&n.blocks), "admins": list(&n.admins), "rights": list(&n.rights),
        })
    }

    fn web_overview(&self) -> Value {
        let (n, i) = (&self.net, &self.net.info);
        let (state, wait) = self.state();
        let mut all = json!({
            "uptime": self.started.elapsed().as_secs(), "version": crate::VERSION, "pid": std::process::id(),
            "callsign": self.cfg.auth.callsign, "city": self.cfg.auth.city, "id": i.id,
            "setup": self.cfg.web.setup, "problem": n.problem, "sound_problem": self.voice.problem(), "broken": self.wires.broken(),
            "work": n.work, "state": state, "wait": wait, "backup": n.on_backup,
            "server": n.target.address, "port": n.target.port,
            "room": if n.online() { &i.network } else { &n.target.network },
            "role": role_name(i.role), "rank": i.role, "server_build": i.build, "limit": i.speech_limit,
            "can_move": n.has(flag::MOVE_CLIENT), "can_time": n.has(flag::TEMP_MUTE),
            "transmitting": self.voice.transmitting(), "receiving": self.voice.receiving().map(person),
            "from_browser": self.voice.talker().is_some(), "over_secs": self.voice.over_secs(), "carrier": self.voice.carrier.on,
            "level": self.voice.level / 327.67, "buffered": self.voice.buffered() * 40,
            "ptt": self.ptt_enabled, "ptt_on": self.wires.ptt_on, "ptt_wired": self.wires.ptt.is_some(), "cos": self.cos_enabled,
            "messages": self.chat.lines, "messages_on": self.cfg.server.messages_from_server,
        });
        if let (Value::Object(all), Value::Object(room)) = (&mut all, self.web_room()) {
            all.extend(room);
        }
        all
    }

    fn save_settings(&mut self, changes: &Value, devices: &[String]) -> Result<(), String> {
        let allow = self.cfg.web.allow_unsafe;
        self.edit_config(|ini| table().change(ini, changes, allow, devices))?;
        self.log.log("Web interface: settings changed");
        Ok(())
    }

    /// From now on missing entries are mistakes, and the client connects.
    fn finish_setup(&mut self) -> Result<(), String> {
        if self.cfg.web.setup {
            self.edit_config(|ini| {
                frn_web::setup::finish(ini);
                Ok(())
            })?;
            self.log.log("Web interface: the setup is finished");
        }
        self.start_work();
        Ok(())
    }

    /// Changes the file and applies it. If that fails, the file stays as it was.
    fn edit_config(&mut self, change: impl FnOnce(&mut Ini) -> Result<(), String>) -> Result<(), String> {
        let _file = file_lock(&self.cfg.path);
        let path = self.cfg.path.clone();
        let mut ini = Ini::load(&path).map_err(|e| e.to_string())?;
        change(&mut ini)?;
        let new = Config::from_ini(&ini, &path)?;
        let old = std::fs::read(&path).map_err(|e| e.to_string())?;
        ini.save(&path).map_err(|e| format!("{} could not be saved: {e}", path.display()))?;
        if let Err(e) = self.apply(new) {
            let _ = frn_common::fsutil::write_atomic(&path, &old);
            return Err(e);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_understood() {
        let read = |section: &str, key: &str, v: &str| {
            let proxy = "[Internet]\nProxyAddress=proxy\nProxyPort=3128\n";
            let mut ini = Ini::parse(&format!("{}{proxy}", crate::config::tests::MINIMAL));
            ini.set(section, key, v).unwrap();
            format!("{:?}", Config::from_ini(&ini, std::path::Path::new("/x/t.cfg")))
        };
        // SOFT is another word for what YES does, and what SYSTEM means
        // depends on the system: here maybe the same as NONE.
        let bad = table().misread(read);
        let bad: Vec<_> = bad.iter().filter(|b| !["DynamicPasswordMode=SOFT", "ProxyType=SYSTEM"].contains(&b.as_str())).collect();
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn table_names_real_settings() {
        let code = include_str!("config.rs");
        for s in table().0.iter().flat_map(|g| &g.settings) {
            let k = s.key.as_str();
            let short = ["In", "Out", "Enable", "ConnectSound", "Sound"].iter().filter_map(|p| k.strip_prefix(p)).any(|k| code.contains(&format!("\"{k}\"")));
            assert!(short || code.contains(&format!("\"{k}\"")), "{k}");
        }
    }

    #[test]
    fn public_scopes_reach_only_public_calls() {
        for r in &ROUTES {
            assert_eq!(matches!(r.scope, "status" | "clients"), matches!(r.call, "status" | "clients"), "{}", r.path);
        }
    }
}
