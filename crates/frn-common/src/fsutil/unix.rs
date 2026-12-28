//! Permission bits and advisory locks.
use std::{
    fs::{File, Metadata, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::Path,
};

/// A new file with the owner and the permissions of `old`, or for us alone.
pub fn create_like(path: &Path, old: Option<&Metadata>) -> io::Result<File> {
    let mode = old.map_or(0o600, |m| m.permissions().mode() & 0o777);
    let f = OpenOptions::new().write(true).create_new(true).mode(mode).open(path)?;
    // An administrator must not take the file away from the service.
    // Others cannot give files away, and need not.
    if let Some(o) = old {
        let _ = fchown(&f, Some(o.uid()), Some(o.gid()));
    }
    Ok(f)
}

pub fn replace(new: &Path, target: &Path, _exists: bool) -> io::Result<()> {
    std::fs::rename(new, target)
}

/// `None` when the folder cannot be opened, `Some(None)` when it is locked.
#[allow(clippy::option_option)]
pub fn try_lock(dir: &Path) -> Option<Option<File>> {
    let f = File::open(dir).ok()?;
    // SAFETY: the descriptor belongs to an open file.
    let free = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    Some(free.then_some(f))
}

/// A new file that nobody else can read.
pub fn create_private(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)
}

/// Opens a file for reading that only we or the administrator can have
/// written.
pub fn open_trusted(path: &Path) -> io::Result<File> {
    let f = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)?;
    let m = f.metadata()?;
    // SAFETY: geteuid has no preconditions.
    if m.mode() & 0o022 != 0 || m.uid() != 0 && m.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other("other users can change the file; delete it to get a new one"));
    }
    Ok(f)
}

/// New files are readable by the owner and the group.
pub fn shared_with_group(o: &mut OpenOptions) -> &mut OpenOptions {
    o.mode(0o640)
}

/// Whether files can be made in a folder.
pub fn writable(dir: &Path) -> io::Result<()> {
    let p = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
    // SAFETY: access only reads the path.
    if unsafe { libc::access(p.as_ptr(), libc::W_OK) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Free bytes on the disk with this folder.
// The types of the two numbers differ between machines.
#[allow(clippy::unnecessary_cast)]
pub fn free_space(dir: &Path) -> Option<u64> {
    let p = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs is plain data and filled in by the call, which gets a
    // valid string.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(p.as_ptr(), &mut s) == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
    }
}
