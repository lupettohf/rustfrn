//! Scripts, recordings and the small data files of the client.
use crate::{config::{Config, Recorder as RecorderConfig}, dsp::{to_i16, Block}, lists::Person};
use frn_common::{fsutil::{free_space, shared_with_group, write_atomic}, log::Logger};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    fs::File,
    io::{self, BufWriter, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

/// Most scripts running at a time; events that would start more are dropped.
const MAX_SCRIPTS: usize = 16;
static SCRIPTS: AtomicUsize = AtomicUsize::new(0);

struct Slot;
impl Slot {
    fn take() -> Option<Self> {
        let n = SCRIPTS.fetch_add(1, Ordering::AcqRel);
        // Dropped again at once when there are too many.
        (n < MAX_SCRIPTS).then_some(Self)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        SCRIPTS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Starts a script in the background. Values are separate arguments and never
/// pass through a shell. `done` runs when it has ended.
pub fn exec(log: &Arc<Logger>, show: bool, script: &Path, args: &[String], done: impl FnOnce() + Send + 'static) {
    let args: Vec<String> = args.iter().map(|a| if a.is_empty() { " ".into() } else { a.replace('\0', "") }).collect();
    if show {
        let shown: Vec<String> = args
            .iter()
            .map(|a| if a == " " { "\"\"".into() } else if a.contains(' ') { format!("\"{a}\"") } else { a.clone() })
            .collect();
        log.log(&format!("EXEC: {} {}", script.display(), shown.join(" ")));
    }
    let Some(slot) = Slot::take() else {
        log.error(&format!("EXEC: {MAX_SCRIPTS} scripts are running already, not started: {}", script.display()));
        return;
    };
    let (mut command, args) = prepare(script, args);
    let child = command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match child {
        Ok(mut c) => {
            let wait = move || {
                let _ = c.wait();
                drop(slot);
                done();
            };
            if let Err(e) = std::thread::Builder::new().spawn(wait) {
                log.error(&format!("EXEC: {e}"));
            }
        }
        Err(e) => {
            log.error(&format!("EXEC: Error of executing \"{}\": {e}", script.display()));
        }
    }
}

#[cfg(not(windows))]
fn prepare(script: &Path, args: Vec<String>) -> (Command, Vec<String>) {
    use std::os::unix::process::CommandExt;
    let mut command = Command::new(script);
    // Our threads block signals, which would go on in the script.
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(|| {
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            Ok(())
        });
    }
    (command, args)
}

#[cfg(windows)]
fn prepare(script: &Path, args: Vec<String>) -> (Command, Vec<String>) {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new(script);
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let batch = script.extension().is_some_and(|e| e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd"));
    (command, if batch { args.iter().map(|a| for_batch(a)).collect() } else { args })
}

/// Batch files put their arguments into the command line as text, where these
/// characters could start other programs. Names and messages come from others.
#[cfg(any(windows, test))]
fn for_batch(a: &str) -> String {
    a.chars().map(|c| if c.is_control() || "\"%!^&|<>".contains(c) { '_' } else { c }).collect()
}

pub fn person_args(p: &Person) -> [String; 6] {
    let id = if p.id.is_empty() { "-".to_owned() } else { p.id.clone() };
    [p.callsign.clone(), p.city.clone(), p.country.clone(), p.band.clone(), p.description.clone(), id]
}

// ---- recorder

pub struct Recording {
    out: BufWriter<File>,
    pub path: PathBuf,
    pub samples: u32,
    max: u32,
}

impl Recording {
    /// `side` is `S` (from the server) or `R` (from the radio).
    pub fn start(c: &RecorderConfig, side: char) -> io::Result<Self> {
        let now = chrono::Local::now();
        let dir = c.dir.join(now.format(c.subdir).to_string());
        std::fs::create_dir_all(&dir)?;
        let stamp = now.format(if c.long_names { "%Y%m%d%H%M%S%3f" } else { "%Y%m%d%H%M%S" });
        let mut last = None;
        // Never overwrite: with short names two recordings may share a second.
        for n in 0..100 {
            let extra = if n == 0 { String::new() } else { format!("_{n}") };
            let path = dir.join(format!("{stamp}{side}{extra}.wav"));
            match shared_with_group(File::options().write(true).create_new(true)).open(&path) {
                Ok(f) => {
                    if free_space(&dir).is_some_and(|n| n < MIN_FREE) {
                        let _ = std::fs::remove_file(&path);
                        return Err(io::ErrorKind::StorageFull.into());
                    }
                    let mut out = BufWriter::new(f);
                    out.write_all(&header(0))?;
                    let max = (c.max_time * 8000) as u32;
                    return Ok(Self { out, path, samples: 0, max });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| io::ErrorKind::AlreadyExists.into()))
    }
    pub fn full(&self) -> bool {
        self.samples >= self.max
    }
    pub fn write(&mut self, b: &Block) -> io::Result<()> {
        for x in b {
            self.out.write_all(&to_i16(*x).to_le_bytes())?;
        }
        self.samples = self.samples.saturating_add(b.len() as u32);
        Ok(())
    }
    pub fn finish(mut self) -> io::Result<(PathBuf, u32)> {
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&header(self.samples))?;
        self.out.flush()?;
        Ok((self.path, self.samples / 8))
    }
}

/// No recording starts with less than this left on the disk.
const MIN_FREE: u64 = 100 << 20;

fn header(samples: u32) -> Vec<u8> {
    let data = samples.saturating_mul(2).min(u32::MAX - 36);
    let mut h = Vec::with_capacity(44);
    h.extend(b"RIFF");
    h.extend((36 + data).to_le_bytes());
    h.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    h.extend(8000u32.to_le_bytes());
    h.extend(16_000u32.to_le_bytes());
    h.extend(b"\x02\0\x10\0data");
    h.extend(data.to_le_bytes());
    h
}

// ---- backupserver1.dat, dynpass1.dat

const HEADER: &str = "# This file was created automatically.\r\n# DO NOT EDIT !!!!\r\n#\r\n\r\n";

fn records(path: &Path) -> Vec<Vec<String>> {
    let text = std::fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .filter(|l| !l.starts_with('#') && l.contains('|'))
        .map(|l| l.trim().split('|').map(str::to_owned).collect())
        .collect()
}

/// Replaces the record starting with `key`.
fn store(path: &Path, key: &[&str], value: &[&str]) -> io::Result<()> {
    let clean = |s: &str| s.chars().filter(|c| !c.is_control() && *c != '|').collect::<String>();
    let mut out = HEADER.to_owned();
    for r in records(path) {
        if !matches(&r, key) {
            out.push_str(&(r.join("|") + "\n"));
        }
    }
    let now = chrono::Local::now().format("%Y%m%d%H%M%S").to_string();
    let rec: Vec<String> = key.iter().chain(value).map(|s| clean(s)).chain([now]).collect();
    out.push_str(&(rec.join("|") + "\n"));
    write_atomic(path, out.as_bytes())
}
fn matches(r: &[String], key: &[&str]) -> bool {
    r.len() > key.len() && key.iter().zip(r).all(|(k, v)| k.eq_ignore_ascii_case(v))
}

pub fn backup_server(c: &Config) -> Option<(String, u16)> {
    let m = &c.server.main;
    let port = m.port.to_string();
    let r = records(&c.system.backup_file).into_iter().find(|r| matches(r, &[&m.address, &port]))?;
    Some((r.get(2)?.clone(), frn_common::value::parse_port(r.get(3)?)?))
}
pub fn save_backup_server(c: &Config, host: &str, port: u16) -> io::Result<()> {
    let m = &c.server.main;
    store(&c.system.backup_file, &[&m.address, &m.port.to_string()], &[host, &port.to_string()])
}
pub fn dynamic_password(c: &Config, host: &str) -> Option<String> {
    let r = records(&c.system.dynpass_file).into_iter().find(|r| matches(r, &[&c.auth.email, host]))?;
    r.get(2).cloned().filter(|p| !p.is_empty())
}
pub fn save_dynamic_password(c: &Config, host: &str, password: &str) -> io::Result<()> {
    store(&c.system.dynpass_file, &[&c.auth.email, host], &[password])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::tests::cfg, dsp::SILENT};
    #[test]
    fn batch_files_get_harmless_text() {
        assert_eq!(for_batch("IU0ABC, Aldo (1)"), "IU0ABC, Aldo (1)");
        assert_eq!(for_batch("a\"&calc|%PATH%^\n"), "a__calc__PATH___");
    }
    #[test]
    fn data_files() {
        let d = std::env::temp_dir().join(format!("frn-dat-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut c = cfg("").unwrap();
        c.system.backup_file = d.join("b.dat");
        c.system.dynpass_file = d.join("p.dat");
        assert!(backup_server(&c).is_none());
        save_backup_server(&c, "b.srv", 10025).unwrap();
        save_backup_server(&c, "c.srv", 10026).unwrap();
        assert_eq!(backup_server(&c).unwrap(), ("c.srv".into(), 10026));
        save_dynamic_password(&c, "127.0.0.1", "ABC").unwrap();
        save_dynamic_password(&c, "other", "XYZ").unwrap();
        assert_eq!(dynamic_password(&c, "127.0.0.1").unwrap(), "ABC");
        assert_eq!(std::fs::read_to_string(&c.system.backup_file).unwrap().matches("127.0.0.1").count(), 1);
        let mut r = cfg("[Recorder]\nEnabled=1\n").unwrap().recorder;
        r.dir = d.join("rec");
        let mut a = Recording::start(&r, 'R').unwrap();
        a.write(&SILENT).unwrap();
        let (p, ms) = a.finish().unwrap();
        assert_eq!((ms, std::fs::read(&p).unwrap().len()), (40, 44 + 640));
        assert!(frn_common::wav::read_file(&p).is_ok());
        let _ = std::fs::remove_dir_all(d);
    }
}
