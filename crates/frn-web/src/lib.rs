//! The web interface shared by server and client: HTTP, login and sessions,
//! and the description of settings. What it shows comes from an [`App`].
mod api;
mod auth;
mod http;
pub mod settings;
pub mod setup;

pub use api::{route, ApiConfig, Route};
pub use auth::Auth;
pub use http::{refresh, start, Handle};
pub use serde_json::{json, Value};
pub use tokio::sync::mpsc;

use frn_common::{ini::Ini, value::parse_bool};
use std::{net::{IpAddr, SocketAddr}, path::PathBuf};

/// The program behind the interface. Calls block, and come only from
/// requests that have been authenticated.
pub trait App: Send + Sync + 'static {
    /// The JavaScript that draws this program's pages.
    fn script(&self) -> &'static str;
    fn title(&self) -> &'static str;
    /// The endpoints of the REST API.
    fn routes(&self) -> &'static [Route];
    fn call(&self, method: &str, args: &Value) -> Result<Value, String>;
    /// More scripts, by name.
    fn files(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
    /// A page wants to exchange messages without delay.
    fn stream(&self) -> Result<Stream, String> {
        Err("There is no such endpoint.".into())
    }
}

/// A lasting connection to one page. It ends when either side is dropped.
pub struct Stream {
    /// Takes what the page sends. Must not block.
    pub input: Box<dyn FnMut(Frame) + Send>,
    /// Sound. What comes too fast for the page is left out.
    pub output: mpsc::Receiver<Vec<u8>>,
    /// Texts, of which none gets lost.
    pub replies: mpsc::UnboundedReceiver<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    Text(String),
    Data(Vec<u8>),
}

/// The `[Web]` section. The interface itself cannot change it, apart from the
/// password, so that a stolen login cannot widen its own access.
#[derive(Debug, Clone, PartialEq)]
pub struct WebConfig {
    pub enabled: bool,
    pub listen: Vec<SocketAddr>,
    pub password_hash: Option<String>,
    /// Names under which a reverse proxy publishes the interface.
    pub hosts: Vec<String>,
    /// Proxies whose word about the real client is taken.
    pub proxies: Vec<IpAddr>,
    /// Where the interface lives if the proxy passes the path on unchanged.
    pub base: String,
    /// Behind HTTPS: the session cookie must not travel unencrypted.
    pub https: bool,
    /// Settings that name programs and files may be changed.
    pub allow_unsafe: bool,
    /// The configuration is still incomplete, see [`setup`].
    pub setup: bool,
    pub ini: PathBuf,
    /// Holds the generated password until a proper one is set.
    pub first_password: PathBuf,
    pub api: ApiConfig,
}

pub const SECTION: &str = "Web";

impl WebConfig {
    pub fn from_ini(ini: &Ini, path: PathBuf, first_password: PathBuf, port: u16) -> Result<Self, String> {
        let get = |k: &str| ini.get(SECTION, k);
        let flag = |k: &str, d: bool| match get(k) {
            None => Ok(d),
            Some(v) => parse_bool(v).ok_or(format!("Parameter [Web].{k}: Yes or No expected: {v}")),
        };
        let words = |k: &str| get(k).unwrap_or_default().split([' ', ',']).filter(|w| !w.is_empty());
        let mut listen = Vec::new();
        for w in words("WebListen") {
            let a = w.parse().map_err(|_| format!("Parameter [Web].WebListen: address:port expected: {w}"))?;
            listen.push(a);
        }
        if listen.is_empty() {
            listen.push(SocketAddr::from(([127, 0, 0, 1], port)));
        }
        Ok(Self {
            enabled: flag("WebEnabled", true)?,
            listen,
            password_hash: get("WebPasswordHash").map(str::to_owned),
            hosts: words("WebHosts").map(str::to_ascii_lowercase).collect(),
            proxies: words("WebTrustedProxies")
                .map(|w| w.parse().map_err(|_| format!("Parameter [Web].WebTrustedProxies: IP address expected: {w}")))
                .collect::<Result<_, _>>()?,
            base: match get("WebPath").unwrap_or_default().trim_matches('/') {
                "" => String::new(),
                p => format!("/{p}"),
            },
            https: flag("WebHttps", false)?,
            allow_unsafe: flag("WebAllowUnsafeSettings", false)?,
            setup: setup::pending(ini),
            ini: path,
            first_password,
            api: ApiConfig::from_ini(ini)?,
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hold this while reading, changing and writing the configuration file, so
/// that no change gets lost.
pub fn file_lock(file: &std::path::Path) -> FileLock {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let inside = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Voices wait for us meanwhile.
    let patience = std::time::Duration::from_millis(50);
    FileLock { _outside: frn_common::fsutil::lock_folder(file, patience), _inside: inside }
}
pub struct FileLock {
    _outside: Option<std::fs::File>,
    _inside: std::sync::MutexGuard<'static, ()>,
}
