//! The sound card. One thread either records or plays, never both: a radio
//! channel is half duplex and many cheap cards cannot do it anyway.
use crate::{
    config::{Audio as Config, Stream},
    dsp::{to_i16, Block, Resampler, BLOCK, SILENT},
};
use alsa::{
    device_name::HintIter,
    pcm::{Access, Format, Frames, HwParams, State, PCM},
    Direction, ValueOr,
};
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError},
    time::{Duration, Instant},
};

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
    pub pcm: String,
}

/// Keeps the library from printing to the terminal; errors are returned to us
/// as well. Applies to the calling thread.
fn quiet() {
    unsafe extern "C" fn ignore(
        _: *const libc::c_char,
        _: libc::c_int,
        _: *const libc::c_char,
        _: libc::c_int,
        _: *const libc::c_char,
        _: *mut alsa_sys::__va_list_tag,
    ) {
    }
    // SAFETY: the handler has the required signature and touches nothing.
    unsafe { alsa_sys::snd_lib_error_set_local(Some(ignore)) };
}

pub fn devices(capture: bool) -> Vec<Device> {
    quiet();
    let dir = if capture { Direction::Capture } else { Direction::Playback };
    let mut out: Vec<Device> = Vec::new();
    for card in alsa::card::Iter::new().flatten() {
        let Ok(ctl) = alsa::Ctl::from_card(&card, true) else { continue };
        let name = ctl.card_info().ok().and_then(|i| i.get_name().map(str::to_owned).ok()).unwrap_or_default();
        for dev in alsa::ctl::DeviceIter::new(&ctl) {
            let Ok(info) = ctl.pcm_info(dev as u32, 0, dir) else { continue };
            let dname = info.get_name().unwrap_or("").to_owned();
            let (c, d) = (card.get_index(), dev);
            out.push(Device { name: format!("ALSA:{name}: {dname} (hw:{c},{d})"), pcm: format!("plughw:{c},{d}") });
        }
    }
    if let Ok(hints) = HintIter::new_str(None, "pcm") {
        for h in hints {
            let Some(n) = h.name else { continue };
            if !n.contains(':') && n != "null" && h.direction.is_none_or(|d| d == dir) {
                out.push(Device { name: format!("ALSA:{n}"), pcm: n });
            }
        }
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

/// ALSA name of a configured device.
fn find(name: &str, capture: bool) -> Option<String> {
    let plain = unescape(name);
    let list = devices(capture);
    let base = |n: &str| n.split(" (hw:").next().unwrap_or(n).to_lowercase();
    if let Some(d) = list
        .iter()
        .find(|d| d.name == name)
        .or_else(|| list.iter().find(|d| d.name == plain))
        // The card number may have changed since the file was written.
        .or_else(|| list.iter().find(|d| plain.contains(" (hw:") && base(&d.name) == base(&plain)))
    {
        return Some(d.pcm.clone());
    }
    let raw = match plain.split_once(':') {
        Some((api, rest)) if api.eq_ignore_ascii_case("ALSA") => rest.to_owned(),
        _ => plain,
    };
    (!raw.is_empty()).then_some(raw)
}

// ---- streams

struct Card {
    pcm: PCM,
    channels: usize,
}

fn open(s: &Stream, capture: bool, channels: u32) -> Result<Card, OpenError> {
    let what = if capture { "Input (capture)" } else { "Output (playback)" };
    if s.device.is_empty() {
        let e = if capture { "No audio input (capture) device specified." } else { "No audio output (playback) device specified" };
        return Err(OpenError::NotFound(e.into()));
    }
    let missing = || OpenError::NotFound(format!("{what} audio device not found: {}", s.device));
    let name = find(&s.device, capture).ok_or_else(missing)?;
    let dir = if capture { Direction::Capture } else { Direction::Playback };
    let pcm = PCM::new(&name, dir, true).map_err(|e| match e.errno() {
        libc::ENOENT | libc::ENODEV | libc::ENXIO => missing(),
        _ => OpenError::Failed(e.to_string()),
    })?;
    let failed = |e: alsa::Error| OpenError::Failed(e.to_string());
    {
        let hw = HwParams::any(&pcm).map_err(failed)?;
        hw.set_access(Access::RWInterleaved).map_err(failed)?;
        hw.set_format(Format::s16()).map_err(failed)?;
        hw.set_channels(channels).map_err(failed)?;
        hw.set_rate(s.rate, ValueOr::Nearest).map_err(failed)?;
        // Recording gets a generous buffer, it adds no delay there.
        let ms = if capture { 500 } else if s.latency_ms > 0 { s.latency_ms as u32 } else { 80 * s.factor as u32 };
        hw.set_period_time_near(20_000, ValueOr::Nearest).map_err(failed)?;
        hw.set_buffer_time_near(ms.max(60) * 1000, ValueOr::Nearest).map_err(failed)?;
        pcm.hw_params(&hw).map_err(failed)?;
    }
    if !capture {
        let (buffer, _) = pcm.get_params().map_err(failed)?;
        let sw = pcm.sw_params_current().map_err(failed)?;
        sw.set_start_threshold((buffer * 3 / 4).max(1) as Frames).map_err(failed)?;
        pcm.sw_params(&sw).map_err(failed)?;
    }
    Ok(Card { pcm, channels: channels as usize })
}

enum OpenError {
    NotFound(String),
    Failed(String),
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
            Err(OpenError::NotFound(e)) => {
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
            let Some(c) = &card else {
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
            match c.pcm.io_i16().and_then(|io| io.readi(&mut raw[fill..])) {
                Ok(0) => {}
                Ok(n) => {
                    fill += n;
                    self.alive();
                }
                Err(e) if e.errno() == libc::EAGAIN => {
                    let r = c.pcm.wait(Some(100));
                    if let Err(e) = r {
                        if c.pcm.try_recover(e, true).is_err() {
                            card = None;
                        }
                    }
                    if self.check_dead() {
                        // Opened again at once: some cards recover only so.
                        drop(card.take());
                        card = self.try_open(true, 1);
                        retry = Instant::now() + Duration::from_secs(3);
                        next_silent = Instant::now() + BLOCK_TIME;
                    }
                }
                Err(e) => {
                    self.error(if e.errno() == libc::EPIPE { "WARNING: Audio overflow".into() } else { e.to_string() });
                    if c.pcm.try_recover(e, true).and_then(|()| c.pcm.start()).is_err() {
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
                    let written = match &card {
                        Some(c) => self.write(c, &samples),
                        None => Err(()),
                    };
                    match written {
                        Ok(true) => {}
                        // Aborted while writing.
                        Ok(false) => {
                            if let Some(c) = &card {
                                let _ = c.pcm.drop();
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
                    if let Some(c) = &card {
                        self.drain(c);
                    }
                    let extra = self.cfg.out_delay.max(0) as u64;
                    std::thread::sleep(Duration::from_millis(extra));
                    (self.emit)(Event::Drained(id));
                    return Some(());
                }
                Ok(Cmd::Abort) => {
                    if let Some(c) = &card {
                        let _ = c.pcm.drop();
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
    fn write(&mut self, c: &Card, samples: &[i16]) -> Result<bool, ()> {
        let mut at = 0;
        let mut last_reset = self.progress;
        while at < samples.len() {
            match c.pcm.io_i16().and_then(|io| io.writei(&samples[at..])) {
                Ok(n) => {
                    at += n * c.channels;
                    self.alive();
                }
                Err(e) if e.errno() == libc::EAGAIN => {
                    if c.pcm.wait(Some(50)).is_err() {
                        let _ = c.pcm.prepare();
                    }
                    self.check_dead();
                    // Some drivers miss an underrun and never ask for more.
                    if self.progress.elapsed() > Duration::from_millis(500) && last_reset.elapsed() > Duration::from_secs(1) {
                        last_reset = Instant::now();
                        let _ = c.pcm.drop();
                        let _ = c.pcm.prepare();
                    }
                }
                Err(e) => {
                    let text = e.to_string();
                    if c.pcm.try_recover(e, true).is_err() {
                        self.error(text);
                        return Err(());
                    }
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
    fn drain(&self, c: &Card) {
        let limit = Instant::now() + DRAIN_LIMIT;
        // A short sound may not have filled the buffer enough to begin.
        if c.pcm.state() == State::Prepared {
            let _ = c.pcm.start();
        }
        // A negative correction ends that much earlier.
        let early = (-self.cfg.out_delay).max(0) * i64::from(self.cfg.output.rate) / 1000;
        while c.pcm.state() == State::Running && c.pcm.delay().is_ok_and(|n| n > early as Frames) {
            if Instant::now() > limit {
                (self.emit)(Event::Dead);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = c.pcm.drop();
    }
}

/// Sample rates a device accepts, among those worth trying.
pub fn rates(name: &str, capture: bool) -> Option<Vec<u32>> {
    const TRY: [u32; 17] = [
        8000, 10_000, 11_025, 12_000, 15_000, 16_000, 18_000, 20_000, 22_050, 24_000, 25_000, 30_000, 32_000, 36_000,
        40_000, 44_100, 48_000,
    ];
    let pcm = find(name, capture)?;
    // Ask the hardware itself, not the converting layer above it.
    let pcm = pcm.strip_prefix("plug").filter(|p| p.starts_with("hw:")).unwrap_or(&pcm).to_owned();
    let dir = if capture { Direction::Capture } else { Direction::Playback };
    let pcm = PCM::new(&pcm, dir, true).ok()?;
    let hw = HwParams::any(&pcm).ok()?;
    Some(TRY.into_iter().filter(|r| hw.test_rate(*r).is_ok()).collect())
}
