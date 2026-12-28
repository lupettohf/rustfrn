//! Sockets: listeners and the reader/writer pair of every client.
use frn_common::log::Logger;
use crate::{cause::Cause, proto::{LONG, MAX_LINE, SHORT}};
use bytes::Bytes;
use frn_common::value::IpVersion;
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
        Arc, OnceLock,
    },
    collections::HashMap,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{tcp::OwnedWriteHalf, TcpListener, TcpStream},
    sync::{mpsc, oneshot, Semaphore},
    time::{timeout, timeout_at, Instant},
};

pub type Cid = u64;

pub enum Event {
    Open { cid: Cid, addr: SocketAddr, out: Out },
    Line(Cid, Vec<u8>),
    Audio(Cid, Vec<u8>),
    Closed(Cid, Cause, String),
    /// A command channel request; the reply is `None` to drop the connection.
    Command(Vec<u8>, oneshot::Sender<Option<Vec<u8>>>),
    ReopenLog,
    Reload,
    Manager(usize, crate::sysman::FromManager),
    /// Runs a closure on the hub, for configuration changes and the web UI.
    Call(Box<dyn FnOnce(&mut crate::hub::Hub) + Send>),
    Stop(&'static str),
}

/// Timeouts in seconds, shared so that a configuration reload takes effect at once.
#[derive(Default)]
pub struct Limits {
    pub handshake: AtomicU64,
    pub activity: AtomicU64,
    /// New connections per address in the time (seconds) after it.
    pub rate: AtomicU64,
    pub window: AtomicU64,
}

/// All connections together, whatever the hub thinks of them.
fn slots() -> &'static Arc<Semaphore> {
    static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SLOTS.get_or_init(|| Arc::new(Semaphore::new(raise_file_limit().saturating_sub(100).max(50))))
}

/// Windows has no such limit; every connection needs memory, though.
#[cfg(windows)]
fn raise_file_limit() -> usize {
    16_384
}

/// Every connection needs a descriptor: allow as many as the system lets us.
#[cfg(not(windows))]
fn raise_file_limit() -> usize {
    let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: both calls only use the structure passed to them.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) != 0 {
            return 1024;
        }
        let soft = l.rlim_cur;
        l.rlim_cur = l.rlim_max.min(1 << 20);
        if libc::setrlimit(libc::RLIMIT_NOFILE, &l) != 0 {
            return soft as usize;
        }
    }
    l.rlim_cur as usize
}

/// Sending side of a client; dropping it flushes and closes the connection.
pub struct Out {
    tx: mpsc::UnboundedSender<Bytes>,
    queued: Arc<AtomicUsize>,
}

impl Out {
    pub fn send(&self, b: Bytes) {
        self.queued.fetch_add(b.len(), Relaxed);
        let _ = self.tx.send(b);
    }
    pub fn queued(&self) -> usize {
        self.queued.load(Relaxed)
    }
}

pub fn canonical(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

pub fn bind(ip: IpAddr, port: u16, backlog: i32) -> io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let addr = SocketAddr::new(ip, port);
    let s = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if addr.is_ipv6() {
        s.set_only_v6(true)?;
    }
    // On Windows this would let other programs take the port over; there it
    // is not needed for a quick restart either.
    #[cfg(not(windows))]
    s.set_reuse_address(true)?;
    s.set_nonblocking(true)?;
    s.bind(&addr.into())?;
    s.listen(backlog)?;
    TcpListener::from_std(s.into())
}

/// Wildcard addresses to listen on, IPv6 first like the original.
pub fn wildcards(v: IpVersion) -> Vec<IpAddr> {
    let mut a = Vec::new();
    if v.v6() {
        a.push(Ipv6Addr::UNSPECIFIED.into());
    }
    if v.v4() {
        a.push(Ipv4Addr::UNSPECIFIED.into());
    }
    a
}

pub async fn accept_clients(l: TcpListener, hub: mpsc::Sender<Event>, limits: Arc<Limits>) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    // Floods end here, without a trace in the log for every connection.
    let mut seen: HashMap<IpAddr, u64> = HashMap::new();
    let mut since = Instant::now();
    loop {
        match l.accept().await {
            Ok((s, addr)) => {
                let addr = canonical(addr);
                if since.elapsed().as_secs() >= limits.window.load(Relaxed) || seen.len() > 100_000 {
                    seen.clear();
                    since = Instant::now();
                }
                let n = seen.entry(crate::hub::origin(addr.ip())).or_default();
                *n += 1;
                // The hub reports the first few that are too many.
                if *n > limits.rate.load(Relaxed) + 10 {
                    continue;
                }
                let Ok(slot) = slots().clone().try_acquire_owned() else { continue };
                let cid = NEXT.fetch_add(1, Relaxed);
                let (hub, limits) = (hub.clone(), limits.clone());
                tokio::spawn(async move {
                    client(s, addr, cid, hub, limits).await;
                    drop(slot);
                });
            }
            // Out of descriptors, or the peer is already gone.
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

async fn client(s: TcpStream, addr: SocketAddr, cid: Cid, hub: mpsc::Sender<Event>, lim: Arc<Limits>) {
    let _ = s.set_nodelay(true);
    let (tx, rx) = mpsc::unbounded_channel();
    let queued = Arc::new(AtomicUsize::new(0));
    let (r, w) = s.into_split();
    let out = Out { tx, queued: queued.clone() };
    if hub.send(Event::Open { cid, addr, out }).await.is_err() {
        return;
    }
    let mut r = BufReader::with_capacity(4096, r);
    let flushed = tokio::select! {
        end = read_loop(&mut r, cid, &hub, &lim) => {
            let (cause, text) = end;
            let _ = hub.send(Event::Closed(cid, cause, text)).await;
            false
        }
        ok = write_loop(w, rx, queued) => ok,
    };
    if flushed {
        // Unread input would turn our close into a reset and could lose the
        // last answer, so discard a little of it first.
        let mut sink = [0; 1024];
        let _ = timeout(Duration::from_millis(500), async {
            for _ in 0..64 {
                if !matches!(r.read(&mut sink).await, Ok(n) if n > 0) {
                    break;
                }
            }
        })
        .await;
    }
}

/// Reads one LF terminated line without its line end.
pub async fn read_line<R: tokio::io::AsyncBufRead + Unpin>(
    r: &mut R,
    max: usize,
) -> io::Result<Result<Vec<u8>, Cause>> {
    let mut line = Vec::new();
    loop {
        let buf = r.fill_buf().await?;
        if buf.is_empty() {
            return Ok(Err(Cause::ByPeer));
        }
        let (n, done) = match buf.iter().position(|b| *b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), false),
        };
        line.extend_from_slice(&buf[..n]);
        r.consume(n);
        if done {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
        }
        if line.len() > max {
            return Ok(Err(Cause::TooLong));
        }
        if done {
            return Ok(Ok(line));
        }
    }
}

