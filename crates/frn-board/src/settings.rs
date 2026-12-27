//! All settings of the board, kept as `key=value` lines in its flash memory.
use crate::{board, radio};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Text of at most so many characters.
    Text(usize),
    /// Like text, but never shown again.
    Secret(usize),
    Number(i32, i32),
    Switch,
    Choice(&'static [&'static str]),
    /// In MHz, empty for none.
    Frequency,
    /// In hertz, empty for none.
    Tone,
    /// Not on the settings page.
    Hidden,
}

pub struct Field {
    pub key: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub default: &'static str,
}

macro_rules! fields {
    ($($id:ident $key:literal $group:literal $label:literal $kind:expr, $default:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Key { $($id),* }
        pub const FIELDS: &[Field] = &[$(Field { key: $key, group: $group, label: $label, kind: $kind, default: $default }),*];
    };
}

use Kind::*;
fields! {
    Wifi1 "wifi1" "Wi-Fi" "Network" Text(32), "";
    WifiPass1 "wifi_pass1" "Wi-Fi" "Password" Secret(63), "";
    Wifi2 "wifi2" "Wi-Fi" "Second network" Text(32), "";
    WifiPass2 "wifi_pass2" "Wi-Fi" "Password of the second network" Secret(63), "";
    Wifi3 "wifi3" "Wi-Fi" "Third network" Text(32), "";
    WifiPass3 "wifi_pass3" "Wi-Fi" "Password of the third network" Secret(63), "";

    Host "host" "FRN server" "Server" Text(100), "";
    Port "port" "FRN server" "Port" Number(1, 65535), "10024";
    Room "room" "FRN server" "Room" Text(32), "Test";
    BackupHost "backup_host" "FRN server" "Backup server" Text(100), "";
    BackupPort "backup_port" "FRN server" "Port of the backup server" Number(1, 65535), "10024";
    BackupLearn "backup_learn" "FRN server" "Use the backup server named by the server" Switch, "1";

    Email "email" "FRN account" "E-mail address" Text(100), "";
    Password "password" "FRN account" "Password" Secret(100), "";
    Callsign "callsign" "FRN account" "Callsign and name" Text(37), "";
    ClientType "client_type" "FRN account" "Client type" Choice(&["Gateway", "Crosslink", "PC Only"]), "Gateway";
    Country "country" "FRN account" "Country" Text(64), "";
    City "city" "FRN account" "City and district" Text(43), "";
    Description "description" "FRN account" "Description" Text(50), "";

    Board "board" "Radio" "Board version" Choice(&["auto", "v1", "v2.0c", "v2"]), "auto";
    Band "band" "Radio" "Radio module" Choice(&["auto", "vhf", "uhf"]), "auto";
    RxFreq "rx_freq" "Radio" "Receive frequency (MHz)" Frequency, "";
    TxFreq "tx_freq" "Radio" "Transmit frequency (MHz), empty for the same" Frequency, "";
    Wide "wide" "Radio" "Channel width" Choice(&["12.5 kHz", "25 kHz"]), "12.5 kHz";
    RxTone "rx_tone" "Radio" "CTCSS for receiving (Hz)" Tone, "";
    TxTone "tx_tone" "Radio" "CTCSS for transmitting (Hz)" Tone, "";
    Squelch "squelch" "Radio" "Squelch level" Number(1, 8), "4";
    Volume "volume" "Radio" "Volume of the radio module (0 = as the board needs)" Number(0, 8), "0";
    HighPower "high_power" "Radio" "Transmit with full power" Switch, "0";
    Emphasis "emphasis" "Radio" "Pre- and de-emphasis" Switch, "1";
    HighPass "high_pass" "Radio" "High-pass filter" Switch, "1";
    LowPass "low_pass" "Radio" "Low-pass filter" Switch, "1";

    Detect "detect" "Voice" "A call is recognised by" Choice(&["squelch", "voice", "both"]), "squelch";
    VoiceLevel "voice_level" "Voice" "Voice counts from this level (%)" Number(1, 90), "8";
    OpenDelay "open_delay" "Voice" "Carrier must last (ms)" Number(0, 2000), "80";
    HangTime "hang_time" "Voice" "Carrier may drop out for (ms)" Number(0, 5000), "400";
    GainIn "gain_in" "Voice" "Level from the radio (%)" Number(10, 1000), "100";
    GainOut "gain_out" "Voice" "Level to the radio (%)" Number(5, 400), "60";
    Lead "lead" "Voice" "Transmitter runs before the voice (ms)" Number(0, 2000), "250";
    Tail "tail" "Voice" "Transmitter runs after the voice (ms)" Number(0, 2000), "150";
    Lockout "lockout" "Voice" "Ignore the receiver after transmitting (ms)" Number(0, 5000), "600";
    Jitter "jitter" "Voice" "Buffer against gaps (ms)" Number(100, 1000), "400";
    LimitIn "limit_in" "Voice" "Longest call from the radio (s)" Number(10, 600), "180";
    LimitOut "limit_out" "Voice" "Longest transmission (s)" Number(10, 600), "180";

    Courtesy "courtesy" "Tones" "Tone at the end of a transmission" Choice(&["none", "beep", "high-low", "low-high", "three", "bell", "K", "roger"]), "none";
    ToneLevel "tone_level" "Tones" "Level of the tones (%)" Number(1, 100), "30";
    IdText "id_text" "Tones" "Station identification in Morse code" Text(20), "";
    IdMinutes "id_minutes" "Tones" "Identify every (minutes)" Number(1, 60), "10";
    IdSpeed "id_speed" "Tones" "Morse speed (words per minute)" Number(5, 40), "20";

    Dtmf "dtmf" "Remote control" "Change rooms with DTMF tones" Switch, "0";
    DtmfRooms "dtmf_rooms" "Remote control" "Codes and rooms, as 1=Room; 2=Other room" Text(300), "";
    ReturnMinutes "return_minutes" "Remote control" "Back to the main room after (minutes without calls, 0 = never)" Number(0, 1440), "30";

    Name "name" "This page" "Name in the network" Text(24), "frn-radio";
    Hosts "hosts" "This page" "Other names of this page, for example behind a proxy" Text(150), "";
    PublicStatus "public_status" "This page" "Show the status without password" Switch, "0";

    PageHash "page_hash" "" "" Hidden, "";
    Learned "learned" "" "" Hidden, "";
}

/// Everything together must fit into one entry of the flash memory.
pub const MAX_SIZE: usize = 3900;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings(Vec<String>);

impl Default for Settings {
    fn default() -> Self {
        Self(FIELDS.iter().map(|f| f.default.to_owned()).collect())
    }
}

/// Parses "145.5" to hertz without rounding errors.
fn hertz(s: &str) -> Option<u32> {
    let (a, b) = s.split_once('.').unwrap_or((s, ""));
    let digits = |t: &str| t.bytes().all(|c| c.is_ascii_digit());
    if a.is_empty() || a.len() > 3 || b.len() > 6 || !digits(a) || !digits(b) {
        return None;
    }
    Some(a.parse::<u32>().ok()? * 1_000_000 + format!("{b:0<6}").parse::<u32>().ok()?)
}

fn tenths(s: &str) -> Option<u16> {
    let (a, b) = s.split_once('.').unwrap_or((s, "0"));
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit());
    (digits(a) && digits(b) && a.len() <= 3 && b.len() == 1).then(|| a.parse::<u16>().ok()? .checked_mul(10)?.checked_add(b.parse().ok()?))?
}

