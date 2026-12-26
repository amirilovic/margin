//! Recovery copies of unsaved changes: written while typing, restored after Margin was killed.
//!
//! A "kill" here removes the window without quitting, so nothing runs that a normal quit runs,
//! and the next window is built on the same support folder.

use std::time::Duration;

use super::*;
use crate::workspace::recovery::{Kind, Meta, RECOVERY_TABS, Saved, load_entries, write_private};

fn tabs_dir(home: &Path) -> PathBuf {
    home.join(RECOVERY_TABS)
}

/// The entry folders, sorted.
pub(super) fn entry_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(tabs_dir(home))
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    dirs.sort();
    dirs
}

fn copy_text(entry: &Path) -> String {
    std::fs::read_to_string(entry.join("copy")).unwrap()
}

fn meta_of(entry: &Path) -> Meta {
    serde_json::from_slice(&std::fs::read(entry.join("meta.json")).unwrap()).unwrap()
}

/// Lets the debounce and the longest wait pass and the write land.
pub(super) fn settle(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_secs(6));
    cx.run_until_parked();
}

pub(super) fn kill(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
}

fn active_text(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |this, cx| {
        this.active_text_editor().unwrap().read(cx).text(cx)
    })
}

fn text_of(view: &Entity<MarginWindow>, ix: usize, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |this, cx| match &this.tabs[ix].editor {
        TabEditor::Text(editor) => editor.read(cx).text(cx),
        _ => String::new(),
    })
}

fn dirty_marks(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Vec<bool> {
    view.read_with(cx, |this, cx| {
        this.tabs.iter().map(|t| t.is_dirty(cx)).collect()
    })
}

fn note_shows(view: &Entity<MarginWindow>, ix: usize, cx: &mut VisualTestContext) -> bool {
    view.read_with(cx, |this, cx| this.tabs[ix].shows_recovered_note(cx))
}

/// Opens `path`, types `typed` at its start, waits for the copy, and kills the window. Returns
/// what the editor showed.
fn type_and_kill(cx: &mut TestAppContext, f: &Fixture, path: &Path, typed: &str) -> String {
    let (view, vcx, _tx) = open(cx, &f.home, vec![path.to_path_buf()]);
    type_text(&view, typed, vcx);
    settle(vcx);
    let shown = active_text(&view, vcx);
    kill(vcx);
    shown
}

#[gpui::test]
fn markdown_edits_come_back_dirty_with_the_note_and_the_file_untouched(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"saved text\n");
    let before = f.file("before.md", b"saved text\n");
    let shown = type_and_kill(cx, &f, &notes, "typed ");
    assert_eq!(shown, "typed saved text\n");
    assert_eq!(
        std::fs::read(&notes).unwrap(),
        std::fs::read(&before).unwrap()
    );

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(tab_names(&view, vcx), ["notes.md"]);
    assert_eq!(active_text(&view, vcx), shown);
    assert_eq!(dirty_marks(&view, vcx), [true]);
    assert!(note_shows(&view, 0, vcx));
    assert_eq!(
        std::fs::read(&notes).unwrap(),
        std::fs::read(&before).unwrap()
    );
    // The copy stays until the person decides.
    assert_eq!(entry_dirs(&f.home).len(), 1);
}

#[gpui::test]
fn code_and_html_source_edits_come_back_too(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let code = f.file("lib.rs", b"fn main() {}\n");
    let page = f.file("page.html", b"<p>hi</p>\n");
    let (view, vcx, _tx) = open(cx, &f.home, vec![code.clone(), page.clone()]);
    view.update_in(vcx, |this, window, cx| this.activate(0, window, cx));
    type_text(&view, "// edited\n", vcx);
    view.update_in(vcx, |this, window, cx| this.activate(1, window, cx));
    type_text(&view, "<!-- edited -->", vcx);
    settle(vcx);
    let (code_shown, page_shown) = (text_of(&view, 0, vcx), text_of(&view, 1, vcx));
    kill(vcx);

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(tab_names(&view, vcx), ["lib.rs", "page.html"]);
    assert_eq!(text_of(&view, 0, vcx), code_shown);
    assert_eq!(text_of(&view, 1, vcx), page_shown);
    assert_eq!(dirty_marks(&view, vcx), [true, true]);
    assert_eq!(std::fs::read(&code).unwrap(), b"fn main() {}\n");
    assert_eq!(std::fs::read(&page).unwrap(), b"<p>hi</p>\n");
}

