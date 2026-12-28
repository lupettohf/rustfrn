//! `intflags.cfg`: per-client behaviour switches set by the operator.
use frn_common::id;
use std::collections::HashMap;

pub const NO_SERVER_MESSAGES: u8 = 0x01;
pub const NO_SERVER_SOUNDS: u8 = 0x02;
pub const IGNORE_SOUNDS: u8 = 0x04;
pub const IGNORE_MESSAGES: u8 = 0x08;
pub const AGGREGATE_LIST: u8 = 0x10;
pub const NO_LIST: u8 = 0x20;

/// (keyword, characters that must match, mask), in lookup order.
const KEYWORDS: [(&str, usize, u8); 10] = [
    ("IGNORECLIENTMESSAGES", 13, 0x08),
    ("IGNORECLIENTSOUNDS", 13, 0x04),
    ("IGNORECLIENTDATA", 13, 0x0C),
    ("NOSERVERMESSAGES", 9, 0x01),
    ("NOSERVERSOUNDS", 9, 0x02),
    ("NOSERVERDATA", 9, 0x03),
    ("AGGREGATELIST", 2, 0x10),
    ("NOLIST", 3, 0x20),
    ("DUMMY", 2, 0x0F),
    ("SVX", 2, 0x21),
];
pub const NAMES: [&str; 8] = [
    "IGNORECLIENTMESSAGES",
    "IGNORECLIENTSOUNDS",
    "NOSERVERMESSAGES",
    "NOSERVERSOUNDS",
    "AGGREGATELIST",
    "NOLIST",
    "DUMMY",
    "SVX",
];

/// Parses a flag list into (bits to set, bits to clear).
pub fn parse_flags(s: &str) -> Option<(u8, u8)> {
    let up = s.to_ascii_uppercase();
    let (mut set, mut clear, mut any) = (0, 0, false);
    for w in up.split(|c: char| !(c.is_ascii_alphanumeric() || c == '!')).filter(|w| !w.is_empty()) {
        let (neg, w) = w.strip_prefix('!').map_or((false, w), |w| (true, w));
        let hit = KEYWORDS.iter().find(|(k, min, _)| w.len() >= *min && w[..*min] == k[..*min])?;
        *(if neg { &mut clear } else { &mut set }) |= hit.2;
        any = true;
    }
    any.then_some((set & !clear, clear))
}

pub fn flag_names(flags: u8) -> Vec<&'static str> {
    [
        (NO_SERVER_MESSAGES, "NOSERVERMESSAGES"),
        (NO_SERVER_SOUNDS, "NOSERVERSOUNDS"),
        (IGNORE_SOUNDS, "IGNORECLIENTSOUNDS"),
        (IGNORE_MESSAGES, "IGNORECLIENTMESSAGES"),
        (AGGREGATE_LIST, "AGGREGATELIST"),
        (NO_LIST, "NOLIST"),
    ]
    .into_iter()
    .filter(|(m, _)| flags & m != 0)
    .map(|(_, n)| n)
    .collect()
}

#[derive(Debug, Default, Clone)]
pub struct IntFlags {
    room: HashMap<(String, String), u8>,
    server: HashMap<String, u8>,
}

impl IntFlags {
    /// `find_room` returns the canonical name of a room.
    pub fn parse(text: &str, find_room: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let (out, errors) = Self::parse_usable(text, find_room);
        errors.into_iter().next().map_or(Ok(out), Err)
    }

    /// Takes the lines that are right and tells what is wrong with the others.
    pub fn parse_usable(text: &str, find_room: impl Fn(&str) -> Option<String>) -> (Self, Vec<String>) {
        let mut out = Self::default();
        let mut errors = Vec::new();
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            if let Err(e) = out.line(line, &find_room) {
                errors.push(format!("line {}: {e}", i + 1));
            }
        }
        (out, errors)
    }

    fn line(&mut self, line: &str, find_room: impl Fn(&str) -> Option<String>) -> Result<(), String> {
        let (who, rest) = line.split_once(char::is_whitespace).ok_or("Invalid line format")?;
        let (net, rest) = take_name(rest.trim_start()).ok_or("Invalid line format")?;
        let flags = rest.split(['#', ';']).next().unwrap_or("");
        let (set, _) = parse_flags(flags).ok_or("Invalid flag(s)")?;
        let id = if id::is_valid_id(who.as_bytes()) { who.into() } else { id::make_id(who.as_bytes()) };
        if net == "*" {
            self.server.insert(id, set);
        } else {
            let room = find_room(&net).ok_or_else(|| format!("Unknown network: {net}"))?;
            self.room.insert((room, id), set);
        }
        Ok(())
    }

    pub fn get(&self, room: &str, id: &str) -> u8 {
        let key = (room.to_owned(), id.to_owned());
        self.room.get(&key).or_else(|| self.server.get(id)).copied().unwrap_or(0)
    }
}

