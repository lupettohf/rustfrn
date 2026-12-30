//! The running client: one thread owns all state and handles events from the
//! network, the sound card, the command channel and the clock.
use crate::{
    audio::{self, Audio},
    browser::Browsers,
    channel::{Amplitude, Listeners},
    config::{Config, LogList},
    dtmf::{self, Matcher},
    files,
    link::Net,
    lists::Person,
    net::{ConnectError, Msg, Session},
    radio::Wire,
    sounds::{self, Table},
    voice::Voice,
};
use frn_common::{log::Logger, process::signal};
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender},
        Arc,
    },
    time::{Duration, Instant},
};

/// Received signals, one bit each.
pub static SIGNALS: AtomicU32 = AtomicU32::new(0);

pub enum Event {
    Audio(u64, audio::Event),
    Login(u64, Box<Result<Session, ConnectError>>),
    Net(u64, Msg),
    NetEnd(u64, String),
    Probe(u64, Result<(), String>),
    /// A command channel request and where its answer goes.
    Request(Vec<u8>, SyncSender<Vec<u8>>),
    /// Files named by a script, and when it was started.
    Files(Vec<PathBuf>, Instant),
    /// For the web interface.
    Call(Box<dyn FnOnce(&mut Core) + Send>),
}

/// Output and input wires with the values they should have.
pub struct Wires {
    pub ptt: Option<Wire>,
    pub cos: Option<Wire>,
    light: Option<Wire>,
    connect: Option<Wire>,
    statics: Vec<Wire>,
    pub ptt_on: bool,
    pub light_on: bool,
    pub connect_on: bool,
    statics_on: bool,
    refreshed: Instant,
}

impl Wires {
    pub fn open(c: &Config) -> Result<Self, String> {
        let base = c.base_dir();
        let one = |spec: &str, role: &str, out: bool| -> Result<Option<Wire>, String> {
            if spec.is_empty() {
                return Ok(None);
            }
            Wire::parse(spec, role, out, base).map(Some).map_err(|e| format!("{role}: {{1}}: {e}"))
        };
        let r = &c.radio;
        let mut w = Self {
            ptt: one(&r.ptt, "PTT", true)?,
            cos: one(&r.cos, "COS", false)?,
            light: one(&r.light, "LIGHT", true)?,
            connect: one(&r.connect, "CONNECT", true)?,
            statics: Wire::list(&r.statics, base).map_err(|e| format!("STATIC: {e}"))?,
            ptt_on: false,
            light_on: false,
            connect_on: false,
            statics_on: false,
            refreshed: Instant::now(),
        };
        // Opening a serial port raises its lines, which may key a transmitter.
        w.all_off();
        Ok(w)
    }
    fn write(&mut self) {
        self.refreshed = Instant::now();
        for (w, on) in
            [(&mut self.ptt, self.ptt_on), (&mut self.light, self.light_on), (&mut self.connect, self.connect_on)]
        {
            if let Some(w) = w {
                w.set(on);
            }
        }
        self.statics.iter_mut().for_each(|w| w.set(self.statics_on));
    }
    /// Signals whose device does not work.
    pub fn broken(&self) -> Vec<&'static str> {
        let named = [("PTT", &self.ptt), ("COS", &self.cos), ("LIGHT", &self.light), ("CONNECT", &self.connect)];
        let mut out: Vec<_> = named.into_iter().filter(|(_, w)| w.as_ref().is_some_and(Wire::is_broken)).map(|(n, _)| n).collect();
        if self.statics.iter().any(Wire::is_broken) {
            out.push("STATIC");
        }
        out
    }
    pub fn all_off(&mut self) {
        (self.ptt_on, self.light_on, self.connect_on, self.statics_on) = (false, false, false, false);
        self.write();
    }
    fn errors(&mut self) -> Vec<String> {
        let named = [("PTT", &mut self.ptt), ("COS", &mut self.cos), ("LIGHT", &mut self.light), ("CONNECT", &mut self.connect)];
        let mut out: Vec<String> = named
            .into_iter()
            .filter_map(|(n, w)| w.as_mut()?.error.take().map(|e| format!("Radio: {n}: {e}")))
            .collect();
        for (i, w) in self.statics.iter_mut().enumerate() {
            out.extend(w.error.take().map(|e| format!("Radio: STATIC[{}]: {e}", i + 1)));
        }
        out
    }
    pub fn status(&self) -> Vec<String> {
        let one = |n: &str, w: &Option<Wire>| {
            format!("  {n}: {}", w.as_ref().map_or_else(|| "not used".into(), Wire::describe))
        };
        let mut v = vec![one("PTT", &self.ptt), one("COS", &self.cos), one("LIGHT", &self.light), one("CONNECT", &self.connect)];
        if self.statics.is_empty() {
            v.push("  STATIC: not used".into());
        }
        v.extend(self.statics.iter().enumerate().map(|(i, w)| format!("  STATIC[{}]: {}", i + 1, w.describe())));
        v
    }
}

