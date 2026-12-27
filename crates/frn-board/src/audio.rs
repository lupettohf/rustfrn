//! Sound in blocks of 40 ms, 8 kHz mono. Everything uses single precision:
//! the chip computes nothing else in hardware.
use std::f32::consts::PI;

pub const BLOCK: usize = 320;
pub const BLOCK_MS: u32 = 40;
pub type Block = [i16; BLOCK];
pub const SILENT: Block = [0; BLOCK];

fn to_i16(x: f32) -> i16 {
    x.clamp(-32_767.0, 32_767.0) as i16
}

pub fn scale(b: &mut Block, percent: i32) {
    if percent != 100 {
        let k = percent as f32 / 100.0;
        b.iter_mut().for_each(|x| *x = to_i16(f32::from(*x) * k));
    }
}

/// Loudness from 0 to 100, where 100 is a sine wave of full height.
pub fn level(b: &Block) -> f32 {
    let sum: f32 = b.iter().map(|x| f32::from(*x) * f32::from(*x)).sum();
    ((sum / BLOCK as f32).sqrt() / 23_170.0 * 100.0).min(100.0)
}

/// Fourth order high-pass at 280 Hz: removes the direct voltage of the input
/// and CTCSS tones.
pub struct HighPass {
    b: [[f32; 3]; 2],
    a: [[f32; 2]; 2],
    z: [[f32; 2]; 2],
}
impl HighPass {
    pub fn new() -> Self {
        let w = 2.0 * PI * 280.0 / 8000.0;
        let (sin, cos) = w.sin_cos();
        let mut f = Self { b: [[0.0; 3]; 2], a: [[0.0; 2]; 2], z: [[0.0; 2]; 2] };
        // Quality factors of a Butterworth filter of this order.
        for (i, q) in [0.541_196_1, 1.306_563].into_iter().enumerate() {
            let alpha = sin / (2.0 * q);
            let n = 1.0 + alpha;
            let k = (1.0 + cos) / 2.0 / n;
            f.b[i] = [k, -2.0 * k, k];
            f.a[i] = [-2.0 * cos / n, (1.0 - alpha) / n];
        }
        f
    }
    pub fn run(&mut self, block: &mut Block) {
        for v in block {
            let mut x = f32::from(*v);
            for i in 0..2 {
                let ([b0, b1, b2], [a1, a2], z) = (self.b[i], self.a[i], &mut self.z[i]);
                let y = b0 * x + z[0];
                z[0] = b1 * x - a1 * y + z[1];
                z[1] = b2 * x - a2 * y;
                x = y;
            }
            *v = to_i16(x);
        }
    }
}
impl Default for HighPass {
    fn default() -> Self {
        Self::new()
    }
}

/// Converts between sample rates. The rate of the analogue converter is not
/// exact, so the ratio can be adjusted while running.
pub struct Resampler {
    /// Input samples per output sample.
    step: f32,
    pos: f32,
    len: usize,
    table: Vec<f32>,
    hist: Vec<f32>,
}
const PHASES: usize = 32;

impl Resampler {
    /// `zeros` is the number of zero crossings of the filter on each side.
    pub fn new(from: f32, to: f32, zeros: usize) -> Self {
        let step = from / to;
        let cut = (1.0 / step).min(1.0) * 0.9;
        let half = (zeros as f32 / cut).ceil() as usize;
        let len = 2 * half;
        let mut table = Vec::with_capacity(PHASES * len);
        for p in 0..PHASES {
            // The middle of the interval that is rounded to this phase.
            let frac = p as f32 / PHASES as f32;
            let row = table.len();
            for i in 0..len {
                let x = i as f32 - (half as f32 - 1.0) - frac;
                let t = PI * x / half as f32;
                let px = PI * x * cut;
                let sinc = if px.abs() < 1e-6 { 1.0 } else { px.sin() / px };
                table.push(if t.abs() >= PI { 0.0 } else { sinc * (0.54 + 0.46 * t.cos()) });
            }
            let sum: f32 = table[row..].iter().sum();
            table[row..].iter_mut().for_each(|v| *v /= sum);
        }
        Self { step, pos: 0.0, len, table, hist: vec![0.0; len] }
    }
    pub fn set_rates(&mut self, from: f32, to: f32) {
        self.step = from / to;
    }
    pub fn run(&mut self, input: impl IntoIterator<Item = f32>, mut out: impl FnMut(f32)) {
        self.hist.extend(input);
        loop {
            let (mut i, mut p) = (self.pos as usize, ((self.pos.fract()) * PHASES as f32).round() as usize);
            if p == PHASES {
                (i, p) = (i + 1, 0);
            }
            if i + self.len > self.hist.len() {
                break;
            }
            let row = &self.table[p * self.len..(p + 1) * self.len];
            out(self.hist[i..i + self.len].iter().zip(row).map(|(a, b)| a * b).sum());
            self.pos += self.step;
        }
        let used = (self.pos as usize).min(self.hist.len());
        self.hist.drain(..used);
        self.pos -= used as f32;
    }
}

