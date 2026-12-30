//! Browsers with the web page open that listen to the station and talk through
//! it. What they say goes to the room, and to the radio like everybody else's
//! voice there.
use crate::{
    core::{Core, Event},
    dsp::{to_i16, Block, BLOCK},
};
use frn_web::{json, mpsc, Frame, Stream, Value};
use std::sync::mpsc::SyncSender;

/// Blocks waiting for a browser. One that is slower misses some.
const WAITING: usize = 50;

#[derive(Default)]
pub struct Browsers {
    list: Vec<Browser>,
    last: u64,
}
struct Browser {
    id: u64,
    out: mpsc::Sender<Vec<u8>>,
    replies: mpsc::UnboundedSender<String>,
    listens: bool,
    /// Number of its last request to talk, which the answers repeat: a late
    /// one must not end the next.
    turn: u32,
}

impl Browsers {
    pub fn join(&mut self, tx: SyncSender<Event>) -> Stream {
        self.last += 1;
        let id = self.last;
        let (out, output) = mpsc::channel(WAITING);
        let (tell, replies) = mpsc::unbounded_channel();
        self.list.push(Browser { id, out, replies: tell, listens: false, turn: 0 });
        // Lost when the client is overloaded; a talker whose end gets lost is
        // stopped by the silence that follows.
        let input = move |f| drop(tx.try_send(Event::Call(Box::new(move |c: &mut Core| c.browser_says(id, f)))));
        Stream { input: Box::new(input), output, replies }
    }
    fn get(&mut self, id: u64) -> Option<&mut Browser> {
        self.list.iter_mut().find(|b| b.id == id)
    }
    pub fn has(&self, id: u64) -> bool {
        self.list.iter().any(|b| b.id == id && !b.out.is_closed())
    }
    /// Lets all browsers hear a block, except the one it comes from.
    pub fn hear(&mut self, b: &Block, from: Option<u64>) {
        self.list.retain(|b| !b.out.is_closed());
        let mut to = self.list.iter().filter(|b| b.listens && Some(b.id) != from).peekable();
        if to.peek().is_none() {
            return;
        }
        let data: Vec<u8> = b.iter().flat_map(|x| to_i16(*x).to_le_bytes()).collect();
        to.for_each(|b| drop(b.out.try_send(data.clone())));
    }
    /// Tells a browser about its transmission: `wait`, `on` or `off`.
    pub fn tell(&mut self, id: u64, talk: &str, why: Option<&str>) {
        if let Some(b) = self.get(id) {
            let v: Value = json!({ "talk": talk, "turn": b.turn, "why": why });
            let _ = b.replies.send(v.to_string());
        }
    }
}

/// 40 ms of sound: 16 bits, 8 kHz, low byte first.
fn block(data: &[u8]) -> Option<Block> {
    if data.len() != 2 * BLOCK {
        return None;
    }
    Some(std::array::from_fn(|i| f32::from(i16::from_le_bytes([data[2 * i], data[2 * i + 1]]))))
}

impl Core {
    fn browser_says(&mut self, id: u64, f: Frame) {
        match f {
            Frame::Data(d) => {
                if let Some(b) = block(&d) {
                    self.browser_sound(id, b);
                }
            }
            Frame::Text(t) => match t.as_str() {
                "listen" | "deaf" => {
                    if let Some(b) = self.browsers.get(id) {
                        b.listens = t == "listen";
                    }
                }
                "end" => self.browser_end(id),
                t => {
                    let Some(turn) = t.strip_prefix("talk ").and_then(|n| n.parse().ok()) else { return };
                    if let Some(b) = self.browsers.get(id) {
                        b.turn = turn;
                    }
                    match self.browser_talk(id) {
                        Ok(now) => self.browsers.tell(id, if now { "on" } else { "wait" }, None),
                        Err(why) => self.browsers.tell(id, "off", Some(why)),
                    }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_hears_what() {
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        let mut all = Browsers::default();
        let (mut a, mut b, c) = (all.join(tx.clone()), all.join(tx.clone()), all.join(tx));
        let ids: Vec<u64> = all.list.iter().map(|b| b.id).collect();
        all.list[0].listens = true;
        all.list[2].listens = true;
        drop(c);
        let mut sound = [0.0; BLOCK];
        (sound[0], sound[1]) = (-2.0, 99_999.0);
        all.hear(&sound, None);
        assert!(!all.has(ids[2]) && all.has(ids[0]) && all.list.len() == 2);
        let d = a.output.try_recv().unwrap();
        let back = block(&d).unwrap();
        assert_eq!((back[0], back[1], back[2]), (-2.0, 32_767.0, 0.0));
        assert!(b.output.try_recv().is_err());
        all.hear(&sound, Some(ids[0]));
        assert!(a.output.try_recv().is_err());
        all.tell(ids[1], "off", Some("x"));
        assert_eq!(b.replies.try_recv().unwrap(), r#"{"talk":"off","turn":0,"why":"x"}"#);
        // A slow one does not hold anybody up, and misses no answer.
        (0..2 * WAITING).for_each(|_| all.hear(&sound, None));
        all.tell(ids[0], "on", None);
        assert!(a.replies.try_recv().is_ok());
        assert!(block(&d[1..]).is_none() && block(&[]).is_none());
    }
}
