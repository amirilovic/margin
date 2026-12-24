//! Renaming a file from its tab, and following a file renamed, moved or deleted by another
//! program.

use std::time::Duration;

use margin_agent::chat_store::{ChatRecord, ChatStore};
use margin_agent::history::{Author, EntryKind, History};
use margin_agent::policy::canonical;

use gpui_component::input::InputEvent;

use super::*;
use crate::chat::ChatPanelEvent;
use crate::workspace::rename::{check_new_name, rename_recent, stem_len};

/// A chat and a history entry for each of `files`, under the fixture's home. A window without an
/// agent hub keeps its data there, and tests must not start an agent runtime.
fn seed(f: &Fixture, files: &[&PathBuf]) -> margin_agent::DataDir {
    let data = margin_agent::DataDir::new(&f.home);
    for file in files {
        let key = canonical(file);
        let mut record = ChatRecord::new(&key);
        // Two agents have a chat of the file; the second is the current one.
        record.agent = Some("fake2".into());
        record.chat_mut("fake").push_user("hello");
        record.chat_mut("fake2").push_user("hello again");
        ChatStore::new(&data).save(&record).unwrap();
        History::open(&data, &key)
            .unwrap()
            .record(Author::Person, EntryKind::Change, "one", b"0", b"1")
            .unwrap();
    }
    data
}

fn path_of(view: &Entity<MarginWindow>, ix: usize, cx: &mut VisualTestContext) -> Option<PathBuf> {
    view.read_with(cx, |this, _| this.tabs[ix].path.clone())
}

fn rename(view: &Entity<MarginWindow>, to: &str, cx: &mut VisualTestContext) {
    let id = view.read_with(cx, |this, _| this.tabs[this.active.unwrap()].id);
    let to = to.to_string();
    view.update_in(cx, |this, window, cx| {
        this.rename_tab(id, &to, window, cx).detach();
    });
    cx.run_until_parked();
}

fn wait(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn tab_text(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |this, cx| {
        this.active_text_editor().unwrap().read(cx).text(cx)
    })
}

fn history_len(data: &margin_agent::DataDir, file: &Path) -> usize {
    History::open(data, &canonical(file))
        .unwrap()
        .entries()
        .len()
}

#[test]
fn names_are_checked_before_anything_is_renamed() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.md");
    std::fs::write(&a, "a").unwrap();
    std::fs::write(dir.path().join("b.md"), "b").unwrap();
    assert_eq!(check_new_name(&a, "  "), Err("Enter a name.".into()));
    assert!(check_new_name(&a, "x/y.md").is_err());
    assert!(check_new_name(&a, "x\\y.md").is_err());
    assert!(check_new_name(&a, "x\0y.md").is_err());
    assert!(check_new_name(&a, ".").is_err());
    assert!(check_new_name(&a, "..").is_err());
    assert_eq!(
        check_new_name(&a, "b.md"),
        Err("b.md already exists.".into())
    );
    assert_eq!(check_new_name(&a, "a.md"), Ok(None));
    assert_eq!(check_new_name(&a, " a.md "), Ok(None));
    assert_eq!(
        check_new_name(&a, " c.md "),
        Ok(Some(dir.path().join("c.md")))
    );
    // A change of case names the same file, so it is allowed.
    assert_eq!(
        check_new_name(&a, "A.md"),
        Ok(Some(dir.path().join("A.md")))
    );
}

#[test]
fn the_field_selects_the_name_before_the_extension() {
    assert_eq!(stem_len("notes.md"), 5);
    assert_eq!(stem_len("archive.tar.gz"), 11);
    assert_eq!(stem_len("README"), 6);
    assert_eq!(stem_len(".env"), 4);
    assert_eq!(stem_len("é.md"), 2);
}

#[test]
fn a_renamed_recent_file_keeps_its_place_and_time() {
    let at = |path: &str, opened| RecentFile {
        path: PathBuf::from(path),
        opened: Some(opened),
    };
    let mut recent = vec![at("/x/a.md", 3), at("/x/b.md", 2), at("/x/c.md", 1)];
    rename_recent(&mut recent, Path::new("/x/b.md"), Path::new("/x/c.md"));
    assert_eq!(recent, vec![at("/x/a.md", 3), at("/x/c.md", 2)]);
    rename_recent(&mut recent, Path::new("/x/none.md"), Path::new("/x/z.md"));
    assert_eq!(recent.len(), 2);
}

