//! Linux and other Unix systems.
use super::Daemon;
use std::{
    io::Read,
    os::fd::{AsRawFd, FromRawFd},
    path::Path,
    sync::atomic::{AtomicU32, Ordering},
};

pub mod signal {
    pub const TERM: i32 = libc::SIGTERM;
    pub const INT: i32 = libc::SIGINT;
    pub const QUIT: i32 = libc::SIGQUIT;
    pub const HUP: i32 = libc::SIGHUP;
    pub const USR1: i32 = libc::SIGUSR1;
    pub const USR2: i32 = libc::SIGUSR2;
}

pub type Started = std::fs::File;

pub fn send(pid: i32, signal: i32) -> std::io::Result<()> {
    // SAFETY: sends a signal; the caller has checked who holds the PID file.
    if unsafe { libc::kill(pid, signal) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// A script or program with its arguments, which never pass through a shell.
pub fn script_command(script: &Path, args: Vec<String>) -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(script);
    // Our threads may block signals, which would go on in the script.
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(|| {
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            Ok(())
        });
    }
    command.args(args);
    command
}

/// The memory we use, one line for each kind.
pub fn memory() -> Vec<String> {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status.lines().filter(|l| l.starts_with("Vm") || l.starts_with("Rss")).map(str::to_owned).collect()
}

/// Collects signals as bits, on a thread of its own; must run before other
/// threads start, so that they inherit the mask.
pub fn collect(bits: &'static AtomicU32) {
    // SAFETY: the set is initialised by sigemptyset before use, and sigwait
    // only reads it.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [signal::TERM, signal::INT, signal::QUIT, signal::HUP, signal::USR1, signal::USR2] {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        std::thread::spawn(move || loop {
            let mut s = 0;
            if libc::sigwait(&set, &mut s) == 0 {
                bits.fetch_or(1 << s, Ordering::AcqRel);
            }
        });
    }
}

pub fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks for existence.
    let r = unsafe { libc::kill(pid, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Writes our PID and keeps the file locked, which tells others that the
/// process is really this program and not a later one with the same number.
/// The lock lasts as long as the returned file, and only as long as this
/// process does not open and close the file a second time.
pub fn claim_pid(path: &Path) -> std::io::Result<std::fs::File> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    if !matches!(lock(&f, libc::F_SETLK), Ok(())) {
        return Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "in use by another process"));
    }
    f.set_len(0)?;
    writeln!(f, "{}", std::process::id())?;
    Ok(f)
}

/// Takes the lock (F_SETLK) or asks for it (F_GETLK); the error is the PID of
/// the holder, if known. Unlike flock, taking it needs a file open for
/// writing: who may only read the file cannot pretend to be us.
fn lock(f: &std::fs::File, what: i32) -> Result<(), i32> {
    // SAFETY: flock is plain data, for which zeros are valid.
    let mut l: libc::flock = unsafe { std::mem::zeroed() };
    l.l_type = libc::F_WRLCK as _;
    l.l_whence = libc::SEEK_SET as _;
    // SAFETY: the descriptor and the struct live for the time of the call.
    let r = unsafe { libc::fcntl(f.as_raw_fd(), what, &mut l) };
    let free = r == 0 && (what == libc::F_SETLK || l.l_type == libc::F_UNLCK as _);
    if free { Ok(()) } else { Err(l.l_pid) }
}

/// Whether the PID belongs to a running program of ours.
pub fn running(path: &Path, pid: i32) -> bool {
    alive(pid) && std::fs::File::open(path).is_ok_and(|f| lock(&f, libc::F_GETLK) == Err(pid))
}

/// Double fork. The parent waits for the child to report that it has started.
pub fn daemonize() -> std::io::Result<Daemon> {
    let mut fds = [0; 2];
    let check = |r: i32| if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(r) };
    // SAFETY: called before any thread exists, so forking is sound; the
    // descriptors are fresh and each is owned by exactly one File.
    unsafe {
        check(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC))?;
        let r = std::fs::File::from_raw_fd(fds[0]);
        let w = std::fs::File::from_raw_fd(fds[1]);
        if check(libc::fork())? > 0 {
            drop(w);
            let mut p = libc::pollfd { fd: r.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let mut line = String::new();
            if libc::poll(&mut p, 1, 6000) > 0 {
                let _ = (&r).take(4096).read_to_string(&mut line);
            }
            if line.is_empty() {
                println!("ERROR: daemon did not start, see the log file");
                return Ok(Daemon::Parent(5));
            }
            println!("{line}");
            return Ok(Daemon::Parent(0));
        }
        check(libc::setsid())?;
        if check(libc::fork())? > 0 {
            libc::_exit(0);
        }
        libc::umask(0o027);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        let null = std::fs::OpenOptions::new().read(true).write(true).open("/dev/null")?;
        for fd in 0..3 {
            check(libc::dup2(null.as_raw_fd(), fd))?;
        }
        Ok(Daemon::Child(w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_holder_of_the_lock_counts() {
        let p = std::env::temp_dir().join(format!("pid-{}", std::process::id()));
        std::fs::write(&p, "x").unwrap();
        let me = std::process::id() as i32;
        // Reading is not enough to hold the lock.
        let f = std::fs::File::open(&p).unwrap();
        assert!(lock(&f, libc::F_SETLK).is_err());
        drop(f);
        assert!(!running(&p, me));
        std::fs::remove_file(p).unwrap();
    }
}
