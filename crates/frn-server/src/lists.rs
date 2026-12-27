//! What the server tells clients about who is in the room and about its
//! moderation data: building, comparing and encoding those lists.
use crate::{
    conn::Cid,
    hub::{want, Client, Hub, Room, ADMIN, PARROT_CID, USER},
    intflags,
    proto::*,
    store::{Admin, Person, Right, Sanction},
};
use bytes::Bytes;
use frn_common::{chan::put_str, charset::Charset};
use std::{collections::HashSet, time::{Duration, Instant}};

/// Stands for everybody else in aggregated lists; a constant of the original.
pub const AGGREGATE_ID: &str = "I7WN7xG0VyfTNRcCUV+GrwTC";

/// One person in a room's list, encoded for both record formats.
#[derive(Clone, PartialEq)]
pub struct Entry {
    pub cid: Cid,
    pub flags: u8,
    pub v0: Vec<u8>,
    pub v1: Vec<u8>,
}

impl Hub {
    fn build_list(&self, room: &Room) -> Vec<Entry> {
        let mut members: Vec<&Client> = self.members(room.id).collect();
        members.sort_by(|a, b| {
            let key = |c: &Client| (c.p.client_type, [NN, CT, ON, BC].map(|i| c.p.ansi[i].clone()), c.cid);
            key(a).cmp(&key(b))
        });
        let mut list = Vec::with_capacity(members.len() + 1);
        if let Some(p) = &room.parrot {
            let muted = self.is_muted(&room.cfg.name, &p.profile.id);
            let prof = p.profile();
            list.push(Entry {
                cid: PARROT_CID,
                flags: prof.flags_v1(0, muted, false),
                v0: prof.record_v0(0, muted, false),
                v1: prof.body_v1(),
            });
        }
        list.extend(members.into_iter().map(|c| {
            let muted = self.is_muted(&room.cfg.name, &c.p.id);
            let no_talk = !self.may_talk(room, c);
            Entry {
                cid: c.cid,
                flags: c.p.flags_v1(c.status, muted, no_talk),
                v0: c.p.record_v0(c.status, muted, no_talk),
                v1: c.p.body_v1(),
            }
        }));
        list
    }

    /// 1-based list position, as used in front of audio; 0 for nobody.
    pub fn index_for(room: &Room, viewer: &Client, who: Option<Cid>) -> [u8; 2] {
        let n = match who {
            None => 0,
            Some(w) if viewer.aggregated() => 1 + u16::from(w == viewer.cid),
            Some(w) => room
                .list
                .iter()
                .position(|e| e.cid == w)
                .and_then(|p| u16::try_from(p + 1).ok())
                .unwrap_or(0),
        };
        n.to_be_bytes()
    }

    /// Sends the client list to newcomers, and to everybody after a change.
    pub fn send_lists(&mut self, i: usize) {
        let id = self.rooms[i].id;
        let new_viewer = self.members(id).any(|c| !c.list_synced);
        let now = Instant::now();
        if !self.rooms[i].dirty && !new_viewer || now < self.rooms[i].list_after {
            return;
        }
        let new = self.build_list(&self.rooms[i]);
        let old = std::mem::replace(&mut self.rooms[i].list, new);
        let changed = std::mem::take(&mut self.rooms[i].dirty) && old != self.rooms[i].list;
        let room = &self.rooms[i];
        let speaker = room.speaker.as_ref().map(|s| s.cid);
        let n = room.list.len();
        let v0_body: Bytes = room.list.iter().flat_map(|e| e.v0.iter().copied()).collect::<Vec<_>>().into();
        let (steps, diff) = diff_ops(&old, &room.list);
        // A list for everybody grows with the square of the room: send it less
        // often then, for about 2 MB per second at most.
        let cost = (v0_body.len() * n) as u64;
        self.rooms[i].list_after = now + Duration::from_micros(cost / 2).min(Duration::from_secs(5));
        let room = &self.rooms[i];
        for c in self.clients.values_mut().filter(|c| c.room == id && c.online()) {
            let fresh = !std::mem::replace(&mut c.list_synced, true);
            if !fresh && !changed {
                continue;
            }
            if c.int_flags & intflags::NO_LIST != 0 {
                if fresh && c.format() == 0 {
                    c.send(&b"\x03\x00\x000\r\n"[..]);
                }
                continue;
            }
            let [hi, lo] = Self::index_for(room, c, speaker);
            let mut o = Vec::new();
            match c.format() {
                0 if c.aggregated() => {
                    o.extend([3, hi, lo]);
                    o.extend(b"2\r\n");
                    o.extend(aggregate_record(n.saturating_sub(1)));
                    o.extend(room.list.iter().filter(|e| e.cid == c.cid).flat_map(|e| e.v0.iter()));
                }
                0 => {
                    o.extend([3, hi, lo]);
                    o.extend(format!("{n}\r\n").bytes());
                    c.send(o);
                    // The same for everybody, so it is shared instead of copied.
                    c.send(v0_body.clone());
                    continue;
                }
                FMT_COUNT => {
                    o.push(0x82);
                    o.extend(format!("{n}\r\n").bytes());
                }
                FMT_DIFF if fresh => {
                    o.extend([0x83, hi, lo]);
                    o.extend(format!("{n}\r\n").bytes());
                    room.list.iter().for_each(|e| push_v1(&mut o, e));
                }
                FMT_DIFF => {
                    o.extend([0x84, hi, lo]);
                    o.extend(format!("{steps:06}\r\n").bytes());
                    o.extend(&diff);
                }
                _ => continue,
            }
            c.send(o);
        }
    }

