//! Asking about text selected in a message: the button, the quote chip, and what the agent and
//! the transcript get.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use gpui::{
    AppContext as _, ClipboardItem, Entity, Focusable as _, Modifiers, MouseButton, Point,
    TestAppContext, VisualTestContext,
};
use gpui_base::TextSelection;

use super::{Fixture, NOTES, agent_text, chat, init, send, wait_idle};
use crate::chat::{ChatItem, ChatPanel, ChatPanelEvent};
use crate::workspace::MarginWindow;

/// Opens a window the way `main.rs` does, inside the Root that draws the text selection and takes
/// Cmd+C.
fn open_rooted<'a>(
    cx: &'a mut TestAppContext,
    f: &Fixture,
    paths: Vec<PathBuf>,
) -> (Entity<MarginWindow>, &'a mut VisualTestContext) {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    std::mem::forget(tx);
    let home = f.home.clone();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    let (_root, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| MarginWindow::new(home, paths, rx, window, cx));
        *out.borrow_mut() = Some(view.clone());
        gpui_component::Root::new(view, window, cx)
    });
    cx.run_until_parked();
    let view = slot.borrow().clone().unwrap();
    (view, cx)
}

/// Draws a frame, so bounds and the selection are current.
fn frame(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn row_bounds(cx: &mut VisualTestContext, ix: usize) -> gpui::Bounds<gpui::Pixels> {
    frame(cx);
    let selector: &'static str = Box::leak(format!("chat-row-{ix}").into_boxed_str());
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("nothing drawn as {selector}"))
}

/// Drags the mouse over the start of row `ix`, from its left edge across `width` pixels.
fn drag_over(cx: &mut VisualTestContext, ix: usize, from: f32, to: f32) {
    let bounds = row_bounds(cx, ix);
    let y = bounds.origin.y + gpui::px(9.);
    let start = Point::new(bounds.origin.x + gpui::px(from), y);
    let end = Point::new(bounds.origin.x + gpui::px(to), y);
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    frame(cx);
}

fn selected(cx: &mut VisualTestContext) -> String {
    cx.update(TextSelection::selected_text)
}

fn wait_session(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    super::wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |chat, _| chat.steerer.is_some())
    });
}

/// The index of the last agent row.
fn agent_row(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> usize {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .rposition(|i| matches!(i, ChatItem::Agent { .. }))
            .unwrap()
    })
}

fn ask(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<String> {
    chat.read_with(cx, |chat, _| chat.selection_ask().map(|a| a.text.clone()))
}

#[gpui::test]
fn dragging_over_agent_text_shows_the_button_and_asking_keeps_the_typed_text(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_rooted(cx, &f, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hello", cx);
    wait_idle(&chat, cx);
    assert!(
        agent_text(&chat, cx).contains("You sent: echo hello"),
        "{}",
        agent_text(&chat, cx)
    );
    // Something already typed in the composer.
    cx.update(|window, cx| chat.update(cx, |chat, cx| chat.set_draft("my own words", window, cx)));
    super::focus_composer(&chat, cx);

    let agent_row = agent_row(&chat, cx);
    drag_over(cx, agent_row, 1., 4000.);
    let text = selected(cx);
    assert!(text.contains("You sent"), "{text:?}");
    let shown = ask(&chat, cx).expect("the button shows");
    assert_eq!(shown, text.trim());
    assert!(cx.debug_bounds("ask-about-selection").is_some());

    super::click(cx, "ask-about-selection".into());
    let focused = cx.update(|window, cx| {
        chat.read(cx)
            .composer()
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
    });
    assert!(focused, "the composer has focus");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.quote(), Some(text.trim()));
        assert_eq!(chat.composer().read(cx).value().as_ref(), "my own words");
        assert!(chat.selection_ask().is_none());
    });
}

fn user_row(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> usize {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .rposition(|i| matches!(i, ChatItem::User { .. }))
            .unwrap()
    })
}

