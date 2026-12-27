//! GSM 06.10 full-rate speech codec with the "WAV49" (Microsoft) packing used
//! by FRN: two 160-sample frames per 65-byte block.
//!
//! Integer arithmetic follows the reference recommendation bit for bit.

pub const FRAME_SAMPLES: usize = 160;
/// Samples and bytes in one WAV49 block (two frames).
pub const BLOCK_SAMPLES: usize = 320;
pub const BLOCK_BYTES: usize = 65;

const DLB: [i16; 4] = [6554, 16384, 26214, 32767];
const QLB: [i16; 4] = [3277, 11469, 21299, 32767];
const H: [i32; 11] = [-134, -374, 0, 2054, 5741, 8192, 5741, 2054, 0, -374, -134];
const NRFAC: [i16; 8] = [29128, 26215, 23832, 21846, 20165, 18725, 17476, 16384];
const FAC: [i16; 8] = [18431, 20479, 22527, 24575, 26623, 28671, 30719, 32767];
/// (A, B, MAC, MIC) for LAR quantisation.
const LAR_Q: [(i16, i16, i16, i16); 8] = [
    (20480, 0, 31, -32),
    (20480, 0, 31, -32),
    (20480, 2048, 15, -16),
    (20480, -2560, 15, -16),
    (13964, 94, 7, -8),
    (15360, -1792, 7, -8),
    (8534, -341, 3, -4),
    (9036, -1144, 3, -4),
];
const LAR_INVA: [i16; 8] = [13107, 13107, 13107, 13107, 19223, 17476, 31454, 29708];
const LAR_BITS: [u32; 8] = [6, 6, 5, 5, 4, 4, 3, 3];

fn add(a: i16, b: i16) -> i16 {
    a.saturating_add(b)
}
fn sub(a: i16, b: i16) -> i16 {
    a.saturating_sub(b)
}
fn mult(a: i16, b: i16) -> i16 {
    if a == i16::MIN && b == i16::MIN {
        i16::MAX
    } else {
        ((i32::from(a) * i32::from(b)) >> 15) as i16
    }
}
fn mult_r(a: i16, b: i16) -> i16 {
    if a == i16::MIN && b == i16::MIN {
        i16::MAX
    } else {
        ((i32::from(a) * i32::from(b) + 16384) >> 15) as i16
    }
}
fn abs(a: i16) -> i16 {
    a.saturating_abs()
}
/// Left shifts needed to normalise a non-zero 32-bit value.
fn norm(a: i32) -> i32 {
    match a {
        0 => 0,
        a if a < 0 => (a.leading_ones() as i32 - 1).min(31),
        a => a.leading_zeros() as i32 - 1,
    }
}
fn asr(a: i16, n: i32) -> i16 {
    match n {
        n if n >= 16 => {
            if a < 0 {
                -1
            } else {
                0
            }
        }
        n if n >= 0 => a >> n,
        n if n > -16 => ((i32::from(a)) << -n) as i16,
        _ => 0,
    }
}
fn asl(a: i16, n: i32) -> i16 {
    asr(a, -n)
}
fn div(num: i16, denum: i16) -> i16 {
    let (mut l_num, l_den) = (i32::from(num), i32::from(denum));
    let mut d = 0i16;
    if num == 0 {
        return 0;
    }
    for _ in 0..15 {
        d <<= 1;
        l_num <<= 1;
        if l_num >= l_den {
            l_num -= l_den;
            d += 1;
        }
    }
    d
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct SubFrame {
    nc: i16,
    bc: i16,
    mc: i16,
    xmaxc: i16,
    xmc: [i16; 13],
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Params {
    larc: [i16; 8],
    sub: [SubFrame; 4],
}

struct BitWriter<'a> {
    buf: &'a mut [u8],
    pos: usize,
}
impl BitWriter<'_> {
    fn put(&mut self, v: i16, bits: u32) {
        for i in 0..bits {
            if (v >> i) & 1 != 0 {
                self.buf[self.pos / 8] |= 1 << (self.pos % 8);
            }
            self.pos += 1;
        }
    }
}
struct BitReader<'a> {
    buf: &'a [u8],
    pos: usize,
}
impl BitReader<'_> {
    fn get(&mut self, bits: u32) -> i16 {
        let mut v = 0;
        for i in 0..bits {
            v |= i16::from((self.buf[self.pos / 8] >> (self.pos % 8)) & 1) << i;
            self.pos += 1;
        }
        v
    }
}

