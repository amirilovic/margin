//! A surface editor that declares a Preview, against the test extension: the tab shows the media
//! view, starts the editor on Edit and keeps the chat, the view and the link.

#![allow(clippy::panic)]
#![cfg(target_os = "macos")]

use std::time::Duration;

use serde_json::{Value, json};

use super::export::{Open, open_xtest_custom, prepare_xtest};
use super::recovery::{entry_dirs, kill, settle};
use super::*;
use crate::extensions::agent::{ExtensionTools, Wake};
use margin_agent::tools::EditorTools;

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="24" height="24" fill="red"/></svg>"#;
const BIGGER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><rect width="48" height="48" fill="blue"/></svg>"#;

/// The test editor opens `.svg` files as text, declares a Preview, and the type is an image the
/// media view shows. `.xtest` files it also opens have no media type.
fn tweak(manifest: &mut Value) {
    manifest["contributes"]["fileEditors"][0]["selector"] = json!(["*.svg", "*.xtest"]);
    manifest["contributes"]["fileEditors"][0]["preview"] = json!(true);
    manifest["contributes"]["fileTypes"] = json!([{"selector": ["*.svg"], "media": "image"}]);
}

/// The window with `name` open in a tab that has the chat and the document tools of the app.
fn open_file<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
    text: &str,
) -> (Open, &'a mut VisualTestContext) {
    let (o, cx) = open_xtest_custom(cx, name, text, &[], true, true, &tweak);
    o.wait_until(cx, |this, _| this.tabs.len() == 1);
    (o, cx)
}

fn open_svg(cx: &mut TestAppContext) -> (Open, &mut VisualTestContext) {
    open_file(cx, "pic.svg", SVG)
}

fn view_of(o: &Open, cx: &mut VisualTestContext) -> Entity<ExtensionView> {
    o.view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap()
}

fn pick(o: &Open, preview: bool, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        o.view.update(cx, |this, cx| {
            this.show_surface_preview(0, preview, window, cx)
        })
    });
}

fn running(o: &Open, cx: &mut VisualTestContext) {
    o.wait_until(cx, |this, cx| {
        this.extension_view_at(0)
            .is_some_and(|v| *v.read(cx).status() == Status::Running)
    });
}

#[gpui::test]
fn a_file_with_a_preview_opens_in_it_and_starts_no_editor(cx: &mut TestAppContext) {
    let (o, cx) = open_svg(cx);
    let view = view_of(&o, cx);
    o.view.read_with(cx, |this, cx| {
        assert!(this.is_previewing(0));
        assert_eq!(this.tab_editor_kind(0, cx).unwrap(), "extension preview");
        assert!(this.preview_at(0).is_some());
        assert_eq!(this.active_view_mode(cx), Some(ViewMode::Preview));
        assert!(!this.tabs[0].has_changes(cx));
    });
    view.read_with(cx, |view, _| {
        assert_eq!(*view.status(), Status::Idle);
        assert_eq!(view.pid(), None);
        assert!(view.link().get().is_none());
        assert!(!view.link().is_opening());
    });
    // The switch has Preview and Edit and no Source.
    assert_eq!(
        surface_switch_buttons()
            .iter()
            .map(|b| b.1)
            .collect::<Vec<_>>(),
        [ViewMode::Preview, ViewMode::Rendered]
    );
}

#[gpui::test]
fn edit_starts_the_editor_in_the_same_tab_with_the_same_chat_view_and_link(
    cx: &mut TestAppContext,
) {
    let (o, cx) = open_svg(cx);
    let view = view_of(&o, cx);
    let chat = o
        .view
        .read_with(cx, |this, _| this.tabs[0].chat.entity_id());
    let link = view.read_with(cx, |v, _| v.link());
    pick(&o, false, cx);
    running(&o, cx);
    o.view.read_with(cx, |this, cx| {
        assert!(!this.is_previewing(0));
        assert_eq!(this.tabs.len(), 1);
        assert_eq!(this.tabs[0].chat.entity_id(), chat);
        assert_eq!(this.active_view_mode(cx), Some(ViewMode::Rendered));
        assert_eq!(
            this.extension_view_at(0).unwrap().entity_id(),
            view.entity_id()
        );
    });
    let (_, doc) = link.get().expect("the view's own link is the running one");
    assert_eq!(doc, view.read_with(cx, |v, _| v.doc_id().to_string()));
    assert!(view.read_with(cx, |v, _| v.pid()).is_some());
}

