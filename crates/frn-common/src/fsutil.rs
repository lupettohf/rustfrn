//! File helpers.
use std::io::{self, Write};
use std::os::unix::fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

/// Replaces `path` atomically, keeping its permission bits. New files are
/// created readable by the owner only, as they may contain passwords.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    // Follow symlinks so that a linked config stays linked.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid file name"))?;
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(".{}.tmp", std::process::id()));
    let tmp = target.with_file_name(tmp_name);
    let old = std::fs::metadata(&target).ok();
    let mode = old.as_ref().map_or(0o600, |m| m.permissions().mode() & 0o777);
    let _ = std::fs::remove_file(&tmp);
    let write = || {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
        // An administrator must not take the file away from the service.
        // Others cannot give files away, and need not.
        if let Some(o) = &old {
            let _ = fchown(&f, Some(o.uid()), Some(o.gid()));
        }
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, &target)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Keeps other processes from changing files in the same folder while this is
/// held. Somebody who does not let go within `patience` is ignored.
pub fn lock_folder(file: &Path, patience: Duration) -> Option<std::fs::File> {
    let target = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let f = std::fs::File::open(dir).ok()?;
    let end = Instant::now() + patience;
    loop {
        // SAFETY: the descriptor belongs to an open file.
        if unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&f), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Some(f);
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replaces_and_keeps_mode() {
        let dir = std::env::temp_dir().join(format!("frn-fsutil-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.cfg");
        write_atomic(&f, b"one").unwrap();
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&f, b"two").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
