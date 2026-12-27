//! A selection in the Excalidraw or draw.io page, as the page posts it: the chip, `margin
//! selection`, the prompt the agent gets, and what the selection leaves alone. The messages are
//! the ones the headless run of the real page bundles logged.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};

use super::{Fixture, agent_text, chat, editor_text, init, open_window, send, wait_idle};
use crate::chat::ChatPanel;
use crate::extensions::ExtensionHost;
use crate::webext::WebExtView;
use crate::workspace::MarginWindow;

const CLEAR: &str = r#"{"t":"selection","range":null,"label":""}"#;

const EXCALIDRAW_ONE: &str = r#"{"t":"selection","label":"Rectangle","address":"rect-1","about":"The person selected Rectangle in plan.excalidraw, in the Excalidraw editor: the elements with id rect-1 in its \"elements\" array. Only these are selected."}"#;

const EXCALIDRAW_THREE: &str = r#"{"t":"selection","label":"3 shapes","address":"rect-1,dia-4,rect-5","about":"The person selected 3 shapes in plan.excalidraw, in the Excalidraw editor: the elements with id rect-1, dia-4, rect-5 in its \"elements\" array. Only these are selected."}"#;

const DRAWIO_ONE: &str = r#"{"t":"selection","label":"Server","address":"page=pg1 cells=2","about":"The person selected Server in flow.drawio, in the diagram editor: on the page with id pg1 (\"Page-1\"), the mxCell elements with id 2. Only these are selected."}"#;

const DRAWING: &str = "{\"type\":\"excalidraw\",\"version\":2,\"source\":\"margin\",\"elements\":[],\"appState\":{},\"files\":{}}\n";
const DIAGRAM: &str = "<mxfile><diagram id=\"pg1\" name=\"Page-1\"><mxGraphModel><root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/></root></mxGraphModel></diagram></mxfile>\n";

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Loads the fixture of extension `id` as the installed one, as the workspace tests load HTML.
fn load_extension(f: &Fixture, id: &str, cx: &mut TestAppContext) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/extensions")
        .join(id);
    let app = f.dir.path().join("app-extensions");
    let target = app.join(id).join("1.0.0");
    copy_dir(&source, &target);
    // The fixture of a web extension may leave out the entry page the manifest names.
    let entry = target.join("drawio/index.html");
    if id == "drawio" && !entry.exists() {
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(entry, "<!doctype html>").unwrap();
    }
    let installs = f.home.join("extensions");
    cx.update(|cx| {
        ExtensionHost::init_installed_with_bundled_for_tests(
            crate::extensions::catalog::Catalog::default(),
            installs,
            Some(app),
            cx,
        )
    });
}

struct Open {
    view: Entity<MarginWindow>,
    chat: Entity<ChatPanel>,
    page: Entity<WebExtView>,
}

fn opened<'a>(
    cx: &'a mut TestAppContext,
    f: &Fixture,
    id: &str,
    name: &str,
    content: &str,
) -> (Open, &'a mut VisualTestContext) {
    init(cx, &f.home);
    load_extension(f, id, cx);
    let file = f.file(name, content);
    let (view, cx) = open_window(cx, &f.home, vec![file]);
    let chat = chat(&view, cx);
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .expect("the file opens in a text editor");
    let page = editor
        .read_with(cx, |e, _| e.page().cloned())
        .expect("the extension is the page");
    // The test platform has no web view, so the tab opens in Source. The chip follows the page
    // only while the page shows.
    editor.update_in(cx, |e, window, cx| e.show_page_for_test(window, cx));
    cx.run_until_parked();
    assert!(editor.read_with(cx, |e, _| e.is_rendered()));
    (Open { view, chat, page }, cx)
}

fn post(open: &Open, json: &str, cx: &mut VisualTestContext) {
    open.page
        .update_in(cx, |page, window, cx| page.receive(json, window, cx));
    cx.run_until_parked();
}

fn chip(open: &Open, cx: &mut VisualTestContext) -> Option<(String, Option<String>)> {
    open.chat.read_with(cx, |chat, _| {
        chat.selection_chip()
            .map(|c| (c.label.clone(), c.address.clone()))
    })
}

fn info(open: &Open, cx: &mut VisualTestContext) -> Option<(String, Option<String>)> {
    open.chat.read_with(cx, |chat, cx| {
        chat.selection_info(cx).map(|i| (i.label, i.address))
    })
}

