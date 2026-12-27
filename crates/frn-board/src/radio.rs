//! Commands for the SA818 radio module (and its twin DRA818).
use crate::board::Band;
use std::time::Duration;

/// The serial line to the module.
pub trait Line {
    fn send(&mut self, text: &str);
    /// One line without its end, or `None` when none came in time.
    fn receive(&mut self, wait: Duration) -> Option<String>;
}

/// Sub-audible tones in tenths of a hertz; the module counts them from 1.
pub const CTCSS: [u16; 38] = [
    670, 719, 744, 770, 797, 825, 854, 885, 915, 948, 974, 1000, 1035, 1072, 1109, 1148, 1188, 1230, 1273, 1318, 1365,
    1413, 1462, 1514, 1567, 1622, 1679, 1738, 1799, 1862, 1928, 2035, 2107, 2181, 2257, 2336, 2418, 2503,
];

/// 0 for no tone, `None` for one the module does not know.
pub fn tone_code(tenths: u16) -> Option<u8> {
    if tenths == 0 {
        return Some(0);
    }
    CTCSS.iter().position(|t| *t == tenths).map(|i| i as u8 + 1)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub wide: bool,
    pub tx_hz: u32,
    pub rx_hz: u32,
    /// In tenths of a hertz, 0 for none.
    pub tx_tone: u16,
    pub rx_tone: u16,
    pub squelch: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Setup {
    pub channel: Channel,
    pub volume: u8,
    pub emphasis: bool,
    pub high_pass: bool,
    pub low_pass: bool,
}

fn mhz(hz: u32) -> String {
    format!("{}.{:04}", hz / 1_000_000, hz % 1_000_000 / 100)
}

impl Channel {
    /// What is wrong with these values for a module of this band.
    pub fn check(&self, band: Option<Band>) -> Result<(), &'static str> {
        if self.tx_hz == 0 || self.rx_hz == 0 {
            return Err("No frequency is set");
        }
        let band = band.ok_or("The band of the radio module is unknown; choose it in the settings")?;
        if Band::of(self.tx_hz) != Some(band) || Band::of(self.rx_hz) != Some(band) {
            return Err("The frequency is outside the band of the radio module");
        }
        if tone_code(self.tx_tone).is_none() || tone_code(self.rx_tone).is_none() {
            return Err("The radio module does not know this CTCSS tone");
        }
        Ok(())
    }
    fn command(&self) -> String {
        format!(
            "AT+DMOSETGROUP={},{},{},{:04},{},{:04}\r\n",
            u8::from(self.wide),
            mhz(self.tx_hz),
            mhz(self.rx_hz),
            tone_code(self.tx_tone).unwrap_or(0),
            self.squelch.clamp(1, 8),
            tone_code(self.rx_tone).unwrap_or(0),
        )
    }
}

/// Sends a command and waits for `+NAME:` with its result. Other lines, such
/// as late answers, are skipped.
fn ask(line: &mut impl Line, command: &str, name: &str) -> Option<bool> {
    while line.receive(Duration::ZERO).is_some() {}
    line.send(command);
    for _ in 0..4 {
        let l = line.receive(Duration::from_millis(600))?;
        if let Some(r) = l.trim().strip_prefix('+').and_then(|l| l.strip_prefix(name)?.strip_prefix(':')) {
            return Some(r.trim() == "0");
        }
    }
    None
}

/// True once the module answers. It needs up to a second after power on.
pub fn connect(line: &mut impl Line) -> bool {
    (0..6).any(|_| ask(line, "AT+DMOCONNECT\r\n", "DMOCONNECT") == Some(true))
}

/// Finds out the band: the module refuses frequencies it cannot do. `None`
/// when it accepts both or neither.
pub fn probe(line: &mut impl Line) -> Option<Band> {
    let mut takes = |hz| {
        let c = Channel { wide: false, tx_hz: hz, rx_hz: hz, tx_tone: 0, rx_tone: 0, squelch: 8 };
        ask(line, &c.command(), "DMOSETGROUP") == Some(true)
    };
    match (takes(145_500_000), takes(433_500_000)) {
        (true, false) => Some(Band::Vhf),
        (false, true) => Some(Band::Uhf),
        _ => None,
    }
}