/// Measures the real sample rate of a converter against the clock.
pub struct RateMeter {
    nominal: f32,
    start_us: Option<u64>,
    samples: u64,
    rate: f32,
}
impl RateMeter {
    pub fn new(nominal: f32) -> Self {
        Self { nominal, start_us: None, samples: 0, rate: nominal }
    }
    pub fn rate(&self) -> f32 {
        self.rate
    }
    /// After a pause the count starts again, the result stays.
    pub fn pause(&mut self) {
        self.start_us = None;
    }
    /// Reports samples that arrived until now; true when the rate has changed.
    pub fn add(&mut self, n: usize, now_us: u64) -> bool {
        let Some(start) = self.start_us else {
            // What came first had been waiting for an unknown time.
            (self.start_us, self.samples) = (Some(now_us), 0);
            return false;
        };
        self.samples += n as u64;
        let t = now_us.saturating_sub(start);
        if t < 2_000_000 {
            return false;
        }
        let r = self.samples as f32 * 1e6 / t as f32;
        self.start_us = None;
        // Anything further off is a measuring error.
        if !(0.7..1.4).contains(&(r / self.nominal)) || (r - self.rate).abs() < self.rate * 0.0005 {
            return false;
        }
        self.rate = r;
        true
    }
}

/// A sequence of tones, made while it is played.
#[derive(Default)]
pub struct Tones {
    /// Frequency (0 for a pause) and length in samples.
    parts: std::collections::VecDeque<(f32, u32)>,
    at: u32,
    phase: f32,
}
impl Tones {
    fn new(parts: impl IntoIterator<Item = (u16, u16)>) -> Self {
        let parts = parts.into_iter().map(|(hz, ms)| (f32::from(hz), u32::from(ms) * 8)).collect();
        Self { parts, ..Self::default() }
    }
    pub fn courtesy(name: &str) -> Self {
        let parts: &[(u16, u16)] = match name {
            "beep" => &[(1000, 120)],
            "high-low" => &[(1200, 90), (800, 120)],
            "low-high" => &[(800, 90), (1200, 120)],
            "three" => &[(660, 70), (0, 30), (880, 70), (0, 30), (1320, 100)],
            "bell" => &[(1760, 60), (1320, 60), (880, 140)],
            "K" => return Self::morse("K", 25),
            "roger" => &[(1500, 45), (1050, 45), (1500, 45), (1050, 45), (1500, 90)],
            _ => &[],
        };
        Self::new(parts.iter().copied())
    }
    pub fn accepted() -> Self {
        Self::new([(0, 100), (880, 90), (1320, 130)])
    }
    pub fn refused() -> Self {
        Self::new([(0, 100), (400, 180), (0, 60), (400, 180)])
    }
    pub fn test() -> Self {
        Self::new([(1000, 5000)])
    }
    pub fn morse(text: &str, wpm: i32) -> Self {
        let dot = (1200 / wpm.clamp(5, 40)) as u16;
        let mut parts = Vec::new();
        for c in text.chars() {
            let Some(code) = morse(c) else {
                parts.push((0, 4 * dot));
                continue;
            };
            for s in code.bytes() {
                parts.extend([(700, if s == b'-' { 3 * dot } else { dot }), (0, dot)]);
            }
            parts.push((0, 2 * dot));
        }
        Self::new(parts)
    }
    pub fn done(&self) -> bool {
        self.parts.is_empty()
    }
    /// Adds the next 40 ms to a block.
    pub fn mix(&mut self, b: &mut Block, percent: i32) {
        // Without a soft start and end every tone would click.
        const EDGE: u32 = 32;
        let height = 32_767.0 * percent.clamp(0, 100) as f32 / 100.0;
        for v in b {
            let Some(&(hz, len)) = self.parts.front() else { return };
            if hz > 0.0 {
                self.phase = (self.phase + hz / 8000.0).fract();
                let edge = (self.at + 1).min(len - self.at).min(EDGE) as f32 / EDGE as f32;
                *v = to_i16(f32::from(*v) + (2.0 * PI * self.phase).sin() * height * edge);
            }
            self.at += 1;
            if self.at >= len {
                self.parts.pop_front();
                (self.at, self.phase) = (0, 0.0);
            }
        }
    }
}

