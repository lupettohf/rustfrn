//! Half duplex voice: carrier detection, transmission to the server and
//! everything that is played to the radio.
use crate::{
    audio::{self, Cmd},
    core::Core,
    dsp::{peak, to_i16, Block, Chain, BLOCK, SILENT},
    dtmf,
    files::{person_args, Recording},
    lists::Person,
    net::{flag, SHORT},
    sounds::{self, Clip, Sound},
};
use frn_common::gsm;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// The server tells when a speaker has finished; a stall of the network does
/// not end an over. This is only for a server that never tells.
const RX_GAP: Duration = Duration::from_secs(10);
const MAX_JOBS: usize = 50;
/// A browser may be this far ahead with its sound.
const MAX_AHEAD: usize = 75;
/// A browser that sends nothing for this long has stopped talking.
const BROWSER_GAP: Duration = Duration::from_secs(2);
/// No answer to a request for this long while the server is idle: refused.
const REFUSED: Duration = Duration::from_millis(1500);
/// After `PttMaxTime` the server must be quiet for this long.
const PTT_REST: Duration = Duration::from_secs(10);

/// Decides from the raw wire state when a carrier begins and ends.
pub struct Carrier {
    pub on: bool,
    raw_on: Option<Instant>,
    raw_off: Option<Instant>,
    first: bool,
    /// False after a refusal until the wire has been off once: a squelch that
    /// stays open must not ask again and again.
    armed: bool,
    ignore_until: Instant,
}

impl Carrier {
    fn new(now: Instant) -> Self {
        Self { on: false, raw_on: None, raw_off: None, first: true, armed: true, ignore_until: now }
    }
    /// Returns the new state when it changes.
    fn update(&mut self, mut raw: bool, now: Instant, catch: u64, lost: u64, init: u64) -> Option<bool> {
        if !self.armed {
            self.armed = !raw;
            raw = false;
        }
        raw &= now >= self.ignore_until;
        if raw {
            self.raw_off = None;
            let since = *self.raw_on.get_or_insert(now);
            let need = if self.first { init.max(catch) } else { catch };
            if !self.on && now - since >= Duration::from_millis(need) {
                self.on = true;
                self.first = false;
                return Some(true);
            }
        } else {
            self.raw_on = None;
            let since = *self.raw_off.get_or_insert(now);
            if self.on && now - since >= Duration::from_millis(lost) {
                self.on = false;
                return Some(false);
            }
        }
        None
    }
    fn reset(&mut self, now: Instant, settle: u64, armed: bool) {
        *self = Self { first: self.first, armed, ignore_until: now + Duration::from_millis(settle), ..Self::new(now) };
    }
}

struct Tx {
    /// The browser that talks, instead of the radio.
    from: Option<u64>,
    /// When it last sent sound.
    fed: Instant,
    /// Blocks at the front of the queue that are not from the browser.
    clip: usize,
    approved: bool,
    /// The carrier is gone, only buffered sound is left.
    ending: bool,
    queue: VecDeque<Block>,
    due: Instant,
    enc: gsm::Encoder,
    chain: Chain,
    started: Instant,
    blocks: u32,
    rec: Option<Recording>,
}

struct Rx {
    queue: VecDeque<Block>,
    dec: gsm::Decoder,
    chain: Chain,
    who: Person,
    ended: bool,
    /// Time covered by the sound received or skipped so far, for `RxAlign`.
    covered: Duration,
    /// Late blocks still to be skipped.
    skip: u32,
    last: Instant,
    started: Instant,
    blocks: u32,
    rec: Option<Recording>,
}

/// The voice of a browser on its way to the radio.
struct Relay {
    queue: VecDeque<Block>,
    chain: Chain,
    ended: bool,
}

struct Play {
    id: u64,
    /// Silent blocks sent first, while the other radio opens its squelch.
    lead: usize,
    clips: VecDeque<Clip>,
    current: Option<(VecDeque<Block>, bool)>,
    external: bool,
    had_voice: bool,
    starved: bool,
    finishing: bool,
}

pub struct Voice {
    pub carrier: Carrier,
    /// Carrier switched by the `carrieron` command.
    pub ctrl: bool,
    history: VecDeque<Block>,
    tx: Option<Tx>,
    /// Sound to play once the radio user stops talking to nobody.
    on_release: Option<Sound>,
    /// The carrier was there when a transmission was refused or cut off.
    refused: bool,
    retry_at: Option<Instant>,
    rx: Option<Rx>,
    relay: Option<Relay>,
    play: Option<Play>,
    play_id: u64,
    pub jobs: VecDeque<Clip>,
    jobs_after: Instant,
    deferred: Option<dtmf::Command>,
    pub last_activity: Instant,
    pub level: f32,
    /// Last error of the sound card, which is repeated every 30 seconds.
    problem: Option<(String, Instant)>,
    /// Since when the transmitter is on without a pause of a second.
    keyed: Option<Instant>,
    released: Option<Instant>,
    /// Since when the sound card owes us an answer.
    asked: Option<Instant>,
    /// The transmitter was on for too long: last sound since then.
    overrun: Option<Instant>,
    /// For the browsers, who hear the server also in that time.
    spare: gsm::Decoder,
}