/// Selects the start of the last agent row and clicks "Ask about this". Returns the quote.
fn quote_agent_text(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> String {
    let ix = agent_row(chat, cx);
    drag_over(cx, ix, 1., 4000.);
    let text = ask(chat, cx).expect("the button shows");
    super::click(cx, "ask-about-selection".into());
    assert_eq!(
        chat.read_with(cx, |c, _| c.quote().map(str::to_string)),
        Some(text.clone())
    );
    text
}

fn last_user(
    chat: &Entity<ChatPanel>,
    cx: &mut VisualTestContext,
) -> (Option<String>, Option<String>) {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .rev()
            .find_map(|i| match i {
                ChatItem::User { context, quote, .. } => Some((context.clone(), quote.clone())),
                _ => None,
            })
            .unwrap()
    })
}

#[gpui::test]
fn the_persons_own_message_is_selectable_and_cmd_c_copies_from_either_kind(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_rooted(cx, &f, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hello there", cx);
    wait_idle(&chat, cx);

    for (name, ix) in [
        ("user", user_row(&chat, cx)),
        ("agent", agent_row(&chat, cx)),
    ] {
        // The composer had focus before the drag.
        super::focus_composer(&chat, cx);
        cx.write_to_clipboard(ClipboardItem::new_string("old".into()));
        // The user's bubble hugs the right edge, so aim at its text from the right.
        let bounds = row_bounds(cx, ix);
        let y = bounds.origin.y + gpui::px(9.);
        let (from, to) = if name == "user" {
            (
                bounds.right() - gpui::px(14.),
                bounds.right() - gpui::px(80.),
            )
        } else {
            (
                bounds.origin.x + gpui::px(1.),
                bounds.origin.x + gpui::px(4000.),
            )
        };
        cx.simulate_mouse_down(Point::new(from, y), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(Point::new(to, y), MouseButton::Left, Modifiers::none());
        frame(cx);
        cx.simulate_mouse_up(Point::new(to, y), MouseButton::Left, Modifiers::none());
        frame(cx);
        let text = selected(cx);
        assert!(!text.trim().is_empty(), "{name}: nothing selected");
        assert_eq!(ask(&chat, cx).as_deref(), Some(text.trim()), "{name}");
        assert!(cx.debug_bounds("ask-about-selection").is_some(), "{name}");

        cx.dispatch_action(gpui_component::input::Copy);
        cx.run_until_parked();
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.as_deref(), Some(text.trim()), "{name}");
    }
}

#[gpui::test]
fn a_sent_quote_reaches_the_agent_shows_on_the_row_and_survives_a_restart(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (quote, rows_before) = {
        let (view, cx) = open_rooted(cx, &f, vec![md.clone()]);
        let chat = chat(&view, cx);
        send(&chat, "echo hello", cx);
        wait_idle(&chat, cx);
        let quote = quote_agent_text(&chat, cx);
        // The chip shows before sending.
        assert!(cx.debug_bounds("quote-chip").is_some());
        send(&chat, "echo why", cx);
        wait_idle(&chat, cx);
        assert_eq!(
            chat.read_with(cx, |c, _| c.quote().map(str::to_string)),
            None
        );
        let reply = agent_text(&chat, cx);
        assert!(reply.contains(&quote), "{reply}");
        assert!(
            reply.contains("asking about this part of an earlier message"),
            "{reply}"
        );
        // A quote alone makes no `Lines` chip.
        assert_eq!(last_user(&chat, cx), (None, Some(quote.clone())));
        let rows = super::rows(&chat, cx);
        cx.update(|window, _| window.remove_window());
        (quote, rows)
    };
    let (view, cx) = open_rooted(cx, &f, vec![]);
    let chat = chat(&view, cx);
    assert_eq!(super::rows(&chat, cx), rows_before);
    assert_eq!(last_user(&chat, cx), (None, Some(quote)));
}

#[gpui::test]
fn a_quote_goes_into_a_running_turn_or_waits_in_the_queue_like_any_message(
    cx: &mut TestAppContext,
) {
    // Steered.
    let f = Fixture::with_steering("on");
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_rooted(cx, &f, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "slow please", cx);
    wait_session(&chat, cx);
    super::wait_for(cx, "the first text", |cx| {
        chat.read_with(cx, |c, _| {
            c.items()
                .iter()
                .any(|i| matches!(i, ChatItem::Agent { .. }))
        })
    });
    let quote = quote_agent_text(&chat, cx);
    send(&chat, "echo what is that", cx);
    assert_eq!(chat.read_with(cx, |c, _| c.queued().len()), 1);
    wait_idle(&chat, cx);
    let reply = agent_text(&chat, cx);
    assert!(reply.contains(&quote), "the agent got the quote: {reply}");
    assert_eq!(last_user(&chat, cx), (None, Some(quote)));
}

#[gpui::test]
fn a_queued_quoted_message_runs_later_and_goes_back_to_the_composer_after_stop(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_rooted(cx, &f, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo first", cx);
    wait_idle(&chat, cx);
    let quote = chat.read_with(cx, |_, _| "You sent: echo first".to_string());
    // A turn runs, and a quoted message waits behind it.
    send(&chat, "tools please", cx);
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.ask_about(0, quote.clone(), window, cx);
        })
    });
    send(&chat, "echo queued one", cx);
    assert_eq!(chat.read_with(cx, |c, _| c.queued().len()), 1);
    assert_eq!(
        chat.read_with(cx, |c, _| c.queue_quote(0)),
        Some(quote.clone())
    );
    // Stop puts it back, with its chip.
    cx.update(|window, cx| chat.update(cx, |chat, cx| chat.stop(window, cx)));
    cx.run_until_parked();
    chat.read_with(cx, |chat, cx| {
        assert!(chat.queued().is_empty());
        assert_eq!(chat.quote(), Some(quote.as_str()));
        assert_eq!(chat.composer().read(cx).value().as_ref(), "echo queued one");
    });
    wait_idle(&chat, cx);
    // Sent again, the quote goes out.
    cx.update(|window, cx| chat.update(cx, |chat, cx| chat.send(window, cx)));
    wait_idle(&chat, cx);
    assert!(agent_text(&chat, cx).contains(&quote));
    assert_eq!(last_user(&chat, cx).1, Some(quote));
}

