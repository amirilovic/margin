//! Tables in the rendered view: the cells with their context menu, the `+` bars that add a
//! row or a column at the end, and Tab and Return between cells. The source edits are in
//! [`crate::editors::markdown::table`].

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, ParentElement, StatefulInteractiveElement, Styled, Window,
    actions, deferred, div, font, prelude::FluentBuilder, px,
};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};

use super::MarkdownView;
use crate::editors::markdown::doc::{Align, Block, Kind, Spot};
use crate::editors::markdown::edit::Caret;
use crate::editors::markdown::table::{self, TableOp};
use crate::theme::Tokens;

actions!(
    markdown_tables,
    [
        InsertRowBelow,
        InsertRowAbove,
        InsertColumnRight,
        InsertColumnLeft,
        DeleteRow,
        DeleteColumn,
        AlignColumnLeft,
        AlignColumnCenter,
        AlignColumnRight,
    ]
);

/// The table keys, in the Markdown view's key context. ⌘↩ and ⇧⌘⌫ are Typora's keys for a
/// row below and deleting a row; the others follow from them.
pub(super) fn bind_keys(cx: &mut App) {
    let c = Some(super::KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-enter", InsertRowBelow, c),
        KeyBinding::new("cmd-shift-enter", InsertRowAbove, c),
        KeyBinding::new("alt-cmd-right", InsertColumnRight, c),
        KeyBinding::new("alt-cmd-left", InsertColumnLeft, c),
        KeyBinding::new("cmd-shift-backspace", DeleteRow, c),
        KeyBinding::new("alt-cmd-shift-backspace", DeleteColumn, c),
    ]);
}

/// The table commands, by what they do at the caret's cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    RowBelow,
    RowAbove,
    ColumnRight,
    ColumnLeft,
    DeleteRow,
    DeleteColumn,
    Align(Align),
}

/// Registers the table actions on the view's root element.
pub(super) fn on_actions<E: InteractiveElement>(el: E, cx: &mut Context<MarkdownView>) -> E {
    el.on_action(cx.listener(|this, _: &InsertRowBelow, window, cx| {
        this.table_command(Command::RowBelow, window, cx)
    }))
    .on_action(cx.listener(|this, _: &InsertRowAbove, window, cx| {
        this.table_command(Command::RowAbove, window, cx)
    }))
    .on_action(cx.listener(|this, _: &InsertColumnRight, window, cx| {
        this.table_command(Command::ColumnRight, window, cx)
    }))
    .on_action(cx.listener(|this, _: &InsertColumnLeft, window, cx| {
        this.table_command(Command::ColumnLeft, window, cx)
    }))
    .on_action(cx.listener(|this, _: &DeleteRow, window, cx| {
        this.table_command(Command::DeleteRow, window, cx)
    }))
    .on_action(cx.listener(|this, _: &DeleteColumn, window, cx| {
        this.table_command(Command::DeleteColumn, window, cx)
    }))
    .on_action(cx.listener(|this, _: &AlignColumnLeft, window, cx| {
        this.table_command(Command::Align(Align::Left), window, cx)
    }))
    .on_action(cx.listener(|this, _: &AlignColumnCenter, window, cx| {
        this.table_command(Command::Align(Align::Center), window, cx)
    }))
    .on_action(cx.listener(|this, _: &AlignColumnRight, window, cx| {
        this.table_command(Command::Align(Align::Right), window, cx)
    }))
}

