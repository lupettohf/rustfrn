//! Signal processing on 40 ms blocks of 8 kHz mono sound. Samples are floats
//! on the 16-bit scale.
use crate::config::{Agc as AgcConfig, Hpf as HpfConfig, Stream};

pub const BLOCK: usize = 320;
pub type Block = [f32; BLOCK];
pub const SILENT: Block = [0.0; BLOCK];

pub fn peak(b: &[f32]) -> f32 {
    b.iter().fold(0.0, |m, x| m.max(x.abs()))
}
pub fn to_i16(x: f32) -> i16 {
    x.clamp(-32_767.0, 32_767.0) as i16
}

/// Butterworth high-pass as a cascade of second order sections.
struct Hpf {
    stages: Vec<Stage>,
    gain: f64,
}
struct Stage {
    a: f64,
    d1: f64,
    d2: f64,
    w1: f64,
    w2: f64,
}

impl Hpf {
    fn new(c: &HpfConfig) -> Self {
        use std::f64::consts::PI;
        let n = c.order / 2;
        let a = (PI * c.freq / 8000.0).tan();
        let a2 = a * a;
        let stages = (0..n)
            .map(|i| {
                let r = (PI * (2 * i + 1) as f64 / (4 * n) as f64).sin();
                let s = a2 + 2.0 * a * r + 1.0;
                Stage { a: 1.0 / s, d1: 2.0 * (1.0 - a2) / s, d2: -(a2 - 2.0 * a * r + 1.0) / s, w1: 0.0, w2: 0.0 }
            })
            .collect();
        Self { stages, gain: c.gain }
    }
    fn run(&mut self, b: &mut Block) {
        for y in b {
            let mut x = f64::from(*y);
            for s in &mut self.stages {
                let w0 = s.d1 * s.w1 + s.d2 * s.w2 + x;
                x = s.a * (w0 - 2.0 * s.w1 + s.w2);
                s.w2 = s.w1;
                s.w1 = w0;
            }
            *y = (x * self.gain) as f32;
        }
    }
}

struct Agc {
    mode: i64,
    limit: f64,
    max_gain: f64,
    min_level: f64,
    k: f64,
    decay: f64,
    gain: f64,
    peak: f64,
    counter: u32,
}

impl Agc {
    fn new(c: &AgcConfig) -> Self {
        let k = 3.684_454_148 * c.time_const as f64;
        Self {
            mode: c.mode,
            limit: c.level as f64 * 327.67,
            max_gain: 10f64.powf(c.max_gain as f64 / 20.0),
            min_level: 32_767.0 / 10f64.powf(c.threshold as f64 / 20.0),
            k,
            decay: 1.0 - 1.0 / k,
            gain: 1.0,
            peak: 1.0,
            counter: 128,
        }
    }
    fn level(&self, b: &Block) -> f64 {
        let n = b.len() as f64;
        let rms = (b.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() / n).sqrt();
        let avg = b.iter().map(|x| f64::from(x.abs())).sum::<f64>() / n;
        let r2 = std::f64::consts::SQRT_2;
        let l = match self.mode & 0xff {
            0 => f64::from(peak(b)),
            1 => r2 * rms,
            3 => r2 * (avg + rms),
            4 => avg + r2 * rms,
            5 => avg + rms,
            6 => 2.0 * rms,
            7 => 2.6 * rms,
            _ => 2.0 * r2 * rms,
        };
        l.max(1.0)
    }
    fn run(&mut self, b: &mut Block) {
        let flag = |f: i64| self.mode & f != 0;
        let lvl = self.level(b);
        if lvl < self.min_level {
            return;
        }
        if self.gain * lvl > self.limit {
            let g = self.limit / lvl;
            self.gain = if flag(0x10) { g } else { g.min(self.max_gain) };
            self.peak = lvl;
            self.counter = 0;
            let g = self.gain as f32;
            b.iter_mut().for_each(|x| *x *= g);
            return;
        }
        let old = self.gain;
        let target = (self.limit / lvl).min(self.max_gain);
        let toward = |k: f64| old + (target - old) / k;
        let new = if lvl > self.peak {
            let g = match (flag(0x200), self.counter >= 128) {
                (false, _) => toward(self.k),
                (true, true) => toward(16.0),
                (true, false) => toward(32.0),
            };
            self.peak = lvl;
            self.counter = 0;
            g
        } else {
            self.counter = self.counter.saturating_add(1);
            if self.counter < 64 || flag(0x100) {
                toward(if flag(0x200) { 128.0 } else { self.k })
            } else if old > 1.0 && flag(0x80) {
                self.peak *= self.decay;
                old * if flag(0x400) { 0.975 } else { self.decay }
            } else {
                toward(64.0)
            }
        };
        let step = (new - old) / b.len() as f64;
        let mut g = old;
        for x in b {
            g += step;
            *x = (f64::from(*x) * g) as f32;
        }
        self.gain = new;
    }
}