#[gpui::test]
fn the_button_goes_when_the_selection_is_cleared(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_rooted(cx, &f, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hello", cx);
    wait_idle(&chat, cx);
    let ix = agent_row(&chat, cx);

    // Cleared from code.
    drag_over(cx, ix, 1., 4000.);
    assert!(ask(&chat, cx).is_some());
    cx.update(TextSelection::clear);
    frame(cx);
    assert!(ask(&chat, cx).is_none());
    assert!(cx.debug_bounds("ask-about-selection").is_none());

    // Cleared by a click elsewhere in the transcript.
    drag_over(cx, ix, 1., 4000.);
    assert!(ask(&chat, cx).is_some());
    let user = user_row(&chat, cx);
    let other = row_bounds(cx, user).center();
    cx.simulate_click(other, Modifiers::none());
    frame(cx);
    assert!(ask(&chat, cx).is_none());
    assert!(cx.debug_bounds("ask-about-selection").is_none());
}

#[gpui::test]
fn the_selection_and_button_stay_while_a_turn_adds_rows(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_rooted(cx, &f, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hello", cx);
    wait_idle(&chat, cx);
    let ix = agent_row(&chat, cx);
    drag_over(cx, ix, 1., 4000.);
    let before = selected(cx);
    assert!(!before.is_empty());

    send(&chat, "search the web", cx);
    wait_idle(&chat, cx);
    frame(cx);
    assert!(chat.read_with(cx, |c, _| c.items().len()) > ix + 2);
    assert_eq!(selected(cx), before);
    assert_eq!(ask(&chat, cx).as_deref(), Some(before.trim()));
    assert!(cx.debug_bounds("ask-about-selection").is_some());
}

#[gpui::test]
fn a_plain_click_on_a_tool_group_still_toggles_it_and_selects_nothing(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_rooted(cx, &f, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "search the web", cx);
    wait_idle(&chat, cx);
    let (start, _) = chat.read_with(cx, |chat, cx| chat.tool_group_rows(cx))[0].clone();
    assert!(!chat.read_with(cx, |chat, _| chat.tool_group_open(start)));
    super::click(cx, format!("tool-group-{start}"));
    assert!(chat.read_with(cx, |chat, _| chat.tool_group_open(start)));
    frame(cx);
    assert_eq!(selected(cx), "");
    assert!(ask(&chat, cx).is_none());
    assert!(cx.debug_bounds("ask-about-selection").is_none());
}

#[gpui::test]
fn a_document_selection_and_a_quote_go_together(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", "one\ntwo\nthree\nfour\n");
    let (view, cx) = open_rooted(cx, &f, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hello", cx);
    wait_idle(&chat, cx);
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    cx.update(|_, cx| {
        let state = editor.read(cx).state().clone();
        state.update(cx, |state, cx| state.set_selected_range(4..14, cx));
    });
    cx.run_until_parked();
    let quote = quote_agent_text(&chat, cx);
    frame(cx);
    // Both chips show before sending.
    assert!(cx.debug_bounds("quote-chip").is_some());
    assert_eq!(
        chat.read_with(cx, |c, _| c.selection_chip().map(|c| c.label.clone())),
        Some("Lines 2\u{2013}3".to_string())
    );
    send(&chat, "echo both", cx);
    wait_idle(&chat, cx);
    let reply = agent_text(&chat, cx);
    assert!(reply.contains("selected lines 2-3 of notes.md"), "{reply}");
    assert!(reply.contains(&quote), "{reply}");
    assert_eq!(
        last_user(&chat, cx),
        (Some("Lines 2\u{2013}3".to_string()), Some(quote))
    );
}

#[gpui::test]
fn the_row_menu_uses_the_selection_or_else_the_whole_message(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_rooted(cx, &f, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hello", cx);
    wait_idle(&chat, cx);
    let ix = agent_row(&chat, cx);
    let whole = "You sent: echo hello";

    // Nothing selected: the whole message.
    let (text, selection) = chat.read_with(cx, |c, _| c.menu_text(ix, whole));
    assert_eq!((text.as_str(), selection), (whole, false));
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.ask_about(ix, text.clone(), window, cx);
            chat.copy_message(ix, &text, cx);
        })
    });
    assert_eq!(
        chat.read_with(cx, |c, _| c.quote().map(str::to_string))
            .as_deref(),
        Some(whole)
    );
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(whole)
    );
    cx.update(|_, cx| chat.update(cx, |chat, cx| chat.dismiss_quote(cx)));

    // With a selection in that row: the selection.
    drag_over(cx, ix, 1., 60.);
    let part = ask(&chat, cx).unwrap();
    assert!(part.len() < whole.len(), "{part:?}");
    let (text, selection) = chat.read_with(cx, |c, _| c.menu_text(ix, whole));
    assert_eq!((text.as_str(), selection), (part.as_str(), true));
    // A selection in another row does not count.
    let (text, selection) = chat.read_with(cx, |c, _| c.menu_text(ix - 1, "other"));
    assert_eq!((text.as_str(), selection), ("other", false));
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.ask_about(ix, part.clone(), window, cx);
            chat.copy_message(ix, &part, cx);
        })
    });
    assert_eq!(
        chat.read_with(cx, |c, _| c.quote().map(str::to_string)),
        Some(part.clone())
    );
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some(part));
}

