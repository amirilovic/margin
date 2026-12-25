//! File panels and file drops for a fake extension: the test delivers the editor's messages to
//! the tab's view, as an extension process would, reads what the view sends back, and answers the
//! panels with a stub instead of AppKit.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::oneshot;
use gpui::{App, Entity, TestAppContext, VisualTestContext, Window};
use margin_editor_protocol::protocol::{
    CAP_FILES, CAP_FILES_DROP, EditorMessage, FileFilter, HostMessage, InputEvent, PickKind,
    PickRequest,
};

use super::ExtensionView;
use super::manifest::FileEditor;
use super::panels::{self, FilePanels, PanelRequest};
use crate::theme;

/// Panels that record what was asked and wait for the test to answer.
#[derive(Default)]
pub(crate) struct StubPanels {
    pub(crate) asked: RefCell<Vec<PanelRequest>>,
    waiting: RefCell<VecDeque<oneshot::Sender<Option<Vec<PathBuf>>>>>,
}

impl StubPanels {
    pub(crate) fn answer(&self, paths: Option<Vec<PathBuf>>) {
        let tx = self.waiting.borrow_mut().pop_front();
        tx.expect("a panel is open").send(paths).unwrap();
    }
}

impl FilePanels for StubPanels {
    fn show(
        &self,
        request: PanelRequest,
        _: &mut Window,
        _: &mut App,
    ) -> oneshot::Receiver<Option<Vec<PathBuf>>> {
        self.asked.borrow_mut().push(request);
        let (tx, rx) = oneshot::channel();
        self.waiting.borrow_mut().push_back(tx);
        rx
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    folder: PathBuf,
    view: Entity<ExtensionView>,
    panels: Rc<StubPanels>,
}

/// A tab for `contract.pdf` whose editor declared `capabilities`. The editor's executable is
/// missing, so no process runs: the test plays the extension.
fn fixture<'a>(
    capabilities: &[&str],
    cx: &'a mut TestAppContext,
) -> (Fixture, &'a mut VisualTestContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().to_path_buf();
    let file = folder.join("contract.pdf");
    std::fs::write(&file, b"%PDF-1.7").unwrap();
    let editor = Arc::new(FileEditor {
        id: "test.pdf".into(),
        extension: "test".into(),
        label: "Test".into(),
        extensions: vec!["pdf".into()],
        file_names: Vec::new(),
        writes: Vec::new(),
        executable: folder.join("missing"),
        tools: Vec::new(),
        create: Vec::new(),

        ..Default::default()
    });
    let panels = Rc::new(StubPanels::default());
    let stub = panels.clone();
    cx.update(|cx| {
        gpui_component::init(cx);
        theme::apply(theme::Appearance::Light, cx);
        super::ExtensionHost::init_with(Vec::new(), cx);
        panels::set_panels(stub, cx);
    });
    let capabilities: Vec<&str> = capabilities.to_vec();
    let (view, cx) = cx.add_window_view(move |window, cx| {
        let mut view = ExtensionView::new(editor, file, window, cx);
        view.set_test_capabilities(&capabilities);
        view
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| view.take_sent());
    (
        Fixture {
            _dir: dir,
            folder,
            view,
            panels,
        },
        cx,
    )
}

fn deliver(f: &Fixture, message: EditorMessage, cx: &mut VisualTestContext) {
    f.view
        .update_in(cx, |view, window, cx| view.deliver(message, window, cx));
    cx.run_until_parked();
}

fn sent(f: &Fixture, cx: &mut VisualTestContext) -> Vec<HostMessage> {
    f.view.read_with(cx, |view, _| view.take_sent())
}

fn pick(id: u64, request: PickRequest) -> EditorMessage {
    EditorMessage::FilesPick {
        doc: String::new(),
        id,
        request,
    }
}

fn picked(id: u64, paths: Option<Vec<PathBuf>>) -> HostMessage {
    HostMessage::FilesPicked {
        doc: String::new(),
        id,
        paths: paths.map(|paths| {
            paths
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        }),
    }
}

#[gpui::test]
fn an_open_panel_answers_with_the_chosen_photo(cx: &mut TestAppContext) {
    let (f, cx) = fixture(&[CAP_FILES], cx);
    let images = vec![FileFilter {
        name: "Image".into(),
        extensions: vec!["png".into(), "jpg".into(), "jpeg".into()],
    }];
    deliver(
        &f,
        pick(
            1,
            PickRequest {
                kind: PickKind::Open,
                title: Some("Choose a photo".into()),
                filters: images.clone(),
                ..Default::default()
            },
        ),
        cx,
    );
    // The panel starts in the tab's file's folder, filtered to images.
    assert_eq!(
        f.panels.asked.borrow().clone(),
        vec![PanelRequest {
            kind: PickKind::Open,
            title: Some("Choose a photo".into()),
            filters: images,
            directory: Some(f.folder.clone()),
            file_name: None,
        }]
    );
    assert_eq!(
        sent(&f, cx),
        Vec::new(),
        "nothing is answered while it shows"
    );

    let photo = f.folder.join("signature.jpg");
    f.panels.answer(Some(vec![photo.clone()]));
    cx.run_until_parked();
    assert_eq!(sent(&f, cx), vec![picked(1, Some(vec![photo]))]);
}

#[gpui::test]
fn a_second_pick_while_one_is_open_is_cancelled(cx: &mut TestAppContext) {
    let (f, cx) = fixture(&[CAP_FILES], cx);
    deliver(&f, pick(1, PickRequest::default()), cx);
    deliver(&f, pick(2, PickRequest::default()), cx);
    assert_eq!(f.panels.asked.borrow().len(), 1, "one panel at a time");
    assert_eq!(sent(&f, cx), vec![picked(2, None)]);

    // The first still answers, and the next pick shows again.
    f.panels.answer(None);
    cx.run_until_parked();
    assert_eq!(sent(&f, cx), vec![picked(1, None)]);
    deliver(&f, pick(3, PickRequest::default()), cx);
    assert_eq!(f.panels.asked.borrow().len(), 2);
}

#[gpui::test]
fn a_save_panel_gets_the_suggested_name_and_folder(cx: &mut TestAppContext) {
    let (f, cx) = fixture(&[CAP_FILES], cx);
    let exports = f.folder.join("exports");
    std::fs::create_dir(&exports).unwrap();
    deliver(
        &f,
        pick(
            5,
            PickRequest {
                kind: PickKind::Save,
                filters: vec![FileFilter {
                    name: "PNG".into(),
                    extensions: vec!["png".into()],
                }],
                directory: Some(exports.to_string_lossy().into_owned()),
                file_name: Some("contract area.png".into()),
                ..Default::default()
            },
        ),
        cx,
    );
    let asked = f.panels.asked.borrow().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].kind, PickKind::Save);
    assert_eq!(asked[0].directory.as_deref(), Some(exports.as_path()));
    assert_eq!(asked[0].file_name.as_deref(), Some("contract area.png"));

    let chosen = exports.join("contract area.png");
    f.panels.answer(Some(vec![chosen.clone()]));
    cx.run_until_parked();
    assert_eq!(sent(&f, cx), vec![picked(5, Some(vec![chosen]))]);
}

