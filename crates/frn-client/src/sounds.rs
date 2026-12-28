//! Service sounds, sound files and the tables that select them.
use crate::{
    config::{Config, Ext, SOUNDS},
    dsp::{to_8k, Block, BLOCK, SILENT},
};
use frn_common::wav;
use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Courtesy,
    CourtesyEmptyNet,
    Roger,
    NoConnection,
    Reject,
    Error,
    Connect,
    Disconnect,
    RadioBot,
    ServerBot,
    ServerEot,
}

impl Sound {
    pub fn label(self) -> &'static str {
        match self {
            Self::Courtesy => "COURTESY",
            Self::CourtesyEmptyNet => "COURTESY EMPTY NETWORK",
            Self::Roger => "ROGER (RADIO EOT)",
            Self::NoConnection => "NO CONNECTION",
            Self::Reject => "REJECT",
            Self::Error => "ERROR",
            Self::Connect => "CONNECT",
            Self::Disconnect => "DISCONNECT",
            Self::RadioBot => "RADIO BOT",
            Self::ServerBot => "SERVER BOT",
            Self::ServerEot => "SERVER EOT",
        }
    }
    /// Tones of the built-in sound: (Hz, start ms, length ms, decay).
    fn tones(self) -> &'static [(f32, u32, u32, bool)] {
        match self {
            Self::Courtesy | Self::CourtesyEmptyNet | Self::Roger | Self::ServerEot => {
                &[(1085.0, 40, 85, false), (575.0, 125, 85, false)]
            }
            Self::Connect | Self::RadioBot | Self::ServerBot => {
                &[(800.0, 40, 60, false), (800.0, 125, 80, false), (800.0, 235, 85, false)]
            }
            _ => &[(700.0, 0, 1200, true), (740.0, 0, 1200, true)],
        }
    }
    fn builtin(self) -> Vec<Block> {
        let tones = self.tones();
        let end = tones.iter().map(|t| t.1 + t.2).max().unwrap_or(0) + 30;
        let mut x = vec![0.0f32; end as usize * 8];
        for &(hz, start, len, decay) in tones {
            let n = len as usize * 8;
            for i in 0..n {
                // Soft edges avoid clicks on the radio.
                let edge = (i.min(n - i) as f32 / 40.0).min(1.0);
                let fade = if decay { (1.0 - i as f32 / n as f32).powi(2) } else { 1.0 };
                let amp = if decay { 9000.0 } else { 18_000.0 };
                x[start as usize * 8 + i] +=
                    amp * edge * fade * (2.0 * std::f32::consts::PI * hz * i as f32 / 8000.0).sin();
            }
        }
        blocks(&x)
    }
}

fn blocks(x: &[f32]) -> Vec<Block> {
    x.chunks(BLOCK)
        .map(|c| {
            let mut b = SILENT;
            b[..c.len()].copy_from_slice(c);
            b
        })
        .collect()
}

pub fn load(path: &Path, gain: f32, convert: bool) -> Result<Vec<Block>, String> {
    let data = wav::read_file(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "not found".to_owned(),
        _ => e.to_string(),
    })?;
    if data.rate() != 8000 && !convert {
        return Err("has sample rate not 8000 hz".into());
    }
    if data.rate() < 8000 {
        return Err("has too small sample rate".into());
    }
    let (rate, samples) = data.into_samples();
    if samples.is_empty() {
        return Err("has zero sound length".into());
    }
    let mut x = to_8k(rate, &samples);
    x.iter_mut().for_each(|v| *v *= gain);
    Ok(blocks(&x))
}

/// Something to play, with the text shown in the log.
#[derive(Clone)]
pub struct Clip {
    pub label: String,
    pub external: bool,
    pub blocks: Vec<Block>,
}

/// The configured clip for an event, or `None` when switched off.
/// Problems with the file are reported and the built-in sound is used.
pub fn clip(c: &Config, s: Sound, file: Option<String>, log: impl FnMut(String)) -> Option<Clip> {
    c.sounds.list[s as usize].1.then(|| forced_clip(c, s, file, log))
}

/// Like `clip`, but also for an event that is switched off.
pub fn forced_clip(c: &Config, s: Sound, file: Option<String>, mut log: impl FnMut(String)) -> Clip {
    let mut name = file.unwrap_or_else(|| c.sounds.list[s as usize].0.clone());
    if name.is_empty() && s == Sound::CourtesyEmptyNet {
        name = c.sounds.list[Sound::Courtesy as usize].0.clone();
    }
    if !name.is_empty() {
        let p = c.sounds.dir.join(&name);
        match load(&p, c.sounds.gain, c.system.convert_files) {
            Ok(blocks) => {
                return Clip { label: format!("{} [{}]", s.label(), p.display()), external: false, blocks }
            }
            Err(e) => log(format!("READER: external file \"{}\" {e}: use [INTERNAL]", p.display())),
        }
    }
    Clip { label: format!("{} [INTERNAL]", s.label()), external: false, blocks: s.builtin() }
}

/// About a second, long enough to see a transmitter switch on.
pub fn test_clip() -> Clip {
    let once = Sound::Connect.builtin();
    Clip { label: "TEST [INTERNAL]".into(), external: false, blocks: once.repeat(3) }
}

