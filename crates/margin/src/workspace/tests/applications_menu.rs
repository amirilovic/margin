//! Margin › Add to applications menu…: the alert and the files it leaves.
#![cfg(target_os = "linux")]

use super::*;

fn open_window(cx: &mut TestAppContext) -> (Entity<MarginWindow>, &mut VisualTestContext) {
    init(cx);
    let f = Fixture::new();
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    (view, cx)
}

#[gpui::test]
fn adding_writes_the_entry_and_the_alert_names_it(cx: &mut TestAppContext) {
    let (view, cx) = open_window(cx);
    let tmp = tempfile::tempdir().unwrap();
    let appdir = tmp.path().join("mnt");
    let source = crate::desktop_entry::icon_source(&appdir, 256);
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, "png").unwrap();
    let data = tmp.path().join("data");
    let image = tmp.path().join("Margin.AppImage");
    let globs = tmp.path().join("globs2");
    std::fs::write(&globs, "50:text/plain:*.txt\n").unwrap();
    view.update_in(cx, |this, window, cx| {
        this.add_to_applications_menu_at(
            Some((image.clone(), appdir.clone())),
            data.clone(),
            vec![globs.clone()],
            window,
            cx,
        )
    });
    cx.run_until_parked();
    // The writing runs off the UI thread.
    for _ in 0..200 {
        if cx.pending_prompt().is_some() {
            break;
        }
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(10));
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (message, detail) = cx.pending_prompt().expect("the result alert");
    assert_eq!(message, "Added Margin to the applications menu.");
    assert!(detail.contains("margin.desktop"), "{detail}");
    cx.simulate_prompt_answer("OK");
    let entry = std::fs::read_to_string(data.join("applications/margin.desktop")).unwrap();
    assert!(
        entry.contains(&format!("Exec=\"{}\" %F", image.display())),
        "{entry}"
    );
    assert!(entry.contains("MimeType=text/plain;"), "{entry}");
    assert!(data.join("icons/hicolor/256x256/apps/margin.png").is_file());
}

#[gpui::test]
fn outside_an_appimage_there_is_nothing_to_add(cx: &mut TestAppContext) {
    let (view, cx) = open_window(cx);
    let tmp = tempfile::tempdir().unwrap();
    view.update_in(cx, |this, window, cx| {
        this.add_to_applications_menu_at(None, tmp.path().join("data"), vec![], window, cx)
    });
    cx.run_until_parked();
    let (message, _) = cx.pending_prompt().expect("the alert");
    assert_eq!(
        message,
        "Margin is not running from an AppImage, so there is no entry to add."
    );
    cx.simulate_prompt_answer("OK");
    assert!(!tmp.path().join("data").exists());
}
