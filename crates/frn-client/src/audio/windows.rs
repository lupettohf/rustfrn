//! The wave functions of Windows ("MME"). They convert sample rates by
//! themselves and work with every version.
use super::{Device, Fault, Kind, OpenError};
use std::{collections::VecDeque, io::Error, ptr::null};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Media::{
        Audio::{
            waveInAddBuffer, waveInClose, waveInGetDevCapsW, waveInGetErrorTextW, waveInGetNumDevs, waveInOpen,
            waveInPrepareHeader, waveInReset, waveInStart, waveInUnprepareHeader, waveOutClose, waveOutGetDevCapsW,
            waveOutGetErrorTextW, waveOutGetNumDevs, waveOutOpen, waveOutPause, waveOutPrepareHeader, waveOutReset,
            waveOutRestart, waveOutUnprepareHeader, waveOutWrite, CALLBACK_EVENT, HWAVEIN, HWAVEOUT, WAVEFORMATEX, WAVEHDR,
            WAVEINCAPSW, WAVEOUTCAPSW, WAVE_FORMAT_DIRECT, WAVE_FORMAT_PCM, WAVE_FORMAT_QUERY, WAVE_MAPPER, WHDR_DONE,
        },
        MMSYSERR_BADDEVICEID, MMSYSERR_NODRIVER, MMSYSERR_NOERROR,
    },
    System::Threading::{CreateEventW, WaitForSingleObject},
};

/// Longest name that these functions return.
const NAME: usize = 31;
/// The one that is set as the default in Windows.
const DEFAULT: &str = "MME:default";

pub fn devices(capture: bool) -> Vec<Device> {
    let mut out = vec![Device { name: DEFAULT.into(), id: WAVE_MAPPER.to_string(), kind: Kind::System }];
    // SAFETY: the structures are plain data of the size that is passed.
    unsafe {
        let n = if capture { waveInGetNumDevs() } else { waveOutGetNumDevs() };
        for i in 0..n {
            let name: [u16; NAME + 1] = if capture {
                let mut c: WAVEINCAPSW = std::mem::zeroed();
                if waveInGetDevCapsW(i as usize, &mut c, size_of::<WAVEINCAPSW>() as u32) != MMSYSERR_NOERROR {
                    continue;
                }
                c.szPname
            } else {
                let mut c: WAVEOUTCAPSW = std::mem::zeroed();
                if waveOutGetDevCapsW(i as usize, &mut c, size_of::<WAVEOUTCAPSW>() as u32) != MMSYSERR_NOERROR {
                    continue;
                }
                c.szPname
            };
            let len = name.iter().position(|c| *c == 0).unwrap_or(NAME);
            let name = String::from_utf16_lossy(&name[..len]);
            let kind = if name.contains("USB") { Kind::Usb } else { Kind::Card };
            out.push(Device { name: format!("MME:{name}"), id: i.to_string(), kind });
        }
    }
    out
}

/// Number of a configured device.
fn find(name: &str, capture: bool) -> Option<u32> {
    pick(name, &super::devices(capture))
}

fn pick(name: &str, list: &[Device]) -> Option<u32> {
    let plain = super::unescape(name);
    let bare = |n: &str| {
        let apis = ["MME", "DirectSound", "Windows DirectSound", "WASAPI", "Windows WASAPI", "WDM-KS", "Windows WDM-KS"];
        let known = n.split_once(':').filter(|(a, _)| apis.iter().any(|k| k.eq_ignore_ascii_case(a)));
        known.map_or(n, |(_, rest)| rest).trim().to_lowercase()
    };
    let want = bare(&plain);
    // Other sound systems of Windows give the whole name.
    let begins = |d: &Device| {
        let n = bare(&d.name);
        n.encode_utf16().count() >= NAME - 1 && want.starts_with(&n)
    };
    let found = list
        .iter()
        .find(|d| d.name == name)
        .or_else(|| list.iter().find(|d| bare(&d.name) == want))
        .or_else(|| list.iter().find(|d| begins(d)));
    found.and_then(|d| d.id.parse().ok())
}

