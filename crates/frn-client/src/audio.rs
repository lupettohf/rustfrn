//! The sound card. One thread either records or plays, never both: a radio
//! channel is half duplex and many cheap cards cannot do it anyway.
use crate::{
    config::{Audio as Config, Stream},
    dsp::{to_i16, Block, Resampler, BLOCK, SILENT},
    usrp,
};
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError},
    time::{Duration, Instant},
};

#[cfg_attr(windows, path = "audio/windows.rs")]
#[cfg_attr(not(windows), path = "audio/unix.rs")]
mod system;

/// Where the sound goes: a sound card, or a radio that is one itself.
enum Card {
    System(system::Card),
    Radio(usrp::Card),
}
impl Card {
    fn read(&mut self, to: &mut [i16]) -> Result<usize, Fault> {
        match self {
            Self::System(c) => c.read(to),
            Self::Radio(c) => c.read(to),
        }
    }
    fn write(&mut self, from: &[i16]) -> Result<usize, String> {
        match self {
            Self::System(c) => c.write(from),
            Self::Radio(c) => c.write(from),
        }
    }
    fn reset(&mut self) {
        if let Self::System(c) = self {
            c.reset();
        }
    }
    fn begin(&mut self) {
        if let Self::System(c) = self {
            c.begin();
        }
    }
    fn left(&self) -> i64 {
        match self {
            Self::System(c) => c.left(),
            Self::Radio(c) => c.left(),
        }
    }
    fn stop(&mut self) {
        match self {
            Self::System(c) => c.stop(),
            Self::Radio(c) => c.stop(),
        }
    }
}

const BLOCK_TIME: Duration = Duration::from_millis(40);
/// Longest time for playing out what the card has buffered.
pub const DRAIN_LIMIT: Duration = Duration::from_secs(4);

pub enum Cmd {
    /// Start playing; the number comes back in the events.
    Play(u64),
    Blocks(Vec<Block>),
    /// Play out what is buffered, then record again.
    Finish,
    /// Stop playing at once and record again.
    Abort,
}

pub enum Event {
    Captured(Box<Block>),
    /// The player wants the next blocks (or `Finish`).
    Need(u64),
    Drained(u64),
    Error(String),
    /// The card has made no progress for the configured time.
    Dead,
    NotFound,
}

// ---- devices

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// As shown to the user and written in the config file.
    pub name: String,
    /// The system's own name.
    pub id: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// A radio that takes and gives sound itself.
    Radio,
    /// Radio interfaces are nearly always connected by USB.
    Usb,
    Card,
    /// Belongs to the system, such as the default device.
    System,
    /// Converters and the like, which need a device behind them.
    Helper,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Radio => "radio",
            Self::Usb => "usb",
            Self::Card => "card",
            Self::System => "system",
            Self::Helper => "helper",
        }
    }
}

/// The most likely device for a new station: a radio, a USB sound card, or else the
/// default one.
pub fn suggest(list: &[Device]) -> Option<&Device> {
    let first = |k: Kind| list.iter().find(|d| d.kind == k);
    let default = list.iter().find(|d| d.kind == Kind::System && d.name.ends_with(":default"));
    first(Kind::Radio).or_else(|| first(Kind::Usb)).or(default).or_else(|| first(Kind::Card)).or_else(|| first(Kind::System))
}

pub enum OpenError {
    NotFound,
    Failed(String),
}

/// A problem while recording; `lost` when the card must be opened again.
pub struct Fault {
    pub text: Option<String>,
    pub lost: bool,
}

pub fn devices(capture: bool) -> Vec<Device> {
    let mut out = system::devices(capture);
    if usrp::found() {
        out.push(Device { name: usrp::AUTO.into(), id: usrp::AUTO.into(), kind: Kind::Radio });
    }
    let names: Vec<String> = out.iter().map(|d| d.name.clone()).collect();
    for (i, d) in out.iter_mut().enumerate() {
        if names.iter().filter(|n| **n == d.name).count() > 1 {
            let nth = names[..=i].iter().filter(|n| **n == d.name).count();
            d.name = format!("{} {{{nth}}}", d.name);
        }
    }
    out
}

