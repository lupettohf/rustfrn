//! Access lists instead of permission bits.
use std::{
    fs::{File, Metadata, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, LocalFree, ERROR_SHARING_VIOLATION, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            CreateWellKnownSid, EqualSid, GetAce, GetTokenInformation, TokenUser, WinBuiltinAdministratorsSid,
            WinCreatorOwnerRightsSid, WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION,
            OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{
            CreateFileW, GetDiskFreeSpaceExW, ReplaceFileW, CREATE_NEW, FILE_APPEND_DATA, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_WRITE_DATA, WRITE_DAC, WRITE_OWNER,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// A new file that only its owner, the system and administrators can open.
pub fn create_private(path: &Path) -> io::Result<File> {
    create_with(path, "D:P(A;;FA;;;OW)(A;;FA;;;SY)(A;;FA;;;BA)")
}

fn create_with(path: &Path, access: &str) -> io::Result<File> {
    let rule: Vec<u16> = access.encode_utf16().chain([0]).collect();
    let mut sd = null_mut();
    // SAFETY: the strings end with a zero; the descriptor is freed after its
    // only use, and the new handle belongs to the returned file.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(rule.as_ptr(), SDDL_REVISION_1, &mut sd, null_mut()) == 0 {
            return Err(io::Error::last_os_error());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let share = FILE_SHARE_READ | FILE_SHARE_DELETE;
        let h = CreateFileW(wide(path).as_ptr(), GENERIC_WRITE, share, &sa, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, null_mut());
        let e = io::Error::last_os_error();
        LocalFree(sd);
        if h == INVALID_HANDLE_VALUE { Err(e) } else { Ok(File::from_raw_handle(h)) }
    }
}

/// `replace` gives the new file the access list of the old one.
pub fn create_like(path: &Path, _old: Option<&Metadata>) -> io::Result<File> {
    create_private(path)
}

pub fn replace(new: &Path, target: &Path, exists: bool) -> io::Result<()> {
    let busy = |e: &io::Error| matches!(e.raw_os_error(), Some(5 | 32 | 33));
    let mut tries = 0;
    loop {
        let r = if exists {
            // SAFETY: both names end with a zero.
            match unsafe { ReplaceFileW(wide(target).as_ptr(), wide(new).as_ptr(), null(), 0, null(), null()) } {
                0 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            }
        } else {
            std::fs::rename(new, target)
        };
        match r {
            // Virus scanners like to open new files for a moment.
            Err(e) if busy(&e) && tries < 20 => tries += 1,
            r => return r,
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// `None` when the folder cannot be used, `Some(None)` when it is locked.
#[allow(clippy::option_option)]
pub fn try_lock(dir: &Path) -> Option<Option<File>> {
    let r = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(dir.join(".frn.lock"));
    match r {
        Ok(f) => Some(Some(f)),
        // 5: the last holder's file is just being deleted.
        Err(e) if matches!(e.raw_os_error(), Some(n) if n == ERROR_SHARING_VIOLATION as i32 || n == 5) => Some(None),
        Err(_) => None,
    }
}

/// Opens a file for reading that only we or an administrator can have written.
pub fn open_trusted(path: &Path) -> io::Result<File> {
    let f = OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let link = f.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    if link || !only_ours(f.as_raw_handle())? {
        return Err(io::Error::other("other users can change the file; delete it to get a new one"));
    }
    Ok(f)
}

/// Whether the owner and everybody who may write are us, the system or
/// administrators.
fn only_ours(file: HANDLE) -> io::Result<bool> {
    const WRITE: u32 = FILE_WRITE_DATA | FILE_APPEND_DATA | WRITE_DAC | WRITE_OWNER | GENERIC_WRITE | 0x1000_0000;
    let check = |ok: bool| if ok { Ok(()) } else { Err(io::Error::last_os_error()) };
    // SAFETY: every buffer is large enough and aligned for what is stored in
    // it, and the pointers into the descriptor are used before it is freed.
    unsafe {
        let mut token = null_mut();
        check(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0)?;
        let mut user = [0u64; 32];
        let mut n = 0;
        let r = check(GetTokenInformation(token, TokenUser, user.as_mut_ptr().cast(), size_of_val(&user) as u32, &mut n) != 0);
        CloseHandle(token);
        r?;
        let me = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let mut known = [[0u64; 9]; 3];
        for (b, kind) in known.iter_mut().zip([WinLocalSystemSid, WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid]) {
            let mut n = size_of_val(b) as u32;
            check(CreateWellKnownSid(kind, null_mut(), b.as_mut_ptr().cast(), &mut n) != 0)?;
        }
        let ours = |sid: PSID| EqualSid(sid, me) != 0 || known.iter().any(|k| EqualSid(sid, k.as_ptr().cast_mut().cast()) != 0);
        let (mut owner, mut acl, mut sd): (PSID, *mut ACL, _) = (null_mut(), null_mut(), null_mut());
        let what = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let e = GetSecurityInfo(file, SE_FILE_OBJECT, what, &mut owner, null_mut(), &mut acl, null_mut(), &mut sd);
        if e != 0 {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        // Without a list everybody may do everything.
        let mut ok = !owner.is_null() && ours(owner) && !acl.is_null();
        for i in 0..if ok { u32::from((*acl).AceCount) } else { 0 } {
            let mut ace = null_mut();
            if GetAce(acl, i, &mut ace) == 0 {
                ok = false;
                break;
            }
            let a = ace.cast::<ACCESS_ALLOWED_ACE>();
            const DENIED: u8 = 1;
            const INHERIT_ONLY: u8 = 8;
            match (*a).Header.AceType {
                _ if (*a).Header.AceFlags & INHERIT_ONLY != 0 => {}
                0 => ok &= (*a).Mask & WRITE == 0 || ours((&raw mut (*a).SidStart).cast()),
                DENIED => {}
                _ => ok = false,
            }
        }
        LocalFree(sd.cast());
        Ok(ok)
    }
}

/// The access list comes from the folder.
pub fn shared_with_group(o: &mut OpenOptions) -> &mut OpenOptions {
    o
}

/// Whether files can be made in a folder.
pub fn writable(dir: &Path) -> io::Result<()> {
    let p = dir.join(format!(".frn-{}.tmp", std::process::id()));
    OpenOptions::new().write(true).create(true).truncate(false).custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(p).map(drop)
}

/// Free bytes on the disk with this folder.
pub fn free_space(dir: &Path) -> Option<u64> {
    let mut n = 0;
    // SAFETY: the name ends with a zero, and one number is stored.
    (unsafe { GetDiskFreeSpaceExW(wide(dir).as_ptr(), &mut n, null_mut(), null_mut()) } != 0).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notices_files_of_others() {
        let d = std::env::temp_dir().join(format!("frn-acl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("pw");
        drop(create_private(&p).unwrap());
        assert!(open_trusted(&p).is_ok());
        // Everybody (WD) may read, or change it.
        for (n, (access, ok)) in [("D:P(A;;FA;;;OW)(A;;FR;;;WD)", true), ("D:P(A;;FA;;;OW)(A;;FRFW;;;WD)", false)].iter().enumerate() {
            let p = d.join(n.to_string());
            drop(create_with(&p, access).unwrap());
            assert_eq!(open_trusted(&p).is_ok(), *ok, "{access}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }
}