async fn read_loop(
    r: &mut (impl tokio::io::AsyncBufRead + Unpin),
    cid: Cid,
    hub: &mpsc::Sender<Event>,
    lim: &Limits,
) -> (Cause, String) {
    let mut first = true;
    loop {
        let secs = if first { &lim.handshake } else { &lim.activity }.load(Relaxed);
        let deadline = Instant::now() + Duration::from_secs(secs);
        let late = if first { Cause::HandshakeTimeout } else { Cause::Timeout };
        first = false;
        let line = match timeout_at(deadline, read_line(r, MAX_LINE)).await {
            Err(_) => return (late, String::new()),
            Ok(Err(e)) => return (socket_cause(&e), e.to_string()),
            Ok(Ok(Err(c))) => return (c, String::new()),
            Ok(Ok(Ok(l))) => l,
        };
        let payload = match line.as_slice() {
            b"TX1" => LONG,
            b"TX8" => SHORT,
            _ => 0,
        };
        let event = if payload > 0 {
            let mut data = vec![0; payload];
            match timeout_at(deadline, r.read_exact(&mut data)).await {
                Err(_) => return (Cause::Timeout, String::new()),
                Ok(Err(e)) => return (socket_cause(&e), e.to_string()),
                Ok(Ok(_)) => Event::Audio(cid, data),
            }
        } else {
            Event::Line(cid, line)
        };
        if hub.send(event).await.is_err() {
            return (Cause::ServerStop, String::new());
        }
    }
}

fn socket_cause(e: &io::Error) -> Cause {
    match e.kind() {
        io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof => Cause::ByPeer,
        _ => Cause::SocketError,
    }
}

/// Returns whether everything was delivered before the hub closed the client.
async fn write_loop(mut w: OwnedWriteHalf, mut rx: mpsc::UnboundedReceiver<Bytes>, queued: Arc<AtomicUsize>) -> bool {
    let mut batch = Vec::new();
    while let Some(b) = rx.recv().await {
        batch.clear();
        batch.extend_from_slice(&b);
        while batch.len() < 16_384 {
            match rx.try_recv() {
                Ok(b) => batch.extend_from_slice(&b),
                Err(_) => break,
            }
        }
        let write = w.write_all(&batch);
        tokio::pin!(write);
        // Once the hub has let go of this client, give up on a stuck peer soon.
        let ok = loop {
            match timeout(Duration::from_secs(2), &mut write).await {
                Ok(r) => break r.is_ok(),
                Err(_) if rx.is_closed() => break false,
                Err(_) => {}
            }
        };
        queued.fetch_sub(batch.len(), Relaxed);
        if !ok {
            if !rx.is_closed() {
                // Leave the diagnosis to the reader, which sees the same error.
                std::future::pending::<()>().await;
            }
            return false;
        }
    }
    w.shutdown().await.is_ok()
}

/// Serves the local command channel.
pub async fn accept_commands(l: TcpListener, hub: mpsc::Sender<Event>, log: Option<Arc<Logger>>) {
    let slots = Arc::new(Semaphore::new(16));
    loop {
        let Ok((s, from)) = l.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        if let Some(log) = &log {
            log.log(&format!("Command: {} {} CONNECT", from.ip(), from.port()));
        }
        let (hub, slots) = (hub.clone(), slots.clone());
        tokio::spawn(async move {
            let Ok(_slot) = slots.try_acquire() else { return };
            let (r, mut w) = s.into_split();
            let mut r = BufReader::new(r);
            while let Ok(Ok(Ok(line))) =
                timeout(Duration::from_secs(3), read_line(&mut r, 2048)).await
            {
                let line = line.trim_ascii_start().to_vec();
                if line.is_empty() {
                    continue;
                }
                let (tx, rx) = oneshot::channel();
                if hub.send(Event::Command(line, tx)).await.is_err() {
                    return;
                }
                let Ok(Some(reply)) = rx.await else { return };
                if !matches!(timeout(Duration::from_secs(5), w.write_all(&reply)).await, Ok(Ok(()))) {
                    return;
                }
            }
        });
    }
}
