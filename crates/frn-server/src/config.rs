//! `server.ini`.
use frn_common::{charset::Charset, ini::Ini, process::signal, value::*};
use frn_web::setup;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ManagerMode {
    Standalone,
    Notify,
    Light,
    Frn,
}

impl ManagerMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "0" | "S" | "STANDALONE" => Some(Self::Standalone),
            "1" | "N" | "NOTIFY" => Some(Self::Notify),
            "2" | "L" | "LIGHT" => Some(Self::Light),
            "3" | "F" | "FRN" => Some(Self::Frn),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        ["STANDALONE", "NOTIFY", "LIGHT", "FRN"][self as usize]
    }
    pub fn letter(self) -> char {
        ['S', 'N', 'L', 'F'][self as usize]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessInfoMode {
    Original,
    Always,
    Never,
}

/// Settings a room inherits from the `[Server]` section.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomDefaults {
    pub manager_mode: ManagerMode,
    pub max_speech_time: i64,
    pub speech_pause: i64,
    pub quarantine_time: i64,
    pub short_frames: bool,
    pub output_buffer_limit: usize,
    pub output_buffer_factor: i64,
    pub log_client_level: u8,
    pub speech_limit: bool,
    pub allow_server_owner: bool,
    pub allow_network_owner: bool,
    pub allow_admin: bool,
    pub session_max_time: i64,
    pub log_admin: bool,
    pub temp_mute_block: bool,
    pub level_mute_block: bool,
    pub exact_mute_block: bool,
    pub uniq_callsign: bool,
    pub server_info: bool,
    pub net_change_info: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ManagerConfig {
    pub index: usize,
    pub section: &'static str,
    pub address: String,
    pub port: u16,
    pub email: String,
    pub password: String,
    pub server_version: i64,
    pub present_address: String,
    pub present_port: u16,
    pub reconnect_interval: i64,
    pub delay_after_connect: i64,
    pub substitute_source: bool,
    pub log_errors: bool,
    pub log_debug: i64,
    pub connect_timeout: i64,
    pub activity_timeout: i64,
    pub prefer_ipv4: bool,
    pub invalid_password_script: Option<String>,
    pub success_auth_script: Option<String>,
    pub empty_description: bool,
    pub unicode_client: bool,
    pub multiple: bool,
    pub delay_requests_ticks: i64,
    pub confirm_email_to_mask: u8,
    pub confirm_email_enabled: bool,
    pub auth_enabled: bool,
}

// Some options are never read: they are accepted so that configuration files
// written for the original server keep working.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Config {
    pub path: PathBuf,
    pub present_address: String,
    pub present_port: u16,
    pub owner_email: String,
    /// Needed for the rights of the owner, if set.
    pub owner_password: String,
    /// Whether other roles need a manager's confirmation; by default where a
    /// manager is used.
    pub proven_roles: Option<bool>,
    pub server_version: i64,
    pub last_client_version: i64,
    pub listen: Vec<(u16, IpVersion)>,
    pub backup_address: String,
    pub backup_port: Option<u16>,
    pub charset: Option<Charset>,
    pub default_country: String,
    pub default_network: String,
    pub disable_dupl: bool,
    pub handshake_timeout: i64,
    pub activity_timeout: i64,
    pub room: RoomDefaults,
    pub manager_secondary_auth_time: i64,
    pub manager_secondary_auth_once: bool,
    pub explicit_tx_reject: bool,
    pub connect_script: Option<String>,
    pub max_wait_connections: i32,
    pub max_total_connections: usize,
    pub max_per_address: Option<usize>,
    pub max_per_address_rate: usize,
    pub address_measure_time: i64,
    pub log_exec: bool,
    pub log_reopen: bool,
    pub log_data: bool,
    pub reopen_signal: i32,
    pub networks_file: PathBuf,
    pub admins_file: PathBuf,
    pub mutes_file: PathBuf,
    pub blocks_file: PathBuf,
    pub modes_file: PathBuf,
    pub rights_file: PathBuf,
    pub notices_file: PathBuf,
    pub owner_file: PathBuf,
    pub intflags_file: PathBuf,
    pub data_dir: PathBuf,
    pub system_charset: Option<Charset>,
    pub pid_file: PathBuf,
    pub log_file: PathBuf,
    pub data_change_script: Option<String>,
    pub list_delimiter: char,
    pub reread_compare_attr: bool,
    pub command_enabled: bool,
    pub command_ip: IpVersion,
    pub command_port: u16,
    pub command_log_level: i64,
    pub managers: Vec<ManagerConfig>,
    pub web: frn_web::WebConfig,
    /// Problems found while reading, already worded for the user.
    pub warnings: Vec<String>,
}

