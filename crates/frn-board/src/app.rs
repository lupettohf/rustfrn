//! What the parts of the program share.
use crate::{
    frn::Link,
    settings::{Key, Settings},
};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc, Mutex, MutexGuard,
    },
};

/// Services of the board outside of radio and sound.
pub trait System: Send + Sync {
    /// Keeps the settings over a restart.
    fn save(&self, text: &str) -> Result<(), &'static str>;
    /// Restarts a moment later, so that the page still gets its answer.
    fn restart(&self);
    fn random(&self, b: &mut [u8]);
    fn info(&self) -> Info;
    /// Names and strengths of the Wi-Fi networks around, strongest first.
    fn scan(&self) -> Vec<(String, i32)>;
    /// Installs a new program from `data`, `size` bytes long. It runs after a restart.
    fn update(&self, size: usize, data: &mut dyn std::io::Read) -> Result<(), &'static str>;
}

#[derive(Debug, Clone, Default)]
pub struct Info {
    pub version: &'static str,
    pub board: String,
    /// `vhf`, `uhf` or empty while unknown.
    pub band: &'static str,
    pub address: String,
    pub wifi: String,
    /// In dBm, 0 without a connection.
    pub signal: i32,
    pub uptime: u64,
    pub memory: u32,
    /// The first three numbers of the board's own network, while it runs one
    /// for the setup.
    pub setup_net: Option<[u8; 3]>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// The settings have changed.
    Settings(Box<Settings>),
    Enter(String),
    Reconnect,
    /// Sends the test tone over the radio.
    Test,
    Identify,
    /// Ends whatever is being sent over the radio.
    Quiet,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Call {
    pub who: String,
    pub from_radio: bool,
    /// In milliseconds since the start of the program.
    pub at: u64,
    pub ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Status {
    pub now: u64,
    /// The receiver hears somebody.
    pub carrier: bool,
    pub level: f32,
    /// The transmitter is on.
    pub on_air: bool,
    /// The voice of the radio goes to the server.
    pub to_server: bool,
    pub speaker: String,
    pub radio_trouble: &'static str,
    /// The last calls, newest first.
    pub calls: VecDeque<Call>,
}

pub struct App {
    pub link: Arc<Link>,
    settings: Mutex<Settings>,
    status: Mutex<Status>,
    actions: Mutex<VecDeque<Action>>,
    /// The program is about to end or to be replaced: nothing is transmitted.
    held: AtomicBool,
    pub system: Box<dyn System>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl App {
    pub fn new(settings: Settings, system: Box<dyn System>) -> Self {
        Self {
            link: Arc::new(Link::new(settings.clone())),
            settings: Mutex::new(settings),
            status: Mutex::default(),
            actions: Mutex::default(),
            held: AtomicBool::new(false),
            system,
        }
    }
    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }
    pub fn status(&self) -> MutexGuard<'_, Status> {
        lock(&self.status)
    }
    pub fn act(&self, a: Action) {
        let mut l = lock(&self.actions);
        match a {
            // These always arrive, the settings only in their last state.
            Action::Settings(_) => l.retain(|o| !matches!(o, Action::Settings(_))),
            Action::Quiet => l.retain(|o| matches!(o, Action::Settings(_))),
            _ if l.len() >= 16 => return,
            _ => {}
        }
        l.push_back(a);
    }
    pub fn held(&self) -> bool {
        self.held.load(Relaxed)
    }
    pub fn restart(&self) {
        self.held.store(true, Relaxed);
        self.system.restart();
    }
    /// Installs a new program and starts it. The transmitter stays off
    /// meanwhile.
    pub fn update(&self, size: usize, data: &mut dyn std::io::Read) -> Result<(), &'static str> {
        self.held.store(true, Relaxed);
        self.system.update(size, data).inspect_err(|_| self.held.store(false, Relaxed))?;
        self.system.restart();
        Ok(())
    }
    /// Forgets all settings and restarts.
    pub fn reset(&self) -> Result<(), &'static str> {
        let mut s = lock(&self.settings);
        self.system.save("")?;
        *s = Settings::default();
        drop(s);
        self.restart();
        Ok(())
    }
    pub fn next_action(&self) -> Option<Action> {
        lock(&self.actions).pop_front()
    }
    /// Keeps a value the program found out itself.
    pub fn remember(&self, k: Key, v: &str) {
        if self.settings().text(k) != v {
            // It is found out again after the next start.
            let _ = self.keep(k, v);
        }
    }
    pub fn keep(&self, k: Key, v: &str) -> Result<(), &'static str> {
        let mut s = lock(&self.settings);
        let mut new = s.clone();
        new.set(k, v);
        self.system.save(&new.store())?;
        *s = new;
        Ok(())
    }
    /// Changes the settings, keeps them and puts them into effect. Returns
    /// true when only a restart can do the latter.
    pub fn change(&self, f: impl FnOnce(&Settings) -> Result<Settings, (String, &'static str)>) -> Result<bool, (String, &'static str)> {
        let (old, new) = {
            let mut s = lock(&self.settings);
            let new = f(&s)?;
            if new == *s {
                return Ok(false);
            }
            self.system.save(&new.store()).map_err(|e| (String::new(), e))?;
            (std::mem::replace(&mut *s, new.clone()), new)
        };
        use Key::*;
        let account = [Host, Port, Room, BackupHost, BackupPort, BackupLearn, Email, Password, Callsign, ClientType, Country, City, Description];
        if !new.same(&old, &account) || new.band_text() != old.band_text() {
            self.link.configure(new.clone());
        }
        let restart = !new.same(&old, &[Wifi1, WifiPass1, Wifi2, WifiPass2, Wifi3, WifiPass3, Name, Board, Band]);
        self.act(Action::Settings(Box::new(new)));
        Ok(restart)
    }
}