    /// Sends the moderation lists that clients are still waiting for.
    pub fn send_admin_lists(&mut self) {
        let waiting: Vec<Cid> =
            self.clients.values().filter(|c| c.want & !want::NETS != 0 && c.online()).map(|c| c.cid).collect();
        for cid in waiting {
            let c = &self.clients[&cid];
            let Some(i) = self.ri(c.room) else { continue };
            let o = self.admin_lists(c, &self.rooms[i]);
            if !o.is_empty() {
                c.send(o);
            }
            if let Some(c) = self.clients.get_mut(&cid) {
                c.want &= want::NETS;
            }
        }
    }

    /// The moderation lists a client wants and may see.
    fn admin_lists(&self, c: &Client, room: &Room) -> Vec<u8> {
        let allowed = match c.role {
            USER => 0,
            ADMIN => want::BLOCKS | want::MUTES,
            _ => want::ALL & !want::NETS,
        };
        let wanted = |list: u8| c.want & allowed & list != 0;
        let utf8 = c.has(UTF8);
        let marker = |ansi: u8, unicode: u8| if utf8 { unicode } else { ansi };
        let (name, cs) = (&room.cfg.name, &room.cs);
        let mut o = Vec::new();
        if wanted(want::BLOCKS) {
            let items = self.blocks.iter().filter(|s| s.room == *name);
            push_items(&mut o, marker(8, 0x86), items.map(|s| sanction_item(s, utf8, cs)));
        }
        if wanted(want::MUTES) {
            let items = self.mutes.iter().filter(|s| s.room == *name);
            push_items(&mut o, marker(9, 0x87), items.map(|s| sanction_item(s, utf8, cs)));
        }
        if wanted(want::ADMINS) {
            let items = self.admins.iter().filter(|a| a.room == *name);
            push_items(&mut o, marker(6, 0x88), items.map(|a| admin_item(a, utf8, cs)));
        }
        if wanted(want::MODES) {
            o.push(0x0A);
            o.extend(format!("2\r\n{}\r\n{}\r\n", u8::from(room.conn_only), u8::from(room.talk_only)).bytes());
        }
        if wanted(want::RIGHTS) {
            let items = self.rights.iter().filter(|r| r.room == *name);
            push_items(&mut o, marker(7, 0x8B), items.map(|r| right_item(r, utf8, cs)));
        }
        if wanted(want::NOTICE) {
            // An empty notice always goes out in the old form.
            let unicode = utf8 && !room.notice.is_empty();
            o.push(if unicode { 0x8A } else { 0x0B });
            o.extend(b"1\r\n");
            o.extend(if unicode { room.notice.clone().into_bytes() } else { cs.encode(&room.notice) });
            o.extend(b"\r\n");
        }
        o
    }
}

fn push_v1(o: &mut Vec<u8>, e: &Entry) {
    o.extend(format!("{:02X}", e.flags).bytes());
    o.extend(&e.v1);
    o.extend(b"\r\n");
}

