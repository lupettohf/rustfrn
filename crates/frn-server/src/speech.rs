//! Voice: who may talk, relaying frames, and the parrot.
use crate::{
    cause::Cause,
    conn::Cid,
    hub::{CacheSlot, Client, Hub, Room, CACHE_SLOTS, PARROT_CID},
    intflags::{IGNORE_SOUNDS, NO_SERVER_SOUNDS},
    networks::RoomConfig,
    proto::*,
};
use bytes::Bytes;
use frn_common::{gsm, log::Logger, wav};
use std::time::{Duration, Instant};

pub struct Speaker {
    pub cid: Cid,
    started: Instant,
    last_audio: Instant,
    last_fill: Instant,
    /// Short frames waiting to be combined into a long one.
    parts: Vec<u8>,
    announced: bool,
}

impl Speaker {
    pub fn secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }
}

#[derive(Debug, PartialEq)]
enum ParrotState {
    Idle,
    Waiting(Instant),
    Playing { next: Instant, pos: usize },
}

type Unit = Box<[u8; LONG]>;

pub struct Parrot {
    pub profile: Profile,
    pub running: bool,
    recording: Vec<Unit>,
    state: ParrotState,
    prefix: Vec<Unit>,
}

const PAUSED: &str = "Silent bird";
const TALKING: &str = "Talkative bird";
const UNIT: Duration = Duration::from_millis(200);

impl Parrot {
    pub fn new(cfg: &RoomConfig, log: &Logger) -> Option<Self> {
        let o = &cfg.parrot;
        if !o.enable {
            return None;
        }
        let text = ["The Parrot", "Parrot", "The tree", "The branch", TALKING].map(String::from);
        let profile = Profile {
            id: parrot_id(),
            client_type: 2,
            ansi: text.each_ref().map(|t| t.clone().into_bytes()),
            text,
            ..Default::default()
        };
        let mut prefix = Vec::new();
        if !o.prefix_file.is_empty() {
            match wav::read_file(o.prefix_file.as_ref()) {
                Ok(s) => prefix = to_units(s, o.prefix_max_time as usize),
                Err(e) => log.error(&format!("Parrot prefix file \"{}\": {e}", o.prefix_file)),
            }
        }
        Some(Self { profile, running: true, recording: Vec::new(), state: ParrotState::Idle, prefix })
    }
    /// The entry shown in the list, whose description tells if it is running.
    pub fn profile(&self) -> Profile {
        let mut p = self.profile.clone();
        let d = if self.running { TALKING } else { PAUSED };
        p.text[DS] = d.into();
        p.ansi[DS] = d.into();
        p
    }
}

pub fn parrot_id() -> String {
    // The identity the original gives its parrot.
    "chXunH2dwinSkhpA6JnsXwge".into()
}

fn to_units(s: wav::SoundData, max_secs: usize) -> Vec<Unit> {
    let blocks: Vec<[u8; SHORT]> = match s {
        wav::SoundData::Gsm(b) => b,
        pcm => {
            let (rate, samples) = pcm.into_samples();
            let mut enc = gsm::Encoder::new();
            let n = samples.len() as u64 * 8000 / u64::from(rate.max(1));
            let at = |i: u64| samples[((i * u64::from(rate) / 8000) as usize).min(samples.len() - 1)];
            (0..n / 320)
                .map(|b| enc.encode_block(&std::array::from_fn(|i| at(b * 320 + i as u64))))
                .collect()
        }
    };
    blocks
        .chunks(5)
        .take(max_secs * 5)
        .map(|c| {
            let mut u = Box::new([0; LONG]);
            for (i, slot) in u.chunks_mut(SHORT).enumerate() {
                slot.copy_from_slice(c.get(i).unwrap_or(&SILENCE));
            }
            u
        })
        .collect()
}

