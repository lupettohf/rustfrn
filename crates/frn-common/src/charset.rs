//! Conversion between UTF-8 and the "ANSI" charsets FRN uses on the wire.
//! Backed by the C library's iconv or by the code pages of Windows, like the
//! original programs, so the same charset names are accepted.
#[cfg_attr(windows, path = "charset/windows.rs")]
#[cfg_attr(not(windows), path = "charset/unix.rs")]
mod system;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Charset {
    name: String,
    utf8: bool,
}

impl Charset {
    /// Returns `None` when the system does not know the charset.
    pub fn new(name: &str) -> Option<Self> {
        let name = name.trim();
        // "//" would select iconv options such as TRANSLIT.
        if name.is_empty() || name.contains('/') {
            return None;
        }
        let utf8 = matches!(name.to_ascii_uppercase().as_str(), "UTF-8" | "UTF8");
        if !utf8 {
            system::known(name)?;
        }
        Some(Self { name: name.to_owned(), utf8 })
    }

    pub fn utf8() -> Self {
        Self { name: "UTF-8".into(), utf8: true }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn is_utf8(&self) -> bool {
        self.utf8
    }

    pub fn encode(&self, text: &str) -> Vec<u8> {
        if self.utf8 || text.is_ascii() && !self.name.to_ascii_uppercase().contains("KOI-7") {
            return text.as_bytes().to_vec();
        }
        system::encode(&self.name, text)
            .unwrap_or_else(|| text.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect())
    }

    pub fn decode(&self, bytes: &[u8]) -> String {
        if self.utf8 {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        system::decode(&self.name, bytes)
            .unwrap_or_else(|| bytes.iter().map(|&b| if b < 0x80 { b as char } else { '?' }).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_original_server() {
        // Room names as sent by FRNServerConsole r7348 for the shipped networks.cfg.
        for (cs, text, bytes) in [
            ("CP1251", "Привет", &b"\xcf\xf0\xe8\xe2\xe5\xf2"[..]),
            ("CP866", "Привет", b"\x8f\xe0\xa8\xa2\xa5\xe2"),
            ("ISO-8859-5", "Привет", b"\xbf\xe0\xd8\xd2\xd5\xe2"),
            ("KOI8-R", "Привет", b"\xf0\xd2\xc9\xd7\xc5\xd4"),
            ("KOI-7", "ПРИВЕТ(KOI7)", b"priwet(???7)"),
            ("WINDOWS-1252", "Mäßüöen", b"M\xe4\xdf\xfc\xf6en"),
            ("WINDOWS-1252", "Привет(S", b"??????(S"),
        ] {
            assert_eq!(Charset::new(cs).unwrap().encode(text), bytes, "{cs}");
        }
        assert_eq!(Charset::new("CP1251").unwrap().decode(b"\xcf\xf0"), "Пр");
    }
    /// Every single byte means the same on all systems.
    #[test]
    fn same_tables_everywhere() {
        for l in include_str!("charset/iconv.txt").lines() {
            let (name, t) = l.split_once(' ').unwrap();
            let c = Charset::new(name).unwrap_or_else(|| panic!("{name}"));
            let t = (0x80..0xA0u8).fold(t.to_owned(), |t, b| t.replace(&format!("\\u{{{b:x}}}"), &char::from(b).to_string()));
            let first = if name == "KOI-7" { 0x20 } else { 0x80 };
            for (b, want) in (first..=255u8).zip(t.chars()) {
                // Windows knows a few characters more.
                if want != '?' || b == b'?' {
                    assert_eq!(c.decode(&[b]), want.to_string(), "{name} {b:x}");
                    assert_eq!(c.encode(&want.to_string()), [b], "{name} {want}");
                }
            }
        }
    }
    #[test]
    fn rejects_unknown_and_options() {
        assert!(Charset::new("NOPE-1").is_none());
        assert!(Charset::new("CP1251//TRANSLIT").is_none());
        assert!(Charset::new("A\0B").is_none());
    }
    #[test]
    fn long_and_invalid_input_terminates() {
        let c = Charset::new("CP1251").unwrap();
        assert_eq!(c.encode(&"Я".repeat(5000)).len(), 5000);
        assert_eq!(c.decode(&[0x98; 700]).len(), 700);
    }
}
