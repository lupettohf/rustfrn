//! People and lists as sent by the server.
use frn_common::{chan::{put_str, Args}, charset::Charset, id::is_valid_id, log::escape};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Person {
    pub callsign: String,
    pub city: String,
    pub band: String,
    pub description: String,
    pub country: String,
    pub id: String,
    pub client_type: u8,
    pub status: u8,
    pub muted: bool,
    pub listen_only: bool,
}

impl Person {
    pub fn log_fields(&self, d: char) -> String {
        if self.id.is_empty() {
            return format!("{d} {d} {d} {d} {d} -");
        }
        [&self.callsign, &self.city, &self.band, &self.description, &self.country, &self.id]
            .map(String::as_str)
            .join(&format!("{d} "))
    }
    pub fn status_code(&self) -> &'static str {
        ["AV", "NA", "AB", "AB"][usize::from(self.status & 3)]
    }
}

/// An entry of the administrative lists.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub who: Person,
    /// Creator of a mute or block.
    pub by: String,
    pub expires: Option<i64>,
    /// E-mail address in the access list.
    pub email: String,
    pub marked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Insert(usize, Person),
    Delete(usize, usize),
    Replace(usize, Person),
    Flags(usize, u8),
}

/// Value of `<K>...</K>`, tolerant about anything around it.
pub fn tag<'a>(line: &'a [u8], k: &str) -> Option<&'a [u8]> {
    let find = |h: &[u8], n: &str| h.windows(n.len()).position(|w| w == n.as_bytes());
    let a = find(line, &format!("<{k}>"))? + k.len() + 2;
    let b = find(&line[a..], &format!("</{k}>"))?;
    Some(&line[a..a + b])
}

pub fn person_v0(line: &[u8], cs: &Charset) -> Person {
    let t = |k| tag(line, k).map(|v| clean(&cs.decode(v))).unwrap_or_default();
    let n = |k| tag(line, k).and_then(|v| std::str::from_utf8(v).ok()?.trim().parse::<u8>().ok());
    let s = n("S").unwrap_or(0);
    Person {
        callsign: t("ON"),
        city: t("CT"),
        band: t("BC"),
        description: t("DS"),
        country: t("NN"),
        id: t("ID"),
        client_type: n("CL").or(n("CM")).unwrap_or(1),
        status: s % 5,
        listen_only: s >= 5,
        muted: n("M") == Some(1),
    }
}

/// Text from other people must not carry terminal control sequences.
pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

fn set_flags(p: &mut Person, f: u8) {
    p.status = f & 3;
    p.listen_only = f & 4 != 0;
    p.muted = f & 8 != 0;
    p.client_type = f >> 4 & 3;
}
fn hex2(b: &[u8]) -> Option<u8> {
    let s = std::str::from_utf8(b.get(..2)?).ok()?;
    s.bytes().all(|c| c.is_ascii_hexdigit()).then(|| u8::from_str_radix(s, 16).ok())?
}

fn person_fields(b: &[u8]) -> Option<(Person, Item)> {
    let (mut p, mut it) = (Person::default(), Item::default());
    let mut a = Args(b);
    while let Some(t) = a.byte() {
        let v = clean(&String::from_utf8_lossy(a.bytes()?));
        match t {
            b'0' => it.email = v,
            b'2' => p.callsign = v,
            b'3' => p.band = v,
            b'4' => p.description = v,
            b'5' => p.country = v,
            b'6' => p.city = v,
            b'8' => p.id = v,
            b'9' => it.by = v,
            b'B' => it.expires = v.parse().ok(),
            _ => {}
        }
    }
    Some((p, it))
}

pub fn person_v1(line: &[u8]) -> Option<Person> {
    let f = hex2(line)?;
    let (mut p, _) = person_fields(&line[2..])?;
    set_flags(&mut p, f);
    Some(p)
}

/// The inverse of `person_v1`, for the command channel.
pub fn encode_v1(p: &Person) -> Vec<u8> {
    let f = p.status & 3 | u8::from(p.listen_only) << 2 | u8::from(p.muted) << 3 | (p.client_type & 3) << 4;
    let mut o = format!("{f:02X}").into_bytes();
    for (t, v) in [
        (b'5', &p.country),
        (b'6', &p.city),
        (b'3', &p.band),
        (b'2', &p.callsign),
        (b'8', &p.id),
        (b'4', &p.description),
    ] {
        o.push(t);
        put_str(&mut o, v.as_bytes());
    }
    o
}

pub fn edit(line: &[u8]) -> Option<Edit> {
    let (hi, lo) = (hex2(line)?, hex2(line.get(2..)?)?);
    let at = usize::from(u16::from_be_bytes([hi, lo]));
    let rest = line.get(5..)?;
    Some(match line[4] {
        b'+' => Edit::Insert(at, person_v1(rest)?),
        b'=' => Edit::Replace(at, person_v1(rest)?),
        b'-' => Edit::Delete(at, std::str::from_utf8(rest).ok()?.trim().parse().ok()?),
        b'*' if rest.len() == 2 => Edit::Flags(at, hex2(rest)?),
        _ => return None,
    })
}

