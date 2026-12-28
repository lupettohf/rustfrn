//! Serial ports through termios, CM108 sound chips through hidraw.
use super::Line;
use std::{
    fs::{File, OpenOptions},
    io::{Error, ErrorKind, Read, Result, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
};

pub fn device(_cm108: bool, name: &str, base: &Path) -> Option<PathBuf> {
    Some(base.join(name))
}

pub fn list() -> Vec<String> {
    Vec::new()
}

pub struct Port(File);

fn open(dev: &Path) -> Result<File> {
    OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK).open(dev)
}

fn bits(l: Line) -> i32 {
    match l {
        Line::St => libc::TIOCM_ST,
        Line::Sr => libc::TIOCM_SR,
        Line::Cts => libc::TIOCM_CTS,
        Line::Ring => libc::TIOCM_RNG,
        Line::Dsr => libc::TIOCM_DSR,
        Line::Dcd => libc::TIOCM_CAR,
        Line::Le => libc::TIOCM_LE,
        Line::Dtr => libc::TIOCM_DTR,
        Line::Rts => libc::TIOCM_RTS,
    }
}

impl Port {
    pub fn serial(dev: &Path) -> Result<Self> {
        let f = open(dev)?;
        setup_serial(&f)?;
        Ok(Self(f))
    }
    pub fn cm108(dev: &Path) -> Result<Self> {
        let f = open(dev)?;
        check_hidraw(&f)?;
        Ok(Self(f))
    }
    pub fn set(&self, l: Line, on: bool) -> Result<()> {
        let req = if on { libc::TIOCMBIS } else { libc::TIOCMBIC };
        // SAFETY: the request takes a pointer to an int, alive for the call.
        check(unsafe { libc::ioctl(self.0.as_raw_fd(), req, &bits(l)) })
    }
    pub fn get(&self, l: Line) -> Result<bool> {
        let mut v: i32 = 0;
        // SAFETY: the request stores one int through a valid pointer.
        check(unsafe { libc::ioctl(self.0.as_raw_fd(), libc::TIOCMGET, &mut v) })?;
        Ok(v & bits(l) != 0)
    }
    pub fn report(&mut self, report: &[u8; 5]) -> Result<()> {
        self.0.write_all(report)
    }
    /// The keys in the last of the reports that have come since the last call.
    pub fn keys(&mut self) -> Result<Option<u8>> {
        let mut last = None;
        let mut report = [0; 4];
        loop {
            match self.0.read(&mut report) {
                Ok(n) if n > 0 => last = Some(report[0]),
                Ok(_) => return Ok(last),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(last),
                Err(e) => return Err(e),
            }
        }
    }
}

fn check(r: i32) -> Result<()> {
    if r < 0 { Err(Error::last_os_error()) } else { Ok(()) }
}

/// Reports written to anything else, such as a disk, would destroy data.
fn check_hidraw(f: &File) -> Result<()> {
    const HIDIOCGRAWINFO: libc::c_ulong = 0x8008_4803;
    let mut info = [0u8; 8];
    // SAFETY: the request stores 8 bytes (bus, vendor, product) into the array.
    check(unsafe { libc::ioctl(f.as_raw_fd(), HIDIOCGRAWINFO as _, info.as_mut_ptr()) })
        .map_err(|_| Error::other("not a USB sound device (hidraw)"))
}

fn setup_serial(f: &File) -> Result<()> {
    let fd = f.as_raw_fd();
    // SAFETY: termios is plain data and filled in by tcgetattr before use.
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        check(libc::tcgetattr(fd, &mut t))?;
        libc::cfmakeraw(&mut t);
        t.c_cflag |= libc::CLOCAL | libc::CREAD;
        libc::cfsetspeed(&mut t, libc::B9600);
        check(libc::tcsetattr(fd, libc::TCSANOW, &t))
    }
}