impl Params {
    fn write(&self, w: &mut BitWriter) {
        for (v, b) in self.larc.iter().zip(LAR_BITS) {
            w.put(*v, b);
        }
        for s in &self.sub {
            w.put(s.nc, 7);
            w.put(s.bc, 2);
            w.put(s.mc, 2);
            w.put(s.xmaxc, 6);
            for x in s.xmc {
                w.put(x, 3);
            }
        }
    }
    fn read(r: &mut BitReader) -> Self {
        let mut p = Self::default();
        for (v, b) in p.larc.iter_mut().zip(LAR_BITS) {
            *v = r.get(b);
        }
        for s in &mut p.sub {
            s.nc = r.get(7);
            s.bc = r.get(2);
            s.mc = r.get(2);
            s.xmaxc = r.get(6);
            for x in &mut s.xmc {
                *x = r.get(3);
            }
        }
        p
    }
}

fn decode_lar(larc: &[i16; 8]) -> [i16; 8] {
    std::array::from_fn(|i| {
        let (_, b, _, mic) = LAR_Q[i];
        let t = asl(add(larc[i], mic), 10);
        let t = mult_r(LAR_INVA[i], sub(t, b << 1));
        add(t, t)
    })
}

/// Reflection coefficients for each of the four interpolation segments.
fn segments(prev: &[i16; 8], cur: &[i16; 8]) -> [(usize, usize, [i16; 8]); 4] {
    let mk = |f: &dyn Fn(i16, i16) -> i16| -> [i16; 8] {
        std::array::from_fn(|i| {
            let l = f(prev[i], cur[i]);
            let t = abs(l);
            let t = if t < 11059 {
                t << 1
            } else if t < 20070 {
                t + 11059
            } else {
                add(t >> 2, 26112)
            };
            if l < 0 {
                -t
            } else {
                t
            }
        })
    };
    [
        (0, 13, mk(&|p, c| add(add(p >> 2, c >> 2), p >> 1))),
        (13, 27, mk(&|p, c| add(p >> 1, c >> 1))),
        (27, 40, mk(&|p, c| add(add(p >> 2, c >> 2), c >> 1))),
        (40, 160, mk(&|_, c| c)),
    ]
}

fn exp_mant(xmaxc: i16) -> (i16, i16) {
    let mut exp = if xmaxc > 15 { (xmaxc >> 3) - 1 } else { 0 };
    let mut mant = xmaxc - (exp << 3);
    if mant == 0 {
        (-4, 7)
    } else {
        while mant <= 7 {
            mant = (mant << 1) | 1;
            exp -= 1;
        }
        (exp, mant - 8)
    }
}

fn rpe_decode(s: &SubFrame) -> [i16; 40] {
    let (exp, mant) = exp_mant(s.xmaxc);
    let t1 = FAC[mant as usize];
    let t2 = i32::from(6 - exp);
    let t3 = asl(1, t2 - 1);
    let mut ep = [0; 40];
    for (i, x) in s.xmc.iter().enumerate() {
        let t = ((x << 1) - 7) << 12;
        ep[s.mc as usize + 3 * i] = asr(add(mult_r(t1, t), t3), t2);
    }
    ep
}

pub struct Encoder {
    z1: i16,
    l_z2: i32,
    mp: i16,
    lar: [i16; 8],
    u: [i16; 8],
    dp: [i16; 280],
}