/// The value as it is kept, or what is wrong with it.
fn checked(f: &Field, v: &str) -> Result<String, &'static str> {
    // Leading and trailing blanks can belong to a password.
    let v = if matches!(f.kind, Secret(_)) { v } else { v.trim() };
    if v.chars().any(char::is_control) {
        return Err("Line breaks and control characters are not possible");
    }
    match f.kind {
        // The wire formats count bytes in some places; Wi-Fi names always do.
        Text(n) | Secret(n) if f.key.starts_with("wifi") && v.len() > n => Err("The text is too long"),
        Text(n) | Secret(n) if v.chars().count() > n => Err("The text is too long"),
        Secret(_) if f.key.starts_with("wifi") && !v.is_empty() && v.len() < 8 => Err("Wi-Fi passwords have at least 8 characters"),
        // These go into messages where < and > have a meaning.
        Text(_) | Secret(_) if f.group.starts_with("FRN") && v.contains(['<', '>']) => Err("The characters < and > are not possible"),
        Text(_) | Secret(_) | Hidden => Ok(v.into()),
        Number(a, b) => match v.parse::<i32>() {
            Ok(n) if (a..=b).contains(&n) => Ok(n.to_string()),
            _ => Err("The number is out of range"),
        },
        Switch => match v {
            "1" | "true" | "on" => Ok("1".into()),
            "0" | "false" | "off" | "" => Ok("0".into()),
            _ => Err("The value is not possible"),
        },
        Choice(list) => if list.contains(&v) { Ok(v.into()) } else { Err("The value is not possible") },
        Frequency | Tone if v.is_empty() => Ok(String::new()),
        Frequency => {
            let v = v.replace(',', ".");
            match hertz(&v).map(board::Band::of) {
                Some(Some(_)) => Ok(v),
                Some(None) => Err("The frequency must be between 134 and 174 or between 400 and 480 MHz"),
                None => Err("The number is out of range"),
            }
        }
        Tone => {
            let v = v.replace(',', ".");
            match tenths(&v).and_then(radio::tone_code) {
                Some(0) => Ok(String::new()),
                Some(_) => Ok(v),
                None => Err("The radio module does not know this CTCSS tone"),
            }
        }
    }
}