pub fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('\\') => out.push('\\'),
            Some('g') => out.push('\x07'),
            Some('s') => out.push(' '),
            Some('t') => out.push('\t'),
            _ => {}
        }
    }
    out
}

// ---- streams

fn open(s: &Stream, capture: bool, channels: u32) -> Result<Card, OpenError> {
    if s.device.is_empty() {
        return Err(OpenError::NotFound);
    }
    // Recording gets a generous buffer, it adds no delay there.
    let ms = if capture { 500 } else if s.latency_ms > 0 { s.latency_ms as u32 } else { 80 * s.factor as u32 };
    match usrp::target(&s.device) {
        Some(Ok(to)) => usrp::Card::open(to, capture, channels, ms.max(60)).map(Card::Radio),
        Some(Err(())) => Err(OpenError::NotFound),
        None => system::Card::open(&s.device, capture, channels, s.rate, ms.max(60)).map(Card::System),
    }
}

fn not_found(s: &Stream, capture: bool) -> String {
    match (s.device.as_str(), capture) {
        ("", true) => "No audio input (capture) device specified.".into(),
        ("", false) => "No audio output (playback) device specified".into(),
        (d, true) => format!("Input (capture) audio device not found: {d}"),
        (d, false) => format!("Output (playback) audio device not found: {d}"),
    }
}

pub struct Audio {
    pub tx: Sender<Cmd>,
    /// Ends together with the thread.
    pub alive: std::sync::Weak<()>,
}

impl Audio {
    /// The thread ends when the handle is dropped.
    pub fn start(cfg: Config, tone: Option<(f32, f32, bool)>, emit: impl Fn(Event) -> bool + Send + 'static) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let running = std::sync::Arc::new(());
        let alive = std::sync::Arc::downgrade(&running);
        std::thread::spawn(move || {
            let _running = running;
            // Recording and playing take turns; the connection to a radio stays.
            let _radio = [&cfg.input, &cfg.output].map(|s| usrp::target(&s.device).and_then(Result::ok).map(usrp::Link::get));
            let mut w = Worker { cfg, tone, emit, rx, last_error: None, progress: Instant::now(), dead_at: None };
            while let Some(next) = w.capture() {
                if w.play(next).is_none() {
                    break;
                }
            }
        });
        Self { tx, alive }
    }
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

struct Worker<F> {
    cfg: Config,
    tone: Option<(f32, f32, bool)>,
    emit: F,
    rx: Receiver<Cmd>,
    last_error: Option<(String, Instant)>,
    progress: Instant,
    dead_at: Option<Instant>,
}

impl<F: Fn(Event) -> bool> Worker<F> {
    /// Reports an error, but the same one only every 30 s.
    fn error(&mut self, e: String) {
        if self.last_error.as_ref().is_some_and(|(l, t)| *l == e && t.elapsed() < Duration::from_secs(30)) {
            return;
        }
        (self.emit)(Event::Error(e.clone()));
        self.last_error = Some((e, Instant::now()));
    }
    fn try_open(&mut self, capture: bool, channels: u32) -> Option<Card> {
        let s = if capture { &self.cfg.input } else { &self.cfg.output };
        match open(s, capture, channels) {
            Ok(c) => Some(c),
            Err(OpenError::NotFound) => {
                let e = not_found(s, capture);
                self.error(e);
                (self.emit)(Event::NotFound);
                None
            }
            Err(OpenError::Failed(e)) => {
                self.error(e);
                None
            }
        }
    }
    fn alive(&mut self) {
        self.progress = Instant::now();
        self.dead_at = None;
    }
    /// True when the card does not work and it was just reported.
    fn check_dead(&mut self) -> bool {
        let limit = Duration::from_secs(self.cfg.dead_timeout);
        let again = Duration::from_secs(self.cfg.dead_interval);
        if self.progress.elapsed() > limit && self.dead_at.is_none_or(|t| t.elapsed() > again) {
            self.dead_at = Some(Instant::now());
            (self.emit)(Event::Dead);
            return true;
        }
        false
    }