fn morse(c: char) -> Option<&'static str> {
    Some(match c.to_ascii_uppercase() {
        'A' => ".-", 'B' => "-...", 'C' => "-.-.", 'D' => "-..", 'E' => ".", 'F' => "..-.", 'G' => "--.", 'H' => "....",
        'I' => "..", 'J' => ".---", 'K' => "-.-", 'L' => ".-..", 'M' => "--", 'N' => "-.", 'O' => "---", 'P' => ".--.",
        'Q' => "--.-", 'R' => ".-.", 'S' => "...", 'T' => "-", 'U' => "..-", 'V' => "...-", 'W' => ".--", 'X' => "-..-",
        'Y' => "-.--", 'Z' => "--..", '0' => "-----", '1' => ".----", '2' => "..---", '3' => "...--", '4' => "....-",
        '5' => ".....", '6' => "-....", '7' => "--...", '8' => "---..", '9' => "----.", '/' => "-..-.", '-' => "-....-",
        '.' => ".-.-.-", ',' => "--..--", '?' => "..--..", '=' => "-...-", '+' => ".-.-.",
        _ => return None,
    })
}

const LOW: [f32; 4] = [697.0, 770.0, 852.0, 941.0];
const HIGH: [f32; 4] = [1209.0, 1336.0, 1477.0, 1633.0];
const KEYS: &[u8; 16] = b"123A456B789C*0#D";
const WINDOW: usize = 160;

/// Recognises DTMF digits in windows of 20 ms. A digit counts once, when it
/// has been the same for two windows.
#[derive(Default)]
pub struct Dtmf {
    last: Option<u8>,
    told: bool,
    gap: u8,
}
impl Dtmf {
    pub fn run(&mut self, b: &Block) -> Option<char> {
        let mut out = None;
        for w in b.chunks_exact(WINDOW) {
            let key = Self::window(w);
            if key.is_some() && key == self.last {
                self.gap = 0;
                if !std::mem::replace(&mut self.told, true) {
                    out = key.map(char::from);
                }
            } else if self.told && self.gap == 0 {
                // One bad window inside a tone does not end it.
                self.gap = 1;
            } else {
                (self.last, self.told, self.gap) = (key, false, 0);
            }
        }
        out
    }
    fn window(w: &[i16]) -> Option<u8> {
        let power = |f: f32| {
            let c = 2.0 * (2.0 * PI * f / 8000.0).cos();
            let (mut a, mut b) = (0.0f32, 0.0f32);
            for x in w {
                (a, b) = (f32::from(*x) + c * a - b, a);
            }
            (a * a + b * b - c * a * b) * 2.0 / WINDOW as f32
        };
        let best = |f: [f32; 4]| {
            let p = f.map(power);
            let i = (0..4).fold(0, |i, j| if p[j] > p[i] { j } else { i });
            (i, p[i], p.iter().sum::<f32>() - p[i])
        };
        let total: f32 = w.iter().map(|x| f32::from(*x) * f32::from(*x)).sum();
        // Quieter than one percent of full scale.
        if total < WINDOW as f32 * 60_000.0 {
            return None;
        }
        let ((r, l, l2), (c, h, h2)) = (best(LOW), best(HIGH));
        // Nearly everything must be in one low and one high tone of similar
        // strength; speech does not do that for long.
        let clean = l + h > 0.75 * total && l > 5.0 * l2 && h > 5.0 * h2;
        (clean && l < 10.0 * h && h < 10.0 * l).then(|| KEYS[r * 4 + c])
    }
}