impl Voice {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            carrier: Carrier::new(now),
            ctrl: false,
            history: VecDeque::new(),
            tx: None,
            on_release: None,
            refused: false,
            retry_at: None,
            rx: None,
            relay: None,
            play: None,
            play_id: 0,
            jobs: VecDeque::new(),
            jobs_after: now,
            deferred: None,
            last_activity: now,
            level: 0.0,
            problem: None,
            keyed: None,
            released: None,
            asked: None,
            overrun: None,
            spare: gsm::Decoder::new(),
        }
    }
    /// Drops everything that waits to be played.
    pub fn silence(&mut self) {
        self.jobs.clear();
        if let Some(p) = &mut self.play {
            p.clips.clear();
            p.current = None;
        }
        if let Some(r) = &mut self.rx {
            r.queue.clear();
            r.ended = true;
        }
        self.relay = None;
    }
    /// The browser that is talking.
    pub fn talker(&self) -> Option<u64> {
        self.tx.as_ref()?.from
    }
    pub fn transmitting(&self) -> bool {
        self.tx.is_some()
    }
    pub fn receiving(&self) -> Option<&Person> {
        self.rx.as_ref().map(|r| &r.who)
    }
    pub fn forget_problem(&mut self) {
        self.problem = None;
    }
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_ref().filter(|(_, t)| t.elapsed() < Duration::from_secs(35)).map(|(e, _)| e.as_str())
    }
    /// How long the current transmission has lasted.
    pub fn over_secs(&self) -> Option<u64> {
        let since = self.tx.as_ref().map(|t| t.started).or(self.rx.as_ref().map(|r| r.started));
        since.map(|t| t.elapsed().as_secs())
    }
    /// Blocks of sound waiting to be sent or played.
    pub fn buffered(&self) -> usize {
        self.tx.as_ref().map_or(0, |t| t.queue.len()) + self.rx.as_ref().map_or(0, |r| r.queue.len())
    }
    /// Nothing is going on in either direction.
    pub fn idle(&self) -> bool {
        self.tx.is_none() && self.rx.is_none() && self.play.is_none() && self.jobs.is_empty() && !self.carrier.on
    }
}

fn blocks_of(ms: u64) -> usize {
    (ms as usize + 20) / 40
}

impl Core {
    pub fn audio_event(&mut self, e: audio::Event) {
        match e {
            audio::Event::Captured(b) => self.captured(&b),
            audio::Event::Need(id) => {
                // A late answer about an earlier player tells nothing about this one.
                if let Some(p) = self.voice.play.as_mut().filter(|p| p.id == id) {
                    self.voice.asked = None;
                    p.starved = false;
                    self.feed();
                }
            }
            audio::Event::Drained(id) => {
                if self.voice.play.as_ref().is_some_and(|p| p.id == id) {
                    self.voice.asked = None;
                    self.play_ended();
                }
            }
            audio::Event::Error(e) => {
                self.voice.problem = Some((e.clone(), Instant::now()));
                if self.cfg.system.log.audio_errors {
                    let e = if e.starts_with("WARNING") || e.starts_with("No audio") { e } else { format!("ERROR: AUDIO: {e}") };
                    self.log.log(&e);
                }
            }
            audio::Event::Dead => {
                self.log.log("FATAL: Audio is not responding: check your sound card or power supply");
                self.audio_script(self.cfg.audio.dead_script.clone());
            }
            audio::Event::NotFound => {
                let guard = Duration::from_millis(self.cfg.audio.not_found_guard);
                if self.last_not_found.is_none_or(|t| t.elapsed() > guard) {
                    self.last_not_found = Some(Instant::now());
                    self.audio_script(self.cfg.audio.not_found_script.clone());
                }
            }
        }
    }

    fn audio_script(&self, script: Option<std::path::PathBuf>) {
        if let Some(s) = script {
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            let command = std::env::args().nth(1).unwrap_or_default();
            self.exec(&s, &[Self::pid(), exe, command, self.config_path()]);
        }
    }

    // ---- radio to server

    fn raw_cos(&mut self, level: f32) -> bool {
        if !self.cos_enabled {
            return false;
        }
        let ctrl = self.voice.ctrl;
        match &mut self.wires.cos {
            Some(w) => match w.vox() {
                Some(n) => level >= n,
                None if w.is_ctrl() => ctrl,
                None => w.get(),
            },
            None => ctrl,
        }
    }

    fn captured(&mut self, b: &Block) {
        let now = Instant::now();
        let level = peak(b);
        self.voice.level = level;
        self.decode_dtmf(b, now);
        if self.voice.play.is_some() {
            return;
        }
        self.amplitude.send(if self.voice.carrier.on { 'C' } else { 'B' }, level);
        let raw = self.raw_cos(level);
        let r = &self.cfg.radio;
        let change = self.voice.carrier.update(raw, now, r.catch_time, r.lost_time, r.init_protect);
        let after_approval = self.cfg.audio.after_approval;
        let v = &mut self.voice;
        match &mut v.tx {
            Some(t) if !t.ending && t.from.is_none() => {
                if t.approved || !after_approval {
                    let mut b = *b;
                    t.chain.run(&mut b);
                    t.queue.push_back(b);
                    let max = blocks_of(self.cfg.audio.max_time);
                    while max > 0 && t.queue.len() > max.max(10) {
                        t.queue.pop_front();
                    }
                }
            }
            _ => {
                v.history.push_back(*b);
                // Sound since the squelch opened is kept until it is certain
                // that this is a carrier.
                let pending = v.carrier.raw_on.map_or(0, |t| (now - t).as_millis() as usize / 40 + 1);
                let keep = blocks_of(self.cfg.audio.precaptured) + if v.carrier.on { 1 } else { pending.min(1500) };
                while v.history.len() > keep {
                    v.history.pop_front();
                }
            }
        }
        // While a browser talks, the others hear that one, and the radio gets
        // its turn when it has finished.
        if self.voice.talker().is_some() {
            return;
        }
        // The beginning was kept until it was certain that this is a carrier.
        if change == Some(true) && !self.voice.history.is_empty() {
            self.voice.history.iter().for_each(|b| self.browsers.hear(b, None));
        } else if self.voice.carrier.on {
            self.browsers.hear(b, None);
        }
        match change {
            Some(true) => self.carrier_on(),
            Some(false) => self.carrier_off(),
            None => {}
        }
    }

