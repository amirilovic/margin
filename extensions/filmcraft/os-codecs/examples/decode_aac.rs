//! Decodes an ADTS AAC file with Media Foundation's decoder and prints what comes out of each
//! access unit, so the decoder's delay can be compared with another decoder's (#109):
//!
//!   decode_aac <file.aac> <out.raw>    writes channel 0 as 32-bit float little endian
//!
//! Windows only. A hand tool.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(windows)]
fn main() {
    use std::io::Write as _;
    let mut args = std::env::args().skip(1);
    let data = std::fs::read(args.next().unwrap()).unwrap();
    let mut out = std::fs::File::create(args.next().unwrap()).unwrap();
    let channels = ((u32::from(data[2]) & 1) << 2) | (u32::from(data[3]) >> 6);
    let rate_index = (data[2] >> 2) & 15;
    let rate = [
        96_000u32, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050,
    ][rate_index as usize];
    // AudioSpecificConfig for AAC-LC
    let asc = vec![
        (2 << 3) | (rate_index >> 1),
        ((rate_index & 1) << 7) | ((channels as u8) << 3),
    ];
    let mut dec = filmcraft_os_codecs::MfAacDecoder::new(&asc, rate).unwrap();
    let (mut at, mut unit, mut total) = (0usize, 0usize, 0usize);
    while at + 7 <= data.len() {
        let len = ((usize::from(data[at + 3]) & 3) << 11)
            | (usize::from(data[at + 4]) << 3)
            | (usize::from(data[at + 5]) >> 5);
        let planar = dec.decode_unit(&data[at + 7..at + len]).unwrap();
        let n = planar.first().map_or(0, Vec::len);
        if unit < 6 {
            println!("unit {unit}: {n} samples");
        }
        for s in planar.first().into_iter().flatten() {
            out.write_all(&s.to_le_bytes()).unwrap();
        }
        total += n;
        unit += 1;
        at += len;
    }
    println!("{unit} units, {total} samples out");
}

#[cfg(not(windows))]
fn main() {
    eprintln!("decode_aac needs Windows");
}