// Clicks on links. Each test moves the pointer onto the link and draws a frame first, as a real
// pointer does, then presses and releases with real mouse events.

const FILE_LINK: &str = "echo [the linked file is here](b.md)";

/// A chat with one agent row that echoes `markdown`, the files `b.md` and `sub/`, and the paths
/// the chat asked to open.
struct Linked<'a> {
    cx: &'a mut VisualTestContext,
    chat: Entity<ChatPanel>,
    row: usize,
    opens: std::rc::Rc<std::cell::RefCell<Vec<PathBuf>>>,
    _f: Fixture,
}

impl Linked<'_> {
    fn new<'a>(cx: &'a mut TestAppContext, markdown: &str) -> Linked<'a> {
        let f = Fixture::new();
        init(cx, &f.home);
        let md = f.file("notes.md", NOTES);
        f.file("b.md", "# B\n");
        std::fs::create_dir_all(f.dir.path().join("sub")).unwrap();
        let (view, cx) = open_rooted(cx, &f, vec![md]);
        let chat = chat(&view, cx);
        let opens = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opens.clone();
        cx.update(|_, cx| {
            cx.subscribe(&chat, move |_, event: &ChatPanelEvent, _| {
                if let ChatPanelEvent::OpenPath(path) = event {
                    seen.borrow_mut().push(path.clone());
                }
            })
            .detach();
        });
        send(&chat, markdown, cx);
        wait_idle(&chat, cx);
        let row = agent_row(&chat, cx);
        Linked {
            cx,
            chat,
            row,
            opens,
            _f: f,
        }
    }

    /// A point `dx` right of the row's left edge, on its first line or, with `last_line`, its last.
    fn on_link(&mut self, dx: f32, last_line: bool) -> Point<gpui::Pixels> {
        let b = row_bounds(self.cx, self.row);
        let y = if last_line {
            b.origin.y + b.size.height - gpui::px(9.)
        } else {
            b.origin.y + gpui::px(9.)
        };
        Point::new(b.origin.x + gpui::px(dx), y)
    }

    fn hover(&mut self, at: Point<gpui::Pixels>) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        frame(self.cx);
    }

    /// Moves onto `at`, presses, moves `dx` right and releases.
    fn click(&mut self, at: Point<gpui::Pixels>, dx: f32, count: usize) {
        self.hover(at);
        self.press_release(at, dx, count, MouseButton::Left);
    }

    fn press_release(
        &mut self,
        at: Point<gpui::Pixels>,
        dx: f32,
        count: usize,
        button: MouseButton,
    ) {
        let up = Point::new(at.x + gpui::px(dx), at.y);
        self.cx.simulate_event(gpui::MouseDownEvent {
            button,
            position: at,
            modifiers: Modifiers::none(),
            click_count: count,
            first_mouse: false,
        });
        frame(self.cx);
        if dx != 0. {
            self.cx.simulate_mouse_move(up, button, Modifiers::none());
            frame(self.cx);
        }
        self.cx.simulate_event(gpui::MouseUpEvent {
            button,
            position: up,
            modifiers: Modifiers::none(),
            click_count: count,
        });
        frame(self.cx);
    }

    fn opened_files(&self) -> Vec<String> {
        self.opens
            .borrow()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    fn assert_opened_file_once(&mut self) {
        assert_eq!(self.opened_files(), ["b.md"]);
        assert_eq!(selected(self.cx), "");
        assert!(ask(&self.chat, self.cx).is_none());
        assert!(self.cx.debug_bounds("ask-about-selection").is_none());
    }
}

