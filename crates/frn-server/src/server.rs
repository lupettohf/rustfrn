//! Process life cycle: daemon, PID file, listeners, signals and the main loop.
use crate::{web::WebApp, 
    cause::Cause,
    cli::{self, Start, StartRequest},
    config::{local_ip, Config, ManagerMode},
    conn::{self, Event, Limits},
    hub::{Hub, TICK},
};
use frn_common::{process::{self, daemonize, Daemon}, log::Logger, value::IpVersion};
use std::{
    io::Write,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, task::JoinHandle};

pub fn start(r: &StartRequest) -> i32 {
    let fail = |code: i32, e: &str| {
        println!("ERROR: {e}");
        code
    };
    let cfg = match Config::load(&r.config) {
        Ok(c) => c,
        Err(e) => return fail(3, &e),
    };
    let (rooms, notes) = match cli::load_rooms(&cfg) {
        Ok(v) => v,
        Err(e) => return fail(3, &e),
    };
    if r.pid_file && r.mode != Start::Debug {
        if let Ok(pid) = process::read_pid(&cfg.pid_file) {
            if pid != std::process::id() as i32 && process::running(&cfg.pid_file, pid) {
                return fail(4, &format!("FRNServer{} already running? (check {})", if r.mode == Start::Daemon { " daemon" } else { "" }, cfg.pid_file.display()));
            }
        }
    }
    let mut ready = None;
    if r.mode == Start::Daemon {
        match daemonize() {
            Ok(Daemon::Parent(code)) => return code,
            Ok(Daemon::Child(w)) => ready = Some(w),
            Err(e) => return fail(5, &format!("daemon: {e}")),
        }
    }
    let log = if r.mode == Start::Debug {
        Logger::stdout()
    } else {
        match Logger::file(cfg.log_file.clone()) {
            Ok(l) => l,
            Err(e) => return fail(6, &format!("Log file \"{}\": {e}", cfg.log_file.display())),
        }
    };
    let log = Arc::new(log);
    let mut pid_lock = None;
    if r.pid_file {
        match process::claim_pid(&cfg.pid_file) {
            Ok(f) => pid_lock = Some(f),
            Err(e) => log.error(&format!("PID file \"{}\": {e}", cfg.pid_file.display())),
        }
    }
    if let Some(mut w) = ready {
        let line = format!(
            "{} [{}] started as daemon with PID={} [{}]",
            cli::FULL_NAME,
            cfg.path.display(),
            std::process::id(),
            cfg.pid_file.display()
        );
        log.raw(&line);
        let _ = w.write_all(line.as_bytes());
    }
    banner(&log, &cfg);
    if cfg.web.setup {
        log.log("The server stays closed until the setup on the web page is finished");
    }
    let pid_file = cfg.pid_file.clone();
    let threads = std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 4);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(threads).enable_all().build();
    let code = match rt {
        Ok(rt) => {
            rt.block_on(serve(cfg, rooms, notes, log));
            // Do not wait for tasks that are blocked on a peer.
            rt.shutdown_timeout(Duration::from_millis(200));
            0
        }
        Err(e) => {
            log.error(&format!("runtime: {e}"));
            7
        }
    };
    if r.pid_file {
        let _ = std::fs::remove_file(pid_file);
        drop(pid_lock);
    }
    code
}

fn banner(log: &Logger, cfg: &Config) {
    log.raw(&cli::banner());
    cfg.warnings.iter().for_each(|w| log.raw(w));
    log.raw(&format!("INFO: Server-wide FRN-System-Manager mode: {}", cfg.room.manager_mode.name()));
    if cfg.room.manager_mode < ManagerMode::Light && cfg.owner_password.is_empty() {
        log.raw("WARNING: The owner's e-mail address alone gives the rights of the owner; set [Server].ServerOwnerPassword");
    }
    for m in &cfg.managers {
        log.raw(&format!("INFO: FRN-System-Manager[{}]: {}:{}", m.index, m.address, m.port));
    }
}

pub fn no_manager_warning(i: usize, room: &str) -> String {
    format!("Net #{i} \"{room}\": WARNING: no active managers for the net(room); switching net(room) manager mode to STANDALONE")
}