impl Hub {
    pub fn request_tx(&mut self, cid: Cid) {
        let Some(c) = self.clients.get_mut(&cid) else { return };
        if !c.online() {
            c.pending_tx = true;
            return;
        }
        let c = &self.clients[&cid];
        let Some(i) = self.ri(c.room) else { return };
        let room = &self.rooms[i];
        let reject = self.cfg.explicit_tx_reject;
        let own = [&[1][..], &Self::index_for(room, c, Some(cid))].concat();
        if c.int_flags & IGNORE_SOUNDS != 0 {
            c.send(own);
            if let Some(c) = self.clients.get_mut(&cid) {
                c.fake_tx = true;
            }
            return;
        }
        if room.speaker.as_ref().is_some_and(|s| s.cid == cid) {
            return c.send(own);
        }
        let ok = !self.is_muted(&room.cfg.name, &c.p.id) && self.may_talk(room, c) && channel_free(room);
        if !ok {
            if reject {
                c.send(&b"\0"[..]);
            }
            return;
        }
        c.send(own);
        self.start_speech(i, cid);
    }

    fn start_speech(&mut self, i: usize, cid: Cid) {
        let now = Instant::now();
        let room = &mut self.rooms[i];
        room.speaker =
            Some(Speaker { cid, started: now, last_audio: now, last_fill: now, parts: Vec::new(), announced: false });
        if let Some(p) = &mut room.parrot {
            // Somebody talks during the pause: keep recording.
            if cid != PARROT_CID && p.state != ParrotState::Idle {
                p.state = ParrotState::Idle;
            }
        }
    }

    /// Caching clients learn who is speaking just before the first sound.
    fn announce_speaker(&mut self, i: usize) {
        if let Some(s) = self.rooms[i].speaker.as_mut().filter(|s| !s.announced) {
            s.announced = true;
            let cid = s.cid;
            self.announce(i, cid, false);
        }
    }

    pub fn stop_if_speaking(&mut self, cid: Cid) {
        if let Some(c) = self.clients.get_mut(&cid) {
            c.fake_tx = false;
            c.pending_tx = false;
            if let Some(i) = self.ri(self.clients[&cid].room) {
                if self.rooms[i].speaker.as_ref().is_some_and(|s| s.cid == cid) {
                    self.end_speech(i);
                }
            }
        }
    }

    pub fn end_speech(&mut self, i: usize) {
        let Some(mut s) = self.rooms[i].speaker.take() else { return };
        let now = Instant::now();
        if !s.parts.is_empty() {
            while s.parts.len() < LONG {
                s.parts.extend(SILENCE);
            }
            self.relay_long(i, s.cid, &s.parts);
        }
        let room = &mut self.rooms[i];
        room.last_speech_end = Some(now);
        if let Some(p) = &mut room.parrot {
            if s.cid != PARROT_CID && p.running && !p.recording.is_empty() {
                let pause = Duration::from_millis(room.cfg.parrot.pause as u64);
                p.state = ParrotState::Waiting(now + pause);
            }
        }
        let id = room.id;
        self.members(id).for_each(|c| c.send(&b"\0"[..]));
    }

    pub fn audio(&mut self, cid: Cid, data: Vec<u8>) {
        let Some(c) = self.clients.get_mut(&cid) else { return };
        let short = data.len() == SHORT;
        c.media_ms += if short { 40 } else { 200 };
        let real = c.media_since.elapsed().as_millis() as u64;
        if c.media_ms < real {
            // Idle time does not accumulate as credit.
            c.media_ms = 0;
            c.media_since = Instant::now();
        } else if c.media_ms - real > self.cfg.activity_timeout as u64 * 1000 + 4100 {
            return self.drop_client(cid, Cause::TxTooFast, "");
        }
        if !c.online() || c.fake_tx || short && !c.has(SHORT_FRAMES) {
            return;
        }
        let room = c.room;
        let Some(i) = self.ri(room) else { return };
        let room = &mut self.rooms[i];
        let Some(s) = room.speaker.as_mut().filter(|s| s.cid == cid) else { return };
        let now = Instant::now();
        let o = &room.cfg.opts;
        if o.speech_limit && now - s.started >= Duration::from_secs(o.max_speech_time as u64) {
            return self.end_speech(i);
        }
        s.last_audio = now;
        s.last_fill = now;
        let full = if short {
            s.parts.extend(&data);
            (s.parts.len() >= LONG).then(|| std::mem::take(&mut s.parts))
        } else {
            None
        };
        self.announce_speaker(i);
        if short {
            self.relay_short(i, cid, &data);
            if let Some(d) = full {
                self.relay_long(i, cid, &d);
            }
        } else {
            // The original leaves short-frame listeners without this audio.
            for part in data.chunks(SHORT) {
                self.relay_short(i, cid, part);
            }
            self.relay_long(i, cid, &data);
        }
    }