fn file_link_click(cx: &mut TestAppContext, dx: f32) {
    let mut l = Linked::new(cx, FILE_LINK);
    let at = l.on_link(170., false);
    l.click(at, dx, 1);
    l.assert_opened_file_once();
}

#[gpui::test]
fn a_still_click_on_a_file_link_opens_it(cx: &mut TestAppContext) {
    file_link_click(cx, 0.);
}

#[gpui::test]
fn a_click_that_moves_half_a_pixel_opens_the_file_link(cx: &mut TestAppContext) {
    file_link_click(cx, 0.5);
}

#[gpui::test]
fn a_click_that_moves_a_pixel_opens_the_file_link(cx: &mut TestAppContext) {
    file_link_click(cx, 1.);
}

#[gpui::test]
fn a_click_that_moves_three_pixels_opens_the_file_link(cx: &mut TestAppContext) {
    file_link_click(cx, 3.);
}

#[gpui::test]
fn a_click_that_moves_four_pixels_opens_the_file_link(cx: &mut TestAppContext) {
    file_link_click(cx, 4.);
}

fn web_link_click(cx: &mut TestAppContext, dx: f32) {
    let mut l = Linked::new(cx, "echo [the web page link is here](https://example.com)");
    let at = l.on_link(170., false);
    l.click(at, dx, 1);
    assert_eq!(l.cx.opened_url().as_deref(), Some("https://example.com"));
    assert!(l.opened_files().is_empty());
}

fn folder_link_click(cx: &mut TestAppContext, dx: f32) {
    let mut l = Linked::new(cx, "echo [the linked folder is here](sub)");
    let at = l.on_link(170., false);
    l.click(at, dx, 1);
    let opened = l.cx.opened_path();
    let name = opened
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str());
    assert_eq!(name, Some("sub"));
    assert!(l.opened_files().is_empty());
}

// One link per test: the test platform keeps the last opened url and path for the whole test.
#[gpui::test]
fn a_still_click_on_a_web_link_opens_it(cx: &mut TestAppContext) {
    web_link_click(cx, 0.);
}

