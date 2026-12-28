//! Serial ports (`COM3`) and the HID part of CM108 sound chips.
use super::{Found, Line};
use std::{
    collections::HashMap,
    io::{Error, Result},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Arc, Mutex, Weak},
};
use windows_sys::Win32::{
    Devices::{
        Communication::{
            EscapeCommFunction, GetCommModemStatus, GetCommState, SetCommState, CLRDTR, CLRRTS, DCB, MS_CTS_ON, MS_DSR_ON,
            MS_RING_ON, MS_RLSD_ON, NOPARITY, ONESTOPBIT, SETDTR, SETRTS,
        },
        DeviceAndDriverInstallation::{
            SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
            DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
        },
        HumanInterfaceDevice::{
            HidD_FreePreparsedData, HidD_GetHidGuid, HidD_GetPreparsedData, HidD_SetOutputReport, HidP_GetCaps, HIDP_CAPS,
            HIDP_STATUS_SUCCESS,
        },
    },
    Foundation::{
        CloseHandle, GetLastError, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE,
        INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{CreateFileW, QueryDosDeviceW, ReadFile, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
    System::{
        Threading::CreateEventW,
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
    },
};

/// The name of a device: `COM` with a number, or for CM108 the number of the
/// chip or a part of its path. Never anything else that could be opened.
pub fn device(cm108: bool, name: &str, _base: &Path) -> Option<PathBuf> {
    if cm108 {
        return Some(name.to_ascii_lowercase().into());
    }
    let n = name.trim_start_matches(['\\', '.']).to_ascii_uppercase();
    let number = n.strip_prefix("COM")?;
    let ok = (1..=3).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit());
    ok.then(|| n.into())
}

pub struct Handle(HANDLE);
// SAFETY: a handle may be used from every thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and open.
        unsafe { CloseHandle(self.0) };
    }
}

fn check(r: i32) -> Result<()> {
    if r == 0 { Err(Error::last_os_error()) } else { Ok(()) }
}

fn open(path: &Path, access: u32, share: u32, flags: u32) -> Result<Handle> {
    let p: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the name ends with a zero.
    let h = unsafe { CreateFileW(p.as_ptr(), access, share, null(), OPEN_EXISTING, flags, null_mut()) };
    if h == INVALID_HANDLE_VALUE { Err(Error::last_os_error()) } else { Ok(Handle(h)) }
}