    fn listeners(&self, i: usize, speaker: Cid, short: bool) -> impl Iterator<Item = &Client> {
        self.members(self.rooms[i].id).filter(move |c| {
            c.cid != speaker && c.has(SHORT_FRAMES) == short && c.int_flags & NO_SERVER_SOUNDS == 0
        })
    }

    fn relay(&self, i: usize, from: Cid, marker: u8, data: &[u8], short: bool) {
        let room = &self.rooms[i];
        let mut packet: Option<([u8; 2], Bytes)> = None;
        for c in self.listeners(i, from, short) {
            let idx = Self::index_for(room, c, Some(from));
            // Nearly everybody gets the same bytes, so build them once.
            if packet.as_ref().is_none_or(|p| p.0 != idx) {
                packet = Some((idx, [&[marker, idx[0], idx[1]], data].concat().into()));
            }
            if let Some((_, b)) = &packet {
                c.send(b.clone());
            }
        }
    }
    fn relay_short(&self, i: usize, from: Cid, block: &[u8]) {
        self.relay(i, from, 0x81, block, true);
    }
    fn relay_long(&mut self, i: usize, from: Cid, unit: &[u8]) {
        self.relay(i, from, 0x02, unit, false);
        let room = &mut self.rooms[i];
        if let Some(p) = room.parrot.as_mut().filter(|p| p.running && from != PARROT_CID) {
            let max = (room.cfg.parrot.max_record_time * 5) as usize;
            if p.recording.len() < max {
                if let Ok(u) = <[u8; LONG]>::try_from(unit) {
                    p.recording.push(Box::new(u));
                }
            }
        }
    }

    /// Called about ten times a second.
    pub fn speech_tick(&mut self) {
        let now = Instant::now();
        for i in 0..self.rooms.len() {
            self.parrot_tick(i, now);
            // Also for those who hold the channel without sending anything.
            let o = &self.rooms[i].cfg.opts;
            let Some(s) = &self.rooms[i].speaker else { continue };
            if s.cid != PARROT_CID && o.speech_limit && now - s.started >= Duration::from_secs(o.max_speech_time as u64) {
                self.end_speech(i);
                continue;
            }
            let Some(s) = &mut self.rooms[i].speaker else { continue };
            let gap = Duration::from_secs(1);
            if s.cid == PARROT_CID || now - s.last_audio < gap || now - s.last_fill < gap {
                continue;
            }
            s.last_fill = now;
            let from = s.cid;
            let long = SILENCE.repeat(5);
            let room = &self.rooms[i];
            for c in self.members(room.id).filter(|c| c.cid != from && c.int_flags & NO_SERVER_SOUNDS == 0) {
                let idx = Self::index_for(room, c, Some(from));
                if c.has(SOUND_ACK) {
                    c.send(&b"\x89"[..]);
                } else if c.has(SHORT_FRAMES) {
                    c.send([&[0x81, idx[0], idx[1]], &SILENCE[..]].concat());
                } else {
                    c.send([&[0x02, idx[0], idx[1]], &long[..]].concat());
                }
            }
        }
        self.hugesound_tick();
    }

