//! Client protocol: handshake parsing, extension flags and list records.
use crate::{cause::Cause, config::Config};
use frn_common::{chan::{put_str, Args}, charset::Charset, id};

pub const LONG: usize = 325;
pub const SHORT: usize = 65;
pub const MAX_LINE: usize = 2300;
pub const MAX_TEXT: usize = 500;

pub const FMT_NOLIST: u32 = 1;
pub const FMT_COUNT: u32 = 2;
pub const FMT_DIFF: u32 = 3;
pub const SOUND_ACK: u32 = 0x4;
pub const UTF8: u32 = 0x8;
pub const SHORT_FRAMES: u32 = 0x10;
pub const NO_MESSAGES: u32 = 0x40;
pub const SPEAKER_INFO: u32 = 0x80;
pub const TEMP_MUTE_BLOCK: u32 = 0x100;
pub const NET_CHANGE_INFO: u32 = 0x200;
pub const MOVE_CLIENT: u32 = 0x400;
pub const CACHE_LIST: u32 = 0x800;
const KNOWN: u32 = 0xFDF;

/// Which of the requested extensions make sense together.
pub fn filter_flags(mut f: u32) -> u32 {
    if f & 3 == 0 {
        f &= NO_MESSAGES;
    }
    match f & (UTF8 | 3) {
        1 | 2 => f &= !(SPEAKER_INFO | NET_CHANGE_INFO | CACHE_LIST),
        3 => f = f & !(SPEAKER_INFO | NET_CHANGE_INFO | CACHE_LIST | 3) | FMT_NOLIST,
        _ => {}
    }
    let info = SPEAKER_INFO | CACHE_LIST;
    let cached = f & info == info && matches!(f & (UTF8 | 3), 9 | 10);
    f &= !info & KNOWN;
    if cached {
        f |= CACHE_LIST;
    }
    f
}

pub fn flag_text(f: u32) -> String {
    let mut v = Vec::new();
    for (bit, name) in [(UTF8, "UTF8"), (SOUND_ACK, "SoundAck")] {
        if f & bit != 0 {
            v.push(name.to_owned());
        }
    }
    if f & 3 != 0 {
        v.push(format!("ListFormat={}", ["FRN", "NOLIST", "COUNT", "DIFF"][(f & 3) as usize]));
    }
    for (bit, name) in [
        (SHORT_FRAMES, "ShortFrames"),
        (NO_MESSAGES, "NoMessagesFromServer"),
        (TEMP_MUTE_BLOCK, "TempMuteBlock"),
        (NET_CHANGE_INFO, "NetChangeInfo"),
        (MOVE_CLIENT, "MoveClient"),
        (CACHE_LIST, "CacheList"),
    ] {
        if f & bit != 0 {
            v.push(name.to_owned());
        }
    }
    v.join(" ")
}

/// The flags a client asks for, for the log.
pub fn asked_text(f: u32) -> String {
    let mut v = vec![["FRN", "NOLIST", "COUNT", "DIFF"][(f & 3) as usize]];
    v.retain(|n| *n != "FRN");
    for (bit, name) in [
        (UTF8, "UTF8"),
        (SOUND_ACK, "SoundAck"),
        (SHORT_FRAMES, "ShortFrames"),
        (NO_MESSAGES, "NoMessagesFromServer"),
        (SPEAKER_INFO, "SpeakerInfo"),
        (TEMP_MUTE_BLOCK, "TempMuteBlock"),
        (NET_CHANGE_INFO, "NetChangeInfo"),
        (MOVE_CLIENT, "MoveClient"),
        (CACHE_LIST, "CacheList"),
    ] {
        if f & bit != 0 {
            v.push(name);
        }
    }
    v.join(", ")
}

pub fn trim(b: &[u8]) -> &[u8] {
    let s = b.iter().position(|c| *c > 0x20).unwrap_or(b.len());
    let e = b.iter().rposition(|c| *c > 0x20).map_or(s, |i| i + 1);
    &b[s..e]
}

