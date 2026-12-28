//! Wires to the transceiver: PTT, COS (carrier), and indicator outputs.
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Com { dev: PathBuf, bits: i32 },
    Cm108 { dev: PathBuf, mask: u8 },
    File(PathBuf),
    Gpio(PathBuf),
    Vox(f32),
    Ctrl,
    Sinus { freq: f32, amp: f32 },
}

pub const TYPES: &str = "COM
  ST - Input
  SR - Input
  CTS - Input
  DCD - Input
  RING - Input
  DSR - Input
  LE - Output
  DTR - Output
  RTS - Output
VOX
  VOX - Input
FILE
  FILE - Input/Output
CTRL
  CTRL - Input
SINUS
  SINUS - Output
CM108
  VOLUP - Input
  VOLDN - Input
  GPIO1 - Output
  GPIO2 - Output
  GPIO3 - Output
  GPIO4 - Output
GPIO
  <name in /sys/class/gpio> - Input/Output";

pub struct Wire {
    kind: Kind,
    inverted: bool,
    text: String,
    file: Option<File>,
    /// Last level seen, kept while the device reports nothing new.
    level: bool,
    retry: Instant,
    failed: bool,
    pub error: Option<String>,
}

/// Splits at `:`; a backslash takes the next character literally.
fn split(s: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => out.last_mut().expect("never empty").extend(it.next()),
            ':' => out.push(String::new()),
            c => out.last_mut().expect("never empty").push(c),
        }
    }
    out
}

impl Wire {
    /// `role` is the signal's name; `output` tells its direction.
    pub fn parse(spec: &str, role: &str, output: bool, base: &Path) -> Result<Self, String> {
        let f: Vec<String> = split(spec).iter().map(|s| s.trim().to_owned()).collect();
        let get = |i: usize| f.get(i).map_or("", String::as_str);
        let ty = get(0).to_ascii_uppercase();
        let (dev, wire) = (get(1), get(2).to_ascii_uppercase());
        let not_allowed = || Err(format!("Interface type {ty} not allowed for signal {role}"));
        let full = format!("{ty}:{dev}:{wire}");
        let direction = |out: Option<bool>| match out {
            Some(o) if o == output => Ok(()),
            Some(_) => Err(format!(
                "{}: wire \"{full}\": Invalid access to wire on the device",
                if output { "WRITE" } else { "READ" }
            )),
            None => Err(format!("wire \"{full}\": Wire not found on the device")),
        };
        let need_dev = || if dev.is_empty() { Err(format!("{ty}: Device not found")) } else { Ok(base.join(dev)) };
        let mut mode = get(3);
        let kind = match ty.as_str() {
            "COM" => {
                let (bits, out) = match wire.as_str() {
                    "ST" => (libc::TIOCM_ST, Some(false)),
                    "SR" => (libc::TIOCM_SR, Some(false)),
                    "CTS" => (libc::TIOCM_CTS, Some(false)),
                    "RING" => (libc::TIOCM_RNG, Some(false)),
                    "DSR" => (libc::TIOCM_DSR, Some(false)),
                    "DCD" => (libc::TIOCM_CAR, Some(false)),
                    "LE" => (libc::TIOCM_LE, Some(true)),
                    "DTR" => (libc::TIOCM_DTR, Some(true)),
                    "RTS" => (libc::TIOCM_RTS, Some(true)),
                    _ => (0, None),
                };
                direction(out)?;
                Kind::Com { dev: need_dev()?, bits }
            }
            "CM108" => {
                let (mask, out) = match wire.as_str() {
                    "VOLUP" => (1, Some(false)),
                    "VOLDN" => (2, Some(false)),
                    "GPIO1" => (1, Some(true)),
                    "GPIO2" => (2, Some(true)),
                    "GPIO3" => (4, Some(true)),
                    "GPIO4" => (8, Some(true)),
                    _ => (0, None),
                };
                direction(out)?;
                Kind::Cm108 { dev: need_dev()?, mask }
            }
            "FILE" => Kind::File(need_dev()?),
            // GPIO:<number>:<directory>:MODE through sysfs, as the sample config shows.
            "GPIO" => {
                let dir = if get(2).is_empty() { format!("gpio{dev}") } else { get(2).to_owned() };
                if dir.contains('/') || dir.starts_with('.') {
                    return Err(format!("wire \"{full}\": Wire not found on the device"));
                }
                Kind::Gpio(Path::new("/sys/class/gpio").join(dir).join("value"))
            }
            "VOX" => match dev.parse() {
                _ if role != "COS" => return not_allowed(),
                Ok(n) => Kind::Vox(n),
                Err(_) => return Err("VOX: Device not found".into()),
            },
            "CTRL" if role != "COS" => return not_allowed(),
            "CTRL" => Kind::Ctrl,
            "SINUS" if role != "PTT" => return not_allowed(),
            "SINUS" => {
                let num = |s: &str, d: f32| s.parse::<f32>().ok().filter(|v| *v > 0.0).unwrap_or(d);
                // A number in the usual place of the mode moves it one further.
                if get(3).is_empty() || get(3).parse::<f32>().is_ok() {
                    mode = get(4);
                }
                Kind::Sinus { freq: num(dev, 2000.0).clamp(40.0, 3500.0), amp: num(get(2), 1.0).clamp(0.01, 1.0) }
            }
            _ => return Err(format!("Invalid radio interface type: \"{ty}\"")),
        };
        let up = mode.to_ascii_uppercase();
        let inverted =
            !up.is_empty() && ("INVERTED".starts_with(&up) || up.parse::<i64>().is_ok_and(|n| n != 0));
        let shown = match ty.as_str() {
            "FILE" => format!("FILE:{dev}:{dev}"),
            "CTRL" => "CTRL::CTRL".into(),
            _ => full,
        };
        let text = format!("{shown}:{}", if inverted { "INVERTED" } else { "NORMAL" });
        let mut w = Self {
            kind,
            inverted,
            text,
            file: None,
            level: false,
            retry: Instant::now(),
            failed: false,
            error: None,
        };
        w.open();
        Ok(w)
    }