pub struct Core {
    pub cfg: Arc<Config>,
    pub log: Arc<Logger>,
    pub tx: SyncSender<Event>,
    pub started: Instant,
    /// Reason and exit code once the client should stop.
    pub exit: Option<(String, i32)>,
    pub net: Net,
    pub voice: Voice,
    pub wires: Wires,
    pub ptt_enabled: bool,
    pub cos_enabled: bool,
    pub audio: Audio,
    pub audio_gen: u64,
    old_audio: Vec<std::sync::Weak<()>>,
    pub amplitude: Amplitude,
    listeners: Listeners,
    pub dtmf: Matcher,
    pub no_sound: Vec<String>,
    pub connect_table: Table,
    pub roger_table: Table,
    pub last_not_found: Option<Instant>,
    hour_slot: i64,
    informer_at: Instant,
    informer_pos: usize,
    pub chat: crate::web::Chat,
    pub browsers: Browsers,
    web: Option<frn_web::Handle>,
}

fn start_audio(cfg: &Config, wires: &Wires, tx: &SyncSender<Event>, gen: u64) -> Audio {
    let tx = tx.clone();
    let tone = wires.ptt.as_ref().and_then(Wire::tone);
    Audio::start(cfg.audio.clone(), tone, move |e| tx.send(Event::Audio(gen, e)).is_ok())
}

fn matcher(cfg: &Config) -> Matcher {
    let a = &cfg.audio;
    let decoder = dtmf::Decoder::new(a.dtmf_silence, a.dtmf_quality, a.dtmf_factor);
    Matcher::new(decoder, dtmf::parse_commands(&cfg.radio.dtmf_commands, cfg.base_dir()), cfg.radio.dtmf_timeout)
}

impl Core {
    pub fn new(cfg: Config, log: Arc<Logger>, tx: SyncSender<Event>) -> Result<Self, String> {
        let cfg = Arc::new(cfg);
        let wires = Wires::open(&cfg)?;
        let audio = start_audio(&cfg, &wires, &tx, 1);
        let amplitude = Amplitude::default();
        let listeners = Listeners::start(&cfg, &tx, &log, &amplitude);
        let mut c = Self {
            net: Net::new(&cfg),
            voice: Voice::new(),
            ptt_enabled: cfg.radio.ptt_enabled,
            cos_enabled: cfg.radio.cos_enabled,
            dtmf: matcher(&cfg),
            no_sound: Vec::new(),
            connect_table: Table::new(cfg.sounds.connect_cfg.clone()),
            roger_table: Table::new(cfg.sounds.roger_cfg.clone()),
            hour_slot: 0,
            informer_at: Instant::now() + Duration::from_secs(cfg.informer.interval),
            informer_pos: 0,
            chat: Default::default(),
            browsers: Browsers::default(),
            web: None,
            last_not_found: None,
            started: Instant::now(),
            exit: None,
            audio_gen: 1,
            old_audio: Vec::new(),
            cfg,
            log,
            tx,
            wires,
            audio,
            amplitude,
            listeners,
        };
        c.hour_slot = c.slot().0;
        c.load_no_sound();
        c.check_tables();
        c.banner();
        c.wires.statics_on = true;
        c.wires.write();
        c.refresh_web();
        Ok(c)
    }

