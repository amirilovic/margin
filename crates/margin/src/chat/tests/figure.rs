//! A figure editor's tab under the agent: its edits redraw the diagram, and undo draws the old
//! text again. The `glyph` fixture's figure is the fake of `component::figure`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use gpui::{TestAppContext, VisualTestContext};

use super::{
    Fixture, MarginWindow, chat, edited_entry, editor_text, init, open_window, send, wait_for,
    wait_idle,
};
use crate::editors::blocks::diagram::DEBOUNCE;

const SOURCE: &str = "flowchart LR\n  A --> B\n";

fn figure(
    view: &gpui::Entity<MarginWindow>,
    cx: &mut VisualTestContext,
) -> gpui::Entity<crate::editors::FigureView> {
    view.read_with(cx, |this, cx| {
        this.active_text_editor()
            .and_then(|e| e.read(cx).figure_view().cloned())
    })
    .unwrap()
}

fn drawn(figure: &gpui::Entity<crate::editors::FigureView>, cx: &mut VisualTestContext) -> bool {
    figure.read_with(cx, |f, cx| f.is_drawn(cx))
}

#[gpui::test]
fn an_agent_edit_redraws_the_diagram_and_undo_draws_the_old_text(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    cx.update(|cx| crate::extensions::init_fixtures(&["markdown", "glyph"], cx));
    let path = f.file("flow.glyph", SOURCE);
    let (view, cx) = open_window(cx, &f.home, vec![path.clone()]);
    let figure = figure(&view, cx);
    wait_for(cx, "the first drawing", |cx| drawn(&figure, cx));
    let first = figure.read_with(cx, |f, _| f.render_count());

    let chat = chat(&view, cx);
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    let edited = editor_text(&view, cx);
    assert_ne!(edited, SOURCE);
    // The new text is asked for after the pause, without a click.
    cx.executor().advance_clock(DEBOUNCE);
    wait_for(cx, "the redraw", |cx| {
        figure.read_with(cx, |f, _| f.render_count()) > first && drawn(&figure, cx)
    });
    // The agent's turn saved the file.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);

    // The Edited card's Undo puts the old text back, and the old drawing with it.
    let entry = edited_entry(&chat, cx).unwrap();
    chat.update(cx, |chat, cx| chat.undo(Some(entry), cx));
    wait_for(cx, "the undo", |cx| editor_text(&view, cx) == SOURCE);
    let renders = figure.read_with(cx, |f, _| f.render_count());
    cx.executor().advance_clock(DEBOUNCE);
    wait_for(cx, "the old drawing", |cx| drawn(&figure, cx));
    // The old drawing was kept by source and theme, so nothing was drawn again.
    assert_eq!(figure.read_with(cx, |f, _| f.render_count()), renders);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), SOURCE);
}