    fn carrier_on(&mut self) {
        if self.cfg.system.log.carrier {
            self.log.log("Carrier ON");
        }
        // Keyed again before everything was sent: the transmission goes on.
        let v = &mut self.voice;
        if let Some(t) = v.tx.as_mut().filter(|t| t.ending) {
            t.ending = false;
            let chain = &mut t.chain;
            t.queue.extend(v.history.drain(..).map(|mut b| {
                chain.run(&mut b);
                b
            }));
            return;
        }
        if self.net.online() {
            self.request_tx(None);
        } else {
            self.voice.on_release = Some(Sound::NoConnection);
        }
    }

    fn request_tx(&mut self, from: Option<u64>) {
        let now = Instant::now();
        self.voice.on_release = None;
        self.voice.retry_at = None;
        self.dtmf.clear();
        let mut chain = Chain::new(&self.cfg.audio.input);
        let mut queue = VecDeque::new();
        queue.extend(self.clip(Sound::ServerBot, None).into_iter().flat_map(|c| c.blocks).take(125));
        if !self.cfg.audio.after_approval && from.is_none() {
            queue.extend(self.voice.history.drain(..).map(|mut b| {
                chain.run(&mut b);
                b
            }));
        }
        self.voice.history.clear();
        self.send(b"TX0\r\n".to_vec());
        if !self.net.online() {
            return;
        }
        if self.cfg.system.log.tx {
            self.log.log("TX is requested");
        }
        self.voice.tx = Some(Tx {
            from,
            fed: now,
            clip: queue.len(),
            approved: false,
            ending: false,
            queue,
            due: now + Duration::from_millis(self.cfg.server.tx_start_gap),
            enc: gsm::Encoder::new(),
            chain,
            started: now,
            blocks: 0,
            rec: None,
        });
    }

    pub fn tx_approved(&mut self) {
        let Some(t) = &mut self.voice.tx else {
            // Too late, we have stopped already.
            return self.send(b"RX0\r\n".to_vec());
        };
        if std::mem::replace(&mut t.approved, true) {
            return;
        }
        if self.cfg.system.log.tx {
            self.log.log("TX is approved and started");
        }
        let from = t.from;
        self.set_wires(|w| w.light_on = true);
        if let Some(id) = from {
            self.browsers.tell(id, "on", None);
            self.start_relay();
        }
        self.hook("TXSTART", &self.myself(), 0);
        let r = &self.cfg.recorder;
        if r.enabled && r.from_radio {
            let rec = self.new_recording('R');
            if let Some(t) = &mut self.voice.tx {
                t.rec = rec;
            }
        }
    }

    fn carrier_off(&mut self) {
        if self.cfg.system.log.carrier {
            self.log.log("Carrier OFF");
        }
        self.voice.retry_at = None;
        if self.voice.tx.is_some() {
            self.end_tx();
        } else if let Some(s) = self.voice.on_release.take() {
            self.queue_sound(s);
        }
    }

    /// Only buffered sound and the sound for the end are left to send.
    fn end_tx(&mut self) {
        let eot = self.clip(Sound::ServerEot, None);
        if let Some(t) = &mut self.voice.tx {
            t.ending = true;
            t.queue.extend(eot.into_iter().flat_map(|c| c.blocks).take(125));
        }
    }

    /// Sends buffered sound at the pace of real time.
    fn tx_tick(&mut self, now: Instant) {
        let short = self.net.has(flag::SHORT_FRAMES);
        let per_frame = if short { 1 } else { 5 };
        while let Some(t) = &mut self.voice.tx {
            if now < t.due {
                return;
            }
            if t.queue.is_empty() && t.ending {
                return self.tx_finished();
            }
            if t.queue.len() < per_frame && !t.ending {
                return;
            }
            let mut frame = if short { b"TX8\r\n".to_vec() } else { b"TX1\r\n".to_vec() };
            for _ in 0..per_frame {
                let b = t.queue.pop_front().unwrap_or(SILENT);
                t.clip = t.clip.saturating_sub(1);
                if t.from.is_some() {
                    self.browsers.hear(&b, t.from);
                    if let Some(r) = &mut self.voice.relay {
                        let mut b = b;
                        r.chain.run(&mut b);
                        r.queue.push_back(b);
                        if r.queue.len() > blocks_of(self.cfg.audio.buffer_limit) {
                            r.queue.pop_front();
                        }
                    }
                }
                let pcm: [i16; BLOCK] = std::array::from_fn(|i| to_i16(b[i]));
                frame.extend(t.enc.encode_block(&pcm));
                t.blocks += 1;
                if let Some(r) = &mut t.rec {
                    let _ = r.write(&b);
                }
            }
            let full = t.rec.as_ref().is_some_and(Recording::full);
            let step = Duration::from_millis(40 * per_frame as u64);
            t.due = if now - t.due > step { now + step } else { t.due + step };
            if full {
                let old = t.rec.take();
                self.finish_recording(old, 'R', &self.myself());
                let rec = self.new_recording('R');
                if let Some(t) = &mut self.voice.tx {
                    t.rec = rec;
                }
            }
            self.send(frame);
            if self.voice.relay.is_some() {
                self.poke();
            }
        }
    }

