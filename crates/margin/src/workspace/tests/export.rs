//! File › Export against the test extension, a real editor process that opens `.xtest` files.
//! It needs the Mach check-in, so the tests that start it run on macOS.

#![allow(clippy::panic)]
#![cfg(target_os = "macos")]

use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use margin_editor_protocol::protocol::PickKind;
use serde_json::json;

use super::*;
use crate::extensions::manifest::load_extension;
use crate::extensions::panels;
use crate::extensions::tests::StubPanels;
use crate::menus::{ExportAs, ShowExportScreen};

/// The test editor's binary, built once.
fn test_editor() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let status = std::process::Command::new(cargo)
            .args(["build", "-p", "margin-test-editor"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .status()
            .unwrap();
        assert!(status.success(), "building margin-test-editor failed");
        let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug");
        let exe = std::env::current_exe().unwrap();
        exe.ancestors()
            .chain(std::iter::once(own.as_path()))
            .map(|dir| dir.join("margin-test-editor"))
            .find(|candidate| candidate.is_file())
            .expect("margin-test-editor was built")
    })
}

pub(super) struct Open {
    pub(super) f: Fixture,
    pub(super) view: Entity<MarginWindow>,
    panels: Rc<StubPanels>,
    pub(super) file: PathBuf,
}

/// The window with `note.xtest` open, holding `text`, and the stub panels in place.
pub(super) fn open_xtest<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Open, &'a mut VisualTestContext) {
    open_xtest_setup(cx, text, &[], true, false)
}

/// [`open_xtest`] with the manifest's extension changed for each `(format id, extension)` in
/// `extensions`. The editor answers by id, so the file it writes is the same.
pub(super) fn open_xtest_with<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    extensions: &[(&str, &str)],
) -> (Open, &'a mut VisualTestContext) {
    open_xtest_setup(cx, text, extensions, true, false)
}

/// The same window with no tab: `note.xtest` exists in the folder but is not open.
pub(super) fn open_empty_xtest<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Open, &'a mut VisualTestContext) {
    open_xtest_setup(cx, text, &[], false, false)
}

/// [`open_xtest`] or [`open_empty_xtest`] with an agent hub, so every tab has a chat and its
/// document tools, as in the app.
pub(super) fn open_xtest_with_chat<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    with_tab: bool,
) -> (Open, &'a mut VisualTestContext) {
    open_xtest_setup(cx, text, &[], with_tab, true)
}

fn open_xtest_setup<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    extensions: &[(&str, &str)],
    with_tab: bool,
    with_hub: bool,
) -> (Open, &'a mut VisualTestContext) {
    open_xtest_custom(
        cx,
        "note.xtest",
        text,
        extensions,
        with_tab,
        with_hub,
        &|_| {},
    )
}

/// [`open_xtest_setup`] with the file named `file_name` and the test extension's manifest
/// changed by `tweak`, for an editor with a Preview. With a tab, the window waits until the editor
/// runs, or is idle behind a Preview.
pub(super) fn open_xtest_custom<'a>(
    cx: &'a mut TestAppContext,
    file_name: &str,
    text: &str,
    extensions: &[(&str, &str)],
    with_tab: bool,
    with_hub: bool,
    tweak: &dyn Fn(&mut serde_json::Value),
) -> (Open, &'a mut VisualTestContext) {
    let (f, panels) = prepare_xtest(cx, extensions, with_hub, tweak);
    let file = f.file(file_name, text.as_bytes());
    let paths = if with_tab { vec![file.clone()] } else { vec![] };
    let (view, cx, _tx) = open(cx, &f.home, paths);
    let open = Open {
        f,
        view,
        panels,
        file,
    };
    if with_tab {
        open.wait_until(cx, |view, cx| {
            view.active_extension_view()
                .is_some_and(|v| matches!(v.read(cx).status(), Status::Running | Status::Idle))
        });
    }
    (open, cx)
}

