//! PID files, signals and going to the background.
use std::path::Path;

#[cfg_attr(windows, path = "process/windows.rs")]
#[cfg_attr(not(windows), path = "process/unix.rs")]
mod system;
pub use system::{alive, claim_pid, collect, daemonize, memory, running, script_command, send, signal, Started};

pub fn read_pid(path: &Path) -> Result<i32, String> {
    let t = std::fs::read_to_string(path).map_err(|e| {
        let e = e.to_string();
        format!("read PID-file [{}]: {}", path.display(), e.split(" (os error").next().unwrap_or(""))
    })?;
    t.trim()
        .parse::<i32>()
        .ok()
        .filter(|p| *p > 1)
        .ok_or_else(|| format!("read PID-file [{}]: invalid content", path.display()))
}

pub enum Daemon {
    Parent(i32),
    /// Takes the line that the parent shows to the user.
    Child(Started),
}
