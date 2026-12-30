//! The permission prompt of the agent's `import_files` tool: the chat shows it while no turn
//! runs, and the person's answer reaches the thread that waits for it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use gpui::TestAppContext;
use margin_agent::policy::Decision;

use super::{Fixture, NOTES, chat, init, open_window, wait_for};
use crate::chat::{ChatItem, PermissionState};
use crate::extensions::import::ImportAsk;

fn ask_and_answer(allow: bool, cx: &mut TestAppContext) -> Decision {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    let policy = cx.update(|_, cx| crate::agents::AgentHub::global(cx).unwrap().policy());
    let title = ImportAsk {
        outside: vec!["/elsewhere/a.jpg".into(), "/elsewhere/b.mp4".into()],
    }
    .title();
    // The tool call runs on a thread of its own and blocks there.
    let waiting = std::thread::spawn(move || policy.ask(&md, title));
    wait_for(cx, "the permission card", |cx| {
        chat.read_with(cx, |chat, _| {
            chat.items().iter().any(|i| {
                matches!(
                    i,
                    ChatItem::Permission {
                        state: PermissionState::Pending(_),
                        ..
                    }
                )
            })
        })
    });
    let (title, kind, row) = chat.read_with(cx, |chat, _| {
        let row = chat
            .items()
            .iter()
            .position(|i| matches!(i, ChatItem::Permission { .. }))
            .unwrap();
        match &chat.items()[row] {
            ChatItem::Permission { title, kind, .. } => (title.clone(), kind.clone(), row),
            _ => unreachable!(),
        }
    });
    assert_eq!(
        title,
        "Import 2 files from outside this file's folder: a.jpg, b.mp4"
    );
    assert_eq!(kind, "read");
    cx.update(|_, cx| chat.update(cx, |chat, cx| chat.answer_permission(row, allow, cx)));
    cx.run_until_parked();
    waiting.join().unwrap()
}

#[gpui::test]
fn an_outside_file_prompt_shows_in_the_chat_without_a_turn_and_allow_reaches_the_tool(
    cx: &mut TestAppContext,
) {
    assert_eq!(ask_and_answer(true, cx), Decision::Allow);
}

#[gpui::test]
fn deny_reaches_the_tool_as_a_rejection(cx: &mut TestAppContext) {
    assert_eq!(ask_and_answer(false, cx), Decision::Reject);
}

#[gpui::test]
fn a_tab_with_no_chat_to_ask_rejects(_cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let policy = crate::agents::AppPolicy::new(margin_agent::DataDir::new(dir.path()));
    assert_eq!(
        policy.ask(&dir.path().join("a.md"), "Import".into()),
        Decision::Reject
    );
}