#[gpui::test]
fn preview_shows_the_editors_unsaved_document_and_edit_keeps_it(cx: &mut TestAppContext) {
    let (o, cx) = open_svg(cx);
    pick(&o, false, cx);
    running(&o, cx);
    let pid = view_of(&o, cx).read_with(cx, |v, _| v.pid());
    o.append("<!-- edited -->", cx);
    pick(&o, true, cx);
    o.wait_until(cx, |this, _| this.is_previewing(0));
    let media = o.view.read_with(cx, |this, _| this.preview_at(0)).unwrap();
    let expected = format!("{SVG}<!-- edited -->");
    o.wait_until(cx, |_, cx| {
        media.read(cx).held_bytes() == Some(expected.as_bytes())
    });
    o.view.read_with(cx, |this, cx| {
        assert!(this.tabs[0].is_dirty(cx), "the tab still shows unsaved");
    });
    pick(&o, false, cx);
    assert_eq!(view_of(&o, cx).read_with(cx, |v, _| v.pid()), pid);
    let (process, doc) = view_of(&o, cx)
        .read_with(cx, |v, _| v.link().get())
        .unwrap();
    assert_eq!(
        process.encode(&doc, Duration::from_secs(10)).unwrap(),
        expected.as_bytes()
    );
    assert_eq!(std::fs::read_to_string(&o.file).unwrap(), SVG);
}

#[gpui::test]
fn a_file_without_a_media_type_opens_in_the_editor(cx: &mut TestAppContext) {
    let (o, cx) = open_file(cx, "note.xtest", "text");
    running(&o, cx);
    o.view.read_with(cx, |this, cx| {
        assert!(!this.is_previewing(0));
        assert!(this.preview_at(0).is_none());
        assert_eq!(this.active_view_mode(cx), None);
        assert_eq!(this.tab_editor_kind(0, cx).unwrap(), "extension");
    });
}

#[gpui::test]
fn an_agent_tool_call_in_preview_switches_to_edit_and_runs(cx: &mut TestAppContext) {
    let (o, cx) = open_svg(cx);
    let link = view_of(&o, cx).read_with(cx, |v, _| v.link());
    let tools = ExtensionTools::new(Vec::new(), link);
    let call =
        std::thread::spawn(move || tools.call("append_text", json!({"text": "<!-- agent -->"})));
    o.wait_until(cx, |_, _| call.is_finished());
    assert!(call.join().unwrap().is_ok());
    o.view
        .read_with(cx, |this, _| assert!(!this.is_previewing(0)));
    o.wait_until(cx, |this, cx| this.tabs[0].is_dirty(cx));
    let (process, doc) = view_of(&o, cx)
        .read_with(cx, |v, _| v.link().get())
        .unwrap();
    assert_eq!(
        process.encode(&doc, Duration::from_secs(10)).unwrap(),
        format!("{SVG}<!-- agent -->").as_bytes()
    );
}

#[gpui::test]
fn a_change_on_disk_reloads_the_preview(cx: &mut TestAppContext) {
    let (o, cx) = open_svg(cx);
    let media = o.view.read_with(cx, |this, _| this.preview_at(0)).unwrap();
    o.wait_until(cx, |_, cx| media.read(cx).pixel_size() == Some((24, 24)));
    std::fs::write(&o.file, BIGGER).unwrap();
    let file = o.file.clone();
    cx.update(|window, cx| {
        o.view
            .update(cx, |this, cx| this.on_disk_change(&file, window, cx))
    });
    o.wait_until(cx, |_, cx| media.read(cx).pixel_size() == Some((48, 48)));
    o.view
        .read_with(cx, |this, _| assert!(this.is_previewing(0)));
    assert_eq!(
        view_of(&o, cx).read_with(cx, |v, _| v.status().clone()),
        Status::Idle
    );
}