impl Settings {
    /// Reads stored lines. What is unknown or no longer valid is left out.
    pub fn load(text: &str) -> Self {
        let mut s = Self::default();
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            if let Some(i) = FIELDS.iter().position(|f| f.key == k) {
                if let Ok(v) = checked(&FIELDS[i], v) {
                    s.0[i] = v;
                }
            }
        }
        s
    }
    pub fn store(&self) -> String {
        let set = FIELDS.iter().zip(&self.0).filter(|(f, v)| f.default != v.as_str());
        set.map(|(f, v)| format!("{}={v}\n", f.key)).collect()
    }
    /// Changes several settings at once, or none if one is wrong.
    pub fn change(&self, list: &[(String, String)]) -> Result<Self, (String, &'static str)> {
        let mut new = self.clone();
        for (k, v) in list {
            let fail = |e| (k.clone(), e);
            let i = FIELDS.iter().position(|f| f.key == k && f.kind != Hidden).ok_or_else(|| fail("The value is not possible"))?;
            new.0[i] = checked(&FIELDS[i], v).map_err(fail)?;
        }
        if new.on(Key::Dtmf) {
            codes(new.text(Key::DtmfRooms)).map_err(|e| ("dtmf_rooms".to_owned(), e))?;
        }
        let (rx, tx) = (new.hz(Key::RxFreq), new.hz(Key::TxFreq));
        if tx != 0 && (rx == 0 || board::Band::of(rx) != board::Band::of(tx)) {
            return Err(("tx_freq".into(), "Both frequencies must be in the same band"));
        }
        if new.store().len() > MAX_SIZE {
            return Err((String::new(), "All texts together are too long"));
        }
        Ok(new)
    }
    /// For values the program makes itself.
    pub fn set(&mut self, k: Key, v: &str) {
        self.0[k as usize] = v.chars().filter(|c| !c.is_control()).collect();
    }
    pub fn text(&self, k: Key) -> &str {
        &self.0[k as usize]
    }
    /// Empty for an unknown name.
    pub fn by_name(&self, k: &str) -> &str {
        FIELDS.iter().position(|f| f.key == k).map_or("", |i| &self.0[i])
    }
    pub fn on(&self, k: Key) -> bool {
        self.text(k) == "1"
    }
    pub fn number(&self, k: Key) -> i32 {
        self.text(k).parse().unwrap_or(0)
    }
    pub fn hz(&self, k: Key) -> u32 {
        hertz(self.text(k)).unwrap_or(0)
    }
    pub fn tone(&self, k: Key) -> u16 {
        tenths(self.text(k)).unwrap_or(0)
    }
    pub fn same(&self, other: &Self, keys: &[Key]) -> bool {
        keys.iter().all(|k| self.text(*k) == other.text(*k))
    }
    pub fn channel(&self) -> radio::Channel {
        let rx = self.hz(Key::RxFreq);
        radio::Channel {
            wide: self.text(Key::Wide) == "25 kHz",
            rx_hz: rx,
            tx_hz: Some(self.hz(Key::TxFreq)).filter(|f| *f != 0).unwrap_or(rx),
            rx_tone: self.tone(Key::RxTone),
            tx_tone: self.tone(Key::TxTone),
            squelch: self.number(Key::Squelch) as u8,
        }
    }
    /// Frequency and tone the way other stations see them.
    pub fn band_text(&self) -> String {
        match self.text(Key::ClientType) {
            "Gateway" => {
                let c = self.channel();
                let tone = if c.tx_tone > 0 { format!(" #{}.{}", c.tx_tone / 10, c.tx_tone % 10) } else { String::new() };
                format!("{}{tone}", c.tx_hz / 1000)
            }
            t => t.into(),
        }
    }
}