impl Default for Encoder {
    fn default() -> Self {
        Self { z1: 0, l_z2: 0, mp: 0, lar: [0; 8], u: [0; 8], dp: [0; 280] }
    }
}

impl Encoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Encodes 320 samples into one 65-byte WAV49 block.
    pub fn encode_block(&mut self, pcm: &[i16; BLOCK_SAMPLES]) -> [u8; BLOCK_BYTES] {
        let mut out = [0u8; BLOCK_BYTES];
        let mut w = BitWriter { buf: &mut out, pos: 0 };
        for frame in pcm.chunks_exact(FRAME_SAMPLES) {
            self.encode_frame(frame).write(&mut w);
        }
        out
    }

    fn encode_frame(&mut self, pcm: &[i16]) -> Params {
        let mut s = self.preprocess(pcm);
        let larc = lpc(&mut s);
        let cur = decode_lar(&larc);
        for (from, to, rp) in segments(&self.lar, &cur) {
            for v in &mut s[from..to] {
                let (mut di, mut sav) = (*v, *v);
                for (u, r) in self.u.iter_mut().zip(rp) {
                    let ui = std::mem::replace(u, sav);
                    sav = add(ui, mult_r(r, di));
                    di = add(di, mult_r(r, ui));
                }
                *v = di;
            }
        }
        self.lar = cur;
        let mut p = Params { larc, ..Default::default() };
        for (k, sf) in p.sub.iter_mut().enumerate() {
            let base = 120 + k * 40;
            let d: [i16; 40] = std::array::from_fn(|i| s[k * 40 + i]);
            let (nc, bc) = ltp_params(&d, &self.dp[base - 120..base]);
            let dpp: [i16; 40] =
                std::array::from_fn(|i| mult_r(QLB[bc as usize], self.dp[base + i - nc as usize]));
            let e: [i16; 40] = std::array::from_fn(|i| sub(d[i], dpp[i]));
            *sf = rpe_encode(&e);
            sf.nc = nc;
            sf.bc = bc;
            let ep = rpe_decode(sf);
            for i in 0..40 {
                self.dp[base + i] = add(ep[i], dpp[i]);
            }
        }
        self.dp.copy_within(160..280, 0);
        p
    }

    fn preprocess(&mut self, pcm: &[i16]) -> [i16; 160] {
        std::array::from_fn(|k| {
            let so = (pcm[k] >> 3) << 2;
            let s1 = so.wrapping_sub(self.z1);
            self.z1 = so;
            let msp = (self.l_z2 >> 15) as i16;
            let lsp = (self.l_z2 - (i32::from(msp) << 15)) as i16;
            let l_s2 = (i32::from(s1) << 15) + i32::from(mult_r(lsp, 32735));
            self.l_z2 = (i32::from(msp) * 32735).saturating_add(l_s2);
            let l = self.l_z2.saturating_add(16384);
            let msp = mult_r(self.mp, -28180);
            self.mp = (l >> 15) as i16;
            add(self.mp, msp)
        })
    }
}

