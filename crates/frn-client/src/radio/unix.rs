//! Serial ports through termios, CM108 sound chips through hidraw.
use super::{Found, Line};
use std::{
    fs::{File, OpenOptions},
    io::{Error, ErrorKind, Read, Result, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
};

pub fn device(_cm108: bool, name: &str, base: &Path) -> Option<PathBuf> {
    Some(base.join(name))
}

/// Looks only at what the system says about the devices: opening a serial port
/// raises its lines, which may key a transmitter.
pub fn list() -> Vec<Found> {
    scan(Path::new("/sys/class"), Path::new("/dev"))
}

fn scan(class: &Path, dev: &Path) -> Vec<Found> {
    const SERIAL: [&str; 8] = ["ttyUSB", "ttyACM", "ttyAMA", "ttyO", "ttymxc", "ttyTHS", "rfcomm", "ttyS"];
    let names = |kind: &str| {
        let list = std::fs::read_dir(class.join(kind)).into_iter().flatten().flatten();
        let mut all: Vec<(String, PathBuf)> = list.map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect();
        all.sort_by_key(|(n, _)| (n.len(), n.clone()));
        all
    };
    let text = |p: PathBuf| std::fs::read_to_string(p).ok().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
    let mut out = Vec::new();
    let mut add = |kind: &str, name: &str, links: Vec<String>, label: Option<String>| {
        let file = dev.join(name);
        if file.exists() {
            let names = links.into_iter().chain([file.display().to_string()]).map(|n| format!("{kind}:{n}")).collect();
            out.push(Found { names, label: label.unwrap_or_default(), allowed: allowed(&file) });
        }
    };
    let ports = names("tty");
    for prefix in SERIAL {
        let numbered = |n: &str| n.strip_prefix(prefix).is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()));
        for (name, path) in ports.iter().filter(|(n, _)| numbered(n)) {
            // The system lists 32 serial ports, whether they are there or not.
            if prefix == "ttyS" && text(path.join("type")).as_deref() == Some("0") {
                continue;
            }
            // The name of the USB device is somewhere above.
            let real = std::fs::canonicalize(path.join("device")).unwrap_or_default();
            let label = real.ancestors().take(5).find_map(|a| text(a.join("product")));
            add("COM", name, links(&dev.join("serial/by-id"), name), label);
        }
    }
    for (name, path) in names("hidraw") {
        let about = text(path.join("device/uevent")).unwrap_or_default();
        let get = |k: &str| about.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('='));
        let mut id = get("HID_ID").unwrap_or("").split(':').skip(1).map(|n| u32::from_str_radix(n, 16).unwrap_or(0));
        if is_cm108(id.next().unwrap_or(0), id.next().unwrap_or(0)) {
            add("CM108", &name, Vec::new(), get("HID_NAME").map(str::to_owned));
        }
    }
    out
}

/// C-Media, the compatible chips of SSS, and the All-In-One-Cable.
fn is_cm108(vendor: u32, product: u32) -> bool {
    matches!((vendor, product), (0x0d8c | 0x0c76, _) | (0x1209, 0x7388))
}

/// Links to a device whose names stay the same when others are connected.
fn links(dir: &Path, name: &str) -> Vec<String> {
    let plain = |p: &str| p.chars().all(|c| c.is_ascii_alphanumeric() || "/_-.,+".contains(c));
    let to = |p: &Path| std::fs::read_link(p).is_ok_and(|t| t.file_name().is_some_and(|f| f == name));
    let mut all: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| to(&e.path()))
        .map(|e| e.path().display().to_string())
        .filter(|p| plain(p))
        .collect();
    all.sort_unstable();
    all
}

fn allowed(file: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(p) = std::ffi::CString::new(file.as_os_str().as_bytes()) else { return false };
    // SAFETY: the path ends with a zero and is only read.
    unsafe { libc::access(p.as_ptr(), libc::R_OK | libc::W_OK) == 0 }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn finds_radio_devices() {
        let d = std::env::temp_dir().join(format!("frn-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (class, dev) = (d.join("class"), d.join("dev"));
        for p in ["class/tty/ttyS0", "class/tty/ttyS1", "class/tty/ttyUSB10", "class/tty/ttyUSB2", "class/tty/tty1", "usb/port/tty"] {
            fs::create_dir_all(d.join(p)).unwrap();
        }
        fs::create_dir_all(dev.join("serial/by-id")).unwrap();
        fs::write(class.join("tty/ttyS0/type"), "4\n").unwrap();
        fs::write(class.join("tty/ttyS1/type"), "0\n").unwrap();
        fs::write(d.join("usb/product"), "CP2102\n").unwrap();
        symlink(d.join("usb/port/tty"), class.join("tty/ttyUSB2/device")).unwrap();
        symlink("../../ttyUSB2", dev.join("serial/by-id/usb-CP2102-port0")).unwrap();
        // This would end the name of the device in a wire too early.
        symlink("../../ttyUSB10", dev.join("serial/by-id/usb-a:b-port0")).unwrap();
        for (n, id) in [("hidraw0", "0003:0000258A:0000013B"), ("hidraw1", "0003:00000D8C:0000000C")] {
            fs::create_dir_all(class.join("hidraw").join(n).join("device")).unwrap();
            fs::write(class.join("hidraw").join(n).join("device/uevent"), format!("HID_ID={id}\nHID_NAME=Name {n}\n")).unwrap();
        }
        for n in ["ttyS0", "ttyS1", "ttyUSB2", "ttyUSB10", "tty1", "hidraw0", "hidraw1"] {
            fs::write(dev.join(n), "").unwrap();
        }
        let base = dev.display().to_string();
        let all: Vec<(String, String)> = scan(&class, &dev)
            .into_iter()
            .map(|f| (f.names.join(" ").replace(&base, ""), f.label))
            .collect();
        let want = [
            ("COM:/serial/by-id/usb-CP2102-port0 COM:/ttyUSB2", "CP2102"),
            ("COM:/ttyUSB10", ""),
            ("COM:/ttyS0", ""),
            ("CM108:/hidraw1", "Name hidraw1"),
        ];
        assert_eq!(all, want.map(|(a, b)| (a.to_owned(), b.to_owned())));
        fs::remove_dir_all(&d).unwrap();
        // The computer the tests run on.
        list();
    }
}
