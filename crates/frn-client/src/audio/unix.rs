//! ALSA.
use super::{Device, Fault, Kind, OpenError};
use alsa::{
    device_name::HintIter,
    pcm::{Access, Format, Frames, HwParams, State, PCM},
    Direction, ValueOr,
};

/// Keeps the library from printing to the terminal; errors are returned to us
/// as well. Applies to the calling thread.
fn quiet() {
    unsafe extern "C" fn ignore(
        _: *const libc::c_char,
        _: libc::c_int,
        _: *const libc::c_char,
        _: libc::c_int,
        _: *const libc::c_char,
        _: *mut alsa_sys::__va_list_tag,
    ) {
    }
    // SAFETY: the handler has the required signature and touches nothing.
    unsafe { alsa_sys::snd_lib_error_set_local(Some(ignore)) };
}

pub fn devices(capture: bool) -> Vec<Device> {
    quiet();
    let dir = if capture { Direction::Capture } else { Direction::Playback };
    let mut out: Vec<Device> = Vec::new();
    for card in alsa::card::Iter::new().flatten() {
        let Ok(ctl) = alsa::Ctl::from_card(&card, true) else { continue };
        let info = ctl.card_info().ok();
        let name = info.as_ref().and_then(|i| i.get_name().map(str::to_owned).ok()).unwrap_or_default();
        let usb = info.as_ref().is_some_and(|i| i.get_driver().is_ok_and(|d| d.starts_with("USB")));
        let kind = if usb { Kind::Usb } else { Kind::Card };
        for dev in alsa::ctl::DeviceIter::new(&ctl) {
            let Ok(info) = ctl.pcm_info(dev as u32, 0, dir) else { continue };
            let dname = info.get_name().unwrap_or("").to_owned();
            let (c, d) = (card.get_index(), dev);
            out.push(Device { name: format!("ALSA:{name}: {dname} (hw:{c},{d})"), id: format!("plughw:{c},{d}"), kind });
        }
    }
    if let Ok(hints) = HintIter::new_str(None, "pcm") {
        for h in hints {
            let Some(n) = h.name else { continue };
            if !n.contains(':') && n != "null" && h.direction.is_none_or(|d| d == dir) {
                const HELPERS: [&str; 7] = ["lavrate", "samplerate", "speexrate", "speex", "upmix", "vdownmix", "oss"];
                let kind = if HELPERS.contains(&n.as_str()) { Kind::Helper } else { Kind::System };
                out.push(Device { name: format!("ALSA:{n}"), id: n, kind });
            }
        }
    }
    out
}

/// ALSA name of a configured device.
fn find(name: &str, capture: bool) -> Option<String> {
    let plain = super::unescape(name);
    let list = super::devices(capture);
    let base = |n: &str| n.split(" (hw:").next().unwrap_or(n).to_lowercase();
    if let Some(d) = list
        .iter()
        .find(|d| d.name == name)
        .or_else(|| list.iter().find(|d| d.name == plain))
        // The card number may have changed since the file was written.
        .or_else(|| list.iter().find(|d| plain.contains(" (hw:") && base(&d.name) == base(&plain)))
    {
        return Some(d.id.clone());
    }
    let raw = match plain.split_once(':') {
        Some((api, rest)) if api.eq_ignore_ascii_case("ALSA") => rest.to_owned(),
        _ => plain,
    };
    (!raw.is_empty()).then_some(raw)
}

pub struct Card {
    pcm: PCM,
    channels: usize,
}

