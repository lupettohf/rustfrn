//! HTTP: request checks, login and the calls into the program.
use crate::{
    api::{self, ApiConfig, Limiter},
    auth::{origin, Auth},
    App, Frame, Route, Stream, WebConfig,
};
use axum::{
    body::{Body, Bytes},
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::{header, request::Parts, HeaderMap, HeaderValue, Method, Request, StatusCode, Uri},
    middleware::{from_fn_with_state, Next},
    response::{IntoResponse, Response},
    routing::{any, get, post},
    Extension, Router,
};
use frn_common::log::Logger;
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, Once, OnceLock, RwLock},
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, Semaphore};

const MAX_BODY: usize = 128 * 1024;
const MAX_CONNECTIONS: usize = 64;
/// One address may not take all of them. Browsers open about six.
const MAX_PER_ADDRESS: usize = 16;
/// Pages that talk or listen at the same time.
const MAX_STREAMS: usize = 8;
const MAX_FRAME: usize = 4096;
/// How often a stream is checked, and what it may send meanwhile; voice needs
/// 25 messages a second.
const STREAM_CHECK: Duration = Duration::from_secs(5);
const STREAM_FRAMES: u32 = 1000;
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
    connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

struct Web {
    cfg: WebConfig,
    cookie: String,
    auth: Auth,
    app: Arc<dyn App>,
    log: Arc<Logger>,
    /// Password checks use much memory and time: one after the other.
    checking: Semaphore,
    streams: Arc<Semaphore>,
    api: RwLock<ApiConfig>,
    limiter: Limiter,
}

/// Who sent a request, seen through trusted proxies.
#[derive(Clone, Copy)]
struct Client {
    ip: IpAddr,
    https: bool,
}
#[derive(Clone, Copy)]
struct Peer(IpAddr);

/// Dropping it ends the interface.
pub struct Handle {
    cfg: WebConfig,
    web: Arc<OnceLock<Arc<Web>>>,
    stop: Option<oneshot::Sender<()>>,
}
impl Drop for Handle {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

/// Follows a changed configuration. Password and API access are replaced in
/// place; other changes restart the interface, which ends all sessions.
pub fn refresh(running: &mut Option<Handle>, cfg: &WebConfig, app: impl FnOnce() -> Arc<dyn App>, log: &Arc<Logger>) {
    if let Some(h) = running {
        let mut same = cfg.clone();
        same.password_hash.clone_from(&h.cfg.password_hash);
        same.api = h.cfg.api.clone();
        // The end of the setup must not log anybody out.
        same.setup = h.cfg.setup;
        if let Some(w) = h.web.get().filter(|w| same == h.cfg && (cfg.password_hash.is_some() || !w.auth.has_own_password())) {
            if let Some(p) = &cfg.password_hash {
                w.auth.replace_hash(p);
            }
            *w.api.write().unwrap_or_else(|e| e.into_inner()) = cfg.api.clone();
            h.cfg = cfg.clone();
            return;
        }
    }
    *running = None;
    *running = start(cfg, app(), log.clone());
}

/// Runs the interface on a thread of its own. Problems are logged; they never
/// affect the program itself.
pub fn start(cfg: &WebConfig, app: Arc<dyn App>, log: Arc<Logger>) -> Option<Handle> {
    if !cfg.enabled && !cfg.api.enabled {
        return None;
    }
    let (stop, stopped) = oneshot::channel();
    let shared = Arc::new(OnceLock::new());
    let handle = Handle { cfg: cfg.clone(), web: shared.clone(), stop: Some(stop) };
    let cfg = cfg.clone();
    let errors = log.clone();
    let run = move || {
        let auth = match Auth::new(cfg.clone()) {
            Ok(a) => a,
            Err(e) => return log.error(&format!("Web interface is off: {e}")),
        };
        if cfg.enabled && !auth.has_own_password() {
            log.log(&format!("Web interface: the first password is in {}", cfg.first_password.display()));
        }
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(8).build() {
            Ok(rt) => rt,
            Err(e) => return log.error(&format!("Web interface is off: {e}")),
        };
        let kind = app.title().to_ascii_lowercase().replace(' ', "_");
        let cookie = format!("{kind}_{}", cfg.listen.first().map_or(0, SocketAddr::port));
        let listen = cfg.listen.clone();
        let api = RwLock::new(cfg.api.clone());
        let web = Arc::new(Web { cfg, cookie, auth, app, log, checking: Semaphore::new(1), streams: Arc::new(Semaphore::new(MAX_STREAMS)), api, limiter: Limiter::default() });
        let _ = shared.set(web.clone());
        rt.block_on(async move {
            let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
            let router = router(web.clone());
            let visitors = Arc::new(Visitors::default());
            let start = |a| tokio::spawn(listener(a, router.clone(), slots.clone(), visitors.clone(), web.clone()));
            let listeners: Vec<_> = listen.into_iter().map(start).collect();
            let _ = stopped.await;
            // Frees the ports for the successor.
            listeners.iter().for_each(tokio::task::JoinHandle::abort);
            // Lets the answer to the request that caused this get out.
            tokio::time::sleep(Duration::from_millis(300)).await;
        });
        rt.shutdown_timeout(Duration::from_millis(200));
    };
    if let Err(e) = std::thread::Builder::new().name("web".into()).spawn(run) {
        errors.error(&format!("Web interface is off: {e}"));
        return None;
    }
    Some(handle)
}

/// Open connections by address.
#[derive(Default)]
struct Visitors(Mutex<HashMap<IpAddr, usize>>);
struct Visit(Arc<Visitors>, IpAddr);

impl Visitors {
    fn enter(self: &Arc<Self>, ip: IpAddr) -> Option<Visit> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let n = m.entry(ip).or_default();
        if *n >= MAX_PER_ADDRESS {
            return None;
        }
        *n += 1;
        Some(Visit(self.clone(), ip))
    }
}
impl Drop for Visit {
    fn drop(&mut self) {
        let mut m = self.0 .0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.1);
            }
        }
    }
}

