//! AlterFRN client identifiers: base64(md5(text)) without padding (22 chars)
//! followed by two check characters derived from a CRC-16.
use base64::{engine::general_purpose::STANDARD, Engine};
use md5::{Digest, Md5};

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
pub const ID_LEN: usize = 24;

/// CRC-16 (reflected, polynomial 0xA001) with a caller supplied start value.
pub fn crc16(init: u16, data: &[u8]) -> u16 {
    data.iter().fold(init, |mut crc, &b| {
        crc ^= u16::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xA001 } else { 0 };
        }
        crc
    })
}

fn check_chars(body: &[u8]) -> [u8; 2] {
    let crc = crc16(0xADB9, body);
    [B64[usize::from((crc >> 8) & 0x3f)], B64[usize::from(crc & 0x3f)]]
}

pub fn make_id(source: &[u8]) -> String {
    let mut out = STANDARD.encode(Md5::digest(source));
    out.truncate(22);
    let c = check_chars(out.as_bytes());
    out.push(c[0] as char);
    out.push(c[1] as char);
    out
}

/// Adds the check characters to a bare 22-character identifier.
pub fn complete(body: &str) -> String {
    let c = check_chars(body.as_bytes());
    format!("{body}{}{}", c[0] as char, c[1] as char)
}

pub fn is_valid_id(id: &[u8]) -> bool {
    id.len() == ID_LEN && check_chars(&id[..22]) == id[22..]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_original_server() {
        // Captured from FRNServerConsole r7348.
        for (mail, id) in [
            ("a@b.it", "ZOmjVQQM7kpRAa6FnqSGlA9J"),
            ("b@b.it", "bQg7UCZIXl+o5Q4P5sobhQo4"),
            ("a0@b.it", "HeutF9wQCVhj9BBLVmqM6A1i"),
            ("a1@b.it", "BuptbWCvXY5l/q99LplhWAuO"),
        ] {
            assert_eq!(make_id(mail.as_bytes()), id);
            assert!(is_valid_id(id.as_bytes()));
        }
        assert!(!is_valid_id(b"ZOmjVQQM7kpRAa6FnqSGlA9K"));
        assert!(!is_valid_id(b"short"));
    }
}