#[gpui::test]
fn an_untitled_text_tab_comes_back_untitled_dirty_and_asks_before_closing(cx: &mut TestAppContext) {
    init_with_text_editors(cx);
    let f = Fixture::new();
    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    view.update_in(vcx, |this, window, cx| this.new_default_file(window, cx));
    vcx.run_until_parked();
    type_text(&view, "# Draft\n", vcx);
    settle(vcx);
    let drafts = draft_dirs(&f.home);
    assert_eq!(drafts.len(), 1);
    let dot = drafts[0].join(".Untitled.md.recovery");
    assert_eq!(std::fs::read_to_string(&dot).unwrap(), "# Draft\n");
    // The draft file is the agent's: it is never written.
    assert!(!drafts[0].join("Untitled.md").exists());
    assert!(entry_dirs(&f.home).is_empty());
    kill(vcx);

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(tab_names(&view, vcx), ["Untitled.md"]);
    assert_eq!(untitled(&view, vcx), [true]);
    assert_eq!(active_text(&view, vcx), "# Draft\n");
    assert!(active_dirty(&view, vcx));
    vcx.simulate_keystrokes("secondary-w");
    assert!(vcx.has_pending_prompt());
    vcx.simulate_prompt_answer("Cancel");
    vcx.run_until_parked();
    assert_eq!(tab_names(&view, vcx), ["Untitled.md"]);
}

#[gpui::test]
fn four_tabs_come_back_in_order_with_the_same_one_active(cx: &mut TestAppContext) {
    init_with_text_editors(cx);
    let f = Fixture::new();
    let clean = f.file("a-clean.md", b"clean\n");
    let notes = f.file("b-notes.md", b"notes\n");
    let code = f.file("d-code.rs", b"fn a() {}\n");
    let (view, vcx, _tx) = open(cx, &f.home, vec![clean.clone(), notes.clone()]);
    type_text(&view, "edited ", vcx);
    view.update_in(vcx, |this, window, cx| this.new_default_file(window, cx));
    vcx.run_until_parked();
    type_text(&view, "untitled text", vcx);
    view.update_in(vcx, |this, window, cx| {
        this.open_path(&code, window, cx).unwrap()
    });
    vcx.run_until_parked();
    type_text(&view, "// edited\n", vcx);
    view.update_in(vcx, |this, window, cx| this.activate(2, window, cx));
    settle(vcx);
    assert_eq!(
        tab_names(&view, vcx),
        ["a-clean.md", "b-notes.md", "Untitled.md", "d-code.rs"]
    );
    assert_eq!(dirty_marks(&view, vcx), [false, true, true, true]);
    kill(vcx);

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(
        tab_names(&view, vcx),
        ["a-clean.md", "b-notes.md", "Untitled.md", "d-code.rs"]
    );
    assert_eq!(view.read_with(vcx, |this, _| this.active), Some(2));
    assert_eq!(dirty_marks(&view, vcx), [false, true, true, true]);
    assert_eq!(text_of(&view, 1, vcx), "edited notes\n");
    assert_eq!(text_of(&view, 2, vcx), "untitled text");
    assert_eq!(text_of(&view, 3, vcx), "// edited\nfn a() {}\n");
}

#[gpui::test]
fn the_copy_is_never_more_than_three_seconds_behind_continuous_typing(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"");
    let (view, vcx, _tx) = open(cx, &f.home, vec![notes]);
    let mut typed = 0;
    // One character every 200 ms for 20 s, with no pause the debounce could use.
    for _ in 0..100 {
        type_text(&view, "x", vcx);
        typed += 1;
        vcx.executor().advance_clock(Duration::from_millis(200));
        vcx.run_until_parked();
    }
    let entries = entry_dirs(&f.home);
    assert_eq!(entries.len(), 1);
    let kept = copy_text(&entries[0]).len();
    let behind = (typed - kept) as f64 * 0.2;
    assert!(kept > 0, "a copy was written while typing");
    assert!(behind <= 3.0, "the copy is {behind} s behind");
}