struct Reader<'a>(&'a Ini, &'a str);

impl Reader<'_> {
    fn str(&self, k: &str) -> Option<String> {
        self.0.get(self.1, k).map(str::to_owned)
    }
    fn text(&self, k: &str) -> String {
        self.str(k).unwrap_or_default()
    }
    fn bool(&self, k: &str, d: bool) -> bool {
        self.0.get(self.1, k).and_then(parse_bool).unwrap_or(d)
    }
    fn raw_int(&self, k: &str) -> Option<i64> {
        self.0.get(self.1, k)?.parse().ok()
    }
    /// Values below 1 select the default, others are clamped.
    fn int(&self, k: &str, d: i64, min: i64, max: i64) -> i64 {
        self.raw_int(k).filter(|v| *v >= 1).map_or(d, |v| v.clamp(min, max))
    }
    /// Clamped, with zero allowed.
    fn int0(&self, k: &str, d: i64, min: i64, max: i64) -> i64 {
        self.raw_int(k).unwrap_or(d).clamp(min, max)
    }
    fn time(&self, k: &str) -> Option<i64> {
        self.0.get(self.1, k).and_then(parse_time)
    }
}

pub fn local_ip(v: IpVersion) -> std::net::IpAddr {
    match v {
        IpVersion::V6 => std::net::Ipv6Addr::LOCALHOST.into(),
        _ => std::net::Ipv4Addr::LOCALHOST.into(),
    }
}

pub const MANAGER_SECTIONS: [&str; 4] = ["Manager", "Manager1", "Manager2", "Manager3"];

/// Relative names count from the folder of the program, as in the original. An
/// installation that keeps its files apart from the program can instead be
/// started from their folder.
pub fn base_dir(config: &Path) -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| "/".into());
    let own = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_owned));
    let folder = config.parent().and_then(|p| std::fs::canonicalize(p).ok());
    match own {
        Some(d) if config.is_relative() && d.join(config).is_file() => d,
        Some(d) if config.is_absolute() && folder.as_ref() != Some(&cwd) && std::fs::canonicalize(&d).ok() == folder => d,
        _ => cwd,
    }
}

