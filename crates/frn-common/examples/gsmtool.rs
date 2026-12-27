//! gsmtool dec|enc IN OUT : raw WAV49 blocks <-> raw s16le 8 kHz (codec comparison helper)
use frn_common::gsm::*;
fn main() -> std::io::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let d = std::fs::read(&a[2])?;
    let mut out = Vec::new();
    if a[1] == "dec" {
        let mut g = Decoder::new();
        for c in d.chunks_exact(BLOCK_BYTES) {
            out.extend(g.decode_block(c.try_into().unwrap()).iter().flat_map(|s| s.to_le_bytes()));
        }
    } else {
        let mut g = Encoder::new();
        for c in d.chunks_exact(BLOCK_SAMPLES * 2) {
            out.extend(g.encode_block(&std::array::from_fn(|i| i16::from_le_bytes([c[2 * i], c[2 * i + 1]]))));
        }
    }
    std::fs::write(&a[3], out)
}
