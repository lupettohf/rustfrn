mod audio;
mod channel;
mod cli;
mod config;
mod core;
mod dsp;
mod dtmf;
mod files;
mod link;
mod lists;
mod manager;
mod net;
mod radio;
mod sounds;
mod voice;
mod web;

use crate::core::{Core, SIGNALS};
use cli::{Mode, StartRequest};
use frn_common::{log::Logger, process::{self, daemonize, Daemon}};
use std::{io::Write, sync::{atomic::Ordering, mpsc::sync_channel, Arc}};

pub const VERSION: &str = "AlterFRN-Client-r7920(2026-04-11)-Linux-amd64-rust";

fn main() {
    let args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    let code = match cli::run(&args) {
        cli::Outcome::Exit(rc) => rc,
        cli::Outcome::Start(r) => start(&r),
    };
    std::process::exit(code);
}

/// Handles signals on a thread of its own; must run before other threads
/// start, so that they inherit the mask.
fn collect_signals() {
    // SAFETY: the set is initialised by sigemptyset before use, and sigwait
    // only reads it.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGQUIT, libc::SIGHUP, libc::SIGUSR1, libc::SIGUSR2] {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        std::thread::spawn(move || loop {
            let mut s = 0;
            if libc::sigwait(&set, &mut s) == 0 {
                SIGNALS.fetch_or(1 << s, Ordering::AcqRel);
            }
        });
    }
}

fn start(r: &StartRequest) -> i32 {
    let fail = |code: i32, e: &str| {
        println!("ERROR: {e}");
        code
    };
    let cfg = match config::Config::load(&r.config) {
        Ok(c) => c,
        Err(e) => return fail(2, &e),
    };
    let sys = cfg.system.clone();
    // SAFETY: access only reads the path.
    let writable = std::ffi::CString::new(sys.write_dir.as_os_str().as_encoded_bytes())
        .is_ok_and(|p| unsafe { libc::access(p.as_ptr(), libc::W_OK) } == 0);
    if !writable {
        let e = std::io::Error::last_os_error().to_string();
        let e = e.split(" (os error").next().unwrap_or("");
        return fail(18, &format!("Checking write permissions for working directory \"{}\": {e}", sys.write_dir.display()));
    }
    if r.pid_file {
        if let Ok(pid) = process::read_pid(&sys.pid_file) {
            if pid != std::process::id() as i32 && process::running(&sys.pid_file, pid) {
                let kind = if r.mode == Mode::Daemon { "FRN client daemon" } else { "FRN client" };
                println!("{kind} already running? (check {})", sys.pid_file.display());
                return 4;
            }
        }
    }
    if let Err(e) = core::Wires::open(&cfg) {
        return fail(2, &e);
    }
    let mut ready = None;
    if r.mode == Mode::Daemon {
        match daemonize() {
            Ok(Daemon::Parent(code)) => return code,
            Ok(Daemon::Child(w)) => ready = Some(w),
            Err(e) => return fail(5, &format!("daemon: {e}")),
        }
    }
    let log = if r.mode == Mode::Debug { Ok(Logger::stdout()) } else { Logger::file(sys.log_file.clone()) };
    let log = match log {
        Ok(l) => Arc::new(l.encoded(sys.charset.clone())),
        Err(e) => return fail(6, &format!("Log file \"{}\": {e}", sys.log_file.display())),
    };
    let mut pid_lock = None;
    if r.pid_file {
        match process::claim_pid(&sys.pid_file) {
            Ok(f) => pid_lock = Some(f),
            Err(e) => {
                log.error(&format!("Checking write permissions for PID directory: {}: {e}", sys.pid_file.display()));
                return 5;
            }
        }
    }
    cli::version_lines().iter().for_each(|l| log.raw(l));
    if let Some(mut w) = ready {
        let line = format!(
            "{VERSION} [{}] started as daemon with PID={} [{}]",
            cfg.path.display(),
            std::process::id(),
            sys.pid_file.display()
        );
        let _ = w.write_all(line.as_bytes());
    }
    let (tx, rx) = sync_channel(1024);
    collect_signals();
    let code = match Core::new(cfg, log.clone(), tx) {
        Ok(c) => c.run(&rx),
        Err(e) => {
            log.error(&e);
            2
        }
    };
    if r.pid_file {
        let _ = std::fs::remove_file(&sys.pid_file);
        drop(pid_lock);
    }
    code
}
