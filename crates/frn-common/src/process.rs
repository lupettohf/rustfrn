//! PID files and going to the background.
use std::{
    io::Read,
    os::fd::{AsRawFd, FromRawFd},
    path::Path,
};

pub fn read_pid(path: &Path) -> Result<i32, String> {
    let t = std::fs::read_to_string(path).map_err(|e| {
        let e = e.to_string();
        format!("read PID-file [{}]: {}", path.display(), e.split(" (os error").next().unwrap_or(""))
    })?;
    t.trim()
        .parse::<i32>()
        .ok()
        .filter(|p| *p > 1)
        .ok_or_else(|| format!("read PID-file [{}]: invalid content", path.display()))
}

pub fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks for existence.
    let r = unsafe { libc::kill(pid, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub enum Daemon {
    Parent(i32),
    Child(std::fs::File),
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