#[gpui::test]
fn renaming_moves_the_file_the_chat_and_the_history(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    let data = seed(&f, &[&a]);
    let old_key = canonical(&a);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    rename(&view, "b.md", cx);

    let b = a.with_file_name("b.md");
    assert_eq!(names(a.parent().unwrap()), ["b.md", "home"]);
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "one\n");
    assert_eq!(path_of(&view, 0, cx), Some(b.clone()));
    let store = ChatStore::new(&data);
    assert!(store.load(&old_key).unwrap().is_none());
    let moved = store.load(&canonical(&b)).unwrap().unwrap();
    assert_eq!(moved.path, canonical(&b));
    // Every agent's chat moved with the file, and the current agent is unchanged.
    assert_eq!(moved.agent.as_deref(), Some("fake2"));
    assert_eq!(moved.chats.len(), 2);
    assert!(moved.chats.values().all(|chat| chat.items.len() == 1));
    assert_eq!(history_len(&data, &b), 1);
    assert_eq!(history_len(&data, &a), 0);
    // A restart reads the same session and finds the chat under the new name.
    assert_eq!(Session::load(&f.home).tabs, vec![b.clone()]);
    assert_eq!(Session::load(&f.home).recent[0].path, b);
    let (again, cx, _tx) = open(cx, &f.home, Vec::new());
    assert_eq!(path_of(&again, 0, cx), Some(b));
}

#[gpui::test]
fn unsaved_edits_stay_in_the_tab_and_save_to_the_new_file(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    type_text(&view, "mine ", cx);
    assert!(active_dirty(&view, cx));
    rename(&view, "b.md", cx);

    let b = a.with_file_name("b.md");
    assert!(active_dirty(&view, cx));
    assert_eq!(tab_text(&view, cx), "mine one\n");
    assert!(!a.exists());
    cx.simulate_keystrokes("secondary-s");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "mine one\n");
    assert!(!a.exists());
    assert!(!active_dirty(&view, cx));
}

#[gpui::test]
fn an_existing_name_shows_an_error_and_changes_nothing(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"a\n");
    let b = f.file("b.md", b"b\n");
    let data = seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    rename(&view, "b.md", cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("OK");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "a\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "b\n");
    assert_eq!(path_of(&view, 0, cx), Some(a.clone()));
    assert_eq!(history_len(&data, &a), 1);
}

#[gpui::test]
fn a_change_of_case_renames_the_file_and_moves_the_data(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("notes.md", b"one\n");
    let data = seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    rename(&view, "Notes.md", cx);

    let upper = a.with_file_name("Notes.md");
    assert_eq!(names(a.parent().unwrap()), ["Notes.md", "home"]);
    assert_eq!(path_of(&view, 0, cx), Some(upper.clone()));
    let store = ChatStore::new(&data);
    assert!(store.load(&canonical(&upper)).unwrap().is_some());
    assert_eq!(history_len(&data, &upper), 1);
    assert!(!cx.has_pending_prompt());
}

fn board_editor(f: &Fixture) -> crate::extensions::manifest::FileEditor {
    crate::extensions::manifest::FileEditor {
        id: "test.board".into(),
        extension: "test".into(),
        label: "Test".into(),
        extensions: vec!["board".into()],
        file_names: Vec::new(),
        writes: Vec::new(),
        executable: f.dir.path().join("missing"),
        tools: Vec::new(),
        create: Vec::new(),
        ..Default::default()
    }
}

#[gpui::test]
fn a_new_extension_reopens_the_file_in_its_editor(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    cx.update(|cx| ExtensionHost::init_with(vec![board_editor(&f)], cx));
    let a = f.file("a.txt", b"one\n");
    let data = seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    assert_eq!(
        view.read_with(cx, |this, cx| this.tab_editor_kind(0, cx)),
        Some("text".into())
    );
    rename(&view, "a.board", cx);
    let b = a.with_file_name("a.board");
    assert_eq!(
        view.read_with(cx, |this, cx| this.tab_editor_kind(0, cx)),
        Some("extension".into())
    );
    assert_eq!(path_of(&view, 0, cx), Some(b.clone()));
    assert_eq!(history_len(&data, &b), 1);
    assert_eq!(view.read_with(cx, |this, _| this.tabs.len()), 1);
}

#[gpui::test]
fn a_new_editor_asks_to_save_first_and_cancel_renames_nothing(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    cx.update(|cx| ExtensionHost::init_with(vec![board_editor(&f)], cx));
    let a = f.file("a.txt", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    type_text(&view, "mine ", cx);

    rename(&view, "a.board", cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(names(a.parent().unwrap()), ["a.txt", "home"]);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "one\n");
    assert!(active_dirty(&view, cx));

    rename(&view, "a.board", cx);
    cx.simulate_prompt_answer("Save");
    cx.run_until_parked();
    let b = a.with_file_name("a.board");
    assert_eq!(names(a.parent().unwrap()), ["a.board", "home"]);
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "mine one\n");
    assert_eq!(
        view.read_with(cx, |this, cx| this.tab_editor_kind(0, cx)),
        Some("extension".into())
    );
}