async fn listener(a: SocketAddr, router: Router, slots: Arc<Semaphore>, visitors: Arc<Visitors>, web: Arc<Web>) {
    let log = &web.log;
    let mut tries = 0u32;
    let l = loop {
        match tokio::net::TcpListener::bind(a).await {
            Ok(l) => break l,
            // A predecessor may need a moment to let go of the port.
            Err(e) => {
                tries = tries.saturating_add(1);
                if tries == 10 {
                    log.error(&format!("Web interface: {a}: {e}"));
                }
                tokio::time::sleep(Duration::from_millis(if tries < 10 { 100 } else { 5000 })).await;
            }
        }
    };
    log.log(&format!("Web interface: http://{a}/"));
    if !a.ip().is_loopback() {
        log.log("WARNING: The web interface can be reached from the network without encryption; put an HTTPS proxy in front of it");
    }
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else { return };
        let (s, peer) = match l.accept().await {
            Ok(c) => c,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let ip = peer.ip().to_canonical();
        // Behind a proxy everybody comes from the same address.
        let visit = if ip.is_loopback() || web.cfg.proxies.contains(&ip) {
            None
        } else {
            let Some(v) = visitors.enter(crate::auth::origin(ip)) else { continue };
            Some(v)
        };
        let service = router.clone().layer(Extension(Peer(ip)));
        tokio::spawn(async move {
            let _slot = (slot, visit);
            let service = hyper_util::service::TowerToHyperService::new(service);
            let c = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(10))
                .max_buf_size(32 * 1024)
                .serve_connection(TokioIo::new(s), service)
                .with_upgrades();
            // No connection may hold a slot for ever.
            let _ = tokio::time::timeout(Duration::from_secs(600), c).await;
        });
    }
}