/// High-pass filter followed by gain control, as configured for a direction.
#[derive(Default)]
pub struct Chain {
    hpf: Option<Hpf>,
    agc: Option<Agc>,
}
impl Chain {
    pub fn new(s: &Stream) -> Self {
        Self { hpf: s.hpf.enabled.then(|| Hpf::new(&s.hpf)), agc: s.agc.enabled.then(|| Agc::new(&s.agc)) }
    }
    pub fn run(&mut self, b: &mut Block) {
        if let Some(h) = &mut self.hpf {
            h.run(b);
        }
        if let Some(a) = &mut self.agc {
            a.run(b);
        }
    }
}

/// Streaming sample rate converter. Quality 0 holds samples, 1 interpolates
/// linearly, higher values use a windowed sinc of growing length.
pub struct Resampler {
    step: f64,
    pos: f64,
    half: usize,
    /// Kernel sampled at `PHASES` positions between two input samples.
    table: Vec<f32>,
    quality: u8,
    hist: Vec<f32>,
}
const PHASES: usize = 256;

impl Resampler {
    pub fn new(from: u32, to: u32, quality: u8) -> Self {
        let step = f64::from(from) / f64::from(to);
        // Cut off at the lower of both Nyquist frequencies.
        let cut = (1.0 / step).min(1.0) * 0.95;
        let zeros = match quality {
            0 | 1 => 0,
            2 => 6,
            3 => 12,
            _ => 24,
        };
        let half = if zeros == 0 { 1 } else { (f64::from(zeros) / cut).ceil() as usize };
        let mut table = Vec::new();
        if zeros > 0 {
            let len = 2 * half;
            for p in 0..=PHASES {
                let frac = p as f64 / PHASES as f64;
                let mut row: Vec<f64> = (0..len)
                    .map(|i| {
                        let x = i as f64 - (half as f64 - 1.0) - frac;
                        let t = x / half as f64;
                        if t.abs() >= 1.0 {
                            return 0.0;
                        }
                        let px = std::f64::consts::PI * x * cut;
                        let sinc = if px.abs() < 1e-9 { 1.0 } else { px.sin() / px };
                        let pt = std::f64::consts::PI * t;
                        cut * sinc * (0.42 + 0.5 * pt.cos() + 0.08 * (2.0 * pt).cos())
                    })
                    .collect();
                let sum: f64 = row.iter().sum();
                row.iter_mut().for_each(|v| *v /= sum);
                table.extend(row.iter().map(|v| *v as f32));
            }
        }
        Self { step, pos: 0.0, half, table, quality, hist: vec![0.0; 2 * half] }
    }