#[gpui::test]
fn an_export_in_preview_starts_the_editor_behind_it(cx: &mut TestAppContext) {
    let (o, cx) = open_svg(cx);
    let link = view_of(&o, cx).read_with(cx, |v, _| v.link());
    assert!(link.wake(Wake::Background));
    running(&o, cx);
    o.view
        .read_with(cx, |this, _| assert!(this.is_previewing(0)));
    // The same through the producer the menu uses: it starts the editor itself.
    let (o, cx) = open_svg(cx);
    let producer = o
        .view
        .read_with(cx, |this, cx| this.export_producer(this.tabs[0].id, cx))
        .unwrap();
    let format = o
        .view
        .read_with(cx, |this, cx| this.export_formats_at(0, cx)[0].clone());
    let done = std::thread::spawn(move || {
        producer.produce(&format, &Default::default(), Duration::from_secs(20))
    });
    o.wait_until(cx, |_, _| done.is_finished());
    let produced = done.join().unwrap().expect("the export ran");
    assert_eq!(produced.bytes, SVG.as_bytes());
    o.view
        .read_with(cx, |this, _| assert!(this.is_previewing(0)));
}

#[gpui::test]
fn save_and_close_in_preview_act_as_for_a_media_tab(cx: &mut TestAppContext) {
    let (o, cx) = open_svg(cx);
    let saved = cx.update(|window, cx| {
        o.view.update(cx, |this, cx| {
            let id = this.tabs[0].id;
            this.save_tab_now(id, false, window, cx)
        })
    });
    assert!(!cx.foreground_executor().block_test(saved).unwrap());
    o.view
        .read_with(cx, |this, cx| assert!(!this.tabs[0].has_changes(cx)));
    let id = o.view.read_with(cx, |this, _| this.tabs[0].id);
    cx.update(|window, cx| o.view.update(cx, |this, cx| this.close_tab(id, window, cx)));
    assert!(!cx.has_pending_prompt());
    o.view
        .read_with(cx, |this, _| assert!(this.tabs.is_empty()));
}

#[gpui::test]
fn without_the_editor_the_media_preview_opens_the_file_with_no_switch(cx: &mut TestAppContext) {
    init_with_media(cx);
    let f = Fixture::new();
    let file = f.file("pic.svg", SVG.as_bytes());
    let (view, cx, _tx) = open(cx, &f.home, vec![file]);
    view.read_with(cx, |this, cx| {
        assert_eq!(this.tab_editor_kind(0, cx).unwrap(), "preview image");
        assert!(!this.is_previewing(0));
        assert_eq!(this.active_view_mode(cx), None);
    });
}

#[gpui::test]
fn an_idle_view_is_clean_cannot_save_and_follows_a_rename(cx: &mut TestAppContext) {
    let (o, cx) = open_svg(cx);
    let view = view_of(&o, cx);
    view.read_with(cx, |view, _| {
        assert!(!view.is_dirty());
        assert!(!view.request_save());
    });
    let new = o.f.dir.path().join("renamed.svg");
    std::fs::rename(&o.file, &new).unwrap();
    let id = o.view.read_with(cx, |this, _| this.tabs[0].id);
    cx.update(|window, cx| {
        o.view.update(cx, |this, cx| {
            this.retarget_tab(id, new.clone(), window, cx)
        })
    });
    o.view.read_with(cx, |this, _| {
        assert_eq!(this.tab_name(0).as_deref(), Some("renamed.svg"));
        assert!(this.is_previewing(0));
    });
    assert_eq!(view.read_with(cx, |v, _| v.path().to_path_buf()), new);
    assert!(view.read_with(cx, |v, _| v.is_idle()));
}