    fn refresh_web(&mut self) {
        let tx = self.tx.clone();
        frn_web::refresh(&mut self.web, &self.cfg.web, || Arc::new(crate::web::WebApp(tx)), &self.log);
    }

    /// The tables are read when they are needed; say now if one is missing.
    fn check_tables(&self) {
        let s = &self.cfg.sounds;
        for p in [&s.connect_cfg, &s.roger_cfg].into_iter().flatten() {
            if let Err(e) = std::fs::File::open(p) {
                self.log.error(&format!("Sound list {}: {e}", p.display()));
            }
        }
    }

    fn load_no_sound(&mut self) {
        self.no_sound.clear();
        if let Some(p) = &self.cfg.radio.no_sound_ids {
            match crate::lists::load_ids(p) {
                Ok(l) => {
                    self.no_sound = l;
                    self.log.log(&format!("NoSoundIdList file: {}", p.display()));
                }
                Err(_) => self.log.log(&format!("NoSoundIdList file not found: {}", p.display())),
            }
        }
    }

    fn banner(&self) {
        let c = &self.cfg;
        let l = |s: String| self.log.log(&s);
        if !c.message.auto_response.is_empty() {
            l(format!("Private messages auto response: \"{}\"", c.message.auto_response));
        }
        for (what, p) in [("Messages hook script", &c.message.hook_script), ("RX/TX hook script", &c.server.rxtx_script)] {
            if let Some(p) = p {
                l(format!("{what}: {}", p.display()));
            }
        }
        l(format!("Visible status: {}", ["AVAILABLE", "NOT AVAILABLE", "ABSENT"][usize::from(c.server.status)]));
        for (n, s) in [("Input", &c.audio.input), ("Output", &c.audio.output)] {
            l(format!("{n} audio device name: {}", s.device));
            l(format!("{n} audio sample rate (Hz): {}", s.rate));
            if s.rate != 8000 {
                let (a, b) = if n == "Input" { (s.rate, 8000) } else { (8000, s.rate) };
                let q = ["NONE", "LOW", "MEDIUM", "HIGH", "SUPER"][usize::from(s.quality)];
                l(format!("{n} audio sample rate conversion ({a}->{b}) quality: {q}"));
            }
            l(format!("{n} audio factor: {}", s.factor));
            if s.gain != 1.0 {
                l(format!("{n} audio gain K: {:.2}", s.gain));
            }
            if n == "Input" && c.audio.precaptured > 0 {
                l(format!("Input audio precaptured time (ms): {}", c.audio.precaptured));
            }
            let yes = |b| if b { "Yes" } else { "No" };
            l(format!("{n} audio AGC enabled: {}", yes(s.agc.enabled)));
            if s.agc.enabled {
                l(format!("{n} audio AGC level (%): {}", s.agc.level));
                l(format!("{n} audio AGC max gain (dB): {}", s.agc.max_gain));
            }
            l(format!("{n} audio HPF enabled: {}", yes(s.hpf.enabled)));
            if s.hpf.enabled {
                l(format!("{n} audio HPF cutoff frequency(Hz): {}", s.hpf.freq));
                l(format!("{n} audio HPF order: {}", s.hpf.order));
                l(format!("{n} audio HPF gain: {}", s.hpf.gain));
            }
            if n == "Input" {
                l(format!("Input DTMF decoder enabled: {}", yes(c.audio.dtmf_enabled)));
            }
        }
        l("Radio interface status:".into());
        self.wires.status().into_iter().for_each(&l);
        if !self.dtmf.commands.is_empty() {
            l("DTMF commands:".into());
            self.dtmf.commands.iter().for_each(|d| l(format!(" {d}")));
        }
    }