/// The folder, the loaded test extension (its manifest changed by `tweak`) and the stub panels,
/// with no window yet. A test that closes a window and opens another on the same folder uses it.
pub(super) fn prepare_xtest(
    cx: &mut TestAppContext,
    extensions: &[(&str, &str)],
    with_hub: bool,
    tweak: &dyn Fn(&mut serde_json::Value),
) -> (Fixture, Rc<StubPanels>) {
    init(cx);
    cx.executor().allow_parking();
    let f = Fixture::new();
    if with_hub {
        let home = f.home.clone();
        let none = f.dir.path().join("none");
        cx.update(|cx| {
            let shim = margin_agent::mcp::ShimCommand::new(none, Vec::new());
            crate::agents::AgentHub::new(&home, shim)
                .unwrap()
                .install(cx);
        });
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../margin-test-editor/extension");
    let extension = f.dir.path().join("extensions/xtest");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    std::fs::copy(source.join("tools.json"), extension.join("tools.json")).unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(source.join("margin-extension.json")).unwrap())
            .unwrap();
    if let Some(exports) = manifest["contributes"]["fileEditors"][0]["exports"].as_array_mut() {
        for export in exports {
            for (id, extension) in extensions {
                if export["id"] == *id {
                    export["extension"] = (*extension).into();
                }
            }
        }
    }
    tweak(&mut manifest);
    std::fs::write(
        extension.join("margin-extension.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    std::fs::copy(test_editor(), extension.join("bin/margin-test-editor")).unwrap();
    // The same editor under the name that makes it leave out `export.screen`.
    std::fs::copy(
        test_editor(),
        extension.join("bin/margin-test-editor-noscreen"),
    )
    .unwrap();
    let editor = load_extension(&extension).unwrap();
    cx.update(|cx| ExtensionHost::init_with(editor, cx));
    let panels = Rc::new(StubPanels::default());
    let stub = panels.clone();
    cx.update(|cx| panels::set_panels(stub, cx));
    (f, panels)
}

impl Open {
    /// Lets the window and the editor process run until `done`.
    pub(super) fn wait_until(
        &self,
        cx: &mut VisualTestContext,
        done: impl Fn(&MarginWindow, &gpui::App) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            cx.run_until_parked();
            if self.view.read_with(cx, |this, cx| done(this, cx)) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Changes the text in the editor's memory, so the tab is dirty.
    pub(super) fn append(&self, text: &str, cx: &mut VisualTestContext) {
        let link = self
            .view
            .read_with(cx, |this, _| this.active_extension_view())
            .unwrap()
            .read_with(cx, |v, _| v.link());
        let (process, doc) = link.get().unwrap();
        let reply = process
            .mcp(
                &doc,
                json!({"jsonrpc":"2.0","id":0,"method":"tools/call",
                    "params":{"name":"append_text","arguments":{"text":text}}}),
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        self.wait_until(cx, |this, cx| this.tabs[0].is_dirty(cx));
    }

    fn choose(&self, format: &str, cx: &mut VisualTestContext) {
        let action = ExportAs {
            format: format.into(),
        };
        cx.update(|window, cx| window.dispatch_action(Box::new(action), cx));
        cx.run_until_parked();
    }

    fn state(&self, cx: &mut VisualTestContext) -> crate::menus::MenuState {
        cx.update(|window, cx| self.view.read(cx).menu_state(window, cx))
    }

    /// The folder's file names, sorted.
    pub(super) fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.f.dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != "home" && n != "extensions")
            .collect();
        names.sort();
        names
    }
}

/// The texts of the notices in the first tab's chat.
fn notices(o: &Open, cx: &mut VisualTestContext) -> Vec<String> {
    let chat = o.view.read_with(cx, |this, _| this.tabs[0].chat.clone());
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .filter_map(|item| match item {
                crate::chat::ChatItem::Notice { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}

/// Runs the window until an alert is open.
fn wait_for_prompt(cx: &mut VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if cx.has_pending_prompt() {
            return;
        }
        assert!(Instant::now() < deadline, "no alert came");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn the_menu_lists_the_formats_and_the_sheet_writes_the_chosen_file(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "hello");
    let state = o.state(cx);
    assert_eq!(
        state.exports,
        [
            ("text".to_string(), "Plain text".to_string()),
            ("page".to_string(), "Web page".to_string())
        ]
    );
    assert!(available(
        &ExportAs {
            format: "page".into()
        },
        cx
    ));
    o.choose("page", cx);
    let asked = o.panels.asked.borrow().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].kind, PickKind::Save);
    assert_eq!(asked[0].file_name.as_deref(), Some("note.html"));
    assert_eq!(asked[0].directory.as_deref(), o.file.parent());
    let target = o.f.dir.path().join("out.html");
    o.panels.answer(Some(vec![target.clone()]));
    o.wait_until(cx, |this, _| this.exporting.is_empty() && target.exists());
    let html = std::fs::read_to_string(&target).unwrap();
    assert!(html.contains("hello"), "{html}");
    assert!(!cx.has_pending_prompt(), "no warnings, no alert");
    let size = crate::extensions::catalog::human_size(html.len() as u64);
    assert_eq!(notices(&o, cx), [format!("Exported out.html ({size}).")]);
}

#[gpui::test]
fn without_formats_or_a_tab_export_is_unavailable(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| crate::extensions::init_fixtures(&["markdown"], cx));
    let f = Fixture::new();
    let (view, cx, _tx) = open(cx, &f.home, Vec::new());
    let action = ExportAs {
        format: "page".into(),
    };
    assert!(!available(&action, cx), "no tab");
    let state = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
    assert!(state.exports.is_empty());
    let note = f.file("note.md", b"# Hi\n");
    let (view, cx, _tx) = open(cx, &f.home, vec![note]);
    assert!(!available(&action, cx), "a Markdown tab");
    let state = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
    assert!(state.exports.is_empty());
}

#[gpui::test]
fn exporting_uses_the_unsaved_text_and_changes_nothing(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "saved");
    o.append(" and more", cx);
    let target = o.f.dir.path().join("out.txt");
    o.choose("text", cx);
    o.panels.answer(Some(vec![target.clone()]));
    o.wait_until(cx, |this, _| this.exporting.is_empty() && target.exists());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "saved and more");
    assert!(o.view.read_with(cx, |this, cx| this.tabs[0].is_dirty(cx)));
    assert_eq!(std::fs::read_to_string(&o.file).unwrap(), "saved");
}