    // ---- browser to server and radio

    /// Whether the browser may talk at once, or has to wait for the server.
    pub fn browser_talk(&mut self, id: u64) -> Result<bool, &'static str> {
        if let Some(t) = self.voice.tx.as_mut().filter(|t| t.from == Some(id)) {
            // Pressed again before everything was sent: the transmission goes on.
            if std::mem::take(&mut t.ending) {
                t.clip = t.queue.len();
            }
            t.fed = Instant::now();
            return Ok(t.approved);
        }
        if !self.net.online() {
            return Err("The client is not connected.");
        }
        if self.voice.tx.is_some() || self.voice.rx.is_some() || self.voice.carrier.on {
            return Err("Somebody else is talking.");
        }
        self.request_tx(Some(id));
        if self.voice.tx.is_none() {
            return Err("The connection to the server is lost.");
        }
        self.open_relay();
        Ok(false)
    }

    /// Everybody in the room is heard on the radio, so a browser is too.
    /// Without a transmitter the talker would only hear an echo. The end of
    /// the voice before is still played.
    fn open_relay(&mut self) {
        if self.ptt_enabled && self.wires.ptt.is_some() && self.voice.overrun.is_none() {
            let chain = Chain::new(&self.cfg.audio.output);
            self.voice.relay.get_or_insert(Relay { queue: VecDeque::new(), chain, ended: false });
        }
    }

    pub fn browser_sound(&mut self, id: u64, b: Block) {
        if let Some(t) = self.voice.tx.as_mut().filter(|t| t.from == Some(id) && !t.ending) {
            t.fed = Instant::now();
            t.queue.push_back(b);
            if t.queue.len() > MAX_AHEAD + t.clip {
                t.queue.remove(t.clip);
            }
        }
    }

    pub fn browser_end(&mut self, id: u64) {
        if self.voice.tx.as_ref().is_none_or(|t| t.from != Some(id) || t.ending) {
            return;
        }
        self.end_tx();
    }

    /// A page that was closed or lost its connection does not say so.
    fn watch_browser(&mut self, now: Instant) {
        if let Some((id, fed)) = self.voice.tx.as_ref().and_then(|t| Some((t.from?, t.fed))) {
            if now.saturating_duration_since(fed) > BROWSER_GAP || !self.browsers.has(id) {
                self.browser_end(id);
            }
        }
    }

    /// Plays the voice to the radio, before anything else that waits.
    fn start_relay(&mut self) {
        self.open_relay();
        let Some(r) = &mut self.voice.relay else { return };
        r.ended = false;
        self.stop_clip();
        if self.voice.play.is_none() {
            self.start_play(VecDeque::new());
        }
    }

    /// The end of a transmission from a browser, which hears no sounds about it.
    fn browser_done(&mut self, id: u64, why: Option<&str>) {
        self.browsers.tell(id, "off", why);
        if self.voice.carrier.on {
            self.voice.retry_at = Some(Instant::now());
        }
    }

    /// Who lets go while others speak may key again right after them.
    fn watch_refused(&mut self) {
        let vox = self.wires.cos.as_ref().is_some_and(|w| w.vox().is_some());
        if self.voice.refused && self.voice.play.is_some() && !vox && !self.raw_cos(0.0) {
            self.voice.refused = false;
        }
    }

    fn tx_finished(&mut self) {
        let Some(t) = self.voice.tx.take() else { return };
        self.send(b"RX0\r\n".to_vec());
        self.voice.jobs_after = Instant::now() + Duration::from_millis(self.cfg.radio.courtesy_delay);
        let (from, approved) = (t.from, t.approved);
        if approved && self.cfg.system.log.tx {
            self.log.log(&format!("TX is stopped{}", self.timing(t.started.elapsed(), t.blocks)));
        }
        self.tx_closed(t);
        if let Some(id) = from {
            return self.browser_done(id, None);
        }
        if !approved {
            return self.queue_sound(Sound::Reject);
        }
        let empty = self.net.list_mode() != flag::NOLIST
            && self.net.count <= 1
            && self.cfg.sounds.list[Sound::CourtesyEmptyNet as usize].1;
        self.queue_sound(if empty { Sound::CourtesyEmptyNet } else { Sound::Courtesy });
    }

    /// What every end of a transmission has in common.
    fn tx_closed(&mut self, t: Tx) {
        self.set_wires(|w| w.light_on = false);
        self.voice.last_activity = Instant::now();
        if t.from.is_some() {
            match &mut self.voice.relay {
                // Refused, but the voice before is still being played.
                Some(r) if t.approved || r.ended => r.ended = true,
                r => *r = None,
            }
            self.poke();
        }
        if t.approved {
            let me = self.myself();
            self.hook("TXSTOP", &me, t.blocks.saturating_mul(40));
            self.finish_recording(t.rec, 'R', &me);
        }
    }

    /// The server or the network ended our transmission.
    fn tx_broken(&mut self, text: &str, sound: Sound) {
        let Some(t) = self.voice.tx.take() else { return };
        if self.cfg.system.log.tx && !text.is_empty() {
            self.log.log(&format!("{text}{}", if t.approved { self.timing(t.started.elapsed(), t.blocks) } else { String::new() }));
        }
        let (from, approved) = (t.from, t.approved);
        self.tx_closed(t);
        if let Some(id) = from {
            let why = match sound {
                Sound::Error => "The connection to the server is lost.",
                _ if approved => "The server has ended the transmission.",
                _ => "The server does not let this station talk now.",
            };
            return self.browser_done(id, Some(why));
        }
        if self.voice.carrier.on {
            self.voice.refused = true;
            self.voice.on_release = Some(sound);
        } else {
            self.queue_sound(sound);
        }
    }

    pub fn server_idle(&mut self) {
        if let Some(r) = &mut self.voice.rx {
            r.ended = true;
            self.poke();
        }
        if self.voice.tx.as_ref().is_some_and(|t| t.approved) {
            self.tx_broken("TX have been aborted by server", Sound::Reject);
            self.send(b"RX0\r\n".to_vec());
        } else if self.voice.tx.as_ref().is_some_and(|t| t.started.elapsed() > REFUSED) {
            // An approval comes at once, while the server says every half
            // second that nobody is speaking.
            let radio = self.voice.talker().is_none();
            self.tx_broken("TX is rejected", Sound::Reject);
            if radio {
                self.ask_again();
            }
        }
    }

    fn ask_again(&mut self) {
        self.voice.retry_at = self.cfg.radio.retry_on_reject.map(|ms| Instant::now() + Duration::from_millis(ms));
    }

    /// The connection is gone.
    pub fn link_lost(&mut self) {
        self.tx_broken("", Sound::Error);
        if let Some(r) = &mut self.voice.rx {
            r.ended = true;
            self.poke();
        }
    }

    // ---- server to radio

    pub fn sound(&mut self, who: Person, data: &[u8]) {
        if let Some(t) = &self.voice.tx {
            let text = if t.approved { "TX have been aborted by server" } else { "TX is rejected" };
            let radio = t.from.is_none();
            if t.approved {
                self.send(b"RX0\r\n".to_vec());
            }
            self.tx_broken(text, Sound::Reject);
            self.voice.on_release = None;
            if radio {
                self.ask_again();
                let reject = self.clip(Sound::Reject, None);
                self.voice.jobs.clear();
                self.voice.jobs.extend(reject);
            }
        }
        if self.no_sound.contains(&who.id) {
            return;
        }
        if let Some(t) = &mut self.voice.overrun {
            *t = Instant::now();
            for c in data.chunks_exact(SHORT) {
                let Ok(c) = c.try_into() else { continue };
                let pcm = self.voice.spare.decode_block(c);
                self.browsers.hear(&std::array::from_fn(|i| f32::from(pcm[i])), None);
            }
            return;
        }
        if self.voice.rx.as_ref().is_some_and(|r| r.who != who) {
            self.rx_finished();
        }
        if self.voice.rx.is_none() {
            self.rx_start(who);
        }
        let limit = blocks_of(self.cfg.audio.buffer_limit);
        let align = self.cfg.server.rx_align.map(Duration::from_millis);
        let mut skipped = None;
        let Some(r) = &mut self.voice.rx else { return };
        r.last = Instant::now();
        r.ended = false;
        let late = r.started.elapsed().saturating_sub(r.covered);
        if r.skip == 0 && align.is_some_and(|a| late >= a) {
            r.skip = (late.as_millis() / 40) as u32;
            r.covered += Duration::from_millis(40) * r.skip;
            skipped = Some(r.skip * 40);
        }
        let skip = r.skip > 0;
        let blocks = (data.len() / SHORT) as u32;
        if skip {
            r.skip = r.skip.saturating_sub(blocks);
        } else {
            r.covered += Duration::from_millis(40) * blocks;
        }
        for c in data.chunks_exact(SHORT) {
            let Ok(c) = c.try_into() else { continue };
            let pcm = r.dec.decode_block(c);
            let mut b: Block = std::array::from_fn(|i| f32::from(pcm[i]));
            self.browsers.hear(&b, None);
            r.chain.run(&mut b);
            if let Some(rec) = &mut r.rec {
                let _ = rec.write(&b);
            }
            if !skip {
                r.queue.push_back(b);
            }
            r.blocks += 1;
        }
        let over = r.queue.len().saturating_sub(limit);
        if over > 0 {
            let drop = over.next_multiple_of(5).min(r.queue.len());
            r.queue.drain(..drop);
        }
        if r.rec.as_ref().is_some_and(Recording::full) {
            let (old, who) = (r.rec.take(), r.who.clone());
            self.finish_recording(old, 'S', &who);
            let rec = self.new_recording('S');
            if let Some(r) = &mut self.voice.rx {
                r.rec = rec;
            }
        }
        if let Some(ms) = skipped {
            self.log.log(&format!("PROTO: RX time align: skipped audio: {ms}"));
        }
        if over > 0 && self.cfg.system.log.audio_errors {
            self.log.log(&format!("Skipped play audio: {}", over.next_multiple_of(5) * 40));
        }
        self.poke();
    }

    fn rx_start(&mut self, who: Person) {
        let now = Instant::now();
        self.stop_clip();
        if self.cfg.system.log.rx {
            self.log.log(&format!("RX is started: {}", self.shown(&who)));
        }
        self.hook("RXSTART", &who, 0);
        let c = &self.cfg.recorder;
        let rec = if c.enabled && c.from_server { self.new_recording('S') } else { None };
        self.voice.rx = Some(Rx {
            queue: VecDeque::new(),
            dec: gsm::Decoder::new(),
            chain: Chain::new(&self.cfg.audio.output),
            who,
            ended: false,
            covered: Duration::ZERO,
            skip: 0,
            last: now,
            started: now,
            blocks: 0,
            rec,
        });
        if self.voice.play.is_none() {
            let bot = self.clip(Sound::RadioBot, None);
            let clips = self.voice.jobs.drain(..).chain(bot).collect();
            self.start_play(clips);
        }
    }

    /// The voice has priority over anything else being played.
    fn stop_clip(&mut self) {
        if self.voice.play.as_ref().is_some_and(|p| !p.had_voice) {
            self.clip_ended();
            self.audio.send(Cmd::Abort);
            self.voice.play = None;
        }
    }

    fn rx_finished(&mut self) {
        let Some(r) = self.voice.rx.take() else { return };
        if self.cfg.system.log.rx {
            self.log.log(&format!("RX is stopped{}", self.timing(r.last - r.started, r.blocks)));
        }
        if u64::from(r.blocks) * 40 >= self.cfg.informer.silence_time {
            self.voice.last_activity = Instant::now();
        }
        self.hook("RXSTOP", &r.who, r.blocks.saturating_mul(40));
        self.finish_recording(r.rec, 'S', &r.who);
        let id = if r.who.id.is_empty() { "-" } else { &r.who.id };
        let file = self.roger_table.roger_sound(id);
        let roger = self.clip(Sound::Roger, file);
        // Speakers may change faster than their roger sounds can be played.
        if let Some(p) = self.voice.play.as_mut().filter(|p| p.clips.len() < 3) {
            p.clips.extend(roger);
        }
    }

    // ---- playing

    fn clip(&self, s: Sound, file: Option<String>) -> Option<Clip> {
        sounds::clip(&self.cfg, s, file, |e| self.log.error(&e))
    }
    /// Lets the radio send a short sound, to check it by ear.
    pub fn test_sound(&mut self) -> Result<(), &'static str> {
        if self.voice.play.is_some() || self.voice.tx.is_some() || !self.voice.jobs.is_empty() {
            return Err("The radio is in use at the moment.");
        }
        self.voice.jobs.push_back(sounds::test_clip());
        Ok(())
    }
    pub fn queue_sound(&mut self, s: Sound) {
        self.queue_sound_file(s, None);
    }
    pub fn queue_sound_file(&mut self, s: Sound, file: Option<String>) {
        if self.voice.jobs.len() < MAX_JOBS {
            let c = self.clip(s, file);
            self.voice.jobs.extend(c);
        }
    }

    fn start_play(&mut self, clips: VecDeque<Clip>) {
        self.voice.play_id += 1;
        let id = self.voice.play_id;
        // Voice arrives in pieces of 200 ms; two blocks of reserve keep small
        // delays in the network from tearing holes into it.
        let reserve = if self.voice.rx.is_some() || self.voice.relay.is_some() { 2 } else { 0 };
        self.voice.play = Some(Play {
            id,
            lead: (self.cfg.radio.ctcss_wake as usize).div_ceil(40).max(reserve),
            clips,
            current: None,
            external: false,
            had_voice: false,
            starved: false,
            finishing: false,
        });
        if self.ptt_enabled {
            self.set_wires(|w| w.ptt_on = true);
        }
        self.voice.keyed.get_or_insert_with(Instant::now);
        self.voice.asked = Some(Instant::now());
        self.audio.send(Cmd::Play(id));
    }

    /// Continues a player that ran out of sound.
    fn poke(&mut self) {
        if let Some(p) = &mut self.voice.play {
            if std::mem::take(&mut p.starved) {
                self.feed();
            }
        }
    }

    fn clip_ended(&mut self) {
        let logs = &self.cfg.system.log;
        let Some(p) = &mut self.voice.play else { return };
        if let Some((_, external)) = p.current.take() {
            if external && logs.external_sound && !p.clips.front().is_some_and(|c| c.external) {
                self.log.log("External sound is stopped");
            }
            if !external && logs.control_sound {
                self.log.log("Service sound is stopped");
            }
        }
    }

    fn feed(&mut self) {
        let n = self.cfg.audio.output.factor;
        loop {
            let Some(p) = &mut self.voice.play else { return };
            if p.finishing {
                return;
            }
            let mut out: Vec<Block> = Vec::with_capacity(n);
            let mut letter = 'P';
            if p.lead > 0 {
                let k = p.lead.min(n);
                p.lead -= k;
                out.resize(k, SILENT);
            } else if let Some((b, _)) = &mut p.current {
                out.extend(b.drain(..n.min(b.len())));
                if out.is_empty() {
                    self.clip_ended();
                    continue;
                }
            } else if let Some(c) = p.clips.pop_front() {
                let logs = &self.cfg.system.log;
                p.external = c.external;
                p.current = Some((c.blocks.into(), c.external));
                if c.external && logs.external_sound {
                    self.log.log(&format!("External sound is started: {}", c.label));
                } else if !c.external && logs.control_sound {
                    self.log.log(&format!("Service sound is started: {}", c.label));
                }
                continue;
            } else if let Some(r) = &mut self.voice.relay {
                p.had_voice = true;
                letter = 'R';
                out.extend(r.queue.drain(..n.min(r.queue.len())));
                if out.is_empty() {
                    if r.ended {
                        self.voice.relay = None;
                        continue;
                    }
                    p.starved = true;
                    return;
                }
            } else if let Some(r) = &mut self.voice.rx {
                p.had_voice = true;
                letter = 'R';
                let over = r.ended || r.last.elapsed() > RX_GAP;
                out.extend(r.queue.drain(..n.min(r.queue.len())));
                if out.is_empty() {
                    if over {
                        self.rx_finished();
                        continue;
                    }
                    p.starved = true;
                    return;
                }
                if self.cfg.radio.rx_carrier_detection && self.voice_barge_in() {
                    return;
                }
            } else if let Some(c) = self.voice.jobs.pop_front() {
                p.clips.push_back(c);
                continue;
            } else {
                p.finishing = true;
                self.voice.asked = Some(Instant::now());
                self.audio.send(Cmd::Finish);
                return;
            }
            self.amplitude.send(letter, out.iter().map(|b| peak(b)).fold(0.0, f32::max));
            self.voice.asked = Some(Instant::now());
            self.audio.send(Cmd::Blocks(out));
            return;
        }
    }

    /// With `RxCarrierDetection` the radio user may interrupt the server.
    fn voice_barge_in(&mut self) -> bool {
        // A sound level cannot be measured while playing.
        if self.wires.cos.as_ref().is_some_and(|w| w.vox().is_some()) || !self.raw_cos(0.0) {
            return false;
        }
        self.rx_finished();
        self.audio.send(Cmd::Abort);
        self.play_ended();
        true
    }

    fn play_ended(&mut self) {
        let Some(p) = self.voice.play.take() else { return };
        self.set_wires(|w| w.ptt_on = false);
        let now = Instant::now();
        self.voice.history.clear();
        self.voice.on_release = None;
        self.voice.carrier.reset(now, self.cfg.radio.settling, !(p.had_voice && self.voice.refused));
        self.voice.refused = false;
        if self.voice.rx.is_some() || self.voice.relay.is_some() {
            // Somebody began to speak while the last sound was fading out.
            self.start_play(VecDeque::new());
        }
    }

    /// Ends everything, before the sound card is opened anew.
    pub fn stop_voice(&mut self) {
        self.finish_recordings();
        self.voice.rx = None;
        self.voice.relay = None;
        if self.voice.play.take().is_some() {
            self.set_wires(|w| w.ptt_on = false);
        }
        self.voice.jobs.clear();
        self.voice.carrier.reset(Instant::now(), 0, true);
    }

    pub fn finish_recordings(&mut self) {
        if let Some(t) = &mut self.voice.tx {
            t.ending = true;
            t.queue.clear();
            self.tx_finished();
        }
        if let Some(r) = &mut self.voice.rx {
            let (rec, who) = (r.rec.take(), r.who.clone());
            self.finish_recording(rec, 'S', &who);
        }
    }

    /// Switches the transmitter off once it has been on for too long, whatever
    /// the server sends.
    fn limit_ptt(&mut self, now: Instant) {
        let v = &mut self.voice;
        if v.overrun.is_some_and(|t| now - t > PTT_REST) {
            v.overrun = None;
        }
        if v.play.is_some() {
            v.released = None;
        } else if now - *v.released.get_or_insert(now) > Duration::from_secs(1) {
            v.keyed = None;
        }
        if v.keyed.is_none_or(|t| now - t < Duration::from_secs(self.cfg.radio.ptt_max)) {
            return;
        }
        v.silence();
        v.overrun = Some(now);
        v.keyed = None;
        self.log.error(&format!("PTT was on for {} s: switched off", self.cfg.radio.ptt_max));
        self.rx_finished();
        self.voice.silence();
        self.audio.send(Cmd::Abort);
        self.play_ended();
    }

    /// The sound card thread can hang inside the system. Nobody else would
    /// switch the transmitter off then.
    fn watch_audio(&mut self, now: Instant) {
        let a = &self.cfg.audio;
        let limit = Duration::from_secs(a.dead_timeout + 1) + audio::DRAIN_LIMIT + Duration::from_millis(a.out_delay.max(0) as u64);
        if self.voice.play.is_none() || self.voice.asked.is_none_or(|t| now - t < limit) {
            return;
        }
        self.voice.asked = None;
        self.set_wires(|w| w.ptt_on = false);
        self.audio_event(audio::Event::Dead);
        self.restart_audio();
    }

    pub fn voice_tick(&mut self, now: Instant) {
        self.limit_ptt(now);
        self.watch_audio(now);
        self.watch_refused();
        self.watch_browser(now);
        self.tx_tick(now);
        if self.voice.rx.as_ref().is_some_and(|r| r.last.elapsed() > RX_GAP) {
            self.poke();
        }
        if self.voice.play.is_some() || self.voice.tx.is_some() || self.voice.overrun.is_some() {
            return;
        }
        let v = &self.voice;
        if !v.jobs.is_empty() && now >= v.jobs_after && (!v.carrier.on || self.cfg.sounds.connect_supremacy) {
            let clips = std::mem::take(&mut self.voice.jobs);
            return self.start_play(clips);
        }
        if v.jobs.is_empty() {
            if let Some(c) = self.voice.deferred.take() {
                return self.run_deferred(&c);
            }
        }
        let retry = self.voice.retry_at.is_some_and(|t| now >= t);
        if retry {
            // Playing has reset the carrier; it may be found again now.
            self.voice.carrier.armed = true;
        }
        if self.net.online() && self.voice.carrier.on && (retry || self.voice.on_release == Some(Sound::NoConnection)) {
            self.request_tx(None);
        }
    }

    // ---- DTMF

    fn decode_dtmf(&mut self, b: &Block, now: Instant) {
        if !self.cfg.audio.dtmf_enabled {
            return;
        }
        for key in self.dtmf.decoder.run(b) {
            if self.cfg.system.log.dtmf_tones {
                self.log.log(&format!("DTMF tone: {key}"));
            }
            let Some(cmd) = self.dtmf.push(key, now) else { continue };
            let show = self.cfg.system.log.dtmf_commands;
            if show {
                self.log.log(&format!("Detected DTMF command: {cmd}"));
            }
            match &cmd.action {
                dtmf::Action::Reset => {}
                dtmf::Action::Execute(p) => {
                    self.exec(p, &[cmd.code.clone(), self.config_path(), Self::pid()]);
                }
                dtmf::Action::Status => {
                    // Audible answer: connected or not.
                    let s = if self.net.online() { Sound::Connect } else { Sound::NoConnection };
                    let clip = sounds::forced_clip(&self.cfg, s, None, |e| self.log.error(&e));
                    if self.voice.jobs.len() < MAX_JOBS {
                        self.voice.jobs.push_back(clip);
                    }
                }
                a if a.deferred() => {
                    if show {
                        self.log.log(&format!("Deferred DTMF command: {cmd}"));
                    }
                    self.voice.deferred = Some(cmd);
                }
                _ => {}
            }
        }
    }

    fn run_deferred(&mut self, cmd: &dtmf::Command) {
        if self.cfg.system.log.dtmf_commands {
            self.log.log(&format!("Execute deferred DTMF command: {cmd}"));
        }
        let target = match &cmd.action {
            dtmf::Action::ExecPlay(p) => {
                let c = &self.cfg;
                let ext = crate::config::Ext {
                    script: p.clone(),
                    dir: c.sounds.dir.clone(),
                    temp_dir: c.system.write_dir.clone(),
                };
                return self.exec_ext(&ext, "DTMF", &cmd.code);
            }
            dtmf::Action::Network(n) => crate::config::Target { network: n.clone(), ..self.net.target.clone() },
            dtmf::Action::Connect { host, port, network } => crate::config::Target {
                address: host.clone(),
                port: *port,
                network: network.clone(),
                use_proxy: self.cfg.server.main.use_proxy,
            },
            _ => return,
        };
        self.net.reset_target(&self.cfg.clone());
        self.net.chosen = Some(target);
        self.disconnect(false);
        self.reconnect_pause(self.cfg.radio.dtmf_reconnect);
    }

    // ---- hooks and recordings

    pub fn myself(&self) -> Person {
        let a = &self.cfg.auth;
        Person {
            callsign: a.callsign.clone(),
            city: a.city.clone(),
            band: a.band.clone(),
            description: a.description.clone(),
            country: a.country.clone(),
            id: self.net.info.id.clone(),
            client_type: a.client_type,
            ..Person::default()
        }
    }

    fn hook(&self, event: &str, who: &Person, ms: u32) {
        if let Some(s) = &self.cfg.server.rxtx_script {
            let mut args = vec![event.to_owned(), self.config_path(), Self::pid()];
            args.extend(person_args(who));
            args.push(ms.to_string());
            self.exec(s, &args);
        }
    }

    /// Sending rate, share of time and length, like the original's LogTiming.
    fn timing(&self, time: Duration, blocks: u32) -> String {
        if !self.cfg.system.log.timing {
            return String::new();
        }
        format!(": PT={:.3}; ST={:.2}", time.as_secs_f32(), blocks as f32 * 0.04)
    }

    fn new_recording(&self, side: char) -> Option<Recording> {
        Recording::start(&self.cfg.recorder, side)
            .map_err(|e| self.log.error(&format!("RECORDER: {}: {e}", self.cfg.recorder.dir.display())))
            .ok()
    }

    fn finish_recording(&self, r: Option<Recording>, side: char, who: &Person) {
        let Some(r) = r else { return };
        match r.finish() {
            Ok((path, ms)) => {
                if self.cfg.system.log.recorder {
                    self.log.log(&format!("RECORDER: file is written: {}", path.display()));
                }
                if let Some(s) = &self.cfg.recorder.script {
                    let [on, ct, nn, bc, ds, id] = person_args(who);
                    let args =
                        [path.display().to_string(), side.into(), bc, ds, on, ct, nn, id, ms.to_string(), self.config_path(), Self::pid()];
                    self.exec(s, &args);
                }
            }
            Err(e) => self.log.error(&format!("RECORDER: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn carrier_timing() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut c = Carrier::new(t0);
        let mut log = Vec::new();
        // A short drop-out at 400 ms does not end the carrier.
        for ms in (0..2000).step_by(40) {
            let raw = (200..1000).contains(&ms) && ms != 400;
            if let Some(on) = c.update(raw, at(ms), 100, 600, 0) {
                log.push((ms, on));
            }
        }
        assert_eq!(log, [(320, true), (1600, false)]);
        // After an over from the server the wire must go off first.
        c.reset(at(2000), 0, false);
        assert_eq!(c.update(true, at(2040), 0, 0, 0), None);
        assert_eq!(c.update(false, at(2080), 0, 0, 0), None);
        assert_eq!(c.update(true, at(2120), 0, 0, 0), Some(true));
    }
}