/// Tones for tests and the simulator.
pub fn dial(keys: &str, on_ms: usize, off_ms: usize) -> Vec<i16> {
    let mut x = Vec::new();
    for k in keys.bytes() {
        let Some(i) = KEYS.iter().position(|c| *c == k) else { continue };
        x.extend((0..on_ms * 8).map(|n| {
            let t = n as f32 / 8000.0 * 2.0 * PI;
            (7000.0 * ((LOW[i / 4] * t).sin() + (HIGH[i % 4] * t).sin())) as i16
        }));
        x.resize(x.len() + off_ms * 8, 0);
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sine(hz: f32, rate: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| 10_000.0 * (2.0 * PI * (hz * i as f32 / rate).fract()).sin()).collect()
    }
    fn blocks(x: &[i16]) -> Vec<Block> {
        let mut x = x.to_vec();
        x.resize(x.len().div_ceil(BLOCK) * BLOCK, 0);
        x.chunks_exact(BLOCK).map(|c| c.try_into().unwrap()).collect()
    }
    fn heard(x: &[i16]) -> String {
        let mut d = Dtmf::default();
        blocks(x).iter().filter_map(|b| d.run(b)).collect()
    }
    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }
    #[test]
    fn digits() {
        let all = "1234567890*#ABCD1122";
        assert_eq!(heard(&dial(all, 100, 60)), all);
        assert_eq!(heard(&[vec![0; 77], dial(all, 70, 60)].concat()), all);
        let mut seed = 1u32;
        let mut noise = |a: i32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            ((seed >> 16) as i32 % (2 * a) - a) as i16
        };
        let noisy: Vec<i16> = dial(all, 120, 80).iter().map(|v| v + noise(1500)).collect();
        assert_eq!(heard(&noisy), all);
        assert_eq!(heard(&(0..80_000).map(|_| noise(9000)).collect::<Vec<_>>()), "");
        assert_eq!(heard(&sine(941.0, 8000.0, 8000).iter().map(|v| *v as i16).collect::<Vec<_>>()), "");
    }
    #[test]
    fn rates() {
        for (from, to) in [(48_000.0, 8000.0), (39_300.0, 8000.0), (8000.0, 48_000.0), (8000.0, 32_000.0)] {
            let mut out = Vec::new();
            let mut r = Resampler::new(from, to, 6);
            for c in sine(1000.0, from, from as usize).chunks(777) {
                r.run(c.iter().copied(), |v| out.push(v));
            }
            assert!((out.len() as f32 - to).abs() < to * 0.01, "{from}->{to}: {}", out.len());
            let v = rms(&out[out.len() / 2..]);
            assert!((6700.0..7300.0).contains(&v), "{from}->{to}: {v}");
        }
        let mut out = Vec::new();
        Resampler::new(48_000.0, 8000.0, 6).run(sine(6000.0, 48_000.0, 48_000), |v| out.push(v));
        assert!(rms(&out[500..]) < 100.0, "{}", rms(&out[500..]));
    }
    #[test]
    fn measures_the_rate() {
        let mut m = RateMeter::new(48_000.0);
        // Delivers 2 % less than it should, in uneven portions.
        let mut t = 5_000_000;
        assert!(!m.add(9999, t));
        for i in 0..200 {
            t += 20_000;
            m.add(if i % 2 == 0 { 840 } else { 1040 }, t);
        }
        assert!((m.rate() - 47_000.0).abs() < 100.0, "{}", m.rate());
        // A stall of seconds is no rate.
        m.pause();
        m.add(0, t);
        assert!(!m.add(100, t + 9_000_000));
    }
    #[test]
    fn high_pass() {
        let run = |hz| {
            let x: Vec<i16> = sine(hz, 8000.0, 16_000).iter().map(|v| *v as i16 + 5000).collect();
            let mut f = HighPass::new();
            let mut last = 0.0;
            for mut b in blocks(&x) {
                f.run(&mut b);
                last = level(&b);
            }
            last
        };
        assert!(run(88.5) < 1.0 && (28.0..32.0).contains(&run(1000.0)), "{} {}", run(88.5), run(1000.0));
    }
    #[test]
    fn tones() {
        let mut t = Tones::morse("SOS", 20);
        let mut n = 0;
        while !t.done() {
            t.mix(&mut SILENT.clone(), 50);
            n += 1;
        }
        // 27 dots and their pauses at 60 ms, and the pause after the last letter.
        assert_eq!(n, (29 + 1) * 60 / 40);
        let mut b = SILENT;
        Tones::courtesy("beep").mix(&mut b, 100);
        assert!(level(&b) > 80.0 && b[0].abs() < 2000);
        assert!(Tones::courtesy("none").done());
    }
}
