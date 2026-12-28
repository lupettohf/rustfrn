//! Couples radio and server. Everything happens in steps of 40 ms, given by
//! the sound hardware; there is no other clock.
use crate::{
    app::{Action, App, Call},
    audio::{level, scale, Block, Dtmf, HighPass, Tones, BLOCK_MS, SILENT},
    frn::{Event, VOICE},
    settings::{codes, Key, Settings},
};
use frn_common::gsm::{Decoder, Encoder, BLOCK_BYTES};
use std::{
    collections::VecDeque,
    sync::{mpsc::Receiver, Arc},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Light {
    Offline,
    Ready,
    /// The receiver hears somebody.
    Receiving,
    /// Our transmitter is on.
    Sending,
    Trouble,
}

/// Radio and sound. `record` and `play` take 40 ms each.
pub trait Hardware {
    fn configure(&mut self, s: &Settings) -> Result<(), &'static str>;
    /// Sound goes from the radio to us ...
    fn listen(&mut self);
    /// ... or from us to the radio. Never both.
    fn talk(&mut self);
    fn record(&mut self, b: &mut Block);
    fn play(&mut self, b: &Block);
    fn squelch_open(&mut self) -> bool;
    fn ptt(&mut self, on: bool);
    fn light(&mut self, l: Light);
}

type Coded = [u8; BLOCK_BYTES];

/// Decides from the state of each block whether somebody is calling.
#[derive(Default)]
struct Carrier {
    open: bool,
    /// How long the state has been different, in ms.
    other: u32,
}
impl Carrier {
    fn update(&mut self, now: bool, open_after: u32, close_after: u32) {
        if now == self.open {
            self.other = 0;
            return;
        }
        self.other += BLOCK_MS;
        if self.other > if now { open_after } else { close_after } {
            (self.open, self.other) = (now, 0);
        }
    }
}

/// A call from the radio.
struct Up {
    approved: bool,
    /// The server or a limit has ended it; the rest is not sent.
    over: bool,
    enc: Box<Encoder>,
    queue: VecDeque<Coded>,
    ms: u32,
    keys: String,
}

/// Something that goes out over the radio.
struct Down {
    who: String,
    dec: Box<Decoder>,
    queue: VecDeque<Coded>,
    /// Waiting until enough has arrived to bridge gaps.
    filling: bool,
    ended: bool,
    ms: u32,
    /// Time without new sound.
    gap: u32,
    lead: u32,
    tail: u32,
    tones: VecDeque<Tones>,
    voice: bool,
    voice_ms: u32,
}

pub struct Gateway<H> {
    app: Arc<App>,
    events: Receiver<Event>,
    hw: H,
    s: Settings,
    now: u64,
    online: bool,
    ready: bool,
    carrier: Carrier,
    filter: HighPass,
    dtmf: Dtmf,
    /// Sound from just before a call was recognised.
    before: VecDeque<Block>,
    up: Option<Up>,
    down: Option<Down>,
    /// The receiver is ignored until then.
    deaf_until: u64,
    /// Voice from the server is dropped until the room is quiet.
    muted: bool,
    /// Time on air without a real pause, and when it ended last.
    air: u32,
    off_since: u64,
    /// After the longest transmission nothing is sent until then.
    rest_until: u64,
    /// Since the last identification: when it was, and if we sent since.
    identified: u64,
    sent_since: bool,
    last_call: u64,
    /// The room entered by DTMF or on the page, if not the usual one.
    away: bool,
    /// When the radio module was set up last.
    configured: u64,
    learned: bool,
    light: Option<Light>,
}

/// The longest silence of the server within one over.
const GAP: u32 = 3000;
const MAX_WAITING: usize = 75;
const MAX_CALLS: usize = 10;
/// A shorter pause between transmissions does not count as one.
const PAUSE: u64 = 1000;
/// How long the server has to be quiet after the longest transmission.
const REST: u64 = 10_000;
/// Next attempt with a radio module that did not work.
const RETRY: u64 = 30_000;

impl<H: Hardware> Gateway<H> {
    pub fn new(app: Arc<App>, events: Receiver<Event>, mut hw: H) -> Self {
        let s = app.settings();
        hw.ptt(false);
        let trouble = hw.configure(&s).err().unwrap_or_default();
        hw.listen();
        app.status().radio_trouble = trouble;
        Self {
            app,
            events,
            hw,
            s,
            now: 0,
            online: false,
            ready: trouble.is_empty(),
            carrier: Carrier::default(),
            filter: HighPass::new(),
            dtmf: Dtmf::default(),
            before: VecDeque::new(),
            up: None,
            down: None,
            deaf_until: 0,
            muted: false,
            air: 0,
            off_since: 0,
            rest_until: 0,
            identified: 0,
            sent_since: false,
            last_call: 0,
            away: false,
            configured: 0,
            learned: false,
            light: None,
        }
    }

    fn ms(&self, k: Key) -> u32 {
        self.s.number(k).max(0) as u32
    }

    /// One step of 40 ms.
    pub fn step(&mut self) {
        self.now += u64::from(BLOCK_MS);
        self.app.status().now = self.now;
        if self.app.held() {
            self.stop_down();
        }
        while let Ok(e) = self.events.try_recv() {
            self.event(e);
        }
        while let Some(a) = self.app.next_action() {
            self.action(a);
        }
        if self.down.is_some() {
            self.send_out();
        } else {
            self.listen();
        }
        self.housekeeping();
        self.show();
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Online => {
                self.online = true;
                self.muted = false;
            }
            Event::Offline => {
                self.online = false;
                if let Some(d) = &mut self.down {
                    d.ended = true;
                }
                self.refuse_up();
            }
            Event::Idle => {
                self.muted = false;
                if let Some(d) = &mut self.down {
                    d.ended = true;
                }
                // While we wait for approval, this can still be the end of the
                // over before ours.
                if self.up.as_ref().is_some_and(|u| u.approved) {
                    self.refuse_up();
                }
            }
            Event::Approved => match &mut self.up {
                Some(u) if !u.over => u.approved = true,
                _ => self.app.link.send(b"RX0\r\n".to_vec()),
            },
            Event::Sound { who, voice } => self.sound(who, &voice),
        }
    }

    fn sound(&mut self, who: String, voice: &[u8; VOICE]) {
        self.last_call = self.now;
        if self.up.as_ref().is_some_and(|u| !u.over) {
            // Somebody else was faster.
            self.refuse_up();
        }
        if self.now < self.rest_until {
            // The server has to be quiet for a while, whatever it calls that.
            self.rest_until = self.now + REST;
            return;
        }
        if self.muted || !self.may_send() {
            return;
        }
        if self.down.is_none() {
            self.start(Some(who.clone()));
        }
        let keep = self.ms(Key::Jitter) as usize / 40 + 40;
        let again = self.ms(Key::Jitter);
        let Some(d) = &mut self.down else { return };
        if d.who != who || !d.voice {
            d.who = who;
            *d.dec = Decoder::new();
            d.voice = true;
            d.filling = true;
        }
        if d.gap > again {
            d.filling = true;
        }
        (d.ended, d.gap, d.tail) = (false, 0, 0);
        d.queue.extend(voice.chunks_exact(BLOCK_BYTES).filter_map(|c| Coded::try_from(c).ok()));
        // After a stall everything arrives at once: skip what is too late.
        if d.queue.len() > keep {
            let late = d.queue.len() - keep + 25;
            d.queue.drain(..late.min(d.queue.len()));
        }
    }

    fn action(&mut self, a: Action) {
        match a {
            Action::Settings(s) => {
                self.stop_down();
                self.s = *s;
                self.configure();
                // Other settings than those of the account leave us in the room.
                self.away = self.app.link.room() != self.s.text(Key::Room);
            }
            Action::Enter(room) => self.enter(&room),
            Action::Reconnect => self.app.link.reconnect(),
            Action::Test => self.announce(Tones::test()),
            Action::Identify => {
                self.identified = 0;
                self.sent_since = true;
            }
            Action::Quiet => {
                self.muted |= self.down.as_ref().is_some_and(|d| d.voice && !d.ended);
                self.stop_down();
            }
        }
    }

    fn configure(&mut self) {
        let trouble = self.hw.configure(&self.s).err().unwrap_or_default();
        self.hw.listen();
        self.ready = trouble.is_empty();
        self.app.status().radio_trouble = trouble;
        self.configured = self.now;
    }

    fn enter(&mut self, room: &str) {
        self.away = room != self.s.text(Key::Room);
        self.last_call = self.now;
        self.app.link.enter(room);
    }

    // ---- radio to server

    fn listen(&mut self) {
        let mut b = SILENT;
        self.hw.record(&mut b);
        self.filter.run(&mut b);
        scale(&mut b, self.s.number(Key::GainIn));
        let loud = level(&b);
        let voice = loud >= self.s.number(Key::VoiceLevel) as f32;
        let squelch = self.hw.squelch_open();
        let heard = self.ready
            && self.now >= self.deaf_until
            && match self.s.text(Key::Detect) {
                "voice" => voice,
                // Voice opens, the squelch keeps open.
                "both" => squelch && (voice || self.carrier.open),
                _ => squelch,
            };
        let was = self.carrier.open;
        let (open, hang) = (self.ms(Key::OpenDelay), self.ms(Key::HangTime));
        self.carrier.update(heard, open, hang);
        {
            let mut st = self.app.status();
            (st.level, st.carrier) = (loud, self.carrier.open);
        }
        match (was, self.carrier.open) {
            (false, true) => self.start_up(b),
            (true, true) => self.go_on(b),
            (true, false) => self.end_up(),
            (false, false) => {
                self.before.push_back(b);
                while self.before.len() > (open as usize / 40 + 2).min(12) {
                    self.before.pop_front();
                }
            }
        }
    }

    fn start_up(&mut self, b: Block) {
        self.last_call = self.now;
        self.dtmf = Dtmf::default();
        let mut up = Up {
            approved: false,
            over: !self.online,
            enc: Box::new(Encoder::new()),
            queue: VecDeque::new(),
            ms: 0,
            keys: String::new(),
        };
        if self.online {
            self.app.link.send(b"TX0\r\n".to_vec());
        }
        let before: Vec<Block> = self.before.drain(..).collect();
        for b in &before {
            if !up.over {
                up.queue.push_back(up.enc.encode_block(b));
            }
        }
        self.up = Some(up);
        self.go_on(b);
    }

    fn go_on(&mut self, b: Block) {
        let limit = self.ms(Key::LimitIn) * 1000;
        let key = if self.s.on(Key::Dtmf) { self.dtmf.run(&b) } else { None };
        let Some(u) = &mut self.up else { return };
        if u.keys.len() < 16 {
            u.keys.extend(key);
        }
        u.ms += BLOCK_MS;
        if u.over {
            return;
        }
        u.queue.push_back(u.enc.encode_block(&b));
        if u.approved {
            while u.queue.len() >= 5 {
                self.app.link.send(packet(&mut u.queue));
            }
        } else if u.queue.len() > MAX_WAITING {
            u.queue.pop_front();
        }
        if u.ms > limit {
            self.refuse_up();
        }
    }

    /// Ends sending to the server while the radio still receives.
    fn refuse_up(&mut self) {
        if let Some(u) = self.up.as_mut().filter(|u| !u.over) {
            u.over = true;
            u.queue.clear();
            self.app.link.send(b"RX0\r\n".to_vec());
        }
    }

    fn end_up(&mut self) {
        let Some(mut u) = self.up.take() else { return };
        self.last_call = self.now;
        if !u.over {
            if u.approved && !u.queue.is_empty() {
                self.app.link.send(packet(&mut u.queue));
            }
            self.app.link.send(b"RX0\r\n".to_vec());
        }
        self.log(Call { who: String::new(), from_radio: true, at: self.now, ms: u.ms.into() });
        if self.s.on(Key::Dtmf) {
            self.command(&u.keys);
        }
    }

    /// `#code#` enters a room, `#0#` the usual one; `*` begins anew.
    fn command(&mut self, keys: &str) {
        let keys = keys.rsplit('*').next().unwrap_or(keys);
        let Some(code) = keys.strip_prefix('#').and_then(|k| k.strip_suffix('#')).filter(|c| !c.is_empty()) else { return };
        let main = self.s.text(Key::Room).to_owned();
        let known = codes(self.s.text(Key::DtmfRooms)).unwrap_or_default();
        let room = if code == "0" { Some(main) } else { known.into_iter().find(|c| c.0 == code).map(|c| c.1) };
        match room {
            Some(r) => {
                self.enter(&r);
                self.announce(Tones::accepted());
            }
            None => self.announce(Tones::refused()),
        }
    }

    // ---- server to radio

    fn may_send(&self) -> bool {
        self.ready && !self.carrier.open && !self.app.held() && self.now >= self.rest_until
    }

    fn announce(&mut self, t: Tones) {
        if !self.may_send() {
            return;
        }
        if self.down.is_none() {
            self.start(None);
        }
        if let Some(d) = &mut self.down {
            d.tones.push_back(t);
        }
    }

    fn start(&mut self, who: Option<String>) {
        self.before.clear();
        // Switching off for a moment is no pause.
        if self.now - self.off_since >= PAUSE {
            self.air = 0;
        }
        self.hw.talk();
        self.hw.ptt(true);
        self.sent_since = true;
        self.down = Some(Down {
            voice: who.is_some(),
            ended: who.is_none(),
            who: who.unwrap_or_default(),
            dec: Box::new(Decoder::new()),
            queue: VecDeque::new(),
            filling: true,
            ms: 0,
            gap: 0,
            lead: self.ms(Key::Lead),
            tail: 0,
            tones: VecDeque::new(),
            voice_ms: 0,
        });
    }

    fn send_out(&mut self) {
        let (jitter, limit) = (self.ms(Key::Jitter), self.ms(Key::LimitOut) * 1000);
        let (gain, tone_level, tail) = (self.s.number(Key::GainOut), self.s.number(Key::ToneLevel), self.ms(Key::Tail));
        let Some(d) = &mut self.down else { return };
        d.ms += BLOCK_MS;
        self.air += BLOCK_MS;
        d.gap += BLOCK_MS;
        d.ended |= d.gap > GAP;
        let mut b = SILENT;
        let too_long = self.air > limit;
        if too_long {
            (d.ended, d.voice) = (true, false);
            d.queue.clear();
            d.tones.clear();
        }
        if d.ms <= d.lead {
            // The transmitter and the other radios need a moment.
        } else if !d.queue.is_empty() && (!d.filling || d.ended || d.queue.len() as u32 * BLOCK_MS >= jitter) {
            d.filling = false;
            if let Some(c) = d.queue.pop_front() {
                b = d.dec.decode_block(&c);
                scale(&mut b, gain);
                d.voice_ms += BLOCK_MS;
            }
        } else if d.ended && d.queue.is_empty() {
            if std::mem::take(&mut d.voice) {
                d.tones.push_back(Tones::courtesy(self.s.text(Key::Courtesy)));
                let (who, ms) = (d.who.clone(), d.voice_ms.into());
                d.voice_ms = 0;
                self.log(Call { who, from_radio: false, at: self.now, ms });
            }
            let id = self.identification();
            let Some(d) = &mut self.down else { return };
            d.tones.extend(id);
            while d.tones.front().is_some_and(Tones::done) {
                d.tones.pop_front();
            }
            match d.tones.front_mut() {
                Some(t) if !too_long => t.mix(&mut b, tone_level),
                _ => {
                    d.tail += BLOCK_MS;
                    if d.tail > tail || too_long {
                        if too_long {
                            self.rest_until = self.now + REST;
                        }
                        return self.stop_down();
                    }
                }
            }
        }
        self.hw.play(&b);
    }

    fn stop_down(&mut self) {
        if self.down.take().is_some() {
            self.hw.ptt(false);
            self.hw.listen();
            self.off_since = self.now;
            self.filter = HighPass::new();
            self.carrier = Carrier::default();
            self.deaf_until = self.now + u64::from(self.ms(Key::Lockout));
        }
    }

    /// The Morse code of the station when it is time for it.
    fn identification(&mut self) -> Option<Tones> {
        let text = self.s.text(Key::IdText);
        let every = u64::from(self.ms(Key::IdMinutes)) * 60_000;
        let due = self.identified == 0 || self.now - self.identified >= every;
        if text.is_empty() || !self.sent_since || !due {
            return None;
        }
        let t = Tones::morse(text, self.s.number(Key::IdSpeed));
        (self.identified, self.sent_since) = (self.now, false);
        Some(t)
    }

    // ---- everything else

    fn housekeeping(&mut self) {
        // The module may have answered too late, or its supply was too weak.
        if !self.ready && self.now - self.configured >= RETRY {
            self.configure();
        }
        if self.down.is_some() || self.carrier.open {
            return;
        }
        // Stations must identify themselves also after the last transmission.
        if self.now >= self.deaf_until && self.may_send() {
            if let Some(t) = self.identification() {
                self.announce(t);
                self.sent_since = false;
                return;
            }
        }
        let quiet = self.now - self.last_call;
        let back = u64::from(self.ms(Key::ReturnMinutes)) * 60_000;
        if self.away && back > 0 && quiet > back {
            let room = self.s.text(Key::Room).to_owned();
            self.enter(&room);
        }
        if !self.now.is_multiple_of(1000) {
            return;
        }
        let state = self.app.link.state();
        let (back, named) = (state.main_is_back, state.backup.clone());
        drop(state);
        if back && quiet > 10_000 {
            self.app.link.reconnect();
        }
        // Once per run is enough, the flash memory wears out.
        if let Some((host, port)) = named.filter(|_| self.online && !self.learned) {
            self.learned = true;
            self.app.remember(Key::Learned, &format!("{host}:{port}"));
        }
    }

    fn log(&self, c: Call) {
        // Clicks are no calls.
        if c.ms >= 300 {
            let l = &mut self.app.status().calls;
            l.push_front(c);
            l.truncate(MAX_CALLS);
        }
    }

    fn show(&mut self) {
        let sending = self.down.is_some();
        let light = match () {
            () if !self.ready => Light::Trouble,
            () if sending => Light::Sending,
            () if self.carrier.open => Light::Receiving,
            () if self.online => Light::Ready,
            () => Light::Offline,
        };
        if self.light.replace(light) != Some(light) {
            self.hw.light(light);
        }
        let mut st = self.app.status();
        st.now = self.now;
        st.on_air = sending;
        st.carrier = self.carrier.open;
        st.to_server = self.up.as_ref().is_some_and(|u| u.approved && !u.over);
        let who = self.down.as_ref().filter(|d| d.voice).map_or("", |d| &d.who);
        if st.speaker != who {
            st.speaker = who.into();
        }
    }
}