fn lpc(s: &mut [i16; 160]) -> [i16; 8] {
    // Autocorrelation with dynamic scaling.
    let smax = s.iter().map(|v| abs(*v)).max().unwrap_or(0);
    let scal = if smax == 0 { 0 } else { 4 - norm(i32::from(smax) << 16) };
    if scal > 0 {
        let f = 16384 >> (scal - 1);
        s.iter_mut().for_each(|v| *v = mult_r(*v, f));
    }
    let l_acf: [i32; 9] = std::array::from_fn(|k| {
        (k..160).map(|i| i32::from(s[i]) * i32::from(s[i - k])).fold(0i32, i32::wrapping_add) << 1
    });
    if scal > 0 {
        s.iter_mut().for_each(|v| *v = ((i32::from(*v)) << scal) as i16);
    }
    // Schur recursion.
    let mut r = [0i16; 8];
    if l_acf[0] != 0 {
        let t = norm(l_acf[0]);
        let mut p: [i16; 9] = std::array::from_fn(|i| ((l_acf[i] << t) >> 16) as i16);
        let mut k = p;
        for n in 0..8 {
            let t = abs(p[1]);
            if p[0] < t {
                break;
            }
            r[n] = div(t, p[0]);
            if p[1] > 0 {
                r[n] = -r[n];
            }
            if n == 7 {
                break;
            }
            p[0] = add(p[0], mult_r(p[1], r[n]));
            for m in 1..=7 - n {
                let pm1 = p[m + 1];
                p[m] = add(pm1, mult_r(k[m], r[n]));
                k[m] = add(k[m], mult_r(pm1, r[n]));
            }
        }
    }
    // Log-area ratios, quantised. Nothing overflows here; with 32 bits the
    // ESP32 compiler can translate it, with 16 it cannot.
    std::array::from_fn(|i| {
        let t = i32::from(abs(r[i]));
        let t = if t < 22118 {
            t >> 1
        } else if t < 31130 {
            t - 11059
        } else {
            (t - 26112) << 2
        };
        let lar = if r[i] < 0 { -t } else { t };
        let (a, b, mac, mic) = LAR_Q[i];
        let t = (((i32::from(a) * lar) >> 15) + i32::from(b) + 256) >> 9;
        t.clamp(mic.into(), mac.into()) as i16 - mic
    })
}

/// `hist` holds the 120 reconstructed samples preceding the sub-frame.
fn ltp_params(d: &[i16; 40], hist: &[i16]) -> (i16, i16) {
    let dmax = d.iter().map(|v| abs(*v)).max().unwrap_or(0);
    let t = if dmax == 0 { 0 } else { norm(i32::from(dmax) << 16) };
    let scal = if t > 6 { 0 } else { 6 - t };
    let wt: [i32; 40] = std::array::from_fn(|i| i32::from(d[i] >> scal));
    let (mut l_max, mut nc) = (0i32, 40usize);
    for lambda in 40..=120 {
        let r: i32 = (0..40).map(|k| wt[k] * i32::from(hist[120 + k - lambda])).sum();
        if r > l_max {
            (l_max, nc) = (r, lambda);
        }
    }
    let l_max = (l_max << 1) >> (6 - scal);
    let l_power = (0..40).map(|k| i32::from(hist[120 + k - nc] >> 3).pow(2)).sum::<i32>() << 1;
    let bc = if l_max <= 0 {
        0
    } else if l_max >= l_power {
        3
    } else {
        let t = norm(l_power);
        let (r, s) = (((l_max << t) >> 16) as i16, ((l_power << t) >> 16) as i16);
        (0..3).find(|&i| r <= mult(s, DLB[i])).unwrap_or(3) as i16
    };
    (nc as i16, bc)
}

fn rpe_encode(e: &[i16; 40]) -> SubFrame {
    let x: [i16; 40] = std::array::from_fn(|k| {
        let sum: i32 = (0..11)
            .filter(|i| (5..45).contains(&(k + i)))
            .map(|i| i32::from(e[k + i - 5]) * H[i])
            .sum();
        ((sum + 4096) >> 13).clamp(-32768, 32767) as i16
    });
    let energy = |m: usize| (0..13).map(|i| i32::from(x[m + 3 * i] >> 2).pow(2)).sum::<i32>();
    let mut mc = 0;
    for m in 1..4 {
        if energy(m) > energy(mc) {
            mc = m;
        }
    }
    let xm: [i16; 13] = std::array::from_fn(|i| x[mc + 3 * i]);
    let xmax = xm.iter().map(|v| abs(*v)).max().unwrap_or(0);
    let (mut exp, mut t) = (0i16, xmax >> 9);
    while t > 0 && exp < 6 {
        exp += 1;
        t >>= 1;
    }
    let xmaxc = add(xmax >> (exp + 5), exp << 3);
    let (exp, mant) = exp_mant(xmaxc);
    let xmc = xm.map(|v| (mult(asl(v, i32::from(6 - exp)), NRFAC[mant as usize]) >> 12) + 4);
    SubFrame { nc: 0, bc: 0, mc: mc as i16, xmaxc, xmc }
}