#[gpui::test]
fn an_unsaved_tab_with_its_copy_written_schedules_and_writes_nothing(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"x");
    let (view, vcx, _tx) = open(cx, &f.home, vec![notes]);
    type_text(&view, "y", vcx);
    settle(vcx);
    let entries = entry_dirs(&f.home);
    assert!(!view.read_with(vcx, |this, _| this.tabs[0].recovery.busy()));
    let stamp = |entry: &Path| {
        std::fs::metadata(entry.join("copy"))
            .unwrap()
            .modified()
            .unwrap()
    };
    let before = stamp(&entries[0]);
    vcx.executor().advance_clock(Duration::from_secs(60));
    vcx.run_until_parked();
    assert!(!view.read_with(vcx, |this, _| this.tabs[0].recovery.busy()));
    assert_eq!(stamp(&entries[0]), before);
}

#[gpui::test]
fn a_file_changed_on_disk_after_the_kill_shows_the_banner_and_keeps_both(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"saved\n");
    let shown = type_and_kill(cx, &f, &notes, "mine ");
    std::fs::write(&notes, "someone else\n").unwrap();

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(active_text(&view, vcx), shown);
    assert!(view.read_with(vcx, |this, _| this.tabs[0].disk_changed));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "someone else\n");
    assert_eq!(entry_dirs(&f.home).len(), 1);
    // Keep mine keeps the recovered text and the copy.
    let id = view.read_with(vcx, |this, _| this.tabs[0].id);
    view.update(vcx, |this, cx| this.keep_mine(id, cx));
    assert_eq!(active_text(&view, vcx), shown);
    assert_eq!(entry_dirs(&f.home).len(), 1);
    kill(vcx);

    // Reload shows the disk version and deletes the copy.
    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert!(view.read_with(vcx, |this, _| this.tabs[0].disk_changed
        || this.tabs[0].recovery.recovered));
    let id = view.read_with(vcx, |this, _| this.tabs[0].id);
    view.update_in(vcx, |this, window, cx| {
        this.reload_from_disk(id, window, cx)
    });
    vcx.run_until_parked();
    assert_eq!(active_text(&view, vcx), "someone else\n");
    assert!(!active_dirty(&view, vcx));
    assert!(entry_dirs(&f.home).is_empty());
}

#[gpui::test]
fn a_file_deleted_after_the_kill_opens_with_the_text_and_save_asks(cx: &mut TestAppContext) {
    init_with_text_editors(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"saved\n");
    let shown = type_and_kill(cx, &f, &notes, "mine ");
    std::fs::remove_file(&notes).unwrap();

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(tab_names(&view, vcx), ["notes.md"]);
    assert_eq!(active_text(&view, vcx), shown);
    assert!(view.read_with(vcx, |this, _| this.tabs[0].missing));
    assert!(active_dirty(&view, vcx));
    vcx.simulate_keystrokes("secondary-s");
    assert!(
        vcx.has_pending_prompt(),
        "Save asks before it creates the file again"
    );
    assert!(!notes.exists());
    vcx.simulate_prompt_answer("Cancel");
    vcx.run_until_parked();
    assert!(!notes.exists());
}

#[gpui::test]
fn a_renamed_tab_keeps_its_copy_under_the_new_name(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"saved\n");
    let (view, vcx, _tx) = open(cx, &f.home, vec![notes.clone()]);
    type_text(&view, "mine ", vcx);
    settle(vcx);
    let id = view.read_with(vcx, |this, _| this.tabs[0].id);
    view.update_in(vcx, |this, window, cx| {
        this.rename_tab(id, "plan.md", window, cx).detach()
    });
    settle(vcx);
    let shown = active_text(&view, vcx);
    let renamed = f.dir.path().join("plan.md");
    assert_eq!(meta_of(&entry_dirs(&f.home)[0]).path, renamed);
    kill(vcx);

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(tab_names(&view, vcx), ["plan.md"]);
    assert_eq!(active_text(&view, vcx), shown);
    assert!(active_dirty(&view, vcx));
}

#[gpui::test]
fn a_file_renamed_while_margin_was_closed_takes_its_copy_along(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"saved\n");
    let shown = type_and_kill(cx, &f, &notes, "mine ");
    let moved = f.dir.path().join("renamed.md");
    std::fs::rename(&notes, &moved).unwrap();

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    if cfg!(target_os = "macos") {
        assert_eq!(tab_names(&view, vcx), ["renamed.md"]);
        assert_eq!(active_text(&view, vcx), shown);
        assert!(active_dirty(&view, vcx));
        assert!(!view.read_with(vcx, |this, _| this.tabs[0].missing));
    }
}

