//! Decodes a video through the system's decoder and writes or checks reference pictures. It is how
//! the Windows software decoder is compared with VideoToolbox on a Mac (scenario S7 of #109):
//!
//!   decode_frames <video> <folder> write     decodes every frame, writes the first, a middle and
//!                                            the last as raw RGBA files in <folder>
//!   decode_frames <video> <folder> compare   decodes every frame, and reports the PSNR of those
//!                                            three against the files in <folder> (fails below 35 dB)
//!
//! Every frame must decode: the run fails at the first one that does not. A hand tool, not part of
//! CI: it needs the fixtures that `fixtures/make_fixtures.sh` makes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;

use filmcraft_media::FrameRequest;

fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let mut sum = 0f64;
    let mut n = 0u64;
    for (p, q) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        for c in 0..3 {
            let d = f64::from(p[c]) - f64::from(q[c]);
            sum += d * d;
            n += 1;
        }
    }
    if sum == 0.0 {
        return f64::INFINITY;
    }
    10.0 * (255.0 * 255.0 * n as f64 / sum).log10()
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().collect();
    let [_, video, folder, mode] = &args[..] else {
        eprintln!("usage: decode_frames <video> <folder> write|compare");
        std::process::exit(2);
    };
    let folder = PathBuf::from(folder);
    let stem = std::path::Path::new(video)
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let hardware = filmcraft_platform::register();
    let system = filmcraft_os_codecs::register();
    println!("system codecs registered: {system}; hardware decoding: {hardware:?}");
    let bytes = std::fs::read(video).unwrap();
    let source = filmcraft_codecs::open_bytes("clip.mp4", Arc::from(bytes)).unwrap();
    let info = source.info().clone();
    let v = info.video.clone().unwrap();
    let frame = v.frame_rate.frame_duration();
    let count = (info.duration.seconds() * v.frame_rate.as_f64()).round() as i64;
    println!(
        "{}x{} {} at {} fps, {count} frames",
        v.width,
        v.height,
        v.codec,
        v.frame_rate.as_f64()
    );
    let keep = [0, count / 2, count - 1];
    let mut kept = Vec::new();
    let start = std::time::Instant::now();
    for i in 0..count {
        let got = source
            .video_frame(FrameRequest::full(frame * i))
            .unwrap_or_else(|e| panic!("frame {i} did not decode: {e}"));
        if keep.contains(&i) {
            kept.push((i, got.width, got.height, got.to_rgba8()));
        }
    }
    println!(
        "decoded {count} frames in {:.1} s",
        start.elapsed().as_secs_f64()
    );
    println!(
        "decoder: {}",
        filmcraft_codecs::hw::hw_backend().unwrap_or("none reported")
    );
    let stats = filmcraft_codecs::hw::hw_stats();
    println!(
        "hardware counters: {} frames, {} sessions, {} declined, {} fallbacks",
        stats.frames, stats.sessions, stats.declined, stats.fallbacks
    );
    let mut worst = f64::INFINITY;
    for (i, w, h, rgba) in kept {
        let path = folder.join(format!("{stem}-{i}.rgba"));
        if mode == "write" {
            let mut out = Vec::with_capacity(8 + rgba.len());
            out.extend_from_slice(&w.to_le_bytes());
            out.extend_from_slice(&h.to_le_bytes());
            out.extend_from_slice(&rgba);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(&path, out).unwrap();
            println!("wrote {}", path.display());
        } else {
            let reference = std::fs::read(&path).unwrap();
            let (rw, rh) = (
                u32::from_le_bytes(reference[0..4].try_into().unwrap()),
                u32::from_le_bytes(reference[4..8].try_into().unwrap()),
            );
            assert_eq!(
                (rw, rh),
                (w, h),
                "frame {i}: size differs from the reference"
            );
            let db = psnr(&rgba, &reference[8..]);
            println!("frame {i}: {db:.2} dB");
            worst = worst.min(db);
        }
    }
    if mode == "compare" {
        assert!(
            worst >= 35.0,
            "the worst picture is {worst:.2} dB, below 35 dB"
        );
        println!("every compared picture is at least 35 dB: ok");
    }
}