pub fn apply(line: &mut impl Line, s: &Setup, band: Option<Band>) -> Result<(), &'static str> {
    s.channel.check(band)?;
    let refused = |text| move |r: Option<bool>| match r {
        Some(true) => Ok(()),
        Some(false) => Err(text),
        None => Err("The radio module does not answer"),
    };
    refused("The radio module refuses the frequency")(ask(line, &s.channel.command(), "DMOSETGROUP"))?;
    let v = format!("AT+DMOSETVOLUME={}\r\n", s.volume.clamp(1, 8));
    refused("The radio module refuses the volume")(ask(line, &v, "DMOSETVOLUME"))?;
    // Here 0 switches a filter on.
    let off = |on: bool| u8::from(!on);
    let f = format!("AT+SETFILTER={},{},{}\r\n", off(s.emphasis), off(s.high_pass), off(s.low_pass));
    refused("The radio module refuses the filters")(ask(line, &f, "DMOSETFILTER"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Module {
        band: Option<Band>,
        sent: Vec<String>,
        out: VecDeque<String>,
    }
    impl Line for Module {
        fn send(&mut self, t: &str) {
            let t = t.strip_suffix("\r\n").unwrap();
            self.sent.push(t.into());
            let name = t.trim_start_matches("AT+").split('=').next().unwrap();
            let hz = t.split(',').nth(1).filter(|_| name == "DMOSETGROUP").and_then(|f| f.parse::<f64>().ok()).map(|f| (f * 1e6) as u32);
            let ok = hz.is_none_or(|hz| self.band.is_none() || Band::of(hz) == self.band);
            let name = if name == "SETFILTER" { "DMOSETFILTER" } else { name };
            self.out.push_back("noise".into());
            self.out.push_back(format!("+{name}: {}", u8::from(!ok)));
        }
        fn receive(&mut self, _: Duration) -> Option<String> {
            self.out.pop_front()
        }
    }
    fn module(band: Option<Band>) -> Module {
        Module { band, sent: Vec::new(), out: ["late".to_owned()].into() }
    }
    fn setup(hz: u32) -> Setup {
        let channel = Channel { wide: false, tx_hz: hz, rx_hz: hz + 600_000, tx_tone: 885, rx_tone: 0, squelch: 3 };
        Setup { channel, volume: 8, emphasis: true, high_pass: true, low_pass: false }
    }
    #[test]
    fn commands() {
        let mut m = module(Some(Band::Vhf));
        assert!(connect(&mut m));
        assert_eq!(apply(&mut m, &setup(145_012_500), Some(Band::Vhf)), Ok(()));
        assert_eq!(m.sent, [
            "AT+DMOCONNECT",
            "AT+DMOSETGROUP=0,145.0125,145.6125,0008,3,0000",
            "AT+DMOSETVOLUME=8",
            "AT+SETFILTER=0,0,1",
        ]);
    }
    #[test]
    fn finds_the_band() {
        for b in [Some(Band::Vhf), Some(Band::Uhf), None] {
            assert_eq!(probe(&mut module(b)), b);
        }
    }
    #[test]
    fn never_leaves_the_band() {
        let mut m = module(None);
        assert!(apply(&mut m, &setup(145_000_000), Some(Band::Uhf)).is_err());
        assert!(apply(&mut m, &setup(145_000_000), None).is_err());
        assert!(apply(&mut m, &setup(173_800_000), Some(Band::Vhf)).is_err());
        assert!(m.sent.is_empty());
        let mut s = setup(145_000_000);
        s.channel.tx_tone = 886;
        assert!(apply(&mut m, &s, Some(Band::Vhf)).is_err());
    }
    #[test]
    fn silent_module() {
        struct Dead;
        impl Line for Dead {
            fn send(&mut self, _: &str) {}
            fn receive(&mut self, _: Duration) -> Option<String> {
                None
            }
        }
        assert!(!connect(&mut Dead));
        assert_eq!(apply(&mut Dead, &setup(145_000_000), Some(Band::Vhf)), Err("The radio module does not answer"));
    }
}
