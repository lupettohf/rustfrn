//! Local command channel: `<code>:<args>\r\n` requests over loopback TCP,
//! answered with `+OK`, `+N` followed by N lines, or `-ERROR`.
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::Duration;

/// Appends a length-prefixed string: two hex digits, or for 128 bytes and more
/// `8n` followed by n big-endian length bytes in hex.
pub fn put_str(out: &mut Vec<u8>, s: &[u8]) {
    let n = s.len();
    if n < 128 {
        out.extend(format!("{n:02X}").bytes());
    } else {
        let hex = format!("{n:X}");
        let hex = if hex.len() % 2 == 1 { format!("0{hex}") } else { hex };
        out.extend(format!("8{}{hex}", hex.len() / 2).bytes());
    }
    out.extend_from_slice(s);
}

pub fn request(code: &str, args: &[&str], tail: &str) -> Vec<u8> {
    let mut v = format!("{code}:").into_bytes();
    args.iter().for_each(|a| put_str(&mut v, a.as_bytes()));
    v.extend(tail.bytes());
    v.extend(b"\r\n");
    v
}

/// Cursor over the arguments of a request or an encoded payload line.
#[derive(Clone)]
pub struct Args<'a>(pub &'a [u8]);

impl<'a> Args<'a> {
    fn hex_byte(&mut self) -> Option<usize> {
        let h = std::str::from_utf8(self.0.get(..2)?).ok()?;
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.0 = &self.0[2..];
        usize::from_str_radix(h, 16).ok()
    }
    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let mut n = self.hex_byte()?;
        if n >= 0x80 {
            let count = n - 0x80;
            if !(1..=4).contains(&count) {
                return None;
            }
            n = 0;
            for _ in 0..count {
                n = n << 8 | self.hex_byte()?;
            }
        }
        let s = self.0.get(..n)?;
        self.0 = &self.0[n..];
        Some(s)
    }
    /// A string, trimmed; `None` for malformed or non UTF-8 input.
    pub fn str(&mut self) -> Option<&'a str> {
        std::str::from_utf8(self.bytes()?).ok().map(str::trim)
    }
    pub fn byte(&mut self) -> Option<u8> {
        let (b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*b)
    }
    pub fn end(&self) -> Option<()> {
        self.0.is_empty().then_some(())
    }
}

/// Error replies: (wire text, message, process exit code).
pub const ERRORS: &[(&str, &str, i32)] = &[
    ("NONET", "Wrong network", 25),
    ("NOSUPPORT", "Not supported", 20),
    ("NOCLIENT", "No client online", 27),
    ("FAKE", "Fake", 26),
    ("DENIED", "Operation denied", 18),
    ("BUSY", "Busy", 21),
    ("NOTCONNECTED", "Not connected", 19),
    ("NOTADMIN", "Not admin", 18),
    ("NOTOWNER", "Not owner", 18),
    ("NOLIST", "No clients list mode", 29),
    ("ERROR", "Operation error", 3),
    ("NOMANAGER", "FRN System Manager not found", 30),
    ("TOOMANYMANAGERS", "Found too many FRN System Managers", 31),
    ("WRONGTEXT", "Wrong command parameters or text", 32),
    ("WRONGEMAIL", "Wrong email", 33),
    ("NOTREGISTERED", "Not registered", 34),
    ("NOSPEAKER", "No speaker", 36),
];

#[derive(Debug)]
pub enum ChanError {
    NoAnswer,
    TimedOut,
    Io(io::Error),
    Refused { text: String, code: i32 },
}

impl ChanError {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::NoAnswer => 24,
            Self::TimedOut => 28,
            Self::Io(_) => 16,
            Self::Refused { code, .. } => *code,
        }
    }
}

impl std::fmt::Display for ChanError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::NoAnswer => f.write_str("No answer"),
            Self::TimedOut => f.write_str("Answer timed out"),
            Self::Io(e) => match e.raw_os_error() {
                Some(n) => {
                    let text = e.to_string();
                    write!(f, "Socket error ({n}): {}", text.split(" (os error").next().unwrap_or(""))
                }
                None => write!(f, "Socket error: {e}"),
            },
            Self::Refused { text, .. } => f.write_str(text),
        }
    }
}

impl From<io::Error> for ChanError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Self::TimedOut,
            _ => Self::Io(e),
        }
    }
}

/// Upper bound for a reply, so a rogue listener cannot exhaust memory.
const MAX_REPLY: u64 = 64 * 1024 * 1024;

/// Sends one request to the local daemon and returns the payload lines.
pub fn call(ip: IpAddr, port: u16, request: &[u8]) -> Result<Vec<Vec<u8>>, ChanError> {
    let timeout = Duration::from_secs(3);
    let mut s = TcpStream::connect_timeout(&SocketAddr::new(ip, port), timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    s.write_all(request)?;
    let mut r = BufReader::new(s.take(MAX_REPLY));
    let mut line = || -> Result<Vec<u8>, ChanError> {
        let mut l = Vec::new();
        r.read_until(b'\n', &mut l)?;
        if l.pop() != Some(b'\n') {
            return Err(ChanError::NoAnswer);
        }
        if l.last() == Some(&b'\r') {
            l.pop();
        }
        Ok(l)
    };
    let head = line()?;
    let head = String::from_utf8_lossy(&head).into_owned();
    if head == "+OK" {
        return Ok(Vec::new());
    }
    if let Some(n) = head.strip_prefix('+').and_then(|n| n.parse::<usize>().ok()) {
        let mut out = Vec::new();
        for _ in 0..n {
            out.push(line()?);
        }
        return Ok(out);
    }
    let known = head.strip_prefix('-').and_then(|h| ERRORS.iter().find(|e| e.0 == h));
    Err(match known {
        Some((_, text, code)) => ChanError::Refused { text: (*text).into(), code: *code },
        None => ChanError::Refused { text: "Unknown answer".into(), code: 3 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encodes_like_original() {
        assert_eq!(request("00D", &["Room", "3600", "a@b.it"], "1"), b"00D:04Room04360006a@b.it1\r\n");
        assert_eq!(request("00S", &["a@b.it", "Room", "R2", "3"], ""), b"00S:06a@b.it04Room02R2013\r\n");
        let mut v = Vec::new();
        put_str(&mut v, &[b'x'; 128]);
        assert_eq!(&v[..4], b"8180");
        assert_eq!(Args(&v).bytes().unwrap().len(), 128);
        let mut v = Vec::new();
        put_str(&mut v, &[b'x'; 500]);
        assert_eq!(&v[..6], b"8201F4");
        assert_eq!(Args(&v).bytes().unwrap().len(), 500);
    }
    #[test]
    fn malformed_arguments() {
        for bad in [&b"0"[..], b"05abc", b"ZZ", b"80", b"8F00", b"84FFFFFFFF", b"+1a"] {
            assert!(Args(bad).bytes().is_none(), "{bad:?}");
        }
        assert!(Args(b"02\xff\xfe").str().is_none());
    }
}