    /// Records until told to play; returns the play number.
    fn capture(&mut self) -> Option<u64> {
        let s = self.cfg.input.clone();
        let mut card = self.try_open(true, 1);
        self.alive();
        let mut retry = Instant::now() + Duration::from_secs(3);
        let mut conv = Resampler::new(s.rate, 8000, s.quality);
        let mut raw = vec![0i16; (s.rate as usize / 25).max(1)];
        let mut fill = 0;
        let mut pending: Vec<f32> = Vec::new();
        let mut next_silent = Instant::now() + BLOCK_TIME;
        loop {
            match self.rx.try_recv() {
                Ok(Cmd::Play(id)) => return Some(id),
                Ok(_) => continue,
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => {}
            }
            let Some(c) = &mut card else {
                // Without a card time goes on with silence, so that carrier
                // detection by wire and all timers keep working.
                let wait = next_silent.saturating_duration_since(Instant::now());
                std::thread::sleep(wait);
                next_silent += BLOCK_TIME;
                if !(self.emit)(Event::Captured(Box::new(SILENT))) {
                    return None;
                }
                if Instant::now() > retry {
                    card = self.try_open(true, 1);
                    self.alive();
                    retry = Instant::now() + Duration::from_secs(3);
                    next_silent = Instant::now() + BLOCK_TIME;
                }
                continue;
            };
            match c.read(&mut raw[fill..]) {
                Ok(0) => {
                    if self.check_dead() {
                        // Opened again at once: some cards recover only so.
                        drop(card.take());
                        card = self.try_open(true, 1);
                        retry = Instant::now() + Duration::from_secs(3);
                        next_silent = Instant::now() + BLOCK_TIME;
                    }
                }
                Ok(n) => {
                    fill += n;
                    self.alive();
                }
                Err(e) => {
                    if let Some(t) = e.text {
                        self.error(t);
                    }
                    if e.lost {
                        card = None;
                        retry = Instant::now() + Duration::from_secs(1);
                        next_silent = Instant::now() + BLOCK_TIME;
                    }
                }
            }
            if fill == raw.len() {
                fill = 0;
                let x: Vec<f32> = raw.iter().map(|v| f32::from(*v)).collect();
                if s.rate == 8000 { pending.extend(&x) } else { conv.run(&x, &mut pending) }
                while pending.len() >= BLOCK {
                    let mut b: Block = SILENT;
                    for (d, v) in b.iter_mut().zip(pending.drain(..BLOCK)) {
                        *d = (v * s.gain).clamp(-32_767.0, 32_767.0);
                    }
                    if !(self.emit)(Event::Captured(Box::new(b))) {
                        return None;
                    }
                }
            }
        }
    }

