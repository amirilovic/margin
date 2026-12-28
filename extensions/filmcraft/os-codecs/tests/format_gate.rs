#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A machine without the system's H.264 or AAC encoder does not list H.264 MP4 on the export
//! screen. The gate is what `filmcraft_os_codecs::register` installs on Windows; here it is
//! installed with a probe that says the encoder is missing.

use filmcraft_export::{Format, register_format_gate};

#[test]
fn a_gate_that_says_no_hides_the_format_and_leaves_the_others() {
    let others: Vec<Format> = Format::ALL
        .iter()
        .copied()
        .filter(|f| *f != Format::H264)
        .collect();
    let before: Vec<bool> = others.iter().map(|f| f.compiled()).collect();
    register_format_gate(Format::H264, || false);
    assert!(!Format::H264.compiled());
    let after: Vec<bool> = others.iter().map(|f| f.compiled()).collect();
    assert_eq!(before, after);
}