fn router(web: Arc<Web>) -> Router {
    let mut pages = Router::new()
        .route("/", get(index))
        .route("/style.css", get(|| async { asset("text/css; charset=utf-8", include_str!("../assets/style.css")) }))
        .route("/ui.js", get(|| async { asset("text/javascript; charset=utf-8", include_str!("../assets/ui.js")) }))
        .route("/app.js", get(script))
        .route("/it.json", get(|| async { asset("application/json", include_str!("../assets/it.json")) }))
        .route("/de.json", get(|| async { asset("application/json", include_str!("../assets/de.json")) }))
        .route("/fr.json", get(|| async { asset("application/json", include_str!("../assets/fr.json")) }))
        .route("/icon.svg", get(|| async { asset("image/svg+xml", include_str!("../assets/icon.svg")) }))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/password", post(password))
        .route("/api/access", post(access))
        .route("/api/stream", get(stream))
        .route("/api/call/{method}", post(call));
    for (name, text) in web.app.files() {
        pages = pages.route(&format!("/{name}"), get(|| async { asset("text/javascript; charset=utf-8", text) }));
    }
    let api = Router::new().route("/api/v1", any(rest)).route("/api/v1/", any(rest)).route("/api/v1/{*path}", any(rest));
    let app = if web.cfg.enabled { pages.merge(api) } else { api };
    let app = app.layer(from_fn_with_state(web.clone(), guard)).with_state(web.clone());
    // Outside the router, because the path decides about the route.
    Router::new().fallback(move |req: Request<Body>| {
        let (app, base) = (app.clone(), web.cfg.base.clone());
        async move {
            // The addresses in the page are relative to the folder.
            if !base.is_empty() && req.uri().path() == base {
                let to = format!("{base}/");
                return (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, to)]).into_response();
            }
            tower_call(app, strip_base(req, &base)).await
        }
    })
}

async fn tower_call(app: Router, req: Request<Body>) -> Response {
    use tower::ServiceExt;
    app.oneshot(req).await.unwrap_or_else(|e| match e {})
}

/// Removes the path under which a proxy publishes us, if it has not done so.
fn strip_base(mut req: Request<Body>, base: &str) -> Request<Body> {
    if !base.is_empty() {
        let full = req.uri().path_and_query().map_or("/", |p| p.as_str());
        if let Some(rest) = full.strip_prefix(base).filter(|r| r.starts_with('/')) {
            if let Ok(u) = rest.parse::<Uri>() {
                *req.uri_mut() = u;
            }
        }
    }
    req
}

fn asset(kind: &'static str, text: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], text).into_response()
}
async fn script(State(w): State<Arc<Web>>) -> Response {
    asset("text/javascript; charset=utf-8", w.app.script())
}
async fn index(State(w): State<Arc<Web>>) -> Response {
    let page = include_str!("../assets/index.html").replace("{title}", w.app.title());
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response()
}

/// The host part of a `Host` header or an origin, without the port.
fn host_name(authority: &str) -> &str {
    if let Some(v6) = authority.strip_prefix('[') {
        return v6.split(']').next().unwrap_or("");
    }
    authority.rsplit_once(':').map_or(authority, |(h, _)| h)
}

/// A page elsewhere can point a name of its own at this machine (DNS
/// rebinding), so only names known to mean us are served. Plain addresses
/// cannot be faked that way.
fn host_allowed(authority: &str, hosts: &[String]) -> bool {
    let h = host_name(authority).to_ascii_lowercase();
    h == "localhost" || h.parse::<IpAddr>().is_ok() || hosts.contains(&h)
}

fn host(h: &HeaderMap) -> &str {
    h.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("")
}

/// Whether the browser names our own page as the sender. Proxies may replace
/// the host name, so the origin may also be one of the configured names.
fn own_origin(h: &HeaderMap, authority: &str, hosts: &[String]) -> Option<bool> {
    let o = h.get("origin")?.to_str().unwrap_or("?");
    Some(o.split_once("://").is_some_and(|(_, a)| {
        a.eq_ignore_ascii_case(authority) || hosts.contains(&host_name(a).to_ascii_lowercase())
    }))
}

/// What the browser itself says about the sender, if it does.
fn same_site(h: &HeaderMap) -> bool {
    h.get("sec-fetch-site").is_none_or(|s| s == "same-origin")
}

/// Whether a request may change something: sent by our own page, not by
/// another one that the user has open.
fn from_own_page(h: &HeaderMap, authority: &str, hosts: &[String]) -> bool {
    let get = |k: &str| h.get(k).map(|v| v.to_str().unwrap_or("?"));
    let origin_ok = own_origin(h, authority, hosts) != Some(false);
    let json = get("content-type").is_some_and(|t| t.split(';').next().is_some_and(|t| t.trim() == "application/json"));
    // Needs a CORS preflight from anywhere else, which is never granted.
    origin_ok && same_site(h) && json && get("x-frn").is_some()
}