    /// Signals do not wait in the queue behind what the server sends.
    fn signals(&mut self) {
        let set = SIGNALS.swap(0, Ordering::AcqRel);
        if set & 1 << self.cfg.system.reopen_signal != 0 {
            self.reopen_log();
        }
        if set & 1 << self.cfg.system.reload_signal() != 0 {
            if let Err(e) = self.reload() {
                self.log.error(&format!("Reload configuration: {e}"));
            }
        }
        for (s, name) in
            [(signal::TERM, "SIGTERM"), (signal::INT, "SIGINT"), (signal::QUIT, "SIGQUIT"), (signal::HUP, "SIGHUP")]
        {
            if set & 1 << s != 0 && s != self.cfg.system.reopen_signal {
                self.exit = Some((name.into(), 0));
            }
        }
    }

    /// Runs until the end. Whatever happens, the transmitter is switched off.
    pub fn run(mut self, rx: &Receiver<Event>) -> i32 {
        match catch_unwind(AssertUnwindSafe(|| self.work(rx))) {
            Ok(code) => code,
            Err(_) => {
                self.wires.all_off();
                self.log.log("FATAL: Internal error, the client stops");
                101
            }
        }
    }

    fn work(&mut self, rx: &Receiver<Event>) -> i32 {
        if self.cfg.server.connect_on_start {
            self.start_work();
        } else {
            self.log.log("Work: Stopped");
        }
        while self.exit.is_none() {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(e) => self.handle(e),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.signals();
            self.tick();
        }
        // First of all, in case anything below takes time.
        self.wires.all_off();
        self.log.log("Aborting ...");
        self.listeners.stop(&self.log, self.cfg.system.log.listener);
        self.finish_recordings();
        self.disconnect(false);
        self.audio.send(audio::Cmd::Abort);
        self.wires.all_off();
        let (why, code) = self.exit.take().unwrap_or_default();
        self.log.log(&format!("Aborted [{why}]"));
        code
    }

    fn handle(&mut self, e: Event) {
        match e {
            Event::Audio(gen, e) if gen == self.audio_gen => self.audio_event(e),
            Event::Login(gen, r) if gen == self.net.gen => self.logged_in(*r),
            Event::Net(gen, m) if gen == self.net.gen => self.message(m),
            Event::NetEnd(gen, why) if gen == self.net.gen => {
                self.log.log(&why);
                if !self.net.online() {
                    self.net.problem = Some(why);
                }
                self.connection_lost();
            }
            Event::Probe(gen, r) if gen == self.net.probe_gen => self.probed(r),
            Event::Request(r, reply) => {
                let a = self.request(&r);
                let _ = reply.try_send(a);
            }
            Event::Files(f, since) => {
                // A script that took too long has missed its moment.
                if since.elapsed() < Duration::from_secs(60) {
                    self.queue_files(&f);
                }
            }
            Event::Call(f) => f(self),
            Event::Audio(..) | Event::Login(..) | Event::Net(..) | Event::NetEnd(..) | Event::Probe(..) => {}
        }
    }

    pub fn reopen_log(&self) {
        if self.cfg.system.log.reopen {
            self.log.log("Reopen log file");
        }
        self.log.reopen();
    }

    fn tick(&mut self) {
        let now = Instant::now();
        self.net_tick(now);
        self.voice_tick(now);
        self.hours_tick(now);
        self.informer_tick(now);
        if self.wires.refreshed.elapsed() > Duration::from_millis(500) {
            self.wires.write();
        }
        for e in self.wires.errors() {
            self.log.error(&e);
        }
    }

    pub fn set_wires(&mut self, f: impl FnOnce(&mut Wires)) {
        let before = self.wires.ptt_on;
        f(&mut self.wires);
        self.wires.write();
        if self.cfg.system.log.ptt && before != self.wires.ptt_on {
            self.log.log(if before { "PTT: OFF" } else { "PTT: ON" });
        }
    }

    /// Switching off also ends a transmission that is under way.
    pub fn enable_ptt(&mut self, on: bool) {
        self.ptt_enabled = on;
        if !on {
            self.set_wires(|w| w.ptt_on = false);
        }
    }

