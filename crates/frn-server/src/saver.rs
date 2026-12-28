//! Writes data files and runs scripts away from the real-time path, in order.
use frn_common::{fsutil, log::Logger, process::script_command};
use std::{path::PathBuf, process::Stdio, sync::{atomic::{AtomicUsize, Ordering::Relaxed}, mpsc, Arc, Mutex}, thread::JoinHandle, time::{Duration, Instant}};

pub enum Job {
    Save { path: PathBuf, data: Vec<u8>, ok: Option<String>, fail: &'static str, script: Option<Script>, bit: u8 },
    Run(Script),
}

pub struct Script {
    pub program: String,
    pub args: Vec<String>,
    pub log: bool,
}

pub struct Saver {
    tx: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
    state: Arc<State>,
}

#[derive(Default)]
struct State {
    waiting: AtomicUsize,
    failed: Mutex<(u8, Option<Instant>)>,
}

const RETRY: Duration = Duration::from_secs(30);
const MAX_SCRIPTS: usize = 64;

impl Saver {
    pub fn new(log: Arc<Logger>) -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let state = Arc::new(State::default());
        let shared = state.clone();
        let thread = std::thread::spawn(move || {
            for job in rx {
                match job {
                    Job::Save { path, data, ok, fail, script, bit } => {
                        match fsutil::write_atomic(&path, &data) {
                            Ok(()) => {
                                if let Some(t) = ok {
                                    log.log(&t);
                                }
                                if let Some(s) = script {
                                    run(s, &log);
                                }
                            }
                            Err(e) => {
                                log.error(&format!("{fail}{e}"));
                                let mut f = shared.failed.lock().unwrap_or_else(|e| e.into_inner());
                                *f = (f.0 | bit, Some(Instant::now() + RETRY));
                            }
                        }
                    }
                    Job::Run(s) => run(s, &log),
                }
                shared.waiting.fetch_sub(1, Relaxed);
            }
        });
        Self { tx: Some(tx), thread: Some(thread), state }
    }
    /// More than a few jobs are still to be done.
    pub fn busy(&self) -> bool {
        self.state.waiting.load(Relaxed) > 20
    }
    /// The files whose saving failed a while ago, or at all.
    pub fn failed(&self, all: bool) -> u8 {
        let mut f = self.state.failed.lock().unwrap_or_else(|e| e.into_inner());
        if f.1.is_some_and(|t| all || t <= Instant::now()) { std::mem::take(&mut *f).0 } else { 0 }
    }
    pub fn push(&self, j: Job) {
        if let Some(tx) = &self.tx {
            self.state.waiting.fetch_add(1, Relaxed);
            let _ = tx.send(j);
        }
    }
}

impl Drop for Saver {
    /// Waits until everything has reached the disk.
    fn drop(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts a program directly, never through a shell.
fn run(s: Script, log: &Arc<Logger>) {
    if s.log {
        let quote = |a: &String| if a.contains(' ') { format!("\"{a}\"") } else { a.clone() };
        let args: Vec<_> = s.args.iter().map(quote).collect();
        log.log(&format!("EXEC: {} {}", s.program, args.join(" ")));
    }
    // An empty argument is passed as one blank, as scripts written for the original expect.
    let args = s.args.iter().map(|a| if a.is_empty() { " ".into() } else { a.clone() }).collect();
    static RUNNING: AtomicUsize = AtomicUsize::new(0);
    if RUNNING.load(Relaxed) >= MAX_SCRIPTS {
        return log.error(&format!("EXEC: too many scripts are running, not started: {}", s.program));
    }
    match script_command(s.program.as_ref(), args).stdin(Stdio::null()).spawn() {
        Ok(mut c) => {
            RUNNING.fetch_add(1, Relaxed);
            let wait = move || {
                let _ = c.wait();
                RUNNING.fetch_sub(1, Relaxed);
            };
            // Without a thread the script still runs, but counts for ever.
            let _ = std::thread::Builder::new().stack_size(64 * 1024).spawn(wait);
        }
        Err(e) => log.error(&format!("EXEC: Error of executing \"{}\": {e}", s.program)),
    }
}
