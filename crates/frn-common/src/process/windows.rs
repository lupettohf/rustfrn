//! Windows. There are no signals: every program waits for events that carry
//! its PID in their names. They can only be set, so that a wrong PID file
//! never ends somebody else's process.
use super::Daemon;
use std::{
    io::{BufRead, Write},
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::Path,
    sync::{
        atomic::{AtomicU32, Ordering},
        OnceLock,
    },
    time::Duration,
};
use windows_sys::{
    core::BOOL,
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, SetHandleInformation, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0,
        },
        Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ},
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Console::{
                GetStdHandle, SetConsoleCtrlHandler, SetStdHandle, CTRL_BREAK_EVENT, CTRL_C_EVENT, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
                STD_OUTPUT_HANDLE,
            },
            Threading::{
                CreateEventW, OpenEventW, GetCurrentProcess, OpenProcess, SetEvent, WaitForMultipleObjects, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
                EVENT_MODIFY_STATE, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
            },
        },
    },
};

/// The numbers of Linux.
pub mod signal {
    pub const HUP: i32 = 1;
    pub const INT: i32 = 2;
    pub const QUIT: i32 = 3;
    pub const USR1: i32 = 10;
    pub const USR2: i32 = 12;
    pub const TERM: i32 = 15;
}

const SENT: [i32; 3] = [signal::TERM, signal::USR1, signal::USR2];
/// Set for the process that `daemonize` starts.
const STARTED: &str = "FRN_IN_BACKGROUND";

struct Handle(HANDLE);
// SAFETY: a handle may be used from every thread.
unsafe impl Send for Handle {}
impl Handle {
    fn new(h: HANDLE) -> Option<Self> {
        (!h.is_null()).then_some(Self(h))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and open.
        unsafe { CloseHandle(self.0) };
    }
}

fn event_name(pid: u32, signal: i32) -> Vec<u16> {
    format!("Global\\frn-{pid}-{signal}\0").encode_utf16().collect()
}

/// The event of a running program of ours.
fn event(pid: i32, signal: i32) -> std::io::Result<Handle> {
    // SAFETY: the name ends with a zero.
    let h = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, event_name(pid as u32, signal).as_ptr()) };
    Handle::new(h).ok_or_else(std::io::Error::last_os_error)
}

pub fn send(pid: i32, signal: i32) -> std::io::Result<()> {
    let e = event(pid, signal)?;
    // SAFETY: the event is open.
    if unsafe { SetEvent(e.0) } != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// A script or program with its arguments, which never pass through a shell;
/// for batch files they are made harmless.
pub fn script_command(script: &Path, args: Vec<String>) -> std::process::Command {
    // With `\` between folders, as batch files need it.
    let script: std::path::PathBuf = script.components().collect();
    let batch = script.extension().is_some_and(|e| e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd"));
    let mut command = std::process::Command::new(script);
    command.creation_flags(CREATE_NO_WINDOW);
    command.args(args.iter().map(|a| if batch { for_batch(a) } else { a.clone() }));
    command
}

/// Batch files put their arguments into the command line as text, where these
/// characters could start other programs. Names and messages come from others.
fn for_batch(a: &str) -> String {
    a.chars().map(|c| if c.is_control() || "\"%!^&|<>".contains(c) { '_' } else { c }).collect()
}

/// The memory we use, one line for each kind.
pub fn memory() -> Vec<String> {
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut m = PROCESS_MEMORY_COUNTERS { cb: size, ..Default::default() };
    // SAFETY: the size is that of the structure.
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, size) } == 0 {
        return Vec::new();
    }
    let line = |name: &str, n: usize| format!("{name}:\t{:>8} kB", n / 1024);
    vec![line("VmHWM", m.PeakWorkingSetSize), line("VmRSS", m.WorkingSetSize), line("VmData", m.PagefileUsage)]
}

static BITS: OnceLock<&'static AtomicU32> = OnceLock::new();

/// Ctrl+C, closing the window, and the end of the session.
unsafe extern "system" fn console(kind: u32) -> BOOL {
    let s = match kind {
        CTRL_C_EVENT => signal::INT,
        CTRL_BREAK_EVENT => signal::QUIT,
        _ => signal::TERM,
    };
    if let Some(b) = BITS.get() {
        b.fetch_or(1 << s, Ordering::AcqRel);
    }
    if s == signal::TERM {
        // Windows ends the process as soon as this returns. The transmitter
        // has to be switched off first, after which the program ends itself.
        std::thread::sleep(Duration::from_secs(20));
    }
    1
}