    pub fn run(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.hist.extend_from_slice(input);
        let len = 2 * self.half;
        while self.pos as usize + len <= self.hist.len() {
            let i = self.pos as usize;
            let frac = self.pos - i as f64;
            let w = &self.hist[i..i + len];
            out.push(match self.quality {
                0 => w[0],
                1 => w[0] + (w[1] - w[0]) * frac as f32,
                _ => {
                    let p = (frac * PHASES as f64).round() as usize;
                    let row = &self.table[p * len..(p + 1) * len];
                    w.iter().zip(row).map(|(a, b)| a * b).sum()
                }
            });
            self.pos += self.step;
        }
        let used = (self.pos as usize).min(self.hist.len());
        self.hist.drain(..used);
        self.pos -= used as f64;
    }
}

/// Converts a complete sound to 8 kHz.
pub fn to_8k(rate: u32, s: &[i16]) -> Vec<f32> {
    let x: Vec<f32> = s.iter().map(|v| f32::from(*v)).collect();
    if rate == 8000 {
        return x;
    }
    let mut out = Vec::new();
    let mut r = Resampler::new(rate, 8000, 4);
    r.run(&x, &mut out);
    // Push the tail out of the filter.
    r.run(&vec![0.0; 2 * r.half], &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    pub fn tone(f: f64, rate: f64, n: usize, amp: f64) -> Vec<f32> {
        (0..n).map(|i| (amp * (2.0 * std::f64::consts::PI * f * i as f64 / rate).sin()) as f32).collect()
    }
    #[test]
    fn high_pass() {
        let c = HpfConfig { enabled: true, order: 40, freq: 300.0, gain: 1.0 };
        for (f, lo, hi) in [(150.0, 0.0, 5.0), (1000.0, 9500.0, 10_500.0)] {
            let mut h = Hpf::new(&c);
            let mut last = 0.0;
            for c in tone(f, 8000.0, 16_000, 10_000.0).chunks_exact(BLOCK) {
                let mut b: Block = c.try_into().unwrap();
                h.run(&mut b);
                last = peak(&b);
            }
            assert!((lo..=hi).contains(&last), "{f}: {last}");
        }
    }
    #[test]
    fn gain_control() {
        let c = AgcConfig { enabled: true, level: 90, max_gain: 20, mode: 0, time_const: 5, threshold: 72 };
        let run = |amp: f64| {
            let mut a = Agc::new(&c);
            let mut last = 0.0;
            for c in tone(1000.0, 8000.0, 80_000, amp).chunks_exact(BLOCK) {
                let mut b: Block = c.try_into().unwrap();
                a.run(&mut b);
                last = peak(&b);
            }
            last
        };
        // Loud sound is limited, quiet sound raised, by at most 20 dB.
        assert!((29_000.0..30_000.0).contains(&run(32_000.0)));
        assert!((28_000.0..30_000.0).contains(&run(5000.0)), "{}", run(5000.0));
        assert!((9000.0..10_100.0).contains(&run(1000.0)));
    }
    #[test]
    fn resampling_keeps_tone_and_length() {
        for (from, to) in [(48_000, 8000), (44_100, 8000), (8000, 48_000), (8000, 44_100), (8000, 11_025)] {
            for q in 1..5 {
                let mut out = Vec::new();
                let mut r = Resampler::new(from, to, q);
                for c in tone(1000.0, f64::from(from), from as usize, 10_000.0).chunks(441) {
                    r.run(c, &mut out);
                }
                assert!((out.len() as i64 - i64::from(to)).abs() < 200, "{from}->{to} q{q}: {}", out.len());
                let p = peak(&out[out.len() / 2..out.len() / 2 + 400]);
                assert!((7000.0..10_800.0).contains(&p), "{from}->{to} q{q}: {p}");
            }
        }
        // Above the new Nyquist frequency nothing may remain.
        let mut out = Vec::new();
        Resampler::new(48_000, 8000, 4).run(&tone(6000.0, 48_000.0, 48_000, 10_000.0), &mut out);
        assert!(peak(&out[1000..]) < 30.0);
    }
}
