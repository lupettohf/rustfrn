//! The page of the board as a visitor, or an attacker, sees it.
use frn_board::{
    app::{Action, App, Info, System},
    settings::{Key, Settings},
    web::Web,
};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc, Mutex,
    },
};

#[derive(Default)]
struct Fake {
    saved: Mutex<String>,
    installed: Mutex<usize>,
    setup: AtomicBool,
    dice: AtomicU8,
}
struct Handle(Arc<Fake>);
impl System for Handle {
    fn save(&self, t: &str) -> Result<(), &'static str> {
        *self.0.saved.lock().unwrap() = t.into();
        Ok(())
    }
    fn restart(&self) {}
    fn random(&self, b: &mut [u8]) {
        b.fill(self.0.dice.fetch_add(1, Ordering::Relaxed));
    }
    fn info(&self) -> Info {
        Info { setup_net: self.0.setup.load(Ordering::Relaxed).then_some([127, 0, 0]), ..Info::default() }
    }
    fn scan(&self) -> Vec<(String, i32)> {
        vec![("a\"b".into(), -5)]
    }
    fn update(&self, _: usize, d: &mut dyn Read) -> Result<(), &'static str> {
        let mut v = Vec::new();
        d.read_to_end(&mut v).map_err(|_| "lost")?;
        *self.0.installed.lock().unwrap() = v.len();
        Ok(())
    }
}

struct Site {
    at: SocketAddr,
    app: Arc<App>,
    fake: Arc<Fake>,
}

fn site() -> Site {
    let fake = Arc::new(Fake::default());
    let app = Arc::new(App::new(Settings::default(), Box::new(Handle(fake.clone()))));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    let mut web = Web::new(app.clone());
    std::thread::spawn(move || web.run(&l));
    Site { at, app, fake }
}

