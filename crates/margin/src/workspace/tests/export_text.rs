//! File › Export and `margin export` on a text tab whose extension has an exporter module: the
//! test exporter, a component that runs in the core, so no editor process starts.

#![allow(clippy::panic)]

use std::rc::Rc;
use std::time::{Duration, Instant};

use margin_control::Reply;
use margin_control::transport::{Peer, prepare};
use serde_json::{Value, json};

use super::*;
use crate::chat::control::run_waiter;
use crate::control::ControlRequest;
use crate::export::test_exporter::{self, Setup};
use crate::extensions::manifest::load_extension;
use crate::extensions::panels;
use crate::extensions::tests::StubPanels;
use crate::menus::ExportAs;

struct Text {
    f: Fixture,
    view: Entity<MarginWindow>,
    panels: Rc<StubPanels>,
    file: PathBuf,
}

/// The window with `note.xexp` open holding `text`, the stub panels in place.
fn open_xexp<'a>(cx: &'a mut TestAppContext, text: &str) -> (Text, &'a mut VisualTestContext) {
    open_xexp_with(cx, text, Setup::default())
}

fn open_xexp_with<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    setup: Setup,
) -> (Text, &'a mut VisualTestContext) {
    init(cx);
    cx.executor().allow_parking();
    let f = Fixture::new();
    let extension = test_exporter::install(&setup);
    cx.update(|cx| ExtensionHost::init_with(load_extension(&extension).unwrap(), cx));
    let panels = Rc::new(StubPanels::default());
    let stub = panels.clone();
    cx.update(|cx| panels::set_panels(stub, cx));
    let file = f.file("note.xexp", text.as_bytes());
    let (view, cx, _tx) = open(cx, &f.home, vec![file.clone()]);
    (
        Text {
            f,
            view,
            panels,
            file,
        },
        cx,
    )
}

impl Text {
    fn wait_until(
        &self,
        cx: &mut VisualTestContext,
        done: impl Fn(&MarginWindow, &gpui::App) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            cx.run_until_parked();
            if self.view.read_with(cx, |this, cx| done(this, cx)) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.f.dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != "home" && n != "extensions")
            .collect();
        names.sort();
        names
    }
}

fn notices(o: &Text, cx: &mut VisualTestContext) -> Vec<String> {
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

fn format_ids() -> Vec<String> {
    let mut ids: Vec<String> = test_exporter::FORMATS
        .iter()
        .map(|f| f.0.to_string())
        .collect();
    ids.push("fail".into());
    ids
}

#[gpui::test]
fn a_text_tab_lists_the_formats_and_exports_its_unsaved_text(cx: &mut TestAppContext) {
    let (o, cx) = open_xexp(cx, "saved");
    type_text(&o.view, " and unsaved", cx);
    let text = o.view.read_with(cx, |this, cx| {
        this.active_text_editor().unwrap().read(cx).text(cx)
    });
    assert!(text.contains(" and unsaved"), "{text}");
    assert!(o.view.read_with(cx, |this, cx| this.tabs[0].is_dirty(cx)));
    let state = cx.update(|window, cx| o.view.read(cx).menu_state(window, cx));
    let ids: Vec<String> = state.exports.iter().map(|(id, _)| id.clone()).collect();
    assert_eq!(ids, format_ids());
    assert!(available(
        &ExportAs {
            format: "text".into()
        },
        cx
    ));

    cx.update(|window, cx| {
        window.dispatch_action(
            Box::new(ExportAs {
                format: "text".into(),
            }),
            cx,
        )
    });
    cx.run_until_parked();
    let asked = o.panels.asked.borrow().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].file_name.as_deref(), Some("note.out"));
    let target = o.f.dir.path().join("out.out");
    o.panels.answer(Some(vec![target.clone()]));
    o.wait_until(cx, |this, _| this.exporting.is_empty() && target.exists());
    let written = std::fs::read_to_string(&target).unwrap();
    assert!(
        written.starts_with("format=text\nname=note.xexp\n"),
        "{written}"
    );
    assert!(written.ends_with(&format!("---\n{text}")), "{written}");
    assert!(written.contains("\"mode\":\"light\""), "{written}");
    assert!(written.contains("\"mode\":\"dark\""), "{written}");
    assert!(written.contains("\"sizes\":{"), "{written}");

    // The tab keeps its unsaved text and its history, and the file on disk is as it was.
    assert!(o.view.read_with(cx, |this, cx| this.tabs[0].is_dirty(cx)));
    assert_eq!(std::fs::read_to_string(&o.file).unwrap(), "saved");
    let size = crate::extensions::catalog::human_size(written.len() as u64);
    // The test exporter's one warning shows in an alert, so the notice comes first.
    assert_eq!(notices(&o, cx), [format!("Exported out.out ({size}).")]);
    cx.update(|window, cx| {
        let editor = o.view.read(cx).active_text_editor().unwrap();
        let state = editor.read(cx).state().clone();
        state.read(cx).focus_handle(cx).focus(window, cx);
        window.dispatch_action(Box::new(gpui_component::input::Undo), cx);
    });
    cx.run_until_parked();
    let undone = o.view.read_with(cx, |this, cx| {
        this.active_text_editor().unwrap().read(cx).text(cx)
    });
    assert_eq!(undone, "saved", "the undo history is intact");
}