#[gpui::test]
fn cancelling_the_save_panel_writes_and_shows_nothing(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "hello");
    o.choose("text", cx);
    o.panels.answer(None);
    o.wait_until(cx, |this, _| this.exporting.is_empty());
    assert_eq!(o.names(), ["note.xtest"]);
    assert!(!cx.has_pending_prompt());
    assert!(notices(&o, cx).is_empty());
}

#[gpui::test]
fn warnings_are_shown_in_one_info_alert(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "hi\n#warn The font Zapfino is missing.\n");
    o.choose("page", cx);
    o.panels.answer(Some(vec![o.f.dir.path().join("out.html")]));
    wait_for_prompt(cx);
    let (message, detail) = cx.pending_prompt().expect("an alert");
    let bytes = std::fs::metadata(o.f.dir.path().join("out.html"))
        .unwrap()
        .len();
    let size = crate::extensions::catalog::human_size(bytes);
    assert_eq!(message, format!("Exported \"note.xtest\" ({size})."));
    assert_eq!(detail, "The font Zapfino is missing.");
    assert_eq!(notices(&o, cx), [format!("Exported out.html ({size}).")]);
}

#[gpui::test]
fn a_failed_export_shows_a_warning_and_leaves_no_file(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "#fail broken\n");
    o.choose("page", cx);
    o.panels.answer(Some(vec![o.f.dir.path().join("out.html")]));
    wait_for_prompt(cx);
    let (message, detail) = cx.pending_prompt().expect("an alert");
    assert_eq!(message, "Couldn't export \"note.xtest\" as Web page.");
    assert!(detail.contains("broken"), "{detail}");
    assert_eq!(o.names(), ["note.xtest"]);
    assert!(notices(&o, cx).is_empty());
}