    fn hugesound_tick(&mut self) {
        // Two units per call: twice real time, enough to test a client's buffering.
        for (cid, left) in &mut self.hugesound {
            let Some(c) = self.clients.get(cid).filter(|c| c.online()) else {
                *left = 0;
                continue;
            };
            let long = SILENCE.repeat(5);
            for _ in 0..(*left).min(2) {
                if c.has(SHORT_FRAMES) {
                    (0..5).for_each(|_| c.send([&[0x81, 0, 1], &SILENCE[..]].concat()));
                } else {
                    c.send([&[2, 0, 1], &long[..]].concat());
                }
                *left -= 1;
            }
        }
        self.hugesound.retain(|(_, n)| *n > 0);
    }

    pub fn keepalive(&self, i: usize) {
        let room = &self.rooms[i];
        for c in self.members(room.id) {
            match &room.speaker {
                None if !c.newbie => c.send(&b"\0"[..]),
                Some(s) if s.cid == c.cid && c.has(SOUND_ACK) => c.send(&b"\x89"[..]),
                Some(_) if c.int_flags & NO_SERVER_SOUNDS != 0 => c.send(&b"\0"[..]),
                _ => {}
            }
        }
    }

    // ---- speaker and author details for caching clients ------------------

    /// Tells caching clients who is about to speak or whose message follows.
    pub fn announce(&mut self, i: usize, who: Cid, author: bool) {
        let id = self.rooms[i].id;
        if !self.members(id).any(|c| c.has(CACHE_LIST)) {
            return;
        }
        let mut record = Vec::new();
        if let Some(c) = self.clients.get(&who) {
            let muted = self.is_muted(&self.rooms[i].cfg.name, &c.p.id);
            record = c.p.record_v1(c.status, muted, !self.may_talk(&self.rooms[i], c));
        } else if let Some(p) = &self.rooms[i].parrot {
            record = p.profile().record_v1(0, false, false);
        }
        record.extend(b"\r\n");
        self.version += 1;
        let version = self.version;
        let cache = &mut self.rooms[i].cache;
        let n = cache.iter().position(|s| s.cid == who).unwrap_or_else(|| {
            if cache.len() < CACHE_SLOTS {
                cache.push(CacheSlot::default());
                return cache.len() - 1;
            }
            (0..cache.len()).min_by_key(|n| cache[*n].used).unwrap_or(0)
        });
        let slot = &mut cache[n];
        if slot.cid != who || slot.record != record {
            *slot = CacheSlot { cid: who, record, version, used: 0 };
        }
        slot.used = version;
        let slot = slot.clone();
        // Authors see their own messages, but speakers do not hear themselves.
        let viewers = self
            .clients
            .values_mut()
            .filter(|c| c.room == id && c.online() && c.has(CACHE_LIST) && (author || c.cid != who));
        for c in viewers {
            let mut o = Vec::new();
            let fresh = c.cache_seen[n] != slot.version;
            if fresh {
                c.cache_seen[n] = slot.version;
                o.push(0x91);
                o.extend(packed_int(n as u64).bytes());
                o.extend(&slot.record);
            }
            let last = if author { &mut c.last_author } else { &mut c.last_speaker };
            if fresh || *last != Some(n) {
                *last = Some(n);
                o.push(if author { 0x93 } else { 0x92 });
                o.extend(format!("{}\r\n", packed_int(n as u64)).bytes());
            }
            if !o.is_empty() {
                c.send(o);
            }
        }
    }

    // ---- parrot ----------------------------------------------------------