#[gpui::test]
fn an_export_reads_the_tab_text_whatever_the_view_mode(cx: &mut TestAppContext) {
    use crate::editors::ViewMode;
    let (o, cx) = open_xexp(cx, "saved");
    type_text(&o.view, " and unsaved", cx);
    // The export input is the editor's text (`export_producer`), which takes no view mode. Each
    // mode is asked for here; a tab without a rendered page keeps the mode it has, and the test
    // platform has no web view, so what this pins is that the written bytes do not depend on it.
    let mut written = Vec::new();
    for (n, mode) in [ViewMode::Preview, ViewMode::Rendered, ViewMode::Source]
        .into_iter()
        .enumerate()
    {
        cx.update(|window, cx| {
            let editor = o.view.read(cx).active_text_editor().unwrap();
            editor.update(cx, |editor, cx| editor.set_view_mode(mode, window, cx));
        });
        let target = o.f.dir.path().join(format!("out{n}.out"));
        cx.update(|window, cx| {
            window.dispatch_action(
                Box::new(ExportAs {
                    format: "text".into(),
                }),
                cx,
            )
        });
        cx.run_until_parked();
        o.panels.answer(Some(vec![target.clone()]));
        o.wait_until(cx, |this, _| this.exporting.is_empty() && target.exists());
        written.push(std::fs::read_to_string(&target).unwrap());
    }
    let text = o.view.read_with(cx, |this, cx| {
        this.active_text_editor().unwrap().read(cx).text(cx)
    });
    assert!(
        written[0].ends_with(&format!("---\n{text}")),
        "{}",
        written[0]
    );
    assert_eq!(written[0], written[1]);
    assert_eq!(written[1], written[2]);
}

// The CLI: the same checks as for a surface tab, with no editor to wait for.

fn call(tx: &UnboundedSender<ControlRequest>, cx: &mut VisualTestContext, request: Value) -> Reply {
    let prepared = prepare(&request.to_string()).unwrap();
    let (reply, answer) = std::sync::mpsc::channel();
    let (wait, waiter) = std::sync::mpsc::channel();
    tx.unbounded_send(ControlRequest {
        prepared,
        peer: Peer { uid: 0, pid: None },
        reply,
        wait,
    })
    .unwrap();
    cx.run_until_parked();
    let answered = answer.recv_timeout(Duration::from_secs(5)).unwrap();
    let (Reply::Ok(_), Ok(waiter)) = (&answered, waiter.try_recv()) else {
        return answered;
    };
    let job = std::thread::spawn(move || run_waiter(waiter, &mut |_| true));
    let deadline = Instant::now() + Duration::from_secs(60);
    while !job.is_finished() {
        assert!(Instant::now() < deadline, "the export did not end in 60 s");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    job.join().unwrap()
}

fn request(file: &Path, input: Value, dry_run: bool) -> Value {
    let mut full = json!({"file": file.to_string_lossy()});
    for (key, value) in input.as_object().unwrap() {
        full[key] = value.clone();
    }
    json!({"v": 1, "command": "export", "input": full, "dry_run": dry_run})
}

fn ok(reply: Reply) -> Value {
    match reply {
        Reply::Ok(value) => value,
        Reply::Err(err) => panic!("{err}"),
    }
}

fn error(reply: Reply) -> margin_control::ControlError {
    match reply {
        Reply::Err(err) => err,
        Reply::Ok(value) => panic!("expected an error, got {value}"),
    }
}

fn attach(o: &Text, cx: &mut VisualTestContext) -> UnboundedSender<ControlRequest> {
    let (tx, rx) = unbounded();
    cx.update(|window, cx| {
        o.view
            .update(cx, |this, cx| this.attach_control(rx, window, cx))
    });
    tx
}

fn tab_names(o: &Text, cx: &mut VisualTestContext) -> Vec<String> {
    o.view
        .read_with(cx, |this, _| this.tabs.iter().map(|t| t.name()).collect())
}

#[gpui::test]
fn the_command_lists_exports_and_checks_with_and_without_a_tab(cx: &mut TestAppContext) {
    let (o, cx) = open_xexp(cx, "front");
    let tx = attach(&o, cx);
    let other = o.f.file("other.xexp", b"second");

    // --list: the formats in manifest order, with a tab and without one, opening nothing.
    for file in [&o.file, &other] {
        let result = ok(call(&tx, cx, request(file, json!({"list": true}), false)));
        let ids: Vec<&str> = result["formats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, format_ids());
        assert_eq!(result["formats"][1]["media_type"], "text/html");
        assert_eq!(result["opened"], false);
    }
    assert_eq!(tab_names(&o, cx), ["note.xexp"]);

    // A tab that is open exports its unsaved text and stays dirty.
    type_text(&o.view, " unsaved", cx);
    let text = o.view.read_with(cx, |this, cx| {
        this.active_text_editor().unwrap().read(cx).text(cx)
    });
    let result = ok(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "text"}), false),
    ));
    let out = o.f.dir.path().join("note.out");
    assert_eq!(result["opened"], false);
    assert_eq!(result["format"], "text");
    assert_eq!(result["warnings"], json!(["a warning"]));
    let written = std::fs::read(&out).unwrap();
    assert_eq!(result["bytes"], written.len());
    let size = crate::extensions::catalog::human_size(written.len() as u64);
    assert_eq!(
        result["message"],
        format!("Exported note.xexp as Text to {} ({size}).", out.display())
    );
    assert!(
        String::from_utf8(written)
            .unwrap()
            .ends_with(&format!("---\n{text}"))
    );
    assert!(o.view.read_with(cx, |this, cx| this.tabs[0].is_dirty(cx)));

    // An existing target needs `--force` and stays as it was.
    let err = error(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "text"}), false),
    ));
    assert_eq!(err.code.as_str(), "file_exists");
    assert!(err.hint.is_some());
    assert!(std::fs::read_to_string(&out).unwrap().contains(&text));

    // A dry run opens and writes nothing, and checks the same things.
    let result = ok(call(
        &tx,
        cx,
        request(&other, json!({"format": "page"}), true),
    ));
    assert_eq!(result["dry_run"], true);
    assert_eq!(result["opened"], true);
    assert!(
        result["message"]
            .as_str()
            .unwrap()
            .starts_with("Would export")
    );
    assert_eq!(tab_names(&o, cx), ["note.xexp"]);
    assert!(!o.names().contains(&"other.html".to_string()));

    // A file with no tab opens behind the front one, with no editor to wait for.
    let result = ok(call(
        &tx,
        cx,
        request(&other, json!({"format": "text", "timeout": 60}), false),
    ));
    assert_eq!(result["opened"], true);
    let written = std::fs::read_to_string(o.f.dir.path().join("other.out")).unwrap();
    assert!(written.ends_with("---\nsecond"), "{written}");
    assert_eq!(tab_names(&o, cx), ["note.xexp", "other.xexp"]);
    assert_eq!(o.view.read_with(cx, |this, _| this.active), Some(0));
}