/// A new configuration for the setup, which asks for everything else.
pub fn starter(path: &Path) -> Result<String, String> {
    let mut ini = Ini::parse(include_str!("starter.txt"));
    for (key, name) in [("PidFile", "frnserver.pid"), ("LogFile", "frnserver.log")] {
        ini.set("System", key, &path.with_file_name(name).display().to_string())?;
    }
    if let Some(d) = path.parent() {
        ini.set("System", "DataDir", &d.display().to_string())?;
    }
    ini.set("System", "NetworksFileName", &path.with_file_name("networks.cfg").display().to_string())?;
    ini.set("System", "IntFlagsFileName", &path.with_file_name("intflags.cfg").display().to_string())?;
    Ok(ini.to_text())
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let ini = Ini::load(path).map_err(|e| e.to_string())?;
        Self::from_ini(&ini, path)
    }

    pub fn from_ini(ini: &Ini, path: &Path) -> Result<Self, String> {
        let mut filled = ini.clone();
        let setup = setup::pending(ini);
        if setup {
            setup::fill(&mut filled, &[("Server", "PresentServerPort", "10024"), ("Server", "ServerOwnerEMail", "-")])?;
        }
        let ini = &filled;
        let s = Reader(ini, "Server");
        let y = Reader(ini, "System");
        let c = Reader(ini, "Command");
        let mut warnings = Vec::new();
        let cwd = base_dir(path);
        let data_dir = cwd.join(y.text("DataDir"));
        let file = |k: &str, d: &str| data_dir.join(y.str(k).unwrap_or_else(|| d.into()));
        let charset = |r: &Reader, k: &str| -> Result<Option<Charset>, String> {
            match r.str(k) {
                Some(n) if !n.eq_ignore_ascii_case("BIN") => Charset::new(&n).map(Some).ok_or_else(|| {
                    format!("Parameter [{}].{k}: Invalid or unknown charset name: {n}", r.1)
                }),
                _ => Ok(None),
            }
        };
        let port = |k: &str| {
            let v = s.text(k);
            parse_port(&v).ok_or_else(|| {
                format!("Invalid server port in the [Server].{k} parameter: {v}")
            })
        };
        let mut ipver = s.str("IPVersion").and_then(|v| IpVersion::parse(&v)).unwrap_or(IpVersion::Both);
        if ipver != IpVersion::V4 && !has_ipv6() {
            warnings.push("WARNING: IPv6 is not supported by the system; switching to IPv4 only".into());
            ipver = IpVersion::V4;
        }
        let present_port = port("PresentServerPort")?;
        let owner_email = s.str("ServerOwnerEMail").ok_or(
            "Empty server owner email address in the parameter [Server].ServerOwnerEMail",
        )?;
        let present_address = s.text("PresentServerAddress");
        if present_address.len() > 253
            || present_address.chars().any(|c| c.is_whitespace() || c.is_control() || "<>".contains(c))
        {
            return Err(format!("Invalid present server address: [{present_address}]"));
        }
        let ascii = |a: String| ascii_host(&a).ok_or(format!("Invalid present server address: [{a}]"));
        let present_address = ascii(present_address)?;
        let backup = s.text("BackupServerAddress");
        let backup_address = ascii_host(&backup).ok_or(format!("Invalid backup server address: [{backup}]"))?;
        let mut listen: Vec<_> = s
            .text("ListenServerPorts")
            .split_whitespace()
            .filter_map(|item| {
                let (p, v) = item.split_once('/').map_or((item, None), |(p, v)| (p, Some(v)));
                let v = v.map_or(Some(ipver), IpVersion::parse)?;
                Some((parse_port(p)?, if ipver == IpVersion::V4 { ipver } else { v }))
            })
            .collect();
        if listen.is_empty() {
            listen.push((present_port, ipver));
        }
        let backup_port = match s.str("BackupServerPort") {
            Some(v) => Some(parse_port(&v).ok_or_else(|| {
                format!("Invalid backup server port on parameter [Server].BackupServerPort: {v}")
            })?),
            None => None,
        };
        let room = RoomDefaults {
            manager_mode: s
                .str("ManagerMode")
                .and_then(|v| ManagerMode::parse(&v))
                .unwrap_or(ManagerMode::Standalone),
            max_speech_time: s
                .time("MaxSpeechTime")
                .filter(|v| *v >= 1)
                .map_or(300, |v| v.clamp(10, 1800)),
            speech_pause: s.int0("SpeechPause", 0, 0, 10_000),
            quarantine_time: s.int0("QuarantineTime", 0, 0, 4000),
            short_frames: s.bool("ShortFrames", true),
            output_buffer_limit: s.int("OutputBufferLimit", 131_072, 4096, 16_777_216) as usize,
            output_buffer_factor: s.int("OutputBufferFactor", 3, 0, 10).max(1),
            log_client_level: y.raw_int("LogClientLevel").unwrap_or(2).clamp(0, 9) as u8,
            speech_limit: s.bool("SpeechLimit", true),
            allow_server_owner: s.bool("AlwaysAllowServerOwner", true),
            allow_network_owner: s.bool("AlwaysAllowNetworkOwner", false),
            allow_admin: s.bool("AlwaysAllowAdmin", false),
            session_max_time: s.time("ClientSessionMaxTime").unwrap_or(0),
            log_admin: s.bool("LogAdmin", true),
            temp_mute_block: s.bool("TempMuteBlock", true),
            level_mute_block: s.bool("LevelMuteBlock", false),
            exact_mute_block: s.bool("ExactMuteBlock", false),
            uniq_callsign: s.bool("UniqCallsign", false),
            server_info: s.bool("ServerInfo", true),
            net_change_info: s.bool("NetChangeInfo", true),
        };
        let server_version = s.int("ServerVersion", 2_014_004, 1, 9_999_999);
        let mut managers = Vec::new();
        for (index, section) in MANAGER_SECTIONS.into_iter().enumerate() {
            let m = Reader(ini, section);
            if !m.bool("ManagerEnabled", false) {
                continue;
            }
            let mut bad = Vec::new();
            let port_text = m.str("ManagerPort").unwrap_or_else(|| "10025".into());
            let mport = parse_port(&port_text);
            if mport.is_none() {
                bad.push(format!("ERROR: Parameter ManagerPort in section [{section}] is invalid"));
            }
            let email = m.str("ManagerAuthEMail").unwrap_or_else(|| owner_email.clone());
            let password = m.text("ManagerAuthPassword");
            if password.is_empty() {
                bad.push(format!("ERROR: Parameter ManagerAuthPassword in section [{section}] is empty"));
            }
            if !bad.is_empty() {
                warnings.append(&mut bad);
                warnings.push(format!(
                    "WARNING: Section [{section}] is disabled because of configuration errors"
                ));
                continue;
            }
            managers.push(ManagerConfig {
                index,
                section,
                address: m.str("ManagerAddress").unwrap_or_else(|| "sysman.lpd-net.ru".into()),
                port: mport.unwrap_or(10025),
                email,
                password,
                server_version: m.int("ServerVersion", server_version, 1, 9_999_999),
                present_address: m.str("PresentServerAddress").map_or(Ok(present_address.clone()), ascii)?,
                present_port: m
                    .str("PresentServerPort")
                    .and_then(|v| parse_port(&v))
                    .unwrap_or(present_port),
                reconnect_interval: m
                    .time("ManagerReconnectInterval")
                    .filter(|v| *v >= 1)
                    .map_or(60, |v| v.clamp(1, 3600)),
                delay_after_connect: m.int("ManagerDelayAfterConnect", 10, 1, 300),
                substitute_source: m.bool("SubstituteSource", true),
                log_errors: m.bool("ManagerLogErrors", true),
                log_debug: m.raw_int("ManagerLogDebug").unwrap_or(0),
                connect_timeout: m.int("ManagerConnectTimeout", 10, 1, 30),
                activity_timeout: m.int("ManagerActivityTimeout", 8, 1, 30),
                prefer_ipv4: m.bool("ManagerPreferIPv4", true),
                invalid_password_script: m
                    .str("ManagerInvalidPasswordScript")
                    .or_else(|| s.str("ManagerInvalidPasswordScript")),
                success_auth_script: m.str("ManagerSuccessAuthScript"),
                empty_description: m
                    .bool("ManagerEmptyDescription", s.bool("ManagerEmptyDescription", false)),
                unicode_client: m.bool("ManagerUnicodeClient", s.bool("ManagerUnicodeClient", true)),
                multiple: m.bool("ManagerMultiple", s.bool("ManagerMultiple", true)),
                delay_requests_ticks: m.int0("ManagerDelayRequestsTicks", 0, 0, 20_000),
                confirm_email_to_mask: m.int0("ManagerConfirmEmailToMask", 0, 0, 15) as u8
                    & !(1 << index),
                confirm_email_enabled: m.bool("ManagerConfirmEmailEnabled", false),
                auth_enabled: m.bool("ManagerAuthEnabled", true),
            });
        }
        let mut cfg = Self {
            path: cwd.join(path),
            present_address,
            present_port,
            owner_email,
            owner_password: s.text("ServerOwnerPassword"),
            proven_roles: s.str("RolesNeedConfirmation").and_then(|v| parse_bool(&v)),
            server_version,
            last_client_version: s.int("LastClientVersion", 2_014_004, 1, 9_999_999),
            listen,
            backup_address,
            backup_port,
            charset: charset(&s, "ServerCharsetName")?,
            default_country: s.text("DefaultCountry"),
            default_network: s.text("DefaultNetworkName"),
            disable_dupl: s.bool("DisableDUPL", false),
            handshake_timeout: s.int("ClientHandshakeTimeout", 2, 1, 20),
            activity_timeout: s.int("ClientActivityTimeout", 8, 3, 30),
            room,
            manager_secondary_auth_time: s.int0("ManagerSecondaryAuthTime", 40, 0, 300),
            manager_secondary_auth_once: s.bool("ManagerSecondaryAuthOnce", true),
            explicit_tx_reject: s.bool("ExplicitTxReject", false),
            connect_script: s.str("ConnectScript"),
            max_wait_connections: s.int("MaxWaitConnections", 5, 2, 1000) as i32,
            max_total_connections: s.int("MaxTotalConnections", 1000, 1, 1_000_000) as usize,
            max_per_address: match s.raw_int("MaxConnectionsPerAddress") {
                Some(v) if v < 0 => None,
                v => Some(v.unwrap_or(8).min(100_000) as usize),
            },
            max_per_address_rate: s.int("MaxConnectionsPerAddressPerMeasureTime", 150, 1, 600) as usize,
            address_measure_time: match s.raw_int("MaxConnectionsPerAddressMeasureTime") {
                Some(v) if v <= 4 => 60,
                v => v.unwrap_or(30).min(60),
            },
            log_exec: y.bool("LogExec", true),
            log_reopen: y.bool("LogReopenLog", true),
            log_data: y.bool("LogData", true),
            reopen_signal: match y.text("ReopenLogSignal").to_ascii_uppercase().as_str() {
                "SIGUSR2" | "USR2" | "U2" | "1" => signal::USR2,
                _ => signal::USR1,
            },
            networks_file: cwd.join(y.str("NetworksFileName").unwrap_or_else(|| "networks.cfg".into())),
            admins_file: file("AdminsFileName", "admins.dat"),
            mutes_file: file("MutesFileName", "mutes.dat"),
            blocks_file: file("BlocksFileName", "blocks.dat"),
            modes_file: file("ModesFileName", "modes.dat"),
            rights_file: file("RightsFileName", "rights.dat"),
            notices_file: file("NoticesFileName", "notices.dat"),
            owner_file: file("OwnerFileName", "owner.dat"),
            intflags_file: cwd.join(y.str("IntFlagsFileName").unwrap_or_else(|| "intflags.cfg".into())),
            data_dir: data_dir.clone(),
            system_charset: charset(&y, "SystemCharsetName")?,
            pid_file: if cfg!(windows) { cwd.clone() } else { "/var/run".into() }
                .join(y.str("PidFile").unwrap_or_else(|| "frnserver.pid".into())),
            log_file: cwd.join(y.str("LogFile").unwrap_or_else(|| "frnserver.log".into())),
            data_change_script: y.str("DataChangeScript"),
            list_delimiter: y.str("ListDelimiter").and_then(|v| parse_char(&v)).unwrap_or(';'),
            reread_compare_attr: y.bool("RereadCompareAttr", true),
            command_enabled: c.bool("CommandEnabled", false),
            command_ip: c.str("CommandIPVersion").and_then(|v| IpVersion::parse(&v)).unwrap_or(IpVersion::V4),
            command_port: c.str("CommandPort").and_then(|v| parse_port(&v)).unwrap_or(10023),
            command_log_level: c.raw_int("CommandLogLevel").unwrap_or(0).max(0),
            managers,
            web: frn_web::WebConfig::from_ini(ini, cwd.join(path), data_dir.join("web-password.txt"), 8024)?,
            warnings,
        };
        if cfg.managers.is_empty() && cfg.room.manager_mode != ManagerMode::Standalone {
            cfg.warnings.push(
                "WARNING: No active managers for server, switching to mode: STANDALONE".into(),
            );
            cfg.room.manager_mode = ManagerMode::Standalone;
        }
        // Nobody may come in before the owner is known.
        if setup {
            cfg.listen.clear();
            cfg.managers.clear();
        }
        Ok(cfg)
    }

    /// `reload` uses the other one of the two signals.
    pub fn reload_signal(&self) -> i32 {
        if self.reopen_signal == signal::USR1 { signal::USR2 } else { signal::USR1 }
    }

    pub fn charset_name(&self) -> &str {
        self.charset.as_ref().map_or("BIN", |c| c.name())
    }
}