#[gpui::test]
fn saving_reverting_and_dont_save_delete_the_copy(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"a\n");
    let b = f.file("b.md", b"b\n");
    let c = f.file("c.md", b"c\n");
    let (view, vcx, _tx) = open(cx, &f.home, vec![a.clone(), b.clone(), c.clone()]);
    for ix in 0..3 {
        view.update_in(vcx, |this, window, cx| this.activate(ix, window, cx));
        type_text(&view, "edit ", vcx);
    }
    settle(vcx);
    assert_eq!(entry_dirs(&f.home).len(), 3);
    kill(vcx);

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(entry_dirs(&f.home).len(), 3);
    // Save the first.
    view.update_in(vcx, |this, window, cx| this.activate(0, window, cx));
    vcx.simulate_keystrokes("secondary-s");
    vcx.run_until_parked();
    assert_eq!(entry_dirs(&f.home).len(), 2);
    // Revert the second, with the confirmation.
    let id = view.read_with(vcx, |this, _| this.tabs[1].id);
    view.update_in(vcx, |this, window, cx| this.activate(1, window, cx));
    view.update_in(vcx, |this, window, cx| {
        this.confirm_revert_recovered(id, window, cx)
    });
    vcx.run_until_parked();
    assert!(vcx.has_pending_prompt());
    vcx.simulate_prompt_answer("Revert");
    vcx.run_until_parked();
    assert_eq!(text_of(&view, 1, vcx), "b\n");
    assert_eq!(entry_dirs(&f.home).len(), 1);
    // Close the third with Don't save.
    view.update_in(vcx, |this, window, cx| this.activate(2, window, cx));
    vcx.simulate_keystrokes("secondary-w");
    vcx.simulate_prompt_answer("Don't save");
    vcx.run_until_parked();
    assert!(entry_dirs(&f.home).is_empty());
    // Next start offers nothing.
    kill(vcx);
    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(dirty_marks(&view, vcx), [false, false]);
    assert!(!note_shows(&view, 0, vcx));
}

#[gpui::test]
fn undoing_back_to_the_saved_text_deletes_the_copy(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"saved\n");
    let (view, vcx, _tx) = open(cx, &f.home, vec![notes]);
    type_text(&view, "more ", vcx);
    settle(vcx);
    assert_eq!(entry_dirs(&f.home).len(), 1);
    vcx.simulate_keystrokes("secondary-z");
    vcx.run_until_parked();
    assert!(!active_dirty(&view, vcx));
    assert!(entry_dirs(&f.home).is_empty());
}

#[gpui::test]
fn a_normal_quit_leaves_no_copy_and_a_quit_that_does_not_ask_keeps_them_current(
    cx: &mut TestAppContext,
) {
    init_with_text_editors(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"saved\n");
    let (view, vcx, _tx) = open(cx, &f.home, vec![notes.clone()]);
    view.update_in(vcx, |this, window, cx| this.new_default_file(window, cx));
    vcx.run_until_parked();
    type_text(&view, "draft", vcx);
    view.update_in(vcx, |this, window, cx| this.activate(0, window, cx));
    type_text(&view, "typed ", vcx);
    settle(vcx);
    // More typing that no timer has written yet, then a quit that does not ask.
    type_text(&view, "later ", vcx);
    let shown = active_text(&view, vcx);
    view.update(vcx, |this, cx| this.flush_recovery(cx));
    assert_eq!(copy_text(&entry_dirs(&f.home)[0]), shown);
    kill(vcx);
    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(text_of(&view, 0, vcx), shown);
    assert_eq!(text_of(&view, 1, vcx), "draft");

    // Quit > Don't save removes every copy and every dot file.
    view.update_in(vcx, |this, window, cx| this.quit(window, cx));
    vcx.run_until_parked();
    assert!(vcx.has_pending_prompt());
    vcx.simulate_prompt_answer("Don't save");
    vcx.run_until_parked();
    assert!(entry_dirs(&f.home).is_empty());
    for dir in draft_dirs(&f.home) {
        assert!(!dir.join(".Untitled.md.recovery").exists());
    }
}

#[gpui::test]
fn with_nothing_unsaved_a_normal_quit_leaves_the_folder_empty(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"saved\n");
    let (view, vcx, _tx) = open(cx, &f.home, vec![notes]);
    type_text(&view, "x", vcx);
    settle(vcx);
    vcx.simulate_keystrokes("secondary-z");
    vcx.run_until_parked();
    view.update_in(vcx, |this, window, cx| this.quit(window, cx));
    vcx.run_until_parked();
    assert!(!vcx.has_pending_prompt());
    assert!(entry_dirs(&f.home).is_empty());
}