/// Parses `<A>x</A><B>y</B>`.
pub fn tags(mut s: &[u8]) -> Result<Vec<(&str, &[u8])>, Cause> {
    let bad = Cause::InvalidHandshake;
    let mut out: Vec<(&str, &[u8])> = Vec::new();
    loop {
        s = &s[s.iter().position(|c| *c > 0x20).unwrap_or(s.len())..];
        if s.is_empty() {
            return Ok(out);
        }
        let end = s.iter().position(|c| *c == b'>').ok_or(bad)?;
        let name = s[..end].strip_prefix(b"<").ok_or(bad)?;
        if name.is_empty() || name.len() > 16 || !name.iter().all(u8::is_ascii_alphanumeric) {
            return Err(bad);
        }
        let close = [b"</", name, b">"].concat();
        let body = &s[end + 1..];
        let n = body.windows(close.len()).position(|w| w == close).ok_or(bad)?;
        let value = &body[..n];
        if value.iter().any(|c| *c < 0x20 && *c != b'\t') {
            return Err(Cause::InvalidCharacters);
        }
        let name = std::str::from_utf8(name).map_err(|_| bad)?;
        if out.len() >= 64 || out.iter().any(|(k, _)| *k == name) {
            return Err(bad);
        }
        // Message text keeps its leading blanks.
        out.push((name, if name == "MS" { value } else { trim(value) }));
        s = &body[n + close.len()..];
    }
}

pub fn tag<'a>(t: &[(&str, &'a [u8])], k: &str) -> Option<&'a [u8]> {
    t.iter().find(|(n, _)| *n == k).map(|(_, v)| *v)
}

/// Appends `<K>value</K>`.
pub fn put_tag(o: &mut Vec<u8>, name: &str, value: impl AsRef<[u8]>) {
    o.extend(format!("<{name}>").bytes());
    // Text from people must not be able to begin or end a tag.
    o.extend(value.as_ref().iter().map(|b| match b {
        b'<' => b'(',
        b'>' => b')',
        b => *b,
    }));
    o.extend(format!("</{name}>").bytes());
}

/// A chat message; `kind` is `A` when sent to all and `P` when private.
pub fn chat_message(utf8: bool, sender: &str, text: &[u8], kind: &str) -> Vec<u8> {
    let marker = if utf8 { 0x85 } else { 0x04 };
    [&[marker], format!("3\r\n{sender}\r\n").as_bytes(), text, format!("\r\n{kind}\r\n").as_bytes()].concat()
}

/// What a client says about itself, as 8-bit text and as Unicode.
#[derive(Debug, Clone, Default)]
pub struct Profile {
    pub email: String,
    pub password: String,
    pub id: String,
    pub client_type: u8,
    pub unicode: bool,
    /// Callsign, band, country, city, description.
    pub ansi: [Vec<u8>; 5],
    pub text: [String; 5],
}

pub const ON: usize = 0;
pub const BC: usize = 1;
pub const NN: usize = 2;
pub const CT: usize = 3;
pub const DS: usize = 4;

impl Profile {
    /// Fills in the Unicode variant of an 8-bit client.
    pub fn decode(&mut self, cs: &Charset) {
        if !self.unicode {
            self.text = self.ansi.each_ref().map(|a| clean(&cs.decode(a)));
        }
    }

    pub fn record_v0(&self, status: u8, muted: bool, no_talk: bool) -> Vec<u8> {
        let mut o = Vec::with_capacity(200);
        put_tag(&mut o, "S", (status + if no_talk { 5 } else { 0 }).to_string());
        put_tag(&mut o, "M", if muted { "1" } else { "0" });
        put_tag(&mut o, "NN", &self.ansi[NN]);
        put_tag(&mut o, "CT", &self.ansi[CT]);
        put_tag(&mut o, "BC", &self.ansi[BC]);
        put_tag(&mut o, "CL", self.client_type.to_string());
        put_tag(&mut o, "ON", &self.ansi[ON]);
        put_tag(&mut o, "ID", &self.id);
        put_tag(&mut o, "DS", &self.ansi[DS]);
        o.extend(b"\r\n");
        o
    }

    pub fn flags_v1(&self, status: u8, muted: bool, no_talk: bool) -> u8 {
        status & 3
            | u8::from(no_talk) << 2
            | u8::from(muted) << 3
            | (self.client_type & 3) << 4
            | u8::from(self.unicode) << 7
    }

    /// Everything of a V1 record after the two flag digits, without CRLF.
    pub fn body_v1(&self) -> Vec<u8> {
        let mut o = Vec::with_capacity(160);
        for (t, v) in [
            (b'5', self.text[NN].as_str()),
            (b'6', &self.text[CT]),
            (b'3', &self.text[BC]),
            (b'2', &self.text[ON]),
            (b'8', &self.id),
            (b'4', &self.text[DS]),
        ] {
            o.push(t);
            put_str(&mut o, v.as_bytes());
        }
        o
    }

    /// A V1 record without CRLF.
    pub fn record_v1(&self, status: u8, muted: bool, no_talk: bool) -> Vec<u8> {
        let mut o = format!("{:02X}", self.flags_v1(status, muted, no_talk)).into_bytes();
        o.extend(self.body_v1());
        o
    }
}