    fn parrot_tick(&mut self, i: usize, now: Instant) {
        let room = &self.rooms[i];
        let Some(p) = &room.parrot else { return };
        let muted = || self.is_muted(&room.cfg.name, &p.profile.id);
        match p.state {
            ParrotState::Idle => {}
            ParrotState::Waiting(at) if at <= now => {
                if !channel_free(room) || !p.running || muted() {
                    let retry = now + Duration::from_millis(room.cfg.parrot.pause as u64);
                    if let Some(p) = &mut self.rooms[i].parrot {
                        p.state = ParrotState::Waiting(retry);
                    }
                    return;
                }
                self.start_speech(i, PARROT_CID);
                if let Some(p) = &mut self.rooms[i].parrot {
                    p.state = ParrotState::Playing { next: now, pos: 0 };
                }
                self.parrot_play(i, now);
            }
            ParrotState::Playing { .. } => {
                if muted() || !p.running {
                    self.parrot_finish(i);
                } else {
                    self.parrot_play(i, now);
                }
            }
            ParrotState::Waiting(_) => {}
        }
    }

    fn parrot_play(&mut self, i: usize, now: Instant) {
        loop {
            let opts = &self.rooms[i].cfg.parrot;
            let (count, each) = (opts.repeat_count as usize, opts.prefix_repeat_each);
            let Some(p) = &mut self.rooms[i].parrot else { return };
            let ParrotState::Playing { next, pos } = &mut p.state else { return };
            if *next > now {
                return;
            }
            let (pre, rec) = (p.prefix.len(), p.recording.len());
            let unit = if each {
                let one = pre + rec;
                (*pos < one * count).then(|| *pos % one).map(|k| if k < pre { &p.prefix[k] } else { &p.recording[k - pre] })
            } else if *pos < pre {
                Some(&p.prefix[*pos])
            } else {
                (*pos - pre < rec * count).then(|| &p.recording[(*pos - pre) % rec])
            };
            let Some(unit) = unit.cloned() else { return self.parrot_finish(i) };
            *pos += 1;
            *next += UNIT;
            self.announce_speaker(i);
            for part in unit.chunks(SHORT) {
                self.relay_short(i, PARROT_CID, part);
            }
            self.relay_long(i, PARROT_CID, &unit[..]);
        }
    }

    fn parrot_finish(&mut self, i: usize) {
        if let Some(p) = &mut self.rooms[i].parrot {
            p.recording.clear();
            p.state = ParrotState::Idle;
        }
        if self.rooms[i].speaker.as_ref().is_some_and(|s| s.cid == PARROT_CID) {
            self.end_speech(i);
        }
    }

    pub fn greet(&mut self, cid: Cid) {
        let c = &self.clients[&cid];
        let Some(room) = self.ri(c.room).map(|i| &self.rooms[i]) else { return };
        let Some(p) = &room.parrot else { return };
        if room.cfg.parrot.message_disable || c.has(NO_MESSAGES) {
            return;
        }
        let text = match (room.cfg.parrot.start_stop, p.running) {
            (true, true) => "Parrot is started. Type message \"stop\" to stop parrot.",
            (true, false) => "Parrot is stopped. Type message \"start\" to start parrot.",
            (false, true) => "Parrot is started.",
            (false, false) => "Parrot is stopped.",
        };
        let mut o = Vec::new();
        if c.has(CACHE_LIST) {
            o.push(0x8F);
            o.extend(p.profile().record_v1(0, false, false));
            o.extend(b"\r\n");
        }
        o.extend(chat_message(false, &p.profile.id, text.as_bytes(), "A"));
        c.send(o);
    }

    /// Reacts to "start" and "stop" typed in the chat.
    pub fn parrot_hears(&mut self, i: usize, text: &[u8]) {
        let room = &mut self.rooms[i];
        if !room.cfg.parrot.start_stop {
            return;
        }
        let Some(p) = &mut room.parrot else { return };
        let on = match text.trim_ascii().to_ascii_lowercase().as_slice() {
            b"start" => true,
            b"stop" => false,
            _ => return,
        };
        if p.running == on {
            return;
        }
        p.running = on;
        room.dirty = true;
        if !on {
            self.parrot_finish(i);
        }
    }
}

fn channel_free(room: &Room) -> bool {
    let pause = Duration::from_millis(room.cfg.opts.speech_pause as u64);
    room.speaker.is_none() && room.last_speech_end.is_none_or(|t| t.elapsed() >= pause)
}

