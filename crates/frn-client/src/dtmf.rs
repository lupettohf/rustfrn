//! DTMF tone decoder and the commands triggered by tones from the radio.
use crate::dsp::Block;
use std::{path::{Path, PathBuf}, time::{Duration, Instant}};

const LOW: [f32; 4] = [697.0, 770.0, 852.0, 941.0];
const HIGH: [f32; 4] = [1209.0, 1336.0, 1477.0, 1633.0];
const KEYS: &[u8; 16] = b"123A456B789C*0#D";
const WINDOW: usize = 200;
const STEP: usize = 100;

/// Goertzel analysis of overlapping 25 ms windows. A digit is reported once
/// when it stays the same for `factor` + 1 windows, and again only after a gap.
pub struct Decoder {
    silence: f32,
    quality: f32,
    factor: u32,
    buf: Vec<f32>,
    candidate: Option<u8>,
    count: u32,
    reported: bool,
    gap: u32,
}

impl Decoder {
    pub fn new(silence: f32, quality: f32, factor: u32) -> Self {
        Self { silence, quality, factor, buf: Vec::new(), candidate: None, count: 0, reported: false, gap: 0 }
    }

    pub fn run(&mut self, b: &Block) -> Vec<char> {
        self.buf.extend_from_slice(b);
        let mut out = Vec::new();
        while self.buf.len() >= WINDOW {
            let key = self.window();
            self.buf.drain(..STEP);
            if key.is_some() && key == self.candidate {
                self.gap = 0;
                self.count += 1;
                if self.count > self.factor && !self.reported {
                    self.reported = true;
                    out.extend(key.map(char::from));
                }
            } else {
                // One bad window inside a tone does not end it.
                self.gap += 1;
                if self.gap >= 2 || self.candidate.is_none() || !self.reported {
                    self.candidate = key;
                    self.count = u32::from(key.is_some());
                    self.reported = false;
                    self.gap = 0;
                }
            }
        }
        out
    }

    fn window(&self) -> Option<u8> {
        let w = &self.buf[..WINDOW];
        let mag = |f: f32| {
            let c = 2.0 * (2.0 * std::f32::consts::PI * f / 8000.0).cos();
            let (mut a, mut b) = (0.0, 0.0);
            for x in w {
                (a, b) = (x + c * a - b, a);
            }
            (a * a + b * b - c * a * b).max(0.0).sqrt() / WINDOW as f32
        };
        let best = |f: [f32; 4]| {
            let m = f.map(mag);
            let i = (0..4).fold(0, |i, j| if m[j] > m[i] { j } else { i });
            (i, m[i], m.iter().map(|x| x * x).sum::<f32>().sqrt())
        };
        let ((r, lm, l), (c, hm, h)) = (best(LOW), best(HIGH));
        let g = (l * l + h * h).sqrt();
        let t = w.iter().map(|x| x * x).sum::<f32>().sqrt() / WINDOW as f32;
        if g < self.silence || g <= 0.0 || t <= 0.0 {
            return None;
        }
        // About 5 for a clean pair of equally strong tones.
        let k = (g / t) * (l / g) * (h / g) * (lm / l) * (hm / h);
        (k >= self.quality).then(|| KEYS[r * 4 + c])
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Reset,
    Network(String),
    Execute(PathBuf),
    Status,
    ExecPlay(PathBuf),
    Connect { host: String, port: u16, network: String },
}

impl Action {
    /// Deferred commands wait for the end of the transmission.
    pub fn deferred(&self) -> bool {
        matches!(self, Self::Network(_) | Self::ExecPlay(_) | Self::Connect { .. })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub code: String,
    pub action: Action,
}

impl std::fmt::Display for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}:", self.code)?;
        match &self.action {
            Action::Reset => f.write_str("RESET"),
            Action::Status => f.write_str("STATUS"),
            Action::Network(n) => write!(f, "NETWORK:{n}"),
            Action::Execute(p) => write!(f, "EXECUTE:{}", p.display()),
            Action::ExecPlay(p) => write!(f, "EXECPLAY:{}", p.display()),
            Action::Connect { host, port, network } => write!(f, "CONNECT:{host}:{port}:{network}"),
        }
    }
}

