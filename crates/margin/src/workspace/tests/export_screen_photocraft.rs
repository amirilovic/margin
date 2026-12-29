//! File > Export on a PNG that shows in Preview, against the real PhotoCraft extension: the tab
//! switches to Edit and PhotoCraft's editor starts with the export screen declared. Skipped, with
//! a printed line, when `photocraft-margin` is not built (`cargo build -p photocraft-margin` in
//! `extensions/photocraft`). It needs the Mach check-in, so it runs on macOS.
//!
//! The screen itself is drawn by PhotoCraft's egui inside the tab's surface, which these tests
//! cannot see. Its opening is tested in the extension (`export_screen_tests.rs`).

#![allow(clippy::panic)]
#![cfg(target_os = "macos")]

use std::time::{Duration, Instant};

use super::*;
use crate::extensions::manifest::load_extension;
use crate::menus::ShowExportScreen;

fn photocraft_binary() -> Option<PathBuf> {
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug");
    let exe = std::env::current_exe().ok()?;
    std::iter::once(own.as_path())
        .chain(exe.ancestors())
        .map(|dir| dir.join("photocraft-margin"))
        .find(|candidate| candidate.is_file())
}

#[gpui::test]
fn file_export_on_a_png_in_preview_switches_to_edit_and_the_editor_has_an_export_screen(
    cx: &mut TestAppContext,
) {
    let Some(binary) = photocraft_binary() else {
        eprintln!("skipped: photocraft-margin is not built");
        return;
    };
    init(cx);
    cx.executor().allow_parking();
    let f = Fixture::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/photocraft");
    let extension = f.dir.path().join("extensions/photocraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(&binary, extension.join("bin/photocraft-margin")).unwrap();
    let editor = load_extension(&extension).unwrap();
    cx.update(|cx| ExtensionHost::init_with(editor, cx));
    let png = f.file(
        "sky.png",
        &std::fs::read(source.join("fixtures/photo.png")).unwrap(),
    );
    let (view, cx, _tx) = super::open(cx, &f.home, vec![png.clone()]);
    view.read_with(cx, |this, _| {
        assert!(this.is_previewing(0), "a PNG opens in Preview");
    });
    cx.update(|window, cx| window.dispatch_action(Box::new(ShowExportScreen), cx));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        let done = view.read_with(cx, |this, cx| {
            !this.is_previewing(0)
                && this
                    .extension_view_at(0)
                    .is_some_and(|v| *v.read(cx).status() == Status::Running)
        });
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the tab did not switch to Edit and start PhotoCraft"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    view.read_with(cx, |this, cx| {
        assert!(
            this.extension_view_at(0)
                .is_some_and(|v| v.read(cx).has_export_screen()),
            "PhotoCraft declares its export screen"
        );
    });
    assert_eq!(
        std::fs::read(&png).unwrap(),
        std::fs::read(source.join("fixtures/photo.png")).unwrap(),
        "nothing was written"
    );
}