/// Proxies add themselves at the end of `X-Forwarded-For`; the client is the
/// last address that is not one of them. Nobody else is believed.
fn client(peer: IpAddr, h: &HeaderMap, proxies: &[IpAddr], https: bool) -> Client {
    let mut c = Client { ip: peer, https };
    if !proxies.contains(&peer) {
        return c;
    }
    let list = |k: &str| h.get_all(k).iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(",");
    for a in list("x-forwarded-for").rsplit(',') {
        let Ok(ip) = a.trim().parse::<IpAddr>() else { break };
        c.ip = ip.to_canonical();
        if !proxies.contains(&c.ip) {
            break;
        }
    }
    c.https |= list("x-forwarded-proto").rsplit(',').next().is_some_and(|p| p.trim().eq_ignore_ascii_case("https"));
    c
}

fn fail(code: StatusCode, text: impl Into<String>) -> Response {
    (code, axum::Json(json!({ "error": text.into() }))).into_response()
}

async fn guard(State(w): State<Arc<Web>>, Extension(Peer(peer)): Extension<Peer>, mut req: Request<Body>, next: Next) -> Response {
    let who = client(peer, req.headers(), &w.cfg.proxies, w.cfg.https);
    if req.headers().contains_key("x-forwarded-for") && !w.cfg.proxies.contains(&peer) {
        static WARNED: Once = Once::new();
        WARNED.call_once(|| {
            w.log.log(&format!("WARNING: Requests from {peer} come through a proxy; if it is yours, add this address to WebTrustedProxies"));
        });
    }
    req.extensions_mut().insert(who);
    let rest = req.uri().path().starts_with("/api/v1");
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("").to_owned();
    let mut r = if !host_allowed(&host, &w.cfg.hosts) {
        fail(StatusCode::MISDIRECTED_REQUEST, "This host name is not allowed. Add it to WebHosts in the section [Web].")
    } else if !rest && req.method() == Method::POST && !from_own_page(req.headers(), &host, &w.cfg.hosts) {
        fail(StatusCode::FORBIDDEN, "The request did not come from this page.")
    } else {
        let (parts, body) = req.into_parts();
        // Reading must not take for ever either.
        match tokio::time::timeout(Duration::from_secs(20), axum::body::to_bytes(body, MAX_BODY)).await {
            Ok(Ok(b)) => next.run(Request::from_parts(parts, Body::from(b))).await,
            _ => fail(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large or too slow."),
        }
    };
    let h = r.headers_mut();
    for (k, v) in [
        (header::CONTENT_SECURITY_POLICY, POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    h.insert("permissions-policy", HeaderValue::from_static("microphone=(self), camera=(), geolocation=()"));
    h.insert("cross-origin-opener-policy", HeaderValue::from_static("same-origin"));
    h.entry("cross-origin-resource-policy").or_insert(HeaderValue::from_static("same-origin"));
    r
}

impl Web {
    fn token<'a>(&self, h: &'a HeaderMap) -> Option<&'a str> {
        h.get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().split_once('='))
            .find(|(k, _)| *k == self.cookie)
            .map(|(_, v)| v)
    }
    fn session(&self, h: &HeaderMap) -> bool {
        self.token(h).is_some_and(|t| self.auth.valid(t))
    }
    fn set_cookie(&self, https: bool, token: &str, more: &str) -> [(header::HeaderName, String); 1] {
        let secure = if https { "; Secure" } else { "" };
        [(header::SET_COOKIE, format!("{}={token}; Path=/; HttpOnly; SameSite=Strict{secure}{more}", self.cookie))]
    }
    fn api(&self) -> ApiConfig {
        self.api.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn parse(body: &Bytes) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

/// Runs something slow away from the network thread.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(f).await.ok()
}

type Who = Extension<Client>;

fn must_wait(w: &Web, ip: IpAddr) -> Option<Response> {
    let s = w.auth.wait(ip);
    (s > 0).then(|| fail(StatusCode::TOO_MANY_REQUESTS, format!("Too many wrong passwords. Try again in {s} seconds.")))
}

async fn login(State(w): State<Arc<Web>>, Extension(who): Who, body: Bytes) -> Response {
    let Ok(_turn) = w.checking.acquire().await else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
    if let Some(r) = must_wait(&w, who.ip) {
        return r;
    }
    let password = parse(&body)["password"].as_str().unwrap_or("").to_owned();
    let web = w.clone();
    match blocking(move || web.auth.login(who.ip, &password)).await {
        Some(Ok(Some(t))) => {
            w.log.log(&format!("Web interface: login from {}", who.ip));
            (w.set_cookie(who.https, &t, ""), axum::Json(json!({}))).into_response()
        }
        Some(Ok(None)) => {
            w.log.log(&format!("Web interface: wrong password from {}", who.ip));
            fail(StatusCode::UNAUTHORIZED, "That password is not right.")
        }
        _ => fail(StatusCode::INTERNAL_SERVER_ERROR, "The password could not be checked."),
    }
}

async fn logout(State(w): State<Arc<Web>>, Extension(who): Who, headers: HeaderMap) -> Response {
    if let Some(t) = w.token(&headers) {
        w.auth.logout(t);
    }
    (w.set_cookie(who.https, "", "; Max-Age=0"), axum::Json(json!({}))).into_response()
}

async fn password(State(w): State<Arc<Web>>, Extension(who): Who, headers: HeaderMap, body: Bytes) -> Response {
    if !w.session(&headers) {
        return fail(StatusCode::UNAUTHORIZED, "Log in first.");
    }
    let Ok(_turn) = w.checking.acquire().await else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
    if let Some(r) = must_wait(&w, who.ip) {
        return r;
    }
    let v = parse(&body);
    let text = |k: &str| v[k].as_str().unwrap_or("").to_owned();
    let (old, new, web) = (text("old"), text("new"), w.clone());
    match blocking(move || web.auth.change(who.ip, &old, &new)).await {
        Some(Ok(t)) => {
            w.log.log(&format!("Web interface: password changed from {}", who.ip));
            (w.set_cookie(who.https, &t, ""), axum::Json(json!({}))).into_response()
        }
        Some(Err(e)) => fail(StatusCode::BAD_REQUEST, e),
        None => fail(StatusCode::INTERNAL_SERVER_ERROR, "The password could not be changed."),
    }
}

async fn call(State(w): State<Arc<Web>>, Path(method): Path<String>, headers: HeaderMap, body: Bytes) -> Response {
    if !w.session(&headers) {
        return fail(StatusCode::UNAUTHORIZED, "Log in first.");
    }
    let args = parse(&body);
    let own_password = w.auth.has_own_password();
    let web = w.clone();
    match blocking(move || web.app.call(&method, &args)).await {
        Some(Ok(mut v)) => {
            if let Some(o) = v.as_object_mut() {
                o.insert("own_password".into(), own_password.into());
            }
            axum::Json(v).into_response()
        }
        Some(Err(e)) => fail(StatusCode::BAD_REQUEST, e),
        None => fail(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

/// Browsers let any page open such a connection, and send our cookie along to
/// some of them: only our own page may.
async fn stream(State(w): State<Arc<Web>>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    if own_origin(&headers, host(&headers), &w.cfg.hosts) != Some(true) || !same_site(&headers) {
        return fail(StatusCode::FORBIDDEN, "The request did not come from this page.");
    }
    let Some(token) = w.token(&headers).filter(|t| w.auth.valid(t)).map(str::to_owned) else {
        return fail(StatusCode::UNAUTHORIZED, "Log in first.");
    };
    let Ok(slot) = w.streams.clone().try_acquire_owned() else {
        // Pages cannot read the answer to a refused upgrade.
        return upgrade.on_upgrade(|mut ws| async move {
            let why = json!({ "refused": "Too many browsers are listening." });
            let _ = tokio::time::timeout(STREAM_CHECK, ws.send(Message::Text(why.to_string().into()))).await;
        });
    };
    let web = w.clone();
    match blocking(move || web.app.stream()).await {
        Some(Ok(s)) => upgrade.max_message_size(MAX_FRAME).max_frame_size(MAX_FRAME).on_upgrade(move |ws| async move {
            let _slot = slot;
            pump(ws, s, &w, &token).await;
        }),
        Some(Err(e)) => fail(StatusCode::NOT_FOUND, e),
        None => fail(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

/// Carries messages both ways until one side ends or the login does.
async fn pump(mut ws: WebSocket, mut s: Stream, w: &Web, token: &str) {
    let mut check = tokio::time::interval(STREAM_CHECK);
    let (mut heard, mut frames) = (Instant::now(), 0);
    loop {
        let out = tokio::select! {
            m = ws.recv() => {
                heard = Instant::now();
                frames += 1;
                match m {
                    _ if frames > STREAM_FRAMES => return,
                    Some(Ok(Message::Text(t))) => (s.input)(Frame::Text(t.as_str().to_owned())),
                    Some(Ok(Message::Binary(b))) => (s.input)(Frame::Data(b.into())),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                }
                continue;
            }
            t = s.replies.recv() => match t {
                Some(t) => Message::Text(t.into()),
                None => return,
            },
            d = s.output.recv() => match d {
                Some(d) => Message::Binary(d.into()),
                None => return,
            },
            _ = check.tick() => {
                frames = 0;
                if heard.elapsed() > 4 * STREAM_CHECK || !w.auth.valid(token) {
                    return;
                }
                Message::Ping(Bytes::new())
            }
        };
        if !matches!(tokio::time::timeout(STREAM_CHECK, ws.send(out)).await, Ok(Ok(()))) {
            return;
        }
    }
}

/// Shows and changes the access to the REST API.
async fn access(State(w): State<Arc<Web>>, Extension(who): Who, headers: HeaderMap, body: Bytes) -> Response {
    if !w.session(&headers) {
        return fail(StatusCode::UNAUTHORIZED, "Log in first.");
    }
    let args = parse(&body);
    let mut token = None;
    if args.as_object().is_some_and(|o| !o.is_empty()) {
        let web = w.clone();
        // One change at a time: each reads and writes the whole file.
        let Ok(_turn) = w.checking.acquire().await else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
        match blocking(move || api::change(&web.cfg.ini, &args)).await {
            Some(Ok((cfg, t))) => {
                w.log.log(&format!("Web interface: REST API access changed from {}", who.ip));
                *w.api.write().unwrap_or_else(|e| e.into_inner()) = cfg;
                token = t;
            }
            Some(Err(e)) => return fail(StatusCode::BAD_REQUEST, e),
            None => return fail(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
        }
    }
    let cfg = w.api();
    let mut v = cfg.describe();
    v["routes"] = api::catalogue(w.app.routes(), &cfg);
    v["token"] = token.into();
    axum::Json(v).into_response()
}

fn bearer_token(h: &HeaderMap) -> Option<&str> {
    let (kind, token) = h.get(header::AUTHORIZATION)?.to_str().ok()?.split_once(' ')?;
    kind.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

/// Calls an endpoint, if the token or the public access allows it.
async fn call_route(w: &Arc<Web>, cfg: &ApiConfig, route: &Route, token: Option<&str>, args: Value) -> Response {
    match cfg.permits(token, route.scope) {
        Err(false) => {
            let mut r = fail(StatusCode::UNAUTHORIZED, "A valid access token is needed.");
            r.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            r
        }
        Err(true) => fail(StatusCode::FORBIDDEN, format!("The token does not have the scope {}.", route.scope)),
        Ok(()) => {
            let (web, call) = (w.clone(), route.call);
            match blocking(move || web.app.call(call, &args)).await {
                Some(Ok(v)) => axum::Json(v).into_response(),
                Some(Err(e)) => fail(StatusCode::BAD_REQUEST, e),
                None => fail(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
            }
        }
    }
}

async fn rest(State(w): State<Arc<Web>>, Extension(who): Who, parts: Parts, body: Bytes) -> Response {
    let cfg = w.api();
    if !cfg.enabled {
        return fail(StatusCode::NOT_FOUND, "The REST API is switched off.");
    }
    if !w.limiter.allow(origin(who.ip)) {
        let mut r = fail(StatusCode::TOO_MANY_REQUESTS, "Too many requests.");
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return r;
    }
    let path = parts.uri.path().strip_prefix("/api/v1").unwrap_or("");
    let method = if parts.method == Method::HEAD { "GET" } else { parts.method.as_str() };
    let mut open = false;
    let mut r = if path.trim_matches('/').is_empty() {
        axum::Json(json!({ "program": w.app.title(), "endpoints": api::catalogue(w.app.routes(), &cfg) })).into_response()
    } else if !body.is_empty() && !parse(&body).is_object() {
        fail(StatusCode::BAD_REQUEST, "The body has to be a JSON object.")
    } else {
        match api::find(w.app.routes(), method, path, parse(&body)) {
            Err(true) => fail(StatusCode::METHOD_NOT_ALLOWED, "This method is not possible here."),
            Err(false) => fail(StatusCode::NOT_FOUND, "There is no such endpoint. GET /api/v1 lists them."),
            Ok((route, args)) => {
                open = cfg.public.iter().any(|s| s == route.scope);
                call_route(&w, &cfg, route, bearer_token(&parts.headers), args).await
            }
        }
    };
    if open {
        // Public anyway: other web sites may show it.
        r.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        r.headers_mut().insert("cross-origin-resource-policy", HeaderValue::from_static("cross-origin"));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use frn_common::ini::Ini;
    use std::io::{Read, Write};

    struct Echo;
    impl App for Echo {
        fn script(&self) -> &'static str {
            "1"
        }
        fn title(&self) -> &'static str {
            "FRN Test"
        }
        fn routes(&self) -> &'static [Route] {
            &[
                Route { method: "GET", path: "/status", scope: "status", call: "status", fixed: "", about: "" },
                Route { method: "GET", path: "/clients/{id}", scope: "clients", call: "client", fixed: "", about: "" },
            ]
        }
        fn call(&self, method: &str, args: &Value) -> Result<Value, String> {
            if method == "bad" { Err("no".into()) } else { Ok(json!({ "m": method, "a": args })) }
        }
    }

    #[test]
    fn hosts_and_origins() {
        let extra = ["radio.example".to_owned()];
        for ok in ["localhost:80", "127.0.0.1", "[::1]:8024", "192.168.1.5:1", "Radio.Example"] {
            assert!(host_allowed(ok, &extra), "{ok}");
        }
        for bad in ["", "evil.example", "localhost.evil.example:8024", "127.0.0.1.evil.example"] {
            assert!(!host_allowed(bad, &extra), "{bad}");
        }
    }

    #[test]
    fn behind_a_proxy() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "6.6.6.6, 1.2.3.4, 10.0.0.2".parse().unwrap());
        h.insert("x-forwarded-proto", "https".parse().unwrap());
        let trusted = [ip("127.0.0.1"), ip("10.0.0.2")];
        let c = client(ip("127.0.0.1"), &h, &trusted, false);
        assert_eq!((c.ip, c.https), (ip("1.2.3.4"), true));
        // Headers from anybody else count for nothing.
        let c = client(ip("5.5.5.5"), &h, &trusted, false);
        assert_eq!((c.ip, c.https), (ip("5.5.5.5"), false));
        // The proxy put its own idea of the host name into the request.
        let mut h = HeaderMap::new();
        for (k, v) in [("origin", "https://radio.example"), ("content-type", "application/json"), ("x-frn", "1")] {
            h.insert(k, v.parse().unwrap());
        }
        assert!(from_own_page(&h, "127.0.0.1:8024", &["radio.example".into()]));
        assert!(!from_own_page(&h, "127.0.0.1:8024", &[]));
        let path = |p: &str| strip_base(Request::get(p).body(Body::empty()).unwrap(), "/frn").uri().to_string();
        assert_eq!([path("/frn/api/x?y=1"), path("/frn/"), path("/api/x"), path("/frnx/")], ["/api/x?y=1", "/", "/api/x", "/frnx/"]);
    }

    #[test]
    fn whole_interface() {
        let dir = std::env::temp_dir().join(format!("frnweb-http-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.ini");
        // Any free port.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        std::fs::write(&path, "[A]\nb=1\n").unwrap();
        let cfg = WebConfig::from_ini(&Ini::load(&path).unwrap(), path, dir.join("pw"), port).unwrap();
        let handle = start(&cfg, Arc::new(Echo), Arc::new(Logger::stdout())).unwrap();
        let raw = |text: String| {
            let mut s = loop {
                match std::net::TcpStream::connect(("127.0.0.1", port)) {
                    Ok(s) => break s,
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            };
            s.write_all(text.as_bytes()).unwrap();
            let mut o = String::new();
            let _ = s.read_to_string(&mut o);
            o
        };
        let post = |path: &str, headers: &str, body: &str| {
            raw(format!(
                "POST {path} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
                body.len()
            ))
        };
        let own = "Content-Type: application/json\r\nX-Frn: 1\r\n";
        let page = raw("GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n".into());
        assert!(page.starts_with("HTTP/1.1 200") && page.contains("frame-ancestors 'none'") && page.contains("FRN Test"));
        assert!(raw("GET / HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n".into()).starts_with("HTTP/1.1 421"));
        assert!(post("/api/call/x", own, "{}").starts_with("HTTP/1.1 401"));
        assert!(post("/api/password", own, "{}").starts_with("HTTP/1.1 401"));
        let pw = std::fs::read_to_string(dir.join("pw")).unwrap();
        let body = json!({ "password": pw.trim() }).to_string();
        // Another site cannot log in or do anything else.
        for h in [
            "Content-Type: application/json\r\n",
            "Content-Type: text/plain\r\nX-Frn: 1\r\n",
            &format!("{own}Origin: http://evil.example\r\n"),
            &format!("{own}Origin: null\r\n"),
            &format!("{own}Sec-Fetch-Site: cross-site\r\n"),
            // Another port of this machine is another site.
            &format!("{own}Origin: http://localhost:1\r\n"),
        ] {
            assert!(post("/api/login", h, &body).starts_with("HTTP/1.1 403"), "{h}");
        }
        assert!(post("/api/login", own, r#"{"password":"no"}"#).starts_with("HTTP/1.1 401"));
        let ok = post("/api/login", &format!("{own}Origin: http://localhost:{port}\r\nSec-Fetch-Site: same-origin\r\n"), &body);
        assert!(ok.starts_with("HTTP/1.1 200") && ok.contains("HttpOnly; SameSite=Strict"), "{ok}");
        let cookie = ok.lines().find_map(|l| l.strip_prefix("set-cookie: ")).unwrap().split(';').next().unwrap();
        let own = format!("{own}Cookie: other=1; {cookie}\r\n");
        let r = post("/api/call/hello", &own, r#"{"x":1}"#);
        assert!(r.starts_with("HTTP/1.1 200") && r.contains(r#""m":"hello""#) && r.contains(r#""own_password":false"#), "{r}");
        assert!(post("/api/call/bad", &own, "{}").starts_with("HTTP/1.1 400"));
        // The REST API: off at first, then public and private scopes.
        let api = |path: &str, headers: &str| raw(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{headers}\r\n"));
        assert!(api("/api/v1/status", "").starts_with("HTTP/1.1 404"));
        let r = post("/api/access", &own, r#"{"enabled":true,"public":["status"],"create":{"name":"t","scopes":["clients"]}}"#);
        let token = r.split("\"token\":\"").nth(1).unwrap().split('"').next().unwrap();
        let r = api("/api/v1/status", "");
        assert!(r.starts_with("HTTP/1.1 200") && r.contains("access-control-allow-origin: *"), "{r}");
        // A login is no token, and the other way round.
        assert!(api("/api/v1/clients/a%20b", &format!("Cookie: {cookie}\r\n")).starts_with("HTTP/1.1 401"));
        let bearer = format!("Authorization: Bearer {token}\r\n");
        let r = api("/api/v1/clients/a%20b", &bearer);
        assert!(r.contains(r#""id":"a b""#) && !r.contains("access-control"), "{r}");
        assert!(post("/api/call/x", &format!("Content-Type: application/json\r\nX-Frn: 1\r\n{bearer}"), "{}").starts_with("HTTP/1.1 401"));
        assert!(raw("GET /api/v1/status HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n".into()).starts_with("HTTP/1.1 421"));
        assert!(post("/api/call/x", &own, &"x".repeat(MAX_BODY + 1)).starts_with("HTTP/1.1 413"));
        assert!(post("/api/logout", &own, "{}").starts_with("HTTP/1.1 200"));
        assert!(post("/api/call/x", &own, "{}").starts_with("HTTP/1.1 401"));
        // New access rights reach the running interface; others restart it.
        let mut handle = Some(handle);
        let mut new = cfg.clone();
        new.api.enabled = false;
        refresh(&mut handle, &new, || panic!("no restart"), &Arc::new(Logger::stdout()));
        assert!(api("/api/v1/status", "").starts_with("HTTP/1.1 404"));
        drop(handle);
        std::thread::sleep(Duration::from_millis(900));
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