fn format(channels: u32, rate: u32) -> WAVEFORMATEX {
    let frame = channels as u16 * 2;
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: channels as u16,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * u32::from(frame),
        nBlockAlign: frame,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

fn text(code: u32, capture: bool) -> String {
    let mut b = [0u16; 256];
    // SAFETY: the length is that of the buffer.
    unsafe {
        let get = if capture { waveInGetErrorTextW } else { waveOutGetErrorTextW };
        get(code, b.as_mut_ptr(), b.len() as u32);
    }
    let len = b.iter().position(|c| *c == 0).unwrap_or(0);
    if len == 0 { format!("sound error {code}") } else { String::from_utf16_lossy(&b[..len]) }
}

/// A part of the sound that goes to the driver and comes back. The driver
/// writes to it at any time, so there are only raw pointers to it.
#[derive(Clone, Copy)]
struct Part {
    header: *mut WAVEHDR,
    data: *mut i16,
}

enum Wave {
    In(HWAVEIN),
    Out(HWAVEOUT),
}

pub struct Card {
    wave: Wave,
    event: HANDLE,
    channels: usize,
    /// Samples in one part.
    size: usize,
    /// All parts; freed when the card is closed.
    parts: Vec<Part>,
    /// With the driver, the oldest first.
    queue: VecDeque<Part>,
    /// Free ones for playing.
    free: Vec<Part>,
    /// Read so far from the oldest recorded part.
    at: usize,
    /// Playing has been started.
    going: bool,
}

const HEADER: u32 = size_of::<WAVEHDR>() as u32;

impl Card {
    /// `ms` is the length of the buffer.
    pub fn open(device: &str, capture: bool, channels: u32, rate: u32, ms: u32) -> Result<Self, OpenError> {
        let id = find(device, capture).ok_or(OpenError::NotFound)?;
        let f = format(channels, rate);
        let failed = |r: u32| match r {
            MMSYSERR_NOERROR => Ok(()),
            MMSYSERR_BADDEVICEID | MMSYSERR_NODRIVER => Err(OpenError::NotFound),
            r => Err(OpenError::Failed(text(r, capture))),
        };
        // SAFETY: the format and the handle outlive the calls that use them;
        // from here on `Drop` cleans up.
        unsafe {
            let event = CreateEventW(null(), 0, 0, null());
            if event.is_null() {
                return Err(OpenError::Failed(Error::last_os_error().to_string()));
            }
            let (mut i, mut o): (HWAVEIN, HWAVEOUT) = (std::mem::zeroed(), std::mem::zeroed());
            let r = if capture {
                waveInOpen(&mut i, id, &f, event as usize, 0, CALLBACK_EVENT)
            } else {
                waveOutOpen(&mut o, id, &f, event as usize, 0, CALLBACK_EVENT)
            };
            if let Err(e) = failed(r) {
                CloseHandle(event);
                return Err(e);
            }
            let size = (rate as usize / 50).max(1) * channels as usize;
            let mut c = Self {
                wave: if capture { Wave::In(i) } else { Wave::Out(o) },
                event,
                channels: channels as usize,
                size,
                parts: Vec::new(),
                queue: VecDeque::new(),
                free: Vec::new(),
                at: 0,
                going: false,
            };
            for _ in 0..(ms / 20).max(3) {
                let data = Box::into_raw(vec![0i16; size].into_boxed_slice()).cast::<i16>();
                let h = WAVEHDR { lpData: data.cast(), dwBufferLength: size as u32 * 2, ..std::mem::zeroed() };
                let p = Part { header: Box::into_raw(Box::new(h)), data };
                c.parts.push(p);
                match c.wave {
                    Wave::In(w) => {
                        failed(waveInPrepareHeader(w, p.header, HEADER))?;
                        failed(waveInAddBuffer(w, p.header, HEADER))?;
                        c.queue.push_back(p);
                    }
                    Wave::Out(w) => {
                        failed(waveOutPrepareHeader(w, p.header, HEADER))?;
                        c.free.push(p);
                    }
                }
            }
            match c.wave {
                Wave::In(w) => failed(waveInStart(w))?,
                Wave::Out(w) => failed(waveOutPause(w))?,
            }
            Ok(c)
        }
    }

    fn done(p: Part) -> bool {
        // SAFETY: the header lives as long as the card; the driver may change
        // the flags at any time.
        unsafe { (&raw const (*p.header).dwFlags).read_volatile() & WHDR_DONE != 0 }
    }

    fn pause(&self, ms: u32) {
        // SAFETY: the event is open.
        unsafe { WaitForSingleObject(self.event, ms) };
    }

    /// Samples read, or 0 when none came within a short time.
    pub fn read(&mut self, to: &mut [i16]) -> Result<usize, Fault> {
        let Wave::In(w) = self.wave else { return Ok(0) };
        let Some(&p) = self.queue.front() else { return Err(Fault { text: None, lost: true }) };
        if !Self::done(p) {
            self.pause(100);
            if !Self::done(p) {
                return Ok(0);
            }
        }
        // SAFETY: the driver has finished with this part, whose data is
        // `size` samples long.
        unsafe {
            let have = ((*p.header).dwBytesRecorded as usize / 2).min(self.size);
            let n = have.saturating_sub(self.at).min(to.len());
            std::ptr::copy_nonoverlapping(p.data.add(self.at), to.as_mut_ptr(), n);
            self.at += n;
            if self.at < have {
                return Ok(n);
            }
            // With nothing left to fill the driver has lost sound.
            let full = self.queue.iter().all(|p| Self::done(*p));
            self.at = 0;
            self.queue.pop_front();
            let r = waveInAddBuffer(w, p.header, HEADER);
            if r != MMSYSERR_NOERROR {
                return Err(Fault { text: Some(text(r, true)), lost: true });
            }
            self.queue.push_back(p);
            if full {
                self.recycle(w)?;
                return Err(Fault { text: Some("WARNING: Audio overflow".into()), lost: false });
            }
            Ok(n)
        }
    }

    /// Gives all recorded parts back unread.
    fn recycle(&mut self, w: HWAVEIN) -> Result<(), Fault> {
        while self.queue.front().is_some_and(|p| Self::done(*p)) {
            let Some(p) = self.queue.pop_front() else { break };
            // SAFETY: the driver has finished with this part.
            let r = unsafe { waveInAddBuffer(w, p.header, HEADER) };
            if r != MMSYSERR_NOERROR {
                return Err(Fault { text: Some(text(r, true)), lost: true });
            }
            self.queue.push_back(p);
        }
        Ok(())
    }

    /// Takes back what has been played.
    fn collect(&mut self) {
        while self.queue.front().is_some_and(|p| Self::done(*p)) {
            self.free.extend(self.queue.pop_front());
        }
    }

    /// Samples taken, or 0 when there was no room within a short time.
    pub fn write(&mut self, from: &[i16]) -> Result<usize, String> {
        let Wave::Out(w) = self.wave else { return Ok(0) };
        self.collect();
        if self.free.is_empty() {
            self.pause(50);
            self.collect();
        }
        // SAFETY: a free part belongs to us and holds `size` samples.
        unsafe {
            // After a gap the buffer is filled again before it goes on.
            if self.going && self.queue.is_empty() {
                waveOutPause(w);
                self.going = false;
            }
            let Some(p) = self.free.pop() else { return Ok(0) };
            let n = from.len().min(self.size);
            std::ptr::copy_nonoverlapping(from.as_ptr(), p.data, n);
            (*p.header).dwBufferLength = n as u32 * 2;
            let r = waveOutWrite(w, p.header, HEADER);
            if r != MMSYSERR_NOERROR {
                self.free.push(p);
                return Err(text(r, false));
            }
            self.queue.push_back(p);
            if self.queue.len() * 4 >= self.parts.len() * 3 {
                self.begin();
            }
            Ok(n)
        }
    }

    pub fn reset(&mut self) {
        self.stop();
    }

    /// Plays even if the buffer is not full enough yet.
    pub fn begin(&mut self) {
        if let (Wave::Out(w), false) = (&self.wave, self.going) {
            // SAFETY: the device is open.
            unsafe { waveOutRestart(*w) };
            self.going = true;
        }
    }

    /// Frames still to be heard.
    pub fn left(&self) -> i64 {
        // SAFETY: only the driver's flags change while it has a part.
        let samples = |p: &Part| unsafe { (&raw const (*p.header).dwBufferLength).read() as usize / 2 };
        let n: usize = self.queue.iter().filter(|p| !Self::done(**p)).map(samples).sum();
        (n / self.channels) as i64
    }

    pub fn stop(&mut self) {
        if let Wave::Out(w) = self.wave {
            // SAFETY: the device is open. All parts come back.
            unsafe {
                waveOutReset(w);
                waveOutPause(w);
            }
            self.going = false;
            self.collect();
        }
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        // SAFETY: after the reset the driver has given everything back. If it
        // does not let go of a part, its memory is not freed.
        unsafe {
            match self.wave {
                Wave::In(w) => _ = waveInReset(w),
                Wave::Out(w) => _ = waveOutReset(w),
            }
            for p in &self.parts {
                let r = match self.wave {
                    Wave::In(w) => waveInUnprepareHeader(w, p.header, HEADER),
                    Wave::Out(w) => waveOutUnprepareHeader(w, p.header, HEADER),
                };
                if r == MMSYSERR_NOERROR || r == MMSYSERR_NODRIVER {
                    drop(Box::from_raw(p.header));
                    drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(p.data, self.size)));
                }
            }
            match self.wave {
                Wave::In(w) => _ = waveInClose(w),
                Wave::Out(w) => _ = waveOutClose(w),
            }
            CloseHandle(self.event);
        }
    }
}