#[gpui::test]
fn bad_entries_do_not_stop_the_start_and_stay_on_disk(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let good = f.file("good.md", b"good\n");
    let other = f.file("other.md", b"other\n");
    let shown = type_and_kill(cx, &f, &good, "kept ");
    // Unreadable meta, and a text copy that is not UTF-8.
    let tabs = tabs_dir(&f.home);
    let broken = tabs.join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("meta.json"), b"{not json").unwrap();
    std::fs::write(broken.join("copy"), b"text").unwrap();
    let binary = tabs.join("binary");
    std::fs::create_dir_all(&binary).unwrap();
    let meta = Meta {
        version: 1,
        path: other.clone(),
        identity: None,
        saved: Saved::of(b"other\n"),
        kind: Kind::Text,
        written: 0,
    };
    std::fs::write(binary.join("meta.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
    std::fs::write(binary.join("copy"), [0xff, 0xfe, 0x00]).unwrap();
    Session {
        tabs: vec![good.clone(), other.clone()],
        active: Some(0),
        ..Session::default()
    }
    .save(&f.home)
    .unwrap();

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(tab_names(&view, vcx), ["good.md", "other.md"]);
    assert_eq!(text_of(&view, 0, vcx), shown);
    assert_eq!(text_of(&view, 1, vcx), "other\n");
    assert_eq!(dirty_marks(&view, vcx), [true, false]);
    assert!(broken.join("meta.json").exists());
    assert!(binary.join("copy").exists());
}

#[cfg(unix)]
#[gpui::test]
fn copies_are_private_to_the_user(cx: &mut TestAppContext) {
    init_with_text_editors(cx);
    let f = Fixture::new();
    let notes = f.file("notes.md", b"saved\n");
    let (view, vcx, _tx) = open(cx, &f.home, vec![notes]);
    type_text(&view, "x", vcx);
    view.update_in(vcx, |this, window, cx| this.new_default_file(window, cx));
    vcx.run_until_parked();
    type_text(&view, "draft", vcx);
    settle(vcx);
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let entries = entry_dirs(&f.home);
    assert_eq!(entries.len(), 1);
    for entry in &entries {
        assert_eq!(mode(entry), 0o700);
        for file in std::fs::read_dir(entry).unwrap().flatten() {
            assert_eq!(mode(&file.path()), 0o600, "{}", file.path().display());
        }
    }
    let dot = draft_dirs(&f.home)[0].join(".Untitled.md.recovery");
    assert_eq!(mode(&dot), 0o600);
}

#[gpui::test]
fn copies_nobody_claimed_go_after_thirty_days_and_flat_files_stay(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let tabs = tabs_dir(&f.home);
    let old = tabs.join("old");
    let young = tabs.join("young");
    for dir in [&old, &young] {
        std::fs::create_dir_all(dir).unwrap();
        let meta = Meta {
            version: 1,
            path: f.dir.path().join("gone.md"),
            identity: None,
            saved: Saved::of(b""),
            kind: Kind::Text,
            written: 0,
        };
        write_private(&dir.join("meta.json"), &serde_json::to_vec(&meta).unwrap()).unwrap();
        write_private(&dir.join("copy"), b"text").unwrap();
    }
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(31 * 86400);
    std::fs::File::options()
        .write(true)
        .open(old.join("meta.json"))
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    let flat = f.home.join("recovery").join("1700000000-old.md");
    std::fs::write(&flat, "from an older version").unwrap();
    assert_eq!(load_entries(&f.home).len(), 2);

    // Nothing opens for them: they have no session tab, and their file is gone, so the young
    // one opens as a missing file. The old one is deleted.
    let _ = open(cx, &f.home, vec![]);
    assert!(!old.exists());
    assert!(flat.exists());
}

#[gpui::test]
fn a_session_from_before_untitled_tabs_had_a_place_still_restores(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"a");
    let b = f.file("b.md", b"b");
    std::fs::write(
        Session::path(&f.home),
        serde_json::to_vec(&serde_json::json!({
            "tabs": [a, b],
            "active": 1,
            "chat_width": null,
        }))
        .unwrap(),
    )
    .unwrap();
    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(tab_names(&view, vcx), ["a.md", "b.md"]);
    assert_eq!(view.read_with(vcx, |this, _| this.active), Some(1));
    let session = Session::load(&f.home);
    assert!(session.untitled.is_empty());
}