/// Edit steps from one list to the next: (count, encoded operations).
fn diff_ops(old: &[Entry], new: &[Entry]) -> (usize, Vec<u8>) {
    let keep: HashSet<Cid> = new.iter().map(|e| e.cid).collect();
    let (mut n, mut o) = (0, Vec::new());
    let mut cur: Vec<&Entry> = Vec::with_capacity(old.len());
    // Deletions, joined into runs.
    let mut i = 0;
    while i < old.len() {
        if keep.contains(&old[i].cid) {
            cur.push(&old[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < old.len() && !keep.contains(&old[i].cid) {
            i += 1;
        }
        o.extend(format!("{:04X}-{}\r\n", cur.len(), i - start).bytes());
        n += 1;
    }
    let mut it = cur.into_iter().peekable();
    for (pos, e) in new.iter().enumerate() {
        match it.peek() {
            Some(c) if c.cid == e.cid => {
                if c.v1 != e.v1 {
                    o.extend(format!("{pos:04X}=").bytes());
                    push_v1(&mut o, e);
                    n += 1;
                } else if c.flags != e.flags {
                    o.extend(format!("{pos:04X}*{:02X}\r\n", e.flags).bytes());
                    n += 1;
                }
                it.next();
            }
            _ => {
                o.extend(format!("{pos:04X}+").bytes());
                push_v1(&mut o, e);
                n += 1;
            }
        }
    }
    (n, o)
}

fn aggregate_record(others: usize) -> Vec<u8> {
    format!(
        "<S>0</S><M>0</M><NN>Server</NN><CT>Ser - ver</CT><BC>Aggregate</BC><CL>1</CL><ON>All others</ON><ID>{AGGREGATE_ID}</ID><DS>Count: {others}</DS>\r\n"
    )
    .into_bytes()
}

fn push_items(o: &mut Vec<u8>, marker: u8, items: impl Iterator<Item = Vec<u8>>) {
    let items: Vec<_> = items.collect();
    o.push(marker);
    o.extend(format!("{}\r\n", items.len()).bytes());
    items.iter().for_each(|i| o.extend(i));
}

fn packed_fields(o: &mut Vec<u8>, f: &[(u8, &str)]) {
    for (t, v) in f {
        o.push(*t);
        put_str(o, v.as_bytes());
    }
}

fn person_v0(o: &mut Vec<u8>, p: &Person, cs: &Charset, with_type: bool) {
    put_tag(o, "NN", cs.encode(&p.country));
    put_tag(o, "CT", cs.encode(&p.city));
    put_tag(o, "BC", cs.encode(&p.band));
    if with_type {
        put_tag(o, "CM", p.client_type.to_string());
    }
    put_tag(o, "ON", cs.encode(&p.callsign));
}

fn sanction_item(s: &Sanction, utf8: bool, cs: &Charset) -> Vec<u8> {
    let p = &s.who;
    let end = s.duration.map(|d| s.created.saturating_add(d));
    let mut o = Vec::new();
    if utf8 {
        o.extend(format!("{}{}", u8::from(p.unicode), p.client_type).bytes());
        o.push(b'9');
        put_str(&mut o, &cs.encode(&s.by_call));
        if p.unicode && s.by_unicode {
            packed_fields(&mut o, &[(b'A', &s.by_call)]);
        }
        packed_fields(&mut o, &[
            (b'5', &p.country),
            (b'6', &p.city),
            (b'3', &p.band),
            (b'2', &p.callsign),
            (b'8', &s.id),
            (b'C', &s.created.to_string()),
        ]);
        if let Some(t) = end {
            packed_fields(&mut o, &[(b'B', &t.to_string())]);
        }
    } else {
        put_tag(&mut o, "AI", cs.encode(&s.by_call));
        person_v0(&mut o, p, cs, true);
        put_tag(&mut o, "ID", &s.id);
        if let Some(t) = end {
            put_tag(&mut o, "RT", t.to_string());
        }
    }
    o.extend(b"\r\n");
    o
}

fn admin_item(a: &Admin, utf8: bool, cs: &Charset) -> Vec<u8> {
    let p = &a.who;
    let mut o = Vec::new();
    if utf8 {
        o.extend(format!("{}{}", u8::from(p.unicode), p.client_type).bytes());
        packed_fields(&mut o, &[
            (b'5', &p.country),
            (b'6', &p.city),
            (b'3', &p.band),
            (b'2', &p.callsign),
            (b'8', &a.id),
            (b'C', &a.created.to_string()),
        ]);
    } else {
        person_v0(&mut o, p, cs, true);
        put_tag(&mut o, "ID", &a.id);
    }
    o.extend(b"\r\n");
    o
}

fn right_item(r: &Right, utf8: bool, cs: &Charset) -> Vec<u8> {
    let p = &r.who;
    // On the wire 1 means "not marked".
    let unmarked = u8::from(!r.marked);
    let mut o = Vec::new();
    if utf8 {
        o.extend(format!("{}{unmarked}", u8::from(p.unicode)).bytes());
        packed_fields(&mut o, &[
            (b'5', &p.country),
            (b'6', &p.city),
            (b'3', &p.band),
            (b'2', &p.callsign),
            (b'0', &r.email),
            (b'C', &r.created.to_string()),
        ]);
    } else {
        put_tag(&mut o, "AI", unmarked.to_string());
        person_v0(&mut o, p, cs, false);
        put_tag(&mut o, "ID", &r.email);
    }
    o.extend(b"\r\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::slice::from_ref;

    fn e(cid: Cid, flags: u8, v: &str) -> Entry {
        Entry { cid, flags, v0: vec![], v1: v.into() }
    }
    #[test]
    fn list_differences() {
        let d = |a: &[Entry], b: &[Entry]| {
            let (n, o) = diff_ops(a, b);
            (n, String::from_utf8(o).unwrap())
        };
        let (a, b, c) = (e(1, 0x20, "a"), e(2, 0x10, "b"), e(3, 0x10, "c"));
        assert_eq!(d(from_ref(&a), &[a.clone(), b.clone()]), (1, "0001+10b\r\n".into()));
        assert_eq!(d(&[a.clone(), b.clone(), c.clone()], from_ref(&a)), (1, "0001-2\r\n".into()));
        assert_eq!(d(&[a.clone(), b.clone()], &[e(1, 0x92, "a"), b.clone()]), (1, "0000*92\r\n".into()));
        assert_eq!(d(&[b.clone(), c.clone()], &[a, e(3, 0x10, "C")]).1, "0000-1\r\n0000+20a\r\n0001=10C\r\n");
    }
}
