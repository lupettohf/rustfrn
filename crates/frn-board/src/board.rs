//! The KV4P HT boards. One firmware runs on all of them: nothing here is
//! decided when the program is built.
//!
//! Boards differ in the pin of the squelch signal, in the level of the received
//! sound and in the power switch. A description written at the factory (or by
//! the original firmware) is used when there is one.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    Vhf,
    Uhf,
}
impl Band {
    /// Limits of the radio module in Hz.
    pub fn range(self) -> (u32, u32) {
        match self {
            Self::Vhf => (134_000_000, 174_000_000),
            Self::Uhf => (400_000_000, 480_000_000),
        }
    }
    pub fn of(hz: u32) -> Option<Self> {
        [Self::Vhf, Self::Uhf].into_iter().find(|b| (b.range().0..=b.range().1).contains(&hz))
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Vhf => "VHF",
            Self::Uhf => "UHF",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    pub name: &'static str,
    /// Our receiving and sending side of the serial line to the module.
    pub rx: u8,
    pub tx: u8,
    /// Low transmits.
    pub ptt: u8,
    /// High switches the module on.
    pub power_on: u8,
    /// High while nothing is received.
    pub squelch: u8,
    /// High selects low power. Older boards have no such wire.
    pub low_power: Option<u8>,
    pub audio_in: u8,
    /// One of the two analogue outputs; the other one makes the bias voltage.
    pub audio_out: u8,
    /// The input takes 3.1 V instead of 1.1 V.
    pub wide_input: bool,
    pub bias_mv: u16,
    /// Volume the module starts with.
    pub volume: u8,
    pub led: Option<u8>,
    pub pixel: Option<u8>,
}

const V1: Board = Board {
    name: "v1.x",
    rx: 16,
    tx: 17,
    ptt: 18,
    power_on: 19,
    squelch: 32,
    low_power: None,
    audio_in: 34,
    audio_out: 25,
    wide_input: true,
    bias_mv: 1750,
    volume: 8,
    led: Some(2),
    pixel: Some(13),
};
const V2C: Board = Board { name: "v2.0c", squelch: 4, low_power: Some(23), wide_input: false, bias_mv: 0, volume: 6, ..V1 };
const V2: Board = Board { name: "v2.0d – v2.1", squelch: 4, low_power: Some(23), ..V1 };

/// Names as they appear in the settings, after "auto".
pub const NAMES: [&str; 3] = ["v1", "v2.0c", "v2"];

pub fn by_name(n: &str) -> Option<Board> {
    match n {
        "v1" => Some(V1),
        "v2.0c" => Some(V2C),
        "v2" => Some(V2),
        _ => None,
    }
}

/// How a pin behaves when it is pulled weakly up and then down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pin {
    Open,
    Low,
    High,
}
impl Pin {
    pub fn from_pulls(up: bool, down: bool) -> Self {
        match (up, down) {
            (true, false) => Self::Open,
            (_, true) => Self::High,
            (false, false) => Self::Low,
        }
    }
}

/// Recognises a board without description. The module drives the squelch wire,
/// so the pin that resists pulling shows where it goes. On version 2 boards the
/// pins 39 and 36 are tied to a fixed level; on version 1 they are open and
/// tell nothing.
pub fn detect(pin32: Pin, pin4: Pin, pin39_high: bool, pin36_high: bool) -> Board {
    match (pin32, pin4) {
        (Pin::Open, Pin::Low | Pin::High) => if pin39_high && pin36_high { V2C } else { V2 },
        (Pin::Low | Pin::High, _) => V1,
        // The module does not answer at all; go by the fixed levels.
        (Pin::Open, Pin::Open) => match (pin39_high, pin36_high) {
            (true, true) => V2C,
            (false, true) => V2,
            _ => V1,
        },
    }
}

/// Reads the description kept in flash under the namespace `hwconfig`.
/// `number` and `text` look up one entry. Pins that cannot work are refused.
pub fn described(number: impl Fn(&str) -> Option<i32>, text: impl Fn(&str) -> Option<String>) -> Option<Board> {
    number("HWCONFIG").filter(|n| *n != 0)?;
    // Pins the chip can drive, without those of its own flash memory and of
    // the USB serial line.
    let output = |n: i32| matches!(n, 0 | 2 | 4 | 5 | 12..=19 | 21..=23 | 25..=27 | 32 | 33);
    let input = |n: i32| output(n) || (34..=39).contains(&n);
    let pin = |key: &str, default: u8, ok: &dyn Fn(i32) -> bool| match number(key) {
        None => Some(default),
        Some(n) if ok(n) => u8::try_from(n).ok(),
        Some(_) => None,
    };
    let optional = |key: &str, default: Option<u8>| match number(key) {
        None => default,
        Some(n) => u8::try_from(n).ok().filter(|_| output(n)),
    };
    let squelch = pin("PIN_SQ", V1.squelch, &input)?;
    let low_power = optional("PIN_HL", None);
    let wide_input = number("ADC_ATTEN") != Some(0);
    let volume = number("VOLUME").and_then(|v| u8::try_from(v).ok()).filter(|v| (1..=8).contains(v));
    let bias = text("ADC_BIAS").and_then(|t| t.trim().parse::<f32>().ok()).filter(|v| (0.0..=3.3).contains(v));
    let known = [V1, V2C, V2].into_iter().find(|b| b.squelch == squelch && b.wide_input == wide_input);
    let base = known.unwrap_or(Board { name: "KV4P HT", ..V1 });
    let mut b = Board {
        rx: pin("PIN_RF_RXD", V1.rx, &input)?,
        tx: pin("PIN_RF_TXD", V1.tx, &output)?,
        ptt: pin("PIN_PTT", V1.ptt, &output)?,
        power_on: pin("PIN_PD", V1.power_on, &output)?,
        squelch,
        low_power,
        audio_in: pin("PIN_AUDIO_IN", V1.audio_in, &|n| (32..=39).contains(&n))?,
        audio_out: pin("PIN_AUDIO_OUT", V1.audio_out, &|n| n == 25 || n == 26)?,
        wide_input,
        bias_mv: bias.map_or(base.bias_mv, |v| (v * 1000.0) as u16),
        volume: volume.unwrap_or(base.volume),
        led: optional("PIN_LED", V1.led),
        pixel: optional("PIN_PIXELS", V1.pixel),
        ..base
    };
    let mut used = vec![b.rx, b.tx, b.ptt, b.power_on, b.squelch, b.audio_in, b.audio_out];
    used.extend(b.low_power);
    let bias_pin = 51 - b.audio_out;
    if b.bias_mv > 0 {
        used.push(bias_pin);
    }
    // Lights are not worth refusing a board, but they get only free pins.
    for light in [&mut b.led, &mut b.pixel] {
        *light = light.filter(|p| !used.contains(p));
        used.extend(*light);
    }
    let n = used.len();
    used.sort_unstable();
    used.dedup();
    (used.len() == n).then_some(b)
}

