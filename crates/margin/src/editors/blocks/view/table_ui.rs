//! Tables in the rendered view: the cells with their context menu, the `+` bars that add a
//! row or a column at the end, and Tab and Return between cells. The source edits are in
//! [`crate::editors::blocks::table`].

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, TextRun,
    Window, actions, deferred, div, font, prelude::FluentBuilder, px,
};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};

use super::BlocksView;
use crate::component::blocks::wit;
use crate::editors::blocks::doc::{Align, Block, Kind, Spot};
use crate::editors::blocks::edit::Caret;
use crate::editors::blocks::table;

use super::link::Intent;
use crate::theme::Tokens;

actions!(
    blocks_tables,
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

/// The table keys, in the blocks view's key context. ⌘↩ and ⇧⌘⌫ are Typora's keys for a
/// row below and deleting a row; the others follow from them.
pub(super) fn bind_keys(cx: &mut App) {
    let c = Some(super::KEY_CONTEXT);
    cx.bind_keys([
        crate::keys::binding(cx, "secondary-enter", InsertRowBelow, c),
        crate::keys::binding(cx, "secondary-shift-enter", InsertRowAbove, c),
        crate::keys::binding(cx, "alt-secondary-right", InsertColumnRight, c),
        crate::keys::binding(cx, "alt-secondary-left", InsertColumnLeft, c),
        crate::keys::binding(cx, "secondary-shift-backspace", DeleteRow, c),
        crate::keys::binding(cx, "alt-secondary-shift-backspace", DeleteColumn, c),
    ]);
}

/// The narrowest a column gets, in pixels.
const MIN_COLUMN: f32 = 60.;
/// A cell's horizontal padding (12 each side).
const CELL_PADDING: f32 = 24.;

/// The index into the cell runs of the cell at `row`, `col`: cells are stored row by row.
fn field_ix_runs(rows: &[usize], row: usize, col: usize) -> usize {
    rows.iter().take(row).sum::<usize>() + col
}

/// The column widths for `natural` (each column's width with its text on one line) in `room`
/// pixels. They are as they are when they fit. Otherwise the columns at or under an equal
/// share of what is left keep their width, and the others split the rest equally, none
/// below [`MIN_COLUMN`].
fn fit_columns(natural: &[f32], room: f32) -> Vec<f32> {
    if natural.iter().sum::<f32>() <= room {
        return natural.to_vec();
    }
    let mut widths: Vec<Option<f32>> = vec![None; natural.len()];
    let mut left = room;
    loop {
        let open = widths.iter().filter(|w| w.is_none()).count();
        if open == 0 {
            break;
        }
        let share = (left / open as f32).max(MIN_COLUMN);
        let mut settled = false;
        for (slot, &n) in widths.iter_mut().zip(natural) {
            if slot.is_none() && n <= share {
                *slot = Some(n);
                left -= n;
                settled = true;
            }
        }
        if !settled {
            for slot in widths.iter_mut().filter(|w| w.is_none()) {
                *slot = Some(share);
            }
            break;
        }
    }
    widths
        .into_iter()
        .map(|w| w.unwrap_or(MIN_COLUMN).max(MIN_COLUMN))
        .collect()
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
pub(super) fn on_actions<E: InteractiveElement>(el: E, cx: &mut Context<BlocksView>) -> E {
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

impl BlocksView {
    /// The width the columns of the table in block `ix` share. For tests.
    #[doc(hidden)]
    pub fn table_room_for_tests(&self, ix: usize) -> Option<f32> {
        let block = self.doc.blocks.get(ix)?;
        Some((self.column_room(block) - 1.).max(MIN_COLUMN))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_table(
        &self,
        ix: usize,
        block: &Block,
        aligns: &[Align],
        rows: &[usize],
        focused: bool,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cols = aligns
            .len()
            .max(rows.iter().copied().max().unwrap_or(1))
            .max(1);
        let base = font(t.ui_font.clone());
        let mut bold = base.clone();
        bold.weight = FontWeight::SEMIBOLD;
        // The runs of every cell, built once for measuring and drawing. A cell is drawn at
        // 14/15 of the prose size, so it is measured at that size too.
        let size = t.prose_size * (14. / 15.);
        let mut cell_runs: Vec<Vec<TextRun>> = Vec::with_capacity(block.fields.len());
        let mut natural = vec![MIN_COLUMN; cols];
        let mut field_ix = 0;
        for (row_ix, &count) in rows.iter().enumerate() {
            for col in 0..count {
                let Some(f) = block.fields.get(field_ix + col) else {
                    continue;
                };
                let runs = Self::runs(f, if row_ix == 0 { &bold } else { &base }, t.text, t);
                // The shaper takes one line, and the field draws its text as it is.
                let text = SharedString::from(f.text.replace('\n', " "));
                let shaped = window.text_system().shape_line(text, size, &runs, None);
                let codes = f.spans.iter().filter(|s| s.style.code).count() as f32;
                let w = (shaped.width.as_f32() + CELL_PADDING + 1. + 6. * codes).ceil();
                if let Some(slot) = natural.get_mut(col) {
                    *slot = slot.max(w);
                }
                cell_runs.push(runs);
            }
            field_ix += count;
        }
        let widths = fit_columns(&natural, (self.column_room(block) - 1.).max(MIN_COLUMN));
        let explicit: Vec<Option<Align>> = (0..cols).map(|col| aligns.get(col).copied()).collect();
        let mut grid = div()
            .flex()
            .flex_col()
            .border_l_1()
            .border_t_1()
            .border_color(t.border);
        let mut field_ix = 0;
        for (row_ix, &count) in rows.iter().enumerate() {
            let offer = table::offer(&block.kind, row_ix);
            let mut row = div().flex().flex_row();
            for col in 0..cols {
                let width = widths.get(col).copied().unwrap_or(MIN_COLUMN);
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
                let runs = cell_runs
                    .get(field_ix_runs(rows, row_ix, col))
                    .cloned()
                    .unwrap_or_default();
                let align = aligns.get(col).copied().unwrap_or(Align::Left);
                cell = cell
                    .flex()
                    .when(align == Align::Right, |this| this.justify_end())
                    .when(align == Align::Center, |this| this.justify_center())
                    // `min_w_0` lets the text shrink to the cell and wrap there; its own minimum
                    // is the width of the unwrapped line.
                    .child(
                        div()
                            .min_w_0()
                            .child(self.field_element(spot, f, runs, focused, t)),
                    );
                let current = explicit.get(col).copied().flatten();
                let focus = self.focus.clone();
                let menu = div()
                    .id(("md-cell", field))
                    // The bordered cell stretches to the row's height.
                    .flex()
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
            Command::RowBelow => wit::TableOp::InsertRow(row as u32 + 1),
            Command::RowAbove if row == 0 => return,
            Command::RowAbove => wit::TableOp::InsertRow(row as u32),
            Command::ColumnRight => wit::TableOp::InsertColumn(col as u32 + 1),
            Command::ColumnLeft => wit::TableOp::InsertColumn(col as u32),
            Command::DeleteRow => wit::TableOp::DeleteRow(row as u32),
            Command::DeleteColumn => wit::TableOp::DeleteColumn(col as u32),
            Command::Align(align) => wit::TableOp::Align(wit::TableAlign {
                column: col as u32,
                align: match align {
                    Align::Left => wit::Align::Left,
                    Align::Center => wit::Align::Center,
                    Align::Right => wit::Align::Right,
                },
            }),
        };
        self.run_table_op(ix, op, (row, col), window, cx);
    }

    /// The bottom `+`: an empty row at the end, with the caret in its first cell.
    pub fn add_table_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Kind::Table { rows, .. }) = self.doc.blocks.get(ix).map(|b| &b.kind) else {
            return;
        };
        let at = rows.len();
        self.run_table_op(ix, wit::TableOp::InsertRow(at as u32), (at, 0), window, cx);
    }

    /// The right `+`: an empty column at the end, with the caret in its header cell.
    pub fn add_table_column(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Kind::Table { rows, aligns }) = self.doc.blocks.get(ix).map(|b| &b.kind) else {
            return;
        };
        let at = aligns.len().max(rows.first().copied().unwrap_or(0));
        self.run_table_op(
            ix,
            wit::TableOp::InsertColumn(at as u32),
            (0, at),
            window,
            cx,
        );
    }

    /// Applies `op` to the table in block `ix` as one undo step and puts the caret in the cell
    /// the edit names. `from` is the cell the person acted on.
    pub(super) fn run_table_op(
        &mut self,
        ix: usize,
        op: wit::TableOp,
        from: (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let Some(start) = self.doc.blocks.get(ix).map(|b| b.range.start) else {
            return;
        };
        self.slash = None;
        self.submit(
            Intent::Table {
                at: start,
                op,
                row: from.0,
                column: from.1,
            },
            window,
            cx,
        );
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
                wit::TableOp::InsertRow(at as u32),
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
                    wit::TableOp::InsertRow(at as u32),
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
mod tests {
    use super::*;

    #[test]
    fn columns_that_fit_keep_their_width() {
        assert_eq!(fit_columns(&[80., 120.], 300.), vec![80., 120.]);
    }

    #[test]
    fn wide_columns_share_what_the_narrow_ones_leave() {
        let w = fit_columns(&[80., 500., 500.], 400.);
        assert_eq!(w, vec![80., 160., 160.]);
        assert!(w.iter().sum::<f32>() <= 400.);
    }

    #[test]
    fn a_narrow_column_at_an_equal_share_keeps_its_width() {
        let w = fit_columns(&[100., 100., 600.], 300.);
        assert_eq!(w, vec![100., 100., 100.]);
    }

    #[test]
    fn columns_never_go_below_the_minimum() {
        let w = fit_columns(&[300., 300., 300.], 90.);
        assert!(w.iter().all(|&w| w >= MIN_COLUMN));
    }
}
