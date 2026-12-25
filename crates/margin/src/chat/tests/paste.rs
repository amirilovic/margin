//! What a paste does in the composer: pictures in any format, long text and long drafts.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::time::{Duration, Instant};

use gpui::{Entity, ImageFormat, TestAppContext, VisualTestContext};
use margin_agent::DataDir;
use margin_agent::chat_store::{ChatStore, QueuedDraft};
use margin_agent::policy::{PermissionPolicy, canonical};

use super::{
    Fixture, NOTES, agent_text, chat, focus_composer, init, open_window, send, user_attachments,
    wait_idle,
};
use crate::chat::{ChatItem, ChatPanel};

/// The handler must return before the write ends: well under a frame's worth of work.
const HANDLER_BUDGET: Duration = Duration::from_millis(50);

/// 4x2 RGBA pixels with semi-transparent ones.
fn source_pixels() -> Vec<u8> {
    vec![
        200, 100, 50, 128, 10, 20, 30, 255, 255, 0, 0, 64, 0, 255, 0, 200, //
        0, 0, 255, 1, 90, 180, 45, 128, 255, 255, 255, 0, 128, 128, 128, 254,
    ]
}

/// A TIFF written the way arboard 3.7 puts an image on the macOS pasteboard: an NSImage made
/// from a CGImage with `CGImageAlphaInfo::Last`, as its TIFF representation.
// arboard 3.7 calls the same functions, so the test does too.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn arboard_tiff(pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
    use objc2::AllocAnyThread;
    use objc2_app_kit::NSImage;
    use objc2_core_graphics::{
        CGBitmapInfo, CGColorRenderingIntent, CGColorSpaceCreateDeviceRGB,
        CGDataProviderCreateWithData, CGImageAlphaInfo, CGImageCreate,
    };
    use objc2_foundation::NSSize;
    use std::ffi::c_void;
    use std::ptr::{self, NonNull};

    // The pixels outlive the image: the test leaks them.
    let leaked: &'static [u8] = Box::leak(pixels.to_vec().into_boxed_slice());
    unsafe extern "C-unwind" fn release(_: *mut c_void, _: NonNull<c_void>, _: usize) {}
    unsafe {
        let provider = CGDataProviderCreateWithData(
            ptr::null_mut(),
            leaked.as_ptr() as *const c_void,
            leaked.len(),
            Some(release),
        )
        .unwrap();
        let colorspace = CGColorSpaceCreateDeviceRGB().unwrap();
        let image = CGImageCreate(
            width,
            height,
            8,
            32,
            4 * width,
            Some(&colorspace),
            CGBitmapInfo::ByteOrderDefault | CGBitmapInfo(CGImageAlphaInfo::Last.0),
            Some(&provider),
            ptr::null_mut(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
        .unwrap();
        let size = NSSize {
            width: width as f64,
            height: height as f64,
        };
        let image = NSImage::initWithCGImage_size(NSImage::alloc(), &image, size);
        image.TIFFRepresentation().unwrap().to_vec()
    }
}

/// A 24-bit BMP with the opaque pixels of `source_pixels`.
fn bmp(pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
    let row_len = (width * 3).div_ceil(4) * 4;
    let mut data = Vec::new();
    // Bottom row first, pixels as BGR.
    for y in (0..height).rev() {
        let mut row = Vec::new();
        for x in 0..width {
            let p = &pixels[(y * width + x) * 4..];
            row.extend([p[2], p[1], p[0]]);
        }
        row.resize(row_len, 0);
        data.extend(row);
    }
    let mut b = vec![b'B', b'M'];
    b.extend((54 + data.len() as u32).to_le_bytes());
    b.extend([0; 4]);
    b.extend(54u32.to_le_bytes());
    b.extend(40u32.to_le_bytes());
    b.extend((width as i32).to_le_bytes());
    b.extend((height as i32).to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(24u16.to_le_bytes());
    b.extend([0; 24]);
    b.extend(data);
    b
}

/// The RGBA pixels of a PNG file.
fn decode_png(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf
            .chunks(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        other => panic!("unexpected {other:?}"),
    };
    (info.width, info.height, rgba)
}

fn composer_text(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> String {
    chat.read_with(cx, |chat, cx| chat.composer.read(cx).value().to_string())
}

fn error_lines(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Vec<String> {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .filter_map(|i| match i {
                ChatItem::Error { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}

/// Pastes `item` through the composer's paste action and returns the attachments.
fn paste_item(
    chat: &Entity<ChatPanel>,
    item: gpui::ClipboardItem,
    cx: &mut VisualTestContext,
) -> Vec<margin_agent::chat_store::Attachment> {
    focus_composer(chat, cx);
    cx.write_to_clipboard(item);
    cx.simulate_keystrokes("secondary-v");
    cx.run_until_parked();
    chat.read_with(cx, |chat, _| chat.attachments().to_vec())
}

fn paste_text(
    chat: &Entity<ChatPanel>,
    text: &str,
    cx: &mut VisualTestContext,
) -> Vec<margin_agent::chat_store::Attachment> {
    paste_item(chat, gpui::ClipboardItem::new_string(text.to_string()), cx)
}

/// Calls the paste handler as the composer does, and times it. The write has not ended when it
/// returns: the attachment shows up only after the background work ran.
fn timed_paste(
    chat: &Entity<ChatPanel>,
    text: &str,
    cx: &mut VisualTestContext,
) -> Vec<margin_agent::chat_store::Attachment> {
    let item = gpui::ClipboardItem::new_string(text.to_string());
    let started = Instant::now();
    let taken = cx.update(|_, cx| chat.update(cx, |chat, cx| chat.paste(&item, cx)));
    let took = started.elapsed();
    assert!(taken, "the paste was left to the composer");
    assert!(took < HANDLER_BUDGET, "the handler took {took:?}");
    assert!(
        chat.read_with(cx, |chat, _| chat.attachments().is_empty()),
        "the attachment came before the background write"
    );
    cx.run_until_parked();
    chat.read_with(cx, |chat, _| chat.attachments().to_vec())
}

fn assert_png_pixels(chip: &margin_agent::chat_store::Attachment, source: &[u8]) {
    assert_eq!(chip.name, "Screenshot");
    assert_eq!(chip.path.extension().unwrap(), "png", "{:?}", chip.path);
    assert_eq!(chip.image.as_deref(), Some("image/png"));
    let (w, h, got) = decode_png(&std::fs::read(&chip.path).unwrap());
    assert_eq!((w, h), (4, 2));
    for (i, (g, s)) in got.chunks(4).zip(source.chunks(4)).enumerate() {
        assert_eq!(g[3], s[3], "alpha of pixel {i}: {g:?} against {s:?}");
        for c in 0..3 {
            assert!(
                g[c].abs_diff(s[c]) <= 1,
                "colour {c} of pixel {i}: {g:?} against {s:?}"
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_tiff_from_arboard_is_attached_once_as_a_png(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    let source = source_pixels();
    let tiff = arboard_tiff(&source, 4, 2);
    let chips = paste_item(
        &chat,
        gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(ImageFormat::Tiff, tiff)),
        cx,
    );
    assert_eq!(chips.len(), 1, "{chips:?}");
    assert!(chips[0].path.starts_with(&f.home), "{:?}", chips[0].path);
    assert_png_pixels(&chips[0], &source);
    assert_eq!(composer_text(&chat, cx), "");
    assert!(error_lines(&chat, cx).is_empty());
}

#[gpui::test]
fn a_bmp_is_attached_once_as_a_png(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    let mut source = source_pixels();
    for p in source.chunks_mut(4) {
        p[3] = 255;
    }
    let chips = paste_item(
        &chat,
        gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
            ImageFormat::Bmp,
            bmp(&source, 4, 2),
        )),
        cx,
    );
    assert_eq!(chips.len(), 1, "{chips:?}");
    assert_png_pixels(&chips[0], &source);
}

#[gpui::test]
fn a_picture_that_cannot_be_read_is_one_error_line(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    let chips = paste_item(
        &chat,
        gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
            ImageFormat::Tiff,
            b"II*\0 not really a tiff".to_vec(),
        )),
        cx,
    );
    assert!(chips.is_empty(), "{chips:?}");
    let errors = error_lines(&chat, cx);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("Margin could not read the pasted picture: "),
        "{errors:?}"
    );
    assert!(errors[0].len() > "Margin could not read the pasted picture: .".len());
}

#[gpui::test]
fn a_five_megabyte_svg_is_attached_without_stopping_the_window(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    let mut svg = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\">");
    while svg.len() < 5_000_000 {
        svg.push_str("<image href=\"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAFklEQVR4nGP4z8DAwMDAxMDAwMDAAAANHQEDasKb6QAAAABJRU5ErkJggg==\"/>");
    }
    svg.push_str("</svg>");
    focus_composer(&chat, cx);
    let chips = timed_paste(&chat, &svg, cx);
    assert_eq!(chips.len(), 1, "{chips:?}");
    assert_eq!(chips[0].name, "Pasted SVG");
    assert_eq!(chips[0].path.extension().unwrap(), "svg");
    assert_eq!(chips[0].image, None);
    assert!(std::fs::read_to_string(&chips[0].path).unwrap() == svg);
    assert_eq!(composer_text(&chat, cx), "");
}

#[gpui::test]
fn a_text_over_the_limits_is_attached_and_one_under_goes_in(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);

    for text in ["a".repeat(4001), vec!["short"; 61].join("\n")] {
        let before = chat.read_with(cx, |chat, _| chat.attachments().len());
        let chips = paste_text(&chat, &text, cx);
        assert_eq!(chips.len(), before + 1, "{chips:?}");
        let chip = chips.last().unwrap();
        assert_eq!(chip.name, "Pasted text");
        assert_eq!(chip.path.extension().unwrap(), "txt");
        assert_eq!(std::fs::read_to_string(&chip.path).unwrap(), text);
        assert_eq!(composer_text(&chat, cx), "");
    }

    // At the limits the text goes in as before, and nothing is attached.
    let count = chat.read_with(cx, |chat, _| chat.attachments().len());
    for text in ["b".repeat(4000), vec!["x"; 60].join("\n")] {
        let chips = paste_text(&chat, &text, cx);
        assert_eq!(chips.len(), count);
        assert_eq!(composer_text(&chat, cx), text);
        cx.update(|window, cx| chat.update(cx, |chat, cx| chat.set_draft("", window, cx)));
    }
    let small_svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect/></svg>";
    let chips = paste_text(&chat, small_svg, cx);
    assert_eq!(chips.len(), count);
    assert_eq!(composer_text(&chat, cx), small_svg);
}

#[gpui::test]
fn a_ten_megabyte_text_is_attached_after_the_background_write(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    let text = "word ".repeat(2_000_000);
    let chips = timed_paste(&chat, &text, cx);
    assert_eq!(chips.len(), 1);
    assert_eq!(chips[0].name, "Pasted text");
    assert_eq!(
        std::fs::metadata(&chips[0].path).unwrap().len() as usize,
        text.len()
    );
    assert_eq!(composer_text(&chat, cx), "");
}

#[gpui::test]
fn a_pasted_text_goes_to_the_agent_as_a_resource_and_stays_readable(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    let small = vec!["a line of text"; 130].join("\n");
    let large = "x".repeat(200_000);
    paste_text(&chat, &small, cx);
    let chips = paste_text(&chat, &large, cx);
    assert_eq!(chips.len(), 2, "{chips:?}");
    send(&chat, "echo the pastes", cx);
    wait_idle(&chat, cx);
    let reply = agent_text(&chat, cx);
    assert!(
        reply.contains("[embedded pasted-") && reply.contains(".txt] [link Pasted text]"),
        "{reply}"
    );
    let sent = user_attachments(&chat, cx);
    assert_eq!(sent.len(), 2);

    // The agent may read the large file for this document, and not for another one's chat.
    let policy = cx.update(|_, cx| crate::agents::AgentHub::global(cx).unwrap().policy());
    let path = canonical(&sent[1].path);
    assert!(policy.allow_read(&canonical(&md), &path));
    // The Fixture keeps its data folder inside its work folder, so the other document lives
    // in a folder of its own.
    let elsewhere = tempfile::tempdir().unwrap();
    let other = elsewhere.path().join("other.md");
    assert!(!policy.allow_read(&canonical(&other), &path));
}

#[test]
fn the_policy_reads_the_documents_folder_and_its_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let data = DataDir::new(dir.path());
    let policy = crate::agents::AppPolicy::new(data.clone());
    let doc = canonical(&dir.path().join("work").join("a.md"));
    let other = canonical(&dir.path().join("work").join("b.md"));
    let mine = margin_agent::chat_store::attachments_dir(&data, &doc);
    std::fs::create_dir_all(&mine).unwrap();
    let file = canonical(&mine.join("pasted-1.txt"));
    assert!(policy.allow_read(&doc, &file));
    assert!(policy.allow_read(&doc, &canonical(&doc.with_file_name("c.txt"))));
    assert!(!policy.allow_read(&other, &file));
    assert!(!policy.allow_read(&doc, Path::new("/etc/hosts")));
}

#[gpui::test]
fn a_tab_with_no_file_keeps_nothing_and_says_so_once(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    chat.update_in(cx, |chat, window, cx| chat.set_path(None, window, cx));
    cx.run_until_parked();

    let chips = paste_text(&chat, &"a".repeat(5000), cx);
    assert!(chips.is_empty());
    assert_eq!(composer_text(&chat, cx), "");
    let errors = error_lines(&chat, cx);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].starts_with("Save the file first"), "{errors:?}");

    let chips = paste_item(
        &chat,
        gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
            ImageFormat::Png,
            super::tiny_png(),
        )),
        cx,
    );
    assert!(chips.is_empty());
    let errors = error_lines(&chat, cx);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[1].starts_with("Save the file first"), "{errors:?}");
}

