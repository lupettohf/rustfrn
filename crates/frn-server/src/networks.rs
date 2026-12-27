//! `networks.cfg`: rooms and their options.
use crate::config::{AccessInfoMode, Config, ManagerMode, RoomDefaults};
use frn_common::{charset::Charset, value::*};

#[derive(Debug, Clone, PartialEq)]
pub struct Parrot {
    pub enable: bool,
    pub start_stop: bool,
    pub mute_enable: bool,
    pub message_disable: bool,
    pub max_record_time: i64,
    pub pause: i64,
    pub repeat_count: i64,
    pub prefix_file: String,
    pub prefix_max_time: i64,
    pub prefix_repeat_each: bool,
}

impl Default for Parrot {
    fn default() -> Self {
        Self {
            enable: false,
            start_stop: false,
            mute_enable: false,
            message_disable: false,
            max_record_time: 120,
            pause: 2000,
            repeat_count: 1,
            prefix_file: String::new(),
            prefix_max_time: 10,
            prefix_repeat_each: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RoomConfig {
    pub name: String,
    pub owners: Vec<String>,
    pub max_clients: usize,
    pub charset: Option<Charset>,
    pub access_info: AccessInfoMode,
    pub managers_mask: u8,
    pub hidden: bool,
    pub opts: RoomDefaults,
    pub parrot: Parrot,
}

pub const MAX_NAME: usize = 32;

impl RoomConfig {
    pub fn new(name: &str, cfg: &Config) -> Self {
        Self {
            name: name.into(),
            owners: Vec::new(),
            max_clients: 65533,
            charset: cfg.charset.clone(),
            access_info: AccessInfoMode::Original,
            managers_mask: 15,
            hidden: false,
            opts: cfg.room.clone(),
            parrot: Parrot::default(),
        }
    }

    fn apply(&mut self, key: &str, v: &str) -> Result<(), String> {
        let b = |d: &mut bool| {
            if let Some(x) = parse_bool(v) {
                *d = x;
            }
        };
        let int = |d: &mut i64, min: i64, max: i64| {
            if let Ok(x) = v.parse::<i64>() {
                *d = x.clamp(min, max);
            }
        };
        let o = &mut self.opts;
        let p = &mut self.parrot;
        match key.to_ascii_lowercase().as_str() {
            "owneremail" => {
                self.owners =
                    v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
            }
            "maxclients" => {
                let mut n = self.max_clients as i64;
                int(&mut n, 1, 65533);
                self.max_clients = n as usize;
            }
            "charsetname" => {
                self.charset = if v.eq_ignore_ascii_case("BIN") {
                    None
                } else {
                    Some(Charset::new(v).ok_or_else(|| {
                        format!("Network option \"CharsetName\": Invalid or unknown charset name: {v}")
                    })?)
                };
            }
            "accessinfomode" => match v.to_ascii_uppercase().as_str() {
                "ORIGINAL" | "O" | "0" => self.access_info = AccessInfoMode::Original,
                "ALWAYS" | "A" | "1" => self.access_info = AccessInfoMode::Always,
                "NEVER" | "N" | "2" => self.access_info = AccessInfoMode::Never,
                _ => {}
            },
            "managersmask" => {
                let mut n = i64::from(self.managers_mask);
                int(&mut n, 0, 15);
                self.managers_mask = n as u8;
            }
            "hidden" => b(&mut self.hidden),
            "managermode" => o.manager_mode = ManagerMode::parse(v).unwrap_or(o.manager_mode),
            "maxspeechtime" => {
                if let Ok(x) = v.parse::<i64>() {
                    o.max_speech_time = if x < 1 { 300 } else { x.clamp(10, 1800) };
                }
            }
            "speechpause" => int(&mut o.speech_pause, 0, 10_000),
            "quarantinetime" => int(&mut o.quarantine_time, 0, 4000),
            "shortframes" => b(&mut o.short_frames),
            "outputbufferlimit" => {
                let mut n = o.output_buffer_limit as i64;
                int(&mut n, 4096, 16_777_216);
                o.output_buffer_limit = n as usize;
            }
            "outputbufferfactor" => int(&mut o.output_buffer_factor, 1, 10),
            "logclientlevel" => {
                let mut n = i64::from(o.log_client_level);
                int(&mut n, 0, 7);
                o.log_client_level = n as u8;
            }
            "speechlimit" => b(&mut o.speech_limit),
            "alwaysallowserverowner" => b(&mut o.allow_server_owner),
            "alwaysallownetworkowner" => b(&mut o.allow_network_owner),
            "alwaysallowadmin" => b(&mut o.allow_admin),
            "clientsessionmaxtime" => o.session_max_time = parse_time(v).unwrap_or(o.session_max_time),
            "logadmin" => b(&mut o.log_admin),
            "tempmuteblock" => b(&mut o.temp_mute_block),
            "levelmuteblock" => b(&mut o.level_mute_block),
            "exactmuteblock" => b(&mut o.exact_mute_block),
            "uniqcallsign" => b(&mut o.uniq_callsign),
            "serverinfo" => b(&mut o.server_info),
            "netchangeinfo" => b(&mut o.net_change_info),
            "parrotenable" => b(&mut p.enable),
            "parrotstartstopenable" => b(&mut p.start_stop),
            "parrotmuteenable" => b(&mut p.mute_enable),
            "parrotmessagedisable" => b(&mut p.message_disable),
            "parrotmaxrecordtime" => int(&mut p.max_record_time, 10, 300),
            "parrotpause" => int(&mut p.pause, 100, 10_000),
            "parrotrepeatcount" => int(&mut p.repeat_count, 1, 50),
            "parrotprefixfilename" => p.prefix_file = v.to_owned(),
            "parrotprefixmaxtime" => int(&mut p.prefix_max_time, 0, 30),
            "parrotprefixrepeateach" => b(&mut p.prefix_repeat_each),
            _ => {}
        }
        Ok(())
    }

    /// Non-default options in the order the original logs them.
    pub fn describe(&self, cfg: &Config) -> String {
        let (o, d) = (&self.opts, &cfg.room);
        let (p, q) = (&self.parrot, &Parrot::default());
        let mut v: Vec<String> = Vec::new();
        let mut put = |differs: bool, k: &str, val: String| {
            if differs {
                v.push(format!("{k}={val}"));
            }
        };
        macro_rules! num { ($a:ident.$f:ident, $b:ident, $k:literal) => { put($a.$f != $b.$f, $k, $a.$f.to_string()) } }
        macro_rules! flag { ($a:ident.$f:ident, $b:ident, $k:literal) => { put($a.$f != $b.$f, $k, yes_no($a.$f).into()) } }
        put(o.manager_mode != d.manager_mode, "ManagerMode", o.manager_mode.name().into());
        put(self.managers_mask != 15, "ManagersMask", self.managers_mask.to_string());
        put(!self.owners.is_empty(), "OwnerEMail", self.owners.join(","));
        put(self.max_clients != 65533, "MaxClients", self.max_clients.to_string());
        num!(o.max_speech_time, d, "MaxSpeechTime");
        num!(o.speech_pause, d, "SpeechPause");
        num!(o.quarantine_time, d, "QuarantineTime");
        flag!(o.short_frames, d, "ShortFrames");
        num!(o.output_buffer_limit, d, "OutputBufferLimit");
        num!(o.output_buffer_factor, d, "OutputBufferFactor");
        num!(o.log_client_level, d, "LogClientLevel");
        put(
            self.access_info != AccessInfoMode::Original,
            "AccessInfoMode",
            format!("{:?}", self.access_info).to_uppercase(),
        );
        flag!(o.speech_limit, d, "SpeechLimit");
        flag!(o.allow_server_owner, d, "AlwaysAllowServerOwner");
        flag!(o.allow_network_owner, d, "AlwaysAllowNetworkOwner");
        flag!(o.allow_admin, d, "AlwaysAllowAdmin");
        num!(o.session_max_time, d, "ClientSessionMaxTime");
        put(self.hidden, "Hidden", "Yes".into());
        flag!(o.log_admin, d, "LogAdmin");
        flag!(o.temp_mute_block, d, "TempMuteBlock");
        flag!(o.level_mute_block, d, "LevelMuteBlock");
        flag!(o.exact_mute_block, d, "ExactMuteBlock");
        flag!(o.uniq_callsign, d, "UniqCallsign");
        put(
            self.charset != cfg.charset,
            "CharsetName",
            self.charset.as_ref().map_or("BIN", |c| c.name()).into(),
        );
        flag!(o.server_info, d, "ServerInfo");
        flag!(o.net_change_info, d, "NetChangeInfo");
        flag!(p.enable, q, "ParrotEnable");
        flag!(p.start_stop, q, "ParrotStartStopEnable");
        flag!(p.mute_enable, q, "ParrotMuteEnable");
        num!(p.max_record_time, q, "ParrotMaxRecordTime");
        num!(p.pause, q, "ParrotPause");
        num!(p.repeat_count, q, "ParrotRepeatCount");
        flag!(p.message_disable, q, "ParrotMessageDisable");
        put(!p.prefix_file.is_empty(), "ParrotPrefixFileName", p.prefix_file.clone());
        num!(p.prefix_max_time, q, "ParrotPrefixMaxTime");
        flag!(p.prefix_repeat_each, q, "ParrotPrefixRepeatEach");
        v.join("; ")
    }
}

/// Used when the file is missing or unusable, like the original.
pub fn builtin(cfg: &Config) -> Vec<RoomConfig> {
    let mut test = RoomConfig::new("Test", cfg);
    test.parrot.enable = true;
    test.parrot.start_stop = true;
    vec![test, RoomConfig::new("Net01", cfg)]
}

pub fn parse(text: &str, cfg: &Config) -> Result<Vec<RoomConfig>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rooms: Vec<RoomConfig> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        let (name, options) = line.split_once('|').unwrap_or((line, ""));
        let name: String = name.trim().chars().take(MAX_NAME).collect();
        let name = name.trim_end();
        if name.is_empty() || name.chars().any(char::is_control) {
            continue;
        }
        if rooms.iter().any(|r| r.name.to_lowercase() == name.to_lowercase()) {
            return Err(format!("Line {}: String list does not allow duplicates", i + 1));
        }
        let mut room = RoomConfig::new(name, cfg);
        for opt in options.split(';') {
            if let Some((k, v)) = opt.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                if !v.is_empty() {
                    room.apply(k, v)
                        .map_err(|e| format!("Line {}: Network: \"{name}\": {e}", i + 1))?;
                }
            }
        }
        if cfg.managers.is_empty() {
            room.opts.manager_mode = ManagerMode::Standalone;
        }
        rooms.push(room);
    }
    Ok(rooms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use frn_common::ini::Ini;
    fn cfg() -> Config {
        let t = "[Server]\nPresentServerPort=1\nServerOwnerEMail=a@b.c\nServerCharsetName=WINDOWS-1252\n";
        Config::from_ini(&Ini::parse(t), "server.ini".as_ref()).unwrap()
    }
    #[test]
    fn shipped_file() {
        let c = cfg();
        let r = parse(
            "# National\n\n\nTest | ParrotEnable=yes ; ParrotStartStopEnable=no\n\
             Rossija | OwnerEMail=owner1@mail.ru,owner2@mail.ru;\n\
             Привет(UTF8)|CharsetName=UTF-8;MaxSpeechTime=60\nHiddenNet|Hidden=yes;ManagerMode=S\n",
            &c,
        )
        .unwrap();
        let d: Vec<_> = r.iter().map(|r| r.describe(&c)).collect();
        assert_eq!(d[0], "ParrotEnable=Yes");
        assert_eq!(d[1], "OwnerEMail=owner1@mail.ru,owner2@mail.ru");
        assert_eq!(d[2], "MaxSpeechTime=60; CharsetName=UTF-8");
        assert_eq!(d[3], "Hidden=Yes");
    }
    #[test]
    fn errors() {
        let c = cfg();
        assert_eq!(parse("A\n\na|x=1", &c).unwrap_err(), "Line 3: String list does not allow duplicates");
        assert!(parse("B|CharsetName=FOO", &c).unwrap_err().ends_with("charset name: FOO"));
    }
}