#[cfg(windows)]
fn has_ipv6() -> bool {
    std::net::UdpSocket::bind((std::net::Ipv6Addr::LOCALHOST, 0)).is_ok()
}
#[cfg(not(windows))]
fn has_ipv6() -> bool {
    Path::new("/proc/net/if_inet6").exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cfg(t: &str) -> Result<Config, String> {
        Config::from_ini(&Ini::parse(t), Path::new("server.ini"))
    }
    #[test]
    fn shipped_defaults() {
        let c = cfg("[Server]\nPresentServerPort=10024\nServerOwnerEMail=o@b.it\nListenServerPorts=10024 10026/4 bad\nClientSessionMaxTime=1y\nMaxSpeechTime=1\n").unwrap();
        assert_eq!(c.listen.len(), 2);
        assert_eq!(c.listen[1], (10026, IpVersion::V4));
        assert_eq!(c.room.session_max_time, 31_556_736);
        assert_eq!(c.room.max_speech_time, 10);
        assert_eq!((c.handshake_timeout, c.activity_timeout, c.command_port), (2, 8, 10023));
        assert!(!c.command_enabled && c.managers.is_empty());
        assert_eq!(c.pid_file.file_name().unwrap(), "frnserver.pid");
    }
    #[test]
    fn closed_during_setup() {
        let mut ini = Ini::parse(&starter(Path::new("/x/server.ini")).unwrap());
        assert!(Config::from_ini(&ini, Path::new("/x/server.ini")).is_err());
        ini.set("Web", "WebSetup", "Yes").unwrap();
        ini.set("Manager", "ManagerEnabled", "Yes").unwrap();
        ini.set("Manager", "ManagerAuthPassword", "x").unwrap();
        let c = Config::from_ini(&ini, Path::new("/x/server.ini")).unwrap();
        assert!(c.web.setup && c.listen.is_empty() && c.managers.is_empty());
        assert!(c.pid_file.ends_with("x/frnserver.pid") && c.networks_file.ends_with("x/networks.cfg"));
        setup::finish(&mut ini);
        ini.set("Server", "ServerOwnerEMail", "a@b.it").unwrap();
        let c = Config::from_ini(&ini, Path::new("/x/server.ini")).unwrap();
        assert_eq!((c.listen.len(), c.managers.len()), (1, 1));
    }
    #[test]
    fn errors_like_original() {
        assert_eq!(
            cfg("[Server]\nPresentServerPort=x\n").unwrap_err(),
            "Invalid server port in the [Server].PresentServerPort parameter: x"
        );
        assert!(cfg("[Server]\nPresentServerPort=1\n").unwrap_err().starts_with("Empty server owner"));
        assert!(cfg("[Server]\nPresentServerPort=1\nServerOwnerEMail=a@b.c\nServerCharsetName=FOO\n")
            .unwrap_err()
            .ends_with("Invalid or unknown charset name: FOO"));
    }
    #[test]
    fn incomplete_manager_falls_back_to_standalone() {
        let c = cfg("[Server]\nPresentServerPort=1\nServerOwnerEMail=a@b.c\nManagerMode=F\n[Manager]\nManagerEnabled=yes\n").unwrap();
        assert!(c.managers.is_empty());
        assert_eq!(c.room.manager_mode, ManagerMode::Standalone);
        assert_eq!(c.warnings.len(), 3);
    }
}