/// The next 200 ms for the server, filled up with silence.
fn packet(queue: &mut VecDeque<Coded>) -> Vec<u8> {
    let mut p = Vec::with_capacity(5 + VOICE);
    p.extend(b"TX1\r\n");
    let mut quiet = Encoder::new();
    for _ in 0..5 {
        p.extend(queue.pop_front().unwrap_or_else(|| quiet.encode_block(&SILENT)));
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{Info, System},
        audio::dial,
        frn::tests::attach,
    };
    use std::sync::{
        mpsc::{sync_channel, Receiver, SyncSender},
        Mutex,
    };

    #[derive(Default)]
    struct Radio {
        open: bool,
        input: VecDeque<i16>,
        played: Vec<Block>,
        on_air: bool,
        talking: bool,
        broken: bool,
    }
    struct Mock(Arc<Mutex<Radio>>);
    impl Hardware for Mock {
        fn configure(&mut self, _: &Settings) -> Result<(), &'static str> {
            if self.0.lock().unwrap().broken { Err("broken") } else { Ok(()) }
        }
        fn listen(&mut self) {
            let mut r = self.0.lock().unwrap();
            assert!(!r.on_air, "transmitting without sound");
            r.talking = false;
        }
        fn talk(&mut self) {
            self.0.lock().unwrap().talking = true;
        }
        fn record(&mut self, b: &mut Block) {
            let mut r = self.0.lock().unwrap();
            assert!(!r.talking);
            b.iter_mut().for_each(|v| *v = r.input.pop_front().unwrap_or(0));
        }
        fn play(&mut self, b: &Block) {
            let mut r = self.0.lock().unwrap();
            assert!(r.talking && r.on_air);
            r.played.push(*b);
        }
        fn squelch_open(&mut self) -> bool {
            self.0.lock().unwrap().open
        }
        fn ptt(&mut self, on: bool) {
            self.0.lock().unwrap().on_air = on;
        }
        fn light(&mut self, _: Light) {}
    }
    struct Nothing;
    impl System for Nothing {
        fn save(&self, _: &str) -> Result<(), &'static str> {
            Ok(())
        }
        fn restart(&self) {}
        fn random(&self, _: &mut [u8]) {}
        fn info(&self) -> Info {
            Info::default()
        }
        fn scan(&self) -> Vec<(String, i32)> {
            Vec::new()
        }
        fn update(&self, _: usize, _: &mut dyn std::io::Read) -> Result<(), &'static str> {
            Ok(())
        }
    }
    struct Bench {
        g: Gateway<Mock>,
        radio: Arc<Mutex<Radio>>,
        server: SyncSender<Event>,
        sent: Receiver<Vec<u8>>,
    }
    impl Bench {
        fn new(set: &[(&str, &str)]) -> Self {
            let list: Vec<_> = set.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
            let app = Arc::new(App::new(Settings::default().change(&list).unwrap(), Box::new(Nothing)));
            let sent = attach(&app.link);
            let (server, events) = sync_channel(64);
            let radio = Arc::new(Mutex::new(Radio::default()));
            let g = Gateway::new(app, events, Mock(radio.clone()));
            server.send(Event::Online).unwrap();
            Self { g, radio, server, sent }
        }
        fn run(&mut self, ms: u32) {
            (0..ms / BLOCK_MS).for_each(|_| self.g.step());
        }
        fn sent(&self) -> Vec<String> {
            let text = |b: Vec<u8>| String::from_utf8_lossy(&b[..3]).into_owned();
            self.sent.try_iter().map(text).collect()
        }
        fn open(&self, on: bool) {
            self.radio.lock().unwrap().open = on;
        }
        fn on_air(&self) -> bool {
            self.radio.lock().unwrap().on_air
        }
        fn voice(&self, who: &str) {
            let mut enc = Encoder::new();
            let mut v = Box::new([0; VOICE]);
            for c in v.chunks_exact_mut(BLOCK_BYTES) {
                let b: Block = std::array::from_fn(|i| if i % 16 < 8 { 8000 } else { -8000 });
                c.copy_from_slice(&enc.encode_block(&b));
            }
            self.server.send(Event::Sound { who: who.into(), voice: v }).unwrap();
        }
    }

    #[test]
    fn a_call_from_the_radio() {
        let mut b = Bench::new(&[]);
        b.run(1000);
        b.open(true);
        b.run(1000);
        assert_eq!(b.sent(), ["TX0"]);
        b.server.send(Event::Approved).unwrap();
        b.run(1000);
        // One second waiting, two blocks from before, one second live.
        assert_eq!(b.sent().len(), 10);
        b.open(false);
        b.run(200);
        // A short fade does not end the call.
        b.open(true);
        b.run(200);
        b.open(false);
        b.run(1000);
        let s = b.sent();
        assert_eq!((s.last().map(String::as_str), s.iter().filter(|t| *t == "RX0").count()), (Some("RX0"), 1));
        assert_eq!(b.g.app.status().calls.len(), 1);
        assert!(!b.on_air());
    }
    #[test]
    fn a_click_is_no_call() {
        let mut b = Bench::new(&[]);
        b.open(true);
        b.run(80);
        b.open(false);
        b.run(1000);
        assert!(b.sent().is_empty());
    }
    #[test]
    fn a_call_from_the_server() {
        let mut b = Bench::new(&[("courtesy", "beep"), ("tail", "120")]);
        for _ in 0..10 {
            b.voice("BBB, Joe");
            b.run(200);
        }
        assert!(b.on_air());
        assert_eq!(b.g.app.status().speaker, "BBB, Joe");
        b.server.send(Event::Idle).unwrap();
        b.run(3000);
        assert!(!b.on_air());
        let loud = b.radio.lock().unwrap().played.iter().filter(|b| level(b) > 3.0).count();
        assert!((50..56).contains(&loud), "{loud}");
        let c = b.g.app.status().calls[0].clone();
        assert_eq!((c.who.as_str(), c.ms, c.from_radio), ("BBB, Joe", 2000, false));
    }
    /// Lets somebody talk for a time while the server claims each packet to be
    /// a new call. Returns the time on air.
    fn flood(b: &mut Bench, seconds: u32) -> u32 {
        let mut on = 0;
        for _ in 0..seconds * 5 {
            b.server.send(Event::Idle).unwrap();
            b.voice("A");
            for _ in 0..5 {
                b.run(BLOCK_MS);
                on += if b.on_air() { BLOCK_MS } else { 0 };
            }
        }
        on
    }
    #[test]
    fn a_server_cannot_get_around_the_limit() {
        let mut b = Bench::new(&[("limit_out", "10")]);
        assert!(flood(&mut b, 300) < 11_000);
    }
    #[test]
    fn a_module_that_answers_late() {
        let mut b = Bench::new(&[]);
        b.radio.lock().unwrap().broken = true;
        b.g.app.act(Action::Settings(Box::new(b.g.app.settings())));
        b.run(1000);
        assert!(!b.g.ready);
        b.radio.lock().unwrap().broken = false;
        b.run(RETRY as u32);
        assert!(b.g.ready);
    }
    #[test]
    fn other_settings_do_not_change_the_room() {
        let mut b = Bench::new(&[("room", "Main")]);
        b.g.app.act(Action::Enter("Italia".into()));
        b.run(BLOCK_MS);
        b.g.app.change(|s| s.change(&[("volume".into(), "5".into())])).unwrap();
        b.run(BLOCK_MS);
        assert!(b.g.away);
    }
    #[test]
    fn stop_means_stop() {
        let mut b = Bench::new(&[]);
        for _ in 0..3 {
            b.voice("A");
            b.run(200);
            b.g.app.act(Action::Quiet);
            b.run(BLOCK_MS);
            assert!(!b.on_air());
        }
        b.voice("A");
        b.run(200);
        assert!(!b.on_air());
    }
    #[test]
    fn nothing_is_sent_while_the_program_changes() {
        let mut b = Bench::new(&[]);
        b.voice("A");
        b.run(400);
        assert!(b.on_air());
        b.g.app.update(5, &mut &b"12345"[..]).unwrap();
        b.run(BLOCK_MS);
        assert!(!b.on_air());
        b.g.app.act(Action::Test);
        b.voice("A");
        b.run(400);
        assert!(!b.on_air());
    }
    #[test]
    fn settings_are_never_lost() {
        let mut b = Bench::new(&[("rx_freq", "145.5")]);
        (0..30).for_each(|_| b.g.app.act(Action::Identify));
        b.g.app.change(|s| s.change(&[("rx_freq".into(), "146.5".into())])).unwrap();
        b.g.app.act(Action::Quiet);
        b.run(BLOCK_MS);
        assert_eq!(b.g.s.text(Key::RxFreq), "146.5");
    }
    #[test]
    fn the_transmitter_always_goes_off() {
        // The server falls silent without saying so.
        let mut b = Bench::new(&[("limit_out", "10")]);
        b.voice("A");
        b.run(5000);
        assert!(!b.on_air());
        // The server never stops.
        for _ in 0..60 {
            b.voice("A");
            b.run(200);
        }
        assert!(!b.on_air());
        for _ in 0..20 {
            b.voice("A");
            b.run(200);
            assert!(!b.on_air());
        }
        // Once it was quiet for a while, voice is welcome again.
        b.server.send(Event::Idle).unwrap();
        b.voice("A");
        b.run(200);
        assert!(!b.on_air());
        b.run(REST as u32);
        b.voice("A");
        b.run(200);
        assert!(b.on_air());
        b.g.app.act(Action::Quiet);
        b.voice("A");
        b.run(200);
        assert!(!b.on_air());
        b.server.send(Event::Idle).unwrap();
        b.voice("A");
        b.server.send(Event::Offline).unwrap();
        b.run(3000);
        assert!(!b.on_air());
    }
    #[test]
    fn never_with_a_broken_radio() {
        let mut b = Bench::new(&[]);
        b.radio.lock().unwrap().broken = true;
        b.g.app.act(Action::Settings(Box::default()));
        b.run(40);
        b.voice("A");
        b.g.app.act(Action::Test);
        b.open(true);
        b.run(2000);
        assert!(b.radio.lock().unwrap().played.is_empty() && b.sent().is_empty());
        assert_eq!(b.g.app.status().radio_trouble, "broken");
    }
    #[test]
    fn others_and_limits_end_our_call() {
        let mut b = Bench::new(&[("limit_in", "10")]);
        b.open(true);
        b.run(400);
        b.voice("A");
        b.run(400);
        assert_eq!(b.sent(), ["TX0", "RX0"]);
        assert!(!b.on_air());
        b.open(false);
        b.run(800);
        // The rest of that over is heard once the frequency is free.
        b.voice("A");
        b.run(200);
        assert!(b.on_air());
        b.server.send(Event::Idle).unwrap();
        b.run(2000);
        b.open(true);
        b.run(200);
        b.server.send(Event::Approved).unwrap();
        b.run(15_000);
        let s = b.sent();
        assert_eq!((s.len(), s.last().map(String::as_str)), (53, Some("RX0")));
        // An approval that comes too late is given back.
        b.server.send(Event::Approved).unwrap();
        b.run(40);
        assert_eq!(b.sent(), ["RX0"]);
    }
    #[test]
    fn rooms_by_dtmf() {
        let mut b = Bench::new(&[("dtmf", "1"), ("dtmf_rooms", "12=Italia"), ("return_minutes", "1")]);
        let mut call = |keys: &str| {
            b.open(true);
            b.run(200);
            b.radio.lock().unwrap().input.extend(dial(keys, 100, 100));
            b.run(200 * keys.len() as u32 + 200);
            b.open(false);
            b.run(5000);
            b.g.away
        };
        assert!(!call("#99#"));
        assert!(call("12*#12#"));
        assert!(!call("#0#"));
        assert!(call("#12#"));
        b.run(61_000);
        assert!(!b.g.away);
    }
    #[test]
    fn identification() {
        let mut b = Bench::new(&[("id_text", "E"), ("id_minutes", "1")]);
        b.run(120_000);
        assert!(b.radio.lock().unwrap().played.is_empty());
        let voice = |b: &mut Bench| {
            b.voice("A");
            b.server.send(Event::Idle).unwrap();
            b.run(3000);
            std::mem::take(&mut b.radio.lock().unwrap().played).len()
        };
        let with = voice(&mut b);
        let without = voice(&mut b);
        assert!(with > without, "{with} {without}");
        b.run(60_000);
        let later = b.radio.lock().unwrap().played.len();
        assert!((5..30).contains(&later), "{later}");
        b.run(120_000);
        assert_eq!(b.radio.lock().unwrap().played.len(), later);
    }
}