#[gpui::test]
fn a_click_that_moves_three_pixels_opens_the_web_link(cx: &mut TestAppContext) {
    web_link_click(cx, 3.);
}

#[gpui::test]
fn a_still_click_on_a_folder_link_opens_it(cx: &mut TestAppContext) {
    folder_link_click(cx, 0.);
}

#[gpui::test]
fn a_click_that_moves_three_pixels_opens_the_folder_link(cx: &mut TestAppContext) {
    folder_link_click(cx, 3.);
}

#[gpui::test]
fn a_link_that_wraps_opens_from_either_line(cx: &mut TestAppContext) {
    let label = "wrapping ".repeat(40);
    let markdown = format!("echo [{}](b.md)", label.trim());
    for last_line in [false, true] {
        let mut l = Linked::new(cx, &markdown);
        let b = row_bounds(l.cx, l.row);
        assert!(f32::from(b.size.height) > 30., "the link wraps: {b:?}");
        let at = l.on_link(if last_line { 20. } else { 170. }, last_line);
        l.click(at, 3., 1);
        l.assert_opened_file_once();
    }
}

#[gpui::test]
fn a_drag_that_starts_on_a_link_selects_and_opens_nothing(cx: &mut TestAppContext) {
    let mut l = Linked::new(cx, FILE_LINK);
    let at = l.on_link(170., false);
    l.click(at, 40., 1);
    assert!(!selected(l.cx).is_empty());
    assert!(l.opened_files().is_empty());
}

#[gpui::test]
fn a_drag_from_plain_text_to_a_link_selects_and_opens_nothing(cx: &mut TestAppContext) {
    let mut l = Linked::new(cx, FILE_LINK);
    let link = l.on_link(170., false);
    let start = l.on_link(10., false);
    l.hover(start);
    l.press_release(start, f32::from(link.x - start.x), 1, MouseButton::Left);
    assert!(!selected(l.cx).is_empty());
    assert!(l.opened_files().is_empty());
}

#[gpui::test]
fn a_click_on_a_link_opens_it_while_other_text_is_selected(cx: &mut TestAppContext) {
    for dx in [0., 3.] {
        let mut l = Linked::new(cx, FILE_LINK);
        let link = l.on_link(170., false);
        let start = l.on_link(10., false);
        l.hover(start);
        l.press_release(start, 80., 1, MouseButton::Left);
        assert!(!selected(l.cx).is_empty());
        l.click(link, dx, 1);
        l.assert_opened_file_once();
    }
}

#[gpui::test]
fn a_double_click_on_a_link_opens_it_once(cx: &mut TestAppContext) {
    let mut l = Linked::new(cx, FILE_LINK);
    let at = l.on_link(170., false);
    l.click(at, 0., 1);
    l.press_release(at, 0., 2, MouseButton::Left);
    assert_eq!(l.opened_files(), ["b.md"]);
}

#[gpui::test]
fn a_right_click_on_a_link_shows_the_row_menu_and_opens_nothing(cx: &mut TestAppContext) {
    let mut l = Linked::new(cx, FILE_LINK);
    let at = l.on_link(170., false);
    let before = l.cx.update(|window, cx| window.focused(cx));
    l.hover(at);
    l.press_release(at, 0., 1, MouseButton::Right);
    assert!(l.opened_files().is_empty());
    assert!(l.cx.opened_url().is_none() && l.cx.opened_path().is_none());
    let after = l.cx.update(|window, cx| window.focused(cx));
    assert_ne!(before, after, "the menu took the focus");
    // The menu has "Ask about selection" first and "Copy" second, and both act on the whole
    // message, since nothing is selected.
    let whole = agent_text(&l.chat, l.cx);
    l.cx.simulate_keystrokes("down enter");
    assert_eq!(
        l.chat
            .read_with(l.cx, |c, _| c.quote().map(str::to_string))
            .as_deref(),
        Some(whole.as_str()),
        "the first item is Ask about selection"
    );
    // A second right click: the second item copies the message.
    l.hover(at);
    l.press_release(at, 0., 1, MouseButton::Right);
    l.cx.simulate_keystrokes("down down enter");
    assert_eq!(
        l.cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(whole.as_str()),
        "the second item is Copy"
    );
    assert!(l.opened_files().is_empty());
}