struct Listeners {
    tasks: Vec<(String, JoinHandle<()>)>,
    /// Addresses that could not be bound yet: command channel or not.
    /// With the last error, which is logged once.
    failed: Vec<(bool, std::net::IpAddr, u16, String)>,
    retry: Instant,
}

impl Listeners {
    fn open(cfg: &Config, tx: &mpsc::Sender<Event>, limits: &Arc<Limits>, log: &Arc<Logger>) -> Self {
        let mut l = Self { tasks: Vec::new(), failed: Vec::new(), retry: Instant::now() };
        if cfg.command_enabled {
            let ips = match cfg.command_ip {
                IpVersion::Both => vec![local_ip(IpVersion::V6), local_ip(IpVersion::V4)],
                v => vec![local_ip(v)],
            };
            l.failed.extend(ips.into_iter().map(|ip| (true, ip, cfg.command_port, String::new())));
        }
        for (port, v) in &cfg.listen {
            l.failed.extend(conn::wildcards(*v).into_iter().map(|ip| (false, ip, *port, String::new())));
        }
        l.attempt(cfg, tx, limits, log);
        l
    }
    fn attempt(&mut self, cfg: &Config, tx: &mpsc::Sender<Event>, limits: &Arc<Limits>, log: &Arc<Logger>) {
        self.retry = Instant::now() + Duration::from_secs(10);
        for (command, ip, port, last) in std::mem::take(&mut self.failed) {
            let name = format!(
                "{}: {}",
                if command { "Command" } else { "Client" },
                std::net::SocketAddr::new(ip, port)
            );
            match conn::bind(ip, port, cfg.max_wait_connections) {
                Ok(s) => {
                    log.log(&format!("Start listening: {name}"));
                    let t = if command {
                        tokio::spawn(conn::accept_commands(s, tx.clone(), (cfg.command_log_level > 0).then(|| log.clone())))
                    } else {
                        tokio::spawn(conn::accept_clients(s, tx.clone(), limits.clone()))
                    };
                    self.tasks.push((name, t));
                }
                Err(e) => {
                    let e = e.to_string();
                    if e != last {
                        log.error(&format!("Listening: {name}: Bind: {e}"));
                    }
                    self.failed.push((command, ip, port, e));
                }
            }
        }
    }
    /// Without IPv6 on this computer only its half of a port stays closed,
    /// which is no loss.
    fn closed_ports(&self) -> Vec<String> {
        let open = |port: u16| self.tasks.iter().any(|(n, _)| n.starts_with("Client") && n.ends_with(&format!(":{port}")));
        let missed = |ip: &std::net::IpAddr, port: u16| ip.is_ipv4() || !open(port);
        let mut out: Vec<String> =
            self.failed.iter().filter(|(command, ip, port, _)| !command && missed(ip, *port)).map(|(_, _, port, e)| format!("{port}: {e}")).collect();
        out.dedup();
        out
    }
    async fn close(&mut self, log: &Logger) {
        for (name, t) in self.tasks.drain(..) {
            t.abort();
            let _ = t.await;
            log.log(&format!("Stop listening: {name}"));
        }
    }
}

