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

    fn flush(&mut self) -> filmcraft_codecs::Result<Vec<Vec<f32>>> {
        Ok(self.held.take().unwrap_or_default())
    }
}

/// `OneBehind` with `flush` left at the trait's default, which returns no samples: what a
/// decoder that does not know the hook does.
struct NoFlush(OneBehind);

impl HostAacDecoder for NoFlush {
    fn decode(&mut self, unit: &[u8]) -> filmcraft_codecs::Result<Vec<Vec<f32>>> {
        self.0.decode(unit)
    }

    fn reset(&mut self) {
        self.0.reset();
    }

    fn lag(&self) -> usize {
        1
    }
}

/// A decoder that returns each unit's samples at once and counts the calls to `flush`.
struct Counting {
    inner: ToolboxAacDecoder,
}

static FLUSHES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl HostAacDecoder for Counting {
    fn decode(&mut self, unit: &[u8]) -> filmcraft_codecs::Result<Vec<Vec<f32>>> {
        self.inner.decode(unit)
    }

    fn reset(&mut self) {
        self.inner.reset();
    }

    fn flush(&mut self) -> filmcraft_codecs::Result<Vec<Vec<f32>>> {
        FLUSHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Vec::new())
    }
}

fn counting(asc: &[u8], rate: u32) -> filmcraft_codecs::Result<Box<dyn HostAacDecoder>> {
    ToolboxAacDecoder::new(asc, rate)
        .map(|inner| Box::new(Counting { inner }) as Box<dyn HostAacDecoder>)
        .map_err(filmcraft_codecs::CodecError::Decode)
}

fn no_flush(asc: &[u8], rate: u32) -> filmcraft_codecs::Result<Box<dyn HostAacDecoder>> {
    ToolboxAacDecoder::new(asc, rate)
        .map(|inner| Box::new(NoFlush(OneBehind { inner, held: None })) as Box<dyn HostAacDecoder>)
        .map_err(filmcraft_codecs::CodecError::Decode)
}

fn behind(asc: &[u8], rate: u32) -> filmcraft_codecs::Result<Box<dyn HostAacDecoder>> {
    ToolboxAacDecoder::new(asc, rate)
        .map(|inner| Box::new(OneBehind { inner, held: None }) as Box<dyn HostAacDecoder>)
        .map_err(filmcraft_codecs::CodecError::Decode)
}

/// The decoder registration is global, so the tests that change it take turns.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn turn() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// Registers the plain AudioToolbox decoder. `register` does that only the first time it runs, so
/// a test that put another decoder in place puts this one back by name.
fn use_plain() {
    filmcraft_os_codecs::register();
    register_aac_decoder(filmcraft_os_codecs::decoder_factory);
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
    let _turn = turn();
    use_plain();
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
    use_plain();
}

fn open_file(name: &str) -> Arc<dyn MediaSource> {
    filmcraft_codecs::open_bytes("x.mp4", Arc::from(data(name))).unwrap()
}

/// The windows S3 reads: the whole sound, and its last 4096 frames after a seek.
fn tail_windows(frames: i64) -> [(i64, usize); 2] {
    [(0, frames as usize), (frames - 4096, 4096)]
}

fn worst_difference(
    got: &filmcraft_frame::AudioBuffer,
    want: &filmcraft_frame::AudioBuffer,
) -> f32 {
    assert_eq!(got.channels.len(), want.channels.len());
    got.channels
        .iter()
        .zip(&want.channels)
        .flat_map(|(g, w)| g.iter().zip(w).map(|(a, b)| (a - b).abs()))
        .fold(0.0f32, f32::max)
}

/// The sound of `name` read through `factory`'s decoder, whole and by its last window, against
/// the plain AudioToolbox read. Returns the worst difference of each window.
fn tail_differences(
    name: &str,
    frames: i64,
    factory: filmcraft_codecs::audio::HostAacFactory,
) -> Vec<f32> {
    use_plain();
    let windows = tail_windows(frames);
    let plain = open_file(name);
    let expected: Vec<_> = windows
        .iter()
        .map(|&(at, n)| plain.audio(at, n, 48_000).unwrap())
        .collect();
    register_aac_decoder(factory);
    let other = open_file(name);
    let worst = windows
        .iter()
        .zip(&expected)
        .map(|(&(at, n), want)| worst_difference(&other.audio(at, n, 48_000).unwrap(), want))
        .collect();
    use_plain();
    worst
}

#[test]
fn a_decoder_one_unit_behind_gives_the_last_unit_too() {
    let _turn = turn();
    for (name, frames) in [("tail.mp4", 48_480i64), ("onset.mp4", 120_000)] {
        for (window, worst) in tail_differences(name, frames, behind).iter().enumerate() {
            assert!(*worst < 1e-5, "{name} window {window}: differs by {worst}");
        }
    }
}

#[test]
fn without_flush_the_last_unit_is_missing() {
    let _turn = turn();
    // the control of the test above: a decoder whose `flush` returns nothing loses the last unit
    let worst = tail_differences("tail.mp4", 48_480, no_flush);
    assert!(
        worst.iter().all(|w| *w > 0.05),
        "the last unit should be missing, differences {worst:?}"
    );
}

#[test]
fn a_decoder_with_no_lag_is_never_flushed() {
    let _turn = turn();
    use_plain();
    register_aac_decoder(counting);
    FLUSHES.store(0, std::sync::atomic::Ordering::SeqCst);
    for name in ["tail.mp4", "onset.mp4"] {
        let source = open_file(name);
        source.audio(0, 130_000, 48_000).unwrap();
        // the last window after a seek, and a read past the end
        source.audio(44_384, 4_096, 48_000).unwrap();
        source.audio(48_000, 10_000, 48_000).unwrap();
    }
    assert_eq!(FLUSHES.load(std::sync::atomic::Ordering::SeqCst), 0);
    use_plain();
}