// A page to print: the menu and the command hand the exporter's page to the printer and write
// its PDF. The real print runs in `tests/print.rs`, because it needs the main thread's queue.

fn with_printer() -> Setup {
    crate::export::print::fake::install(crate::export::print::fake::echo);
    Setup {
        printed: true,
        ..Setup::default()
    }
}

#[gpui::test]
fn the_menu_writes_the_pdf_of_a_printed_page_and_a_cancelled_panel_writes_nothing(
    cx: &mut TestAppContext,
) {
    let setup = with_printer();
    let (o, cx) = open_xexp_with(cx, "<p>the page</p>", setup);
    let state = cx.update(|window, cx| o.view.read(cx).menu_state(window, cx));
    assert!(state.exports.iter().any(|(id, _)| id == "printed"));
    let export = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            window.dispatch_action(
                Box::new(ExportAs {
                    format: "printed".into(),
                }),
                cx,
            )
        });
        cx.run_until_parked();
    };

    export(cx);
    assert_eq!(
        o.panels.asked.borrow().last().unwrap().file_name.as_deref(),
        Some("note.pdf")
    );
    o.panels.answer(None);
    cx.run_until_parked();
    assert!(
        o.names().iter().all(|n| n == "note.xexp"),
        "{:?}",
        o.names()
    );
    assert!(o.view.read_with(cx, |this, _| this.exporting.is_empty()));

    export(cx);
    let target = o.f.dir.path().join("out.pdf");
    o.panels.answer(Some(vec![target.clone()]));
    o.wait_until(cx, |this, _| this.exporting.is_empty() && target.exists());
    let written = std::fs::read_to_string(&target).unwrap();
    assert!(
        written.starts_with("%PDF-fake\n<p>the page</p>"),
        "{written}"
    );
}

#[gpui::test]
fn the_command_writes_the_pdf_of_a_printed_page_with_the_pages_warnings(cx: &mut TestAppContext) {
    let setup = with_printer();
    let (o, cx) = open_xexp_with(cx, "<p>from the command</p>", setup);
    let tx = attach(&o, cx);
    let result = ok(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "printed"}), false),
    ));
    assert_eq!(result["format"], "printed");
    assert_eq!(result["warnings"], json!(["a printed warning"]));
    let written = std::fs::read(o.f.dir.path().join("note.pdf")).unwrap();
    assert_eq!(result["bytes"], written.len());
    assert!(written.starts_with(b"%PDF-fake\n<p>from the command</p>"));
}