/// The lines of the file: client, room and flags.
pub fn entries(text: &str) -> Vec<(String, String, String)> {
    text.lines().filter_map(entry).collect()
}
fn entry(line: &str) -> Option<(String, String, String)> {
    let line = line.trim_start_matches('\u{feff}').trim();
    if line.starts_with(['#', ';']) {
        return None;
    }
    let (who, rest) = line.split_once(char::is_whitespace)?;
    let (net, rest) = take_name(rest.trim_start())?;
    Some((who.into(), net, rest.split(['#', ';']).next().unwrap_or("").trim().into()))
}

/// Sets the flags of a client in a room; empty flags remove the entry.
pub fn change(text: &str, client: &str, room: &str, flags: &str) -> String {
    let id_of = |w: &str| if id::is_valid_id(w.as_bytes()) { w.to_owned() } else { id::make_id(w.as_bytes()) };
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !entry(l).is_some_and(|(w, n, _)| id_of(&w) == client && n.to_lowercase() == room.to_lowercase()))
        .map(str::to_owned)
        .collect();
    if !flags.is_empty() {
        let quoted = room.replace('"', "\"\"");
        lines.push(if room == "*" { format!("{client} * {flags}") } else { format!("{client} \"{quoted}\" {flags}") });
    }
    lines.iter().flat_map(|l| [l.as_str(), "\n"]).collect()
}

/// Removes everything about a room. The name `*` stands for the whole server,
/// also when a room is called that.
pub fn without_room(text: &str, room: &str) -> String {
    if room == "*" {
        return text.to_owned();
    }
    let keep = |l: &&str| !entry(l).is_some_and(|(_, n, _)| n.to_lowercase() == room.to_lowercase());
    text.lines().filter(keep).flat_map(|l| [l, "\n"]).collect()
}

fn take_name(s: &str) -> Option<(String, &str)> {
    let Some(q) = s.strip_prefix('"') else {
        return s.split_once(char::is_whitespace).map(|(n, r)| (n.to_owned(), r));
    };
    let mut name = String::new();
    let mut it = q.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c != '"' {
            name.push(c);
        } else if it.peek().is_some_and(|(_, n)| *n == '"') {
            name.push('"');
            it.next();
        } else {
            return (name.len() <= 128).then(|| (name, &q[i + 1..]));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn documented_examples() {
        let rooms = |n: &str| ["TheRoom", "My network name"].iter().find(|r| **r == n).map(|r| (*r).into());
        let f = IntFlags::parse(
            "# x\n stm32@pochta.ru\t\t*\t\tNOLIST,NOSERVERMESSAGES\n\
             o@g.com TheRoom AGGREGATELIST,NOSERVERMESSAGES # c\n\
             o@g.com * NOLIST\nsvx@y.ru \"My network name\" NOLIST\n",
            rooms,
        )
        .unwrap();
        let id = |m: &str| id::make_id(m.as_bytes());
        assert_eq!(f.get("TheRoom", &id("stm32@pochta.ru")), 0x21);
        assert_eq!(f.get("TheRoom", &id("o@g.com")), 0x11);
        assert_eq!(f.get("Other", &id("o@g.com")), 0x20);
        assert_eq!(f.get("My network name", &id("svx@y.ru")), 0x20);
        assert_eq!(IntFlags::parse("\na@b.c Nope NOLIST", rooms).unwrap_err(), "line 2: Unknown network: Nope");
    }
    #[test]
    fn one_bad_line_does_not_spoil_the_rest() {
        let id = id::make_id(b"a@b.c");
        let t = "a@b.c Gone SVX\na@b.c * NOLIST\nx\n# c\n";
        let (f, e) = IntFlags::parse_usable(t, |_| None);
        assert_eq!((f.get("R", &id), e.len()), (0x20, 2));
        assert_eq!(without_room(t, "gone"), "a@b.c * NOLIST\nx\n# c\n");
    }
    #[test]
    fn editing() {
        let id = id::make_id(b"a@b.c");
        let t = change("# x\na@b.c \"My \"\"Net\"\"\" SVX # why\n", &id, "*", "NOLIST");
        assert_eq!(entries(&t).len(), 2);
        let t = change(&t, &id, "My \"Net\"", "SVX,NOLIST");
        assert_eq!(entries(&t)[1], (id.clone(), "My \"Net\"".into(), "SVX,NOLIST".into()));
        assert_eq!(change(&change(&t, &id, "*", ""), &id, "my \"net\"", ""), "# x\n");
    }
    #[test]
    fn abbreviations() {
        assert_eq!(parse_flags("NOLIST,NOSERVERS,AGG").unwrap().0, 0x32);
        assert_eq!(parse_flags("SVX !NOLIST").unwrap(), (0x01, 0x20));
        assert!(parse_flags("NOPE").is_none() && parse_flags(" ,").is_none());
    }
}
