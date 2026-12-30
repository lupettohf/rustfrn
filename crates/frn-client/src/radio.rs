//! Wires to the transceiver: PTT, COS (carrier), and indicator outputs.
use crate::usrp::{self, Link};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg_attr(windows, path = "radio/windows.rs")]
#[cfg_attr(not(windows), path = "radio/unix.rs")]
mod system;
use system::Port;

/// A device on this computer that can be connected to a radio.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The beginnings of a wire that mean it, such as `COM:/dev/ttyUSB0`; the
    /// best one comes first.
    pub names: Vec<String>,
    /// What the maker calls it.
    pub label: String,
    /// This program may use it.
    pub allowed: bool,
}

pub fn found() -> Vec<Found> {
    let radio = usrp::found().then(|| Found { names: vec![usrp::AUTO.into()], label: "RadioFoundry".into(), allowed: true });
    radio.into_iter().chain(system::list()).collect()
}

/// Wires of a serial port.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Line {
    St,
    Sr,
    Cts,
    Ring,
    Dsr,
    Dcd,
    Le,
    Dtr,
    Rts,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Com { dev: PathBuf, line: Line },
    Cm108 { dev: PathBuf, mask: u8 },
    File(PathBuf),
    Gpio(PathBuf),
    Vox(f32),
    Ctrl,
    Sinus { freq: f32, amp: f32 },
    /// The radio does it itself.
    Usrp,
}

#[cfg(windows)]
pub const TYPES: &str = "COM
  CTS - Input
  DCD - Input
  RING - Input
  DSR - Input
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
USRP
  PTT - Output
  COS - Input";

#[cfg(not(windows))]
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
USRP
  PTT - Output
  COS - Input
GPIO
  <name in /sys/class/gpio> - Input/Output";