#[gpui::test]
fn a_one_megabyte_queued_message_comes_back_as_an_attachment(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let text = "queued words ".repeat(80_000);
    ChatStore::new(&DataDir::new(&f.home))
        .save_queue(
            &canonical(&md),
            &[QueuedDraft {
                text: text.clone(),
                quote: None,
                attachments: vec![],
            }],
        )
        .unwrap();
    let started = Instant::now();
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let took = started.elapsed();
    assert!(took < Duration::from_millis(200), "opening took {took:?}");
    let chat = chat(&view, cx);
    cx.run_until_parked();
    assert!(composer_text(&chat, cx).len() <= 64 * 1024);
    let chips = chat.read_with(cx, |chat, _| chat.attachments().to_vec());
    assert_eq!(chips.len(), 1, "{chips:?}");
    assert_eq!(chips[0].name, "Pasted text");
    assert_eq!(std::fs::read_to_string(&chips[0].path).unwrap(), text);
}

#[gpui::test]
fn a_long_draft_without_a_file_is_cut_to_64_kb_with_one_line(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    chat.update_in(cx, |chat, window, cx| chat.set_path(None, window, cx));
    let text = "abcdefghij".repeat(100_000);
    cx.update(|window, cx| chat.update(cx, |chat, cx| chat.set_draft(&text, window, cx)));
    cx.run_until_parked();
    assert_eq!(composer_text(&chat, cx), text[..64 * 1024]);
    let errors = error_lines(&chat, cx);
    assert_eq!(
        errors,
        ["Margin kept the first 64 KB of the draft.".to_string()]
    );
    assert!(chat.read_with(cx, |chat, _| chat.attachments().is_empty()));
}