// Extension tabs

#[gpui::test]
fn an_extension_tab_with_recovered_bytes_is_dirty_through_a_flag(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    board_editor(&f, cx);
    let board = f.file("one.board", b"saved board");
    let (view, vcx, _tx) = open(cx, &f.home, vec![board.clone()]);
    let ext = view
        .read_with(vcx, |this, _| this.extension_view_at(0))
        .unwrap();
    ext.update(vcx, |view, _| view.run_for_tests());
    assert!(!active_dirty(&view, vcx));
    view.update(vcx, |this, _| this.tabs[0].recovery.ext_dirty = true);
    assert!(active_dirty(&view, vcx));
    assert!(view.read_with(vcx, |this, cx| this.tabs[0].has_changes(cx)));
    // A change on disk is flagged, not reloaded over the recovered bytes.
    std::fs::write(&board, b"another program").unwrap();
    view.update_in(vcx, |this, window, cx| {
        this.on_disk_change(&board, window, cx)
    });
    assert!(view.read_with(vcx, |this, _| this.tabs[0].disk_changed));
    // Neither does an outdated editor restart over them.
    assert!(view.read_with(vcx, |this, cx| this.tabs[0].is_dirty(cx)));
}

#[gpui::test]
fn recovered_bytes_an_editor_cannot_open_are_moved_aside_with_a_notice(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    board_editor(&f, cx);
    let board = f.file("one.board", b"saved board");
    let entry = tabs_dir(&f.home).join("entry");
    std::fs::create_dir_all(&entry).unwrap();
    let meta = Meta {
        version: 1,
        path: board.clone(),
        identity: None,
        saved: Saved::of(b"saved board"),
        kind: Kind::Extension,
        written: 0,
    };
    write_private(
        &entry.join("meta.json"),
        &serde_json::to_vec(&meta).unwrap(),
    )
    .unwrap();
    write_private(&entry.join("copy"), b"truncated").unwrap();
    Session {
        tabs: vec![board.clone()],
        active: Some(0),
        ..Session::default()
    }
    .save(&f.home)
    .unwrap();

    // The test editor's executable is missing, so it stops when it opens the bytes.
    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    vcx.run_until_parked();
    assert_eq!(tab_names(&view, vcx), ["one.board"]);
    assert!(!active_dirty(&view, vcx));
    assert!(!entry.exists());
    let kept: Vec<PathBuf> = std::fs::read_dir(f.home.join("recovery"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    assert_eq!(kept.len(), 1);
    assert!(file_name(&kept[0]).ends_with("-one.board"));
    assert_eq!(std::fs::read(&kept[0]).unwrap(), b"truncated");
    // The tab's chat says where the copy is, and the file on disk is untouched.
    let chat = view.read_with(vcx, |this, _| this.tabs[0].chat.clone());
    let notices: Vec<String> = chat.read_with(vcx, |chat, _| {
        chat.items()
            .iter()
            .filter_map(|item| match item {
                crate::chat::ChatItem::Notice { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    });
    assert!(
        notices
            .iter()
            .any(|n| n.contains(&kept[0].display().to_string())),
        "{notices:?}"
    );
    assert_eq!(std::fs::read(&board).unwrap(), b"saved board");
}

#[gpui::test]
fn an_extension_tabs_copy_is_taken_with_encode_never_with_a_save(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    board_editor(&f, cx);
    let board = f.file("one.board", b"saved board");
    let (view, vcx, _tx) = open(cx, &f.home, vec![board.clone()]);
    let ext = view
        .read_with(vcx, |this, _| this.extension_view_at(0))
        .unwrap();
    ext.update(vcx, |view, _| view.run_for_tests());
    ext.update(vcx, |view, cx| view.set_dirty_for_tests(true, cx));
    ext.update(vcx, |view, _| {
        view.take_sent();
    });
    settle(vcx);
    // No `requestSave` went to the editor and no save is waiting for an answer.
    let sent = ext.read_with(vcx, |view, _| view.take_sent());
    assert!(
        !sent.iter().any(|m| matches!(
            m,
            margin_editor_protocol::protocol::HostMessage::RequestSave { .. }
        )),
        "{sent:?}"
    );
    assert!(view.read_with(vcx, |this, _| this.tabs[0].pending_saves.is_empty()));
    assert!(active_dirty(&view, vcx));
    assert_eq!(std::fs::read(&board).unwrap(), b"saved board");
}