async fn serve(cfg: Config, rooms: Vec<crate::networks::RoomConfig>, notes: Vec<String>, log: Arc<Logger>) {
    let limits = Arc::new(Limits::default());
    let (tx, mut rx) = mpsc::channel(4096);
    notes.iter().for_each(|n| log.log(n));
    for (i, r) in rooms.iter().enumerate() {
        let options = r.describe(&cfg);
        let sep = if options.is_empty() { "" } else { ", options: " };
        log.log(&format!(" Net: \"{}\"{sep}{options}", r.name));
        if r.no_manager {
            log.log(&no_manager_warning(i, &r.name));
        }
    }
    let (reopen, reload) = (cfg.reopen_signal, cfg.reload_signal());
    let mut hub = Hub::new(Arc::new(cfg), log.clone(), limits.clone());
    hub.load_all(rooms);
    hub.sync_managers(&tx);
    let mut listeners = Listeners::open(&hub.cfg, &tx, &limits, &log);
    hub.closed_ports = listeners.closed_ports();
    let mut web = frn_web::start(&hub.cfg.web, Arc::new(WebApp(tx.clone())), log.clone());
    spawn_signals(&tx, reopen, reload);
    let mut clock = tokio::time::interval(Duration::from_millis(100));
    let mut next = Instant::now() + TICK;
    let reason = loop {
        tokio::select! {
            biased;
            _ = clock.tick() => {
                hub.speech_tick();
                hub.drop_slow_clients();
                hub.save_changes(false);
                let now = Instant::now();
                if now >= next {
                    hub.tick();
                    // After a stall, do not try to catch up.
                    next = (next + TICK).max(now);
                }
                if !listeners.failed.is_empty() && now >= listeners.retry {
                    listeners.attempt(&hub.cfg, &tx, &limits, &log);
                    hub.closed_ports = listeners.closed_ports();
                }
            }
            e = rx.recv() => match e {
                Some(Event::Stop(why)) => break why,
                Some(e) => hub.handle(e),
                None => break "INTERNAL",
            }
        }
        if let Some(why) = hub.stopping {
            break why;
        }
        if std::mem::take(&mut hub.resync_managers) {
            hub.sync_managers(&tx);
        }
        if std::mem::take(&mut hub.refresh_web) {
            frn_web::refresh(&mut web, &hub.cfg.web, || Arc::new(WebApp(tx.clone())), &log);
        }
        if std::mem::take(&mut hub.rebind) {
            listeners.close(&log).await;
            listeners = Listeners::open(&hub.cfg, &tx, &limits, &log);
            hub.closed_ports = listeners.closed_ports();
        }
    };
    log.log("Aborting ...");
    drop(web);
    listeners.close(&log).await;
    log.log("Listener: stop listen all bindings");
    // The managers see the connection end; no need to report every client.
    hub.managers.clear();
    let all: Vec<_> = hub.clients.keys().copied().collect();
    all.into_iter().for_each(|cid| hub.drop_client(cid, Cause::ServerStop, ""));
    tokio::time::sleep(Duration::from_millis(100)).await;
    hub.save_changes(true);
    // Waits for pending data files.
    drop(hub);
    log.log(&format!("Aborted: [{reason}]"));
}

/// Stop, reload and the like arrive as bits, see `process::collect`.
#[cfg(windows)]
fn spawn_signals(tx: &mpsc::Sender<Event>, reopen: i32, reload: i32) {
    use frn_common::process::signal;
    use std::sync::atomic::{AtomicU32, Ordering};
    static BITS: AtomicU32 = AtomicU32::new(0);
    process::collect(&BITS);
    let tx = tx.clone();
    tokio::spawn(async move {
        let all: [(i32, fn() -> Event); 5] = [
            (reopen, || Event::ReopenLog),
            (reload, || Event::Reload),
            (signal::TERM, || Event::Stop("SIGTERM")),
            (signal::INT, || Event::Stop("SIGINT")),
            (signal::QUIT, || Event::Stop("SIGQUIT")),
        ];
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let set = BITS.swap(0, Ordering::AcqRel);
            for (s, make) in all {
                if set & 1 << s != 0 && tx.send(make()).await.is_err() {
                    return;
                }
            }
        }
    });
}

#[cfg(not(windows))]
fn spawn_signals(tx: &mpsc::Sender<Event>, reopen: i32, reload: i32) {
    use tokio::signal::unix::{signal, SignalKind};
    let watch = |kind: SignalKind, make: fn() -> Event| {
        let tx = tx.clone();
        if let Ok(mut s) = signal(kind) {
            tokio::spawn(async move {
                while s.recv().await.is_some() {
                    if tx.send(make()).await.is_err() {
                        break;
                    }
                }
            });
        }
    };
    watch(SignalKind::terminate(), || Event::Stop("SIGTERM"));
    watch(SignalKind::interrupt(), || Event::Stop("SIGINT"));
    watch(SignalKind::from_raw(reopen), || Event::ReopenLog);
    watch(SignalKind::from_raw(reload), || Event::Reload);
}