pub fn file_clip(c: &Config, p: &Path) -> Result<Clip, String> {
    load(p, c.sounds.gain, c.system.convert_files)
        .map(|blocks| Clip { label: p.display().to_string(), external: true, blocks })
        .map_err(|e| format!("READER: external file \"{}\" {e}", p.display()))
}

/// The lines of a list, without comments and empty ones.
fn entries(text: &str) -> impl Iterator<Item = &str> {
    text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with(['#', ';']))
}

/// A small table file, read again when it changes.
pub struct Table {
    path: Option<PathBuf>,
    stamp: Option<(u64, SystemTime)>,
    lines: Vec<String>,
}
impl Table {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path, stamp: None, lines: Vec::new() }
    }
    fn refresh(&mut self) -> &[String] {
        let Some(p) = &self.path else { return &[] };
        let stamp = std::fs::metadata(p).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
        if stamp != self.stamp {
            self.stamp = stamp;
            let text = std::fs::read(p).unwrap_or_default();
            self.lines = entries(&String::from_utf8_lossy(&text)).map(str::to_owned).collect();
        }
        &self.lines
    }
    /// `server | port | network | file`: the first line that fits.
    pub fn connect_sound(&mut self, host: &str, port: u16, network: &str) -> Option<String> {
        let fits = |f: &str, v: &str| f.is_empty() || f == "*" || f.to_lowercase() == v.to_lowercase();
        self.refresh().iter().find_map(|l| {
            let f: Vec<&str> = l.splitn(4, '|').map(str::trim).collect();
            let [h, p, n, file] = f[..] else { return None };
            (fits(h, host) && fits(p, &port.to_string()) && fits(n, network) && !file.is_empty())
                .then(|| file.to_owned())
        })
    }
    /// `clientid file`
    pub fn roger_sound(&mut self, id: &str) -> Option<String> {
        self.refresh().iter().find_map(|l| {
            let (k, f) = l.split_once(char::is_whitespace)?;
            (k == id).then(|| f.trim().to_owned())
        })
    }
}

/// File names listed by a script, resolved in its directory.
pub fn play_list(text: &[u8], dir: &Path) -> Vec<PathBuf> {
    entries(&String::from_utf8_lossy(text))
        .take(100)
        .map(|l| dir.join(if l.to_lowercase().ends_with(".wav") { l.to_owned() } else { format!("{l}.wav") }))
        .collect()
}

pub struct ExtNames {
    pub input: PathBuf,
    pub output: PathBuf,
}
impl ExtNames {
    /// Unpredictable names: the directory may be writable by others.
    pub fn new(e: &Ext) -> Self {
        let mut r = [0u8; 12];
        let _ = getrandom::fill(&mut r);
        let tail: String = r.iter().map(|b| format!("{b:02X}")).collect();
        Self { input: e.temp_dir.join(format!(".fi{tail}")), output: e.temp_dir.join(format!(".fo{tail}")) }
    }
}
impl Drop for ExtNames {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.input);
        let _ = std::fs::remove_file(&self.output);
    }
}

const _: () = assert!(Sound::ServerEot as usize + 1 == SOUNDS.len());

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::tests::cfg, dsp::peak};
    #[test]
    fn builtin_and_fallback() {
        let c = cfg("[Sounds]\nSoundCourtesy=missing.wav\n").unwrap();
        let mut log = Vec::new();
        let s = clip(&c, Sound::Courtesy, None, |l| log.push(l)).unwrap();
        assert_eq!(s.label, "COURTESY [INTERNAL]");
        let file = c.sounds.dir.join("missing.wav");
        assert_eq!(log, [format!("READER: external file \"{}\" not found: use [INTERNAL]", file.display())]);
        assert!(peak(&s.blocks[1]) > 10_000.0);
        assert!(clip(&c, Sound::Connect, None, |_| ()).is_none());
    }
    #[test]
    fn tables() {
        let p = std::env::temp_dir().join(format!("frn-table-{}", std::process::id()));
        std::fs::write(&p, "\u{feff}# x\nmy.srv| 10024 | Net01 | a.wav\nbad|1\n||Test|t.wav\n|||any.wav\n").unwrap();
        let mut t = Table::new(Some(p.clone()));
        assert_eq!(t.connect_sound("MY.srv", 10024, "net01").unwrap(), "a.wav");
        assert_eq!(t.connect_sound("x", 1, "Test").unwrap(), "t.wav");
        assert_eq!(t.connect_sound("x", 1, "y").unwrap(), "any.wav");
        std::fs::write(&p, "abc \t s3.wav\n- u.wav\n").unwrap();
        assert_eq!(t.roger_sound("abc").unwrap(), "s3.wav");
        assert_eq!(t.roger_sound("-").unwrap(), "u.wav");
        assert!(t.roger_sound("ABC").is_none());
        let _ = std::fs::remove_file(p);
        assert_eq!(play_list(b"a\n#c\n b.WAV \n", "/d".as_ref()), [PathBuf::from("/d/a.wav"), "/d/b.WAV".into()]);
    }
}