/// Splits "1=Room; 2=Other".
pub fn codes(s: &str) -> Result<Vec<(String, String)>, &'static str> {
    let mut out: Vec<(String, String)> = Vec::new();
    for item in s.split(';').map(str::trim).filter(|i| !i.is_empty()) {
        let (code, room) = item.split_once('=').ok_or("Write the codes as 1=Room; 2=Other room")?;
        let (code, room) = (code.trim(), room.trim());
        if code.is_empty() || code.len() > 6 || !code.bytes().all(|b| b.is_ascii_digit()) || room.is_empty() {
            return Err("Write the codes as 1=Room; 2=Other room");
        }
        if code == "0" || out.iter().any(|c| c.0 == code) {
            return Err("Every code can be used once, and 0 is the main room");
        }
        out.push((code.into(), room.into()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn set(s: &Settings, k: &str, v: &str) -> Result<Settings, (String, &'static str)> {
        s.change(&[(k.into(), v.into())])
    }
    #[test]
    fn defaults_are_valid() {
        for f in FIELDS {
            assert_eq!(checked(f, f.default).as_deref(), Ok(f.default), "{}", f.key);
        }
        assert_eq!(FIELDS[Key::Learned as usize].key, "learned");
        let Choice(b) = FIELDS[Key::Board as usize].kind else { panic!() };
        assert!(b[1..].iter().eq(&board::NAMES) && b[1..].iter().all(|n| board::by_name(n).is_some()));
    }
    #[test]
    fn survives_storing() {
        let s = Settings::default();
        assert_eq!(s.store(), "");
        let s = set(&s, "wifi_pass1", " a=b c ").unwrap_err();
        assert_eq!(s.0, "wifi_pass1");
        let s = set(&Settings::default(), "wifi_pass1", " a=b cdef ").unwrap();
        let s = set(&s, "rx_freq", "145,5").unwrap();
        assert_eq!(Settings::load(&s.store()), s);
        assert_eq!((s.text(Key::WifiPass1), s.channel().tx_hz), (" a=b cdef ", 145_500_000));
        assert_eq!(Settings::load("port=0\njunk\nx=1\nroom=A=B\n").text(Key::Room), "A=B");
    }
    #[test]
    fn refuses_nonsense() {
        let s = Settings::default();
        for (k, v) in [
            ("port", "0"), ("port", "70000"), ("rx_freq", "200"), ("rx_freq", "-145"), ("rx_tone", "88.6"), ("callsign", "a<b"),
            ("host", "a\nb=c"), ("board", "v9"), ("page_hash", "x"), ("nothing", ""), ("tx_freq", "145"), ("tone_level", "nan"),
        ] {
            assert!(set(&s, k, v).is_err(), "{k}={v}");
        }
        let both = [("rx_freq".to_owned(), "433.5".to_owned()), ("tx_freq".into(), "145.5".into())];
        assert!(s.change(&both).is_err());
    }
    #[test]
    fn numbers_without_rounding() {
        assert_eq!(hertz("145.0125"), Some(145_012_500));
        assert_eq!((hertz("145"), hertz(".5"), hertz("145.")), (Some(145_000_000), None, Some(145_000_000)));
        assert_eq!((tenths("88.5"), tenths("100"), tenths("88.55")), (Some(885), Some(1000), None));
    }
    #[test]
    fn dtmf_codes() {
        assert_eq!(codes(" 1=A ;12 = B;").unwrap(), [("1".into(), "A".into()), ("12".into(), "B".into())]);
        for bad in ["1", "0=A", "1=A;1=B", "x=A", "1="] {
            assert!(codes(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn band_for_others() {
        let s = set(&Settings::default(), "rx_freq", "433.5").unwrap();
        let s = set(&s, "tx_tone", "88.5").unwrap();
        assert_eq!(s.band_text(), "433500 #88.5");
        assert_eq!(set(&s, "client_type", "Crosslink").unwrap().band_text(), "Crosslink");
    }
}
