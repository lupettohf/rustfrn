//! Persistent moderation data: admins, mutes, blocks, rights, modes, notices
//! and owner. Same file names and record layouts as the original server.
use frn_common::{charset::Charset, id};
use std::path::Path;

pub const HEADER: &str =
    "# This file was created automatically.\r\n# DO NOT EDIT !!!!\r\n#\r\n\r\n";
pub const MAX_NOTICE: usize = 500;

/// Profile of a person as last seen, in both encodings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Person {
    pub country: String,
    pub city: String,
    pub band: String,
    pub callsign: String,
    pub client_type: u8,
    /// Whether the text came from a Unicode capable client.
    pub unicode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sanction {
    pub room: String,
    pub id: String,
    pub who: Person,
    pub created: i64,
    pub by_call: String,
    pub by_unicode: bool,
    pub by_role: u8,
    pub by_id: String,
    /// Seconds, `None` when permanent.
    pub duration: Option<i64>,
}

impl Sanction {
    pub fn expired(&self, now: i64) -> bool {
        self.duration.is_some_and(|d| self.created.saturating_add(d) < now)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admin {
    pub room: String,
    pub id: String,
    pub who: Person,
    pub created: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Right {
    pub room: String,
    pub marked: bool,
    pub email: String,
    pub who: Person,
    pub created: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mode {
    pub room: String,
    pub conn_listed_only: bool,
    pub talk_marked_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub room: String,
    pub text: String,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02X}")).collect()
}
fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// How a room's 8-bit text is stored; rooms without a charset use UTF-8.
pub trait Rooms {
    /// Canonical name of a room, or `None` if it is not configured.
    fn canonical(&self, name: &str) -> Option<String>;
    fn charset(&self, name: &str) -> Charset;
}

/// Reads both text variants, preferring the lossless UTF-8 one.
fn text(a: &str, u: &str, cs: &Charset) -> Option<String> {
    let (a, u) = (unhex(a)?, unhex(u)?);
    Some(if u.is_empty() { cs.decode(&a) } else { String::from_utf8(u).ok()? })
}
fn both(s: &str, unicode: bool, cs: &Charset) -> (String, String) {
    // UTF-8 is also written when the 8-bit charset cannot represent the text.
    let a = cs.encode(s);
    let keep = unicode || cs.decode(&a) != s;
    (hex(&a), if keep { hex(s.as_bytes()) } else { String::new() })
}
fn full_id(s: &str) -> Option<String> {
    match s.len() {
        24 if id::is_valid_id(s.as_bytes()) => Some(s.into()),
        22 if s.is_ascii() => Some(id::complete(s)),
        _ => None,
    }
}
fn time(s: &str) -> Option<i64> {
    if let Some(u) = s.strip_prefix('u') {
        return u.parse().ok();
    }
    // Legacy 17 digit form YYYYMMDDhhmmsszzz, local time.
    if s.len() != 17 || !s.is_ascii() {
        return None;
    }
    let t = chrono::NaiveDateTime::parse_from_str(&s[..14], "%Y%m%d%H%M%S").ok()?;
    t.and_local_timezone(chrono::Local).earliest().map(|t| t.timestamp())
}
fn ctype(s: &str) -> Option<u8> {
    matches!(s, "0" | "1" | "2").then(|| s.as_bytes()[0] - b'0')
}

pub trait Record: Sized {
    fn parse(f: &[&str], rooms: &dyn Rooms) -> Option<Self>;
    fn format(&self, rooms: &dyn Rooms) -> Option<String>;
}

impl Record for Sanction {
    fn parse(f: &[&str], rooms: &dyn Rooms) -> Option<Self> {
        if f.len() < 17 {
            return None;
        }
        let room = rooms.canonical(f[0])?;
        let cs = rooms.charset(&room);
        Some(Self {
            id: full_id(f[1])?,
            by_call: text(f[2], f[9], &cs)?,
            by_unicode: !f[9].is_empty(),
            who: Person {
                country: text(f[3], f[10], &cs)?,
                city: text(f[4], f[11], &cs)?,
                band: text(f[5], f[12], &cs)?,
                callsign: text(f[6], f[13], &cs)?,
                client_type: ctype(f[7])?,
                unicode: !f[13].is_empty(),
            },
            created: time(f[8])?,
            by_role: f[14].parse().ok().filter(|r| *r <= 3).unwrap_or(0),
            by_id: full_id(f[15]).unwrap_or_default(),
            duration: if f[16].is_empty() { None } else { Some(f[16].parse().ok()?) },
            room,
        })
    }
    fn format(&self, rooms: &dyn Rooms) -> Option<String> {
        let cs = rooms.charset(&self.room);
        let p = &self.who;
        let b = both(&self.by_call, self.by_unicode, &cs);
        let t = [&p.country, &p.city, &p.band, &p.callsign].map(|s| both(s, p.unicode, &cs));
        Some(format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|u{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.room, self.id, b.0, t[0].0, t[1].0, t[2].0, t[3].0, p.client_type, self.created,
            b.1, t[0].1, t[1].1, t[2].1, t[3].1, self.by_role, self.by_id,
            self.duration.map(|d| d.to_string()).unwrap_or_default()
        ))
    }
}

/// Fields shared by admins and rights: a-texts, type, time, u-texts.
fn parse_person(f: &[&str], cs: &Charset) -> Option<(Person, i64)> {
    if f.len() < 10 {
        return None;
    }
    let p = Person {
        country: text(f[0], f[6], cs)?,
        city: text(f[1], f[7], cs)?,
        band: text(f[2], f[8], cs)?,
        callsign: text(f[3], f[9], cs)?,
        client_type: ctype(f[4])?,
        unicode: !f[9].is_empty(),
    };
    Some((p, time(f[5])?))
}
fn format_person(p: &Person, created: i64, cs: &Charset) -> String {
    let t = [&p.country, &p.city, &p.band, &p.callsign].map(|s| both(s, p.unicode, cs));
    format!(
        "{}|{}|{}|{}|{}|u{created}|{}|{}|{}|{}",
        t[0].0, t[1].0, t[2].0, t[3].0, p.client_type, t[0].1, t[1].1, t[2].1, t[3].1
    )
}

impl Record for Admin {
    fn parse(f: &[&str], rooms: &dyn Rooms) -> Option<Self> {
        let room = rooms.canonical(f.first()?)?;
        let id = full_id(f.get(1)?)?;
        let (who, created) = parse_person(&f[2..], &rooms.charset(&room))?;
        Some(Self { room, id, who, created })
    }
    fn format(&self, rooms: &dyn Rooms) -> Option<String> {
        let tail = format_person(&self.who, self.created, &rooms.charset(&self.room));
        Some(format!("{}|{}|{tail}", self.room, self.id))
    }
}

impl Record for Right {
    fn parse(f: &[&str], rooms: &dyn Rooms) -> Option<Self> {
        let room = rooms.canonical(f.first()?)?;
        let marked = match *f.get(1)? {
            "1" => true,
            "0" | "" => false,
            _ => return None,
        };
        let email = String::from_utf8(unhex(f.get(2)?)?).ok().filter(|e| !e.is_empty())?;
        let (who, created) = parse_person(&f[3..], &rooms.charset(&room))?;
        Some(Self { room, marked, email, who, created })
    }
    fn format(&self, rooms: &dyn Rooms) -> Option<String> {
        let tail = format_person(&self.who, self.created, &rooms.charset(&self.room));
        // The original writes one extra separator here.
        Some(format!(
            "{}|{}|{}|{tail}|",
            self.room,
            u8::from(self.marked),
            hex(self.email.as_bytes())
        ))
    }
}

impl Record for Mode {
    fn parse(f: &[&str], rooms: &dyn Rooms) -> Option<Self> {
        let room = rooms.canonical(f.first()?)?;
        let m = Self {
            room,
            conn_listed_only: *f.get(1)? == "1",
            talk_marked_only: *f.get(2)? == "1",
        };
        (m.conn_listed_only || m.talk_marked_only).then_some(m)
    }
    fn format(&self, _: &dyn Rooms) -> Option<String> {
        (self.conn_listed_only || self.talk_marked_only).then(|| {
            format!("{}|{}|{}", self.room, u8::from(self.conn_listed_only), u8::from(self.talk_marked_only))
        })
    }
}

impl Record for Notice {
    fn parse(f: &[&str], rooms: &dyn Rooms) -> Option<Self> {
        let room = rooms.canonical(f.first()?)?;
        let t = text(f.get(1)?, f.get(2).unwrap_or(&""), &rooms.charset(&room))?;
        (!t.is_empty()).then_some(Self { room, text: t })
    }
    fn format(&self, rooms: &dyn Rooms) -> Option<String> {
        let t = truncate(&self.text, MAX_NOTICE);
        Some(format!("{}|{}|{}", self.room, hex(&rooms.charset(&self.room).encode(t)), hex(t.as_bytes())))
    }
}

/// Cuts to at most `max` bytes on a character boundary.
pub fn truncate(s: &str, max: usize) -> &str {
    let mut n = s.len().min(max);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

/// Returns the records and whether any line had to be dropped.
/// Reads a file that somebody else may have named: only ordinary ones, and
/// not without limit.
pub fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let m = std::fs::metadata(path)?;
    if !m.is_file() || m.len() > 64 << 20 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a file of this kind"));
    }
    std::fs::read(path)
}

pub fn load<R: Record>(path: &Path, rooms: &dyn Rooms) -> std::io::Result<(Vec<R>, bool)> {
    let data = read(path)?;
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
    let (mut out, mut dropped) = (Vec::new(), false);
    for line in data.split(|b| *b == b'\n') {
        let rec = std::str::from_utf8(line).map(str::trim);
        if matches!(rec, Ok(l) if l.is_empty() || l.starts_with(['#', ';'])) {
            continue;
        }
        match rec.ok().and_then(|l| R::parse(&l.split('|').collect::<Vec<_>>(), rooms)) {
            Some(r) => out.push(r),
            None => dropped = true,
        }
    }
    Ok((out, dropped))
}

pub fn render<R: Record>(recs: &[R], rooms: &dyn Rooms) -> Vec<u8> {
    let mut t = String::from(HEADER);
    for l in recs.iter().filter_map(|r| r.format(rooms)) {
        t.push_str(&l);
        t.push_str("\r\n");
    }
    t.into_bytes()
}

pub fn load_owner(path: &Path, cs: &Charset) -> Option<(String, bool)> {
    let t = std::fs::read_to_string(path).ok()?;
    let line = t.lines().find_map(|l| l.trim().strip_prefix("CALLSIGN|"))?;
    let mut f = line.split('|');
    let (a, u) = (f.next()?, f.next().unwrap_or("").trim());
    Some((text(a, u, cs)?, !u.is_empty()))
}
pub fn render_owner(call: &str, unicode: bool, cs: &Charset) -> Vec<u8> {
    let (a, u) = both(call, unicode, cs);
    format!("{HEADER}CALLSIGN|{a}|{u}\r\n").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fake;
    impl Rooms for Fake {
        fn canonical(&self, n: &str) -> Option<String> {
            ["Room", "R2", "R3"].iter().find(|r| r.eq_ignore_ascii_case(n)).map(|r| (*r).into())
        }
        fn charset(&self, _: &str) -> Charset {
            Charset::new("WINDOWS-1252").unwrap()
        }
    }
    fn round<R: Record>(line: &str) -> String {
        R::parse(&line.split('|').collect::<Vec<_>>(), &Fake).expect(line).format(&Fake).unwrap()
    }
    #[test]
    fn captured_records_round_trip() {
        for l in [
            "Room|ZOmjVQQM7kpRAa6FnqSGlA9J||4974616C79|526F6D65202D2078|343333|4141412C204A6F65|1|u1798397144||||||3|zt7UK//uahB6aI4PdPsJNwBQ|3600",
            "R3|bQg7UCZIXl+o5Q4P5sobhQo4||||||2|u1798398095||||||3|4gcY/jQ5gB7c+dT2UoSPYQYG|",
        ] {
            assert_eq!(round::<Sanction>(l), l);
        }
        let l = "Room|bQg7UCZIXl+o5Q4P5sobhQo4|4974616C79|526F6D65202D2078|343333|4242422C204A6F65|1|u1798397142||||";
        assert_eq!(round::<Admin>(l), l);
        let l = "Room|1|6140622E6974|4974616C79|526F6D65202D2078|343333|4141412C204A6F65|1|u1798397146|||||";
        assert_eq!(round::<Right>(l), l);
        assert_eq!(round::<Mode>("r2|0|1"), "R2|0|1");
        let l = "Room|6369616F2061207475747469|6369616F2061207475747469";
        assert_eq!(round::<Notice>(l), l);
    }
    #[test]
    fn bad_records_are_dropped() {
        let p = |l: &str| Sanction::parse(&l.split('|').collect::<Vec<_>>(), &Fake).is_none();
        assert!(p("Room|x"));
        assert!(p("Nope|bQg7UCZIXl+o5Q4P5sobhQo4||||||2|u1||||||3||"));
        assert!(p("Room|bQg7UCZIXl+o5Q4P5sobhQo5||||||2|u1||||||3||"));
        assert!(p("Room|bQg7UCZIXl+o5Q4P5sobhQo4|é1|||||2|u1||||||3||"));
    }
    #[test]
    fn unrepresentable_text_is_not_lost() {
        let n = Notice { room: "Room".into(), text: "Привет".into() };
        let l = n.format(&Fake).unwrap();
        assert_eq!(Notice::parse(&l.split('|').collect::<Vec<_>>(), &Fake).unwrap(), n);
        assert_eq!(truncate("aЯ", 2), "a");
    }
}
