//! `frnconsole.cfg.unix`.
use frn_common::{charset::Charset, ini::Ini, process::signal, value::*};
use frn_web::setup;
use std::path::{Path, PathBuf};

pub const DEFAULT_NAME: &str = if cfg!(windows) { "frnconsole.cfg" } else { "frnconsole.cfg.unix" };

#[derive(Debug, Clone, PartialEq)]
pub struct Auth {
    /// "Callsign, Operator"
    pub callsign: String,
    pub email: String,
    pub password: String,
    pub dynamic_password: String,
    pub country: String,
    /// "City - CityPart"
    pub city: String,
    pub band: String,
    pub description: String,
    pub client_type: u8,
    pub charset: Charset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyType {
    None,
    Http,
    Socks4,
    Socks5,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Proxy {
    pub kind: ProxyType,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub connect_timeout: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Internet {
    pub proxy: Option<Proxy>,
    pub connect_timeout: u64,
    pub activity_timeout: u64,
    pub prefer_ipv4: bool,
    pub only_preferred: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub address: String,
    pub port: u16,
    pub network: String,
    pub use_proxy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupMode {
    Yes,
    None,
    Forced,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    pub main: Target,
    pub forced: Option<Target>,
    pub backup_use_proxy: bool,
    pub connect_on_start: bool,
    pub reconnect_count: i64,
    pub reconnect_interval: u64,
    pub backup_mode: BackupMode,
    pub check_interval: u64,
    pub version: i64,
    pub status: u8,
    pub list_diff: bool,
    pub speaker_info: bool,
    pub send_version: bool,
    pub messages_from_server: bool,
    pub short_frames: bool,
    pub session_max_time: i64,
    pub tx_start_gap: u64,
    pub rx_align: Option<u64>,
    pub rxtx_script: Option<PathBuf>,
    pub bad_password_script: Option<PathBuf>,
    pub zadrot: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynMode {
    No,
    Soft,
    Yes,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Manager {
    pub address: String,
    pub port: u16,
    pub mode: DynMode,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub auto_response: String,
    pub hook_script: Option<PathBuf>,
    pub loop_protection: bool,
    pub loop_protection_time: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub enabled: bool,
    pub port: u16,
    pub listen: IpVersion,
    pub prefer_ipv4: bool,
    pub timeout: u64,
    pub log: bool,
    pub amplitude_enabled: bool,
    pub amplitude_port: u16,
    pub amplitude_listen: IpVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogList {
    None,
    Number,
    Full,
    Id,
}

#[derive(Debug, Clone, PartialEq)]
pub struct System {
    pub charset: Option<Charset>,
    pub write_dir: PathBuf,
    pub log_file: PathBuf,
    pub pid_file: PathBuf,
    pub backup_file: PathBuf,
    pub dynpass_file: PathBuf,
    pub reopen_signal: i32,
    pub log_list: LogList,
    pub delimiter: char,
    pub rx_delimiter: char,
    pub convert_files: bool,
    pub log: LogSwitches,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogSwitches {
    pub timing: bool,
    pub ptt: bool,
    pub channel_commands: bool,
    pub control_sound: bool,
    pub external_sound: bool,
    pub carrier: bool,
    pub rx: bool,
    /// All fields of a person, not only callsign and city.
    pub rx_long: bool,
    pub tx: bool,
    pub backup_mode: bool,
    pub check_server: bool,
    pub recorder: bool,
    pub dtmf_tones: bool,
    pub dtmf_commands: bool,
    pub audio_errors: bool,
    pub exec: bool,
    pub reopen: bool,
    pub listener: bool,
    pub reconnect_pause: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Radio {
    pub ptt: String,
    pub cos: String,
    pub light: String,
    pub statics: String,
    pub connect: String,
    pub ptt_enabled: bool,
    pub cos_enabled: bool,
    pub retry_on_reject: Option<u64>,
    pub ctcss_wake: u64,
    pub catch_time: u64,
    pub lost_time: u64,
    pub init_protect: u64,
    pub courtesy_delay: u64,
    /// Seconds after which the transmitter is switched off in any case.
    pub ptt_max: u64,
    pub settling: u64,
    pub dtmf_commands: String,
    pub dtmf_timeout: u64,
    pub dtmf_reconnect: u64,
    pub rx_carrier_detection: bool,
    pub no_sound_ids: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Agc {
    pub enabled: bool,
    pub level: i64,
    pub max_gain: i64,
    pub mode: i64,
    pub time_const: i64,
    pub threshold: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hpf {
    pub enabled: bool,
    pub order: usize,
    pub freq: f64,
    pub gain: f64,
}

/// One direction of the sound card.
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    pub device: String,
    pub rate: u32,
    pub quality: u8,
    /// Device block length in units of 40 ms.
    pub factor: usize,
    pub gain: f32,
    pub agc: Agc,
    pub hpf: Hpf,
    pub latency_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Audio {
    pub input: Stream,
    pub output: Stream,
    pub max_time: u64,
    pub precaptured: u64,
    pub after_approval: bool,
    pub dtmf_enabled: bool,
    pub dtmf_silence: f32,
    pub dtmf_quality: f32,
    pub dtmf_factor: u32,
    pub buffer_limit: u64,
    pub out_delay: i64,
    pub dead_script: Option<PathBuf>,
    pub dead_timeout: u64,
    pub dead_interval: u64,
    pub not_found_script: Option<PathBuf>,
    pub not_found_guard: u64,
    pub gsm_pass: bool,
}

/// Order of the `Sound<X>` / `Enable<X>` parameter pairs.
pub const SOUNDS: [(&str, bool); 11] = [
    ("Courtesy", true),
    ("CourtesyEmptyNet", false),
    ("Roger", true),
    ("NoConnection", true),
    ("Reject", true),
    ("Error", true),
    ("Connect", false),
    ("Disconnect", false),
    ("RadioBOT", false),
    ("ServerBOT", false),
    ("ServerEOT", false),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Sounds {
    pub dir: PathBuf,
    /// File (empty: built-in) and whether enabled, in the order of `SOUNDS`.
    pub list: [(String, bool); 11],
    pub connect_cfg: Option<PathBuf>,
    pub connect_supremacy: bool,
    pub connect_ext: Option<Ext>,
    pub roger_cfg: Option<PathBuf>,
    pub gain: f32,
}

/// A script that produces a list of files to play.
#[derive(Debug, Clone, PartialEq)]
pub struct Ext {
    pub script: PathBuf,
    pub dir: PathBuf,
    pub temp_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hours {
    pub enabled: bool,
    pub dir: PathBuf,
    pub correction: i64,
    pub interval: i64,
    pub guard: i64,
    pub debug: bool,
    pub range: Option<(u32, u32)>,
    pub ext: Option<Ext>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Informer {
    pub enabled: bool,
    pub dir: PathBuf,
    pub interval: u64,
    pub random: bool,
    pub silence: Option<u64>,
    pub silence_time: u64,
    pub range: Option<(u32, u32)>,
    pub ext: Option<Ext>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recorder {
    pub enabled: bool,
    pub dir: PathBuf,
    pub from_server: bool,
    pub from_radio: bool,
    pub long_names: bool,
    pub subdir: &'static str,
    pub script: Option<PathBuf>,
    pub max_time: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub path: PathBuf,
    pub auth: Auth,
    pub internet: Internet,
    pub server: Server,
    pub manager: Manager,
    pub message: Message,
    pub command: Command,
    pub system: System,
    pub radio: Radio,
    pub audio: Audio,
    pub sounds: Sounds,
    pub hours: Hours,
    pub informer: Informer,
    pub recorder: Recorder,
    pub web: frn_web::WebConfig,
}

/// Case-insensitive prefix match against a list of names, or their index.
/// The value of the first name that starts with `v`, which must have at least
/// the given length. The original accepts abbreviations the same way.
fn pick<T: Copy>(v: &str, names: &[(&str, usize, T)]) -> Option<T> {
    let up = v.trim().to_ascii_uppercase();
    names.iter().find(|(n, min, _)| up.len() >= *min && n.starts_with(&up)).map(|n| n.2)
}

fn choice(v: &str, names: &[&str]) -> Option<usize> {
    let up = v.trim().to_ascii_uppercase();
    if up.is_empty() {
        return None;
    }
    names.iter().position(|n| n.starts_with(&up)).or_else(|| up.parse().ok().filter(|n| *n < names.len()))
}

/// `HHMM-HHMM` as minutes since midnight; colons and blanks are ignored.
pub fn time_range(s: &str) -> Option<(u32, u32)> {
    let t: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '-').collect();
    let (a, b) = t.split_once('-')?;
    let min = |t: &str| {
        let n: u32 = t.parse().ok()?;
        (t.len() == 4 && n / 100 < 25 && n % 100 < 60).then_some(n / 100 * 60 + n % 100)
    };
    Some((min(a)?, min(b)?))
}

pub fn in_range(range: Option<(u32, u32)>, minute: u32) -> bool {
    match range {
        None => true,
        Some((a, b)) if a <= b => (a..=b).contains(&minute),
        Some((a, b)) => minute >= a || minute <= b,
    }
}

fn join(sep: &str, a: &str, b: &str) -> String {
    [a, b].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(sep)
}

/// Removes `.` components.
fn tidy(p: &Path) -> PathBuf {
    p.components().collect()
}

/// Reads the values of one section.
struct R<'a> {
    ini: &'a Ini,
    sec: &'static str,
    base: &'a Path,
}

impl R<'_> {
    fn get(&self, k: &str) -> Option<&str> {
        self.ini.get(self.sec, k)
    }
    fn text(&self, k: &str) -> String {
        self.get(k).unwrap_or_default().to_owned()
    }
    fn bool(&self, k: &str, d: bool) -> bool {
        self.get(k).and_then(parse_bool).unwrap_or(d)
    }
    fn raw(&self, k: &str) -> Option<i64> {
        self.get(k)?.parse().ok()
    }
    fn int(&self, k: &str, d: i64, min: i64, max: i64) -> i64 {
        self.raw(k).unwrap_or(d).clamp(min, max)
    }
    /// Negative and zero values select the default.
    fn pos(&self, k: &str, d: i64, min: i64, max: i64) -> u64 {
        self.raw(k).filter(|v| *v > 0).unwrap_or(d).clamp(min, max) as u64
    }
    fn secs(&self, k: &str, d: i64, min: i64, max: i64) -> u64 {
        self.get(k).and_then(parse_time).filter(|v| *v > 0).unwrap_or(d).clamp(min, max) as u64
    }
    fn float(&self, k: &str, min: f32) -> f32 {
        let v = self.get(k).and_then(|v| v.replace(',', ".").parse::<f32>().ok());
        v.filter(|v| *v > 0.0 && v.is_finite()).unwrap_or(1.0).clamp(min, 100.0)
    }
    fn path(&self, k: &str) -> Option<PathBuf> {
        self.get(k).map(|v| tidy(&self.base.join(v.replace('\\', "/"))))
    }
    fn dir(&self, k: &str, d: &str) -> PathBuf {
        self.path(k).unwrap_or_else(|| tidy(&self.base.join(d)))
    }
    fn ext(&self, prefix: &str, dir: &Path, write_dir: &Path) -> Option<Ext> {
        let k = |s: &str| format!("{prefix}{s}");
        if !self.bool(&k("ExtEnabled"), false) {
            return None;
        }
        Some(Ext {
            script: self.path(&k("ExtScript"))?,
            dir: self.path(&k("ExtDir")).unwrap_or_else(|| dir.to_owned()),
            temp_dir: self.path(&k("ExtTempDir")).unwrap_or_else(|| write_dir.to_owned()),
        })
    }
}

/// Entries without which a configuration cannot be read, and stand-ins for
/// them while they do not matter yet.
const NEEDED: [(&str, &str, &str); 11] = [
    ("Auth", "CharsetName", "UTF-8"),
    ("Auth", "Callsign", STAND_IN),
    ("Auth", "City", STAND_IN),
    ("Auth", "Country", STAND_IN),
    ("Auth", "EMailAddress", STAND_IN),
    ("Auth", "Password", STAND_IN),
    ("Auth", "BandChannel", STAND_IN),
    ("Server", "ServerAddress", STAND_IN),
    ("Server", "ServerPort", "1"),
    ("Server", "BackupServerMode", "None"),
    ("Internet", "ProxyType", "None"),
];
const STAND_IN: &str = "-";

/// A new configuration for the setup, which asks for everything else.
pub fn starter(path: &Path, input: &str, output: &str) -> Result<String, String> {
    let mut ini = Ini::parse(include_str!("starter.txt"));
    let dir = path.parent().unwrap_or(Path::new(".")).display().to_string();
    let file = |n: &str| path.with_file_name(n).display().to_string();
    for (section, key, value) in [
        ("Audio", "InDevice", input),
        ("Audio", "OutDevice", output),
        ("System", "WriteDir", &dir),
        ("System", "LogFile", &file("frnclient.log")),
        ("System", "PidFile", &file("frnclient.pid")),
    ] {
        ini.set(section, key, value)?;
    }
    // Such a radio needs no wires, so nothing is left to choose.
    if crate::usrp::target(input).is_some() && input == output {
        ini.set("Radio", "PTT", &format!("{input}:PTT:N"))?;
        ini.set("Radio", "COS", &format!("{input}:COS:N"))?;
    }
    Ok(ini.to_text())
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let ini = Ini::load(path).map_err(|e| e.to_string())?;
        Self::from_ini(&ini, path)
    }

    /// Reads only what matters to sound and wires; the rest may be missing.
    pub fn load_devices(path: &Path) -> Result<Self, String> {
        let mut ini = Ini::load(path).map_err(|e| e.to_string())?;
        for (section, key, value) in NEEDED {
            ini.set(section, key, value)?;
        }
        Self::from_ini(&ini, path)
    }

    pub fn from_ini(ini: &Ini, path: &Path) -> Result<Self, String> {
        let mut filled = ini.clone();
        if setup::pending(ini) {
            setup::fill(&mut filled, &NEEDED)?;
        }
        let ini = &filled;
        let cwd = std::env::current_dir().unwrap_or_else(|_| "/".into());
        let path = cwd.join(path);
        let base = path.parent().unwrap_or(&cwd).to_owned();
        let section = |sec| R { ini, sec, base: &base };
        let system = section("System");
        let write_dir = system.get("WriteDir").map_or_else(|| cwd.clone(), |d| tidy(&base.join(d)));
        // The parts that can fail come first; their order decides which of
        // several mistakes is reported.
        Ok(Self {
            auth: Auth::read(&section("Auth"))?,
            internet: Internet::read(&section("Internet"))?,
            server: Server::read(&section("Server"))?,
            command: Command::read(&section("Command"), &system)?,
            web: frn_web::WebConfig::from_ini(ini, path.clone(), write_dir.join("web-password.txt"), 8022)?,
            manager: Manager::read(&section("Manager")),
            message: Message::read(&section("Message")),
            radio: Radio::read(&section("Radio")),
            audio: Audio::read(&section("Audio")),
            sounds: Sounds::read(&section("Sounds"), &write_dir),
            hours: Hours::read(&section("Hours"), &write_dir),
            informer: Informer::read(&section("Informer"), &write_dir),
            recorder: Recorder::read(&section("Recorder")),
            system: System::read(&system, &cwd, write_dir)?,
            path,
        })
    }

    /// Who and where the station is has been entered.
    pub fn has_station(&self) -> bool {
        let a = &self.auth;
        is_valid_email(&a.email) && ![&a.callsign, &a.city, &a.country, &a.band].iter().any(|v| *v == STAND_IN)
    }

    /// Relative names in the configuration start here.
    pub fn base_dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("/"))
    }
}

impl Auth {
    fn read(r: &R) -> Result<Self, String> {
        let cs = r.text("CharsetName");
        if cs.is_empty() {
            return Err("FRN ANSI charset is not set: parameter [Auth].CharsetName is empty".into());
        }
        let charset = Charset::new(&cs).ok_or(format!("Invalid or unknown charset name: {cs}"))?;
        let need = |k: &str, what: &str| {
            r.get(k)
                .map(str::to_owned)
                .ok_or(format!("Config: Effective [Auth].{k}: {what} is empty or wrong: \"\""))
        };
        let types = [("CROSSLINK", 1, 0), ("CL", 1, 0), ("PCONLY", 1, 2), ("GATEWAY", 1, 1), ("GW", 1, 1)];
        let client_type = pick(&r.text("ClientType"), &types).unwrap_or(1);
        let auth = Auth {
            callsign: join(", ", &r.text("Callsign"), &r.text("OperatorName")),
            city: join(" - ", &r.text("City"), &r.text("CityPart")),
            country: need("Country", "Country")?,
            email: need("EMailAddress", "E-mail address")?,
            password: need("Password", "static password")?,
            band: match client_type {
                0 => "Crosslink".into(),
                2 => "PC Only".into(),
                _ => need("BandChannel", "Band & Channel")?,
            },
            dynamic_password: r.text("DynamicPassword"),
            description: r.text("Description"),
            client_type,
            charset,
        };
        if auth.callsign.is_empty() {
            return Err("Config: Effective [Auth].Callsign & [Auth].OperatorName: Callsign and operator name are empty or wrong: \"\"".into());
        }
        if auth.city.is_empty() {
            return Err("Config: Effective [Auth].City & [Auth].CityPart: City and city part are empty or wrong: \"\"".into());
        }
        let fields = [&auth.callsign, &auth.city, &auth.country, &auth.email, &auth.password, &auth.band, &auth.description];
        if fields.iter().any(|v| v.contains("</") || v.chars().any(char::is_control)) {
            return Err("Config: section [Auth] contains characters the FRN protocol cannot carry".into());
        }
        Ok(auth)
    }
}

impl Internet {
    fn read(r: &R) -> Result<Self, String> {
        let kinds = [
            ("NONE", 1, None),
            ("SYSTEM", 2, Some(ProxyType::None)),
            ("HTTP", 1, Some(ProxyType::Http)),
            ("SOCKS4", 6, Some(ProxyType::Socks4)),
            ("S4", 2, Some(ProxyType::Socks4)),
            ("SOCKS5", 6, Some(ProxyType::Socks5)),
            ("S5", 2, Some(ProxyType::Socks5)),
        ];
        let proxy = pick(&r.text("ProxyType"), &kinds).flatten();
        let connect_timeout = r.pos("ProxyConnectTimeout", 5, 1, 20);
        let proxy = match proxy {
            None => None,
            Some(ProxyType::None) => system_proxy(connect_timeout),
            Some(kind) => Some(Proxy {
                kind,
                address: r.get("ProxyAddress").ok_or("Config: [Internet]: Proxy server address is not defined")?.into(),
                port: r
                    .get("ProxyPort")
                    .and_then(parse_port)
                    .ok_or("Config: [Internet]: Proxy server port is not defined")?,
                username: r.text("ProxyUsername"),
                password: r.text("ProxyPassword"),
                connect_timeout,
            }),
        };
        Ok(Internet {
            proxy,
            connect_timeout: r.pos("ConnectTimeout", 10, 1, 30),
            activity_timeout: r.pos("ActivityTimeout", 8, 3, 30),
            prefer_ipv4: r.bool("PreferIPv4", true),
            only_preferred: r.bool("OnlyPrefered", false),
        })
    }
}

impl Server {
    fn read(r: &R) -> Result<Self, String> {
        let main = Target {
            address: r
                .get("ServerAddress")
                .ok_or("Config: [Server].ServerAddress: FRN server address is not defined")?
                .into(),
            port: r
                .get("ServerPort")
                .and_then(parse_port)
                .ok_or("Config: [Server].ServerPort: FRN server port is not defined")?,
            network: r.text("Network"),
            use_proxy: r.bool("MainServerUseProxy", true),
        };
        let modes = [("YES", 1, BackupMode::Yes), ("NONE", 1, BackupMode::None), ("FORCED", 1, BackupMode::Forced)];
        let backup_mode = pick(&r.text("BackupServerMode"), &modes).unwrap_or(BackupMode::Yes);
        let port = r.get("ForcedBackupServerPort").and_then(parse_port);
        if matches!(backup_mode, BackupMode::Forced) {
            let e = |k: &str, what: &str| Err(format!("Config: [Server].ForcedBackupServer{k}: Forced backup server {what} is not defined"));
            if r.get("ForcedBackupServerAddress").is_none() {
                return e("Address", "address");
            }
            if port.is_none() {
                return e("Port", "port");
            }
        }
        let forced = r.get("ForcedBackupServerAddress").map(|address| Target {
            address: address.into(),
            port: port.unwrap_or(main.port),
            network: r.get("ForcedBackupServerNetwork").unwrap_or(&main.network).into(),
            use_proxy: r.bool("ForcedBackupServerUseProxy", true),
        });
        // DIFFERENCE is what the web page of 0.1.0 wrote.
        let list = r.text("ProtoListFormat").to_ascii_uppercase();
        Ok(Server {
            forced,
            backup_use_proxy: r.bool("BackupServerUseProxy", true),
            connect_on_start: r.bool("ConnectOnStart", true),
            reconnect_count: r.int("ServerReconnectCount", 3, 2, 10),
            reconnect_interval: r.int("ServerReconnectInterval", 5000, 3000, 300_000) as u64,
            backup_mode,
            check_interval: r.pos("CheckServerInterval", 10, 1, 86_400),
            version: r.raw("PretendAsVersion").unwrap_or(2_014_004),
            status: match r.text("VisibleStatus").to_ascii_uppercase().as_str() {
                "NOTAVAILABLE" | "NA" | "1" => 1,
                "ABSENT" | "AB" | "AS" | "2" => 2,
                _ => 0,
            },
            list_diff: list == "3" || pick(&list, &[("NONE", 1, false), ("DIFFERENCIAL", 1, true), ("DIFFERENCE", 1, true)]) == Some(true),
            speaker_info: r.bool("ProtoSpeakerInfo", false),
            send_version: r.bool("ProtoClientVersion", true),
            messages_from_server: r.bool("ProtoMessagesFromServer", false),
            short_frames: r.bool("ProtoShortFrames", false),
            session_max_time: r.get("SessionMaxTime").and_then(parse_time).unwrap_or(0).max(0),
            tx_start_gap: r.int("TxStartGap", 0, 0, 2000) as u64,
            rx_align: r
                .bool("RxAlignEnabled", false)
                .then(|| r.int("RxAlignTime", 600, 400, 1000) as u64),
            rxtx_script: r.path("RxTxHookScript"),
            bad_password_script: r.path("InvalidStaticPasswordScript"),
            zadrot: r.bool("Zadrot", false),
            main,
        })
    }
}

impl Manager {
    fn read(r: &R) -> Self {
        Manager {
            address: r.get("ManagerAddress").unwrap_or("sysman.lpd-net.ru").into(),
            port: r.get("ManagerPort").and_then(parse_port).unwrap_or(10025),
            mode: pick(&r.text("DynamicPasswordMode"), &[("YES", 1, DynMode::Yes), ("NO", 1, DynMode::No), ("SOFT", 1, DynMode::Soft)])
                .unwrap_or(DynMode::Yes),
        }
    }
}

impl Message {
    fn read(r: &R) -> Self {
        Message {
            auto_response: r.text("PrivateAutoResponse"),
            hook_script: r.path("MessageHookScript"),
            loop_protection: r.bool("LoopProtection", true),
            loop_protection_time: r.secs("LoopProtectionTime", 60, 10, 86_400),
        }
    }
}

impl Command {
    fn read(r: &R, system: &R) -> Result<Self, String> {
        let ip = |k: &str, d| r.get(k).and_then(|v| if v == "64" { Some(IpVersion::Both) } else { IpVersion::parse(v) }).unwrap_or(d);
        let listen = ip("CommandListenIPVersion", ip("CommandIPVersion", IpVersion::Both));
        let command = Command {
            enabled: r.bool("CommandEnabled", false),
            port: r.get("CommandPort").and_then(parse_port).unwrap_or(10022),
            listen,
            prefer_ipv4: r.bool("CommandConnectPreferIPv4", r.bool("CommandPreferIPv4", true)),
            timeout: r.pos("CommandTimeout1", 1, 1, 5),
            log: system.bool("LogChannelCommands", false) || r.raw("CommandLogLevel").unwrap_or(0) > 0,
            amplitude_enabled: r.bool("AmplitudeEnabled", false),
            amplitude_port: r.get("AmplitudePort").and_then(parse_port).unwrap_or(10020),
            amplitude_listen: ip("AmplitudeListenIPVersion", listen),
        };
        if command.enabled && command.amplitude_enabled && command.port == command.amplitude_port {
            return Err("Command port and amplitude port are equal in section [Command]".into());
        }
        Ok(command)
    }
}

impl System {
    /// `reload` uses the other one of the two signals.
    pub fn reload_signal(&self) -> i32 {
        if self.reopen_signal == signal::USR1 { signal::USR2 } else { signal::USR1 }
    }

    fn read(r: &R, cwd: &Path, write_dir: PathBuf) -> Result<Self, String> {
        let log = |k: &str, d: bool| r.bool(k, d);
        let charset = match r.get("CharsetName") {
            Some(n) => {
                Some(Charset::new(n).ok_or(format!("parameter [System].CharsetName: Invalid or unknown charset name: {n}"))?)
            }
            None => None,
        };
        Ok(System {
            charset,
            log_file: tidy(&cwd.join(r.get("LogFile").unwrap_or("frnclient.log"))),
            pid_file: {
                let p = r.get("PidFile").unwrap_or("frnclient.pid");
                let folder = p.contains(std::path::is_separator) || cfg!(windows);
                if folder { tidy(&cwd.join(p)) } else { Path::new("/var/run").join(p) }
            },
            backup_file: write_dir.join(r.get("BackupServersFileName").unwrap_or("backupserver1.dat")),
            dynpass_file: write_dir.join(r.get("DynamicPasswordFileName").unwrap_or("dynpass1.dat")),
            reopen_signal: match r.text("ReopenLogSignal").to_ascii_uppercase().as_str() {
                "SIGUSR2" | "USR2" | "U2" | "1" => signal::USR2,
                _ => signal::USR1,
            },
            log_list: match r.text("LogClientList").as_str() {
                "0" => LogList::None,
                "2" => LogList::Full,
                "3" => LogList::Id,
                v => {
                    let names = [
                        ("NONE", 2, LogList::None),
                        ("OFF", 2, LogList::None),
                        ("FULL", 1, LogList::Full),
                        ("ID", 1, LogList::Id),
                    ];
                    pick(v, &names).unwrap_or(LogList::Number)
                }
            },
            delimiter: r.get("LogClientListDelimiter").and_then(parse_char).unwrap_or(';'),
            rx_delimiter: r.get("LogRxDelimiter").and_then(parse_char).unwrap_or(';'),
            convert_files: log("AudioFilesConvert", true),
            log: LogSwitches {
                timing: log("LogTiming", false),
                ptt: log("LogPtt", false),
                channel_commands: log("LogChannelCommands", false),
                control_sound: log("LogControlSound", true),
                external_sound: log("LogExternalSound", true),
                carrier: log("LogCarrier", true),
                rx: log("LogRx", true),
                rx_long: log("LogRxLong", true),
                tx: log("LogTx", true),
                backup_mode: log("LogBackupServerMode", true),
                check_server: log("LogCheckServer", true),
                recorder: log("LogRecorder", true),
                dtmf_tones: log("LogDtmfTones", true),
                dtmf_commands: log("LogDtmfCommands", true),
                audio_errors: log("LogAudioErrors", true),
                exec: log("LogExec", true),
                reopen: log("LogReopenLog", true),
                listener: log("LogListener", true),
                reconnect_pause: log("LogReconnectPause", true),
            },
            write_dir,
        })
    }
}

impl Radio {
    fn read(r: &R) -> Self {
        Radio {
            ptt: r.text("PTT"),
            cos: r.text("COS"),
            light: r.text("LIGHT"),
            statics: r.text("STATIC"),
            connect: r.text("CONNECT"),
            ptt_enabled: r.bool("PttEnabled", true),
            cos_enabled: r.bool("CosEnabled", true),
            retry_on_reject: r
                .bool("ResetCosDetectorOnTxReject", false)
                .then(|| r.pos("ResetCosDetectorOnTxRejectDelay", 500, 100, 60_000)),
            ctcss_wake: r.int("CTCSSWakeTime", 0, 0, 1000) as u64,
            catch_time: r.int("CarrierCatchTime", 0, 0, 60_000) as u64,
            lost_time: r.int("CarrierLostTime", 0, 0, 60_000) as u64,
            init_protect: r.int("InitCarrierProtectTime", 0, 0, 60_000) as u64,
            courtesy_delay: r.int("CourtesyDelay", 0, 0, 2000) as u64,
            ptt_max: {
                let radio = crate::usrp::target(&r.text("PTT")).is_some();
                (r.int("PttMaxTime", 600, 10, 3600) as u64).min(if radio { crate::usrp::MAX_TIME } else { u64::MAX })
            },
            settling: r.int("SquelchSettlingTime", 1, 1, 10_000) as u64,
            dtmf_commands: r.text("DtmfCommands"),
            dtmf_timeout: r.pos("DtmfTimeout", 15, 1, 60),
            dtmf_reconnect: r.int("DtmfCommandReconnectInterval", 2000, 500, 300_000) as u64,
            rx_carrier_detection: r.bool("RxCarrierDetection", false),
            no_sound_ids: r.path("IdNoSoundListFileName"),
        }
    }
}

impl Audio {
    fn read(r: &R) -> Self {
        let gsm_pass = r.bool("GsmPassMode", false);
        let stream = |d: &str| {
            let k = |s: &str| format!("{d}{s}");
            let or = |v: i64, d: i64| if v < 0 { d } else { v };
            let device = r.text(&k("Device"));
            let fixed = gsm_pass || crate::usrp::target(&device).is_some();
            Stream {
                device,
                rate: if fixed { 8000 } else { r.pos(&k("SampleRate"), 44_100, 4000, 192_000) as u32 },
                quality: choice(&r.text(&k("Quality")), &["NONE", "LOW", "MEDIUM", "HIGH", "SUPER"]).unwrap_or(4) as u8,
                factor: (r.raw(&k("Factor")).unwrap_or(2).clamp(1, 5) as u64) as usize,
                gain: if gsm_pass && d == "Out" { 1.0 } else { r.float(&k("GainK"), if d == "In" { 0.01 } else { 0.001 }) },
                agc: Agc {
                    enabled: !gsm_pass && r.bool(&k("AgcEnabled"), false),
                    level: or(r.raw(&k("AgcLevel")).unwrap_or(-1), 90).clamp(50, 95),
                    max_gain: or(r.raw(&k("AgcMaxGain")).unwrap_or(-1), 0).clamp(0, 60),
                    mode: or(r.raw(&k("AgcMode")).unwrap_or(-1), 2),
                    time_const: or(r.raw(&k("AgcTimeConst")).unwrap_or(-1), 50).clamp(5, 500),
                    threshold: r.raw(&k("AgcThreshold")).filter(|v| *v > 0).unwrap_or(72).clamp(20, 72),
                },
                hpf: Hpf {
                    enabled: !gsm_pass && r.bool(&k("HpfEnabled"), false),
                    order: r.int(&k("HpfOrder"), 40, 5, 40) as usize,
                    freq: r.int(&k("HpfFreq"), 300, 300, 500) as f64,
                    gain: f64::from(r.float(&k("HpfGainK"), 0.01)),
                },
                latency_ms: r.int(&k("DeviceLatency"), 0, -1, 2000),
            }
        };
        Audio {
            input: stream("In"),
            output: stream("Out"),
            max_time: r.int("InMaxTime", 0, 0, 3000) as u64,
            precaptured: r.int("InPreCapturedTime", 0, 0, 1000) as u64,
            after_approval: r.bool("InCaptureAfterApproval", false),
            dtmf_enabled: !gsm_pass && r.bool("InDtmfEnabled", false),
            dtmf_silence: r.int("InDtmfSilenceThreshold", 800, 0, 32_767) as f32,
            dtmf_quality: r.int("InDtmfQualityThreshold", 25, 5, 100) as f32 / 10.0,
            dtmf_factor: r.int("InDtmfFactor", 1, 1, 20) as u32,
            buffer_limit: r.pos("OutBufferLimitTime", 1200, 400, 3000),
            out_delay: r.int("OutDelayConst", 0, -1000, 1000),
            dead_script: r.path("AudioDeadScript"),
            dead_timeout: r.int("AudioDeadTimeout", 5, 2, 10) as u64,
            dead_interval: r.int("AudioDeadInterval", 25, 10, 600) as u64,
            not_found_script: r.path("AudioNotFoundScript"),
            not_found_guard: r.pos("AudioNotFoundGuardTime", 5000, 1000, 60_000),
            gsm_pass,
        }
    }
}

impl Sounds {
    fn read(r: &R, write_dir: &Path) -> Self {
        let dir = r.dir("SoundsDir", "sounds");
        Sounds {
            list: SOUNDS.map(|(k, on)| (r.text(&format!("Sound{k}")), r.bool(&format!("Enable{k}"), on))),
            connect_cfg: r
                .bool("ConnectSoundCfgEnabled", false)
                .then(|| r.dir("ConnectSoundCfgFileName", "connsounds.cfg")),
            connect_supremacy: r.bool("ConnectSoundSupremacy", true),
            connect_ext: r.ext("ConnectSound", &dir, write_dir),
            roger_cfg: r
                .bool("RogerSoundCfgEnabled", false)
                .then(|| r.dir("RogerSoundCfgFileName", "rogersounds.cfg")),
            gain: r.float("ReaderGainK", 0.01),
            dir,
        }
    }
}

impl Hours {
    fn read(r: &R, write_dir: &Path) -> Self {
        let dir = r.dir("Dir", "hours");
        Hours {
            enabled: r.bool("Enabled", false),
            correction: r.int("Correction", 0, -86_400, 86_400),
            interval: r.pos("Interval", 60, 2, 1440) as i64,
            guard: r.pos("GuardTime", 120, 60, 300) as i64,
            debug: r.bool("Debug", false),
            range: r.get("TimeRange").and_then(time_range),
            ext: r.ext("", &dir, write_dir),
            dir,
        }
    }
}

impl Informer {
    fn read(r: &R, write_dir: &Path) -> Self {
        let dir = r.dir("Dir", "informer");
        Informer {
            enabled: r.bool("Enabled", false),
            interval: r.secs("Interval", 900, 20, 7200),
            random: choice(&r.text("Mode"), &["SEQUENCE", "RANDOM"]) == Some(1),
            silence: r.bool("SilenceEnabled", false).then(|| r.secs("SilenceInterval", 300, 20, 7200)),
            silence_time: r.pos("SilenceTime", 2000, 100, 5000),
            range: r.get("TimeRange").and_then(time_range),
            ext: r.ext("", &dir, write_dir),
            dir,
        }
    }
}

impl Recorder {
    fn read(r: &R) -> Self {
        let direction = choice(&r.text("Direction"), &["BOTH", "SERVER", "RADIO"]).unwrap_or(0);
        Recorder {
            enabled: r.bool("Enabled", false),
            dir: r.dir("Dir", "recorder"),
            from_server: direction != 2,
            from_radio: direction != 1,
            long_names: choice(&r.text("FileNameFormat"), &["LONG", "SHORT"]) != Some(1),
            subdir: subdir_format(&r.text("SubdirMode")),
            script: r.path("Script"),
            max_time: r.pos("MaxRecordTime", 3600, 60, 86_400),
        }
    }
}

/// strftime pattern of the recorder's sub-directories.
fn subdir_format(s: &str) -> &'static str {
    match s.to_ascii_uppercase().replace(['-', '/'], "_").as_str() {
        "NONE" | "NO" | "N" => "",
        "YYYYMM_DD" | "YM_D" => "%Y%m/%d",
        "YYYYMMDD" | "YMD" => "%Y%m%d",
        "YYYY_MMDD" | "Y_MD" => "%Y/%m%d",
        _ => "%Y/%m/%d",
    }
}

/// `HTTP_PROXY` as `[http://][user:password@]host[:port]`.
fn system_proxy(connect_timeout: u64) -> Option<Proxy> {
    let v = std::env::var("http_proxy").or_else(|_| std::env::var("HTTP_PROXY")).ok()?;
    parse_proxy(&v, connect_timeout)
}
fn parse_proxy(v: &str, connect_timeout: u64) -> Option<Proxy> {
    let v = v.trim().strip_prefix("http://").unwrap_or(v.trim()).trim_end_matches('/');
    let (user, host) = v.rsplit_once('@').map_or(("", v), |(u, h)| (u, h));
    let (username, password) = user.split_once(':').unwrap_or((user, ""));
    let (address, port) = match host.rsplit_once(':') {
        Some((h, p)) => (h, parse_port(p)?),
        None => (host, 1080),
    };
    (!address.is_empty()).then(|| Proxy {
        kind: ProxyType::Http,
        address: address.into(),
        port,
        username: username.into(),
        password: password.into(),
        connect_timeout,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub const MINIMAL: &str = "[Auth]\nCallsign=GWCALL\nOperatorName=Andrea\nEMailAddress=a@b.it\nPassword=pass\nCountry=Italy\nCity=Rome\nCityPart=Center\nBandChannel=433500 #88.5\nCharsetName=CP1252\nDescription=FRNclient: alterfrn.ucoz.ru\n[Server]\nServerAddress=127.0.0.1\nServerPort=10024\nNetwork=Test\n";
    pub fn cfg(extra: &str) -> Result<Config, String> {
        Config::from_ini(&Ini::parse(&format!("{MINIMAL}{extra}")), Path::new("/x/t.cfg"))
    }
    #[test]
    fn defaults_and_limits() {
        let c = cfg("[Audio]\nInHpfOrder=99\nInHpfFreq=1\nInQuality=S\nOutQuality=3\nInGainK=7\n[Hours]\nTimeRange=22:00 - 06:30\n[Recorder]\nSubdirMode=y-m-d\n").unwrap();
        assert_eq!(c.auth.callsign, "GWCALL, Andrea");
        assert_eq!((c.audio.input.hpf.order, c.audio.input.hpf.freq), (40, 300.0));
        assert_eq!((c.audio.input.quality, c.audio.output.quality, c.audio.input.gain), (4, 3, 7.0));
        assert_eq!(c.hours.range, Some((1320, 390)));
        assert!(in_range(c.hours.range, 1400) && in_range(c.hours.range, 0) && !in_range(c.hours.range, 700));
        assert_eq!((c.command.port, c.server.reconnect_interval), (10022, 5000));
        assert!(!c.command.enabled && c.sounds.list[0].1 && !c.sounds.list[6].1);
    }
    #[test]
    fn required_parameters() {
        let e = |t: &str| Config::from_ini(&Ini::parse(&MINIMAL.replace(t, "")), Path::new("t")).unwrap_err();
        assert!(e("Country=Italy\n").contains("[Auth].Country: Country is empty"));
        assert!(e("ServerPort=10024\n").ends_with("FRN server port is not defined"));
        assert!(e("CharsetName=CP1252\n").starts_with("FRN ANSI charset is not set"));
        assert!(cfg("[Command]\nCommandEnabled=y\nAmplitudeEnabled=y\nCommandPort=5\nAmplitudePort=5\n").is_err());
    }
    #[test]
    fn setup_fills_the_gaps() {
        let path = Path::new("/x/t.cfg");
        let text = starter(path, "ALSA:a", "ALSA:b").unwrap();
        let mut ini = Ini::parse(&text);
        assert!(Config::from_ini(&ini, path).is_err());
        ini.set("Web", "WebSetup", "Yes").unwrap();
        let c = Config::from_ini(&ini, path).unwrap();
        assert!(c.web.setup && !c.has_station() && c.audio.output.device == "ALSA:b");
        assert!(c.system.pid_file.ends_with("x/frnclient.pid"));
        for (k, v) in [("Callsign", "AB1C"), ("City", "Rome"), ("Country", "Italy"), ("BandChannel", "x"), ("EMailAddress", "a@b.it")] {
            ini.set("Auth", k, v).unwrap();
        }
        assert!(Config::from_ini(&ini, path).unwrap().has_station());
        setup::finish(&mut ini);
        assert!(Config::from_ini(&ini, path).unwrap_err().contains("Password"));
    }
    #[test]
    fn proxy_variable() {
        let p = parse_proxy("http://u:p@w@host:3128/", 5).unwrap();
        assert_eq!((p.username.as_str(), p.password.as_str(), p.address.as_str(), p.port), ("u", "p@w", "host", 3128));
        assert_eq!(parse_proxy("h", 5).unwrap().port, 1080);
    }
}