/// Windows opens a serial port only once, but PTT and COS often use the same.
fn shared_serial(dev: &Path) -> Result<Arc<Handle>> {
    static OPEN: Mutex<Option<HashMap<PathBuf, Weak<Handle>>>> = Mutex::new(None);
    let mut g = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let all = g.get_or_insert_with(HashMap::new);
    if let Some(h) = all.get(dev).and_then(Weak::upgrade) {
        // An unplugged port has to be opened again.
        let mut v = 0;
        // SAFETY: stores one number.
        if unsafe { GetCommModemStatus(h.0, &mut v) } != 0 {
            return Ok(h);
        }
    }
    let h = open(&Path::new(r"\\.\").join(dev), GENERIC_READ | GENERIC_WRITE, 0, 0)?;
    // SAFETY: DCB is plain data and filled in by GetCommState before use.
    unsafe {
        let mut d: DCB = std::mem::zeroed();
        d.DCBlength = size_of::<DCB>() as u32;
        check(GetCommState(h.0, &mut d))?;
        // Binary mode; no flow control, so that DTR and RTS are ours and low.
        d._bitfield = 1;
        (d.BaudRate, d.ByteSize, d.Parity, d.StopBits) = (9600, 8, NOPARITY, ONESTOPBIT);
        check(SetCommState(h.0, &d))?;
    }
    let h = Arc::new(h);
    all.insert(dev.into(), Arc::downgrade(&h));
    Ok(h)
}

/// Whether reports of this device look like those of a CM108: four bytes and
/// their number each way. Keyboards and others must not get ours.
fn is_cm108(h: &Handle) -> bool {
    // SAFETY: the description is freed after its only use, and the numbers
    // are stored into a structure of the right type.
    unsafe {
        let mut p = 0;
        if !HidD_GetPreparsedData(h.0, &mut p) {
            return false;
        }
        let mut c: HIDP_CAPS = std::mem::zeroed();
        let ok = HidP_GetCaps(p, &mut c) == HIDP_STATUS_SUCCESS;
        HidD_FreePreparsedData(p);
        ok && c.InputReportByteLength == 5 && c.OutputReportByteLength == 5
    }
}

/// Paths of all CM108 chips in a fixed order.
fn chips() -> Vec<String> {
    let mut out = Vec::new();
    // SAFETY: sizes are those of the structures, the buffer is aligned for the
    // one it holds and as long as asked for, and the list is freed at the end.
    unsafe {
        let mut hid = std::mem::zeroed();
        HidD_GetHidGuid(&mut hid);
        let set = SetupDiGetClassDevsW(&hid, null(), null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if set == INVALID_HANDLE_VALUE as isize {
            return out;
        }
        for i in 0.. {
            let mut d: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
            d.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(set, null(), &hid, i, &mut d) == 0 {
                break;
            }
            let mut n = 0;
            SetupDiGetDeviceInterfaceDetailW(set, &d, null_mut(), 0, &mut n, null_mut());
            let mut b = vec![0u64; n as usize / 8 + 2];
            let detail = b.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set, &d, detail, n, null_mut(), null_mut()) == 0 {
                continue;
            }
            let from = (&raw const (*detail).DevicePath).cast::<u16>();
            let text: Vec<u16> = (0..n as usize / 2).map(|k| from.add(k).read()).take_while(|c| *c != 0).collect();
            out.push(String::from_utf16_lossy(&text).to_ascii_lowercase());
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    out.retain(|p| open(p.as_ref(), 0, share, 0).is_ok_and(|h| is_cm108(&h)));
    out.sort_unstable();
    out
}

/// Devices for the configuration, as far as they can be found.
pub fn list() -> Vec<Found> {
    let mut b = vec![0u16; 65_536];
    // SAFETY: the length is that of the buffer.
    let n = unsafe { QueryDosDeviceW(null(), b.as_mut_ptr(), b.len() as u32) } as usize;
    let mut ports: Vec<String> = b[..n]
        .split(|c| *c == 0)
        .map(String::from_utf16_lossy)
        .filter(|s| s.starts_with("COM") && device(false, s, "".as_ref()).is_some())
        .collect();
    ports.sort_by_key(|p| (p.len(), p.clone()));
    let found = |name: String, label: String| Found { names: vec![name], label, allowed: true };
    let mut out: Vec<Found> = ports.into_iter().map(|p| found(format!("COM:{p}"), String::new())).collect();
    for (i, p) in chips().iter().enumerate() {
        // \\?\hid#vid_0d8c&pid_000c&mi_03#7&1a2b3c4d&0&0000#{...}
        let name = p.split('#').nth(1).unwrap_or(p).to_ascii_uppercase();
        out.push(found(format!("CM108:{}", i + 1), name));
    }
    out
}

pub enum Port {
    Serial(Arc<Handle>),
    Cm108(Chip),
}

impl Port {
    pub fn serial(dev: &Path) -> Result<Self> {
        shared_serial(dev).map(Self::Serial)
    }

    pub fn cm108(dev: &Path) -> Result<Self> {
        let want = dev.to_string_lossy();
        let all = chips();
        let path = match want.parse::<usize>() {
            Ok(n) => n.checked_sub(1).and_then(|n| all.get(n)),
            Err(_) => all.iter().find(|p| p.contains(&*want)),
        };
        let path = path.ok_or_else(|| Error::other("no such USB sound device (CM108)"))?;
        let h = open(path.as_ref(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, FILE_FLAG_OVERLAPPED)?;
        Chip::new(h).map(Self::Cm108)
    }

    fn handle(&self) -> HANDLE {
        match self {
            Self::Serial(h) => h.0,
            Self::Cm108(c) => c.file.0,
        }
    }

    pub fn set(&self, l: Line, on: bool) -> Result<()> {
        let f = match (l, on) {
            (Line::Dtr, true) => SETDTR,
            (Line::Dtr, false) => CLRDTR,
            (Line::Rts, true) => SETRTS,
            (Line::Rts, false) => CLRRTS,
            _ => return Err(Error::other("Windows cannot use this wire")),
        };
        // SAFETY: the port is open.
        check(unsafe { EscapeCommFunction(self.handle(), f) })
    }

    pub fn get(&self, l: Line) -> Result<bool> {
        let bit = match l {
            Line::Cts => MS_CTS_ON,
            Line::Dsr => MS_DSR_ON,
            Line::Ring => MS_RING_ON,
            Line::Dcd => MS_RLSD_ON,
            _ => return Err(Error::other("Windows cannot use this wire")),
        };
        let mut v = 0;
        // SAFETY: stores one number.
        check(unsafe { GetCommModemStatus(self.handle(), &mut v) })?;
        Ok(v & bit != 0)
    }

    pub fn report(&mut self, report: &[u8; 5]) -> Result<()> {
        // SAFETY: the length is that of the report.
        let ok = unsafe { HidD_SetOutputReport(self.handle(), report.as_ptr().cast(), report.len() as u32) };
        check(i32::from(ok))
    }

    /// The keys in the last of the reports that have come since the last call.
    pub fn keys(&mut self) -> Result<Option<u8>> {
        match self {
            Self::Serial(_) => Ok(None),
            Self::Cm108(c) => c.keys(),
        }
    }
}

/// What the system writes to while we do other things.
struct Pending {
    state: OVERLAPPED,
    report: [u8; 5],
}

/// An open chip with one read always under way.
pub struct Chip {
    /// Owned; only touched by the system while a read is under way.
    pending: *mut Pending,
    reading: bool,
    _event: Handle,
    file: Handle,
}
// SAFETY: the memory belongs to this value alone, wherever it is.
unsafe impl Send for Chip {}

impl Chip {
    fn new(file: Handle) -> Result<Self> {
        // SAFETY: creates an event without a name.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(Error::last_os_error());
        }
        let state = OVERLAPPED { hEvent: event, ..OVERLAPPED::default() };
        let pending = Box::into_raw(Box::new(Pending { state, report: [0; 5] }));
        let mut c = Self { pending, reading: false, _event: Handle(event), file };
        c.start()?;
        Ok(c)
    }

    fn start(&mut self) -> Result<()> {
        // SAFETY: no read is under way, and the memory stays where it is until
        // `drop` has ended the read.
        unsafe {
            let p = self.pending;
            let to = (&raw mut (*p).report).cast::<u8>();
            if ReadFile(self.file.0, to, 5, null_mut(), &raw mut (*p).state) == 0 && GetLastError() != ERROR_IO_PENDING {
                return Err(Error::last_os_error());
            }
        }
        self.reading = true;
        Ok(())
    }

    fn keys(&mut self) -> Result<Option<u8>> {
        let mut last = None;
        // More than this cannot wait; a device may not keep us here.
        for _ in 0..600 {
            if !self.reading {
                self.start()?;
            }
            let mut n = 0;
            // SAFETY: asks about the read that is under way.
            if unsafe { GetOverlappedResult(self.file.0, &raw const (*self.pending).state, &mut n, 0) } == 0 {
                let e = Error::last_os_error();
                if e.raw_os_error() == Some(ERROR_IO_INCOMPLETE as i32) {
                    break;
                }
                self.reading = false;
                return Err(e);
            }
            self.reading = false;
            if n > 1 {
                // SAFETY: the read has ended. The first byte is the number of
                // the report.
                last = Some(unsafe { (*self.pending).report[1] });
            }
        }
        Ok(last)
    }
}

impl Drop for Chip {
    fn drop(&mut self) {
        // SAFETY: the memory is freed only after the read has ended.
        unsafe {
            if self.reading {
                let mut n = 0;
                CancelIoEx(self.file.0, &raw const (*self.pending).state);
                GetOverlappedResult(self.file.0, &raw const (*self.pending).state, &mut n, 1);
            }
            drop(Box::from_raw(self.pending));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_ports() {
        for (n, want) in [("COM3", Some("COM3")), (r"\\.\com12", Some("COM12")), ("COM", None), (r"C:\x", None), (r"COM1\..\x", None)] {
            assert_eq!(device(false, n, "".as_ref()), want.map(PathBuf::from), "{n}");
        }
        // Nothing here has such devices, but looking for them must work.
        list();
        assert!(Port::cm108("99".as_ref()).is_err());
        assert!(Port::serial("COM250".as_ref()).is_err());
    }
}