/// Removes control characters that could break line based formats.
pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

#[derive(Debug, Clone)]
pub struct Hello {
    pub vx: i64,
    pub vx_text: String,
    pub flags: u32,
    pub net_ansi: Vec<u8>,
    pub net_text: Option<String>,
    pub profile: Profile,
}

#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// Close without a reply; the text explains it in the log.
    Close(Cause, String),
    /// Answer `BLOCK` with this first line; the second text is for the log.
    Block(String, String),
}

fn cut(b: &[u8], n: usize) -> &[u8] {
    &b[..b.len().min(n)]
}

/// The start of a received line, for log messages.
/// The beginning of a line for the log, without passwords.
pub fn excerpt(line: &[u8]) -> String {
    mask_password(&String::from_utf8_lossy(line)).chars().take(200).collect()
}

/// Hides everything secret in a handshake, even in a damaged one.
pub fn mask_password(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some((a, end)) = [("<PW>", "</PW>"), ("<U8TF>", "</U8TF>")]
        .iter()
        .filter_map(|(open, end)| Some((rest.find(open)? + open.len(), *end)))
        .min()
    {
        out.push_str(&rest[..a]);
        out.push_str("***");
        rest = rest[a..].find(end).map_or("", |b| &rest[a + b..]);
    }
    out.push_str(rest);
    frn_common::log::escape(&out)
}

pub fn parse_hello(line: &[u8], cfg: &Config) -> Result<Hello, Refusal> {
    use Refusal::*;
    let Some(rest) = line.strip_prefix(b"CT:") else {
        return Err(Close(Cause::InvalidHandshake, String::new()));
    };
    let t = tags(rest).map_err(|c| {
        let why = if c == Cause::InvalidCharacters { "Invalid characters" } else { "Duplicate tags" };
        Close(c, format!("Client connect error: {why}"))
    })?;
    let get = |k: &str, max: usize| tag(&t, k).map(|v| cut(v, max)).filter(|v| !v.is_empty());
    macro_rules! need {
        ($e:expr, $k:literal, $name:literal) => {
            match $e {
                Some(v) => v,
                None => {
                    let what = if tag(&t, $k).is_some() { "Empty" } else { "No" };
                    return Err(Close(Cause::InvalidHandshake, format!("{what} {} ({}) field", $k, $name)));
                }
            }
        };
    }
    let vx = need!(get("VX", 20), "VX", "Client version");
    let email = need!(get("EA", 64), "EA", "Email");
    // Clients on a backup server ask this way whether we are here; the rest
    // of the line is empty then.
    if email == b"@" {
        return Err(Block(cfg.server_version.to_string(), "Wrong value of EA (Email) field".into()));
    }
    let password = need!(get("PW", 100), "PW", "Password");
    let call = need!(get("ON", 50), "ON", "Callsign&OperatorName");
    let band = need!(get("BC", 36), "BC", "Band&Channel");
    let country = need!(get("NN", 64)
        .or(tag(&t, "NN").or(Some(cfg.default_country.as_bytes()).filter(|v| !v.is_empty())).map(|_| cfg.default_country.as_bytes())), "NN", "Country");
    let city = need!(get("CT", 64), "CT", "City&CityPart");
    let net = need!(get("NT", 32)
        .or(Some(cfg.default_network.as_bytes()).filter(|v| !v.is_empty())), "NT", "Network/room");
    let number = |v: &[u8]| std::str::from_utf8(v).ok()?.parse::<i64>().ok().filter(|n| *n >= 0);
    let Some(vx) = number(vx) else {
        let why = "Wrong value of ANSI VX [ClientVersion] field".into();
        return Err(Block(cfg.server_version.to_string(), why));
    };
    let vx_text = vx.to_string();
    let cef = match tag(&t, "CEF") {
        Some(v) => match number(v) {
            Some(n) => (n & 0xffff) as u32,
            None => {
                let why = format!("Wrong CEF [AlterFRN Client-Server extension Flags] field: {}", excerpt(v));
                return Err(Block(vx_text, why));
            }
        },
        None => 0,
    };
    let client_type = match band {
        b"Crosslink" => 0,
        b"PC Only" | b"Parrot" => 2,
        _ => 1,
    };
    let mut p = Profile {
        email: String::from_utf8_lossy(email).into_owned(),
        password: String::from_utf8_lossy(password).into_owned(),
        id: id::make_id(email),
        client_type,
        unicode: false,
        ansi: [call, band, country, city, get("DS", 70).unwrap_or(b"")].map(<[u8]>::to_vec),
        text: Default::default(),
    };
    let mut flags = filter_flags(cef);
    let mut net_text = None;
    if flags & UTF8 != 0 {
        let u = tag(&t, "U8TF").ok_or(Close(Cause::WrongUnicode, String::new()))?;
        match parse_u8tf(u, client_type).map_err(|c| Close(c, String::new()))? {
            Some([mail, pass, on, bc, ds, nn, ct, nt]) => {
                p.unicode = true;
                p.password = pass.unwrap_or_default();
                // The identity always comes from one place: both must agree.
                if mail.as_deref() != Some(p.email.as_str()) {
                    return Err(Close(Cause::WrongUnicode, String::new()));
                }
                let country = nn.filter(|s| !s.is_empty()).unwrap_or(cfg.default_country.clone());
                p.text = [on, bc, Some(country), ct, ds].map(Option::unwrap_or_default);
                net_text = nt.filter(|s| !s.is_empty());
            }
            None => flags = filter_flags(cef & !UTF8),
        }
    }
    Ok(Hello { vx, vx_text, flags, net_ansi: net.to_vec(), net_text, profile: p })
}

