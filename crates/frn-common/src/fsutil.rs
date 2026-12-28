//! File helpers.
use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant};

#[cfg_attr(windows, path = "fsutil/windows.rs")]
#[cfg_attr(not(windows), path = "fsutil/unix.rs")]
mod system;
pub use system::{create_private, free_space, open_trusted, shared_with_group, writable};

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
    let _ = std::fs::remove_file(&tmp);
    let write = || {
        let mut f = system::create_like(&tmp, old.as_ref())?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        system::replace(&tmp, &target, old.is_some())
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
    let end = Instant::now() + patience;
    loop {
        if let Some(f) = system::try_lock(dir)? {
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
    fn replaces_and_locks() {
        let dir = std::env::temp_dir().join(format!("frn-fsutil2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.cfg");
        write_atomic(&f, b"one").unwrap();
        write_atomic(&f, b"two").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        assert!(open_trusted(&f).is_ok());
        assert!(create_private(&f).is_err());
        assert!(writable(&dir).is_ok() && writable(&dir.join("no")).is_err());
        assert!(free_space(&dir).unwrap() > 0);
        let l = lock_folder(&f, Duration::ZERO).unwrap();
        assert!(lock_folder(&f, Duration::from_millis(20)).is_none());
        drop(l);
        assert!(lock_folder(&f, Duration::ZERO).is_some());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn replaces_and_keeps_mode() {
        use std::os::unix::fs::PermissionsExt;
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