    pub fn list(spec: &str, base: &Path) -> Result<Vec<Self>, String> {
        spec.split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .enumerate()
            .map(|(i, s)| Self::parse(s, "STATIC", true, base).map_err(|e| format!("{{{}}}: {e}", i + 1)))
            .collect()
    }

    pub fn describe(&self) -> String {
        format!("{}: {}", self.text, if self.failed { "OFF" } else { "ON" })
    }
    pub fn vox(&self) -> Option<f32> {
        match self.kind {
            Kind::Vox(n) => Some(n),
            _ => None,
        }
    }
    pub fn is_ctrl(&self) -> bool {
        self.kind == Kind::Ctrl
    }
    /// Tone on the second sound channel: frequency, amplitude, channels swapped.
    pub fn tone(&self) -> Option<(f32, f32, bool)> {
        match self.kind {
            Kind::Sinus { freq, amp } => Some((freq, amp, self.inverted)),
            _ => None,
        }
    }

    fn open(&mut self) {
        let dev = match &self.kind {
            Kind::Com { dev, .. } | Kind::Cm108 { dev, .. } => dev.clone(),
            _ => return,
        };
        let r = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open(&dev)
            .and_then(|f| {
                match self.kind {
                    Kind::Com { .. } => setup_serial(&f)?,
                    _ => check_hidraw(&f)?,
                }
                Ok(f)
            });
        match r {
            Ok(f) => {
                self.file = Some(f);
                if std::mem::take(&mut self.failed) {
                    self.error = Some(format!("Device is successfully reopened: {}", dev.display()));
                }
            }
            Err(e) => self.fail(format!("OPEN DEVICE: {}: {e}", dev.display())),
        }
    }

    fn fail(&mut self, e: String) {
        self.file = None;
        self.retry = Instant::now() + Duration::from_secs(3);
        if !std::mem::replace(&mut self.failed, true) {
            self.error = Some(e);
        }
    }

    fn ready(&mut self) -> bool {
        if self.file.is_none() && Instant::now() >= self.retry {
            self.open();
        }
        self.file.is_some()
    }

