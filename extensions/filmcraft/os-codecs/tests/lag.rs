//! The MP4 reader against a decoder that runs one access unit behind, as Microsoft's AAC decoder
//! does (macOS only: the decoder here is AudioToolbox's with a one-unit delay line in front, so
//! the reader's handling of `HostAacDecoder::lag` is checked without a Windows machine).
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::onset;
use filmcraft_codecs::audio::{HostAacDecoder, register_aac_decoder};
use filmcraft_media::MediaSource;
use filmcraft_os_codecs::ToolboxAacDecoder;

/// AudioToolbox behind a delay line: the call for unit `n` returns the samples of unit `n - 1`,
/// and the first call returns none.
struct OneBehind {
    inner: ToolboxAacDecoder,
    held: Option<Vec<Vec<f32>>>,
}

impl HostAacDecoder for OneBehind {
    fn decode(&mut self, unit: &[u8]) -> filmcraft_codecs::Result<Vec<Vec<f32>>> {
        let now = self.inner.decode(unit)?;
        let channels = now.len();
        Ok(self
            .held
            .replace(now)
            .unwrap_or_else(|| vec![Vec::new(); channels]))
    }

    fn reset(&mut self) {
        self.inner.reset();
        self.held = None;
    }

    fn lag(&self) -> usize {
        1
    }
}

fn behind(asc: &[u8], rate: u32) -> filmcraft_codecs::Result<Box<dyn HostAacDecoder>> {
    ToolboxAacDecoder::new(asc, rate)
        .map(|inner| Box::new(OneBehind { inner, held: None }) as Box<dyn HostAacDecoder>)
        .map_err(filmcraft_codecs::CodecError::Decode)
}

fn data(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name),
    )
    .unwrap()
}

fn open() -> Arc<dyn MediaSource> {
    filmcraft_codecs::open_bytes("x.mp4", Arc::from(data("onset.mp4"))).unwrap()
}

#[test]
fn a_decoder_one_unit_behind_plays_where_one_that_is_not_does() {
    filmcraft_os_codecs::register();
    let plain = open();
    // windows read in order, then a jump back and forth, as a player's seeks make
    let windows = [
        (0i64, 20_000usize),
        (20_000, 20_000),
        (3_000, 9_000),
        (60_000, 9_000),
    ];
    let expected: Vec<_> = windows
        .iter()
        .map(|&(at, n)| plain.audio(at, n, 48_000).unwrap())
        .collect();

    register_aac_decoder(behind);
    let lagging = open();
    for (&(at, n), want) in windows.iter().zip(&expected) {
        let got = lagging.audio(at, n, 48_000).unwrap();
        let worst = got.channels[0]
            .iter()
            .zip(&want.channels[0])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-5, "window at {at}: differs by {worst}");
    }
    let expected_onset: usize = String::from_utf8(data("onset.expected"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let a = onset(&lagging.audio(0, 72_000, 48_000).unwrap().channels[0], 0.2).unwrap();
    assert!(
        (a as f64 - expected_onset as f64).abs() <= 48.0,
        "onset at {a}, ffmpeg heard {expected_onset}"
    );
    filmcraft_os_codecs::register();
}
