//! Waiting for connections with a time limit, which std does not offer.
use std::{net::TcpListener, time::Duration};

/// True when `accept` will not block.
#[cfg(not(windows))]
pub fn wait(l: &TcpListener, limit: Duration) -> bool {
    use std::os::fd::AsRawFd;
    let mut p = libc::pollfd { fd: l.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd, alive for the call.
    unsafe { libc::poll(&mut p, 1, limit.as_millis() as i32) > 0 }
}

/// True when `accept` will not block.
#[cfg(windows)]
pub fn wait(l: &TcpListener, limit: Duration) -> bool {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{WSAPoll, POLLRDNORM, WSAPOLLFD};
    let mut p = WSAPOLLFD { fd: l.as_raw_socket() as _, events: POLLRDNORM, revents: 0 };
    // SAFETY: one valid entry, alive for the call.
    unsafe { WSAPoll(&mut p, 1, limit.as_millis() as i32) > 0 }
}