    pub fn exec(&self, script: &Path, args: &[String]) {
        files::exec(&self.log, self.cfg.system.log.exec, script, args, || ());
    }
    pub fn config_path(&self) -> String {
        self.cfg.path.display().to_string()
    }
    pub fn pid() -> String {
        std::process::id().to_string()
    }

    /// Runs a script that names files to play.
    pub fn exec_ext(&self, ext: &crate::config::Ext, event: &str, name: &str) {
        let names = sounds::ExtNames::new(ext);
        let mut args = vec![
            names.input.display().to_string(),
            names.output.display().to_string(),
            self.config_path(),
            Self::pid(),
            event.to_owned(),
        ];
        if !name.is_empty() {
            args.push(name.to_owned());
        }
        let (tx, dir, since) = (self.tx.clone(), ext.dir.clone(), Instant::now());
        files::exec(&self.log, self.cfg.system.log.exec, &ext.script, &args, move || {
            use std::io::Read;
            let mut text = Vec::new();
            if let Ok(f) = std::fs::File::open(&names.output) {
                let _ = f.take(65_536).read_to_end(&mut text);
            }
            let list = sounds::play_list(&text, &dir);
            if !list.is_empty() {
                let _ = tx.send(Event::Files(list, since));
            }
        });
    }

    pub fn queue_files(&mut self, list: &[PathBuf]) {
        for p in list {
            match sounds::file_clip(&self.cfg, p) {
                Ok(c) => self.voice.jobs.push_back(c),
                Err(e) => self.log.error(&e),
            }
        }
    }

    // ---- hour signals and announcements

    /// Number of the current interval, its start as minutes since midnight and
    /// the seconds until the next one.
    fn slot(&self) -> (i64, i64, i64) {
        use chrono::{Datelike, Timelike};
        let h = &self.cfg.hours;
        let t = chrono::Local::now() - chrono::Duration::seconds(h.correction);
        let sec = i64::from(t.num_seconds_from_midnight());
        let n = sec / 60 / h.interval;
        (i64::from(t.num_days_from_ce()) * 1440 + n, n * h.interval, (n + 1) * h.interval * 60 - sec)
    }

    fn minute_of_day() -> u32 {
        use chrono::Timelike;
        chrono::Local::now().num_seconds_from_midnight() / 60
    }

    fn hours_tick(&mut self, now: Instant) {
        let (id, start, left) = self.slot();
        if id == self.hour_slot {
            return;
        }
        let h = &self.cfg.hours;
        // The clock may have been set, or the computer asleep.
        let on_time = id > self.hour_slot && h.interval * 60 - left < 10;
        self.hour_slot = id;
        if !h.enabled || !on_time || !crate::config::in_range(h.range, start as u32) || !self.voice.idle() {
            return;
        }
        let name = format!("{:02}_{:02}", start / 60, if h.debug { 0 } else { start % 60 });
        let file = h.dir.join(format!("{name}.wav"));
        let ext = h.ext.clone();
        self.informer_at = now + Duration::from_secs(self.cfg.informer.interval);
        self.queue_files(&[file]);
        if let Some(e) = ext {
            self.exec_ext(&e, "HOURS", &name);
        }
    }