type Fields = [Option<String>; 8];

/// `None` when a mandatory field is missing (Unicode is then not granted).
fn parse_u8tf(b: &[u8], client_type: u8) -> Result<Option<Fields>, Cause> {
    let bad = Cause::WrongUnicode;
    const MAX: [usize; 8] = [64, 100, 50, 36, 70, 64, 64, 64];
    let mut a = Args(b);
    if a.byte() != Some(b'0' + client_type) {
        return Err(bad);
    }
    let mut f: Fields = Default::default();
    while let Some(t) = a.byte() {
        let i = usize::from(t.wrapping_sub(b'0'));
        let v = a.str().ok_or(bad)?;
        if v.chars().any(char::is_control) {
            return Err(Cause::InvalidCharacters);
        }
        if let Some(slot) = f.get_mut(i) {
            *slot = Some(v.chars().take(MAX[i]).collect());
        }
    }
    let full = [0, 1, 2, 3, 6].iter().all(|i| f[*i].as_ref().is_some_and(|s| !s.is_empty()));
    Ok(full.then_some(f))
}

pub fn packed_int(n: u64) -> String {
    if n < 0x80 {
        return format!("{n:02X}");
    }
    let h = format!("{n:X}");
    let h = if h.len() % 2 == 1 { format!("0{h}") } else { h };
    format!("{:02X}{h}", 0x80 + h.len() / 2)
}

pub fn read_packed_int(a: &mut Args) -> Option<u64> {
    let hex = |a: &mut Args| {
        let h = std::str::from_utf8(a.0.get(..2)?).ok()?;
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u64::from_str_radix(h, 16).ok()?;
        a.0 = &a.0[2..];
        Some(v)
    };
    let n = hex(a)?;
    if n < 0x80 {
        return Some(n);
    }
    if !(0x81..=0x86).contains(&n) {
        return None;
    }
    (0..n - 0x80).try_fold(0, |v, _| Some(v << 8 | hex(a)?))
}

/// One 40 ms block of encoded silence, as the original sends it.
pub const SILENCE: [u8; SHORT] = [
    0x20, 0x48, 0x17, 0xD6, 0x84, 0x02, 0x80, 0x24, 0x49, 0x92, 0x24, 0x89, 0x02, 0x80, 0x24, 0x49,
    0x92, 0x24, 0x89, 0x02, 0x80, 0x24, 0x49, 0x92, 0x24, 0x89, 0x02, 0x80, 0x24, 0x49, 0x92, 0x24,
    0x09, 0x82, 0x74, 0x61, 0x4D, 0x28, 0x00, 0x48, 0x92, 0x24, 0x49, 0x92, 0x28, 0x00, 0x48, 0x92,
    0x24, 0x49, 0x92, 0x28, 0x00, 0x48, 0x92, 0x24, 0x49, 0x92, 0x28, 0x00, 0x48, 0x92, 0x24, 0x49,
    0x92,
];