#[gpui::test]
fn an_excalidraw_selection_is_a_chip_and_the_agent_gets_the_ids(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let (open, cx) = opened(cx, &f, "excalidraw", "plan.excalidraw", DRAWING);
    assert_eq!(chip(&open, cx), None);

    // S1, S8: one shape. The chip and `margin selection` agree.
    post(&open, EXCALIDRAW_ONE, cx);
    let one = Some(("Rectangle".to_string(), Some("rect-1".to_string())));
    assert_eq!(chip(&open, cx), one);
    assert_eq!(info(&open, cx), one);
    send(&open.chat, "echo what is selected", cx);
    wait_idle(&open.chat, cx);
    let reply = agent_text(&open.chat, cx);
    assert!(
        reply.contains(
            "the elements with id rect-1 in its \"elements\" array. Only these are selected."
        ),
        "{reply}"
    );
    assert!(!reply.contains("CSS selector"), "{reply}");
    assert!(!reply.contains("a script on the page made it"), "{reply}");

    // S2: three shapes. The prompt names those ids and no others.
    post(&open, EXCALIDRAW_THREE, cx);
    let three = Some((
        "3 shapes".to_string(),
        Some("rect-1,dia-4,rect-5".to_string()),
    ));
    assert_eq!(chip(&open, cx), three);
    assert_eq!(info(&open, cx), three);
    send(&open.chat, "echo and now", cx);
    wait_idle(&open.chat, cx);
    let reply = agent_text(&open.chat, cx);
    let last = reply.rsplit("You sent: ").next().unwrap();
    assert!(last.contains("rect-1, dia-4, rect-5"), "{last}");
    assert!(!last.contains("ell-2"), "{last}");

    // S3: the clear removes the chip, and `margin selection` has nothing.
    post(&open, CLEAR, cx);
    assert_eq!(chip(&open, cx), None);
    assert_eq!(info(&open, cx), None);
}

#[gpui::test]
fn the_chip_stays_when_the_person_types_in_the_chat_and_a_selection_changes_no_file(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    let (open, cx) = opened(cx, &f, "excalidraw", "plan.excalidraw", DRAWING);
    let version = open.page.read_with(cx, |p, _| p.version());
    let text = editor_text(&open.view, cx);

    post(&open, EXCALIDRAW_ONE, cx);
    // S4: the page loses focus to the chat input and the person types. The page posts nothing
    // then, and the core keeps what it has.
    cx.update(|window, cx| {
        let focus = open.chat.read(cx).composer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.simulate_input("move it left");
    assert_eq!(
        open.chat
            .read_with(cx, |c, cx| c.composer().read(cx).value().to_string()),
        "move it left"
    );
    assert_eq!(
        chip(&open, cx),
        Some(("Rectangle".to_string(), Some("rect-1".to_string())))
    );

    // S6: selecting and clearing leaves the text and its version alone.
    post(&open, EXCALIDRAW_THREE, cx);
    post(&open, CLEAR, cx);
    post(&open, EXCALIDRAW_ONE, cx);
    post(&open, CLEAR, cx);
    assert_eq!(editor_text(&open.view, cx), text);
    assert_eq!(open.page.read_with(cx, |p, _| p.version()), version);
}

#[gpui::test]
fn a_drawio_selection_names_the_page_and_the_cells(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let (open, cx) = opened(cx, &f, "drawio", "flow.drawio", DIAGRAM);
    post(&open, DRAWIO_ONE, cx);
    let one = Some(("Server".to_string(), Some("page=pg1 cells=2".to_string())));
    assert_eq!(chip(&open, cx), one);
    assert_eq!(info(&open, cx), one);
    send(&open.chat, "echo what is selected", cx);
    wait_idle(&open.chat, cx);
    let reply = agent_text(&open.chat, cx);
    assert!(
        reply.contains("on the page with id pg1 (\"Page-1\"), the mxCell elements with id 2."),
        "{reply}"
    );
    assert!(!reply.contains("CSS selector"), "{reply}");
    post(&open, CLEAR, cx);
    assert_eq!(chip(&open, cx), None);
    assert_eq!(editor_text(&open.view, cx), DIAGRAM);
}