    /// Plays until finished or aborted.
    fn play(&mut self, mut id: u64) -> Option<()> {
        let s = self.cfg.output.clone();
        let channels = if self.tone.is_some() { 2 } else { 1 };
        let mut card = self.try_open(false, channels);
        let mut conv = Resampler::new(8000, s.rate, s.quality);
        let mut phase = 0.0f32;
        self.alive();
        (self.emit)(Event::Need(id));
        loop {
            match self.rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Cmd::Play(n)) => {
                    id = n;
                    (self.emit)(Event::Need(id));
                }
                Ok(Cmd::Blocks(b)) => {
                    let mut y = Vec::new();
                    for b in &b {
                        if s.rate == 8000 { y.extend_from_slice(b) } else { conv.run(b, &mut y) }
                    }
                    let samples = self.interleave(&y, &s, &mut phase);
                    self.alive();
                    let written = match &mut card {
                        Some(c) => self.write(c, &samples),
                        None => Err(()),
                    };
                    match written {
                        Ok(true) => {}
                        // Aborted while writing.
                        Ok(false) => {
                            if let Some(c) = &mut card {
                                c.stop();
                            }
                            return Some(());
                        }
                        Err(()) => {
                            card = None;
                            std::thread::sleep(BLOCK_TIME * b.len() as u32);
                        }
                    }
                    (self.emit)(Event::Need(id));
                }
                Ok(Cmd::Finish) => {
                    if let Some(c) = &mut card {
                        self.drain(c);
                    }
                    let extra = self.cfg.out_delay.max(0) as u64;
                    std::thread::sleep(Duration::from_millis(extra));
                    (self.emit)(Event::Drained(id));
                    return Some(());
                }
                Ok(Cmd::Abort) => {
                    if let Some(c) = &mut card {
                        c.stop();
                    }
                    return Some(());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    /// Applies the gain and adds the second channel with the PTT tone.
    fn interleave(&self, y: &[f32], s: &Stream, phase: &mut f32) -> Vec<i16> {
        let Some((freq, amp, swap)) = self.tone else {
            return y.iter().map(|v| to_i16(v * s.gain)).collect();
        };
        let step = 2.0 * std::f32::consts::PI * freq / s.rate as f32;
        y.iter()
            .flat_map(|v| {
                *phase = (*phase + step) % (2.0 * std::f32::consts::PI);
                let (a, t) = (to_i16(v * s.gain), to_i16(phase.sin() * amp * 32_767.0));
                if swap { [t, a] } else { [a, t] }
            })
            .collect()
    }

    /// `Ok(false)` when an abort arrived meanwhile.
    fn write(&mut self, c: &mut Card, samples: &[i16]) -> Result<bool, ()> {
        let mut at = 0;
        let mut last_reset = self.progress;
        while at < samples.len() {
            match c.write(&samples[at..]) {
                Ok(0) => {
                    self.check_dead();
                    // Some drivers miss an underrun and never ask for more.
                    if self.progress.elapsed() > Duration::from_millis(500) && last_reset.elapsed() > Duration::from_secs(1) {
                        last_reset = Instant::now();
                        c.reset();
                    }
                }
                Ok(n) => {
                    at += n;
                    self.alive();
                }
                Err(e) => {
                    self.error(e);
                    return Err(());
                }
            }
            match self.rx.try_recv() {
                Ok(Cmd::Abort) => return Ok(false),
                Err(TryRecvError::Disconnected) => return Err(()),
                _ => {}
            }
        }
        Ok(true)
    }

    /// Waits until everything has been heard. The library's own function for
    /// this blocks for ever when a sound server has stopped.
    fn drain(&self, c: &mut Card) {
        let limit = Instant::now() + DRAIN_LIMIT;
        // A short sound may not have filled the buffer enough to begin.
        c.begin();
        // A negative correction ends that much earlier.
        let early = (-self.cfg.out_delay).max(0) * i64::from(self.cfg.output.rate) / 1000;
        while c.left() > early {
            if Instant::now() > limit {
                (self.emit)(Event::Dead);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        c.stop();
    }
}

/// Sample rates a device accepts, among those worth trying.
pub fn rates(name: &str, capture: bool) -> Option<Vec<u32>> {
    const TRY: [u32; 17] = [
        8000, 10_000, 11_025, 12_000, 15_000, 16_000, 18_000, 20_000, 22_050, 24_000, 25_000, 30_000, 32_000, 36_000,
        40_000, 44_100, 48_000,
    ];
    if usrp::target(name).is_some() {
        return Some(vec![usrp::RATE]);
    }
    system::accepts(name, capture, &TRY)
}