    pub fn set(&mut self, on: bool) {
        let v = on != self.inverted;
        let r = match &self.kind {
            Kind::File(p) => {
                if v {
                    File::create(p).map(drop)
                } else {
                    match std::fs::remove_file(p) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                        _ => Ok(()),
                    }
                }
            }
            Kind::Gpio(p) => OpenOptions::new().write(true).open(p).and_then(|mut f| f.write_all(if v { b"1" } else { b"0" })),
            Kind::Com { bits, .. } => {
                let bits = *bits;
                if !self.ready() {
                    return;
                }
                let req = if v { libc::TIOCMBIS } else { libc::TIOCMBIC };
                let fd = self.file.as_ref().map_or(-1, AsRawFd::as_raw_fd);
                // SAFETY: the request takes a pointer to an int, alive for the call.
                check(unsafe { libc::ioctl(fd, req, &bits) })
            }
            Kind::Cm108 { mask, .. } => {
                let report = [0, 0, if v { *mask } else { 0 }, *mask, 0];
                if !self.ready() {
                    return;
                }
                self.file.as_mut().map_or(Ok(()), |f| f.write_all(&report))
            }
            Kind::Vox(_) | Kind::Ctrl | Kind::Sinus { .. } => return,
        };
        match r {
            Err(e) => self.fail(format!("Setting value for wire {}: {e}", self.text)),
            Ok(()) if self.file.is_none() => self.failed = false,
            Ok(()) => {}
        }
    }

    /// Level of an input wire. VOX and CTRL are decided by the caller.
    pub fn get(&mut self) -> bool {
        let raw = match &self.kind {
            Kind::File(p) => p.exists(),
            Kind::Gpio(p) => match std::fs::read(p) {
                Ok(b) => {
                    self.failed = false;
                    b.first() == Some(&b'1')
                }
                Err(e) => {
                    self.fail(format!("Getting value of wire {}: {e}", self.text));
                    return false;
                }
            },
            Kind::Com { bits, .. } => {
                let bits = *bits;
                if !self.ready() {
                    return false;
                }
                let fd = self.file.as_ref().map_or(-1, AsRawFd::as_raw_fd);
                let mut v: i32 = 0;
                // SAFETY: the request stores one int through a valid pointer.
                match check(unsafe { libc::ioctl(fd, libc::TIOCMGET, &mut v) }) {
                    Ok(()) => v & bits != 0,
                    Err(e) => {
                        self.fail(format!("Getting value of wire {}: {e}", self.text));
                        return false;
                    }
                }
            }
            Kind::Cm108 { mask, .. } => {
                let mask = *mask;
                if !self.ready() {
                    return false;
                }
                let mut report = [0; 4];
                // Read everything pending; the last report counts.
                while let Some(f) = &mut self.file {
                    match f.read(&mut report) {
                        Ok(n) if n > 0 => self.level = report[0] & mask != 0,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Ok(_) => break,
                        Err(e) => {
                            self.fail(format!("Getting value of wire {}: {e}", self.text));
                            return false;
                        }
                    }
                }
                self.level
            }
            Kind::Vox(_) | Kind::Ctrl | Kind::Sinus { .. } => return false,
        };
        raw != self.inverted
    }
}

fn check(r: i32) -> std::io::Result<()> {
    if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

/// Reports written to anything else, such as a disk, would destroy data.
fn check_hidraw(f: &File) -> std::io::Result<()> {
    const HIDIOCGRAWINFO: libc::c_ulong = 0x8008_4803;
    let mut info = [0u8; 8];
    // SAFETY: the request stores 8 bytes (bus, vendor, product) into the array.
    check(unsafe { libc::ioctl(f.as_raw_fd(), HIDIOCGRAWINFO as _, info.as_mut_ptr()) })
        .map_err(|_| std::io::Error::other("not a USB sound device (hidraw)"))
}

fn setup_serial(f: &File) -> std::io::Result<()> {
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
    fn p(s: &str, role: &str, out: bool) -> Result<Wire, String> {
        Wire::parse(s, role, out, "/nonexistent".as_ref())
    }
    #[test]
    fn errors_like_original() {
        assert_eq!(p("NOPE:1", "PTT", true).err().unwrap(), "Invalid radio interface type: \"NOPE\"");
        assert_eq!(p("COM:/dev/null:CTS:N", "PTT", true).err().unwrap(), "WRITE: wire \"COM:/dev/null:CTS\": Invalid access to wire on the device");
        assert!(p("CM108:/dev/null:GPIO1", "COS", false).err().unwrap().starts_with("READ:"));
        assert_eq!(p("VOX:500", "STATIC", true).err().unwrap(), "Interface type VOX not allowed for signal STATIC");
    }
    #[test]
    fn file_wires() {
        let d = std::env::temp_dir().join(format!("frn-wire-{}", std::process::id()));
        for (mode, on, off) in [("N", true, false), ("INV", false, true), ("1", false, true)] {
            let spec = format!("FILE:{}::{mode}", d.display());
            let mut o = p(&spec, "PTT", true).unwrap();
            let mut i = p(&spec, "COS", false).unwrap();
            o.set(true);
            assert_eq!((d.exists(), i.get()), (on, true), "{mode}");
            o.set(false);
            assert_eq!((d.exists(), i.get()), (off, false), "{mode}");
        }
        let _ = std::fs::remove_file(d);
    }
    #[test]
    fn writes_only_to_hidraw() {
        let d = std::env::temp_dir().join(format!("frn-disk-{}", std::process::id()));
        std::fs::write(&d, "precious").unwrap();
        let mut w = p(&format!("CM108:{}:GPIO3", d.display()), "PTT", true).unwrap();
        w.set(true);
        assert!(w.error.take().unwrap().contains("hidraw"));
        assert_eq!(std::fs::read(&d).unwrap(), b"precious");
        let _ = std::fs::remove_file(d);
    }
    #[test]
    fn special_types() {
        assert_eq!(p("VOX:5000", "COS", false).unwrap().vox(), Some(5000.0));
        assert_eq!(p("sinus:1000:0.5", "PTT", true).unwrap().tone(), Some((1000.0, 0.5, false)));
        assert!(p("CTRL", "COS", false).unwrap().is_ctrl());
        assert_eq!(split(r"FILE:a\:b:c"), ["FILE", "a:b", "c"]);
    }
}