#[cfg(test)]
mod tests {
    use super::*;
    use frn_common::ini::Ini;
    fn cfg() -> Config {
        let t = "[Server]\nPresentServerPort=1\nServerOwnerEMail=a@b.c\n";
        Config::from_ini(&Ini::parse(t), "x".as_ref()).unwrap()
    }
    const BASE: &str = "CT:<VX>2010002</VX><EA>a@b.it</EA><PW>pass</PW><ON>AAA, Joe</ON><CL>2</CL><BC>433</BC><DS>desc</DS><NN>Italy</NN><CT>Rome - x</CT><NT>Room</NT>";
    #[test]
    fn flags_match_original() {
        // Requested -> granted before role checks, from the observed matrix.
        for (c, s) in [
            (1, 1), (2, 2), (3, 1), (4, 0), (7, 5), (0x40, 0x40), (0x81, 1), (0x89, 9), (0x209, 0x209),
            (0x809, 9), (0x889, 0x809), (0x88A, 0x80A), (0x88B, 0xB), (0x80B, 0xB), (0x1FFC, 0x40),
            (0x1FFF, 0x75F), (0x1FFD, 0xF5D), (0x1FFE, 0xF5E), (0x1FF7, 0x555), (0x1FF6, 0x556),
            (0x208, 0), (0x1000, 0),
        ] {
            assert_eq!(filter_flags(c), s, "{c:x}");
        }
    }
    #[test]
    fn asking_whether_we_are_here() {
        let probe = "CT:<VX>2014004</VX><EA>@</EA><PW></PW><ON></ON><CL>2</CL><BC>PC Only</BC><DS></DS><NN></NN><CT></CT><NT></NT>";
        assert!(matches!(parse_hello(probe.as_bytes(), &cfg()), Err(Refusal::Block(..))));
        assert!(parse_hello(BASE.replace("Italy", "").as_bytes(), &cfg()).is_ok());
        assert!(parse_hello(BASE.replace("<NN>Italy</NN>", "").as_bytes(), &cfg()).is_err());
    }
    #[test]
    fn hello_and_records() {
        let mut h = parse_hello(BASE.as_bytes(), &cfg()).unwrap();
        h.profile.decode(&Charset::new("WINDOWS-1252").unwrap());
        assert_eq!(h.profile.record_v0(0, true, true), b"<S>5</S><M>1</M><NN>Italy</NN><CT>Rome - x</CT><BC>433</BC><CL>1</CL><ON>AAA, Joe</ON><ID>ZOmjVQQM7kpRAa6FnqSGlA9J</ID><DS>desc</DS>\r\n");
        assert_eq!(h.profile.flags_v1(0, false, false), 0x10);
        assert_eq!(h.profile.body_v1(), b"505Italy608Rome - x303433208AAA, Joe818ZOmjVQQM7kpRAa6FnqSGlA9J404desc");
    }
    #[test]
    fn unicode_hello() {
        let l = format!("{BASE}<CEF>9</CEF><U8TF>1006a@b.it104pass209AAA, Jo\u{e9}303433404desc505Italy608Rome - x704Room</U8TF>");
        let h = parse_hello(l.as_bytes(), &cfg()).unwrap();
        assert_eq!((h.flags, h.profile.text[ON].as_str()), (9, "AAA, Jo\u{e9}"));
        // Unicode part claiming a different identity.
        let l = l.replace("1006a@b.it", "1006z@b.it");
        assert!(matches!(parse_hello(l.as_bytes(), &cfg()), Err(Refusal::Close(Cause::WrongUnicode, _))));
        assert!(parse_hello(format!("{BASE}<CEF>9</CEF>").as_bytes(), &cfg()).is_err());
    }
    #[test]
    fn refusals() {
        let e = |a: &str, b: &str| parse_hello(BASE.replace(a, b).as_bytes(), &cfg()).unwrap_err();
        assert_eq!(e("<PW>pass</PW>", ""), Refusal::Close(Cause::InvalidHandshake, "No PW (Password) field".into()));
        assert_eq!(e("<CL>2</CL>", "<EA>x</EA>"), Refusal::Close(Cause::InvalidHandshake, "Client connect error: Duplicate tags".into()));
        assert_eq!(e("AAA", "A\x01"), Refusal::Close(Cause::InvalidCharacters, "Client connect error: Invalid characters".into()));
        assert_eq!(e("2010002", "abc"), Refusal::Block("2014004".into(), "Wrong value of ANSI VX [ClientVersion] field".into()));
        assert_eq!(e("a@b.it", "@"), Refusal::Block("2014004".into(), "Wrong value of EA (Email) field".into()));
        assert!(tags(b"<A>x</B>").is_err() && tags(b"<A").is_err() && tags(b"x").is_err());
    }
    #[test]
    fn packed_ints() {
        for (n, s) in [(5, "05"), (200, "81C8"), (512, "820200")] {
            assert_eq!(packed_int(n), s);
            assert_eq!(read_packed_int(&mut Args(s.as_bytes())), Some(n));
        }
        assert_eq!(read_packed_int(&mut Args(b"88FFFFFFFFFFFFFFFF")), None);
    }
}
