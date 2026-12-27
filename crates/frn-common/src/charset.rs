//! Conversion between UTF-8 and the "ANSI" charsets FRN uses on the wire.
//! Backed by the C library's iconv, like the original programs, so the same
//! charset names are accepted.
use std::ffi::CString;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Charset {
    name: String,
    utf8: bool,
}

struct Iconv(libc::iconv_t);

impl Iconv {
    fn open(to: &str, from: &str) -> Option<Self> {
        let (to, from) = (CString::new(to).ok()?, CString::new(from).ok()?);
        // SAFETY: both arguments are valid NUL-terminated strings.
        let cd = unsafe { libc::iconv_open(to.as_ptr(), from.as_ptr()) };
        (cd as isize != -1).then_some(Self(cd))
    }

    /// Converts `input`, calling `skip` for undecodable input; `skip` returns
    /// how many input bytes to drop and one '?' is emitted in their place.
    fn convert(&self, mut input: &[u8], skip: impl Fn(&[u8]) -> usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len() * 2 + 8);
        let mut buf = [0u8; 256];
        while !input.is_empty() {
            let mut inp = input.as_ptr() as *mut libc::c_char;
            let mut inleft = input.len();
            let mut outp = buf.as_mut_ptr() as *mut libc::c_char;
            let mut outleft = buf.len();
            // SAFETY: the pointers and lengths describe live buffers, and iconv
            // never writes to the input buffer.
            let r = unsafe { libc::iconv(self.0, &mut inp, &mut inleft, &mut outp, &mut outleft) };
            let err = std::io::Error::last_os_error().raw_os_error();
            out.extend_from_slice(&buf[..buf.len() - outleft]);
            input = &input[input.len() - inleft..];
            if r == usize::MAX && err != Some(libc::E2BIG) {
                let n = skip(input).clamp(1, input.len().max(1));
                input = &input[n.min(input.len())..];
                out.push(b'?');
            }
        }
        out
    }
}

impl Drop for Iconv {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from a successful iconv_open.
        unsafe { libc::iconv_close(self.0) };
    }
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
            Iconv::open(name, "UTF-8")?;
            Iconv::open("UTF-8", name)?;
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
        match Iconv::open(&self.name, "UTF-8") {
            Some(cd) => cd.convert(text.as_bytes(), |rest| {
                // Input is valid UTF-8, so drop one whole character.
                rest.iter().skip(1).take_while(|b| **b & 0xC0 == 0x80).count() + 1
            }),
            None => text.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect(),
        }
    }

    pub fn decode(&self, bytes: &[u8]) -> String {
        if self.utf8 {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        match Iconv::open("UTF-8", &self.name) {
            Some(cd) => String::from_utf8_lossy(&cd.convert(bytes, |_| 1)).into_owned(),
            None => bytes.iter().map(|&b| if b < 0x80 { b as char } else { '?' }).collect(),
        }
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
