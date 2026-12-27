//! An editor that opens files by path (`opensPath`), against the test extension: the core sends
//! `init` and `reload` with no bytes, never reads the file, and tells a change on disk by its
//! modification time and size. The editor's own project type (`.xtest`, in `writes`) opens with
//! its bytes as any file does.

#![allow(clippy::panic)]
#![cfg(target_os = "macos")]

use std::time::Duration;

use serde_json::{Value, json};

use super::export::{Open, open_xtest_custom};
use super::*;

const SOURCE: &str = "a very large source file, standing in for a video";

/// The test editor opens `.big` files by path and writes `.xtest` files.
fn tweak(manifest: &mut Value) {
    let editor = &mut manifest["contributes"]["fileEditors"][0];
    editor["selector"] = json!(["*.big", "*.xtest"]);
    editor["writes"] = json!(["*.xtest"]);
    editor["opensPath"] = json!(true);
}

fn open_file<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
    text: &str,
) -> (Open, &'a mut VisualTestContext) {
    let (o, cx) = open_xtest_custom(cx, name, text, &[], true, true, &tweak);
    o.wait_until(cx, |this, cx| {
        this.active_extension_view()
            .is_some_and(|v| *v.read(cx).status() == Status::Running)
    });
    (o, cx)
}

/// What the editor holds now: the test editor keeps the bytes of `init` and `reload` as text.
fn held(o: &Open, cx: &mut VisualTestContext) -> String {
    let view = o
        .view
        .read_with(cx, |this, _| this.active_extension_view())
        .unwrap();
    let (process, doc) = view.read_with(cx, |v, _| v.link().get()).unwrap();
    String::from_utf8(process.encode(&doc, Duration::from_secs(10)).unwrap()).unwrap()
}

fn known(o: &Open, cx: &mut VisualTestContext) -> Option<Vec<u8>> {
    o.view
        .read_with(cx, |this, _| this.tabs[0].known_bytes.clone())
}

fn changed_on_disk(o: &Open, cx: &mut VisualTestContext) {
    let file = o
        .view
        .read_with(cx, |this, _| this.tabs[0].path.clone())
        .unwrap();
    cx.update(|window, cx| {
        o.view
            .update(cx, |this, cx| this.on_disk_change(&file, window, cx))
    });
}

#[gpui::test]
fn a_source_opens_with_no_bytes_and_the_core_keeps_none(cx: &mut TestAppContext) {
    let (o, cx) = open_file(cx, "clip.big", SOURCE);
    assert_eq!(held(&o, cx), "", "init carried no bytes");
    assert_eq!(known(&o, cx), None, "the core kept no copy");
    o.view.read_with(cx, |this, cx| {
        let view = this.active_extension_view().unwrap();
        assert!(view.read(cx).editor().opens_by_path(&o.file));
        assert!(!this.tabs[0].has_changes(cx));
    });
}

#[gpui::test]
fn the_editors_own_type_opens_with_its_bytes(cx: &mut TestAppContext) {
    let (o, cx) = open_file(cx, "clip.xtest", "project");
    assert_eq!(held(&o, cx), "project");
    assert_eq!(known(&o, cx), Some(b"project".to_vec()));
}

#[gpui::test]
fn a_change_on_disk_reloads_a_clean_source_with_no_bytes(cx: &mut TestAppContext) {
    let (o, cx) = open_file(cx, "clip.big", SOURCE);
    std::fs::write(&o.file, format!("{SOURCE}, and more of it")).unwrap();
    changed_on_disk(&o, cx);
    cx.run_until_parked();
    assert_eq!(held(&o, cx), "", "reload carried no bytes");
    assert_eq!(known(&o, cx), None);
    // The change is taken as seen: looking again finds nothing new.
    let stamp = o.view.read_with(cx, |this, _| this.tabs[0].disk_stamp);
    changed_on_disk(&o, cx);
    assert_eq!(
        o.view.read_with(cx, |this, _| this.tabs[0].disk_stamp),
        stamp
    );
    assert!(!o.view.read_with(cx, |this, _| this.tabs[0].disk_changed));
}

#[gpui::test]
fn a_change_on_disk_flags_a_dirty_source_and_sends_nothing(cx: &mut TestAppContext) {
    let (o, cx) = open_file(cx, "clip.big", SOURCE);
    o.append("edit", cx);
    std::fs::write(&o.file, format!("{SOURCE}, and more of it")).unwrap();
    changed_on_disk(&o, cx);
    o.view
        .read_with(cx, |this, _| assert!(this.tabs[0].disk_changed));
    assert_eq!(held(&o, cx), "edit", "the unsaved edit stays");
}

#[gpui::test]
fn a_bytes_file_still_reloads_with_its_bytes(cx: &mut TestAppContext) {
    let (o, cx) = open_file(cx, "clip.xtest", "project");
    std::fs::write(&o.file, "project, changed").unwrap();
    changed_on_disk(&o, cx);
    o.wait_until(cx, |this, _| {
        this.tabs[0].known_bytes.as_deref() == Some(b"project, changed")
    });
    assert_eq!(held(&o, cx), "project, changed");
}

#[gpui::test]
fn saving_a_source_writes_only_the_project_and_the_tab_moves_to_it(cx: &mut TestAppContext) {
    let (o, cx) = open_file(cx, "clip.big", SOURCE);
    o.append("cut", cx);
    let saved = cx.update(|window, cx| {
        o.view.update(cx, |this, cx| {
            let id = this.tabs[0].id;
            this.save_tab_now(id, false, window, cx)
        })
    });
    assert!(cx.foreground_executor().block_test(saved).unwrap());
    let project = o.file.with_extension("xtest");
    assert_eq!(std::fs::read_to_string(&project).unwrap(), "cut");
    assert_eq!(
        std::fs::read_to_string(&o.file).unwrap(),
        SOURCE,
        "the source is untouched"
    );
    o.view.read_with(cx, |this, _| {
        assert_eq!(this.tabs[0].path.as_deref(), Some(project.as_path()));
    });
    // The tab now follows its project as any file: the core knows its bytes.
    assert_eq!(known(&o, cx), Some(b"cut".to_vec()));
    // A second save writes only the project.
    o.append("more", cx);
    let saved = cx.update(|window, cx| {
        o.view.update(cx, |this, cx| {
            let id = this.tabs[0].id;
            this.save_tab_now(id, false, window, cx)
        })
    });
    assert!(cx.foreground_executor().block_test(saved).unwrap());
    assert_eq!(std::fs::read_to_string(&project).unwrap(), "cutmore");
    assert_eq!(std::fs::read_to_string(&o.file).unwrap(), SOURCE);
}

#[gpui::test]
fn a_save_never_replaces_a_project_that_is_already_there(cx: &mut TestAppContext) {
    let (o, cx) = open_file(cx, "clip.big", SOURCE);
    let other = o.file.with_extension("xtest");
    std::fs::write(&other, "somebody else's project").unwrap();
    o.append("cut", cx);
    let saved = cx.update(|window, cx| {
        o.view.update(cx, |this, cx| {
            let id = this.tabs[0].id;
            this.save_tab_now(id, false, window, cx)
        })
    });
    assert!(cx.foreground_executor().block_test(saved).unwrap());
    assert_eq!(
        std::fs::read_to_string(&other).unwrap(),
        "somebody else's project"
    );
    let moved = o.file.with_file_name("clip 2.xtest");
    assert_eq!(std::fs::read_to_string(&moved).unwrap(), "cut");
}