/// Collects events as bits like signals, on a thread of its own.
pub fn collect(bits: &'static AtomicU32) {
    let _ = BITS.set(bits);
    let me = std::process::id();
    // SAFETY: the names end with a zero; the handles stay open as long as the
    // thread uses them.
    unsafe {
        SetConsoleCtrlHandler(Some(console), 1);
        let events: Vec<(i32, Handle)> = SENT
            .into_iter()
            .filter_map(|s| {
                let h = CreateEventW(std::ptr::null(), 0, 0, event_name(me, s).as_ptr());
                // One that was there before belongs to somebody else.
                let new = GetLastError() != ERROR_ALREADY_EXISTS;
                Handle::new(h).filter(|_| new).map(|h| (s, h))
            })
            .collect();
        if events.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            let events = events;
            let handles: Vec<HANDLE> = events.iter().map(|e| e.1 .0).collect();
            loop {
                let n = WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE) - WAIT_OBJECT_0;
                match events.get(n as usize) {
                    Some((s, _)) => _ = bits.fetch_or(1 << s, Ordering::AcqRel),
                    None => return,
                }
            }
        });
    }
}

pub fn alive(pid: i32) -> bool {
    // SAFETY: opens a process only to ask whether it has ended.
    unsafe {
        match Handle::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid as u32)) {
            Some(h) => WaitForSingleObject(h.0, 0) != WAIT_OBJECT_0,
            None => GetLastError() == ERROR_ACCESS_DENIED,
        }
    }
}

/// Writes our PID. While the returned file is open nobody else can write it.
pub fn claim_pid(path: &Path) -> std::io::Result<std::fs::File> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(path)?;
    writeln!(f, "{}", std::process::id())?;
    Ok(f)
}

/// Whether the PID belongs to a running program of ours.
pub fn running(_path: &Path, pid: i32) -> bool {
    match event(pid, signal::TERM) {
        Ok(_) => true,
        Err(e) => e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32),
    }
}

/// Reports to the waiting parent through the standard output.
pub struct Started;
impl Write for Started {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let mut o = std::io::stdout().lock();
        o.write_all(b)?;
        o.write_all(b"\n")?;
        o.flush()?;
        // The parent goes away now; later output has nowhere to go.
        // SAFETY: only forgets a handle.
        unsafe { SetStdHandle(STD_OUTPUT_HANDLE, std::ptr::null_mut()) };
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Starts this program again without a window. The parent waits for it to
/// report that it has started.
pub fn daemonize() -> std::io::Result<Daemon> {
    if std::env::var_os(STARTED).is_some() {
        std::env::remove_var(STARTED);
        return Ok(Daemon::Child(Started));
    }
    // The child must not hold on to our output: who reads it waits for its end.
    for h in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: changes a flag of our own handles; invalid ones are refused.
        unsafe { SetHandleInformation(GetStdHandle(h), HANDLE_FLAG_INHERIT, 0) };
    }
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .args(std::env::args_os().skip(1))
        .env(STARTED, "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()?;
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(o) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = std::io::BufReader::new(o).read_line(&mut line);
            let _ = tx.send(line);
        });
    }
    let line = rx.recv_timeout(Duration::from_secs(6)).unwrap_or_default();
    let line = line.trim_end();
    if line.is_empty() {
        println!("ERROR: daemon did not start, see the log file");
        return Ok(Daemon::Parent(5));
    }
    println!("{line}");
    Ok(Daemon::Parent(if line.starts_with("ERROR") { 5 } else { 0 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scripts_get_harmless_text() {
        assert_eq!(for_batch("IU0ABC, Aldo (1)"), "IU0ABC, Aldo (1)");
        assert_eq!(for_batch("a\"&calc|%PATH%^\n"), "a__calc__PATH___");
        let d = std::env::temp_dir().join(format!("frn-bat {}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let bat = d.join("x.bat");
        std::fs::write(&bat, "@echo off\r\necho [%~1][%~2]> \"%~dp0out.txt\"\r\n").unwrap();
        let bat = bat.display().to_string().replace('\\', "/");
        let args = vec!["Aldo Rossi".into(), "x&echo bad> \"%~dp0bad.txt\"".into()];
        assert!(script_command(bat.as_ref(), args).status().unwrap().success());
        assert_eq!(std::fs::read_to_string(d.join("out.txt")).unwrap().trim(), "[Aldo Rossi][x_echo bad_ __~dp0bad.txt_]");
        assert!(!d.join("bad.txt").exists() && !memory().is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn events_reach_only_us() {
        static SEEN: AtomicU32 = AtomicU32::new(0);
        let me = std::process::id() as i32;
        let p = std::env::temp_dir().join(format!("pid-{me}"));
        assert!(!running(&p, me) && alive(me));
        assert!(send(me, signal::USR1).is_err());
        collect(&SEEN);
        assert!(running(&p, me));
        send(me, signal::USR1).unwrap();
        for _ in 0..100 {
            if SEEN.load(Ordering::Acquire) != 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(SEEN.load(Ordering::Acquire), 1 << signal::USR1);
        let f = claim_pid(&p).unwrap();
        assert!(claim_pid(&p).is_err());
        assert_eq!(super::super::read_pid(&p).unwrap(), me);
        std::fs::remove_file(&p).unwrap();
        drop(f);
        assert!(claim_pid(&p).is_ok());
        let _ = std::fs::remove_file(&p);
    }
}