#[gpui::test]
fn while_an_export_runs_the_tab_cannot_start_another(cx: &mut TestAppContext) {
    // The editor never answers; the window gives up after 2 seconds instead of 300.
    struct ResetTimeout;
    impl Drop for ResetTimeout {
        fn drop(&mut self) {
            super::super::export::TEST_TIMEOUT_MS.store(0, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let _reset = ResetTimeout;
    super::super::export::TEST_TIMEOUT_MS.store(2000, std::sync::atomic::Ordering::Relaxed);
    let (o, cx) = open_xtest(cx, "#hang\n");
    let text = ExportAs {
        format: "text".into(),
    };
    o.choose("text", cx);
    // From the choice on, the Export items are disabled, the Save panel and the export included.
    assert!(o.state(cx).exporting);
    assert!(!available(&text, cx));
    o.panels.answer(Some(vec![o.f.dir.path().join("out.txt")]));
    assert!(o.state(cx).exporting);
    assert_eq!(o.panels.asked.borrow().len(), 1);
    // The test dispatcher runs the blocked export inline, so this returns once it timed out.
    wait_for_prompt(cx);
    let (message, _) = cx.pending_prompt().expect("the timeout is shown");
    assert_eq!(message, "Couldn't export \"note.xtest\" as Plain text.");
    cx.simulate_prompt_answer("OK");
    assert!(!o.state(cx).exporting);
    assert!(available(&text, cx));
    assert_eq!(o.names(), ["note.xtest"]);
}

#[gpui::test]
fn the_sheet_suggests_the_format_id_when_the_name_would_be_the_documents_own(
    cx: &mut TestAppContext,
) {
    // The format "text" has the document's own extension here.
    let (o, cx) = open_xtest_with(cx, "hello", &[("text", "xtest")]);
    o.choose("text", cx);
    let asked = o.panels.asked.borrow().clone();
    assert_eq!(asked[0].file_name.as_deref(), Some("note-text.xtest"));
    o.panels.answer(None);
    o.wait_until(cx, |this, _| this.exporting.is_empty());
    o.choose("page", cx);
    let asked = o.panels.asked.borrow().clone();
    assert_eq!(asked[1].file_name.as_deref(), Some("note.html"));
}

/// The manifest of an editor with its own export screen. `process` is the executable the
/// editor runs: the test editor declares `export.screen` unless it is the `-noscreen` copy.
fn screen_manifest(process_declares: bool) -> impl Fn(&mut serde_json::Value) {
    move |manifest| {
        let editor = &mut manifest["contributes"]["fileEditors"][0];
        editor["exportScreen"] = json!(true);
        if !process_declares {
            editor["executable"]["macos-arm64"] = json!("bin/margin-test-editor-noscreen");
        }
    }
}

/// How many times the editor of the tab got `showExport`, asked through its test-only tool.
fn shown_exports(o: &Open, cx: &mut VisualTestContext) -> u64 {
    let link = o
        .view
        .read_with(cx, |this, _| this.active_extension_view())
        .unwrap()
        .read_with(cx, |v, _| v.link());
    let (process, doc) = link.get().unwrap();
    let reply = process
        .mcp(
            &doc,
            json!({"jsonrpc":"2.0","id":0,"method":"tools/call",
                "params":{"name":"shown_exports","arguments":{}}}),
            Duration::from_secs(10),
        )
        .unwrap();
    reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

fn choose_screen(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.dispatch_action(Box::new(ShowExportScreen), cx));
    cx.run_until_parked();
}

#[gpui::test]
fn an_editor_with_an_export_screen_gets_one_item_that_sends_show_export_and_writes_nothing(
    cx: &mut TestAppContext,
) {
    let (o, cx) = open_xtest_custom(
        cx,
        "note.xtest",
        "hello",
        &[],
        true,
        false,
        &screen_manifest(true),
    );
    o.wait_until(cx, |this, cx| {
        this.active_extension_view()
            .is_some_and(|v| *v.read(cx).status() == Status::Running)
    });
    // The process's `hello` is in, so the menu shows the one item.
    o.wait_until(cx, |this, cx| {
        this.active_extension_view()
            .is_some_and(|v| v.read(cx).has_export_screen())
    });
    assert!(o.state(cx).export_screen);
    assert!(available(&ShowExportScreen, cx));
    assert_eq!(shown_exports(&o, cx), 0);
    choose_screen(cx);
    assert_eq!(shown_exports(&o, cx), 1);
    assert!(o.panels.asked.borrow().is_empty(), "no save panel");
    assert_eq!(o.names(), ["note.xtest"], "no file is written");
}

#[gpui::test]
fn an_editor_that_did_not_declare_the_screen_keeps_the_formats_submenu(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest_custom(
        cx,
        "note.xtest",
        "hello",
        &[],
        true,
        false,
        &screen_manifest(false),
    );
    o.wait_until(cx, |this, cx| {
        this.active_extension_view()
            .is_some_and(|v| *v.read(cx).status() == Status::Running)
    });
    // Wait for the `hello`: with no `export.screen` in it the flag the manifest set is not enough.
    o.wait_until(cx, |this, cx| {
        this.active_extension_view()
            .is_some_and(|v| v.read(cx).link().get().is_some())
    });
    let state = o.state(cx);
    assert!(!state.export_screen);
    assert_eq!(state.exports.len(), 2);
    assert!(available(
        &ExportAs {
            format: "text".into()
        },
        cx
    ));
}

#[gpui::test]
fn the_screen_of_a_preview_tab_starts_the_editor_in_edit_and_shows_after_ready(
    cx: &mut TestAppContext,
) {
    let tweak = |manifest: &mut serde_json::Value| {
        screen_manifest(true)(manifest);
        let editor = &mut manifest["contributes"]["fileEditors"][0];
        editor["selector"] = json!(["*.svg", "*.xtest"]);
        editor["preview"] = json!(true);
        manifest["contributes"]["fileTypes"] = json!([{"selector": ["*.svg"], "media": "image"}]);
    };
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>"#;
    let (o, cx) = open_xtest_custom(cx, "pic.svg", svg, &[], true, false, &tweak);
    o.wait_until(cx, |this, _| this.tabs.len() == 1);
    let view = o
        .view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap();
    assert!(o.view.read_with(cx, |this, _| this.is_previewing(0)));
    assert_eq!(view.read_with(cx, |v, _| v.status().clone()), Status::Idle);
    // A tab that shows its Preview, with no process, has the screen.
    assert!(o.state(cx).export_screen);
    assert!(available(&ShowExportScreen, cx));
    choose_screen(cx);
    o.wait_until(cx, |this, cx| {
        !this.is_previewing(0)
            && this
                .extension_view_at(0)
                .is_some_and(|v| *v.read(cx).status() == Status::Running)
    });
    // `showExport` follows `ready`, so wait for the editor to count it.
    let deadline = Instant::now() + Duration::from_secs(20);
    while shown_exports(&o, cx) == 0 {
        assert!(Instant::now() < deadline, "the editor got no showExport");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(shown_exports(&o, cx), 1);
    assert!(o.panels.asked.borrow().is_empty());
}
