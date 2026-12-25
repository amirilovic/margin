//! Margin › Install margin command…: the alerts and what each answer leaves on disk.
#![cfg(unix)]

use super::*;

/// A fake `Margin.app` binary and an empty command folder.
struct Place {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    exe: PathBuf,
}

fn place() -> Place {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let exe = root.join("Margin.app/Contents/MacOS/margin");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "binary").unwrap();
    Place {
        dir: root.join("bin"),
        exe,
        _tmp: tmp,
    }
}

fn run(
    view: &Entity<MarginWindow>,
    exe: Option<PathBuf>,
    dir: &Path,
    path: fn() -> Option<String>,
    cx: &mut VisualTestContext,
) {
    let dir = dir.to_path_buf();
    view.update_in(cx, |this, window, cx| {
        this.install_command_at(exe, dir, path, window, cx)
    });
    cx.run_until_parked();
}

fn open_window(cx: &mut TestAppContext) -> (Entity<MarginWindow>, &mut VisualTestContext) {
    init(cx);
    let f = Fixture::new();
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    (view, cx)
}

fn path_without_dir() -> Option<String> {
    Some("/usr/bin:/bin".into())
}

#[gpui::test]
fn installing_links_the_command_and_shows_the_path_advice(cx: &mut TestAppContext) {
    let (view, cx) = open_window(cx);
    let p = place();
    run(&view, Some(p.exe.clone()), &p.dir, path_without_dir, cx);
    assert_eq!(std::fs::read_link(p.dir.join("margin")).unwrap(), p.exe);
    let (message, detail) = cx.pending_prompt().expect("the result alert");
    assert!(
        message.starts_with("Installed the margin command at ") && message.ends_with("/margin."),
        "{message}"
    );
    assert!(
        detail.contains("is not on the terminal's PATH."),
        "{detail}"
    );
    assert!(detail.contains("export PATH="), "{detail}");
    cx.simulate_prompt_answer("OK");
}

#[gpui::test]
fn no_path_advice_when_the_folder_is_on_the_path(cx: &mut TestAppContext) {
    let (view, cx) = open_window(cx);
    let p = place();
    std::fs::create_dir_all(&p.dir).unwrap();
    // The stub returns the folder through the environment of the test only.
    fn on_path() -> Option<String> {
        std::env::var("MARGIN_TEST_BIN").ok()
    }
    // SAFETY: only this test sets it, and no other thread reads it.
    unsafe { std::env::set_var("MARGIN_TEST_BIN", p.dir.display().to_string()) };
    run(&view, Some(p.exe.clone()), &p.dir, on_path, cx);
    let (message, detail) = cx.pending_prompt().expect("the result alert");
    assert!(message.starts_with("Installed"), "{message}");
    assert_eq!(detail, "");
    cx.simulate_prompt_answer("OK");
}

#[gpui::test]
fn a_second_choice_says_it_is_set_up_and_changes_nothing(cx: &mut TestAppContext) {
    let (view, cx) = open_window(cx);
    let p = place();
    run(&view, Some(p.exe.clone()), &p.dir, path_without_dir, cx);
    cx.simulate_prompt_answer("OK");
    run(&view, Some(p.exe.clone()), &p.dir, path_without_dir, cx);
    let (message, _) = cx.pending_prompt().expect("the result alert");
    assert!(
        message.starts_with("The margin command is already set up at "),
        "{message}"
    );
    cx.simulate_prompt_answer("OK");
    assert_eq!(std::fs::read_link(p.dir.join("margin")).unwrap(), p.exe);
}

#[gpui::test]
fn cancel_leaves_a_foreign_script_as_it_was_and_replace_links_over_it(cx: &mut TestAppContext) {
    let (view, cx) = open_window(cx);
    let p = place();
    std::fs::create_dir_all(&p.dir).unwrap();
    let script = p.dir.join("margin");
    std::fs::write(&script, "#!/bin/sh\necho mine\n").unwrap();

    run(&view, Some(p.exe.clone()), &p.dir, path_without_dir, cx);
    let (message, _) = cx.pending_prompt().expect("the question");
    assert!(
        message.contains("is a shell script. Replace it?"),
        "{message}"
    );
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
    assert_eq!(
        std::fs::read_to_string(&script).unwrap(),
        "#!/bin/sh\necho mine\n"
    );

    run(&view, Some(p.exe.clone()), &p.dir, path_without_dir, cx);
    cx.simulate_prompt_answer("Replace");
    cx.run_until_parked();
    assert_eq!(std::fs::read_link(&script).unwrap(), p.exe);
    let (message, _) = cx.pending_prompt().expect("the result alert");
    assert!(message.starts_with("Installed"), "{message}");
    cx.simulate_prompt_answer("OK");
}

#[gpui::test]
fn a_folder_is_reported_and_kept(cx: &mut TestAppContext) {
    let (view, cx) = open_window(cx);
    let p = place();
    std::fs::create_dir_all(p.dir.join("margin")).unwrap();
    run(&view, Some(p.exe.clone()), &p.dir, path_without_dir, cx);
    let (message, detail) = cx.pending_prompt().expect("the alert");
    assert_eq!(message, "Margin can't install the command.");
    assert!(detail.contains("is a folder"), "{detail}");
    cx.simulate_prompt_answer("OK");
    assert!(p.dir.join("margin").is_dir());
}

#[gpui::test]
fn outside_an_app_there_is_nothing_to_install(cx: &mut TestAppContext) {
    let (view, cx) = open_window(cx);
    let p = place();
    run(&view, None, &p.dir, path_without_dir, cx);
    let (message, _) = cx.pending_prompt().expect("the alert");
    assert_eq!(
        message,
        "Margin is not running from its app, so there is no command to install."
    );
    cx.simulate_prompt_answer("OK");
    assert!(!p.dir.exists());
}
