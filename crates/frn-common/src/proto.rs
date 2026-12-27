//! Pieces of the FRN protocol that every client needs.
use crate::chan::put_str;

pub mod flag {
    pub const DIFF: u32 = 3;
    pub const NOLIST: u32 = 1;
    pub const COUNT: u32 = 2;
    pub const SOUND_ACK: u32 = 4;
    pub const UTF8: u32 = 8;
    pub const SHORT_FRAMES: u32 = 0x10;
    pub const NO_MESSAGES: u32 = 0x40;
    pub const TEMP_MUTE: u32 = 0x100;
    pub const NET_CHANGE: u32 = 0x200;
    pub const MOVE_CLIENT: u32 = 0x400;
    pub const CACHE: u32 = 0x800;
}

/// Value of `<K>...</K>`, tolerant about anything around it.
pub fn tag<'a>(line: &'a [u8], k: &str) -> Option<&'a [u8]> {
    let find = |h: &[u8], n: &str| h.windows(n.len()).position(|w| w == n.as_bytes());
    let a = find(line, &format!("<{k}>"))? + k.len() + 2;
    let b = find(&line[a..], &format!("</{k}>"))?;
    Some(&line[a..a + b])
}

/// Text from other people must not carry terminal control sequences.
pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

/// Two hexadecimal digits.
pub fn hex2(b: &[u8]) -> Option<u8> {
    let s = std::str::from_utf8(b.get(..2)?).ok()?;
    s.bytes().all(|c| c.is_ascii_hexdigit()).then(|| u8::from_str_radix(s, 16).ok())?
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Fields as (tag, text, most characters), in the charset of old servers.
pub fn push_fields(o: &mut Vec<u8>, encode: impl Fn(&str) -> Vec<u8>, f: &[(&str, &str, usize)]) {
    for (k, v, max) in f {
        o.extend(format!("<{k}>").bytes());
        o.extend(encode(&cut(v, *max)));
        o.extend(format!("</{k}>").bytes());
    }
}
/// Fields as (digit, text, most characters) in UTF-8; empty ones are left out.
pub fn push_tlv(o: &mut Vec<u8>, f: &[(u8, &str, usize)]) {
    for (t, v, max) in f.iter().filter(|f| !f.1.is_empty()) {
        o.push(*t);
        put_str(o, cut(v, *max).as_bytes());
    }
}

/// What a client says about itself at login.
pub struct Hello<'a> {
    pub version: &'a str,
    pub email: &'a str,
    pub password: &'a str,
    pub callsign: &'a str,
    /// 0 crosslink, 1 gateway, 2 PC only.
    pub client_type: u8,
    pub band: &'a str,
    pub description: &'a str,
    pub country: &'a str,
    pub city: &'a str,
    pub network: &'a str,
    pub build: Option<&'a str>,
    pub flags: u32,
}

impl Hello<'_> {
    pub fn encode(&self, encode: impl Fn(&str) -> Vec<u8>) -> Vec<u8> {
        let kind = self.client_type.to_string();
        let mut o = format!("CT:<VX>{}</VX>", self.version).into_bytes();
        push_fields(&mut o, encode, &[
            ("EA", self.email, 100),
            ("PW", self.password, 100),
            ("ON", self.callsign, 37),
            ("CL", &kind, 1),
            ("BC", self.band, 22),
            ("DS", self.description, 50),
            ("NN", self.country, 64),
            ("CT", self.city, 43),
            ("NT", self.network, 20),
        ]);
        if let Some(b) = self.build {
            o.extend(format!("<AVR>{b}</AVR>").bytes());
        }
        // The server derives the type from the band and compares it with this digit.
        let digit = match self.band {
            "Crosslink" => 0,
            "PC Only" | "Parrot" => 2,
            _ => 1,
        };
        o.extend(format!("<CEF>{}</CEF><U8TF>{digit}", self.flags).bytes());
        push_tlv(&mut o, &[
            (b'0', self.email, 100),
            (b'1', self.password, 100),
            (b'2', self.callsign, 50),
            (b'3', self.band, 36),
        ]);
        // Always present, even if empty: servers of this family need all fields.
        o.push(b'4');
        put_str(&mut o, cut(self.description, 70).as_bytes());
        push_tlv(&mut o, &[(b'5', self.country, 64), (b'6', self.city, 63)]);
        o.push(b'7');
        put_str(&mut o, cut(self.network, 32).as_bytes());
        o.extend(b"</U8TF>\r\n");
        o
    }
}

/// Old servers check a value computed from the one they send.
pub fn wants_answer(server_version: i64) -> bool {
    server_version < 2_012_000 || (2_012_001..=2_013_999).contains(&server_version) && server_version != 2_013_002
}

/// Answer to the challenge of old servers.
pub fn kp_answer(kp: &[u8]) -> Option<String> {
    let n = |i: usize| std::str::from_utf8(kp.get(i..i + 2)?).ok()?.parse::<u32>().ok();
    let (a, b, c) = (n(0)?, n(2)?, n(4)?);
    let s = format!("{:05}", (a + 2) * (b + 1) + (c + 4) * (c + 7)).into_bytes();
    Some([3, 0, 2, 4, 1].iter().map(|i| s[*i] as char).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn challenge() {
        assert_eq!(kp_answer(b"123456").unwrap(), "70204");
        assert!(kp_answer(b"12x").is_none());
    }
}