#[gpui::test]
fn picks_without_the_capability_or_after_a_restart_get_no_panel(cx: &mut TestAppContext) {
    let (f, cx) = fixture(&[], cx);
    deliver(&f, pick(1, PickRequest::default()), cx);
    assert!(f.panels.asked.borrow().is_empty());
    assert_eq!(sent(&f, cx), vec![picked(1, None)]);

    // A panel open when the document is reopened (Restart, or the tab closing) answers nobody.
    f.view
        .update(cx, |view, _| view.set_test_capabilities(&[CAP_FILES]));
    deliver(&f, pick(2, PickRequest::default()), cx);
    f.view
        .update_in(cx, |view, window, cx| view.restart(window, cx));
    cx.run_until_parked();
    sent(&f, cx);
    f.panels.answer(Some(vec![f.folder.join("late.png")]));
    cx.run_until_parked();
    assert_eq!(sent(&f, cx), Vec::new());
}

#[gpui::test]
fn refused_drops_open_as_tabs_and_drops_reach_an_editor_that_takes_them(cx: &mut TestAppContext) {
    let (f, cx) = fixture(&[CAP_FILES_DROP], cx);
    let photo = f.folder.join("photo.jpg");
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&f.view, move |_, event: &super::ExtensionViewEvent, _| {
            if let super::ExtensionViewEvent::OpenFiles(paths) = event {
                seen.borrow_mut().push(paths.clone());
            }
        })
        .detach();
    });
    deliver(
        &f,
        EditorMessage::DropRefused {
            doc: String::new(),
            paths: vec![photo.to_string_lossy().into_owned()],
        },
        cx,
    );
    assert_eq!(events.borrow().clone(), vec![vec![photo.clone()]]);

    // A running editor that takes drops gets the files at the drop position.
    f.view.update(cx, |view, _| view.run_for_tests());
    f.view.update(cx, |view, _| {
        assert!(view.takes_drops());
        view.drop_files(
            std::slice::from_ref(&photo),
            gpui::point(gpui::px(40.), gpui::px(30.)),
        );
    });
    let sent = sent(&f, cx);
    assert!(
        sent.iter().any(|m| matches!(
            m,
            HostMessage::Input { events, .. } if events.iter().any(|e| matches!(
                e,
                InputEvent::FilesDropped { paths, .. } if paths == &vec![photo.to_string_lossy().into_owned()]
            ))
        )),
        "{sent:?}"
    );
}