impl Site {
    fn raw(&self, text: &[u8]) -> (u16, String) {
        let mut s = TcpStream::connect(self.at).unwrap();
        s.write_all(text).unwrap();
        let mut o = Vec::new();
        let _ = s.read_to_end(&mut o);
        let o = String::from_utf8_lossy(&o).into_owned();
        (o.get(9..12).and_then(|c| c.parse().ok()).unwrap_or(0), o)
    }
    fn get(&self, path: &str, cookie: &str) -> (u16, String) {
        self.raw(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nCookie: frn={cookie}\r\n\r\n").as_bytes())
    }
    fn post(&self, path: &str, cookie: &str, body: &str) -> (u16, String) {
        self.raw(
            format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-FRN: 1\r\nCookie: frn={cookie}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
    }
    /// Sets the first password and returns the session.
    fn set_up(&self) -> String {
        self.fake.setup.store(true, Ordering::Relaxed);
        let (code, o) = self.post("/api/password", "", "new=correct+horse");
        assert_eq!(code, 200, "{o}");
        self.fake.setup.store(false, Ordering::Relaxed);
        cookie(&o)
    }
}
fn cookie(o: &str) -> String {
    assert!(o.contains("; HttpOnly; SameSite=Strict"));
    o.split_once("Set-Cookie: frn=").unwrap().1.split(';').next().unwrap().into()
}

#[test]
fn first_password_only_from_the_boards_own_network() {
    let s = site();
    assert_eq!(s.post("/api/password", "", "new=correct+horse").0, 403);
    assert_eq!(s.post("/api/login", "", "password=").0, 403);
    assert_eq!(s.get("/api/settings", "").0, 401);
    let c = s.set_up();
    assert_eq!(s.get("/api/settings", &c).0, 200);
    s.fake.setup.store(true, Ordering::Relaxed);
    assert_eq!(s.post("/api/password", "", "new=another+one").0, 401);
    let saved = s.fake.saved.lock().unwrap().clone();
    assert!(saved.contains("page_hash=") && !saved.contains("horse"));
}

#[test]
fn passwords_and_sessions() {
    let s = site();
    let c = s.set_up();
    assert_eq!(s.post("/api/password", &c, "old=wrong&new=new+password").0, 403);
    assert_eq!(s.post("/api/password", &c, "old=correct+horse&new=short").0, 400);
    let (code, o) = s.post("/api/password", &c, "old=correct+horse&new=new+password");
    assert_eq!(code, 200);
    // The old session is gone.
    assert_eq!(s.get("/api/settings", &c).0, 401);
    let c = cookie(&o);
    assert_eq!(s.post("/api/logout", &c, "").0, 200);
    assert_eq!(s.get("/api/settings", &c).0, 401);
    for _ in 0..5 {
        assert_eq!(s.post("/api/login", "", "password=guess").0, 403);
    }
    assert_eq!(s.post("/api/login", "", "password=new+password").0, 429);
}

#[test]
fn requests_of_other_pages() {
    let s = site();
    let c = s.set_up();
    let post = |h: &str| s.raw(format!("POST /api/restart HTTP/1.1\r\n{h}\r\nCookie: frn={c}\r\nContent-Length: 0\r\n\r\n").as_bytes()).0;
    assert_eq!(post("Host: 127.0.0.1\r\nX-FRN: 1\r\nOrigin: http://127.0.0.1"), 200);
    assert_eq!(post("Host: 127.0.0.1"), 403);
    assert_eq!(post("Host: 127.0.0.1\r\nX-FRN: 1\r\nOrigin: http://evil.example"), 403);
    assert_eq!(post("Host: evil.example\r\nX-FRN: 1"), 421);
    assert_eq!(post("Host: frn-radio.local\r\nX-FRN: 1"), 200);
    assert_eq!(s.get("/api/restart", &c).0, 404);
}

#[test]
fn settings_and_actions() {
    let s = site();
    let c = s.set_up();
    let (_, o) = s.post("/api/settings", &c, "wifi1=Caf%C3%A9&wifi_pass1=secret%2612&rx_freq=145,5");
    assert!(o.ends_with("{\"restart\":true}"), "{o}");
    let now = s.app.settings();
    assert_eq!((now.text(Key::Wifi1), now.text(Key::WifiPass1), now.hz(Key::RxFreq)), ("Café", "secret&12", 145_500_000));
    let (_, o) = s.get("/api/settings", &c);
    assert!(!o.contains("secret&12") && !o.contains("page_hash") && o.contains("\"Café\""));
    let (code, o) = s.post("/api/settings", &c, "volume=3&port=0");
    assert!(code == 400 && o.contains("\"field\":\"port\""));
    assert_eq!(s.app.settings().text(Key::Volume), "0");
    for bad in ["page_hash=x", "learned=evil:1", "room=a%0Aport%3D1", "room=%zz", "room", "room=%ff"] {
        assert_eq!(s.post("/api/settings", &c, bad).0, 400, "{bad}");
    }
    assert!(s.get("/api/scan", &c).1.ends_with("[{\"name\":\"a\\\"b\",\"signal\":-5}]"));
    assert_eq!(s.post("/api/action", &c, "name=enter&room=Nowhere").0, 400);
    assert_eq!(s.post("/api/action", &c, "name=test").0, 200);
    let mut l = std::iter::from_fn(|| s.app.next_action());
    assert!(l.any(|a| a == Action::Test));
}

#[test]
fn the_public_sees_only_what_it_may() {
    let s = site();
    let c = s.set_up();
    s.app.status().speaker = "AAA".into();
    let (code, o) = s.get("/api/state", "");
    assert!(code == 200 && !o.contains("AAA") && !o.contains("info"));
    assert_eq!(s.post("/api/settings", &c, "public_status=1").0, 200);
    let (_, o) = s.get("/api/state", "");
    assert!(o.contains("AAA") && !o.contains("\"info\"") && o.contains("\"user\":false"));
    assert!(s.get("/api/state", &c).1.contains("\"info\""));
    assert_eq!(s.post("/api/action", "", "name=test").0, 401);
}

#[test]
fn a_new_program() {
    let s = site();
    let c = s.set_up();
    let data = "x".repeat(50_000);
    assert_eq!(s.post("/api/update", "", &data).0, 401);
    assert_eq!(s.post("/api/update", &c, &data).0, 200);
    assert_eq!(*s.fake.installed.lock().unwrap(), 50_000);
    assert_eq!(s.raw(format!("POST /api/update HTTP/1.1\r\nHost: 127.0.0.1\r\nX-FRN: 1\r\nCookie: frn={c}\r\nContent-Length: 99999999\r\n\r\n").as_bytes()).0, 413);
}

#[test]
fn broken_requests() {
    let s = site();
    let c = s.set_up();
    assert_eq!(s.raw(&[b"GET / HTTP/1.1\r\nX: ".to_vec(), vec![b'a'; 3000]].concat()).0, 431);
    assert_eq!(s.raw(b"PUT / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").0, 405);
    assert_eq!(s.raw(b"GET / HTTP/1.1\r\n\r\n").0, 421);
    assert_eq!(s.raw(b"\xff\xfe\r\n\r\n").0, 400);
    assert_eq!(s.raw(b"POST /api/login HTTP/1.1\r\nHost: 127.0.0.1\r\nX-FRN: 1\r\nContent-Length: 1\r\n\r\nabc").0, 400);
    assert_eq!(s.raw(b"POST /api/login HTTP/1.1\r\nHost: 127.0.0.1\r\nX-FRN: 1\r\nContent-Length: -1\r\n\r\n").0, 400);
    assert_eq!(s.raw(format!("POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1\r\nX-FRN: 1\r\nCookie: frn={c}\r\nContent-Length: 90000\r\n\r\n").as_bytes()).0, 413);
    assert_eq!(s.get("/../Cargo.toml", &c).0, 404);
    // Many tiny fields would need much memory.
    assert_eq!(s.post("/api/login", "", &"=&".repeat(600)).0, 400);
    assert_eq!(s.post("/api/login", "", &"=&".repeat(1000)).0, 413);
    assert_eq!(s.post("/api/settings", &c, &"=&".repeat(2900)).0, 400);
    // Those who say nothing do not keep others waiting.
    let idle: Vec<_> = (0..8).map(|_| TcpStream::connect(s.at).unwrap()).collect();
    let start = std::time::Instant::now();
    assert_eq!(s.get("/", "").0, 200);
    assert!(start.elapsed().as_millis() < 500);
    drop(idle);
}

#[test]
fn a_call_newer_than_the_clock() {
    let s = site();
    let c = s.set_up();
    s.app.status().calls.push_front(frn_board::app::Call { at: 5000, ms: 900, ..Default::default() });
    assert!(s.get("/api/state", &c).1.contains("\"ago\":0,\"secs\":1}]"));
}

#[test]
fn deleted_settings_stay_deleted() {
    let s = site();
    let c = s.set_up();
    assert_eq!(s.post("/api/reset", &c, "").0, 200);
    s.app.remember(Key::Learned, "backup:1");
    assert!(!s.fake.saved.lock().unwrap().contains("page_hash=2"));
    assert_eq!(s.app.settings().text(Key::PageHash), "");
}