#[gpui::test]
fn escape_blur_and_an_unchanged_name_rename_nothing(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    let id = view.read_with(cx, |this, _| this.tabs[0].id);
    let start = |cx: &mut VisualTestContext| {
        view.update_in(cx, |this, window, cx| this.start_rename(id, window, cx));
        cx.run_until_parked();
    };
    let open_now =
        |cx: &mut VisualTestContext| view.read_with(cx, |this, _| this.renaming.is_some());

    start(cx);
    assert!(open_now(cx));
    cx.simulate_keystrokes("escape");
    assert!(!open_now(cx));

    start(cx);
    let input = view.read_with(cx, |this, _| this.renaming.as_ref().unwrap().input.clone());
    input.update(cx, |_, cx| cx.emit(InputEvent::Blur));
    cx.run_until_parked();
    assert!(!open_now(cx));

    start(cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!open_now(cx));
    assert!(!cx.has_pending_prompt());
    assert_eq!(names(a.parent().unwrap()), ["a.md", "home"]);
}

#[gpui::test]
fn the_field_starts_with_the_stem_selected(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("notes.md", b"one\n");
    let (view, cx, _tx) = open(cx, &f.home, vec![a]);
    let id = view.read_with(cx, |this, _| this.tabs[0].id);
    view.update_in(cx, |this, window, cx| this.start_rename(id, window, cx));
    cx.run_until_parked();
    let input = view.read_with(cx, |this, _| this.renaming.as_ref().unwrap().input.clone());
    input.read_with(cx, |state, _| {
        assert_eq!(state.value().as_ref(), "notes.md")
    });
    let selected = input.read_with(cx, |state, _| state.selected_text().to_string());
    assert_eq!(selected, "notes");
}

#[gpui::test]
fn a_file_renamed_by_another_program_is_followed(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    let data = seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    type_text(&view, "mine ", cx);

    let b = a.with_file_name("b.md");
    std::fs::rename(&a, &b).unwrap();
    view.update_in(cx, |this, window, cx| this.on_disk_change(&a, window, cx));
    // Nothing happens until the wait is over.
    assert_eq!(path_of(&view, 0, cx), Some(a.clone()));
    wait(cx);

    assert_eq!(path_of(&view, 0, cx), Some(b.clone()));
    assert!(active_dirty(&view, cx));
    assert_eq!(tab_text(&view, cx), "mine one\n");
    assert_eq!(history_len(&data, &b), 1);
    assert!(
        ChatStore::new(&data)
            .load(&canonical(&b))
            .unwrap()
            .is_some()
    );
    view.read_with(cx, |this, _| assert!(!this.tabs[0].missing));
    cx.simulate_keystrokes("secondary-s");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "mine one\n");
    assert!(!a.exists());
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_file_moved_to_another_folder_is_followed(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    std::fs::create_dir(f.dir.path().join("sub")).unwrap();
    let moved = f.dir.path().join("sub").join("a.md");
    std::fs::rename(&a, &moved).unwrap();
    view.update_in(cx, |this, window, cx| this.on_disk_change(&a, window, cx));
    wait(cx);
    let now = path_of(&view, 0, cx).unwrap();
    assert!(file_identity::same_file(&now, &moved));
}

#[gpui::test]
fn a_deleted_file_keeps_its_text_and_saving_asks_first(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    type_text(&view, "mine ", cx);
    std::fs::remove_file(&a).unwrap();
    view.update_in(cx, |this, window, cx| this.on_disk_change(&a, window, cx));
    wait(cx);
    view.read_with(cx, |this, _| assert!(this.tabs[0].missing));
    assert_eq!(path_of(&view, 0, cx), Some(a.clone()));
    assert_eq!(tab_text(&view, cx), "mine one\n");

    cx.simulate_keystrokes("secondary-s");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(!a.exists());
    view.read_with(cx, |this, _| assert!(this.tabs[0].missing));

    cx.simulate_keystrokes("secondary-s");
    cx.simulate_prompt_answer("Save");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "mine one\n");
    view.read_with(cx, |this, _| assert!(!this.tabs[0].missing));
}