/// Parses `code:COMMAND[:args];...`; unusable entries are left out.
pub fn parse_commands(s: &str, base: &Path) -> Vec<Command> {
    let mut out: Vec<Command> = Vec::new();
    for item in s.split(';') {
        let mut f = item.splitn(3, ':').map(str::trim);
        let code = f.next().unwrap_or("").to_ascii_uppercase();
        let name = f.next().unwrap_or("").to_ascii_uppercase();
        let arg = f.next().unwrap_or("");
        let path = || (!arg.is_empty()).then(|| base.join(arg));
        let action = match name.as_str() {
            "RESET" | "R" | "RES" => Some(Action::Reset),
            "STATUS" | "S" | "STA" => Some(Action::Status),
            "NETWORK" | "N" | "NET" => (!arg.is_empty()).then(|| Action::Network(arg.into())),
            "EXECUTE" | "E" | "EXEC" => path().map(Action::Execute),
            "EXECPLAY" | "P" | "PLAY" => path().map(Action::ExecPlay),
            "CONNECT" | "C" | "CONN" => {
                let mut a = arg.splitn(3, ':').map(str::trim);
                let host = a.next().filter(|h| !h.is_empty());
                let port = a.next().and_then(frn_common::value::parse_port);
                match (host, port) {
                    (Some(h), Some(port)) => {
                        Some(Action::Connect { host: h.into(), port, network: a.next().unwrap_or("").into() })
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let valid = !code.is_empty() && code.bytes().all(|b| KEYS.contains(&b));
        let clash = out.iter().any(|c| c.code.contains(&code) || code.contains(&c.code));
        if let (true, false, Some(action)) = (valid, clash, action) {
            out.push(Command { code, action });
        }
    }
    out
}

/// Collects digits until they end with the code of a command.
pub struct Matcher {
    pub decoder: Decoder,
    pub commands: Vec<Command>,
    timeout: Duration,
    digits: String,
    first: Instant,
}
impl Matcher {
    pub fn new(decoder: Decoder, commands: Vec<Command>, timeout: u64) -> Self {
        Self { decoder, commands, timeout: Duration::from_secs(timeout), digits: String::new(), first: Instant::now() }
    }
    pub fn clear(&mut self) {
        self.digits.clear();
    }
    pub fn push(&mut self, key: char, now: Instant) -> Option<Command> {
        if now - self.first > self.timeout {
            self.digits.clear();
        }
        if self.digits.is_empty() {
            self.first = now;
        }
        self.digits.push(key);
        let hit = self.commands.iter().find(|c| self.digits.ends_with(&c.code)).cloned();
        if hit.is_some() {
            self.digits.clear();
        }
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dial(keys: &str, on: usize, off: usize, noise: bool) -> String {
        let mut x: Vec<f32> = vec![0.0; 777];
        let mut seed = 1u32;
        for k in keys.bytes() {
            let i = KEYS.iter().position(|c| *c == k).unwrap();
            let (l, h) = (LOW[i / 4], HIGH[i % 4]);
            x.extend((0..on * 8).map(|n| {
                let t = n as f32 / 8000.0 * 2.0 * std::f32::consts::PI;
                6000.0 * ((l * t).sin() + (h * t).sin())
            }));
            x.extend(vec![0.0; off * 8]);
        }
        if noise {
            for v in &mut x {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                *v += ((seed >> 16) % 1000) as f32 - 500.0;
            }
        }
        x.resize(x.len().div_ceil(320) * 320, 0.0);
        let mut d = Decoder::new(800.0, 2.5, 1);
        x.chunks_exact(320).flat_map(|c| d.run(c.try_into().unwrap())).collect()
    }
    #[test]
    fn decodes_all_keys_once() {
        let all = "1234567890*#ABCD1122";
        assert_eq!(dial(all, 150, 150, false), all);
        assert_eq!(dial(all, 70, 60, true), all);
        assert_eq!(dial(all, 400, 100, true), all);
    }
    #[test]
    fn ignores_single_tones() {
        let mut d = Decoder::new(800.0, 2.5, 1);
        let x: Vec<f32> = (0..8000).map(|n| 20_000.0 * (n as f32 * 0.7).sin()).collect();
        assert!(x.chunks_exact(320).all(|c| d.run(c.try_into().unwrap()).is_empty()));
    }
    #[test]
    fn commands() {
        let c = parse_commands(
            "12:RESET;34:EXEC:./x.sh; 341:N:Sub;78:CONNECT:h:10034:My:Room;9:NET;5:BOGUS;6:C:h:0:x;AB:s",
            "/d".as_ref(),
        );
        let t: Vec<_> = c.iter().map(|c| c.to_string().replace('\\', "/")).collect();
        assert_eq!(t, ["12:RESET", "34:EXECUTE:/d/./x.sh", "78:CONNECT:h:10034:My:Room", "AB:STATUS"]);
        let mut m = Matcher::new(Decoder::new(800.0, 2.5, 1), c, 15);
        let t = Instant::now();
        let hits: Vec<_> = "4434".chars().map(|k| m.push(k, t).is_some()).collect();
        assert_eq!(hits, [false, false, false, true]);
        m.push('7', t);
        assert!(m.push('8', t + Duration::from_secs(16)).is_none());
    }
}