/// More entries than this mean a broken or hostile server.
pub const MAX_ITEMS: usize = 10_000;

/// Applies one edit; false when it does not fit the list.
pub fn apply(list: &mut Vec<Person>, e: Edit) -> bool {
    match e {
        Edit::Insert(i, p) if i <= list.len() && list.len() < MAX_ITEMS => list.insert(i, p),
        Edit::Replace(i, p) if i < list.len() => list[i] = p,
        Edit::Delete(i, n) if i.checked_add(n).is_some_and(|e| e <= list.len()) => drop(list.drain(i..i + n)),
        Edit::Flags(i, f) if i < list.len() => set_flags(&mut list[i], f),
        _ => return false,
    }
    true
}

pub fn item_v0(line: &[u8], cs: &Charset, rights: bool) -> Item {
    let mut who = person_v0(line, cs);
    let ai = tag(line, "AI").map(|v| clean(&cs.decode(v))).unwrap_or_default();
    let email = if rights { std::mem::take(&mut who.id) } else { String::new() };
    Item {
        who,
        // In the access list this field is inverted: 0 means marked.
        marked: rights && ai == "0",
        by: if rights { String::new() } else { ai },
        expires: tag(line, "RT").and_then(|v| std::str::from_utf8(v).ok()?.parse().ok()),
        email,
    }
}

pub fn item_v1(line: &[u8], rights: bool) -> Option<Item> {
    let second = *line.get(1)?;
    let (who, mut it) = person_fields(&line[2..])?;
    it.who = who;
    if rights {
        it.marked = second == b'0';
    } else {
        it.who.client_type = second.wrapping_sub(b'0') & 3;
    }
    Some(it)
}

/// IDs whose voice is not played: one per line.
pub fn load_ids(path: &std::path::Path) -> std::io::Result<Vec<String>> {
    let t = std::fs::read(path)?;
    Ok(String::from_utf8_lossy(&t)
        .lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}').to_owned())
        .filter(|l| is_valid_id(l.as_bytes()))
        .collect())
}

pub fn shown(b: &[u8]) -> String {
    escape(&String::from_utf8_lossy(&b[..b.len().min(200)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    const L: &[u8] = b"90505Italy60DRome - Center30C433500 #88.520EGWCALL, Andrea818ZOmjVQQM7kpRAa6FnqSGlA9J41BFRNclient: alterfrn.ucoz.ru";
    #[test]
    fn records() {
        let p = person_v1(L).unwrap();
        assert_eq!((p.client_type, p.callsign.as_str(), p.muted), (1, "GWCALL, Andrea", false));
        assert_eq!(person_v1(&encode_v1(&p)).unwrap(), p);
        let v0 = b"<S>5</S><M>1</M><NN>Italy</NN><CT>Roma</CT><BC>433</BC><CL>2</CL><ON>A\xe8</ON><ID>x</ID><DS></DS>";
        let p = person_v0(v0, &Charset::new("CP1252").unwrap());
        assert_eq!((p.callsign.as_str(), p.listen_only, p.status, p.muted), ("A\u{e8}", true, 0, true));
        assert_eq!(Person::default().log_fields(';'), "; ; ; ; ; -");
        assert!(person_v1(b"zz").is_none() && person_v1(b"105FF").is_none());
    }
    #[test]
    fn edits() {
        let mut l = vec![Person::default(), Person::default()];
        for e in ["0000*81", "0001+80505Italy203EEE", "0000=81505Italy203DDD", "0001-1"] {
            assert!(apply(&mut l, edit(e.as_bytes()).unwrap()), "{e}");
        }
        assert_eq!((l.len(), l[0].callsign.as_str(), l[0].status), (2, "DDD", 1));
        assert!(!apply(&mut l, edit(b"0001-9").unwrap()));
        assert!(edit(b"0000*1").is_none() && edit(b"00").is_none());
    }
    #[test]
    fn admin_items() {
        let i = item_v1(b"01908OOO, Joe505Italy608Rome - x303433208AAA, Joe818ZOmjVQQM7kpRAa6FnqSGlA9JC0A1798398265B0A1798398325", false).unwrap();
        assert_eq!((i.by.as_str(), i.expires), ("OOO, Joe", Some(1_798_398_325)));
        let i = item_v0(b"<AI>1</AI><NN></NN><CT></CT><BC></BC><ON></ON><ID>n@b.it</ID>", &Charset::utf8(), true);
        assert_eq!((i.email.as_str(), i.marked), ("n@b.it", false));
    }
}