/// The band, in order of reliability: chosen by the user, found out from the
/// module, written at the factory. The original firmware writes "VHF" there
/// when it had to guess, so the module is believed first.
pub fn band(chosen: &str, module: Option<Band>, factory: Option<i32>) -> Option<Band> {
    match chosen {
        "vhf" => Some(Band::Vhf),
        "uhf" => Some(Band::Uhf),
        _ => module.or(match factory {
            Some(0) => Some(Band::Vhf),
            Some(1) => Some(Band::Uhf),
            _ => None,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn from(list: &[(&str, i32)]) -> Option<Board> {
        described(|k| list.iter().find(|e| e.0 == k).map(|e| e.1), |k| (k == "ADC_BIAS").then(|| "1.75".into()))
    }
    #[test]
    fn descriptions_from_the_factory() {
        assert_eq!(from(&[]), None);
        assert_eq!(from(&[("HWCONFIG", 1)]), Some(V1));
        assert_eq!(from(&[("HWCONFIG", 1), ("PIN_SQ", 32), ("PIN_HL", -1), ("ADC_ATTEN", 3)]), Some(V1));
        assert_eq!(from(&[("HWCONFIG", 1), ("PIN_SQ", 4), ("PIN_HL", 23), ("ADC_ATTEN", 3), ("VOLUME", 8)]), Some(V2));
        let c = described(
            |k| [("HWCONFIG", 1), ("PIN_SQ", 4), ("PIN_HL", 23), ("ADC_ATTEN", 0)].iter().find(|e| e.0 == k).map(|e| e.1),
            |_| Some("0.00".into()),
        );
        assert_eq!(c, Some(V2C));
    }
    #[test]
    fn impossible_descriptions() {
        // Flash pins, an input-only pin for the transmitter, a pin used twice.
        for bad in [("PIN_PTT", 6), ("PIN_PTT", 34), ("PIN_PTT", 19), ("PIN_AUDIO_IN", 4), ("PIN_SQ", 26), ("PIN_RF_TXD", -1)] {
            assert_eq!(from(&[("HWCONFIG", 1), bad]), None, "{bad:?}");
        }
    }
    #[test]
    fn lights_never_get_the_pin_of_the_transmitter() {
        let b = from(&[("HWCONFIG", 1), ("PIN_LED", 18), ("PIN_PIXELS", 18)]).unwrap();
        assert_eq!((b.led, b.pixel), (None, None));
        let b = from(&[("HWCONFIG", 1), ("PIN_PTT", 2)]).unwrap();
        assert_eq!((b.led, b.pixel), (None, Some(13)));
    }
    #[test]
    fn detection() {
        use Pin::*;
        assert_eq!(Pin::from_pulls(true, false), Open);
        assert_eq!(Pin::from_pulls(true, true), High);
        assert_eq!(Pin::from_pulls(false, false), Low);
        // Open pins 36 and 39 may read anything on version 1.
        for (a, b) in [(false, false), (true, false), (false, true), (true, true)] {
            assert_eq!(detect(High, Open, a, b), V1);
        }
        assert_eq!(detect(Open, High, false, true), V2);
        assert_eq!(detect(Open, Low, true, true), V2C);
        assert_eq!(detect(Open, Open, false, true), V2);
    }
    #[test]
    fn bands() {
        assert_eq!(band("uhf", Some(Band::Vhf), Some(0)), Some(Band::Uhf));
        assert_eq!(band("auto", Some(Band::Uhf), Some(0)), Some(Band::Uhf));
        assert_eq!(band("auto", None, Some(0)), Some(Band::Vhf));
        assert_eq!(band("auto", None, None), None);
        assert_eq!((Band::of(145_500_000), Band::of(433_500_000), Band::of(200_000_000)), (Some(Band::Vhf), Some(Band::Uhf), None));
    }
}
