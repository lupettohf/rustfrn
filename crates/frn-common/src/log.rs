//! Event log: timestamped lines to stdout or an append-only file.
use crate::charset::Charset;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Mutex;

enum Out {
    Stdout,
    File(PathBuf, File),
}

pub struct Logger {
    out: Mutex<Out>,
    /// Other than UTF-8.
    charset: Option<Charset>,
    /// The last lines and the number of all lines so far.
    recent: Mutex<(u64, std::collections::VecDeque<String>)>,
}

const RECENT_LINES: usize = 500;

/// Makes text safe for a one-line log entry: control characters become `\xNN`.
pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() {
            let mut b = [0; 4];
            for b in c.encode_utf8(&mut b).bytes() {
                o.push_str(&format!("\\x{b:02X}"));
            }
        } else {
            o.push(c);
        }
    }
    o
}

fn open(path: &std::path::Path) -> std::io::Result<File> {
    // The log may contain addresses and e-mails: not world readable.
    OpenOptions::new().append(true).create(true).mode(0o640).open(path)
}

impl Logger {
    pub fn stdout() -> Self {
        Self::with(Out::Stdout)
    }
    pub fn file(path: PathBuf) -> std::io::Result<Self> {
        let f = open(&path)?;
        Ok(Self::with(Out::File(path, f)))
    }
    fn with(out: Out) -> Self {
        Self { out: Mutex::new(out), charset: None, recent: Mutex::default() }
    }
    pub fn encoded(self, charset: Option<Charset>) -> Self {
        Self { charset, ..self }
    }
    fn write(&self, line: String) {
        let mut bytes = self.charset.as_ref().map_or_else(|| line.clone().into_bytes(), |c| c.encode(&line));
        bytes.push(b'\n');
        {
            let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
            // A full disk must not take the service down.
            let _ = match &mut *out {
                Out::Stdout => std::io::stdout().lock().write_all(&bytes),
                Out::File(_, f) => f.write_all(&bytes),
            };
        }
        let mut r = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        if r.1.len() == RECENT_LINES {
            r.1.pop_front();
        }
        r.1.push_back(line);
        r.0 += 1;
    }
    /// Line without a timestamp (start-up banner).
    pub fn raw(&self, text: &str) {
        self.write(escape(text));
    }
    pub fn log(&self, text: &str) {
        let t = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        self.write(format!("{t}: {}", escape(text)));
    }
    pub fn error(&self, text: &str) {
        self.log(&format!("ERROR: {text}"));
    }
    /// The kept lines after line number `n`, and the number of the last one.
    pub fn since(&self, n: u64) -> (u64, Vec<String>) {
        let r = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        // A number from before a restart can be too high: show everything.
        let new = if n > r.0 { r.0 } else { r.0 - n };
        let skip = r.1.len() - r.1.len().min(new as usize);
        (r.0, r.1.iter().skip(skip).cloned().collect())
    }
    /// Reopens the file by name (after log rotation).
    pub fn reopen(&self) {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        if let Out::File(path, f) = &mut *out {
            if let Ok(new) = open(path) {
                *f = new;
            }
        }
    }
}