/// Runs the window until `done`, in real time: the editor is a process.
fn wait(
    what: &str,
    view: &Entity<MarginWindow>,
    cx: &mut VisualTestContext,
    done: impl Fn(&MarginWindow, &gpui::App) -> bool,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if view.read_with(cx, |this, cx| done(this, cx)) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn is_running(this: &MarginWindow, ix: usize, cx: &gpui::App) -> bool {
    this.extension_view_at(ix)
        .is_some_and(|v| *v.read(cx).status() == Status::Running)
}

#[gpui::test]
fn session_restore_brings_back_a_preview_tab_and_an_edit_tab(cx: &mut TestAppContext) {
    let (f, _panels) = prepare_xtest(cx, &[], false, &tweak);
    let pic = f.file("pic.svg", SVG.as_bytes());
    let note = f.file("note.xtest", b"text");
    let (view, vcx, _tx) = open(cx, &f.home, vec![pic, note]);
    wait("step 1", &view, vcx, |this, cx| is_running(this, 1, cx));
    view.update_in(vcx, |this, window, cx| this.activate(0, window, cx));
    // The person picked Edit on the first tab and Preview again: the mode is not remembered.
    view.update_in(vcx, |this, window, cx| {
        this.show_surface_preview(0, false, window, cx)
    });
    wait("step 2", &view, vcx, |this, cx| is_running(this, 0, cx));
    view.update_in(vcx, |this, window, cx| {
        this.show_surface_preview(0, true, window, cx)
    });
    wait("step 3", &view, vcx, |this, _| this.is_previewing(0));
    kill(vcx);

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    assert_eq!(
        view.read_with(vcx, |this, _| (this.tab_name(0), this.tab_name(1))),
        (Some("pic.svg".to_string()), Some("note.xtest".to_string()))
    );
    // A tab behind the front one opens its document when something needs it.
    view.update_in(vcx, |this, window, cx| this.start_editor(1, window, cx));
    wait("step 4", &view, vcx, |this, cx| is_running(this, 1, cx));
    view.read_with(vcx, |this, cx| {
        assert!(this.is_previewing(0));
        assert!(this.extension_view_at(0).unwrap().read(cx).is_idle());
        assert!(!this.is_previewing(1));
        assert_eq!(this.active_view_mode(cx), Some(ViewMode::Preview));
    });
}

#[gpui::test]
fn an_unsaved_edit_copy_comes_back_in_edit_after_a_kill(cx: &mut TestAppContext) {
    let (f, _panels) = prepare_xtest(cx, &[], false, &tweak);
    let pic = f.file("pic.svg", SVG.as_bytes());
    let (view, vcx, _tx) = open(cx, &f.home, vec![pic.clone()]);
    view.update_in(vcx, |this, window, cx| {
        this.show_surface_preview(0, false, window, cx)
    });
    wait("step 5", &view, vcx, |this, cx| is_running(this, 0, cx));
    let link = view
        .read_with(vcx, |this, _| this.extension_view_at(0))
        .unwrap()
        .read_with(vcx, |v, _| v.link());
    let (process, doc) = link.get().unwrap();
    process
        .mcp(
            &doc,
            json!({"jsonrpc":"2.0","id":0,"method":"tools/call",
                "params":{"name":"append_text","arguments":{"text":"<!-- unsaved -->"}}}),
            Duration::from_secs(10),
        )
        .unwrap();
    wait("step 6", &view, vcx, |this, cx| this.tabs[0].is_dirty(cx));
    let expected = format!("{SVG}<!-- unsaved -->");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        settle(vcx);
        let written = entry_dirs(&f.home)
            .first()
            .and_then(|dir| std::fs::read(dir.join("copy")).ok());
        if written.as_deref() == Some(expected.as_bytes()) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "no copy was written");
        std::thread::sleep(Duration::from_millis(50));
    }
    kill(vcx);

    let (view, vcx, _tx) = open(cx, &f.home, vec![]);
    wait("step 7", &view, vcx, |this, cx| is_running(this, 0, cx));
    view.read_with(vcx, |this, cx| {
        assert!(!this.is_previewing(0), "recovered changes open in Edit");
        assert!(this.tabs[0].is_dirty(cx));
    });
    let (process, doc) = view
        .read_with(vcx, |this, _| this.extension_view_at(0))
        .unwrap()
        .read_with(vcx, |v, _| v.link().get())
        .unwrap();
    assert_eq!(
        process.encode(&doc, Duration::from_secs(10)).unwrap(),
        expected.as_bytes()
    );
    assert_eq!(std::fs::read_to_string(&pic).unwrap(), SVG);
}
