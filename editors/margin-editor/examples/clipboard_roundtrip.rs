//! Writes a small half-transparent picture to the system clipboard, reads it back and says
//! whether the pixels and alpha match. Run by hand, never by `cargo test`:
//!
//! ```text
//! cargo run --example clipboard_roundtrip
//! ```

use margin_editor::clipboard::{Image, Pasteboard, SystemPasteboard};

fn main() {
    let width = 4;
    let height = 2;
    let mut rgba = Vec::new();
    for index in 0..width * height {
        // Alpha steps through opaque, half and quarter, so a premultiplied round trip shows.
        let alpha = [255, 128, 64, 255][index as usize % 4];
        rgba.extend_from_slice(&[200, 100 + index as u8 * 10, 50, alpha]);
    }
    let sent = Image {
        width,
        height,
        rgba,
    };
    let board = SystemPasteboard;
    if let Err(why) = board.write_image(&sent) {
        println!("write failed: {why}");
        std::process::exit(1);
    }
    println!("wrote {width}x{height}; check `osascript -e 'clipboard info'`");
    let Some(got) = board.read_image() else {
        println!("read back nothing");
        std::process::exit(1);
    };
    println!("read back {}x{}", got.width, got.height);
    let alpha_match = sent
        .rgba
        .chunks(4)
        .zip(got.rgba.chunks(4))
        .all(|(a, b)| a[3] == b[3]);
    let color_diff = sent
        .rgba
        .chunks(4)
        .zip(got.rgba.chunks(4))
        .map(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0))
        .max()
        .unwrap_or(0);
    println!("alpha unchanged: {alpha_match}");
    println!("largest colour difference: {color_diff}");
    println!("pixels identical: {}", sent == got);
    if sent != got {
        std::process::exit(1);
    }
}