pub struct Wire {
    kind: Kind,
    inverted: bool,
    text: String,
    port: Option<Port>,
    radio: Option<Arc<Link>>,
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
            // In paths of Windows it also separates folders.
            '\\' if cfg!(windows) && !it.clone().next().is_some_and(|n| ":\\".contains(n)) => {
                out.last_mut().expect("never empty").push(c);
            }
            '\\' => out.last_mut().expect("never empty").extend(it.next()),
            // As in C:/ptt.txt
            ':' if cfg!(windows)
                && it.clone().next().is_some_and(|n| "/\\".contains(n))
                && out.last().is_some_and(|f| f.len() == 1 && f.as_bytes()[0].is_ascii_alphabetic()) =>
            {
                out.last_mut().expect("never empty").push(c);
            }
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
        let need_dev = |d: Option<PathBuf>| d.filter(|_| !dev.is_empty()).ok_or(format!("{ty}: Device not found"));
        let mut mode = get(3);
        let mut radio = None;
        let kind = match ty.as_str() {
            "COM" => {
                let (line, out) = match wire.as_str() {
                    "ST" => (Line::St, Some(false)),
                    "SR" => (Line::Sr, Some(false)),
                    "CTS" => (Line::Cts, Some(false)),
                    "RING" => (Line::Ring, Some(false)),
                    "DSR" => (Line::Dsr, Some(false)),
                    "DCD" => (Line::Dcd, Some(false)),
                    "LE" => (Line::Le, Some(true)),
                    "DTR" => (Line::Dtr, Some(true)),
                    "RTS" => (Line::Rts, Some(true)),
                    _ => (Line::St, None),
                };
                direction(out)?;
                Kind::Com { dev: need_dev(system::device(false, dev, base))?, line }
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
                Kind::Cm108 { dev: need_dev(system::device(true, dev, base))?, mask }
            }
            "FILE" => Kind::File(need_dev(Some(base.join(dev)))?),
            // GPIO:<number>:<directory>:MODE through sysfs, as the sample config shows.
            "GPIO" if cfg!(windows) => return Err("GPIO: Device not found".into()),
            "GPIO" => {
                let dir = if get(2).is_empty() { format!("gpio{dev}") } else { get(2).to_owned() };
                if dir.contains('/') || dir.starts_with('.') {
                    return Err(format!("wire \"{full}\": Wire not found on the device"));
                }
                Kind::Gpio(Path::new("/sys/class/gpio").join(dir).join("value"))
            }
            "USRP" => {
                direction(match wire.as_str() {
                    "PTT" => Some(true),
                    "COS" => Some(false),
                    _ => None,
                })?;
                let to = usrp::target(&format!("USRP:{dev}")).and_then(Result::ok).ok_or("USRP: Device not found")?;
                radio = Some(Link::get(to));
                // Both ends agree on what is on.
                mode = "";
                Kind::Usrp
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
            port: None,
            radio,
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
    pub fn is_broken(&self) -> bool {
        self.failed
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
        let (dev, r) = match &self.kind {
            Kind::Com { dev, .. } => (dev.clone(), Port::serial(dev)),
            Kind::Cm108 { dev, .. } => (dev.clone(), Port::cm108(dev)),
            _ => return,
        };
        match r {
            Ok(p) => {
                self.port = Some(p);
                if std::mem::take(&mut self.failed) {
                    self.error = Some(format!("Device is successfully reopened: {}", dev.display()));
                }
            }
            Err(e) => self.fail(format!("OPEN DEVICE: {}: {e}", dev.display())),
        }
    }

    fn fail(&mut self, e: String) {
        self.port = None;
        self.retry = Instant::now() + Duration::from_secs(3);
        if !std::mem::replace(&mut self.failed, true) {
            self.error = Some(e);
        }
    }

    fn ready(&mut self) -> bool {
        if self.port.is_none() && Instant::now() >= self.retry {
            self.open();
        }
        self.port.is_some()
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
            Kind::Com { line, .. } => {
                let line = *line;
                if !self.ready() {
                    return;
                }
                self.port.as_ref().map_or(Ok(()), |p| p.set(line, v))
            }
            Kind::Cm108 { mask, .. } => {
                let report = [0, 0, if v { *mask } else { 0 }, *mask, 0];
                if !self.ready() {
                    return;
                }
                self.port.as_mut().map_or(Ok(()), |p| p.report(&report))
            }
            Kind::Usrp => self.radio.as_ref().map_or(Ok(()), |r| r.key(v)),
            Kind::Vox(_) | Kind::Ctrl | Kind::Sinus { .. } => return,
        };
        match r {
            Err(e) => self.fail(format!("Setting value for wire {}: {e}", self.text)),
            Ok(()) if self.port.is_none() => self.failed = false,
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
            Kind::Com { line, .. } => {
                let line = *line;
                if !self.ready() {
                    return false;
                }
                match self.port.as_ref().map_or(Ok(false), |p| p.get(line)) {
                    Ok(v) => v,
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
                match self.port.as_mut().map_or(Ok(None), Port::keys) {
                    Ok(Some(keys)) => self.level = keys & mask != 0,
                    Ok(None) => {}
                    Err(e) => {
                        self.fail(format!("Getting value of wire {}: {e}", self.text));
                        return false;
                    }
                }
                self.level
            }
            Kind::Usrp => match self.radio.as_ref().map_or(Ok(false), |r| r.signal()) {
                Ok(v) => {
                    self.failed = false;
                    v
                }
                Err(e) => {
                    self.fail(format!("Getting value of wire {}: {e}", self.text));
                    return false;
                }
            },
            Kind::Vox(_) | Kind::Ctrl | Kind::Sinus { .. } => return false,
        };
        raw != self.inverted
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
        assert_eq!(p("COM:COM9:CTS:N", "PTT", true).err().unwrap(), "WRITE: wire \"COM:COM9:CTS\": Invalid access to wire on the device");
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
    #[cfg(unix)]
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
        #[cfg(windows)]
        assert_eq!(split(r"FILE:C:\x\ptt::1"), ["FILE", r"C:\x\ptt", "", "1"]);
    }
}
