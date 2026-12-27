//! `frnconsole.cfg.unix`.
use frn_common::{charset::Charset, ini::Ini, value::*};
use std::path::{Path, PathBuf};

pub const DEFAULT_NAME: &str = "frnconsole.cfg.unix";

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
    pub keepalive: bool,
    pub timing: bool,
    pub ptt: bool,
    pub channel_commands: bool,
    pub control_sound: bool,
    pub external_sound: bool,
    pub carrier: bool,
    pub rx: bool,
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
        self.get(k).map(|v| tidy(&self.base.join(v)))
    }
    fn dir(&self, k: &str, d: &str) -> PathBuf {
        tidy(&self.base.join(self.get(k).unwrap_or(d)))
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

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let ini = Ini::load(path).map_err(|e| e.to_string())?;
        Self::from_ini(&ini, path)
    }

    pub fn from_ini(ini: &Ini, path: &Path) -> Result<Self, String> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| "/".into());
        let path = cwd.join(path);
        let base = path.parent().unwrap_or(&cwd).to_owned();
        let r = |sec| R { ini, sec, base: &base };
        let (a, i, s, m) = (r("Auth"), r("Internet"), r("Server"), r("Manager"));
        let (g, c, y, w) = (r("Message"), r("Command"), r("System"), r("Radio"));
        let (u, n, h, f, e) = (r("Audio"), r("Sounds"), r("Hours"), r("Informer"), r("Recorder"));

        let cs = a.text("CharsetName");
        if cs.is_empty() {
            return Err("FRN ANSI charset is not set: parameter [Auth].CharsetName is empty".into());
        }
        let charset = Charset::new(&cs).ok_or(format!("Invalid or unknown charset name: {cs}"))?;
        let need = |k: &str, what: &str| {
            a.get(k)
                .map(str::to_owned)
                .ok_or(format!("Config: Effective [Auth].{k}: {what} is empty or wrong: \"\""))
        };
        let auth = Auth {
            callsign: join(", ", &a.text("Callsign"), &a.text("OperatorName")),
            city: join(" - ", &a.text("City"), &a.text("CityPart")),
            country: need("Country", "Country")?,
            email: need("EMailAddress", "E-mail address")?,
            password: need("Password", "static password")?,
            band: need("BandChannel", "Band & Channel")?,
            dynamic_password: a.text("DynamicPassword"),
            description: a.text("Description"),
            client_type: match a.text("ClientType").to_ascii_uppercase().as_str() {
                "CROSSLINK" | "CL" => 0,
                "PCONLY" | "PC" => 2,
                _ => 1,
            },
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

        let kind = i.text("ProxyType").to_ascii_uppercase();
        let proxy = match kind.as_str() {
            "HTTP" | "H" => Some(ProxyType::Http),
            "SOCKS4" | "S4" => Some(ProxyType::Socks4),
            "SOCKS5" | "S5" => Some(ProxyType::Socks5),
            "SYSTEM" | "SYS" => Some(ProxyType::None),
            _ => None,
        };
        let connect_timeout = i.pos("ProxyConnectTimeout", 5, 1, 20);
        let proxy = match proxy {
            None => None,
            Some(ProxyType::None) => system_proxy(connect_timeout),
            Some(kind) => Some(Proxy {
                kind,
                address: i.get("ProxyAddress").ok_or("Config: [Internet]: Proxy server address is not defined")?.into(),
                port: i
                    .get("ProxyPort")
                    .and_then(parse_port)
                    .ok_or("Config: [Internet]: Proxy server port is not defined")?,
                username: i.text("ProxyUsername"),
                password: i.text("ProxyPassword"),
                connect_timeout,
            }),
        };
        let internet = Internet {
            proxy,
            connect_timeout: i.pos("ConnectTimeout", 10, 1, 30),
            activity_timeout: i.pos("ActivityTimeout", 8, 3, 30),
            prefer_ipv4: i.bool("PreferIPv4", true),
            only_preferred: i.bool("OnlyPrefered", false),
        };

        let main = Target {
            address: s
                .get("ServerAddress")
                .ok_or("Config: [Server].ServerAddress: FRN server address is not defined")?
                .into(),
            port: s
                .get("ServerPort")
                .and_then(parse_port)
                .ok_or("Config: [Server].ServerPort: FRN server port is not defined")?,
            network: s.text("Network"),
            use_proxy: s.bool("MainServerUseProxy", true),
        };
        let forced = s.get("ForcedBackupServerAddress").map(|address| Target {
            address: address.into(),
            port: s.get("ForcedBackupServerPort").and_then(parse_port).unwrap_or(main.port),
            network: s.get("ForcedBackupServerNetwork").unwrap_or(&main.network).into(),
            use_proxy: s.bool("ForcedBackupServerUseProxy", true),
        });
        let list = s.text("ProtoListFormat").to_ascii_uppercase();
        let server = Server {
            forced,
            backup_use_proxy: s.bool("BackupServerUseProxy", true),
            connect_on_start: s.bool("ConnectOnStart", true),
            reconnect_count: s.int("ServerReconnectCount", 3, 2, 10),
            reconnect_interval: s.int("ServerReconnectInterval", 5000, 3000, 300_000) as u64,
            backup_mode: match s.text("BackupServerMode").to_ascii_uppercase().as_str() {
                "NONE" | "NO" | "N" => BackupMode::None,
                "FORCED" | "F" => BackupMode::Forced,
                _ => BackupMode::Yes,
            },
            check_interval: s.pos("CheckServerInterval", 10, 1, 86_400),
            version: s.raw("PretendAsVersion").unwrap_or(2_014_004),
            status: match s.text("VisibleStatus").to_ascii_uppercase().as_str() {
                "NOTAVAILABLE" | "NA" | "1" => 1,
                "ABSENT" | "AB" | "AS" | "2" => 2,
                _ => 0,
            },
            list_diff: list.starts_with("DIFF") || list == "3",
            speaker_info: s.bool("ProtoSpeakerInfo", false),
            send_version: s.bool("ProtoClientVersion", true),
            messages_from_server: s.bool("ProtoMessagesFromServer", false),
            short_frames: s.bool("ProtoShortFrames", false),
            session_max_time: s.get("SessionMaxTime").and_then(parse_time).unwrap_or(0).max(0),
            tx_start_gap: s.int("TxStartGap", 0, 0, 2000) as u64,
            rx_align: s
                .bool("RxAlignEnabled", false)
                .then(|| s.int("RxAlignTime", 600, 400, 1000) as u64),
            rxtx_script: s.path("RxTxHookScript"),
            bad_password_script: s.path("InvalidStaticPasswordScript"),
            zadrot: s.bool("Zadrot", false),
            main,
        };
        let manager = Manager {
            address: m.get("ManagerAddress").unwrap_or("sysman.lpd-net.ru").into(),
            port: m.get("ManagerPort").and_then(parse_port).unwrap_or(10025),
            mode: match m.text("DynamicPasswordMode").to_ascii_uppercase().as_str() {
                "NO" | "N" => DynMode::No,
                "SOFT" => DynMode::Soft,
                _ => DynMode::Yes,
            },
        };
        let message = Message {
            auto_response: g.text("PrivateAutoResponse"),
            hook_script: g.path("MessageHookScript"),
            loop_protection: g.bool("LoopProtection", true),
            loop_protection_time: g.pos("LoopProtectionTime", 60, 10, 86_400),
        };
        let ip = |k: &str, d| c.get(k).and_then(|v| if v == "64" { Some(IpVersion::Both) } else { IpVersion::parse(v) }).unwrap_or(d);
        let listen = ip("CommandListenIPVersion", ip("CommandIPVersion", IpVersion::Both));
        let command = Command {
            enabled: c.bool("CommandEnabled", false),
            port: c.get("CommandPort").and_then(parse_port).unwrap_or(10022),
            listen,
            prefer_ipv4: c.bool("CommandConnectPreferIPv4", c.bool("CommandPreferIPv4", true)),
            timeout: c.pos("CommandTimeout1", 1, 1, 5),
            log: y.bool("LogChannelCommands", false) || c.raw("CommandLogLevel").unwrap_or(0) > 0,
            amplitude_enabled: c.bool("AmplitudeEnabled", false),
            amplitude_port: c.get("AmplitudePort").and_then(parse_port).unwrap_or(10020),
            amplitude_listen: ip("AmplitudeListenIPVersion", listen),
        };
        if command.enabled && command.amplitude_enabled && command.port == command.amplitude_port {
            return Err("Command port and amplitude port are equal in section [Command]".into());
        }

        let write_dir = y.get("WriteDir").map_or_else(|| cwd.clone(), |d| tidy(&base.join(d)));
        let log = |k: &str, d: bool| y.bool(k, d);
        let system = System {
            charset: y.get("CharsetName").and_then(Charset::new),
            log_file: tidy(&cwd.join(y.get("LogFile").unwrap_or("frnclient.log"))),
            pid_file: {
                let p = y.get("PidFile").unwrap_or("frnclient.pid");
                if p.contains('/') { tidy(&cwd.join(p)) } else { Path::new("/var/run").join(p) }
            },
            backup_file: write_dir.join(y.get("BackupServersFileName").unwrap_or("backupserver1.dat")),
            dynpass_file: write_dir.join(y.get("DynamicPasswordFileName").unwrap_or("dynpass1.dat")),
            reopen_signal: match y.text("ReopenLogSignal").to_ascii_uppercase().as_str() {
                "SIGUSR2" | "USR2" | "U2" | "1" => libc::SIGUSR2,
                _ => libc::SIGUSR1,
            },
            log_list: match y.text("LogClientList").to_ascii_uppercase().as_str() {
                "NONE" | "OFF" | "NO" | "0" => LogList::None,
                "FULL" | "2" => LogList::Full,
                "ID" | "3" => LogList::Id,
                _ => LogList::Number,
            },
            delimiter: y.get("LogClientListDelimiter").and_then(parse_char).unwrap_or(';'),
            rx_delimiter: y.get("LogRxDelimiter").and_then(parse_char).unwrap_or(';'),
            convert_files: log("AudioFilesConvert", true),
            log: LogSwitches {
                keepalive: log("LogKeepalive", false),
                timing: log("LogTiming", false),
                ptt: log("LogPtt", false),
                channel_commands: log("LogChannelCommands", false),
                control_sound: log("LogControlSound", true),
                external_sound: log("LogExternalSound", true),
                carrier: log("LogCarrier", true),
                rx: log("LogRx", true),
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
            write_dir: write_dir.clone(),
        };
        let radio = Radio {
            ptt: w.text("PTT"),
            cos: w.text("COS"),
            light: w.text("LIGHT"),
            statics: w.text("STATIC"),
            connect: w.text("CONNECT"),
            ptt_enabled: w.bool("PttEnabled", true),
            cos_enabled: w.bool("CosEnabled", true),
            retry_on_reject: w
                .bool("ResetCosDetectorOnTxReject", false)
                .then(|| w.pos("ResetCosDetectorOnTxRejectDelay", 500, 100, 60_000)),
            ctcss_wake: w.int("CTCSSWakeTime", 0, 0, 1000) as u64,
            catch_time: w.int("CarrierCatchTime", 0, 0, 60_000) as u64,
            lost_time: w.int("CarrierLostTime", 0, 0, 60_000) as u64,
            init_protect: w.int("InitCarrierProtectTime", 0, 0, 60_000) as u64,
            courtesy_delay: w.int("CourtesyDelay", 0, 0, 2000) as u64,
            ptt_max: w.int("PttMaxTime", 600, 10, 3600) as u64,
            settling: w.int("SquelchSettlingTime", 1, 1, 10_000) as u64,
            dtmf_commands: w.text("DtmfCommands"),
            dtmf_timeout: w.pos("DtmfTimeout", 15, 1, 60),
            dtmf_reconnect: w.int("DtmfCommandReconnectInterval", 2000, 500, 300_000) as u64,
            rx_carrier_detection: w.bool("RxCarrierDetection", false),
            no_sound_ids: w.path("IdNoSoundListFileName"),
        };
        let gsm_pass = u.bool("GsmPassMode", false);
        let stream = |d: &str| {
            let k = |s: &str| format!("{d}{s}");
            let or = |v: i64, d: i64| if v < 0 { d } else { v };
            Stream {
                device: u.text(&k("Device")),
                rate: if gsm_pass { 8000 } else { u.pos(&k("SampleRate"), 44_100, 4000, 192_000) as u32 },
                quality: choice(&u.text(&k("Quality")), &["NONE", "LOW", "MEDIUM", "HIGH", "SUPER"]).unwrap_or(4) as u8,
                factor: u.pos(&k("Factor"), 2, 1, 5) as usize,
                gain: if gsm_pass && d == "Out" { 1.0 } else { u.float(&k("GainK"), if d == "In" { 0.01 } else { 0.001 }) },
                agc: Agc {
                    enabled: !gsm_pass && u.bool(&k("AgcEnabled"), false),
                    level: or(u.raw(&k("AgcLevel")).unwrap_or(-1), 90).clamp(50, 95),
                    max_gain: or(u.raw(&k("AgcMaxGain")).unwrap_or(-1), 0).clamp(0, 60),
                    mode: or(u.raw(&k("AgcMode")).unwrap_or(-1), 2),
                    time_const: or(u.raw(&k("AgcTimeConst")).unwrap_or(-1), 50).clamp(5, 500),
                    threshold: u.raw(&k("AgcThreshold")).filter(|v| *v > 0).unwrap_or(72).clamp(20, 72),
                },
                hpf: Hpf {
                    enabled: !gsm_pass && u.bool(&k("HpfEnabled"), false),
                    order: u.int(&k("HpfOrder"), 40, 5, 40) as usize,
                    freq: u.int(&k("HpfFreq"), 300, 300, 500) as f64,
                    gain: f64::from(u.float(&k("HpfGainK"), 0.01)),
                },
                latency_ms: u.int(&k("DeviceLatency"), 0, -1, 2000),
            }
        };
        let audio = Audio {
            input: stream("In"),
            output: stream("Out"),
            max_time: u.int("InMaxTime", 0, 0, 3000) as u64,
            precaptured: u.int("InPreCapturedTime", 0, 0, 1000) as u64,
            after_approval: u.bool("InCaptureAfterApproval", false),
            dtmf_enabled: !gsm_pass && u.bool("InDtmfEnabled", false),
            dtmf_silence: u.int("InDtmfSilenceThreshold", 800, 0, 32_767) as f32,
            dtmf_quality: u.int("InDtmfQualityThreshold", 25, 5, 100) as f32 / 10.0,
            dtmf_factor: u.int("InDtmfFactor", 1, 1, 20) as u32,
            buffer_limit: u.pos("OutBufferLimitTime", 1200, 400, 3000),
            out_delay: u.int("OutDelayConst", 0, -1000, 1000),
            dead_script: u.path("AudioDeadScript"),
            dead_timeout: u.int("AudioDeadTimeout", 5, 2, 10) as u64,
            dead_interval: u.int("AudioDeadInterval", 25, 10, 600) as u64,
            not_found_script: u.path("AudioNotFoundScript"),
            not_found_guard: u.pos("AudioNotFoundGuardTime", 5000, 1000, 60_000),
            gsm_pass,
        };
        let sounds_dir = n.dir("SoundsDir", "sounds");
        let sounds = Sounds {
            list: SOUNDS.map(|(k, on)| (n.text(&format!("Sound{k}")), n.bool(&format!("Enable{k}"), on))),
            connect_cfg: n
                .bool("ConnectSoundCfgEnabled", false)
                .then(|| n.dir("ConnectSoundCfgFileName", "connsounds.cfg")),
            connect_supremacy: n.bool("ConnectSoundSupremacy", true),
            connect_ext: n.ext("ConnectSound", &sounds_dir, &write_dir),
            roger_cfg: n
                .bool("RogerSoundCfgEnabled", false)
                .then(|| n.dir("RogerSoundCfgFileName", "rogersounds.cfg")),
            gain: n.float("ReaderGainK", 0.01),
            dir: sounds_dir,
        };
        let dir = h.dir("Dir", "hours");
        let hours = Hours {
            enabled: h.bool("Enabled", false),
            correction: h.int("Correction", 0, -86_400, 86_400),
            interval: h.pos("Interval", 60, 2, 1440) as i64,
            guard: h.pos("GuardTime", 120, 60, 300) as i64,
            debug: h.bool("Debug", false),
            range: h.get("TimeRange").and_then(time_range),
            ext: h.ext("", &dir, &write_dir),
            dir,
        };
        let dir = f.dir("Dir", "informer");
        let informer = Informer {
            enabled: f.bool("Enabled", false),
            interval: f.secs("Interval", 900, 20, 7200),
            random: choice(&f.text("Mode"), &["SEQUENCE", "RANDOM"]) == Some(1),
            silence: f.bool("SilenceEnabled", false).then(|| f.secs("SilenceInterval", 300, 20, 7200)),
            silence_time: f.pos("SilenceTime", 2000, 100, 5000),
            range: f.get("TimeRange").and_then(time_range),
            ext: f.ext("", &dir, &write_dir),
            dir,
        };
        let direction = choice(&e.text("Direction"), &["BOTH", "SERVER", "RADIO"]).unwrap_or(0);
        let recorder = Recorder {
            enabled: e.bool("Enabled", false),
            dir: e.dir("Dir", "recorder"),
            from_server: direction != 2,
            from_radio: direction != 1,
            long_names: choice(&e.text("FileNameFormat"), &["LONG", "SHORT"]) != Some(1),
            subdir: subdir_format(&e.text("SubdirMode")),
            script: e.path("Script"),
            max_time: e.pos("MaxRecordTime", 3600, 60, 86_400),
        };
        let web = frn_web::WebConfig::from_ini(ini, path.clone(), write_dir.join("web-password.txt"), 8022)?;
        Ok(Self { web, path, auth, internet, server, manager, message, command, system, radio, audio, sounds, hours, informer, recorder })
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
    fn proxy_variable() {
        let p = parse_proxy("http://u:p@w@host:3128/", 5).unwrap();
        assert_eq!((p.username.as_str(), p.password.as_str(), p.address.as_str(), p.port), ("u", "p@w", "host", 3128));
        assert_eq!(parse_proxy("h", 5).unwrap().port, 1080);
    }
}