pub struct Decoder {
    nrp: i16,
    lar: [i16; 8],
    v: [i16; 9],
    drp: [i16; 160],
    msr: i16,
}

impl Default for Decoder {
    fn default() -> Self {
        Self { nrp: 40, lar: [0; 8], v: [0; 9], drp: [0; 160], msr: 0 }
    }
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes one 65-byte WAV49 block; every bit pattern is valid input.
    pub fn decode_block(&mut self, block: &[u8; BLOCK_BYTES]) -> [i16; BLOCK_SAMPLES] {
        let mut r = BitReader { buf: block, pos: 0 };
        let mut out = [0; BLOCK_SAMPLES];
        for frame in out.chunks_exact_mut(FRAME_SAMPLES) {
            let p = Params::read(&mut r);
            self.decode_frame(&p, frame);
        }
        out
    }

    fn decode_frame(&mut self, p: &Params, out: &mut [i16]) {
        for (j, s) in p.sub.iter().enumerate() {
            let erp = rpe_decode(s);
            if (40..=120).contains(&s.nc) {
                self.nrp = s.nc;
            }
            let brp = QLB[s.bc as usize];
            for k in 0..40 {
                self.drp[120 + k] =
                    add(erp[k], mult_r(brp, self.drp[120 + k - self.nrp as usize]));
            }
            out[j * 40..(j + 1) * 40].copy_from_slice(&self.drp[120..]);
            self.drp.copy_within(40.., 0);
        }
        let cur = decode_lar(&p.larc);
        for (from, to, rrp) in segments(&self.lar, &cur) {
            for s in &mut out[from..to] {
                let mut sri = *s;
                for i in (0..8).rev() {
                    sri = sub(sri, mult_r(rrp[i], self.v[i]));
                    self.v[i + 1] = add(self.v[i], mult_r(rrp[i], sri));
                }
                self.v[0] = sri;
                *s = sri;
            }
        }
        self.lar = cur;
        for s in out {
            self.msr = add(*s, mult_r(self.msr, 28180));
            *s = add(self.msr, self.msr) & !7;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize) -> impl Iterator<Item = u8> {
        let mut x = 0x1234_5678u32;
        std::iter::repeat_with(move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .take(n)
    }

    #[test]
    fn tone_survives_round_trip() {
        let (mut e, mut d) = (Encoder::new(), Decoder::new());
        let (mut sig, mut err) = (0f64, 0f64);
        for b in 0..50 {
            let pcm: [i16; 320] = std::array::from_fn(|i| {
                ((((b * 320 + i) as f64) * 440.0 * std::f64::consts::TAU / 8000.0).sin() * 12000.0)
                    as i16
            });
            let out = d.decode_block(&e.encode_block(&pcm));
            if b > 2 {
                for i in 0..320 {
                    sig += f64::from(pcm[i]).powi(2);
                    err += (f64::from(pcm[i]) - f64::from(out[i])).powi(2);
                }
            }
        }
        assert!(sig / err > 10.0, "snr {}", sig / err);
    }

    #[test]
    fn arbitrary_input_never_panics() {
        let mut d = Decoder::new();
        let bytes: Vec<u8> = noise(BLOCK_BYTES * 3000).collect();
        for c in bytes.chunks_exact(BLOCK_BYTES) {
            d.decode_block(c.try_into().unwrap());
        }
        let mut e = Encoder::new();
        for c in bytes.chunks_exact(640) {
            e.encode_block(&std::array::from_fn(|i| i16::from_le_bytes([c[2 * i], c[2 * i + 1]])));
        }
        for v in [i16::MIN, i16::MAX, 0] {
            for sq in [1, 7, 40] {
                e.encode_block(&std::array::from_fn(|i| if (i / sq) % 2 == 0 { v } else { !v }));
            }
        }
    }
}
