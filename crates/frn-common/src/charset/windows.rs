//! Code pages. The names are those of iconv.
use windows_sys::Win32::Globalization::{
    IsDBCSLeadByteEx, IsValidCodePage, MultiByteToWideChar, WideCharToMultiByte, MB_ERR_INVALID_CHARS, WC_NO_BEST_FIT_CHARS,
};

/// Russian seven-bit code, from `@` on; Windows does not have it.
const KOI7: &str = "юабцдефгхийклмнопярстужвьызшэщчъЮАБЦДЕФГХИЙКЛМНОПЯРСТУЖВЬЫЗШЭЩЧ";

#[derive(Clone, Copy, PartialEq)]
enum Code {
    Koi7,
    Page(u32),
}

fn code(name: &str) -> Option<Code> {
    let n = name.to_ascii_uppercase().replace('_', "-");
    let iso = |t: &str| t.parse::<u32>().ok().filter(|n| (1..=15).contains(n)).map(|n| 28_590 + n);
    let page = match n.as_str() {
        "KOI-7" => return Some(Code::Koi7),
        "KOI8-R" | "KOI8R" => 20_866,
        "KOI8-U" | "KOI8U" => 21_866,
        "ASCII" | "US-ASCII" => 20_127,
        "LATIN1" => 28_591,
        "SHIFT-JIS" | "SHIFTJIS" | "SJIS" => 932,
        "GBK" | "GB2312" | "EUC-CN" => 936,
        "EUC-KR" | "UHC" => 949,
        "BIG5" => 950,
        "TIS-620" => 874,
        _ => ["ISO-8859-", "ISO8859-"].iter().find_map(|p| iso(n.strip_prefix(p)?)).or_else(|| {
            let d = ["WINDOWS-", "CP", "IBM"].iter().find_map(|p| n.strip_prefix(p)).unwrap_or(&n);
            // Code pages beyond need more than one byte before a character.
            d.parse().ok().filter(|p| (37..=1258).contains(p))
        })?,
    };
    // SAFETY: only asks.
    (unsafe { IsValidCodePage(page) } != 0).then_some(Code::Page(page))
}

pub fn known(name: &str) -> Option<()> {
    code(name).map(drop)
}

pub fn encode(name: &str, text: &str) -> Option<Vec<u8>> {
    let c = code(name)?;
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        match c {
            Code::Koi7 => out.push(match (ch, KOI7.chars().position(|k| k == ch)) {
                (_, Some(i)) => 0x40 + i as u8,
                ('¤', _) => b'$',
                ('$', _) | ('@'.., _) => b'?',
                _ => ch as u8,
            }),
            Code::Page(_) if ch.is_ascii() => out.push(ch as u8),
            Code::Page(p) => {
                let (mut w, mut b, mut lost) = ([0u16; 2], [0u8; 4], 0);
                let w = ch.encode_utf16(&mut w);
                // SAFETY: the lengths are those of the buffers.
                let n = unsafe {
                    let (from, to) = (w.as_ptr(), b.as_mut_ptr());
                    WideCharToMultiByte(p, WC_NO_BEST_FIT_CHARS, from, w.len() as i32, to, 4, std::ptr::null(), &mut lost)
                };
                if n < 1 || lost != 0 { out.push(b'?') } else { out.extend(&b[..n as usize]) }
            }
        }
    }
    Some(out)
}

pub fn decode(name: &str, bytes: &[u8]) -> Option<String> {
    let c = code(name)?;
    let mut out = String::with_capacity(bytes.len() * 2);
    let mut rest = bytes;
    while let Some(&b) = rest.first() {
        let mut n = 1;
        match c {
            Code::Koi7 => out.push(match b {
                b'$' => '¤',
                0x40..=0x7E => KOI7.chars().nth(usize::from(b - 0x40)).unwrap_or('?'),
                0..=0x7E => b as char,
                _ => '?',
            }),
            Code::Page(_) if b < 0x80 => out.push(b as char),
            Code::Page(p) => {
                // SAFETY: only asks.
                n = if unsafe { IsDBCSLeadByteEx(p, b) } != 0 { 2 } else { 1 };
                let ch = rest.get(..n).and_then(|s| wide(p, s));
                if ch.is_none() {
                    n = 1;
                }
                out.push(ch.unwrap_or('?'));
            }
        }
        rest = &rest[n..];
    }
    Some(out)
}

fn wide(page: u32, s: &[u8]) -> Option<char> {
    let mut w = [0u16; 4];
    // SAFETY: the lengths are those of the buffers.
    let n = unsafe { MultiByteToWideChar(page, MB_ERR_INVALID_CHARS, s.as_ptr(), s.len() as i32, w.as_mut_ptr(), 4) };
    let c = char::decode_utf16(w[..n.max(0) as usize].iter().copied()).next()?.ok()?;
    // Windows turns bytes without a meaning into control characters or into
    // some of the private ones.
    let none = page < 28_000 && ('\u{80}'..'\u{A0}').contains(&c) || ('\u{E000}'..'\u{F900}').contains(&c);
    (!none).then_some(c)
}