/// Those of the sample rates that the device takes without the conversion of
/// these functions.
pub fn accepts(name: &str, capture: bool, rates: &[u32]) -> Option<Vec<u32>> {
    let id = find(name, capture)?;
    let direct = if id == WAVE_MAPPER { 0 } else { WAVE_FORMAT_DIRECT };
    let ok = |rate: &u32| {
        let f = format(1, *rate);
        // SAFETY: only asks; the format outlives the call.
        let r = unsafe {
            if capture {
                waveInOpen(std::ptr::null_mut(), id, &f, 0, 0, WAVE_FORMAT_QUERY | direct)
            } else {
                waveOutOpen(std::ptr::null_mut(), id, &f, 0, 0, WAVE_FORMAT_QUERY | direct)
            }
        };
        r == MMSYSERR_NOERROR
    };
    Some(rates.iter().copied().filter(ok).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        let d = |n: &str, i: u32| Device { name: n.into(), id: i.to_string(), kind: Kind::Card };
        let list = [d(DEFAULT, WAVE_MAPPER), d("MME:Microphone (USB PnP Sound Devic", 0), d("MME:Line In", 1)];
        assert_eq!(pick("MME:Line In", &list), Some(1));
        assert_eq!(pick("line in", &list), Some(1));
        assert_eq!(pick("Windows WASAPI:Microphone (USB PnP Sound Device)", &list), Some(0));
        assert_eq!(pick("MME:default", &list), Some(WAVE_MAPPER));
        assert_eq!(pick("MME:Line", &list), None);
    }
}
