//! iconv.
use std::ffi::CString;

pub fn known(name: &str) -> Option<()> {
    Converter::open(name, "UTF-8")?;
    Converter::open("UTF-8", name)?;
    Some(())
}

pub fn encode(name: &str, text: &str) -> Option<Vec<u8>> {
    Some(Converter::open(name, "UTF-8")?.convert(text.as_bytes(), |rest| {
        // Input is valid UTF-8, so drop one whole character.
        rest.iter().skip(1).take_while(|b| **b & 0xC0 == 0x80).count() + 1
    }))
}

pub fn decode(name: &str, bytes: &[u8]) -> Option<String> {
    Some(String::from_utf8_lossy(&Converter::open("UTF-8", name)?.convert(bytes, |_| 1)).into_owned())
}

struct Converter(libc::iconv_t);

impl Converter {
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
        // Some charsets, such as CP1255, hold back a letter that an accent
        // might follow.
        let (mut outp, mut outleft) = (buf.as_mut_ptr().cast::<libc::c_char>(), buf.len());
        let none = std::ptr::null_mut();
        // SAFETY: without input iconv only stores what it has kept.
        unsafe { libc::iconv(self.0, none, std::ptr::null_mut(), &mut outp, &mut outleft) };
        out.extend_from_slice(&buf[..buf.len() - outleft]);
        out
    }
}

impl Drop for Converter {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from a successful iconv_open.
        unsafe { libc::iconv_close(self.0) };
    }
}