impl MarkdownView {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_table(
        &self,
        ix: usize,
        block: &Block,
        aligns: &[Align],
        rows: &[usize],
        focused: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cols = aligns
            .len()
            .max(rows.iter().copied().max().unwrap_or(1))
            .max(1);
        // Column widths from the longest cell text.
        let char_w = t.prose_size.as_f32() * 0.55;
        let mut widths = vec![60f32; cols];
        let mut field_ix = 0;
        for &count in rows {
            for col in 0..count {
                if let Some(f) = block.fields.get(field_ix + col) {
                    let w = (f.text.chars().count() as f32 * char_w + 24.).clamp(60., 320.);
                    if let Some(slot) = widths.get_mut(col) {
                        *slot = slot.max(w);
                    }
                }
            }
            field_ix += count;
        }
        let explicit: Vec<Option<Align>> = (0..cols)
            .map(|col| table::column_align(&self.doc, ix, col))
            .collect();
        let base = font(t.ui_font.clone());
        let mut bold = base.clone();
        bold.weight = FontWeight::SEMIBOLD;
        let mut grid = div()
            .flex()
            .flex_col()
            .border_l_1()
            .border_t_1()
            .border_color(t.border);
        let mut field_ix = 0;
        for (row_ix, &count) in rows.iter().enumerate() {
            let offer = table::offer(&self.doc, ix, row_ix);
            let mut row = div().flex().flex_row();
            for col in 0..cols {
                let width = widths.get(col).copied().unwrap_or(60.);
                let mut cell = div()
                    .w(px(width))
                    .px(px(12.))
                    .py(px(6.))
                    .border_r_1()
                    .border_b_1()
                    .border_color(t.border)
                    .when(row_ix == 0, |this| this.bg(t.bg_panel));
                let field = field_ix + col;
                let Some(f) = block.fields.get(field).filter(|_| col < count) else {
                    row = row.child(cell);
                    continue;
                };
                let spot = Spot { block: ix, field };
                let runs = Self::runs(f, if row_ix == 0 { &bold } else { &base }, t.text, t);
                let align = aligns.get(col).copied().unwrap_or(Align::Left);
                cell = cell
                    .flex()
                    .when(align == Align::Right, |this| this.justify_end())
                    .when(align == Align::Center, |this| this.justify_center())
                    .child(self.field_element(spot, f, runs, focused, t));
                let current = explicit.get(col).copied().flatten();
                let focus = self.focus.clone();
                let menu = div()
                    .id(("md-cell", field))
                    .child(cell)
                    // A right click puts the caret in the cell, which the menu acts on.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            this.caret_to_cell(spot, window, cx);
                        }),
                    )
                    .context_menu(move |menu, _, _| {
                        let item = |label: &'static str, action: Box<dyn gpui::Action>| {
                            PopupMenuItem::new(label).action(action)
                        };
                        menu.action_context(focus.clone())
                            .item(
                                item("Insert row above", Box::new(InsertRowAbove))
                                    .disabled(!offer.insert_above),
                            )
                            .item(item("Insert row below", Box::new(InsertRowBelow)))
                            .item(item("Insert column left", Box::new(InsertColumnLeft)))
                            .item(item("Insert column right", Box::new(InsertColumnRight)))
                            .separator()
                            .item(
                                item("Delete row", Box::new(DeleteRow)).disabled(!offer.delete_row),
                            )
                            .item(
                                item("Delete column", Box::new(DeleteColumn))
                                    .disabled(!offer.delete_column),
                            )
                            .separator()
                            .item(
                                item("Align column left", Box::new(AlignColumnLeft))
                                    .checked(current == Some(Align::Left)),
                            )
                            .item(
                                item("Align column center", Box::new(AlignColumnCenter))
                                    .checked(current == Some(Align::Center)),
                            )
                            .item(
                                item("Align column right", Box::new(AlignColumnRight))
                                    .checked(current == Some(Align::Right)),
                            )
                    });
                row = row.child(menu);
            }
            field_ix += count;
            grid = grid.child(row);
        }
        let bars = (self.hovered == Some(ix)).then(|| self.render_table_bars(ix, t, cx));
        div()
            .flex()
            .text_size(t.prose_size * (14. / 15.))
            .line_height(px(20.))
            .py(px(4.))
            .child(
                div()
                    .relative()
                    .child(grid)
                    .children(bars.into_iter().flatten()),
            )
            .into_any_element()
    }

    /// The `+` bars along the table's right and bottom edges. They are drawn over what is
    /// around the table, so they take no space, and after it, so their handlers run first and
    /// the block under the bottom bar does not take the hover from the table.
    fn render_table_bars(&self, ix: usize, t: &Tokens, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let fill = t.fill;
        let accent = t.accent;
        let color = t.text_3;
        let bar = |id: &'static str, tip: &'static str| {
            div()
                .id((id, ix))
                .absolute()
                .rounded(px(4.))
                .bg(fill)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .line_height(px(13.))
                .text_color(color)
                .cursor_pointer()
                .hover(move |s| s.bg(accent).text_color(gpui::white()))
                .child("+")
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_hover(cx.listener(|this, hovered: &bool, _, _| {
                    this.on_table_bar = *hovered;
                }))
        };
        let right = bar("md-table-add-column", "Add a column")
            .top_0()
            .bottom_0()
            .right(px(-20.))
            .w(px(14.))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.add_table_column(ix, window, cx);
            }));
        let bottom = bar("md-table-add-row", "Add a row")
            .left_0()
            .right_0()
            .bottom(px(-18.))
            .h(px(14.))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.add_table_row(ix, window, cx);
            }));
        [
            deferred(right).with_priority(1).into_any_element(),
            deferred(bottom).with_priority(1).into_any_element(),
        ]
    }

    /// Puts the caret at the end of the cell at `spot`, unless it is in that cell already.
    fn caret_to_cell(&mut self, spot: Spot, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.caret().is_some_and(|c| c.spot == spot) {
            return;
        }
        if let Some(end) = self.doc.field(spot).map(|f| f.end()) {
            self.end_typing(cx);
            self.set_head(end, Some(spot), false, cx);
        }
    }

    /// A table command from the keyboard or the context menu, at the caret's cell. Outside a
    /// table the key goes on to other handlers.
    fn table_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let cell = self.caret().and_then(|caret| {
            let block = self.doc.blocks.get(caret.spot.block)?;
            let Kind::Table { rows, .. } = &block.kind else {
                return None;
            };
            Some((caret.spot.block, table::cell_of(rows, caret.spot.field)?))
        });
        let Some((ix, (row, col))) = cell else {
            cx.propagate();
            return;
        };
        let op = match command {
            Command::RowBelow => TableOp::InsertRow { at: row + 1 },
            Command::RowAbove if row == 0 => return,
            Command::RowAbove => TableOp::InsertRow { at: row },
            Command::ColumnRight => TableOp::InsertColumn { at: col + 1 },
            Command::ColumnLeft => TableOp::InsertColumn { at: col },
            Command::DeleteRow => TableOp::DeleteRow { row },
            Command::DeleteColumn => TableOp::DeleteColumn { col },
            Command::Align(align) => TableOp::Align { col, align },
        };
        self.run_table_op(ix, op, (row, col), window, cx);
    }

    /// The bottom `+`: an empty row at the end, with the caret in its first cell.
    pub fn add_table_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Kind::Table { rows, .. }) = self.doc.blocks.get(ix).map(|b| &b.kind) else {
            return;
        };
        let at = rows.len();
        self.run_table_op(ix, TableOp::InsertRow { at }, (at, 0), window, cx);
    }

    /// The right `+`: an empty column at the end, with the caret in its header cell.
    pub fn add_table_column(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Kind::Table { rows, aligns }) = self.doc.blocks.get(ix).map(|b| &b.kind) else {
            return;
        };
        let at = aligns.len().max(rows.first().copied().unwrap_or(0));
        self.run_table_op(ix, TableOp::InsertColumn { at }, (0, at), window, cx);
    }

    /// Applies `op` to the table in block `ix` as one undo step and puts the caret in the cell
    /// the edit names. `from` is the cell the person acted on.
    pub(super) fn run_table_op(
        &mut self,
        ix: usize,
        op: TableOp,
        from: (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let Some(edit) = table::edit(&self.doc, ix, op, from) else {
            return;
        };
        let Some(start) = self.doc.blocks.get(ix).map(|b| b.range.start) else {
            return;
        };
        self.end_typing(cx);
        self.slash = None;
        self.apply(edit.edit, window, cx);
        self.focus_cell(start, edit.cell, cx);
    }

    /// Puts the caret at the start of cell (row, column) of the table starting at `start`.
    fn focus_cell(&mut self, start: usize, (row, col): (usize, usize), cx: &mut Context<Self>) {
        let Some(ix) = self.doc.block_at(start) else {
            return;
        };
        let Some(block) = self.doc.blocks.get(ix) else {
            return;
        };
        let Kind::Table { rows, .. } = &block.kind else {
            return;
        };
        let Some(field) = table::field_of(rows, row, col) else {
            return;
        };
        let Some(offset) = block.fields.get(field).map(|f| f.start()) else {
            return;
        };
        self.set_head(offset, Some(Spot { block: ix, field }), false, cx);
    }

    /// Tab and Shift+Tab in a table: the next or previous cell, its text selected. Tab in the
    /// last cell adds a row and goes to its first cell.
    pub(super) fn table_tab(
        &mut self,
        caret: Caret,
        outdent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(block) = self.doc.blocks.get(caret.spot.block) else {
            return;
        };
        let Kind::Table { rows, .. } = &block.kind else {
            return;
        };
        let last = caret.spot.field + 1 >= block.fields.len();
        if !outdent && last {
            let at = rows.len();
            self.run_table_op(
                caret.spot.block,
                TableOp::InsertRow { at },
                (at, 0),
                window,
                cx,
            );
            return;
        }
        let target = if outdent {
            caret.spot.field.checked_sub(1)
        } else {
            Some(caret.spot.field + 1)
        };
        if let Some(field) = target
            && let Some(f) = block.fields.get(field)
        {
            let spot = Spot {
                block: caret.spot.block,
                field,
            };
            let (start, end) = (f.start(), f.end());
            self.end_typing(cx);
            self.anchor = start;
            self.set_head(end, Some(spot), true, cx);
        }
    }

    /// Return in a table cell: the cell below, or a new row at the end, since a pipe table's
    /// cell can not hold a line break. Whether the caret was in a table.
    pub(super) fn table_enter(
        &mut self,
        caret: Caret,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(block) = self.doc.blocks.get(caret.spot.block) else {
            return false;
        };
        let Kind::Table { rows, .. } = &block.kind else {
            return false;
        };
        let Some((row, col)) = table::cell_of(rows, caret.spot.field) else {
            return true;
        };
        match table::field_of(rows, row + 1, col) {
            Some(field) => {
                let Some(end) = block.fields.get(field).map(|f| f.end()) else {
                    return true;
                };
                let spot = Spot {
                    block: caret.spot.block,
                    field,
                };
                self.end_typing(cx);
                self.set_head(end, Some(spot), false, cx);
            }
            None => {
                let at = rows.len();
                self.run_table_op(
                    caret.spot.block,
                    TableOp::InsertRow { at },
                    (at, col),
                    window,
                    cx,
                );
            }
        }
        true
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use gpui::{AppContext as _, TestAppContext, VisualTestContext};
    use gpui_component::input::{self, EditorState};

    use super::*;
    use crate::theme;

    /// Holds the rendered view and, out of sight, the code editor, as the text editor does,
    /// so undo reaches the code editor.
    struct Host {
        state: gpui::Entity<EditorState>,
        md: gpui::Entity<MarkdownView>,
    }

    impl gpui::Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().relative().child(self.md.clone()).child(
                div()
                    .absolute()
                    .size_0()
                    .overflow_hidden()
                    .child(input::Editor::new(&self.state)),
            )
        }
    }

    fn open<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (gpui::Entity<MarkdownView>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            theme::apply(theme::Appearance::Light, cx);
            super::super::bind_keys(cx);
        });
        let text = text.to_string();
        let (host, cx) = cx.add_window_view(move |window, cx| {
            let state = cx.new(|cx| EditorState::new(window, cx).default_value(text));
            let md = cx.new(|cx| MarkdownView::new(state.clone(), None, window, cx));
            Host { state, md }
        });
        let md = host.read_with(cx, |h, _| h.md.clone());
        cx.run_until_parked();
        (md, cx)
    }

    fn source(view: &gpui::Entity<MarkdownView>, cx: &mut VisualTestContext) -> String {
        view.read_with(cx, |md, _| md.doc().src.clone())
    }

    fn table_ix(view: &gpui::Entity<MarkdownView>, cx: &mut VisualTestContext) -> usize {
        view.read_with(cx, |md, _| {
            md.doc()
                .blocks
                .iter()
                .position(|b| matches!(b.kind, Kind::Table { .. }))
                .unwrap()
        })
    }

    /// The caret's cell as (row, column).
    fn caret_cell(view: &gpui::Entity<MarkdownView>, cx: &mut VisualTestContext) -> (usize, usize) {
        view.read_with(cx, |md, _| {
            let caret = md.caret().unwrap();
            let Kind::Table { rows, .. } = &md.doc().blocks[caret.spot.block].kind else {
                panic!("the caret is not in a table");
            };
            table::cell_of(rows, caret.spot.field).unwrap()
        })
    }

    fn dispatch(action: impl gpui::Action, cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.dispatch_action(Box::new(action), cx));
        cx.run_until_parked();
    }

    const SRC: &str = "Intro\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";

    #[gpui::test]
    fn the_bottom_bar_adds_a_row_and_undo_takes_it_back(cx: &mut TestAppContext) {
        let (view, cx) = open(SRC, cx);
        cx.run_until_parked();
        let ix = table_ix(&view, cx);
        view.update_in(cx, |md, window, cx| md.add_table_row(ix, window, cx));
        cx.run_until_parked();
        assert_eq!(source(&view, cx), format!("{SRC}|  |  |\n"));
        assert_eq!(caret_cell(&view, cx), (2, 0));
        // Typing goes into the new cell, with a space either side.
        view.update_in(cx, |md, window, cx| md.type_for_capture("x", window, cx));
        cx.run_until_parked();
        assert_eq!(source(&view, cx), format!("{SRC}| x |  |\n"));
        // One undo step for the typing, one for the row.
        view.update_in(cx, |md, _, cx| md.end_typing(cx));
        dispatch(input::Undo, cx);
        assert_eq!(source(&view, cx), format!("{SRC}|  |  |\n"));
        dispatch(input::Undo, cx);
        assert_eq!(source(&view, cx), SRC);
    }

    #[gpui::test]
    fn tab_in_the_last_cell_and_return_in_the_last_row_add_rows(cx: &mut TestAppContext) {
        let (view, cx) = open(SRC, cx);
        cx.run_until_parked();
        let at = SRC.find("2 |").unwrap() + 1;
        view.update_in(cx, |md, window, cx| md.select_source(at, at, window, cx));
        cx.simulate_keystrokes("tab");
        assert_eq!(source(&view, cx), format!("{SRC}|  |  |\n"));
        assert_eq!(caret_cell(&view, cx), (2, 0));
        // Tab moves to the next cell; Return in the last row adds a row below, same column.
        cx.simulate_keystrokes("tab");
        assert_eq!(caret_cell(&view, cx), (2, 1));
        cx.simulate_keystrokes("enter");
        assert_eq!(source(&view, cx), format!("{SRC}|  |  |\n|  |  |\n"));
        assert_eq!(caret_cell(&view, cx), (3, 1));
        // Return above the last row moves down without an edit.
        let at = SRC.find("a |").unwrap() + 1;
        view.update_in(cx, |md, window, cx| md.select_source(at, at, window, cx));
        cx.simulate_keystrokes("enter");
        assert_eq!(caret_cell(&view, cx), (1, 0));
        assert_eq!(source(&view, cx), format!("{SRC}|  |  |\n|  |  |\n"));
    }

    #[gpui::test]
    fn shortcuts_add_and_remove_rows_and_columns(cx: &mut TestAppContext) {
        let (view, cx) = open(SRC, cx);
        let at = SRC.find("1 |").unwrap();
        view.update_in(cx, |md, window, cx| md.select_source(at, at, window, cx));
        // ⌘↩: a row below, the caret in it in the same column.
        cx.simulate_keystrokes("cmd-enter");
        assert_eq!(source(&view, cx), format!("{SRC}|  |  |\n"));
        assert_eq!(caret_cell(&view, cx), (2, 0));
        // ⇧⌘⌫ deletes it again; ⇧⌘↩ adds one above.
        cx.simulate_keystrokes("cmd-shift-backspace");
        assert_eq!(source(&view, cx), SRC);
        assert_eq!(caret_cell(&view, cx), (1, 0));
        cx.simulate_keystrokes("cmd-shift-enter");
        assert_eq!(
            source(&view, cx),
            "Intro\n\n| a | b |\n|---|---|\n|  |  |\n| 1 | 2 |\n"
        );
        assert_eq!(caret_cell(&view, cx), (1, 0));
        dispatch(input::Undo, cx);
        assert_eq!(source(&view, cx), SRC);
        // ⌥⌘→ and ⌥⌘←: columns right and left of the caret's, the caret in its row.
        let at = SRC.find("2 |").unwrap();
        view.update_in(cx, |md, window, cx| md.select_source(at, at, window, cx));
        cx.simulate_keystrokes("alt-cmd-right");
        assert_eq!(
            source(&view, cx),
            "Intro\n\n| a | b |  |\n|---|---|---|\n| 1 | 2 |  |\n"
        );
        assert_eq!(caret_cell(&view, cx), (1, 2));
        cx.simulate_keystrokes("alt-cmd-left");
        assert_eq!(
            source(&view, cx),
            "Intro\n\n| a | b |  |  |\n|---|---|---|---|\n| 1 | 2 |  |  |\n"
        );
        assert_eq!(caret_cell(&view, cx), (1, 2));
        // ⌥⇧⌘⌫ deletes the caret's column.
        cx.simulate_keystrokes("alt-cmd-shift-backspace");
        assert_eq!(
            source(&view, cx),
            "Intro\n\n| a | b |  |\n|---|---|---|\n| 1 | 2 |  |\n"
        );
        dispatch(AlignColumnCenter, cx);
        assert_eq!(
            source(&view, cx),
            "Intro\n\n| a | b |  |\n|---|---|:-:|\n| 1 | 2 |  |\n"
        );
        // Each change is one undo step.
        for _ in 0..4 {
            dispatch(input::Undo, cx);
        }
        assert_eq!(source(&view, cx), SRC);
    }

    #[gpui::test]
    fn outside_a_table_the_keys_do_nothing(cx: &mut TestAppContext) {
        let (view, cx) = open(SRC, cx);
        view.update_in(cx, |md, window, cx| md.select_source(2, 2, window, cx));
        cx.simulate_keystrokes("cmd-enter alt-cmd-right cmd-shift-backspace");
        assert_eq!(source(&view, cx), SRC);
    }

    #[gpui::test]
    fn a_right_click_puts_the_caret_in_the_cell(cx: &mut TestAppContext) {
        let (view, cx) = open(SRC, cx);
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let ix = table_ix(&view, cx);
        let spot = Spot {
            block: ix,
            field: 3,
        };
        let bounds = view
            .read_with(cx, |md, _| md.painted_for(spot).map(|p| p.bounds))
            .unwrap();
        cx.simulate_mouse_down(bounds.center(), MouseButton::Right, Default::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Right, Default::default());
        cx.run_until_parked();
        assert_eq!(caret_cell(&view, cx), (1, 1));
    }
}