    fn informer_tick(&mut self, now: Instant) {
        let cfg = self.cfg.clone();
        let i = &cfg.informer;
        if !i.enabled {
            return;
        }
        let quiet = i.silence.is_some_and(|s| now - self.voice.last_activity > Duration::from_secs(s));
        if now < self.informer_at && !quiet {
            return;
        }
        self.informer_at = now + Duration::from_secs(i.interval);
        self.voice.last_activity = now;
        let hour_near = cfg.hours.enabled && self.slot().2 <= cfg.hours.guard;
        if hour_near || !self.voice.idle() || !crate::config::in_range(i.range, Self::minute_of_day()) {
            return;
        }
        let mut list: Vec<PathBuf> = std::fs::read_dir(&i.dir)
            .into_iter()
            .flatten()
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.is_file())
            .collect();
        list.sort();
        if !list.is_empty() {
            let n = list.len();
            let at = if i.random && n >= 4 {
                let mut r = [0; 4];
                let _ = getrandom::fill(&mut r);
                // Any other file than the last one.
                (self.informer_pos + u32::from_ne_bytes(r) as usize % (n - 1)) % n
            } else {
                self.informer_pos % n
            };
            self.informer_pos = at + 1;
            self.queue_files(&[list.swap_remove(at)]);
        }
        if let Some(e) = &i.ext {
            self.exec_ext(e, "INFORMER", "");
        }
    }

    // ---- reconfiguration

    /// Reads the configuration file again and applies it.
    pub fn reload(&mut self) -> Result<(), String> {
        let c = Config::load(&self.cfg.path)?;
        self.apply(c)?;
        self.log.log("Configuration is reloaded");
        Ok(())
    }

    /// Switches to a new configuration. Nothing changes when it is unusable;
    /// only the parts that differ are restarted.
    pub fn apply(&mut self, new: Config) -> Result<(), String> {
        let old = self.cfg.clone();
        if new.radio != old.radio {
            let fresh = Wires::open(&new)?;
            let (p, l, c) = (self.wires.ptt_on, self.wires.light_on, self.wires.connect_on);
            self.wires.all_off();
            let p = p && new.radio.ptt_enabled;
            self.wires = Wires { ptt_on: p, light_on: l, connect_on: c, statics_on: true, ..fresh };
            self.wires.write();
            self.ptt_enabled = new.radio.ptt_enabled;
            self.cos_enabled = new.radio.cos_enabled;
        }
        let new = Arc::new(new);
        self.cfg = new.clone();
        if new.audio != old.audio || new.radio.ptt != old.radio.ptt {
            self.restart_audio();
        }
        if new.radio != old.radio || new.audio != old.audio {
            self.dtmf = matcher(&new);
            self.load_no_sound();
        }
        if new.command != old.command {
            self.listeners.stop(&self.log, new.system.log.listener);
            self.listeners = Listeners::start(&new, &self.tx, &self.log, &self.amplitude);
        }
        self.connect_table = Table::new(new.sounds.connect_cfg.clone());
        self.roger_table = Table::new(new.sounds.roger_cfg.clone());
        if new.sounds != old.sounds {
            self.check_tables();
        }
        if new.hours != old.hours {
            self.hour_slot = self.slot().0;
        }
        if new.informer != old.informer {
            self.informer_at = Instant::now() + Duration::from_secs(new.informer.interval);
        }
        self.refresh_web();
        self.log.log("Configuration is applied");
        if (&new.auth, &new.server, &new.internet) != (&old.auth, &old.server, &old.internet) {
            self.net.reset_target(&new);
            if self.net.work {
                self.disconnect(false);
                self.net.pause(Duration::from_millis(500));
            }
        }
        Ok(())
    }

    pub fn restart_audio(&mut self) {
        self.stop_voice();
        self.voice.forget_problem();
        self.audio_gen += 1;
        let new = start_audio(&self.cfg, &self.wires, &self.tx, self.audio_gen);
        self.old_audio.push(std::mem::replace(&mut self.audio, new).alive);
        self.old_audio.retain(|a| a.strong_count() > 0);
        // Threads that hang in the system cannot be stopped one by one.
        if self.old_audio.len() > 10 {
            self.exit = Some(("Audio is not responding".into(), 101));
        }
    }

    /// Logs a new client list, in as much detail as configured.
    pub fn log_clients(&self, list: &[Person]) {
        let s = &self.cfg.system;
        if s.log_list == LogList::None {
            return;
        }
        self.log.log(&format!("Clients: {}", list.len()));
        if !matches!(s.log_list, LogList::Full | LogList::Id) {
            return;
        }
        let d = s.delimiter.to_string();
        for p in list {
            let mut f = vec![p.status_code(), if p.muted { "M" } else { "" }, "", &p.band, &p.description, &p.callsign, &p.city, &p.country];
            if s.log_list == LogList::Id {
                f.push(&p.id);
            }
            self.log.log(&format!("Client: {}", f.join(&d)));
        }
    }
}
