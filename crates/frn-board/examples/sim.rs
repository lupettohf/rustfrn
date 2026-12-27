//! The board without a board: `sim PORT SETTINGS_FILE`. The radio receives
//! while the file `carrier` exists; what it would do is printed.
use frn_board::{
    app::{App, Info, System},
    audio::{level, Block},
    gateway::{Gateway, Hardware, Light},
    settings::{Key, Settings},
    web::Web,
};
use std::{
    io::Read,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{mpsc::sync_channel, Arc},
    time::{Duration, Instant},
};

struct Files {
    settings: PathBuf,
    start: Instant,
}
impl System for Files {
    fn save(&self, text: &str) -> Result<(), &'static str> {
        std::fs::write(&self.settings, text).map_err(|_| "The settings could not be saved")
    }
    fn restart(&self) {
        println!("restart");
    }
    fn random(&self, b: &mut [u8]) {
        std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(b)).expect("random numbers");
    }
    fn info(&self) -> Info {
        Info {
            version: env!("CARGO_PKG_VERSION"),
            board: "v2.0d – v2.1".into(),
            band: "vhf",
            address: "192.168.1.50".into(),
            wifi: "Home".into(),
            signal: -61,
            uptime: self.start.elapsed().as_secs(),
            memory: 141_000,
            setup_net: Path::new("setup").exists().then_some([127, 0, 0]),
        }
    }
    fn scan(&self) -> Vec<(String, i32)> {
        vec![("Home".into(), -61), ("Neighbours <3".into(), -80)]
    }
    fn update(&self, size: usize, data: &mut dyn Read) -> Result<(), &'static str> {
        let n = std::io::copy(data, &mut std::io::sink()).map_err(|_| "The file did not arrive completely")?;
        println!("update {n} of {size}");
        if n == size as u64 { Ok(()) } else { Err("The file did not arrive completely") }
    }
}

struct Radio {
    next: Instant,
    phase: f32,
    voice: u32,
}
impl Radio {
    fn wait(&mut self) {
        self.next += Duration::from_millis(40);
        std::thread::sleep(self.next.saturating_duration_since(Instant::now()));
    }
}
impl Hardware for Radio {
    fn configure(&mut self, s: &Settings) -> Result<(), &'static str> {
        s.channel().check(frn_board::board::Band::of(s.hz(Key::RxFreq)))
    }
    fn listen(&mut self) {
        println!("listen, voice {} ms", std::mem::take(&mut self.voice));
    }
    fn talk(&mut self) {
        println!("talk");
    }
    fn record(&mut self, b: &mut Block) {
        self.wait();
        let on = self.squelch_open();
        for v in b {
            self.phase = (self.phase + 700.0 / 8000.0).fract();
            *v = if on { ((self.phase * std::f32::consts::TAU).sin() * 9000.0) as i16 } else { 0 };
        }
    }
    fn play(&mut self, b: &Block) {
        self.wait();
        self.voice += if level(b) > 2.0 { 40 } else { 0 };
    }
    fn squelch_open(&mut self) -> bool {
        Path::new("carrier").exists()
    }
    fn ptt(&mut self, on: bool) {
        println!("ptt {on}");
    }
    fn light(&mut self, l: Light) {
        println!("light {l:?}");
    }
}

fn main() {
    let mut a = std::env::args().skip(1);
    let port: u16 = a.next().and_then(|p| p.parse().ok()).expect("port");
    let file = PathBuf::from(a.next().expect("settings file"));
    let settings = Settings::load(&std::fs::read_to_string(&file).unwrap_or_default());
    let app = Arc::new(App::new(settings, Box::new(Files { settings: file, start: Instant::now() })));
    let (tx, rx) = sync_channel(16);
    let link = app.link.clone();
    std::thread::spawn(move || link.run(&tx));
    let l = TcpListener::bind(("127.0.0.1", port)).expect("listen");
    let mut web = Web::new(app.clone());
    std::thread::spawn(move || web.run(&l));
    let mut g = Gateway::new(app, rx, Radio { next: Instant::now(), phase: 0.0, voice: 0 });
    loop {
        g.step();
    }
}
