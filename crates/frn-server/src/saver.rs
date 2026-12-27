//! Writes data files and runs scripts away from the real-time path, in order.
use frn_common::{fsutil, log::Logger};
use std::{path::PathBuf, process::{Command, Stdio}, sync::{mpsc, Arc}, thread::JoinHandle};

pub enum Job {
    Save { path: PathBuf, data: Vec<u8>, ok: Option<String>, fail: &'static str, script: Option<Script> },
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
}

impl Saver {
    pub fn new(log: Arc<Logger>) -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let thread = std::thread::spawn(move || {
            for job in rx {
                match job {
                    Job::Save { path, data, ok, fail, script } => {
                        match fsutil::write_atomic(&path, &data) {
                            Ok(()) => {
                                if let Some(t) = ok {
                                    log.log(&t);
                                }
                                if let Some(s) = script {
                                    run(s, &log);
                                }
                            }
                            Err(e) => log.error(&format!("{fail}{e}")),
                        }
                    }
                    Job::Run(s) => run(s, &log),
                }
            }
        });
        Self { tx: Some(tx), thread: Some(thread) }
    }
    pub fn push(&self, j: Job) {
        if let Some(tx) = &self.tx {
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
    let args = s.args.iter().map(|a| if a.is_empty() { " " } else { a });
    match Command::new(&s.program).args(args).stdin(Stdio::null()).spawn() {
        Ok(mut c) => drop(std::thread::spawn(move || c.wait())),
        Err(e) => log.error(&format!("EXEC: Error of executing \"{}\": {e}", s.program)),
    }
}