#[gpui::test]
fn init_reads_an_https_catalog_in_the_background(cx: &mut TestAppContext) {
    use super::ExtensionHost;
    use super::catalog::tests_hook;

    let url = "https://init-in-background.test/index.json".to_string();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    // The read blocks until released. Run on the calling thread it would time out here.
    tests_hook::serve(&url, move || {
        let released = wait
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned"))?
            .recv_timeout(std::time::Duration::from_secs(20));
        anyhow::ensure!(released.is_ok(), "the read ran on the calling thread");
        Ok(br#"{"extensions":[]}"#.to_vec())
    });
    let dir = tempfile::tempdir().unwrap();
    let support = dir.path().to_path_buf();
    cx.update(|cx| ExtensionHost::init_with_bundled(&support, None, &[url], cx));
    // init returned with the read still running.
    let (checking, error) = cx.update(|cx| ExtensionHost::catalog_state(cx));
    assert!(checking);
    assert!(error.is_none());
    release.send(()).unwrap();
    cx.run_until_parked();
    let (checking, error) = cx.update(|cx| ExtensionHost::catalog_state(cx));
    assert!(!checking);
    assert!(error.is_none(), "{error:?}");
    assert!(cx.update(|cx| ExtensionHost::catalog(cx)).is_some());
}

#[gpui::test]
fn a_command_joins_a_catalog_read_that_is_running(cx: &mut TestAppContext) {
    use super::ExtensionHost;
    use super::catalog::tests_hook;
    use futures::FutureExt as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let url = "https://joins-the-read.test/index.json".to_string();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    let reads = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    tests_hook::serve(&url, move || {
        counted.fetch_add(1, Ordering::SeqCst);
        let released = wait
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned"))?
            .recv_timeout(std::time::Duration::from_secs(20));
        anyhow::ensure!(released.is_ok(), "the read was never released");
        Ok(br#"{"extensions":[]}"#.to_vec())
    });
    let dir = tempfile::tempdir().unwrap();
    let support = dir.path().to_path_buf();
    // The read from init is still running when two commands ask for a fresh list.
    let (first, second) = cx.update(|cx| {
        ExtensionHost::init_with_bundled(&support, None, &[url], cx);
        (
            ExtensionHost::fresh_catalog(cx),
            ExtensionHost::fresh_catalog(cx),
        )
    });
    assert!(first.clone().now_or_never().is_none());
    assert!(second.clone().now_or_never().is_none());
    release.send(()).unwrap();
    cx.run_until_parked();
    assert!(first.now_or_never().is_some());
    assert!(second.now_or_never().is_some());
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

#[gpui::test]
fn a_failed_refresh_does_not_fall_back_to_a_later_address(cx: &mut TestAppContext) {
    use super::ExtensionHost;
    use super::catalog::{file_url, tests_hook};
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("index.json");
    std::fs::write(
        &old,
        br#"{"extensions":[{"id":"x","name":"X","version":"1.0.0","platforms":{"any":{"url":"x.tgz","sha256":"00"}},"type":"component"}]}"#,
    )
    .unwrap();
    let url = "https://keeps-the-first.test/index.json".to_string();
    let down = std::sync::Arc::new(AtomicBool::new(false));
    let is_down = down.clone();
    tests_hook::serve(&url, move || {
        anyhow::ensure!(!is_down.load(Ordering::SeqCst), "the server is down");
        Ok(br#"{"extensions":[{"id":"x","name":"X","version":"2.0.0","platforms":{"any":{"url":"x.tgz","sha256":"00"}},"type":"component"}]}"#.to_vec())
    });
    let urls = [url.clone(), file_url(&old)];
    let support = dir.path().to_path_buf();
    cx.update(|cx| ExtensionHost::init_with_bundled(&support, None, &urls, cx));
    cx.run_until_parked();
    let version = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            ExtensionHost::catalog(cx).and_then(|c| c.get("x").map(|e| e.version.clone()))
        })
    };
    assert_eq!(version(cx).as_deref(), Some("2.0.0"));
    down.store(true, Ordering::SeqCst);
    cx.update(|cx| {
        ExtensionHost::expire_catalog_for_tests(cx);
        drop(ExtensionHost::fresh_catalog(cx));
    });
    cx.run_until_parked();
    // The older list in the file does not replace the one from the https address.
    assert_eq!(version(cx).as_deref(), Some("2.0.0"));
    let (_, error) = cx.update(|cx| ExtensionHost::catalog_state(cx));
    assert!(error.unwrap().contains("down"));
}