#[gpui::test]
fn a_file_that_comes_back_clears_the_message_and_reloads(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    std::fs::remove_file(&a).unwrap();
    view.update_in(cx, |this, window, cx| this.on_disk_change(&a, window, cx));
    wait(cx);
    view.read_with(cx, |this, _| assert!(this.tabs[0].missing));

    std::fs::write(&a, "two, written again\n").unwrap();
    view.update_in(cx, |this, window, cx| this.on_disk_change(&a, window, cx));
    view.read_with(cx, |this, _| assert!(!this.tabs[0].missing));
    assert_eq!(tab_text(&view, cx), "two, written again\n");
}

#[gpui::test]
fn a_file_moved_to_the_trash_is_missing_not_followed(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    let trash = f.dir.path().join(".Trash");
    std::fs::create_dir(&trash).unwrap();
    std::fs::rename(&a, trash.join("a.md")).unwrap();
    view.update_in(cx, |this, window, cx| this.on_disk_change(&a, window, cx));
    wait(cx);
    view.read_with(cx, |this, _| assert!(this.tabs[0].missing));
    assert_eq!(path_of(&view, 0, cx), Some(a));
}

#[gpui::test]
fn a_save_through_a_temporary_file_keeps_the_path_and_reloads(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    let tmp = f.file("a.md.tmp", b"two, saved elsewhere\n");
    std::fs::rename(&tmp, &a).unwrap();
    view.update_in(cx, |this, window, cx| this.on_disk_change(&a, window, cx));
    wait(cx);
    assert_eq!(path_of(&view, 0, cx), Some(a));
    assert_eq!(tab_text(&view, cx), "two, saved elsewhere\n");
    view.read_with(cx, |this, _| assert!(!this.tabs[0].missing));
}

#[gpui::test]
fn activating_the_window_follows_a_file_that_moved(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    let b = a.with_file_name("b.md");
    std::fs::rename(&a, &b).unwrap();
    // No watcher runs in tests, so the window finds out when it is activated.
    cx.deactivate_window();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(path_of(&view, 0, cx), Some(b));
}

#[gpui::test]
fn the_end_of_a_turn_follows_a_file_that_moved(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    type_text(&view, "turn edit ", cx);
    let b = a.with_file_name("b.md");
    std::fs::rename(&a, &b).unwrap();
    let chat = view.read_with(cx, |this, _| this.tabs[0].chat.clone());
    chat.update(cx, |_, cx| cx.emit(ChatPanelEvent::TurnEnded));
    cx.run_until_parked();
    assert_eq!(path_of(&view, 0, cx), Some(b));
    assert!(!a.exists());
    assert!(active_dirty(&view, cx));
    assert_eq!(tab_text(&view, cx), "turn edit one\n");
}

#[gpui::test]
fn renaming_in_margin_does_not_flag_the_tab_as_changed_or_missing(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    type_text(&view, "mine ", cx);
    rename(&view, "b.md", cx);
    let b = a.with_file_name("b.md");
    for path in [&a, &b] {
        view.update_in(cx, |this, window, cx| this.on_disk_change(path, window, cx));
    }
    wait(cx);
    view.read_with(cx, |this, _| {
        assert!(!this.tabs[0].disk_changed);
        assert!(!this.tabs[0].missing);
    });
    assert_eq!(path_of(&view, 0, cx), Some(b));
}

#[gpui::test]
fn the_watchers_resolved_spelling_of_a_gone_file_still_finds_its_tab(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    seed(&f, &[&a]);
    let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
    let b = a.with_file_name("b.md");
    std::fs::rename(&a, &b).unwrap();
    // The watcher reports the resolved path, which differs from the tab's when the folder is
    // reached through a link, as under the system's temporary folder.
    let resolved = canonical(a.parent().unwrap()).join("a.md");
    view.update_in(cx, |this, window, cx| {
        this.on_disk_change(&resolved, window, cx)
    });
    wait(cx);
    assert_eq!(path_of(&view, 0, cx), Some(b));
}

#[test]
fn names_file_matches_the_name_in_the_same_folder_only() {
    let f = Fixture::new();
    let a = f.file("a.md", b"one\n");
    std::fs::create_dir_all(f.dir.path().join("sub")).unwrap();
    let gone = a.with_file_name("gone.md");
    let resolved_gone = canonical(a.parent().unwrap()).join("gone.md");
    assert!(crate::workspace::rename::names_file(&a, &a));
    assert!(crate::workspace::rename::names_file(&gone, &resolved_gone));
    assert!(!crate::workspace::rename::names_file(&gone, &a));
    let other_folder = f.dir.path().join("sub/gone.md");
    assert!(!crate::workspace::rename::names_file(&gone, &other_folder));
    assert!(!crate::workspace::rename::names_file(&gone, Path::new("/")));
}
