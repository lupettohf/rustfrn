//! Minimal WAV reader/writer: PCM (8/16/24 bit, float) and GSM 06.10 (format
//! 0x31). Stereo is mixed down.
use crate::gsm::{Decoder, BLOCK_BYTES, BLOCK_SAMPLES};
use std::io::{self, Seek, SeekFrom, Write};

/// Refuse sound files larger than this (about 35 minutes of 8 kHz PCM).
pub const MAX_FILE: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundData {
    /// Mono samples at the given rate.
    Pcm { rate: u32, samples: Vec<i16> },
    /// Raw WAV49 blocks, always 8 kHz mono.
    Gsm(Vec<[u8; BLOCK_BYTES]>),
}

impl SoundData {
    pub fn rate(&self) -> u32 {
        match self {
            Self::Pcm { rate, .. } => *rate,
            Self::Gsm(_) => 8000,
        }
    }
    pub fn into_samples(self) -> (u32, Vec<i16>) {
        match self {
            Self::Pcm { rate, samples } => (rate, samples),
            Self::Gsm(blocks) => {
                let mut d = Decoder::new();
                (8000, blocks.iter().flat_map(|b| d.decode_block(b)).collect())
            }
        }
    }
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_owned())
}

pub fn read_file(path: &std::path::Path) -> io::Result<SoundData> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(bad("not a regular file"));
    }
    if meta.len() > MAX_FILE {
        return Err(bad("sound file is too large"));
    }
    parse(&std::fs::read(path)?)
}

pub fn parse(d: &[u8]) -> io::Result<SoundData> {
    if d.len() < 12 || &d[..4] != b"RIFF" || &d[8..12] != b"WAVE" {
        return Err(bad("unknown audio format"));
    }
    let u16_at = |b: &[u8], o: usize| b.get(o..o + 2).map(|x| u16::from_le_bytes([x[0], x[1]]));
    let u32_at = |b: &[u8], o: usize| {
        b.get(o..o + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
    };
    let mut rest = &d[12..];
    let mut fmt = None;
    while rest.len() >= 8 {
        let len = u32_at(rest, 4).unwrap_or(0) as usize;
        let body = &rest[8..rest.len().min(len.saturating_add(8))];
        match &rest[..4] {
            b"fmt " => {
                let f = |o| u16_at(body, o).ok_or_else(|| bad("truncated format chunk"));
                let rate = u32_at(body, 4).ok_or_else(|| bad("truncated format chunk"))?;
                // The extensible format names the real one in its sub-format field.
                let tag = if f(0)? == 0xFFFE { f(24)? } else { f(0)? };
                fmt = Some((tag, f(2)?, rate, u16_at(body, 14).unwrap_or(0)));
            }
            b"data" => {
                let (tag, channels, rate, bits) = fmt.ok_or_else(|| bad("missing format chunk"))?;
                if !(1..=2).contains(&channels) {
                    return Err(bad("is not mono"));
                }
                if !(1000..=192_000).contains(&rate) {
                    return Err(bad("has incorrect sample rate"));
                }
                let pcm = |width: usize, f: &dyn Fn(&[u8]) -> i32| {
                    let ch = usize::from(channels);
                    let mix = |c: &[u8]| c.chunks_exact(width).map(f).sum::<i32>() / ch as i32;
                    SoundData::Pcm { rate, samples: body.chunks_exact(width * ch).map(|c| mix(c) as i16).collect() }
                };
                let data = match (tag, bits) {
                    (1, 16) => pcm(2, &|c| i32::from(i16::from_le_bytes([c[0], c[1]]))),
                    (1, 8) => pcm(1, &|c| (i32::from(c[0]) - 128) << 8),
                    (1, 24) => pcm(3, &|c| i32::from(i16::from_le_bytes([c[1], c[2]]))),
                    (3, 32) => pcm(4, &|c| {
                        // The cast saturates and turns NaN into silence.
                        i32::from((f32::from_le_bytes([c[0], c[1], c[2], c[3]]) * 32_767.0) as i16)
                    }),
                    (0x31, _) if channels != 1 => return Err(bad("is not mono")),
                    (0x31, _) if rate == 8000 => SoundData::Gsm(
                        body.chunks_exact(BLOCK_BYTES)
                            .map(|c| {
                                let mut b = [0; BLOCK_BYTES];
                                b.copy_from_slice(c);
                                b
                            })
                            .collect(),
                    ),
                    (0x31, _) => return Err(bad("has sample rate not 8000 hz")),
                    _ => return Err(bad("has unknown audio format")),
                };
                return Ok(data);
            }
            _ => {}
        }
        let next = len.saturating_add(8).saturating_add(len & 1);
        rest = rest.get(next..).unwrap_or(&[]);
    }
    Err(bad("no sound data"))
}

/// Streaming writer for GSM WAV files; sizes are patched by `finish`.
pub struct GsmWriter<W: Write + Seek> {
    out: W,
    blocks: u32,
}

impl<W: Write + Seek> GsmWriter<W> {
    pub fn new(mut out: W) -> io::Result<Self> {
        out.write_all(&Self::header(0))?;
        Ok(Self { out, blocks: 0 })
    }
    fn header(blocks: u32) -> [u8; 60] {
        let data = blocks.saturating_mul(BLOCK_BYTES as u32);
        let mut h = [0; 60];
        let mut put = |o: usize, b: &[u8]| h[o..o + b.len()].copy_from_slice(b);
        put(0, b"RIFF");
        put(4, &(52 + data + (data & 1)).to_le_bytes());
        put(8, b"WAVEfmt ");
        put(16, &20u32.to_le_bytes());
        put(20, &0x31u16.to_le_bytes());
        put(22, &1u16.to_le_bytes());
        put(24, &8000u32.to_le_bytes());
        put(28, &1625u32.to_le_bytes());
        put(32, &65u16.to_le_bytes());
        put(36, &2u16.to_le_bytes());
        put(38, &320u16.to_le_bytes());
        put(40, b"fact");
        put(44, &4u32.to_le_bytes());
        put(48, &blocks.saturating_mul(BLOCK_SAMPLES as u32).to_le_bytes());
        put(52, b"data");
        put(56, &data.to_le_bytes());
        h
    }
    pub fn write(&mut self, block: &[u8; BLOCK_BYTES]) -> io::Result<()> {
        self.out.write_all(block)?;
        self.blocks += 1;
        Ok(())
    }
    pub fn finish(mut self) -> io::Result<W> {
        if self.blocks % 2 == 1 {
            self.out.write_all(&[0])?;
        }
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&Self::header(self.blocks))?;
        self.out.flush()?;
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gsm_round_trip() {
        let mut w = GsmWriter::new(io::Cursor::new(Vec::new())).unwrap();
        w.write(&[7; 65]).unwrap();
        w.write(&[9; 65]).unwrap();
        w.write(&[1; 65]).unwrap();
        let bytes = w.finish().unwrap().into_inner();
        assert_eq!(bytes.len() as u32, 8 + u32::from_le_bytes(bytes[4..8].try_into().unwrap()));
        assert_eq!(parse(&bytes).unwrap(), SoundData::Gsm(vec![[7; 65], [9; 65], [1; 65]]));
    }
    #[test]
    fn malformed_files_are_errors() {
        let w = GsmWriter::new(io::Cursor::new(Vec::new())).unwrap().finish().unwrap().into_inner();
        for n in 0..w.len() {
            let _ = parse(&w[..n]);
        }
        let mut huge = w.clone();
        huge[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&huge).is_err());
        assert!(parse(b"nonsense").is_err());
    }
}