impl Card {
    /// `ms` is the length of the buffer.
    pub fn open(device: &str, capture: bool, channels: u32, rate: u32, ms: u32) -> Result<Self, OpenError> {
        let name = find(device, capture).ok_or(OpenError::NotFound)?;
        let dir = if capture { Direction::Capture } else { Direction::Playback };
        let pcm = PCM::new(&name, dir, true).map_err(|e| match e.errno() {
            libc::ENOENT | libc::ENODEV | libc::ENXIO => OpenError::NotFound,
            _ => OpenError::Failed(e.to_string()),
        })?;
        let failed = |e: alsa::Error| OpenError::Failed(e.to_string());
        {
            let hw = HwParams::any(&pcm).map_err(failed)?;
            hw.set_access(Access::RWInterleaved).map_err(failed)?;
            hw.set_format(Format::s16()).map_err(failed)?;
            hw.set_channels(channels).map_err(failed)?;
            hw.set_rate(rate, ValueOr::Nearest).map_err(failed)?;
            hw.set_period_time_near(20_000, ValueOr::Nearest).map_err(failed)?;
            hw.set_buffer_time_near(ms * 1000, ValueOr::Nearest).map_err(failed)?;
            pcm.hw_params(&hw).map_err(failed)?;
        }
        if !capture {
            let (buffer, _) = pcm.get_params().map_err(failed)?;
            let sw = pcm.sw_params_current().map_err(failed)?;
            sw.set_start_threshold((buffer * 3 / 4).max(1) as Frames).map_err(failed)?;
            pcm.sw_params(&sw).map_err(failed)?;
        }
        Ok(Self { pcm, channels: channels as usize })
    }

    /// Samples read, or 0 when none came within a short time.
    pub fn read(&mut self, to: &mut [i16]) -> Result<usize, Fault> {
        match self.pcm.io_i16().and_then(|io| io.readi(to)) {
            Ok(n) => Ok(n),
            Err(e) if e.errno() == libc::EAGAIN => match self.pcm.wait(Some(100)) {
                Err(e) if self.pcm.try_recover(e, true).is_err() => Err(Fault { text: None, lost: true }),
                _ => Ok(0),
            },
            Err(e) => {
                let text = if e.errno() == libc::EPIPE { "WARNING: Audio overflow".into() } else { e.to_string() };
                let lost = self.pcm.try_recover(e, true).and_then(|()| self.pcm.start()).is_err();
                Err(Fault { text: Some(text), lost })
            }
        }
    }

    /// Samples taken, or 0 when there was no room within a short time.
    pub fn write(&mut self, from: &[i16]) -> Result<usize, String> {
        match self.pcm.io_i16().and_then(|io| io.writei(from)) {
            Ok(n) => Ok(n * self.channels),
            Err(e) if e.errno() == libc::EAGAIN => {
                if self.pcm.wait(Some(50)).is_err() {
                    let _ = self.pcm.prepare();
                }
                Ok(0)
            }
            Err(e) => {
                let text = e.to_string();
                self.pcm.try_recover(e, true).map(|()| 0).map_err(|_| text)
            }
        }
    }

    pub fn reset(&mut self) {
        let _ = self.pcm.drop();
        let _ = self.pcm.prepare();
    }

    /// Plays even if the buffer is not full enough yet.
    pub fn begin(&mut self) {
        if self.pcm.state() == State::Prepared {
            let _ = self.pcm.start();
        }
    }

    /// Frames still to be heard.
    // The type of the number differs between machines.
    #[allow(clippy::unnecessary_cast)]
    pub fn left(&self) -> i64 {
        if self.pcm.state() == State::Running { self.pcm.delay().map_or(0, |n| n as i64) } else { 0 }
    }

    pub fn stop(&mut self) {
        let _ = self.pcm.drop();
    }
}

/// Those of the sample rates that the device itself can do.
pub fn accepts(name: &str, capture: bool, rates: &[u32]) -> Option<Vec<u32>> {
    let pcm = find(name, capture)?;
    // Ask the hardware itself, not the converting layer above it.
    let pcm = pcm.strip_prefix("plug").filter(|p| p.starts_with("hw:")).unwrap_or(&pcm).to_owned();
    let dir = if capture { Direction::Capture } else { Direction::Playback };
    let pcm = PCM::new(&pcm, dir, true).ok()?;
    let hw = HwParams::any(&pcm).ok()?;
    Some(rates.iter().copied().filter(|r| hw.test_rate(*r).is_ok()).collect())
}
